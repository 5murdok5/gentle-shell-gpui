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
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::Duration;

    #[test]
    fn thirty_tabs_share_one_inventory_per_tree_with_two_active_globally() {
        let pool = Pool::default();
        let start = Barrier::new(30);
        let runs = AtomicUsize::new(0);
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        std::thread::scope(|threads| {
            for n in 0..30 {
                let path = Folder::here(format!("tree-{}", n % 10));
                let key = Worktree(path.clone(), Some(Backend::Local));
                let (pool, start, runs, active, peak) = (&pool, &start, &runs, &active, &peak);
                threads.spawn(move || {
                    start.wait();
                    let snapshot = pool
                        .read(key, path.clone(), None, || {
                            runs.fetch_add(1, Ordering::SeqCst);
                            peak.fetch_max(
                                active.fetch_add(1, Ordering::SeqCst) + 1,
                                Ordering::SeqCst,
                            );
                            std::thread::sleep(Duration::from_millis(100));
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
            }
        });
        assert_eq!(runs.into_inner(), 10);
        assert_eq!(peak.into_inner(), 2);
    }

    #[test]
    fn writes_during_a_scan_share_one_successor_instead_of_the_stale_read() {
        let pool = Pool::default();
        let path = Folder::here("repo");
        let key = Worktree(path.clone(), Some(Backend::Local));
        let start = Barrier::new(4);
        let scans = AtomicUsize::new(0);
        std::thread::scope(|threads| {
            threads.spawn(|| {
                let first = pool.read(key.clone(), path.clone(), None, || {
                    start.wait();
                    std::thread::sleep(Duration::from_millis(100));
                    None
                });
                assert!(first.1.is_none());
            });
            for _ in 0..3 {
                threads.spawn(|| {
                    start.wait();
                    let next = pool.read(key.clone(), path.clone(), Some(Instant::now()), || {
                        scans.fetch_add(1, Ordering::SeqCst);
                        Some(Arc::default())
                    });
                    assert!(next.1.is_some());
                });
            }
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
