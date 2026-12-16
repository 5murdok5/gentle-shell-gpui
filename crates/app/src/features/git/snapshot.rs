//! The right rail's and file tree's change list: porcelain v1 status and
//! numstat, with untracked files' line counts read from disk and cached
//! (not on another machine, whose files aren't this computer's).

use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::Instant;

use gentle_core::backend::Backend;
use gentle_core::git::status::{GitSnapshot, parse_numstat, parse_status};
use pi_rpc::file_cache::{FileCache, Stamp};

use super::{
    Folder,
    observation::{GitPermit, Pool, Worktree},
    passive::passive_git,
};

static INVENTORIES: LazyLock<Pool> = LazyLock::new(Pool::default);

/// `None` outside a worktree or when the inventory couldn't be completed.
pub fn snapshot(cwd: &Folder) -> Option<Arc<GitSnapshot>> {
    observe(cwd, None)?.snapshot
}

#[cfg(test)]
pub(crate) fn hold_inventory(top: Folder, old: Arc<GitSnapshot>) -> std::thread::JoinHandle<()> {
    let key = Worktree(top.clone(), inventory_backend(&top));
    let (started, ready) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        INVENTORIES.read(key.clone(), top.clone(), None, |_permit| {
            let (release, requested) = std::sync::mpsc::channel();
            INVENTORIES.release_on_request(key, top, release);
            started.send(()).unwrap();
            requested
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            Some(old)
        });
    });
    ready.recv().unwrap();
    thread
}

/// A poll and a tab refresh can finish in either order. Keep the scan's
/// identity and start time with its result, including for callers that joined.
#[derive(Clone)]
pub(crate) struct Observation {
    pub cwd: Folder,
    pub top: Folder,
    pub started: Instant,
    pub snapshot: Option<Arc<GitSnapshot>>,
    backend: Option<Backend>,
    // Metadata lookup can fail after Git has already resolved the root.
    scope: Option<Folder>,
}

impl Observation {
    pub(crate) fn unresolved_scope(cwd: &Folder, top: Folder, started: Instant) -> Self {
        Self {
            cwd: cwd.clone(),
            top,
            started,
            snapshot: None,
            backend: inventory_backend(cwd),
            scope: None,
        }
    }

    pub fn same_inventory(&self, other: &Self) -> bool {
        self.scope.is_some() && self.scope == other.scope && self.same_worktree(other)
    }

    fn same_worktree(&self, other: &Self) -> bool {
        self.top == other.top && self.backend == other.backend
    }

    /// Unknown scope permits retaining this folder's own badge, never sharing it.
    pub fn can_retain(&self, old: &Self) -> bool {
        self.same_inventory(old)
            || (self.scope.is_none() && self.cwd == old.cwd && self.same_worktree(old))
    }

    pub fn matches_backend(&self, cwd: &Folder) -> bool {
        self.backend == inventory_backend(cwd)
    }

    /// A failed root lookup may be retried for a local child of a known scope.
    /// A local poll must never initiate a lookup on a remote machine.
    pub(crate) fn has_child_in_scope(&self, cwd: &Folder) -> bool {
        let Some(scope) = &self.scope else {
            return false;
        };
        // Git can spell the root differently from the opened path. Either
        // prefix only nominates a child for still_covers, never proves identity.
        !cwd.is_remote()
            && !scope.is_remote()
            && !self.cwd.is_remote()
            && [scope, &self.cwd].into_iter().any(|parent| {
                cwd.strip_prefix(parent.path()).is_ok_and(|rest| {
                    !rest.as_os_str().is_empty()
                        && rest
                            .components()
                            .all(|part| matches!(part, std::path::Component::Normal(_)))
                })
            })
    }

    /// Revalidate another folder off the UI thread without another status scan.
    pub(crate) fn still_covers(&self, cwd: &Folder) -> bool {
        self.matches_backend(cwd) && discover(cwd).is_some_and(|fresh| self.same_inventory(&fresh))
    }
}

fn inventory_scope<'a>(cwd: &'a Folder, top: &'a Folder) -> Option<&'a Folder> {
    // Only a local Git index can be checked for absence. A remote exec
    // failure is not evidence that the other machine has no index.
    if !cwd.is_remote() && top != cwd && !has_index(cwd)? {
        return Some(cwd);
    }
    Some(top)
}

fn discover(cwd: &Folder) -> Option<Observation> {
    let started = Instant::now();
    let backend = inventory_backend(cwd);
    let top = super::toplevel_with(cwd, git)?;
    let scope = inventory_scope(cwd, &top).cloned();
    if scope.is_none() || inventory_backend(cwd) != backend {
        return Some(Observation::unresolved_scope(cwd, top, started));
    }
    Some(Observation {
        cwd: cwd.clone(),
        scope,
        top,
        started,
        snapshot: None,
        backend,
    })
}

/// A resolved root and a failed inventory are different from no repository.
pub(crate) fn observe(cwd: &Folder, after: Option<Instant>) -> Option<Observation> {
    let mut read = discover(cwd)?;
    // Reuse a changed discovery as the next key, at most once. Failed Git
    // commands and unknown scopes are not reasons to launch another scan.
    for _ in 0..2 {
        let Some(scope) = &read.scope else { break };
        let root = Worktree(read.top.clone(), read.backend.clone());
        let mut changed = None;
        let mut leader = false;
        let mut validate = || {
            let fresh = discover(cwd)?;
            if !read.same_inventory(&fresh) {
                changed = Some(fresh);
                return None;
            }
            Some(())
        };
        let (started, snapshot) = INVENTORIES.read_validated(
            root,
            scope.clone(),
            after,
            || {
                leader = true;
                validate()
            },
            |permit| {
                // Scope is a sharing key, not a launch directory. Resolving a WSL
                // path to a mounted drive can change which backend host paths select.
                scan(cwd, &read.top, scope != &read.top, permit).map(Arc::new)
            },
        );
        // The leader checked its own folder, not the folder of a caller
        // that joined the flight. Never hand that caller a stale result.
        let valid = leader || validate().is_some();
        if let Some(fresh) = changed {
            read = fresh;
            continue;
        }
        read.started = started;
        if valid {
            read.snapshot = snapshot;
        }
        break;
    }
    Some(read)
}

fn git(cwd: &Folder, args: &[&str]) -> Option<String> {
    let (code, stdout) = passive_git(cwd, args)?;
    (code == 0).then_some(stdout)
}

// Match backend::git's local fallback for folders unreachable by the choice.
fn inventory_backend(cwd: &Folder) -> Option<Backend> {
    if cwd.is_remote() {
        return None;
    }
    let choice = crate::features::backend::for_tab(cwd);
    Some(if choice.path(&cwd.to_string_lossy()).is_some() {
        choice
    } else {
        Backend::Local
    })
}

fn has_index(cwd: &Folder) -> Option<bool> {
    // Git accounts for gitfiles, linked worktrees, GIT_DIR and GIT_INDEX_FILE.
    // Older versions can report a path relative to the invoking directory.
    let path = git(cwd, &["rev-parse", "--git-path", "index"])?;
    let path = path.trim_end_matches(['\r', '\n']);
    if path.is_empty() {
        return None;
    }
    #[cfg(test)]
    if let Some(check) = tests::BEFORE_INDEX.take() {
        check();
    }
    cwd.join(super::printed_path(cwd, path).path())
        .try_exists()
        .ok()
}

fn scan(cwd: &Folder, top: &Folder, unindexed: bool, permit: GitPermit<'_>) -> Option<GitSnapshot> {
    // Query HEAD itself, not an ambiguous revision (e.g. a tag named HEAD).
    // Exit 1 means detached for symbolic-ref, missing for show-ref --verify.
    let (code, reference) = passive_git(cwd, &["symbolic-ref", "-q", "HEAD"])?;
    let reference = reference.trim();
    let (branch, unborn) = match code {
        0 => {
            if !reference.starts_with("refs/") {
                return None;
            }
            let exists = passive_git(cwd, &["show-ref", "--verify", "--quiet", reference])?;
            let unborn = match exists.0 {
                0 => false,
                1 => true,
                _ => return None,
            };
            let name = match reference.strip_prefix("refs/heads/") {
                Some(branch) => branch.to_owned(),
                None => git(cwd, &["symbolic-ref", "--short", "-q", "HEAD"])?
                    .trim()
                    .to_owned(),
            };
            (Some(name), unborn)
        }
        1 => (None, false),
        _ => return None,
    };
    let mut args = vec![
        "--no-optional-locks",
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
    ];
    if unindexed && unborn {
        args.extend(["--", "."]);
    }
    let status = git(cwd, &args)?;
    // Staged + unstaged against HEAD. Don't let diff rewrite a stat-dirty
    // index, or interpret HEAD as a filename.
    let mut diff = vec![
        "-c",
        "diff.autoRefreshIndex=false",
        "-c",
        "diff.relative=false",
        "diff",
        "--numstat",
        "-z",
    ];
    if !unborn {
        diff.push(if branch.is_some() { reference } else { "HEAD" });
    }
    diff.push("--");
    let numstat = git(cwd, &diff)?;
    drop(permit);
    #[cfg(test)]
    if let Some(change) = tests::AFTER_DIFF.take() {
        change(cwd);
    }
    let mut files = parse_status(&status);
    let stats = parse_numstat(&numstat);
    for file in &mut files {
        if let Some(&(added, removed)) = stats.get(&file.path) {
            (file.added, file.removed) = (added, removed);
        } else if file.status == '?' && !cwd.is_remote() {
            file.added = count_lines(&top.join(&file.path));
            file.removed = Some(0);
        }
    }
    Some(GitSnapshot { branch, files })
}

/// Untracked files' line counts, so each poll only reads files that changed.
static LINE_COUNTS: FileCache<Option<u64>> = FileCache::new(16_384);

fn count_lines(path: &Path) -> Option<u64> {
    count_lines_in(&LINE_COUNTS, path)
}

fn count_lines_in(cache: &FileCache<Option<u64>>, path: &Path) -> Option<u64> {
    const LIMIT: u64 = 4 * 1024 * 1024;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    let stamp = Stamp::from_metadata(&meta);
    if let Some(count) = cache.get(path, stamp) {
        return count;
    }
    // An unreadable file is not cached: it may become readable unchanged.
    let bytes = std::fs::read(path).ok()?;
    let count = (!bytes.contains(&0)).then(|| {
        let newlines = bytes.iter().filter(|&&b| b == b'\n').count() as u64;
        newlines + u64::from(!bytes.is_empty() && !bytes.ends_with(b"\n"))
    });
    cache.insert(path, stamp, count);
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        pub(super) static BEFORE_INDEX: std::cell::Cell<Option<Box<dyn FnOnce()>>> =
            const { std::cell::Cell::new(None) };
        pub(super) static AFTER_DIFF: std::cell::Cell<Option<fn(&Folder)>> =
            const { std::cell::Cell::new(None) };
    }

    #[test]
    fn blocked_index_validation_leaves_git_slots_available() {
        use std::sync::mpsc;
        use std::time::Duration;

        let Some(first) = super::super::tests::stat_dirty_repo("index-first") else {
            return;
        };
        let second = super::super::tests::stat_dirty_repo("index-second").unwrap();
        let third = super::super::tests::stat_dirty_repo("index-third").unwrap();
        let timeout = Duration::from_secs(10);
        let progress = std::thread::scope(|threads| {
            let (checking, blocked) = mpsc::channel();
            let mut releases = Vec::new();
            for top in [&first, &second] {
                let opened = top.at(top.join("child"));
                std::fs::create_dir(opened.path()).unwrap();
                let (release, wait) = mpsc::channel::<()>();
                releases.push(release);
                let checking = checking.clone();
                threads.spawn(move || {
                    // Let discovery through; block only the leader's pre-scan check.
                    BEFORE_INDEX.set(Some(Box::new(move || {
                        BEFORE_INDEX.set(Some(Box::new(move || {
                            checking.send(()).unwrap();
                            let _ = wait.recv();
                        })));
                    })));
                    assert!(snapshot(&opened).is_some());
                });
            }
            for _ in 0..2 {
                blocked.recv_timeout(timeout).unwrap();
            }
            let (done, finished) = mpsc::channel();
            let third = &third;
            threads.spawn(move || {
                let _ = done.send(snapshot(third));
            });
            let progress = finished.recv_timeout(timeout);
            drop(releases);
            progress
        });
        for top in [first, second, third] {
            std::fs::remove_dir_all(top.path()).unwrap();
        }
        let result = progress.expect("an unrelated inventory must not wait for index metadata");
        assert_eq!(result.unwrap().files.len(), 2);
    }

    fn init_nested(cwd: &Folder) {
        super::super::run(cwd, &["init", "-q", "-b", "nested"]).unwrap();
    }

    #[test]
    fn changed_root_after_diff_discards_the_parent_inventory() {
        let Some(top) = super::super::tests::stat_dirty_repo("after-diff") else {
            return;
        };
        let opened = top.at(top.join("child"));
        std::fs::create_dir(opened.path()).unwrap();
        std::fs::write(opened.join("inside.txt"), "inside\n").unwrap();
        AFTER_DIFF.set(Some(init_nested));
        let read = observe(&opened, None).unwrap();
        let nested = super::super::toplevel(&opened).unwrap();
        std::fs::remove_dir_all(top.path()).unwrap();
        assert_eq!(read.top, nested);
        let snapshot = read.snapshot.unwrap();
        assert_eq!(snapshot.branch.as_deref(), Some("nested"));
        assert_eq!(snapshot.files.len(), 1);
        assert_eq!(snapshot.files[0].path, "inside.txt");
    }

    // Hold the worktree until the reader has picked its flight, then change
    // its identity. An equal scope joins us; a different one queues behind us.
    fn change_during_wait(opened: &Folder, join: bool, change: impl FnOnce()) -> Observation {
        let top = super::super::toplevel(opened).unwrap();
        let key = Worktree(top.clone(), inventory_backend(opened));
        let held = if join { top.clone() } else { opened.clone() };
        std::thread::scope(|threads| {
            let mut reader = None;
            INVENTORIES.read(key.clone(), held, None, |_permit| {
                let (selected, joined) = std::sync::mpsc::channel();
                INVENTORIES.release_on_request(key, top, selected);
                reader = Some(threads.spawn(|| observe(opened, None)));
                joined
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .unwrap();
                change();
                Some(Arc::default())
            });
            reader.unwrap().join().unwrap().unwrap()
        })
    }

    #[test]
    fn queued_child_rechecks_index_before_scanning_an_unborn_ancestor() {
        let Some(top) = super::super::tests::stat_dirty_repo("queued-index") else {
            return;
        };
        super::super::run(&top, &["symbolic-ref", "HEAD", "refs/heads/unborn"]).unwrap();
        let opened = top.at(top.join("child"));
        std::fs::create_dir(opened.path()).unwrap();
        std::fs::write(opened.join("inside.txt"), "inside\n").unwrap();
        let read = change_during_wait(&opened, false, || {
            std::fs::remove_file(top.join(".git/index")).unwrap();
        });
        std::fs::remove_dir_all(top.path()).unwrap();
        let snapshot = read.snapshot.unwrap();
        assert_eq!(snapshot.files.len(), 1);
        assert_eq!(snapshot.files[0].path, "child/inside.txt");
    }

    #[test]
    fn joined_child_rediscovers_its_own_new_root() {
        let Some(top) = super::super::tests::stat_dirty_repo("joined-root") else {
            return;
        };
        let opened = top.at(top.join("child"));
        std::fs::create_dir(opened.path()).unwrap();
        let read = change_during_wait(&opened, true, || init_nested(&opened));
        let nested = super::super::toplevel(&opened).unwrap();
        std::fs::remove_dir_all(top.path()).unwrap();
        assert_eq!(read.top, nested);
        assert_eq!(read.snapshot.unwrap().branch.as_deref(), Some("nested"));
    }

    #[test]
    fn symbolic_tag_head_displays_short_name_and_counts_staged_changes() {
        let Some(top) = super::super::tests::stat_dirty_repo("symbolic-tag") else {
            return;
        };
        super::super::run(&top, &["update-ref", "refs/tags/v1", "HEAD"]).unwrap();
        super::super::run(&top, &["symbolic-ref", "HEAD", "refs/tags/v1"]).unwrap();
        super::super::run(&top, &["add", "edit.txt"]).unwrap();
        let result = snapshot(&top);
        std::fs::remove_dir_all(top.path()).unwrap();
        let result = result.unwrap();
        assert_eq!(result.branch.as_deref(), Some("v1"));
        let edit = result.files.iter().find(|f| f.path == "edit.txt").unwrap();
        assert_eq!((edit.added, edit.removed), (Some(2), Some(1)));
    }

    #[test]
    fn unindexed_ancestor_limits_automatic_inventory_to_the_open_folder() {
        let top = Folder::here(
            std::env::temp_dir().join(format!("gpui-ancestor-{}", std::process::id())),
        );
        let opened = top.at(top.join("opened"));
        std::fs::create_dir_all(opened.path()).unwrap();
        super::super::run(&top, &["init", "-q", "-b", "main"]).unwrap();
        std::fs::write(top.join("outside.txt"), "outside\n").unwrap();
        std::fs::write(opened.join("new.txt"), "one\ntwo\n").unwrap();
        let scoped = snapshot(&opened).unwrap();
        let whole = snapshot(&top).unwrap();
        std::fs::remove_dir_all(top.path()).unwrap();
        assert_eq!(scoped.files.len(), 1);
        assert_eq!(scoped.files[0].path, "opened/new.txt");
        assert_eq!(scoped.files[0].added, Some(2));
        assert_eq!(whole.files.len(), 2);
    }

    #[test]
    fn separate_git_dir_scopes_only_until_the_index_exists() {
        let base = std::env::temp_dir().join(format!(
            "gpui-separate-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let top = Folder::here(base.join("repo"));
        let opened = top.at(top.join("opened"));
        std::fs::create_dir_all(opened.path()).unwrap();
        super::super::run(&top, &["init", "-q", "--separate-git-dir", "../meta"]).unwrap();
        std::fs::write(top.join("outside.txt"), "outside\n").unwrap();
        std::fs::write(opened.join("new.txt"), "inside\n").unwrap();
        let scoped = snapshot(&opened).unwrap();
        super::super::run(&opened, &["add", "new.txt"]).unwrap();
        let indexed = snapshot(&opened).unwrap();
        std::fs::remove_dir_all(base).unwrap();
        assert_eq!(scoped.files.len(), 1);
        assert_eq!(scoped.files[0].path, "opened/new.txt");
        assert_eq!(indexed.files.len(), 2);
        assert!(indexed.files.iter().any(|f| f.path == "outside.txt"));
    }

    #[test]
    fn detached_inventory_uses_the_opened_folder_and_portable_git_queries() {
        let Some(top) = super::super::tests::stat_dirty_repo("detached") else {
            return;
        };
        super::super::run(&top, &["checkout", "-q", "--detach", "HEAD"]).unwrap();
        let (machine, heard) = super::super::tests::played_machine(true);
        let opened = Folder::on(machine, top.join("nested"));
        std::fs::create_dir(opened.path()).unwrap();
        let detached = snapshot(&opened).unwrap();
        std::fs::remove_dir_all(top.path()).unwrap();
        assert_eq!(detached.branch, None);
        assert_eq!(detached.files.len(), 2);
        let edit = detached
            .files
            .iter()
            .find(|f| f.path == "edit.txt")
            .unwrap();
        assert_eq!((edit.added, edit.removed), (Some(2), Some(1)));
        for exec in heard.lock().unwrap().iter() {
            assert_eq!(exec["cwd"], opened.to_string_lossy().as_ref());
            assert_eq!(exec["argv"][0], "git");
            assert!(
                !exec["argv"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|arg| arg == "--show-current")
            );
        }
    }

    #[test]
    fn committed_monorepo_shares_inventory_and_counts_from_the_root() {
        let Some(top) = super::super::tests::stat_dirty_repo("monorepo") else {
            return;
        };
        let folder = top.at(top.join("nested"));
        std::fs::create_dir(folder.path()).unwrap();
        let nested = snapshot(&folder).unwrap();
        let full = snapshot(&top).unwrap();
        std::fs::remove_dir_all(top.path()).unwrap();
        assert_eq!(nested, full);
        assert_eq!(nested.files.len(), 2);
    }

    #[test]
    fn untracked_line_counts_are_cached_by_mtime_and_len() {
        use std::time::{Duration, SystemTime};
        let path = std::env::temp_dir().join(format!("gentle-git-lines-{}", std::process::id()));
        let set_mtime = |secs: u64| {
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
                .unwrap();
        };
        let cache = FileCache::new(8);
        std::fs::write(&path, "a\nb\nc").unwrap();
        set_mtime(5_000_000);
        assert_eq!(count_lines_in(&cache, &path), Some(3));

        // Same mtime and length: served from the cache, not re-read.
        std::fs::write(&path, "abcd\n").unwrap();
        set_mtime(5_000_000);
        assert_eq!(count_lines_in(&cache, &path), Some(3));

        set_mtime(5_000_001);
        assert_eq!(count_lines_in(&cache, &path), Some(1));

        std::fs::write(&path, "a\0b\n").unwrap();
        assert_eq!(count_lines_in(&cache, &path), None);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_tag_named_head_does_not_hide_staged_line_counts() {
        let Some(top) = super::super::tests::stat_dirty_repo("head-tag") else {
            return;
        };
        super::super::run(&top, &["update-ref", "refs/tags/HEAD", "HEAD"]).unwrap();
        super::super::run(&top, &["add", "edit.txt"]).unwrap();
        let result = snapshot(&top);
        std::fs::remove_dir_all(top.path()).unwrap();
        let result = result.unwrap();
        assert_eq!(result.branch.as_deref(), Some("main"));
        let edit = result.files.iter().find(|f| f.path == "edit.txt").unwrap();
        assert_eq!((edit.added, edit.removed), (Some(2), Some(1)));
    }

    #[test]
    fn snapshot_distinguishes_head_from_a_filename() {
        let Some(dir) = super::super::tests::stat_dirty_repo("head-file") else {
            return;
        };
        std::fs::write(dir.join("HEAD"), "new\n").unwrap();
        let result = snapshot(&dir);
        let _ = std::fs::remove_dir_all(dir.path());
        let snapshot = result.unwrap();
        assert!(
            snapshot
                .files
                .iter()
                .any(|f| f.path == "HEAD" && f.status == '?')
        );
    }

    /// The Files tab polls `snapshot` every few seconds: it must not rewrite
    /// `.git/index` (and take `index.lock`) under the user's own git.
    #[test]
    fn snapshot_leaves_a_stat_dirty_index_unwritten() {
        let Some(dir) = super::super::tests::stat_dirty_repo("snapshot") else {
            return;
        };
        let index = std::fs::read(dir.join(".git/index")).unwrap();

        let snapshot = snapshot(&dir).unwrap();

        let unchanged = std::fs::read(dir.join(".git/index")).unwrap() == index;
        let _ = std::fs::remove_dir_all(dir.path());
        assert_eq!(snapshot.branch.as_deref(), Some("main"));
        let files: Vec<_> = snapshot
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.status, f.added, f.removed))
            .collect();
        assert_eq!(
            files,
            vec![
                ("edit.txt", 'M', Some(2), Some(1)),
                ("new.txt", '?', Some(1), Some(0)),
            ]
        );
        assert!(unchanged, "snapshot rewrote .git/index");
    }
}
