//! Coordinate blocking background reads, never explicit user Git commands.
use super::{Folder, GitSnapshot};
use gentle_core::backend::Backend;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Worktree(pub Folder, pub Option<Backend>);

type Answer = Option<Arc<GitSnapshot>>;

type Key = (Worktree, Folder);

#[derive(Default)]
struct Flight {
    started: OnceLock<Instant>,
    answer: OnceLock<Answer>,
}

#[derive(Default)]
struct State {
    reserved: HashSet<Worktree>,
    active: usize,
    latest: HashMap<Key, Arc<Flight>>,
    #[cfg(test)]
    release_on_request: HashMap<Key, std::sync::mpsc::Sender<()>>,
}

#[derive(Default)]
pub(super) struct Pool {
    state: Mutex<State>,
    capacity: Condvar,
}

impl Pool {
    /// Keep the earlier read open until the next consumer has picked a flight.
    #[cfg(test)]
    pub(super) fn release_on_request(
        &self,
        root: Worktree,
        scope: Folder,
        release: std::sync::mpsc::Sender<()>,
    ) {
        self.state
            .lock()
            .unwrap()
            .release_on_request
            .insert((root, scope), release);
    }

    #[cfg(test)]
    pub(super) fn read(
        &self,
        root: Worktree,
        scope: Folder,
        after: Option<Instant>,
        scan: impl FnOnce(GitPermit<'_>) -> Answer,
    ) -> (Instant, Answer) {
        self.read_validated(root, scope, after, || Some(()), scan)
    }

    /// A freshness barrier after a scan started needs a successor. Requests
    /// arriving before that successor starts share it and its start time.
    pub(super) fn read_validated(
        &self,
        root: Worktree,
        scope: Folder,
        after: Option<Instant>,
        mut validate: impl FnMut() -> Option<()>,
        scan: impl FnOnce(GitPermit<'_>) -> Answer,
    ) -> (Instant, Answer) {
        let key = (root, scope);
        let flight = {
            let mut state = self.state.lock().unwrap();
            let current = state.latest.entry(key.clone()).or_default();
            if let (Some(after), Some(start)) = (after, current.started.get())
                && *start < after
            {
                *current = Arc::default();
            }
            let joined = current.clone();
            #[cfg(test)]
            if let Some(release) = state.release_on_request.remove(&key) {
                let _ = release.send(());
            }
            joined
        };
        let answer = flight
            .answer
            .get_or_init(|| {
                let _release = Release {
                    pool: self,
                    key: &key,
                    flight: &flight,
                };
                // Reserve only this worktree so another scope cannot overtake
                // us while index metadata blocks or we wait for capacity again.
                let mut state = self.state.lock().unwrap();
                while state.reserved.contains(&key.0) {
                    state = self.capacity.wait(state).unwrap();
                }
                state.reserved.insert(key.0.clone());
                let mut reservation = Reservation {
                    pool: self,
                    root: &key.0,
                    admitted: false,
                };
                loop {
                    while state.active >= 2 {
                        state = self.capacity.wait(state).unwrap();
                    }
                    drop(state);
                    let checking = Instant::now();
                    if validate().is_none() {
                        flight.started.get_or_init(|| checking);
                        return None;
                    }
                    state = self.state.lock().unwrap();
                    // A competing scan may have taken the last slot. Never
                    // carry a successful check across another capacity wait.
                    if state.active < 2 {
                        state.active += 1;
                        reservation.admitted = true;
                        flight.started.get_or_init(Instant::now);
                        break;
                    }
                }
                drop(state);
                let result = scan(GitPermit {
                    _reservation: reservation,
                })?;
                validate()?;
                Some(result)
            })
            .clone();
        (
            *flight.started.get().expect("a completed scan has started"),
            answer,
        )
    }
}

/// Drop after the last Git command, before potentially blocking file reads.
pub(super) struct GitPermit<'a> {
    _reservation: Reservation<'a>,
}

struct Reservation<'a> {
    pool: &'a Pool,
    root: &'a Worktree,
    admitted: bool,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        let mut state = self.pool.state.lock().unwrap();
        state.reserved.remove(self.root);
        if self.admitted {
            state.active -= 1;
        }
        self.pool.capacity.notify_all();
    }
}

// Keep sharing the flight through file reads. Never remove a newer request
// that arrived after this scan started.
struct Release<'a> {
    pool: &'a Pool,
    key: &'a Key,
    flight: &'a Arc<Flight>,
}

impl Drop for Release<'_> {
    fn drop(&mut self) {
        let mut state = self.pool.state.lock().unwrap();
        if state
            .latest
            .get(self.key)
            .is_some_and(|next| Arc::ptr_eq(next, self.flight))
        {
            state.latest.remove(self.key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn thirty_tabs_share_one_inventory_per_tree_with_two_active_globally() {
        let pool = Pool::default();
        let gate = Mutex::new(());
        let (started, running) = mpsc::channel();
        let runs = AtomicUsize::new(0);
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        std::thread::scope(|threads| {
            let hold = gate.lock().unwrap();
            for n in 0..30 {
                let path = Folder::here(format!("tree-{}", n % 10));
                let key = Worktree(path.clone(), Some(Backend::Local));
                let (selected, joined) = mpsc::channel();
                pool.release_on_request(key.clone(), path.clone(), selected);
                let (pool, gate, runs, active, peak) = (&pool, &gate, &runs, &active, &peak);
                let started = started.clone();
                threads.spawn(move || {
                    let snapshot = pool
                        .read(key, path.clone(), None, |_permit| {
                            runs.fetch_add(1, Ordering::SeqCst);
                            peak.fetch_max(
                                active.fetch_add(1, Ordering::SeqCst) + 1,
                                Ordering::SeqCst,
                            );
                            started.send(()).unwrap();
                            drop(gate.lock().unwrap());
                            active.fetch_sub(1, Ordering::SeqCst);
                            Some(Arc::new(GitSnapshot {
                                branch: Some(path.display().to_string()),
                                files: vec![],
                            }))
                        })
                        .1
                        .unwrap();
                    assert_eq!(snapshot.branch.as_deref(), path.to_str());
                });
                joined.recv_timeout(Duration::from_secs(10)).unwrap();
            }
            // All callers picked flights; both slots must be in use before any scan finishes.
            for _ in 0..2 {
                running.recv_timeout(Duration::from_secs(10)).unwrap();
            }
            drop(hold);
        });
        assert_eq!(runs.into_inner(), 10);
        assert_eq!(peak.into_inner(), 2);
    }

    #[test]
    fn blocked_line_counts_release_git_slots_but_keep_the_shared_answer() {
        let pool = Pool::default();
        let (counting, blocked) = mpsc::channel();
        let timeout = Duration::from_secs(10);
        std::thread::scope(|threads| {
            let mut leaders = Vec::new();
            let mut releases = Vec::new();
            for name in ["first", "second"] {
                let (release, wait) = mpsc::channel();
                releases.push(release);
                let counting = counting.clone();
                let pool = &pool;
                leaders.push(threads.spawn(move || {
                    let path = Folder::here(name);
                    let root = Worktree(path.clone(), Some(Backend::Local));
                    pool.read(root, path, None, |permit| {
                        drop(permit);
                        counting.send(()).unwrap();
                        wait.recv().unwrap();
                        Some(Arc::default())
                    })
                }));
            }
            for _ in 0..2 {
                blocked.recv_timeout(timeout).unwrap();
            }

            let path = Folder::here("first");
            let root = Worktree(path.clone(), Some(Backend::Local));
            let (selected, joined) = mpsc::channel();
            pool.release_on_request(root.clone(), path.clone(), selected);
            let follower = threads.spawn(|| pool.read(root, path, None, |_permit| None));
            joined.recv_timeout(timeout).unwrap();

            let (started, running) = mpsc::channel();
            let pool = &pool;
            threads.spawn(move || {
                let path = Folder::here("third");
                let root = Worktree(path.clone(), Some(Backend::Local));
                pool.read(root, path, None, |_permit| {
                    started.send(()).unwrap();
                    None
                });
            });
            let progress = running.recv_timeout(timeout);
            for release in releases {
                release.send(()).unwrap();
            }
            progress.expect("an unrelated Git inventory must not wait for line counts");
            let (start, answer) = leaders.remove(0).join().unwrap();
            let (joined_start, shared) = follower.join().unwrap();
            assert_eq!(start, joined_start);
            assert!(Arc::ptr_eq(&answer.unwrap(), &shared.unwrap()));
        });
    }

    #[test]
    fn writes_during_a_scan_share_one_successor_instead_of_the_stale_read() {
        let pool = Pool::default();
        let path = Folder::here("repo");
        let key = Worktree(path.clone(), Some(Backend::Local));
        let gate = Mutex::new(());
        let (started, running) = mpsc::channel();
        let scans = AtomicUsize::new(0);
        std::thread::scope(|threads| {
            let hold = gate.lock().unwrap();
            threads.spawn(|| {
                let first = pool.read(key.clone(), path.clone(), None, |_permit| {
                    started.send(()).unwrap();
                    drop(gate.lock().unwrap());
                    None
                });
                assert!(first.1.is_none());
            });
            running.recv_timeout(Duration::from_secs(10)).unwrap();
            let after = Instant::now();
            for _ in 0..3 {
                let (selected, joined) = mpsc::channel();
                pool.release_on_request(key.clone(), path.clone(), selected);
                let (pool, key, path, scans) = (&pool, key.clone(), path.clone(), &scans);
                threads.spawn(move || {
                    let next = pool.read(key, path, Some(after), |_permit| {
                        scans.fetch_add(1, Ordering::SeqCst);
                        Some(Arc::default())
                    });
                    assert!(next.1.is_some());
                });
                joined.recv_timeout(Duration::from_secs(10)).unwrap();
            }
            drop(hold);
        });
        assert_eq!(scans.into_inner(), 1);
    }

    #[test]
    fn failed_inventory_is_not_clean_and_does_not_prevent_a_fresh_read() {
        let pool = Pool::default();
        let path = Folder::here("repo");
        let key = Worktree(path.clone(), Some(Backend::Local));
        assert!(
            pool.read(key.clone(), path.clone(), None, |_permit| None)
                .1
                .is_none()
        );
        assert_eq!(
            pool.read(key, path, None, |_permit| Some(Arc::default())).1,
            Some(Arc::default())
        );
    }
}
