//! Sessions: browse and resume previous conversations, like Pi's `/resume`.
//!
//! When the window's active agent tab runs a Gentle Shell that advertises
//! `list_sessions` and `switch_session` (and its folder is the one browsed),
//! that Shell lists the sessions (newest first, a page at a time) and opens
//! one by id in the same tab, so the app reads no session file. Otherwise —
//! no agent tab, an older Shell, a tab in another folder — the app reads the
//! files itself:
//!
//! Pi stores one JSONL file per session under `<agent>/sessions/--<cwd>--/`
//! (`<timestamp>_<id>.jsonl`), unless `settings.json` sets `sessionDir`, in
//! which case every session lives flat in that directory and is matched to a
//! project by the header's `cwd`. We read the files mirroring
//! `SessionManager.list`/`listAll`, and resume with Pi's own `switch_session
//! {sessionPath}`.
//!
//! Either way a session from another project opens in a new tab rooted at its
//! folder, as does any session when no agent tab is left (the one that ran it
//! was closed); Gentle Shell's listing names projects, not folders, so that one
//! file is found by its id.
//!
//! Each row also renames or deletes its session the way Pi's `/resume` does
//! (`manage`), since Gentle Shell's Desktop RPC offers neither for a saved
//! session.
//!
//! A tab following another machine's session browses that session's folder
//! there through its Shell only, over the relay: it resumes by id in the same
//! tab, and never reads, opens, renames or deletes this computer's session
//! files for it. When that Shell can't list (too old, its session gone) the
//! screen says so, naming the machine.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use gentle_core::sessions::{MAX_SCAN_BYTES, SessionSummary};
use gpui_kit::component::input::InputState;
use gpui_kit::*;
use pi_rpc::desktop_rpc::{SessionEntry, SessionsScope};

use crate::features::session::{ReadTicket, SessionView};

mod discovery;
mod manage;
mod render;
mod summary;
#[cfg(test)]
mod tests;
mod view;

/// What the session file at `path` is called, read from the file alone:
/// its name, else its first prompt. `None` when it has neither or can't be
/// read.
pub fn file_title(path: &Path) -> Option<String> {
    let summary = summary::cached_summary(path)?;
    (summary.name.is_some() || summary.first_message.is_some()).then(|| summary.title())
}

/// The saved sessions of `cwd`'s project, newest first, with their files
/// resolved so a tab's spelling of one still matches, and the backend `cwd`'s
/// agents run on (whose own spelling of an open tab's file
/// [`newest_unopened`] maps back). Blocking: call off the UI thread.
pub(crate) fn project_sessions(
    agent_home: &Path,
    cwd: &Path,
) -> (Vec<SessionSummary>, gentle_core::backend::Backend) {
    // Resolved once: the listing and the open-path mapping use the same one.
    let backend = crate::features::backend::for_tab(cwd);
    let project = gentle_core::sessions::ProjectCwds::new(cwd, &backend);
    let resolved = |path: &Path| dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let sessions = discovery::list_project_sessions(agent_home, &project, Scope::Project)
        .into_iter()
        .map(|mut session| {
            session.path = resolved(&session.path);
            session
        })
        .collect();
    (sessions, backend)
}

/// An open tab's session file as this computer spells it: a tab on
/// `backend` may name it as its agent sees it (a WSL distro's Linux path,
/// which `get_state` reports); this computer's own paths stay as they are.
fn on_host(path: &Path, backend: &gentle_core::backend::Backend) -> PathBuf {
    PathBuf::from(backend.host_path(&path.to_string_lossy()))
}

/// Resolves the raw session file paths of the open conversations off the UI
/// thread: each raw path maps to its canonical file (spelled on this
/// computer, see [`on_host`]) when it can be resolved, and to that host
/// spelling otherwise. Blocking: call off the UI thread.
pub(crate) fn resolved_open_paths(
    open: &[PathBuf],
    backend: &gentle_core::backend::Backend,
) -> HashMap<PathBuf, PathBuf> {
    open.iter()
        .map(|path| {
            let host = on_host(path, backend);
            let resolved = dunce::canonicalize(&host).unwrap_or(host);
            (path.clone(), resolved)
        })
        .collect()
}

/// The newest session in `sessions` (already newest first) whose file is not
/// among `open`, the conversations the window's tabs show now. Uses the
/// background-resolved path for tabs in `resolved`, and for tabs added since
/// their host spelling's pure lexical identity: never touches the disk, so it
/// can run on the UI thread right before opening.
pub(crate) fn newest_unopened(
    sessions: &[SessionSummary],
    open: &[PathBuf],
    resolved: &HashMap<PathBuf, PathBuf>,
    backend: &gentle_core::backend::Backend,
) -> Option<SessionSummary> {
    let open: Vec<PathBuf> = open
        .iter()
        .map(|path| {
            resolved
                .get(path)
                .cloned()
                .unwrap_or_else(|| on_host(path, backend))
        })
        .collect();
    gentle_core::sessions::newest_not_open(sessions, &open).cloned()
}

/// The conversation the session file at `path` resumes to, read from the
/// file alone ([`gentle_core::sessions::branch`]), for a restored tab to
/// show while its backend starts. `None` for a missing or unreadable file,
/// one that isn't a current session, and one past [`MAX_SCAN_BYTES`] (the
/// backend's own answer shows that one).
pub fn resumed_messages(path: &Path) -> Option<Vec<serde_json::Value>> {
    resumed_messages_with_limit(path, MAX_SCAN_BYTES)
}

/// Local tabs can wait for the server's paged history instead of parsing
/// an entire large conversation just to preview it during startup.
pub fn server_preload(path: &Path) -> Option<Vec<serde_json::Value>> {
    resumed_messages_with_limit(path, 1024 * 1024)
}

fn resumed_messages_with_limit(path: &Path, limit: u64) -> Option<Vec<serde_json::Value>> {
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    // Still bounded if the file grows while it is read.
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > limit {
        return None;
    }
    gentle_core::sessions::branch::messages(&String::from_utf8_lossy(&bytes))
}

pub enum SessionsEvent {
    /// Resume `path`. When `cwd` is the tab's cwd send RPC
    /// `switch_session {sessionPath: path}`; otherwise the session belongs to
    /// another project and should open in a new tab rooted at `cwd`.
    Open {
        path: PathBuf,
        cwd: PathBuf,
    },
    /// Start a fresh conversation in this tab (RPC `new_session`).
    NewSession,
    /// A session was named in its file while tabs that are not running it
    /// show it (`files`, as those tabs spell them): their titles follow.
    Renamed {
        files: Vec<PathBuf>,
        name: String,
    },
    Close,
}

/// A conversation a tab of this window shows: built (`session`, its agent)
/// or not yet, running or waiting to resume. A rename goes through the agent
/// that runs it; a delete waits until no tab shows it.
pub struct OpenTab {
    pub file: PathBuf,
    pub session: Option<Entity<SessionView>>,
}

/// Which row an action is about, from either source.
#[derive(Clone, PartialEq, Eq)]
enum RowKey {
    File(PathBuf),
    Shell(String),
}

/// The row whose name is being edited.
struct Renaming {
    target: view::Target,
    input: Entity<InputState>,
    _subscription: Subscription,
}

/// Which sessions to list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Sessions recorded for the tab's cwd (`--continue` / `/resume`).
    Project,
    /// Every project (`/resume` "all").
    All,
}

impl Scope {
    fn wire(self) -> SessionsScope {
        match self {
            Scope::Project => SessionsScope::Project,
            Scope::All => SessionsScope::All,
        }
    }
}

/// Who lists and opens the sessions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// The agent tab is still probing its Shell: wait, bounded, then decide.
    Undecided,
    /// The agent tab's Gentle Shell (`list_sessions`, `switch_session`).
    Shell,
    /// The session files, read by the app.
    Files,
    /// Another machine's tab whose Shell can't list (an older one, or its
    /// session is gone): nothing is listed, and the screen says why.
    Unserved,
}

/// The read waiting for Gentle Shell's answer.
enum Pending {
    /// A page of `scope`; `more` appends it to the pages already shown.
    List {
        ticket: ReadTicket,
        scope: Scope,
        more: bool,
    },
    /// A switch to `entry`, resolved in `scope` (`None`: the project).
    Switch {
        ticket: ReadTicket,
        entry: SessionEntry,
        scope: Option<SessionsScope>,
    },
}

pub struct SessionsView {
    cwd: PathBuf,
    current: Option<PathBuf>,
    scope: Scope,
    /// The window's active agent tab: its Shell lists and opens sessions
    /// when it offers to.
    session: Option<Entity<SessionView>>,
    /// The machine that tab's session runs on, when it is another one: its
    /// past conversations are that machine's, never this computer's files.
    machine: Option<String>,
    source: Source,
    /// The files' summaries (`Source::Files`).
    sessions: Vec<SessionSummary>,
    /// The listed files that are `current` under any spelling, resolved
    /// when the list loads so drawing a row never touches the disk.
    current_rows: Vec<PathBuf>,
    /// Gentle Shell's pages so far (`Source::Shell`).
    entries: Vec<SessionEntry>,
    /// Where Gentle Shell's next page starts, when there is one.
    next_cursor: Option<String>,
    pending: Option<Pending>,
    /// Why the last open did not happen.
    error: Option<String>,
    loading: bool,
    filter: Entity<InputState>,
    /// Every conversation the window's tabs show, for renames and deletes.
    open_tabs: Vec<OpenTab>,
    renaming: Option<Renaming>,
    _load: Task<()>,
    /// The rename or delete in flight.
    _manage: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SessionsEvent> for SessionsView {}
