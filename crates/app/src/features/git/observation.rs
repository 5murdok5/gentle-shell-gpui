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
    active: HashSet<Worktree>,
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

    /// A freshness barrier after a scan started needs a successor. Requests
    /// arriving before that successor starts share it and its start time.
    pub(super) fn read(
        &self,
        root: Worktree,
        scope: Folder,
        after: Option<Instant>,
        scan: impl FnOnce() -> Answer,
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
                let mut state = self.state.lock().unwrap();
                while state.active.len() >= 2 || state.active.contains(&key.0) {
                    state = self.capacity.wait(state).unwrap();
                }
                state.active.insert(key.0.clone());
                flight.started.get_or_init(Instant::now);
                drop(state);
                let _release = Release {
                    pool: self,
                    key: &key,
                    flight: &flight,
                };
                scan()
            })
            .clone();
        (
            *flight.started.get().expect("a completed scan has started"),
            answer,
        )
    }
}

// Release the slot even on an interrupted read. Never remove a newer
// request that arrived after this scan started.
struct Release<'a> {
    pool: &'a Pool,
    key: &'a Key,
    flight: &'a Arc<Flight>,
}

impl Drop for Release<'_> {
    fn drop(&mut self) {
        let mut state = self.pool.state.lock().unwrap();
        state.active.remove(&self.key.0);
        if state
            .latest
            .get(self.key)
            .is_some_and(|next| Arc::ptr_eq(next, self.flight))
        {
            state.latest.remove(self.key);
        }
        self.pool.capacity.notify_all();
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
                        .read(key, path.clone(), None, || {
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
                let first = pool.read(key.clone(), path.clone(), None, || {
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
                    let next = pool.read(key, path, Some(after), || {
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
            pool.read(key.clone(), path.clone(), None, || None)
                .1
                .is_none()
        );
        assert_eq!(
            pool.read(key, path, None, || Some(Arc::default())).1,
            Some(Arc::default())
        );
    }
}
