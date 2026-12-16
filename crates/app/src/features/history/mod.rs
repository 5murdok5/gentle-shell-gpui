//! The Git pane: a repository's commits as a graph, with their authors,
//! refs and changes, and the actions on them (fetch, pull, push, branches,
//! tags, stash, checkout, cherry-pick, revert, reset, rewording HEAD,
//! remotes, Git LFS), in a pane of its own.
//!
//! `git::history` reads the commits; `gentle_core::git::log` parses them and
//! lays out the graph's lanes; `graph` paints them; `view` renders the pane;
//! `ops` runs the actions and the prompts and confirmations they need.

mod avatars;
mod contributions;
mod graph;
mod ops;
mod view;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use gentle_core::git::activity::{Activity, activity, count_days, local_day};
use gentle_core::git::ops::{CommitFile, PullMode};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;

use crate::features::git::{self, Commit, Folder, Graph, History, Scope};
use crate::platform::ides;
use crate::shared::language;

/// Commits read at first, and how many more "Earlier history" adds.
const PAGE: usize = 200;

/// One row of the list.
#[derive(Clone, Copy)]
enum Line {
    /// The work tree has changes on top of HEAD.
    Uncommitted,
    /// A commit by its index in the loaded history.
    Commit(usize, usize),
    /// Older commits not loaded yet, by count.
    Earlier(usize),
}

/// The selected commit's message and changed files, read when it is picked.
struct Detail {
    hash: String,
    /// `None` while reading.
    message: Option<String>,
    files: Option<Rc<Vec<CommitFile>>>,
}

/// The last action's outcome, shown in the footer until the next one.
enum Outcome {
    Done(String),
    Failed(String),
}

/// What the activity strip shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    /// This repository's commits.
    Repository,
    /// The user's GitHub contribution calendar.
    GitHub,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum GraphMode {
    Smart,
    FirstParent,
    Full,
}

impl GraphMode {
    const ALL: [Self; 3] = [Self::Smart, Self::FirstParent, Self::Full];

    /// The text key its button and menu rows show.
    fn label_key(self) -> &'static str {
        match self {
            Self::Smart => "history.mode.smart",
            Self::FirstParent => "history.mode.first_parent",
            Self::Full => "history.mode.full",
        }
    }
}

pub struct OpenFullHistory(pub PathBuf, pub Scope);

/// Return from the integrated history to a section of the same Git dock.
#[derive(Clone, Copy)]
pub(crate) enum GitSection {
    Changes,
    Branches,
}

/// The integrated history's folder name was clicked: the owner lets the user
/// pick another folder, as the Changes and Branches header does.
pub(crate) struct ChooseGitFolder;

pub struct HistoryView {
    /// The repository, here or on another machine (a remote tab's).
    toplevel: Folder,
    scope: Scope,
    mode: GraphMode,
    docked: bool,
    integrated_git: bool,
    expanded_merges: HashSet<String>,
    folded_counts: HashMap<String, usize>,
    limit: usize,
    /// `None` until the first read, `Some(None)` outside a repository.
    history: Option<Option<History>>,
    commits: Rc<Vec<Commit>>,
    graph: Rc<Graph>,
    lines: Rc<Vec<Line>>,
    /// Commit rows in `lines`, counted when they are laid out.
    matched: usize,
    selected: Option<String>,
    detail: Option<Detail>,
    loading: bool,
    /// Wall clock of the last read, Unix ms, for relative times.
    now_ms: i64,
    scroll: UniformListScrollHandle,
    /// The selected commit's detail card, under its own scrollbar.
    detail_scroll: ScrollHandle,
    /// The pane's width in the last frame: narrow panes drop columns.
    width: Rc<Cell<f32>>,
    /// Lane count measured from the last painted viewport, not the full log.
    visible_lanes: Rc<Cell<usize>>,
    /// Stable lane columns and a shared horizontal position for the sidebar.
    dock_lanes: Vec<usize>,
    graph_pan: f32,
    focus: FocusHandle,
    /// Narrows the loaded commits by subject, author, hash or ref.
    filter: Entity<InputState>,
    query: String,
    pull_mode: PullMode,
    /// The action running, as the footer says it: the text key of
    /// [`language::text`]'s name for it ("history.op.pulling").
    busy: Option<&'static str>,
    outcome: Option<Outcome>,
    prompt: Option<ops::Prompt>,
    /// Git LFS is installed; its commands show in the ⋯ menu.
    lfs: bool,
    /// Code editors installed, for "Open in …".
    ides: Rc<Vec<ides::Installed>>,
    /// What the activity strip shows.
    activity_source: Source,
    /// This repository's commits per local day; `None` until read.
    repo_days: Option<Rc<Vec<(i64, u32)>>>,
    /// The user's GitHub calendar: `None` until asked for, else what came
    /// back (or why it didn't).
    github: Option<Result<Rc<contributions::Contributions>, String>>,
    github_loading: bool,
    /// The strip, laid out from the shown source.
    activity: Option<Rc<Activity>>,
    /// The local UTC offset (seconds), for the strip's days.
    offset: i64,
    /// Why it shows nothing for the focused tab (docked, while that tab
    /// follows another machine's session whose server can't run git).
    unavailable: Option<String>,
    _load: Task<()>,
    _detail: Task<()>,
    _activity: Task<()>,
    _github: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<OpenFullHistory> for HistoryView {}
impl EventEmitter<GitSection> for HistoryView {}
impl EventEmitter<ChooseGitFolder> for HistoryView {}

impl Focusable for HistoryView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl HistoryView {
    /// `cwd` is any folder inside the repository.
    pub fn new(cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_mode(Folder::here(cwd), false, None, window, cx)
    }

    /// Docked in the sidebar; `cwd` may be on another machine.
    pub fn new_docked(cwd: Folder, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_mode(cwd, true, None, window, cx)
    }

    /// Docked in the sidebar, starting with the scope and graph mode it last
    /// showed for that repository.
    pub(crate) fn new_docked_chosen(
        cwd: Folder,
        scope: Scope,
        mode: GraphMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_mode(cwd, true, Some((scope, mode)), window, cx)
    }

    /// The scope and graph mode this view shows.
    pub(crate) fn choice(&self) -> (Scope, GraphMode) {
        (self.scope.clone(), self.mode)
    }

    /// Show `reason` instead of the history, or it again with `None`.
    pub(crate) fn set_unavailable(&mut self, reason: Option<String>, cx: &mut Context<Self>) {
        if self.unavailable != reason {
            self.unavailable = reason;
            cx.notify();
        }
    }

    pub(crate) fn set_integrated_git(&mut self, integrated: bool, cx: &mut Context<Self>) {
        if self.integrated_git != integrated {
            self.integrated_git = integrated;
            cx.notify();
        }
    }

    fn with_mode(
        cwd: Folder,
        docked: bool,
        choice: Option<(Scope, GraphMode)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(language::text(cx, "history.filter.placeholder"))
        });
        let subscriptions = vec![
            cx.subscribe(&filter, |this, input, event, cx| {
                if let InputEvent::Change = event {
                    this.query = input.read(cx).value().trim().to_lowercase();
                    this.relayout();
                    cx.notify();
                }
            }),
            // A picture arrived: the rows showing its author redraw.
            cx.observe_global::<avatars::Avatars>(|_, cx| cx.notify()),
            // A language chosen later: the filter keeps the prompt it was made
            // with until it is given the new one.
            cx.observe_global_in::<language::InterfaceLanguage>(window, |this, window, cx| {
                this.refresh_placeholder(window, cx)
            }),
        ];
        let (scope, mode) = choice.unwrap_or((Scope::Head, GraphMode::Full));
        let mut this = Self {
            toplevel: cwd.clone(),
            scope,
            mode,
            docked,
            integrated_git: false,
            expanded_merges: HashSet::new(),
            folded_counts: HashMap::new(),
            limit: PAGE,
            history: None,
            commits: Rc::new(Vec::new()),
            graph: Rc::new(Graph::default()),
            lines: Rc::new(Vec::new()),
            matched: 0,
            selected: None,
            detail: None,
            loading: false,
            now_ms: 0,
            scroll: UniformListScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            width: Rc::default(),
            visible_lanes: Rc::new(Cell::new(1)),
            dock_lanes: vec![0],
            graph_pan: 0.,
            focus: cx.focus_handle(),
            filter,
            query: String::new(),
            pull_mode: PullMode::default(),
            busy: None,
            outcome: None,
            prompt: None,
            lfs: false,
            ides: Rc::default(),
            activity_source: Source::Repository,
            repo_days: None,
            github: None,
            github_loading: false,
            activity: None,
            offset: 0,
            unavailable: None,
            _load: Task::ready(()),
            _detail: Task::ready(()),
            _activity: Task::ready(()),
            _github: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        cx.spawn(async move |this, cx| {
            let (lfs, ides) = cx
                .background_executor()
                .spawn(async move {
                    let lfs = git::toplevel(&cwd).is_some_and(|top| git::ops::lfs_available(&top));
                    (lfs, ides::detect())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.lfs = lfs;
                this.ides = Rc::new(ides);
                cx.notify();
            });
        })
        .detach();
        this
    }

    /// A language chosen later: the filter keeps the prompt it was made with
    /// until it is given the new one.
    fn refresh_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = language::text(cx, "history.filter.placeholder");
        self.filter.update(cx, |state, cx| {
            state.set_placeholder(placeholder, window, cx)
        });
        cx.notify();
    }

    /// The tab and pane label: `Git · <repository>`.
    pub fn title(&self) -> SharedString {
        match self.toplevel.file_name() {
            Some(name) => format!("Git · {}", name.to_string_lossy()).into(),
            None => "Git".into(),
        }
    }

    /// The loaded commits' subjects, newest first.
    #[cfg(test)]
    pub(crate) fn subjects(&self) -> Vec<String> {
        self.commits.iter().map(|c| c.subject.clone()).collect()
    }

    fn read(&self) -> Option<&History> {
        self.history.as_ref().and_then(|h| h.as_ref())
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let cwd = self.toplevel.clone();
        let scope = self.scope.clone();
        let limit = self.limit;
        let first_parent = self.mode == GraphMode::FirstParent;
        self.loading = true;
        self.read_activity(cx);
        self._load = cx.spawn(async move |this, cx| {
            let history = cx
                .background_executor()
                .spawn(async move {
                    let toplevel = git::toplevel(&cwd)?;
                    git::history_mode(&toplevel, &scope, limit, first_parent).map(|h| (toplevel, h))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.apply(history, cx);
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Read the history again, as the refresh button does, when it shows
    /// the repository at `toplevel` (here or on another machine): a Git
    /// action run elsewhere in the app may have moved it.
    pub(crate) fn reload_if_shows(&mut self, toplevel: &Folder, cx: &mut Context<Self>) {
        if self.toplevel == *toplevel {
            self.reload(cx);
        }
    }

    /// Read the last year's commits for the activity strip (and the GitHub
    /// calendar again, when it is shown: the reload button refreshes it).
    fn read_activity(&mut self, cx: &mut Context<Self>) {
        let cwd = self.toplevel.clone();
        self._activity = cx.spawn(async move |this, cx| {
            let (times, offset) = cx
                .background_executor()
                .spawn(async move {
                    let times = git::toplevel(&cwd).map(|top| git::activity(&top));
                    (times, crate::features::usage::local_offset_secs())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.offset = offset;
                this.repo_days = times.map(|times| Rc::new(count_days(&times, offset)));
                this.layout_activity();
                cx.notify();
            });
        });
        if self.activity_source == Source::GitHub && self.github.is_some() {
            self.read_github(cx);
        }
    }

    /// Read the user's GitHub contribution calendar.
    fn read_github(&mut self, cx: &mut Context<Self>) {
        let cwd = self.toplevel.clone();
        let github = self.read().and_then(|h| h.github.clone());
        // The read runs off the UI thread: its errors carry these words.
        let words = contributions::Words {
            no_account: language::text(cx, "history.error.no_github_account"),
            no_calendar_prefix: language::text(cx, "history.error.no_calendar_prefix"),
            no_account_prefix: language::text(cx, "history.error.no_account_prefix"),
            rate_limited: language::text(cx, "history.error.rate_limited"),
            offline: language::text(cx, "history.error.offline"),
        };
        self.github_loading = true;
        self._github = cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move {
                    let top = git::toplevel(&cwd).unwrap_or(cwd);
                    contributions::read(&top, github, &words)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.github_loading = false;
                this.github = Some(read.map(Rc::new));
                this.layout_activity();
                cx.notify();
            });
        });
    }

    /// Lay the strip out from the shown source.
    fn layout_activity(&mut self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let today = local_day(now, self.offset);
        let days = match self.activity_source {
            Source::Repository => self.repo_days.as_ref().map(|d| d.as_slice()),
            Source::GitHub => match &self.github {
                Some(Ok(calendar)) => Some(calendar.days.as_slice()),
                _ => None,
            },
        };
        self.activity = days.map(|days| Rc::new(activity(days, today)));
    }

    fn set_activity_source(&mut self, source: Source, cx: &mut Context<Self>) {
        if self.activity_source == source {
            return;
        }
        self.activity_source = source;
        if source == Source::GitHub && self.github.is_none() && !self.github_loading {
            self.read_github(cx);
        }
        self.layout_activity();
        cx.notify();
    }

    fn apply(&mut self, read: Option<(Folder, History)>, cx: &mut Context<Self>) {
        self.now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        let Some((toplevel, mut history)) = read else {
            self.history = Some(None);
            self.commits = Rc::new(Vec::new());
            self.graph = Rc::new(Graph::default());
            self.lines = Rc::new(Vec::new());
            self.detail = None;
            return;
        };
        self.toplevel = toplevel;
        self.scope = history.scope.clone();
        // The list reads the commits from `self.commits`; the rest of the
        // read stays in `self.history`.
        let commits = std::mem::take(&mut history.commits);
        self.history = Some(Some(history));
        self.show_commits(commits, cx);
        match &self.selected {
            Some(hash) if self.commits.iter().any(|c| &c.hash == hash) => {
                // The same commit, re-read: an action may have changed it.
                let hash = hash.clone();
                self.read_detail(hash, cx);
            }
            _ => {
                self.selected = None;
                self.detail = None;
            }
        }
    }

    /// List `commits` with their graph, and look up their authors' pictures.
    fn show_commits(&mut self, commits: Vec<Commit>, cx: &mut Context<Self>) {
        self.commits = Rc::new(commits);
        self.relayout();
        let github = self.read().and_then(|h| h.github.clone());
        let mut emails: Vec<&str> = self.commits.iter().map(|c| c.email.as_str()).collect();
        emails.sort_unstable();
        emails.dedup();
        avatars::request(emails, github, cx);
    }

    /// Rebuild the rows from the loaded commits and the filter.
    fn relayout(&mut self) {
        let Some(history) = self.read() else {
            self.lines = Rc::new(Vec::new());
            self.dock_lanes = vec![0];
            self.graph_pan = 0.;
            return;
        };
        let filtering = !self.query.is_empty();
        let dirty = history.dirty;
        let total = history.total;
        let (indices, graph, counts) = if self.mode == GraphMode::Smart && !filtering {
            let folded =
                gentle_core::git::log::folded_history(&self.commits, &self.expanded_merges);
            (folded.indices, folded.graph, folded.counts)
        } else {
            let graph = if self.mode == GraphMode::FirstParent {
                let mut projected = self.commits.as_ref().clone();
                for commit in &mut projected {
                    commit.parents.truncate(1);
                }
                gentle_core::git::log::layout(&projected)
            } else {
                gentle_core::git::log::layout(&self.commits)
            };
            ((0..self.commits.len()).collect(), graph, HashMap::new())
        };
        self.dock_lanes = if self.docked && !filtering {
            graph::all_lanes(&graph.rows)
        } else {
            vec![0]
        };
        self.graph = Rc::new(graph);
        self.folded_counts = counts;
        let mut lines = Vec::with_capacity(indices.len() + 2);
        if dirty && !self.commits.is_empty() && !filtering {
            lines.push(Line::Uncommitted);
        }
        lines.extend(
            indices
                .into_iter()
                .enumerate()
                .filter(|(_, i)| !filtering || self.commits[*i].matches(&self.query))
                .map(|(graph_index, i)| Line::Commit(i, graph_index)),
        );
        let earlier = total.saturating_sub(self.commits.len());
        if earlier > 0 && !filtering {
            lines.push(Line::Earlier(earlier));
        }
        self.matched = lines
            .iter()
            .filter(|l| matches!(l, Line::Commit(..)))
            .count();
        self.lines = Rc::new(lines);
    }

    fn filtering(&self) -> bool {
        !self.query.is_empty()
    }

    fn set_mode(&mut self, mode: GraphMode, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        let scope = if mode != GraphMode::Full && self.scope == Scope::All {
            Scope::Head
        } else {
            self.scope.clone()
        };
        self.show(scope, cx);
    }

    fn toggle_merge(&mut self, hash: String, cx: &mut Context<Self>) {
        if !self.expanded_merges.remove(&hash) {
            self.expanded_merges.insert(hash);
        }
        self.relayout();
        cx.notify();
    }

    pub(crate) fn show(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if scope == Scope::All {
            self.mode = GraphMode::Full;
        }
        self.expanded_merges.clear();
        self.scope = scope;
        self.graph_pan = 0.;
        self.limit = PAGE;
        self.selected = None;
        self.detail = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.reload(cx);
    }

    /// Show `PAGE` more commits. Only the commits after the loaded ones are
    /// read, from the commit the last read started at, and added only if they
    /// continue it; else (every ref, a moved tip) everything is read again.
    /// The rest of the last read (total, branches, upstream) stays.
    fn load_earlier(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.limit += PAGE;
        let Some(tip) = self.commits.first().map(|c| c.hash.clone()) else {
            self.reload(cx);
            return;
        };
        let top = self.toplevel.clone();
        let scope = self.scope.clone();
        let first_parent = self.mode == GraphMode::FirstParent;
        let skip = self.commits.len();
        let n = self.limit.saturating_sub(skip);
        self.loading = true;
        self._load = cx.spawn(async move |this, cx| {
            let page = cx
                .background_executor()
                .spawn(async move { git::earlier(&top, &scope, &tip, skip, n, first_parent) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                let commits = page
                    .and_then(|page| gentle_core::git::log::append_page(&this.commits, skip, page));
                match commits {
                    Some(commits) => this.show_commits(commits, cx),
                    None => this.reload(cx),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn select(&mut self, hash: String, cx: &mut Context<Self>) {
        if self.selected.as_ref() == Some(&hash) {
            self.selected = None;
            self.detail = None;
        } else {
            self.selected = Some(hash.clone());
            self.read_detail(hash, cx);
        }
        cx.notify();
    }

    fn selected_commit(&self) -> Option<&Commit> {
        let hash = self.selected.as_ref()?;
        self.commits.iter().find(|c| &c.hash == hash)
    }

    /// Read `hash`'s full message and changed files for the detail panel.
    fn read_detail(&mut self, hash: String, cx: &mut Context<Self>) {
        let Some(commit) = self.commits.iter().find(|c| c.hash == hash) else {
            return;
        };
        let parent = commit.parents.first().cloned();
        let top = self.toplevel.clone();
        self.detail = Some(Detail {
            hash: hash.clone(),
            message: None,
            files: None,
        });
        self._detail = cx.spawn(async move |this, cx| {
            let job_hash = hash.clone();
            let (message, files) = cx
                .background_executor()
                .spawn(async move {
                    let message = git::ops::message(&top, &job_hash).unwrap_or_default();
                    let files = git::ops::commit_files(&top, &job_hash, parent.as_deref());
                    (message, files)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(detail) = this.detail.as_mut().filter(|d| d.hash == hash) {
                    detail.message = Some(message);
                    detail.files = Some(Rc::new(files));
                    cx.notify();
                }
            });
        });
    }

    /// HEAD's commit selected and scrolled to, showing HEAD's history first
    /// when another branch is shown.
    fn jump_to_head(&mut self, cx: &mut Context<Self>) {
        if matches!(self.scope, Scope::Branch(_)) {
            self.show(Scope::Head, cx);
            return;
        }
        let Some(index) = self.commits.iter().position(|c| c.head) else {
            return;
        };
        let hash = self.commits[index].hash.clone();
        if let Some(row) = self
            .lines
            .iter()
            .position(|l| matches!(l, Line::Commit(i, _) if *i == index))
        {
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
        if self.selected.as_ref() != Some(&hash) {
            self.select(hash, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::WindowExt as _;

    use super::HistoryView;
    use crate::features::git::Folder;

    /// Another machine's repository, whose connection is already gone, so
    /// its reads end at once.
    fn gone_machine_repository() -> Folder {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        drop(listener.accept().unwrap());
        let connection =
            pi_rpc::remote::Connection::plain(pi_rpc::remote::Stream::Tcp(ours), "studio".into());
        let machine = crate::features::remote::Runner::over("studio", connection.unwrap());
        Folder::on(machine, "/home/me/app")
    }

    /// What would open here for another machine's repository (an agent, an
    /// editor) says why it doesn't, in a notification; its terminal is asked
    /// of that machine, in the repository's folder there, and a commit's
    /// file opens its diff read there, against the commit's first parent.
    #[gpui::test]
    fn what_opens_here_says_why_not_for_another_machines_repository(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::features::remote::{OpenDiff, OpenTerminal};
        use crate::shared::pane::OpenCommitDiff;
        use std::cell::RefCell;
        use std::rc::Rc;

        cx.update(gpui_kit::init);
        let asked: Rc<RefCell<Vec<OpenTerminal>>> = Rc::default();
        let seen = asked.clone();
        let diffs: Rc<RefCell<Vec<OpenDiff>>> = Rc::default();
        let seen_diffs = diffs.clone();
        let here: Rc<RefCell<Vec<OpenCommitDiff>>> = Rc::default();
        let seen_here = here.clone();
        cx.update(|cx| {
            cx.on_action(move |action: &OpenTerminal, _| seen.borrow_mut().push(action.clone()));
            cx.on_action(move |action: &OpenDiff, _| seen_diffs.borrow_mut().push(action.clone()));
            cx.on_action(move |action: &OpenCommitDiff, _| {
                seen_here.borrow_mut().push(action.clone())
            });
        });
        let there = gone_machine_repository();
        let repository = there.clone();
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |window, cx| {
                    gpui_kit::AppContext::new(cx, |cx| HistoryView::new_docked(there, window, cx))
                })
            })
            .unwrap();
        let cx = &mut gpui_kit::VisualTestContext::from_window(window, cx);
        cx.update(|window, cx| {
            let before = window.notifications(cx).len();
            view.update(cx, |view, cx| {
                view.commits = Rc::new(vec![gentle_core::git::log::Commit {
                    hash: "abc1234def".into(),
                    parents: vec!["0123456789".into()],
                    author: "T".into(),
                    email: "t@example.com".into(),
                    time: 0,
                    head: true,
                    refs: Vec::new(),
                    subject: "subject".into(),
                    coauthors: Vec::new(),
                    stat: None,
                }]);
                view.selected = Some("abc1234def".into());
                view.open_terminal(window, cx);
                view.explain("abc1234", "subject", window, cx);
                view.open_file_diff("src/a.rs".into(), window, cx);
                assert!(view.say_why_not_here(window, cx));
            });
            assert_eq!(window.notifications(cx).len(), before + 2);
        });
        cx.run_until_parked();
        assert_eq!(
            *diffs.borrow(),
            [OpenDiff {
                root: repository,
                path: "src/a.rs".into(),
                commit: Some(("abc1234def".into(), Some("0123456789".into()))),
            }]
        );
        assert!(here.borrow().is_empty(), "a diff of this computer's");
        assert_eq!(
            *asked.borrow(),
            [OpenTerminal {
                machine: "studio".into(),
                name: "studio".into(),
                cwd: "/home/me/app".into(),
            }]
        );
    }
}
