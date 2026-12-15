//! Finding session files on disk (per-cwd folders or a flat `sessionDir`) and
//! summarizing them in parallel, newest first.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use gentle_core::sessions::{ProjectCwds, SessionSummary, file_session_id, sort_newest_first};
use serde_json::Value;

use super::Scope;
use super::summary::cached_summary;

/// `settings.json`'s `sessionDir`, with `~` expanded like Pi's `normalizePath`.
fn configured_session_dir(agent_home: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(agent_home.join("settings.json")).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let dir = value.get("sessionDir")?.as_str()?.trim();
    if dir.is_empty() {
        return None;
    }
    let home = dirs::home_dir();
    Some(match (dir, home) {
        ("~", Some(home)) => home,
        (d, Some(home)) if d.starts_with("~/") => home.join(&d[2..]),
        (d, _) => PathBuf::from(d),
    })
}

fn jsonl_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl") && p.is_file())
        .collect()
}

/// Session files to inspect for `scope`, plus whether headers must match
/// `project`.
fn candidate_files(agent_home: &Path, project: &ProjectCwds, scope: Scope) -> (Vec<PathBuf>, bool) {
    if let Some(custom) = configured_session_dir(agent_home) {
        return (jsonl_files(&custom), scope == Scope::Project);
    }
    let root = agent_home.join("sessions");
    match scope {
        Scope::Project => {
            let files = project
                .dir_names()
                .iter()
                .flat_map(|name| jsonl_files(&root.join(name)))
                .collect();
            (files, false)
        }
        Scope::All => {
            let Ok(entries) = std::fs::read_dir(&root) else {
                return (Vec::new(), false);
            };
            let files = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .flat_map(|d| jsonl_files(&d))
                .collect();
            (files, false)
        }
    }
}

/// Sessions for `scope`, newest first, for the folder `cwd` as this computer
/// spells it: its agents' backend may spell it otherwise (a WSL distro reached
/// through `\\wsl.localhost`), and Pi records its sessions with that path.
/// Blocking: call off the UI thread.
pub(super) fn list_sessions(agent_home: &Path, cwd: &Path, scope: Scope) -> Vec<SessionSummary> {
    let project = ProjectCwds::new(cwd, &crate::features::backend::for_tab(cwd));
    list_project_sessions(agent_home, &project, scope)
}

/// [`list_sessions`] for a folder whose backend spelling is known: a session
/// recorded with that spelling reads back as this computer's folder, the one
/// tabs open in (and resume from, `--session` converting it again).
pub(super) fn list_project_sessions(
    agent_home: &Path,
    project: &ProjectCwds,
    scope: Scope,
) -> Vec<SessionSummary> {
    let (files, filter_cwd) = candidate_files(agent_home, project, scope);
    let mut sessions: Vec<SessionSummary> = read_summaries(&files)
        .into_iter()
        .filter(|s| !filter_cwd || project.holds(&s.cwd))
        .map(|mut s| {
            s.cwd = project.on_host(s.cwd);
            s
        })
        .collect();
    sort_newest_first(&mut sessions);
    sessions
}

/// The session file with Pi's session `id`, from every project, so a session
/// Gentle Shell listed for another project can open in a new tab rooted at
/// its folder (the listing carries ids, not paths). The file name names the
/// id; headers are read only when no name does. Blocking: call off the UI
/// thread.
pub(super) fn find_session(agent_home: &Path, id: &str) -> Option<SessionSummary> {
    let everywhere = ProjectCwds::new(Path::new(""), &gentle_core::backend::Backend::Local);
    let (files, _) = candidate_files(agent_home, &everywhere, Scope::All);
    let named: Vec<PathBuf> = files
        .iter()
        .filter(|f| file_session_id(f) == Some(id))
        .cloned()
        .collect();
    let found = |files: &[PathBuf]| read_summaries(files).into_iter().find(|s| s.id == id);
    found(&named).or_else(|| found(&files))
}

/// Parse `files` on a few threads; unreadable or non-session files are dropped.
fn read_summaries(files: &[PathBuf]) -> Vec<SessionSummary> {
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(8)
        .min(files.len());
    if workers <= 1 {
        return files.iter().filter_map(|f| cached_summary(f)).collect();
    }
    let next = AtomicUsize::new(0);
    let out = Mutex::new(Vec::with_capacity(files.len()));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(file) = files.get(i) else { break };
                    if let Some(summary) = cached_summary(file) {
                        out.lock().unwrap_or_else(|e| e.into_inner()).push(summary);
                    }
                }
            });
        }
    });
    out.into_inner().unwrap_or_else(|e| e.into_inner())
}
