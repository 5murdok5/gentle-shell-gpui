//! The project sidebar: the lazily loaded file tree (Tern-style context menu,
//! inline create and rename, keyboard navigation), the working-tree changes
//! and the branches, switched with icon tabs. While the focused tab works on
//! another machine whose server reads its files, the tree lists that
//! machine's folder there, read-only ([`FileTreeView::follow_files`]).

use crate::shared::button::ActionButton;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::changes::{ChangesEvent, ChangesView};
use super::listing::{Entry, list_dir};
use super::ops::{self, ClipMode};
use super::refs::{RefsEvent, RefsView};
use super::{FileDrag, file_icon, status_color};
use crate::features::git::{self, Folder, GitSnapshot};
use crate::platform::{ides, trash};
use crate::shared::{language, themes, ui};

const ROW_HEIGHT: f32 = 26.;
const INDENT: f32 = 14.;
const POLL: Duration = Duration::from_secs(3);

struct ShowIgnored {
    value: bool,
    path: Option<PathBuf>,
}

impl Global for ShowIgnored {}

/// The platform's name for showing a file in its folder.
pub const REVEAL: &str = if cfg!(target_os = "macos") {
    "Reveal in Finder"
} else if cfg!(target_os = "windows") {
    "Reveal in File Explorer"
} else {
    "Reveal in File Manager"
};

/// [`REVEAL`] as a text key, so the tree's menus draw it in the interface
/// language.
fn reveal_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "files.tree.reveal_finder"
    } else if cfg!(target_os = "windows") {
        "files.tree.reveal_explorer"
    } else {
        "files.tree.reveal_manager"
    }
}

actions!(
    file_tree,
    [
        Open,
        OpenToSide,
        OpenInNewTab,
        OpenWithDefaultApp,
        InsertPath,
        CopyPath,
        CopyRelativePath,
        RevealInFinder,
        NewFile,
        NewFolder,
        Rename,
        Duplicate,
        CutEntry,
        CopyEntry,
        PasteEntry,
        MoveToTrash,
        SelectPrev,
        SelectNext,
        SelectFirst,
        SelectLast,
        CollapseSelected,
        ExpandSelected,
    ]
);

/// The tree's persisted "show ignored" state.
pub fn init(cx: &mut App) {
    let path = themes::store_path();
    let value = path.as_deref().is_some_and(read_show_ignored);
    cx.set_global(ShowIgnored { value, path });
}

/// The tree's shortcuts, live while it has focus.
pub fn bind_keys(cx: &mut App) {
    bind_tree_shortcuts(cx);
}

crate::app::shortcuts::define_shortcuts! {
    bind_tree_shortcuts, shortcut_catalog;
    ("File explorer", "Open", "enter", Open, Some("FileTree && !Input")),
    ("File explorer", "Open to side", if cfg!(target_os = "macos") { "cmd-enter" } else { "ctrl-enter" }, OpenToSide, Some("FileTree && !Input")),
    ("File explorer", "Open in new tab", if cfg!(target_os = "macos") { "alt-cmd-enter" } else { "alt-ctrl-enter" }, OpenInNewTab, Some("FileTree && !Input")),
    ("File explorer", "Insert path in prompt", "alt-enter", InsertPath, Some("FileTree && !Input")),
    ("File explorer", "Copy path", if cfg!(target_os = "macos") { "alt-cmd-c" } else { "alt-ctrl-c" }, CopyPath, Some("FileTree && !Input")),
    ("File explorer", "Copy relative path", if cfg!(target_os = "macos") { "alt-shift-cmd-c" } else { "alt-shift-ctrl-c" }, CopyRelativePath, Some("FileTree && !Input")),
    ("File explorer", "Reveal in file manager", if cfg!(target_os = "macos") { "alt-cmd-r" } else { "alt-ctrl-r" }, RevealInFinder, Some("FileTree && !Input")),
    ("File explorer", "Rename", "f2", Rename, Some("FileTree && !Input")),
    ("File explorer", "Cut entry", if cfg!(target_os = "macos") { "cmd-x" } else { "ctrl-x" }, CutEntry, Some("FileTree && !Input")),
    ("File explorer", "Copy entry", if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-c" }, CopyEntry, Some("FileTree && !Input")),
    ("File explorer", "Paste entry", if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-v" }, PasteEntry, Some("FileTree && !Input")),
    ("File explorer", "Move to trash", if cfg!(target_os = "macos") { "cmd-backspace" } else { "delete" }, MoveToTrash, Some("FileTree && !Input")),
    ("File explorer", "Previous entry", "up", SelectPrev, Some("FileTree && !Input")),
    ("File explorer", "Next entry", "down", SelectNext, Some("FileTree && !Input")),
    ("File explorer", "Collapse folder", "left", CollapseSelected, Some("FileTree && !Input")),
    ("File explorer", "Expand folder", "right", ExpandSelected, Some("FileTree && !Input")),

    // Vim-style navigation, gated by the opt-in setting.
    ("File explorer (Vim)", "Next entry", "j", SelectNext, Some("FileTree && vim && !Input")),
    ("File explorer (Vim)", "Previous entry", "k", SelectPrev, Some("FileTree && vim && !Input")),
    ("File explorer (Vim)", "Collapse folder", "h", CollapseSelected, Some("FileTree && vim && !Input")),
    ("File explorer (Vim)", "Expand folder", "l", ExpandSelected, Some("FileTree && vim && !Input")),
    ("File explorer (Vim)", "Open", "o", Open, Some("FileTree && vim && !Input")),
    ("File explorer (Vim)", "First entry", "g g", SelectFirst, Some("FileTree && vim && !Input")),
    ("File explorer (Vim)", "Last entry", "shift-g", SelectLast, Some("FileTree && vim && !Input")),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileTreeEvent {
    /// Show a file in the tab's preview pane (a single or double click).
    Open(PathBuf),
    /// Show a file in a new split beside the focused pane.
    OpenToSide(PathBuf),
    /// Show a file in a tab of its own.
    OpenInNewTab(PathBuf),
    /// Show a file's diff against HEAD.
    OpenDiff(PathBuf),
    /// Type this at the active agent prompt's cursor.
    InsertPath(String),
    /// Open an agent tab in this folder (a worktree).
    OpenAgent(PathBuf),
    /// Show the Git pane of this repository.
    OpenHistory(PathBuf),
    /// Changes or Branches ran a Git action in the work tree at this
    /// folder: a history showing it reads it again.
    GitRan(Folder),
    /// The header's folder name: the owner should let the user pick another
    /// root folder (another of that machine's while Files list one there).
    ChooseFolder,
    /// The search field: the owner should open its file finder.
    SearchFiles,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Files,
    Changes,
    Branches,
}

#[derive(Clone)]
enum Item {
    Entry(Entry),
    /// The name field of a file or folder being created.
    Draft {
        is_dir: bool,
    },
}

#[derive(Clone)]
struct Row {
    item: Item,
    depth: usize,
}

#[derive(Clone, PartialEq)]
enum EditTarget {
    Rename(PathBuf),
    New { dir: PathBuf, is_dir: bool },
}

/// An inline name field: renaming a row or naming a new entry.
struct Editing {
    target: EditTarget,
    input: Entity<InputState>,
    _subscription: Subscription,
}

struct GitPoll {
    root: git::Observation,
    followed: Option<git::Observation>,
}

/// The repository the root lives in and its working-tree state.
#[derive(Clone, PartialEq)]
struct GitState {
    /// `git status` paths are relative to this, not to the tree root.
    toplevel: Folder,
    snapshot: std::sync::Arc<GitSnapshot>,
    /// The state of the other worktree a focused tab works in
    /// ([`FileTreeView::followed`]): the branch and count the footer shows.
    /// The tree's own marks stay the root's.
    followed: Option<std::sync::Arc<GitSnapshot>>,
}

impl GitState {
    /// What the footer and the Changes badge describe: the worktree the
    /// focused tab works in.
    fn shown(&self) -> &GitSnapshot {
        self.followed.as_ref().unwrap_or(&self.snapshot)
    }
}

pub struct FileTreeView {
    root: PathBuf,
    name: SharedString,
    tab: Tab,
    last_git_tab: Tab,
    original_tabs: bool,
    integrated_history: bool,
    /// Loaded listings by folder; folders load when first expanded.
    children: HashMap<PathBuf, Vec<Entry>>,
    expanded: HashSet<PathBuf>,
    /// The row actions apply to; `None` means the root folder.
    selected: Option<PathBuf>,
    /// The visible tree, flattened; rebuilt when listings or expansion change.
    rows: Rc<Vec<Row>>,
    show_ignored: bool,
    clipboard: Option<(PathBuf, ClipMode)>,
    editing: Option<Editing>,
    /// `None` until the first poll, `Some(None)` outside a git work tree.
    git: Option<Option<GitState>>,
    /// The latest requested inventory, shared by polling and explicit refreshes.
    git_request: u64,
    /// A pending poll must not prevent completed polls from making progress.
    git_applied: u64,
    /// Status letter per absolute path, and every folder containing a change.
    changed: HashMap<PathBuf, char>,
    dirty_dirs: HashSet<PathBuf>,
    visible: bool,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    changes: Entity<ChangesView>,
    refs: Entity<RefsView>,
    /// Code editors installed here, for the ⋯ menu's "Open in …".
    ides: Rc<Vec<ides::Installed>>,
    /// Resolving the work tree a focused tab's folder is in ([`Self::follow_cwd`]).
    _follow: Task<()>,
    /// The other worktree of the root's repository the focused tab works
    /// in; `None` while it works in the root's.
    followed: Option<Folder>,
    /// Why Files and Git don't apply to the focused tab (it follows another
    /// machine's session); shown instead of them, or of Files only while
    /// [`Self::remote`] shows Git.
    unavailable: Option<String>,
    /// The folder on another machine the focused tab works in, when that
    /// machine runs git for it: Changes and Branches show its repository
    /// there ([`Self::follow_remote`]).
    remote: Option<Folder>,
    /// The window's workspace: another machine's Git pane opens docked
    /// through it.
    workspace: Option<WeakEntity<crate::features::workspace::Workspace>>,
    /// The folder on another machine Files lists, read-only, while the
    /// focused tab works there and its server reads files
    /// ([`Self::follow_files`]): `root` and the listings are that folder's
    /// then, and this computer's tree waits in `parked`.
    there: Option<Folder>,
    /// This computer's tree while Files lists another machine's.
    parked: Option<Parked>,
    /// Why folders of the machine's couldn't be listed, by folder, until
    /// they can: said over the rows it showed for the root, on its row for
    /// an open folder.
    unlisted: HashMap<PathBuf, String>,
    /// Folders of the machine's listed only in part (past its server's
    /// limit): said over the rows for the root, on its row for an open
    /// folder.
    cut: HashSet<PathBuf>,
    /// The round of listings of the machine's folder under way, by number:
    /// the poll starts no other meanwhile, so a slow machine never piles
    /// them up.
    round: Option<usize>,
    /// Rounds started, to tell the one under way from one left behind.
    rounds: usize,
    _poll: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// What the tree lists and where it stands in it: this computer's, kept
/// aside while Files lists another machine's folder.
#[derive(Default)]
struct Parked {
    root: PathBuf,
    name: SharedString,
    children: HashMap<PathBuf, Vec<Entry>>,
    expanded: HashSet<PathBuf>,
    selected: Option<PathBuf>,
    rows: Rc<Vec<Row>>,
    clipboard: Option<(PathBuf, ClipMode)>,
    changed: HashMap<PathBuf, char>,
    dirty_dirs: HashSet<PathBuf>,
}

/// Folders listed off the UI thread ([`FileTreeView::list_job`]), with
/// what they were listed for.
struct Listed {
    show_ignored: bool,
    there: Option<Folder>,
    listings: Vec<(PathBuf, Listing)>,
}

/// One folder's entries and whether it has more, or why it couldn't be
/// listed.
type Listing = Result<(Vec<Entry>, bool), String>;

impl EventEmitter<FileTreeEvent> for FileTreeView {}
impl EventEmitter<git::Observation> for FileTreeView {}

impl Focusable for FileTreeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl FileTreeView {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| root.display().to_string())
            .into();
        let changes = cx.new(|cx| {
            let mut changes = ChangesView::new(root.clone(), window, cx);
            changes.offers_stashes = true;
            changes
        });
        let refs = cx.new(|cx| RefsView::new(root.clone(), window, cx));
        let subscriptions = vec![
            cx.observe_global::<ShowIgnored>(|this, cx| {
                let value = cx.global::<ShowIgnored>().value;
                this.apply_show_ignored(value, cx);
            }),
            crate::shared::vim_keys::follow(cx),
            cx.subscribe_in(
                &changes,
                window,
                |this, _, event: &ChangesEvent, window, cx| match event {
                    ChangesEvent::OpenDiff(path) => cx.emit(FileTreeEvent::OpenDiff(path.clone())),
                    ChangesEvent::OpenFile(path) => cx.emit(FileTreeEvent::Open(path.clone())),
                    ChangesEvent::Changed => cx.notify(),
                    ChangesEvent::ShowStashes => {
                        this.set_tab(Tab::Branches, window, cx);
                        this.refs
                            .update(cx, |refs, cx| refs.show_stashes(window, cx));
                    }
                },
            ),
            cx.subscribe_in(
                &refs,
                window,
                |this, _, event: &RefsEvent, window, cx| match event {
                    RefsEvent::OpenAgent(folder) => this.open_agent(folder, cx),
                    RefsEvent::OpenHistory(folder) => this.open_history(folder, window, cx),
                    RefsEvent::Changed => cx.notify(),
                },
            ),
            cx.subscribe(&changes, |_, _, ran: &super::GitRan, cx| {
                cx.emit(FileTreeEvent::GitRan(ran.0.clone()))
            }),
            cx.subscribe(&refs, |_, _, ran: &super::GitRan, cx| {
                cx.emit(FileTreeEvent::GitRan(ran.0.clone()))
            }),
        ];
        let mut this = Self {
            root,
            name,
            tab: Tab::Files,
            last_git_tab: Tab::Changes,
            original_tabs: true,
            integrated_history: false,
            children: HashMap::new(),
            expanded: HashSet::new(),
            selected: None,
            rows: Rc::default(),
            show_ignored: cx.global::<ShowIgnored>().value,
            clipboard: None,
            editing: None,
            git: None,
            git_request: 0,
            git_applied: 0,
            changed: HashMap::new(),
            dirty_dirs: HashSet::new(),
            visible: true,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            changes,
            refs,
            ides: Rc::default(),
            _follow: Task::ready(()),
            followed: None,
            unavailable: None,
            remote: None,
            workspace: None,
            there: None,
            parked: None,
            unlisted: HashMap::new(),
            cut: HashSet::new(),
            round: None,
            rounds: 0,
            _poll: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.sync_panels(cx);
        this.load_dir(this.root.clone(), cx);
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async { ides::detect() })
                .await;
            let _ = this.update(cx, |this, _| this.ides = Rc::new(found));
        })
        .detach();
        this._poll = cx.spawn_in(window, async move |this, cx| {
            loop {
                // Review also needs the scoped inventory while Changes shows
                // its separate, repository-wide staged and unstaged lists.
                let Ok(due) = this.update_in(cx, |this, window, cx| {
                    let shown = this.visible && window.is_window_active();
                    if this.there.is_some() {
                        if shown && this.tab == Tab::Files {
                            this.reload_listings(cx);
                        }
                        return None;
                    }
                    (shown
                        && matches!(this.tab, Tab::Files | Tab::Changes)
                        && this.remote.is_none())
                    .then(|| this.git_job())
                }) else {
                    break;
                };
                if let Some((request, job)) = due {
                    let state = cx.background_executor().spawn(job).await;
                    if this
                        .update(cx, |this, cx| this.apply_git(request, state, cx))
                        .is_err()
                    {
                        break;
                    }
                }
                cx.background_executor().timer(POLL).await;
                crate::shared::diagnostics::tick();
            }
        });
        this
    }

    /// Re-list the root and every expanded folder, and re-read git status.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.reload_listings(cx);
        self.refresh_git(cx);
    }

    /// The window's workspace: removing a worktree from Branches closes the
    /// tabs working in it first.
    pub fn set_workspace(
        &mut self,
        workspace: WeakEntity<crate::features::workspace::Workspace>,
        cx: &mut Context<Self>,
    ) {
        self.workspace = Some(workspace.clone());
        self.refs
            .update(cx, |refs, _| refs.set_workspace(workspace));
    }

    /// An agent in `folder`: a tab here, or a session on the other machine
    /// it is on.
    fn open_agent(&mut self, folder: &Folder, cx: &mut Context<Self>) {
        let Some(machine) = folder.machine() else {
            cx.emit(FileTreeEvent::OpenAgent(folder.to_path_buf()));
            return;
        };
        let started = crate::features::remote::open_session(
            machine.fingerprint(),
            &folder.to_string_lossy(),
            cx,
        );
        if let Err(why) = started {
            self.refs.update(cx, |refs, cx| refs.show_error(why, cx));
        }
    }

    /// The Git pane of the repository at `folder`: on another machine, the
    /// docked one, which reads it there.
    fn open_history(&mut self, folder: &Folder, window: &mut Window, cx: &mut Context<Self>) {
        if !folder.is_remote() {
            cx.emit(FileTreeEvent::OpenHistory(folder.to_path_buf()));
            return;
        }
        if let Some(workspace) = self.workspace.as_ref().and_then(WeakEntity::upgrade) {
            let folder = folder.clone();
            window.defer(cx, move |window, cx| {
                workspace.update(cx, |workspace, cx| {
                    workspace.show_git_history(folder, window, cx)
                });
            });
        }
    }

    /// List `folder`, on another machine, in Files, read-only, while the
    /// focused tab works there; `None` lists this computer's tree again, as
    /// it was left. Each machine folder starts closed.
    pub fn follow_files(&mut self, folder: Option<Folder>, cx: &mut Context<Self>) {
        if self.there == folder {
            return;
        }
        self.editing = None;
        let mut listing = match self.parked.take() {
            // Back from another machine: this computer's tree as it was.
            Some(parked) if folder.is_none() => parked,
            // Leaving this computer's tree: kept to come back to.
            Some(parked) => {
                self.parked = Some(parked);
                Parked::default()
            }
            None => Parked::default(),
        };
        if let Some(there) = &folder {
            listing.root = there.to_path_buf();
            let path = there.to_string_lossy();
            listing.name = gentle_core::remote_path::file_name(&path)
                .unwrap_or(&path)
                .to_string()
                .into();
        }
        std::mem::swap(&mut self.root, &mut listing.root);
        std::mem::swap(&mut self.name, &mut listing.name);
        std::mem::swap(&mut self.children, &mut listing.children);
        std::mem::swap(&mut self.expanded, &mut listing.expanded);
        std::mem::swap(&mut self.selected, &mut listing.selected);
        std::mem::swap(&mut self.rows, &mut listing.rows);
        std::mem::swap(&mut self.clipboard, &mut listing.clipboard);
        std::mem::swap(&mut self.changed, &mut listing.changed);
        std::mem::swap(&mut self.dirty_dirs, &mut listing.dirty_dirs);
        if self.there.is_none() {
            self.parked = Some(listing);
        }
        self.there = folder;
        self.unlisted.clear();
        self.cut.clear();
        // A round under way lists the folder left: its answers are stale.
        self.round = None;
        self.reload_listings(cx);
        cx.notify();
    }

    /// The folder on another machine Files lists, while it does.
    #[cfg(test)]
    pub fn files_there(&self) -> Option<&Folder> {
        self.there.as_ref()
    }

    /// This computer's root folder, also while Files lists another
    /// machine's.
    fn local_root(&self) -> &Path {
        self.parked
            .as_ref()
            .map_or(&self.root, |parked| &parked.root)
    }

    /// Another machine's files aren't changed or opened in an app from
    /// here: says why, and whether that is so.
    fn read_only(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(machine) = self.there.as_ref().and_then(Folder::machine) else {
            return false;
        };
        let why = crate::features::remote::read_only(machine.name(), cx);
        window.push_notification(Notification::info(why), cx);
        true
    }

    /// Show the file at `path`: in the tab's preview pane, read on its
    /// machine when Files lists another machine's folder.
    fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match &self.there {
            Some(root) => {
                let open = crate::features::remote::OpenFile {
                    root: root.clone(),
                    path,
                };
                window.dispatch_action(Box::new(open), cx);
            }
            None => cx.emit(FileTreeEvent::Open(path)),
        }
    }

    /// Point Changes and Branches at `folder`, on another machine, where the
    /// focused tab works; `None` when it works here again (the next
    /// [`Self::follow_cwd`] points them back).
    pub fn follow_remote(&mut self, folder: Option<Folder>, cx: &mut Context<Self>) {
        if self.remote == folder {
            return;
        }
        self.remote = folder.clone();
        cx.notify();
        let Some(folder) = folder else {
            return;
        };
        self._follow = cx.spawn(async move |this, cx| {
            let found = folder.clone();
            let toplevel = cx
                .background_executor()
                .spawn(async move { git::toplevel(&found) })
                .await
                .unwrap_or_else(|| folder.clone());
            let _ = this.update(cx, |this, cx| {
                // The focused tab moved on meanwhile.
                if this.remote.as_ref() != Some(&folder) {
                    return;
                }
                this.changes.update(cx, |changes, cx| {
                    changes.show_worktree(toplevel.clone(), false, cx)
                });
                this.refs
                    .update(cx, |refs, cx| refs.show_worktree(toplevel, cx));
            });
        });
    }

    /// Point Changes and Branches at the work tree of `cwd`, the focused
    /// tab's folder: another worktree of the root's repository when the tab
    /// works in one, else the root's; the root itself when it is in no
    /// repository, so they never stay on another machine's repository shown
    /// before. A newer folder replaces one still resolving.
    pub fn follow_cwd(&mut self, cwd: PathBuf, cx: &mut Context<Self>) {
        let root = self.local_root().to_path_buf();
        let known = self
            .git
            .as_ref()
            .and_then(|g| g.as_ref())
            .map(|g| g.toplevel.clone());
        self._follow = cx.spawn(async move |this, cx| {
            let (toplevel, other) = cx
                .background_executor()
                .spawn(async move {
                    let Some(toplevel) = known.or_else(|| git::toplevel(&Folder::here(&root)))
                    else {
                        return (Folder::here(root), false);
                    };
                    let other = (cwd != root)
                        .then(|| git::other_worktree_at(&toplevel, &cwd))
                        .flatten();
                    match other {
                        Some(tree) => (toplevel.at(tree), true),
                        None => (toplevel, false),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let followed = other.then(|| toplevel.clone());
                if this.followed != followed {
                    this.followed = followed;
                    // Outstanding polls still describe the previous worktree.
                    this.git_applied = this.git_request;
                    this.refresh_git(cx);
                }
                this.changes.update(cx, |changes, cx| {
                    changes.show_worktree(toplevel.clone(), other, cx)
                });
                this.refs
                    .update(cx, |refs, cx| refs.show_worktree(toplevel, cx));
            });
        });
    }

    /// Pause polling while the sidebar is hidden; showing it refreshes.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let shown = visible && !self.visible;
        self.visible = visible;
        if shown && self.tab == Tab::Files {
            self.refresh(cx);
        }
        self.sync_panels(cx);
    }

    /// Only the shown Git panel polls.
    fn sync_panels(&mut self, cx: &mut Context<Self>) {
        let changes = self.visible && self.tab == Tab::Changes;
        let refs = self.visible && self.tab == Tab::Branches;
        self.changes
            .update(cx, |view, cx| view.set_visible(changes, cx));
        self.refs.update(cx, |view, cx| view.set_visible(refs, cx));
    }

    /// The workspace activity rail selects the existing Files or Git view.
    pub fn set_original_tabs(&mut self, original: bool, cx: &mut Context<Self>) {
        if self.original_tabs != original {
            self.original_tabs = original;
            cx.notify();
        }
    }

    pub(crate) fn set_integrated_history(&mut self, integrated: bool, cx: &mut Context<Self>) {
        if self.integrated_history != integrated {
            self.integrated_history = integrated;
            cx.notify();
        }
    }

    pub(crate) fn show_git_section(
        &mut self,
        section: crate::features::history::GitSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = match section {
            crate::features::history::GitSection::Changes => Tab::Changes,
            crate::features::history::GitSection::Branches => Tab::Branches,
        };
        self.set_tab(tab, window, cx);
    }

    /// Its Changes and Branches.
    #[cfg(test)]
    pub(crate) fn git_views(&self) -> (Entity<ChangesView>, Entity<RefsView>) {
        (self.changes.clone(), self.refs.clone())
    }

    /// Why Files and Git show nothing, while they don't.
    #[cfg(test)]
    pub fn unavailable(&self) -> Option<&str> {
        self.unavailable.as_deref()
    }

    /// The folder on another machine Changes and Branches show, while they
    /// do.
    #[cfg(all(test, unix))]
    pub fn remote_git(&self) -> Option<&Folder> {
        self.remote.as_ref()
    }

    /// The work trees Changes and Branches show, in that order.
    #[cfg(all(test, unix))]
    pub fn git_worktrees(&self, cx: &App) -> (Option<Folder>, Option<Folder>) {
        (
            self.changes.read(cx).shown_worktree().cloned(),
            self.refs.read(cx).shown_worktree().cloned(),
        )
    }

    /// Show `reason` instead of Files and Git, or them again with `None`.
    pub fn set_unavailable(&mut self, reason: Option<String>, cx: &mut Context<Self>) {
        if self.unavailable != reason {
            self.unavailable = reason;
            cx.notify();
        }
    }

    pub fn is_git_tab(&self) -> bool {
        self.tab != Tab::Files
    }

    pub fn select_sidebar_tool(&mut self, git: bool, window: &mut Window, cx: &mut Context<Self>) {
        let tab = if git { self.last_git_tab } else { Tab::Files };
        self.set_tab(tab, window, cx);
    }

    fn set_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.finish_edit(false, window, cx);
        self.tab = tab;
        if tab != Tab::Files {
            self.last_git_tab = tab;
        }
        if tab == Tab::Files {
            self.refresh(cx);
        }
        self.sync_panels(cx);
        cx.notify();
    }

    /// Show the Files tab and focus it.
    pub fn focus_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_tab(Tab::Files, window, cx);
        self.focus.focus(window, cx);
    }

    /// Show the Changes tab and focus its list.
    pub fn focus_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_tab(Tab::Changes, window, cx);
        self.changes.update(cx, |changes, cx| {
            changes.focus_handle(cx).focus(window, cx);
        });
    }

    fn refresh_git(&mut self, cx: &mut Context<Self>) {
        // Another machine's folder has no status here.
        if self.there.is_some() {
            return;
        }
        let (request, job) = self.git_job();
        cx.spawn(async move |this, cx| {
            let state = cx.background_executor().spawn(job).await;
            let _ = this.update(cx, |this, cx| this.apply_git(request, state, cx));
        })
        .detach();
    }

    /// Re-list the root and every open folder: here each on its own; on
    /// another machine in one round, one folder after another, and none
    /// while a round is under way.
    fn reload_listings(&mut self, cx: &mut Context<Self>) {
        let mut dirs: Vec<PathBuf> = self.expanded.iter().cloned().collect();
        dirs.push(self.root.clone());
        if self.there.is_none() {
            for dir in dirs {
                self.load_dir(dir, cx);
            }
            return;
        }
        if self.round.is_some() {
            return;
        }
        let round = self.rounds;
        self.rounds += 1;
        self.round = Some(round);
        let job = self.list_job(dirs);
        cx.spawn(async move |this, cx| {
            let listed = cx.background_executor().spawn(job).await;
            let _ = this.update(cx, |this, cx| {
                if this.round == Some(round) {
                    this.round = None;
                }
                this.apply_listings(listed, cx);
            });
        })
        .detach();
    }

    /// Re-list the folders among `dirs` the tree shows.
    fn reload_dirs(&mut self, dirs: impl IntoIterator<Item = PathBuf>, cx: &mut Context<Self>) {
        for dir in dirs {
            if dir == self.root || self.expanded.contains(&dir) {
                self.load_dir(dir, cx);
            }
        }
    }

    /// List `dir` off the UI thread: here, or on the machine whose folder
    /// Files lists, through its server.
    fn load_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let job = self.list_job(vec![dir]);
        cx.spawn(async move |this, cx| {
            let listed = cx.background_executor().spawn(job).await;
            let _ = this.update(cx, |this, cx| this.apply_listings(listed, cx));
        })
        .detach();
    }

    /// Listing `dirs`, one after another, to run off the UI thread: here,
    /// or on the machine whose folder Files lists, through its server.
    fn list_job(
        &self,
        dirs: Vec<PathBuf>,
    ) -> impl Future<Output = Listed> + Send + 'static + use<> {
        let show_ignored = self.show_ignored;
        let there = self.there.clone();
        async move {
            let machine = there.as_ref().and_then(Folder::machine);
            let listings = dirs
                .into_iter()
                .map(|dir| {
                    let listing = match machine {
                        Some(machine) => machine.list(&dir, show_ignored).map(|listing| {
                            // A path there, joined as that machine reads it.
                            let at = Folder::on(machine.clone(), &dir);
                            let entries = listing
                                .entries
                                .into_iter()
                                .map(|e| Entry {
                                    path: at.join(&e.name),
                                    name: e.name,
                                    is_dir: e.is_dir,
                                    hidden: e.hidden,
                                    ignored: e.ignored,
                                })
                                .collect();
                            (entries, listing.truncated)
                        }),
                        None => Ok((list_dir(&dir, show_ignored), false)),
                    };
                    (dir, listing)
                })
                .collect();
            Listed {
                show_ignored,
                there,
                listings,
            }
        }
    }

    /// Show what `listed` found. Listings from before the ignored toggle
    /// flipped, or of the other tree, are stale. A folder that couldn't be
    /// listed keeps the rows it showed and says why, until it is listed.
    fn apply_listings(&mut self, listed: Listed, cx: &mut Context<Self>) {
        if self.show_ignored != listed.show_ignored || self.there != listed.there {
            return;
        }
        let (mut changed, mut rebuild) = (false, false);
        for (dir, listing) in listed.listings {
            match listing {
                Err(why) => {
                    changed |= self.unlisted.get(&dir) != Some(&why);
                    self.unlisted.insert(dir, why);
                }
                Ok((entries, cut)) => {
                    changed |= self.unlisted.remove(&dir).is_some();
                    changed |= if cut {
                        self.cut.insert(dir.clone())
                    } else {
                        self.cut.remove(&dir)
                    };
                    if self.children.get(&dir) != Some(&entries) {
                        self.children.insert(dir, entries);
                        rebuild = true;
                    }
                }
            }
        }
        if rebuild {
            self.rebuild_rows();
        }
        if changed || rebuild {
            cx.notify();
        }
    }

    /// What Files says of `dir`'s listing, when it says something: why it
    /// couldn't be listed (a warning), else that it shows only its first
    /// entries.
    fn listing_note(&self, dir: &Path, cx: &App) -> Option<(IconName, String)> {
        if let Some(why) = self.unlisted.get(dir) {
            return Some((IconName::CircleAlert, why.clone()));
        }
        self.cut.contains(dir).then(|| {
            let shown = self.children.get(dir).map_or(0, Vec::len);
            let text = language::text(cx, "files.tree.cut").replace("{}", &shown.to_string());
            (IconName::Info, text)
        })
    }

    fn rebuild_rows(&mut self) {
        fn walk(
            this: &FileTreeView,
            dir: &Path,
            depth: usize,
            draft: Option<(&Path, bool)>,
            out: &mut Vec<Row>,
        ) {
            if let Some((at, is_dir)) = draft
                && at == dir
            {
                out.push(Row {
                    item: Item::Draft { is_dir },
                    depth,
                });
            }
            let Some(entries) = this.children.get(dir) else {
                return;
            };
            for entry in entries {
                out.push(Row {
                    item: Item::Entry(entry.clone()),
                    depth,
                });
                if entry.is_dir && this.expanded.contains(&entry.path) {
                    walk(this, &entry.path, depth + 1, draft, out);
                }
            }
        }
        let draft = match self.editing.as_ref().map(|e| &e.target) {
            Some(EditTarget::New { dir, is_dir }) => Some((dir.as_path(), *is_dir)),
            _ => None,
        };
        let mut rows = Vec::new();
        walk(self, &self.root, 0, draft, &mut rows);
        self.rows = Rc::new(rows);
    }

    fn git_job(
        &mut self,
    ) -> (
        u64,
        impl Future<Output = Option<GitPoll>> + Send + 'static + use<>,
    ) {
        self.git_request += 1;
        // A prior scan may already have collected status before an external edit.
        // Use the request time, not when a background thread becomes available.
        let requested = std::time::Instant::now();
        let root = self.root.clone();
        let followed = self.followed.clone();
        (self.git_request, async move {
            let root = git::observe(&Folder::here(root), Some(requested))?;
            let followed = followed.and_then(|tree| git::observe(&tree, Some(requested)));
            Some(GitPoll { root, followed })
        })
    }

    fn apply_git(&mut self, request: u64, poll: Option<GitPoll>, cx: &mut Context<Self>) {
        if request <= self.git_applied || self.there.is_some() {
            return;
        }
        self.git_applied = request;
        let state = poll.and_then(|poll| {
            // A tab can be behind even when Files hasn't changed. Never
            // advertise a retained dirty snapshot as a new successful read.
            for read in std::iter::once(&poll.root).chain(poll.followed.as_ref()) {
                if read.snapshot.is_some() {
                    cx.emit(read.clone());
                }
            }
            let toplevel = poll.root.top;
            let snapshot = poll.root.snapshot.or_else(|| {
                self.git
                    .as_ref()?
                    .as_ref()
                    .filter(|old| old.toplevel == toplevel && !old.snapshot.files.is_empty())
                    .map(|old| old.snapshot.clone())
            })?;
            Some(GitState {
                toplevel,
                snapshot,
                followed: poll.followed.and_then(|read| read.snapshot),
            })
        });
        if self.git.as_ref() == Some(&state) {
            return;
        }
        let paths_changed = self.git.as_ref().and_then(|g| g.as_ref()).map(|g| paths(g))
            != state.as_ref().map(paths);
        self.changed.clear();
        self.dirty_dirs.clear();
        if let Some(state) = &state {
            for file in &state.snapshot.files {
                let abs = state.toplevel.join(&file.path);
                for dir in abs.ancestors().skip(1) {
                    if !dir.starts_with(&self.root) || !self.dirty_dirs.insert(dir.to_path_buf()) {
                        break;
                    }
                }
                self.changed.insert(abs, file.status);
            }
        }
        let first = self.git.is_none();
        self.git = Some(state);
        // Files appearing or disappearing show up in git status first.
        if paths_changed && !first {
            self.reload_listings(cx);
        }
        cx.notify();
    }

    // ── Selection ─────────────────────────────────────────────────────────

    /// The listed entry at `path`, wherever it is loaded.
    fn entry(&self, path: &Path) -> Option<&Entry> {
        self.children
            .get(&self.parent(path)?)?
            .iter()
            .find(|e| e.path == path)
    }

    /// The folder `path` is in: of another machine's, as a path there reads
    /// (a `\` is part of a name there).
    fn parent(&self, path: &Path) -> Option<PathBuf> {
        match &self.there {
            Some(_) => gentle_core::remote_path::parent(&path.to_string_lossy()).map(PathBuf::from),
            None => path.parent().map(Path::to_path_buf),
        }
    }

    /// `path` relative to the root, with `/`: of another machine's, as a
    /// path there reads.
    fn relative_path(&self, path: &Path) -> String {
        if self.there.is_none() {
            return ops::relative_path(&self.root, path);
        }
        let path = path.to_string_lossy();
        match gentle_core::remote_path::relative(&path, &self.root.to_string_lossy()) {
            Some("") => ".".into(),
            Some(rel) => rel.to_string(),
            None => path.into_owned(),
        }
    }

    /// What actions apply to: the selected entry, else the root folder.
    fn target(&self) -> (PathBuf, bool) {
        self.selected
            .as_deref()
            .and_then(|p| self.entry(p))
            .map(|e| (e.path.clone(), e.is_dir))
            .unwrap_or_else(|| (self.root.clone(), true))
    }

    /// The selected entry, unless the root is the target.
    fn target_entry(&self) -> Option<(PathBuf, bool)> {
        let (path, is_dir) = self.target();
        (path != self.root).then_some((path, is_dir))
    }

    fn row_index(&self, path: &Path) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| matches!(&r.item, Item::Entry(e) if e.path == path))
    }

    fn select_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(Row {
            item: Item::Entry(entry),
            ..
        }) = self.rows.get(ix)
        {
            self.selected = Some(entry.path.clone());
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn selectable_rows(&self) -> Vec<bool> {
        self.rows
            .iter()
            .map(|r| matches!(r.item, Item::Entry(_)))
            .collect()
    }

    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        let current = self.selected.as_deref().and_then(|p| self.row_index(p));
        if let Some(ix) = gentle_core::list_nav::prev(current, &self.selectable_rows()) {
            self.select_row(ix, cx);
        }
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        let current = self.selected.as_deref().and_then(|p| self.row_index(p));
        if let Some(ix) = gentle_core::list_nav::next(current, &self.selectable_rows()) {
            self.select_row(ix, cx);
        }
    }

    fn select_first(&mut self, _: &SelectFirst, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = gentle_core::list_nav::first(&self.selectable_rows()) {
            self.select_row(ix, cx);
        }
    }

    fn select_last(&mut self, _: &SelectLast, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = gentle_core::list_nav::last(&self.selectable_rows()) {
            self.select_row(ix, cx);
        }
    }

    /// ←: fold an open folder, else go to the parent folder.
    fn collapse_selected(&mut self, _: &CollapseSelected, _: &mut Window, cx: &mut Context<Self>) {
        let Some((path, is_dir)) = self.target_entry() else {
            return;
        };
        if is_dir && self.expanded.contains(&path) {
            self.toggle_dir(&path, cx);
        } else if let Some(ix) = self.parent(&path).and_then(|p| self.row_index(&p)) {
            self.select_row(ix, cx);
        }
    }

    /// →: unfold a folder, else step into its first child.
    fn expand_selected(&mut self, _: &ExpandSelected, _: &mut Window, cx: &mut Context<Self>) {
        let Some((path, true)) = self.target_entry() else {
            return;
        };
        if !self.expanded.contains(&path) {
            self.toggle_dir(&path, cx);
        } else if let Some(ix) = self.row_index(&path)
            && self
                .rows
                .get(ix + 1)
                .is_some_and(|r| r.depth > self.rows[ix].depth)
        {
            self.select_row(ix + 1, cx);
        }
    }

    fn toggle_dir(&mut self, path: &Path, cx: &mut Context<Self>) {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_path_buf());
            if !self.children.contains_key(path) {
                self.load_dir(path.to_path_buf(), cx);
            }
        }
        self.rebuild_rows();
        cx.notify();
    }

    fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.expanded.clear();
        self.rebuild_rows();
        cx.notify();
    }

    fn toggle_ignored(&mut self, cx: &mut Context<Self>) {
        let value = !cx.global::<ShowIgnored>().value;
        let path = cx.global::<ShowIgnored>().path.clone();
        cx.set_global(ShowIgnored {
            value,
            path: path.clone(),
        });
        if let Some(path) = path
            && let Err(err) = write_show_ignored(&path, value)
        {
            eprintln!("gentle-shell-gpui: could not save Show Ignored Files: {err}");
        }
        self.apply_show_ignored(value, cx);
    }

    fn apply_show_ignored(&mut self, value: bool, cx: &mut Context<Self>) {
        if self.show_ignored == value {
            return;
        }
        self.show_ignored = value;
        // Closed folders must not reuse listings from the previous setting.
        self.children
            .retain(|dir, _| dir == &self.root || self.expanded.contains(dir));
        // A round under way lists with the previous setting: stale.
        self.round = None;
        self.reload_listings(cx);
        cx.notify();
    }

    /// A click on a row: folders toggle; a file opens in the tab's preview
    /// pane. A double click's second press needs no second open.
    fn click_entry(
        &mut self,
        entry: &Entry,
        clicks: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some(entry.path.clone());
        self.focus.focus(window, cx);
        match click_outcome(entry.is_dir, clicks) {
            ClickOutcome::Toggle => self.toggle_dir(&entry.path, cx),
            ClickOutcome::Open => self.open_file(entry.path.clone(), window, cx),
            ClickOutcome::Nothing => {}
        }
        cx.notify();
    }

    // ── Actions ───────────────────────────────────────────────────────────

    fn open(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        match self.target_entry() {
            Some((path, true)) => self.toggle_dir(&path, cx),
            Some((path, false)) => self.open_file(path, window, cx),
            None => {}
        }
    }

    /// Another machine's file opens once, in the preview pane: its pane is
    /// no file here to split or keep in a tab of its own.
    fn open_to_side(&mut self, _: &OpenToSide, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((path, false)) = self.target_entry() {
            match self.there {
                Some(_) => self.open_file(path, window, cx),
                None => cx.emit(FileTreeEvent::OpenToSide(path)),
            }
        }
    }

    fn open_in_new_tab(&mut self, _: &OpenInNewTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((path, false)) = self.target_entry() {
            match self.there {
                Some(_) => self.open_file(path, window, cx),
                None => cx.emit(FileTreeEvent::OpenInNewTab(path)),
            }
        }
    }

    fn open_with_default_app(
        &mut self,
        _: &OpenWithDefaultApp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only(window, cx) {
            return;
        }
        let (path, _) = self.target();
        cx.open_with_system(&path);
    }

    fn insert_path(&mut self, _: &InsertPath, _: &mut Window, cx: &mut Context<Self>) {
        let (path, is_dir) = self.target();
        let mut text = self.relative_path(&path);
        if is_dir {
            text.push('/');
        }
        cx.emit(FileTreeEvent::InsertPath(text));
    }

    fn copy_path(&mut self, _: &CopyPath, _: &mut Window, cx: &mut Context<Self>) {
        let (path, _) = self.target();
        cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
    }

    fn copy_relative_path(&mut self, _: &CopyRelativePath, _: &mut Window, cx: &mut Context<Self>) {
        let (path, _) = self.target();
        cx.write_to_clipboard(ClipboardItem::new_string(self.relative_path(&path)));
    }

    fn reveal(&mut self, _: &RevealInFinder, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only(window, cx) {
            return;
        }
        let (path, _) = self.target();
        cx.reveal_path(&path);
    }

    fn new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        self.start_new(false, window, cx);
    }

    fn new_folder(&mut self, _: &NewFolder, window: &mut Window, cx: &mut Context<Self>) {
        self.start_new(true, window, cx);
    }

    fn rename(&mut self, _: &Rename, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only(window, cx) {
            return;
        }
        let Some((path, is_dir)) = self.target_entry() else {
            return;
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // Like Finder: the name is selected, the extension is not.
        let stem = match name.rfind('.') {
            Some(dot) if !is_dir && dot > 0 => dot,
            _ => name.len(),
        };
        self.begin_edit(EditTarget::Rename(path), &name, "", window, cx);
        if let Some(editing) = &self.editing {
            editing
                .input
                .update(cx, |state, cx| state.set_selected_range(0..stem, cx));
        }
    }

    fn duplicate(&mut self, _: &Duplicate, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only(window, cx) {
            return;
        }
        let Some((path, is_dir)) = self.target_entry() else {
            return;
        };
        let parent = parent_of(&path);
        let could_not_duplicate = language::text(cx, "files.tree.could_not_duplicate");
        self.run(
            vec![parent],
            move || {
                let dest = ops::copy_name(&path, is_dir, |p| p.symlink_metadata().is_ok());
                ops::copy_all(&path, &dest)
                    .map(|_| dest)
                    .map_err(|e| format!("{could_not_duplicate} “{}”: {e}", file_name(&path)))
            },
            |this, dest, _, cx| {
                this.selected = Some(dest);
                cx.notify();
            },
            window,
            cx,
        );
    }

    fn cut(&mut self, _: &CutEntry, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only(window, cx) {
            return;
        }
        if let Some((path, _)) = self.target_entry() {
            self.clipboard = Some((path, ClipMode::Cut));
            cx.notify();
        }
    }

    fn copy(&mut self, _: &CopyEntry, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only(window, cx) {
            return;
        }
        if let Some((path, _)) = self.target_entry() {
            self.clipboard = Some((path, ClipMode::Copy));
            cx.notify();
        }
    }

    fn paste(&mut self, _: &PasteEntry, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only(window, cx) {
            return;
        }
        let Some((source, mode)) = self.clipboard.clone() else {
            return;
        };
        let (target, target_is_dir) = self.target();
        let dir = ops::paste_dir(&target, target_is_dir, &source);
        let mut dirs = vec![dir.clone()];
        if mode == ClipMode::Cut {
            dirs.push(parent_of(&source));
        }
        let into = dir.clone();
        let could_not_paste = language::text(cx, "files.tree.could_not_paste");
        let no_longer_exists = language::text(cx, "files.tree.no_longer_exists");
        let words = ops::Words::read(cx);
        self.run(
            dirs,
            move || {
                let exists = |p: &Path| p.symlink_metadata().is_ok();
                if !exists(&source) {
                    return Err(format!("“{}” {no_longer_exists}", file_name(&source)));
                }
                let Some(dest) =
                    ops::paste_destination(&source, source.is_dir(), &into, mode, &words, exists)?
                else {
                    return Ok(None);
                };
                match mode {
                    ClipMode::Copy => ops::copy_all(&source, &dest),
                    ClipMode::Cut => ops::move_entry(&source, &dest),
                }
                .map_err(|e| format!("{could_not_paste} “{}”: {e}", file_name(&source)))?;
                Ok(Some((source, dest)))
            },
            move |this, moved, _, cx| {
                let Some((source, dest)) = moved else {
                    return;
                };
                if mode == ClipMode::Cut {
                    this.moved(&source, &dest);
                    this.clipboard = None;
                }
                if dir != this.root && this.expanded.insert(dir.clone()) {
                    this.load_dir(dir, cx);
                }
                this.selected = Some(dest);
                this.rebuild_rows();
                cx.notify();
            },
            window,
            cx,
        );
    }

    fn move_to_trash(&mut self, _: &MoveToTrash, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only(window, cx) {
            return;
        }
        let Some((path, _)) = self.target_entry() else {
            return;
        };
        let parent = parent_of(&path);
        let could_not_move = language::text(cx, "files.tree.could_not_move");
        let to_trash = language::text(cx, "files.tree.to_trash");
        // Keep the place in the list: the next row, else the previous one.
        let next = self.row_index(&path).and_then(|ix| {
            let depth = self.rows[ix].depth;
            let past = self.rows[ix + 1..]
                .iter()
                .find(|r| r.depth <= depth)
                .or_else(|| self.rows[..ix].last());
            match past.map(|r| &r.item) {
                Some(Item::Entry(e)) => Some(e.path.clone()),
                _ => None,
            }
        });
        self.run(
            vec![parent],
            move || {
                trash::move_to_trash(&path)
                    .map(|_| path.clone())
                    .map_err(|e| format!("{could_not_move} “{}” {to_trash}: {e}", file_name(&path)))
            },
            move |this, path, _, cx| {
                this.forget(&path);
                this.selected = next;
                this.rebuild_rows();
                cx.notify();
            },
            window,
            cx,
        );
    }

    /// Run a filesystem `job` off the UI thread, then re-list `dirs` and
    /// re-read git status. Failures show as a warning toast.
    fn run<T: Send + 'static>(
        &mut self,
        dirs: Vec<PathBuf>,
        job: impl FnOnce() -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { job() }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(value) => done(this, value, window, cx),
                    Err(message) => window.push_notification(Notification::warning(message), cx),
                }
                this.reload_dirs(dirs, cx);
                this.refresh_git(cx);
            });
        })
        .detach();
    }

    /// `from` now lives at `to`: open folders, the selection and the
    /// clipboard follow it; its cached listings are dropped and re-read.
    fn moved(&mut self, from: &Path, to: &Path) {
        let follow = |path: &Path| -> Option<PathBuf> {
            let rest = path.strip_prefix(from).ok()?;
            Some(if rest.as_os_str().is_empty() {
                to.to_path_buf()
            } else {
                to.join(rest)
            })
        };
        self.expanded = self
            .expanded
            .drain()
            .map(|p| follow(&p).unwrap_or(p))
            .collect();
        self.children.retain(|dir, _| !dir.starts_with(from));
        if let Some(path) = self.selected.as_deref().and_then(follow) {
            self.selected = Some(path);
        }
        if let Some((path, mode)) = &self.clipboard
            && let Some(path) = follow(path)
        {
            self.clipboard = Some((path, *mode));
        }
    }

    /// `path` is gone: drop what the tree remembers under it.
    fn forget(&mut self, path: &Path) {
        self.expanded.retain(|p| !p.starts_with(path));
        self.children.retain(|dir, _| !dir.starts_with(path));
        if self
            .selected
            .as_deref()
            .is_some_and(|p| p.starts_with(path))
        {
            self.selected = None;
        }
        if self
            .clipboard
            .as_ref()
            .is_some_and(|(p, _)| p.starts_with(path))
        {
            self.clipboard = None;
        }
    }

    // ── Inline name field ─────────────────────────────────────────────────

    /// A name field for a new file or folder, in the selected folder (or the
    /// selected file's).
    fn start_new(&mut self, is_dir: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only(window, cx) {
            return;
        }
        let (target, target_is_dir) = self.target();
        let dir = if target_is_dir {
            target
        } else {
            parent_of(&target)
        };
        if dir != self.root
            && self.expanded.insert(dir.clone())
            && !self.children.contains_key(&dir)
        {
            self.load_dir(dir.clone(), cx);
        }
        let placeholder = if is_dir {
            language::text(cx, "files.tree.folder_name")
        } else {
            language::text(cx, "files.tree.file_name")
        };
        self.begin_edit(
            EditTarget::New { dir, is_dir },
            "",
            &placeholder,
            window,
            cx,
        );
        if let Some(ix) = self
            .rows
            .iter()
            .position(|r| matches!(r.item, Item::Draft { .. }))
        {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
    }

    fn begin_edit(
        &mut self,
        target: EditTarget,
        value: &str,
        placeholder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_edit(false, window, cx);
        let value = value.to_string();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(value)
                .placeholder(placeholder)
        });
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                // Enter commits, and so does clicking away (like editors do).
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    this.finish_edit(true, window, cx)
                }
                _ => {}
            },
        );
        input.update(cx, |state, cx| state.focus(window, cx));
        self.editing = Some(Editing {
            target,
            input,
            _subscription: subscription,
        });
        self.rebuild_rows();
        cx.notify();
    }

    fn cancel_edit(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_edit(false, window, cx);
    }

    fn finish_edit(&mut self, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else {
            return;
        };
        // Enter and Escape hand the keyboard back to the tree; a click
        // elsewhere keeps its new focus.
        if editing.input.focus_handle(cx).is_focused(window) {
            self.focus.focus(window, cx);
        }
        let typed = editing.input.read(cx).value().to_string();
        self.rebuild_rows();
        cx.notify();
        if !commit {
            return;
        }
        match editing.target {
            EditTarget::Rename(from) => {
                let words = ops::Words::read(cx);
                let name = match ops::check_name(&typed, &words) {
                    Ok(name) => name,
                    Err(message) => {
                        window.push_notification(Notification::warning(message), cx);
                        return;
                    }
                };
                if from.file_name().is_some_and(|n| n == name) {
                    return;
                }
                let to = from.with_file_name(name);
                let could_not_rename = language::text(cx, "files.tree.could_not_rename");
                self.run(
                    vec![parent_of(&from)],
                    move || {
                        ops::rename(&from, &to, &words)
                            .map(|_| (from.clone(), to))
                            .map_err(|e| format!("{could_not_rename} “{}”: {e}", file_name(&from)))
                    },
                    |this, (from, to), _, cx| {
                        this.moved(&from, &to);
                        this.selected = Some(to.clone());
                        let reopened: Vec<PathBuf> = this
                            .expanded
                            .iter()
                            .filter(|p| p.starts_with(&to))
                            .cloned()
                            .collect();
                        this.reload_dirs(reopened, cx);
                        this.rebuild_rows();
                        cx.notify();
                    },
                    window,
                    cx,
                );
            }
            EditTarget::New { dir, is_dir } => {
                if typed.trim().is_empty() {
                    return;
                }
                let words = ops::Words::read(cx);
                let path = match ops::new_entry_path(&dir, &typed, &words) {
                    Ok(path) => path,
                    Err(message) => {
                        window.push_notification(Notification::warning(message), cx);
                        return;
                    }
                };
                let created = path.clone();
                let could_not_create = language::text(cx, "files.tree.could_not_create");
                self.run(
                    vec![dir.clone()],
                    move || {
                        ops::create(&created, is_dir)
                            .map(|_| created.clone())
                            .map_err(|e| {
                                format!("{could_not_create} “{}”: {e}", file_name(&created))
                            })
                    },
                    move |this, path, _, cx| {
                        // `a/b/c.rs` shows with its new folders open.
                        let folders: Vec<PathBuf> = path
                            .ancestors()
                            .skip(1)
                            .take_while(|p| *p != dir)
                            .map(Path::to_path_buf)
                            .collect();
                        for folder in folders {
                            if this.expanded.insert(folder.clone()) {
                                this.load_dir(folder, cx);
                            }
                        }
                        this.selected = Some(path.clone());
                        if !is_dir {
                            cx.emit(FileTreeEvent::Open(path));
                        }
                        cx.notify();
                    },
                    window,
                    cx,
                );
            }
        }
    }

    // ── Rendering ─────────────────────────────────────────────────────────

    fn render_row(&self, row: &Row, cx: &mut Context<Self>) -> Stateful<Div> {
        let entry = match &row.item {
            Item::Entry(entry) => entry,
            Item::Draft { is_dir } => {
                let icon = if *is_dir {
                    (IconName::Folder, ui::muted())
                } else {
                    (IconName::File, ui::muted())
                };
                return row_shell("file-tree-draft".into(), row.depth, true)
                    .child(div().w(rems(14. / 16.)))
                    .child(Icon::new(icon.0).small().text_color(icon.1))
                    .children(self.render_name_field(cx));
            }
        };
        let selected = self.selected.as_ref() == Some(&entry.path);
        let open = entry.is_dir && self.expanded.contains(&entry.path);
        let status = self.changed.get(&entry.path).copied();
        let dirty = entry.is_dir && self.dirty_dirs.contains(&entry.path);
        let cut = matches!(&self.clipboard, Some((p, ClipMode::Cut)) if *p == entry.path);
        let renaming = matches!(
            self.editing.as_ref().map(|e| &e.target),
            Some(EditTarget::Rename(p)) if *p == entry.path
        );
        let dim = entry.hidden || entry.ignored || cut;
        let (icon, tint) = if entry.is_dir {
            (
                if open {
                    IconName::FolderOpen
                } else {
                    IconName::Folder
                },
                ui::muted(),
            )
        } else {
            file_icon(&entry.name)
        };
        let name_color = match status {
            Some(s) if !cut => status_color(s),
            _ if dim => ui::faint(),
            _ => ui::fg(),
        };
        let id = SharedString::from(entry.path.to_string_lossy().into_owned());
        let shell = row_shell(id, row.depth, selected || renaming)
            .debug_selector({
                let name = entry.name.clone();
                move || format!("file-tree-row-{name}")
            })
            .role(Role::TreeItem)
            .aria_label(entry.name.clone())
            .aria_level(row.depth + 1)
            .aria_selected(selected)
            .when(entry.is_dir, |d| d.aria_expanded(open))
            .child(
                div()
                    .w(rems(14. / 16.))
                    .flex()
                    .justify_center()
                    .when(entry.is_dir, |d| {
                        d.child(
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .xsmall()
                            .text_color(ui::faint()),
                        )
                    }),
            )
            .child(
                Icon::new(icon)
                    .small()
                    .text_color(if dim { tint.opacity(0.55) } else { tint }),
            );
        if renaming {
            return shell.children(self.render_name_field(cx));
        }
        let click = entry.clone();
        let menu_target = entry.path.clone();
        // An open folder of another machine's that couldn't be listed, or
        // was listed in part, says so on its row.
        let note = open.then(|| self.listing_note(&entry.path, cx)).flatten();
        let tip = match &note {
            Some((_, text)) => format!("{}\n{text}", entry.name),
            None => entry.name.clone(),
        };
        let note_icon = note.map(|(icon, _)| {
            let name = entry.name.clone();
            let color = if icon == IconName::CircleAlert {
                ui::warning()
            } else {
                ui::faint()
            };
            div()
                .flex_none()
                .debug_selector(move || format!("file-tree-row-note-{name}"))
                .child(Icon::new(icon).xsmall().text_color(color))
        });
        shell
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(13. / 16.))
                    .text_color(name_color)
                    .when(selected, |d| d.font_weight(FontWeight::MEDIUM))
                    .child(entry.name.clone()),
            )
            .children(note_icon)
            .when(dirty, |d| {
                d.child(
                    div()
                        .size(rems(5. / 16.))
                        .rounded_full()
                        .bg(ui::warning().opacity(0.8)),
                )
            })
            .when_some(status, |d, s| {
                d.child(
                    div()
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(10.5))
                        .text_color(status_color(s))
                        .child(status_letter(s).to_string()),
                )
            })
            .cursor_pointer()
            // Dragged onto an agent tab, the row attaches there, as a path
            // dropped from Finder does (S12). A click that doesn't travel
            // still opens or toggles it. Another machine's isn't a file here
            // to attach.
            .when(self.there.is_none(), |d| {
                d.on_drag(
                    FileDrag::new(entry.path.clone(), entry.name.clone(), entry.is_dir),
                    |drag, _, _, cx| cx.new(|_| drag.clone()),
                )
            })
            // Bubbles before the context menu opens, so it acts on this row.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.selected = Some(menu_target.clone());
                    this.focus.focus(window, cx);
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.click_entry(&click, event.click_count(), window, cx)
            }))
    }

    /// The inline name field of the edit in progress.
    fn render_name_field(&self, cx: &mut Context<Self>) -> Option<Div> {
        let editing = self.editing.as_ref()?;
        Some(
            div()
                .flex_1()
                .min_w_0()
                .h(rems(20. / 16.))
                .px_1()
                .flex()
                .items_center()
                .rounded(rems(5. / 16.))
                .bg(ui::well())
                .text_size(rems(13. / 16.))
                .on_action(cx.listener(Self::cancel_edit))
                .child(Input::new(&editing.input).appearance(false).xsmall()),
        )
    }

    fn render_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let body = if self.rows.is_empty() {
            let text = if let Some(why) = self.unlisted.get(&self.root) {
                why.clone()
            } else if self.children.contains_key(&self.root) {
                language::text(cx, "files.tree.empty")
            } else {
                language::text(cx, "files.tree.loading")
            };
            empty_state(IconName::FolderOpen, text).into_any_element()
        } else {
            // `UniformList` takes no role, so a node around it holds the
            // rows as one tree; each row says its depth with its level.
            div()
                .id("file-tree")
                .role(Role::Tree)
                .aria_label(language::text(cx, "files.tree.tab.files"))
                .size_full()
                .child(
                    uniform_list(
                        "file-tree-rows",
                        self.rows.len(),
                        cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                            let rows = this.rows.clone();
                            rows[range]
                                .iter()
                                .map(|row| this.render_row(row, cx).test_support())
                                .collect::<Vec<_>>()
                        }),
                    )
                    .size_full()
                    .p_1p5()
                    .track_scroll(&self.scroll),
                )
                .into_any_element()
        };
        // Over the rows the root shows: why it couldn't be listed again, or
        // that they are only its first entries.
        let body = match self
            .listing_note(&self.root, cx)
            .filter(|_| !self.rows.is_empty())
        {
            Some((icon, text)) => {
                let selector = if icon == IconName::CircleAlert {
                    "file-tree-unlisted"
                } else {
                    "file-tree-cut"
                };
                v_flex()
                    .size_full()
                    .child(
                        h_flex()
                            .debug_selector(move || selector.into())
                            .flex_none()
                            .items_start()
                            .gap_1p5()
                            .px_3()
                            .py_1p5()
                            .text_size(rems(12. / 16.))
                            .text_color(ui::muted())
                            .child(Icon::new(icon).xsmall().text_color(ui::faint()))
                            .child(div().flex_1().min_w_0().child(text)),
                    )
                    .child(div().flex_1().min_h_0().child(body))
                    .into_any_element()
            }
            None => body,
        };
        let tree = cx.entity().downgrade();
        div()
            .id("file-tree-files")
            .track_focus(&self.focus)
            // Not while a name field is open: its keys are its own.
            .when(self.editing.is_none(), |d| {
                let ctx = if crate::shared::vim_keys::enabled(cx) {
                    "FileTree vim"
                } else {
                    "FileTree"
                };
                d.key_context(ctx)
            })
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::open_to_side))
            .on_action(cx.listener(Self::open_in_new_tab))
            .on_action(cx.listener(Self::open_with_default_app))
            .on_action(cx.listener(Self::insert_path))
            .on_action(cx.listener(Self::copy_path))
            .on_action(cx.listener(Self::copy_relative_path))
            .on_action(cx.listener(Self::reveal))
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(Self::new_folder))
            .on_action(cx.listener(Self::rename))
            .on_action(cx.listener(Self::duplicate))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::move_to_trash))
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_first))
            .on_action(cx.listener(Self::select_last))
            .on_action(cx.listener(Self::collapse_selected))
            .on_action(cx.listener(Self::expand_selected))
            .relative()
            .flex_1()
            .min_h_0()
            // A right click off the rows targets the root; a row's own
            // handler (bubble phase, later) retargets it.
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if event.button == MouseButton::Right {
                    this.selected = None;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.focus.focus(window, cx)),
            )
            .child(body)
            .vertical_scrollbar(&self.scroll)
            .context_menu(move |menu, window, cx| match tree.upgrade() {
                Some(tree) => tree.read(cx).context_menu(menu, cx, window.rem_size()),
                None => menu,
            })
            .into_any_element()
    }

    /// The right-click menu for the target entry, Tern's layout: open,
    /// paths, reveal, edit, trash. Items dispatch the tree's actions, so the
    /// shortcuts show beside them.
    fn context_menu(&self, menu: PopupMenu, cx: &App, rem_size: Pixels) -> PopupMenu {
        let (_, is_dir) = self.target();
        let entry = self.target_entry().is_some();
        let item = |key: &'static str, icon: IconName, action: Box<dyn Action>| {
            PopupMenuItem::new(language::text(cx, key))
                .icon(Icon::new(icon))
                .action(action)
        };
        let menu = menu
            .action_context(self.focus.clone())
            .min_w(rems(250. / 16.).to_pixels(rem_size));
        if let Some(machine) = self.there.as_ref().and_then(Folder::machine) {
            return self.read_only_menu(menu, is_dir, machine.name(), cx);
        }
        let menu = if is_dir {
            menu.item(item(
                "files.tree.menu_new_file",
                IconName::FilePlus,
                Box::new(NewFile),
            ))
            .item(item(
                "files.tree.menu_new_folder",
                IconName::FolderPlus,
                Box::new(NewFolder),
            ))
        } else {
            menu.item(item("files.tree.menu_open", IconName::File, Box::new(Open)))
                .item(item(
                    "files.tree.menu_open_side",
                    IconName::Columns2,
                    Box::new(OpenToSide),
                ))
                .item(item(
                    "files.tree.menu_open_tab",
                    IconName::Plus,
                    Box::new(OpenInNewTab),
                ))
                .item(item(
                    "files.tree.menu_open_default",
                    IconName::ArrowUpRight,
                    Box::new(OpenWithDefaultApp),
                ))
        };
        let menu = menu
            .separator()
            .item(item(
                "files.tree.menu_insert_path",
                IconName::Terminal,
                Box::new(InsertPath),
            ))
            .item(item(
                "files.tree.menu_copy_path",
                IconName::Copy,
                Box::new(CopyPath),
            ))
            .item(item(
                "files.tree.menu_copy_rel_path",
                IconName::Copy,
                Box::new(CopyRelativePath),
            ))
            .separator()
            .item(item(
                reveal_key(),
                IconName::FolderInput,
                Box::new(RevealInFinder),
            ))
            .separator();
        let menu = if entry {
            menu.item(item(
                "files.tree.menu_rename",
                IconName::Pencil,
                Box::new(Rename),
            ))
            .item(item(
                "files.tree.menu_duplicate",
                IconName::CopyPlus,
                Box::new(Duplicate),
            ))
            .item(item(
                "files.tree.menu_cut",
                IconName::Scissors,
                Box::new(CutEntry),
            ))
            .item(item(
                "files.tree.menu_copy",
                IconName::Copy,
                Box::new(CopyEntry),
            ))
        } else {
            menu
        };
        let menu = menu.item(
            item(
                "files.tree.menu_paste",
                IconName::ClipboardPaste,
                Box::new(PasteEntry),
            )
            .disabled(self.clipboard.is_none()),
        );
        if entry {
            menu.separator().item(item(
                "files.tree.menu_trash",
                IconName::Trash,
                Box::new(MoveToTrash),
            ))
        } else {
            menu
        }
    }

    /// [`Self::context_menu`] for another machine's folder: opening a file
    /// (read there) and its paths; what would change it or open it in an
    /// app here is left out, and the last line says why.
    fn read_only_menu(&self, menu: PopupMenu, is_dir: bool, machine: &str, cx: &App) -> PopupMenu {
        let item = |key: &'static str, icon: IconName, action: Box<dyn Action>| {
            PopupMenuItem::new(language::text(cx, key))
                .icon(Icon::new(icon))
                .action(action)
        };
        let menu = if is_dir {
            menu
        } else {
            menu.item(item("files.tree.menu_open", IconName::File, Box::new(Open)))
                .separator()
        };
        menu.item(item(
            "files.tree.menu_insert_path",
            IconName::Terminal,
            Box::new(InsertPath),
        ))
        .item(item(
            "files.tree.menu_copy_path",
            IconName::Copy,
            Box::new(CopyPath),
        ))
        .item(item(
            "files.tree.menu_copy_rel_path",
            IconName::Copy,
            Box::new(CopyRelativePath),
        ))
        .separator()
        .item(
            PopupMenuItem::new(crate::features::remote::read_only(machine, cx))
                .icon(Icon::new(IconName::Lock))
                .disabled(true),
        )
    }

    /// The ⋯ menu: view options for the whole tree.
    fn more_menu(
        &self,
        menu: PopupMenu,
        tree: WeakEntity<Self>,
        cx: &App,
        rem_size: Pixels,
    ) -> PopupMenu {
        let act = |f: fn(&mut Self, &mut Context<Self>)| {
            let tree = tree.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = tree.update(cx, f);
            }
        };
        let root = self.root.clone();
        let menu = menu
            .min_w(rems(220. / 16.).to_pixels(rem_size))
            .item(
                PopupMenuItem::new(language::text(cx, "files.tree.refresh"))
                    .icon(Icon::new(IconName::RefreshCw))
                    .on_click(act(Self::refresh)),
            )
            .item(
                PopupMenuItem::new(language::text(cx, "files.tree.collapse_all"))
                    .icon(Icon::new(IconName::ChevronsDownUp))
                    .on_click(act(Self::collapse_all)),
            );
        // Another machine's folder isn't one here to show or open in an app.
        if self.there.is_some() {
            return menu.separator().item(
                PopupMenuItem::new(language::text(cx, "files.tree.show_ignored"))
                    .checked(self.show_ignored)
                    .on_click(act(Self::toggle_ignored)),
            );
        }
        let menu = menu
            .item(
                PopupMenuItem::new(language::text(cx, reveal_key()))
                    .icon(Icon::new(IconName::FolderInput))
                    .on_click({
                        let root = root.clone();
                        move |_, _, cx| cx.reveal_path(&root)
                    }),
            )
            .separator();
        let open_in = language::text(cx, "files.tree.open_in");
        let could_not_open = language::text(cx, "files.tree.could_not_open");
        let menu = self.ides.iter().fold(menu, |menu, ide| {
            let (ide, root) = (ide.clone(), root.clone());
            let could_not_open = could_not_open.clone();
            menu.item(
                PopupMenuItem::new(format!("{open_in} {}", ide.name))
                    .icon(Icon::new(IconName::CodeXml))
                    .on_click(move |_, window, cx| {
                        if let Err(err) = ides::open(&ide, &root) {
                            window.push_notification(
                                Notification::error(format!(
                                    "{could_not_open} {}: {err}",
                                    ide.name
                                )),
                                cx,
                            );
                        }
                    }),
            )
        });
        let menu = if self.ides.is_empty() {
            menu
        } else {
            menu.separator()
        };
        menu.item(
            PopupMenuItem::new(language::text(cx, "files.tree.show_ignored"))
                .checked(self.show_ignored)
                .on_click(act(Self::toggle_ignored)),
        )
    }

    fn header_button(id: &'static str, icon: IconName, tooltip: String) -> ActionButton {
        ActionButton::new(id)
            .ghost()
            .xsmall()
            .icon(Icon::new(icon))
            .tooltip(tooltip)
    }

    /// One of the Files / Changes / Branches icon tabs.
    fn tab_button(
        &self,
        tab: Tab,
        icon: IconName,
        label_key: &'static str,
        count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.tab == tab;
        let label = language::text(cx, label_key);
        ui::sidebar_section_tab(icon, label, count, active)
            .on_click(cx.listener(move |this, _, window, cx| this.set_tab(tab, window, cx)))
            .test_support()
    }
}

impl Render for FileTreeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let unavailable = |reason: String| {
            v_flex()
                .debug_selector(|| "file-tree-unavailable".into())
                .size_full()
                .min_h_0()
                .p_4()
                .gap_2()
                .text_xs()
                .text_color(ui::muted())
                .child(Icon::new(IconName::Monitor).small())
                .child(reason)
        };
        // Git that another machine runs, and Files another machine lists,
        // stay; only what doesn't gives way to the reason.
        let (files_unavailable, git_unavailable) = match self.unavailable.clone() {
            Some(reason) if self.remote.is_none() && self.there.is_none() => {
                return unavailable(reason);
            }
            Some(reason) if self.remote.is_none() => (None, Some(reason)),
            reason => (reason.filter(|_| self.there.is_none()), None),
        };
        let files = self.tab == Tab::Files;
        let local_files = files && files_unavailable.is_none();
        let tree = cx.entity().downgrade();
        // Another machine's folder: the owner browses that machine's.
        let change_folder = match self.there.as_ref().and_then(Folder::machine) {
            Some(machine) => {
                language::text(cx, "files.tree.change_folder_remote").replace("{}", machine.name())
            }
            None => language::text(cx, "files.tree.change_folder"),
        };
        let header = h_flex()
            .h(rems(40. / 16.))
            .pl_3()
            .pr_1p5()
            .gap_0p5()
            .flex_none()
            .child(
                h_flex()
                    .id("file-tree-change-folder")
                    .debug_selector(|| "file-tree-change-folder".into())
                    .role(Role::Button)
                    .aria_label(change_folder.clone())
                    .flex_1()
                    .min_w_0()
                    .h(rems(26. / 16.))
                    .ml_neg_1()
                    .px_1()
                    .gap_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(ui::surface_hover().opacity(0.6)))
                    .child(Icon::new(IconName::Folder).small().text_color(ui::muted()))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(rems(13.5 / 16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ui::fg())
                            .child(self.name.clone()),
                    )
                    .tooltip(move |window, cx| {
                        Tooltip::new(change_folder.clone()).build(window, cx)
                    })
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(FileTreeEvent::ChooseFolder)))
                    .test_support(),
            )
            .when(local_files && self.there.is_none(), |d| {
                d.child(
                    Self::header_button(
                        "file-tree-new-file",
                        IconName::FilePlus,
                        language::text(cx, "files.tree.new_file"),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.start_new(false, window, cx))),
                )
                .child(
                    Self::header_button(
                        "file-tree-new-folder",
                        IconName::FolderPlus,
                        language::text(cx, "files.tree.new_folder"),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.start_new(true, window, cx))),
                )
            })
            .when(local_files, |d| {
                d.child(
                    Self::header_button(
                        "file-tree-more",
                        IconName::Ellipsis,
                        language::text(cx, "files.tree.more"),
                    )
                    .dropdown_menu(move |menu, window, cx| {
                        match tree.upgrade() {
                            Some(view) => {
                                view.read(cx)
                                    .more_menu(menu, tree.clone(), cx, window.rem_size())
                            }
                            None => menu,
                        }
                    }),
                )
            });
        // Only the visible tab polls git, so the badge reads whichever one is
        // live: the Changes view on its tab, the tree's own snapshot elsewhere.
        let change_count = match (&self.tab, &self.git) {
            _ if git_unavailable.is_some() => 0,
            _ if self.remote.is_some() => self.changes.read(cx).change_count(),
            (Tab::Changes, _) | (_, None) => self.changes.read(cx).change_count(),
            (_, Some(state)) => state.as_ref().map_or(0, |s| s.shown().files.len()),
        };
        let tabs = h_flex()
            .id("files-tree-tabs")
            .role(Role::TabList)
            .aria_label(language::text(cx, "files.tree.tabs"))
            .flex_none()
            .px_2()
            .pb_1p5()
            .gap_1()
            .when(self.original_tabs, |d| {
                d.child(self.tab_button(Tab::Files, IconName::Files, "files.tree.tab.files", 0, cx))
            })
            .child(self.tab_button(
                Tab::Changes,
                IconName::Diff,
                "files.tree.tab.changes",
                change_count,
                cx,
            ))
            .child(self.tab_button(
                Tab::Branches,
                IconName::GitBranch,
                "files.tree.tab.branches",
                0,
                cx,
            ))
            .when(self.integrated_history || !self.original_tabs, |d| {
                d.child(
                    ui::sidebar_section_tab(
                        IconName::GitGraph,
                        language::text(cx, "files.tree.tab.history"),
                        0,
                        false,
                    )
                    .role(Role::Tab)
                    .aria_label(language::text(cx, "files.tree.tab.history"))
                    .aria_selected(false)
                    .on_click(cx.listener(|this, _, window, cx| {
                        // No Git for the tab: says why, as its tabs do.
                        if let Some(why) = this
                            .unavailable
                            .clone()
                            .filter(|_| this.remote.is_none() && this.there.is_some())
                        {
                            window.push_notification(Notification::info(why), cx);
                            return;
                        }
                        let repo = this.git.as_ref().and_then(|git| git.as_ref()).map_or_else(
                            || Folder::here(this.local_root()),
                            |state| state.toplevel.clone(),
                        );
                        // Another machine's, while the focused tab works there.
                        let repo = this.remote.clone().unwrap_or(repo);
                        this.open_history(&repo, window, cx);
                    }))
                    .test_support(),
                )
            });
        // Finding a file, under the tabs while the tree shows (this
        // computer's: the finder searches here).
        let search = (local_files && self.there.is_none()).then(|| {
            h_flex().flex_none().px_2().pb_1p5().child(
                ui::field()
                    .id("file-tree-search")
                    .role(Role::Button)
                    .aria_label(language::text(cx, "files.tree.search"))
                    .flex_1()
                    .min_w_0()
                    .h(rems(30. / 16.))
                    .cursor_pointer()
                    .hover(|s| s.border_color(ui::petal().opacity(0.45)))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(FileTreeEvent::SearchFiles)))
                    .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
                    .child(
                        div()
                            .text_size(rems(12.5 / 16.))
                            .text_color(ui::faint())
                            .child(language::text(cx, "files.tree.search")),
                    )
                    .test_support(),
            )
        });
        // The repository at a glance, where the eye ends: the branch (a
        // click shows the branches) and what's changed (a click, the
        // changes), of the worktree the focused tab works in; the count is
        // the badge's, so the two never disagree.
        let footer = self
            .git
            .as_ref()
            .and_then(|git| git.as_ref())
            // This computer's repository, while Files and Git show this
            // computer's.
            .filter(|_| self.remote.is_none() && self.there.is_none())
            .map(|state| {
                let branch = state
                    .shown()
                    .branch
                    .clone()
                    .unwrap_or_else(|| language::text(cx, "files.tree.detached"));
                let branches_tip = language::text(cx, "files.tree.tip_branches");
                let changes_tip = language::text(cx, "files.tree.tip_changes");
                let changed = change_count;
                h_flex()
                    .flex_none()
                    .h(rems(34. / 16.))
                    .mx_2()
                    .mb_2()
                    .px_2()
                    .gap_2()
                    .rounded_lg()
                    .bg(ui::surface())
                    .child(
                        h_flex()
                            .id("file-tree-branch")
                            .role(Role::Button)
                            .aria_label(branches_tip.clone())
                            .flex_1()
                            .min_w_0()
                            .gap_1p5()
                            .cursor_pointer()
                            .text_color(ui::muted())
                            .hover(|s| s.text_color(ui::fg()))
                            .tooltip(move |window, cx| {
                                Tooltip::new(branches_tip.clone()).build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_tab(Tab::Branches, window, cx)
                            }))
                            .child(
                                Icon::new(IconName::GitBranch)
                                    .xsmall()
                                    .text_color(ui::champagne()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(ui::mono())
                                    .text_size(ui::code_rems(12.))
                                    .child(branch),
                            )
                            .test_support(),
                    )
                    .child(
                        h_flex()
                            .id("file-tree-changed")
                            .role(Role::Button)
                            .aria_label(changes_tip.clone())
                            .flex_none()
                            .gap_1()
                            .cursor_pointer()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(11.5))
                            .text_color(if changed > 0 {
                                ui::warning()
                            } else {
                                ui::faint()
                            })
                            .hover(|s| s.text_color(ui::fg()))
                            .tooltip(move |window, cx| {
                                Tooltip::new(changes_tip.clone()).build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_tab(Tab::Changes, window, cx)
                            }))
                            .child(if changed > 0 {
                                format!("±{changed}")
                            } else {
                                language::text(cx, "files.tree.clean")
                            })
                            .test_support(),
                    )
            });
        // The workspace's right sidebar slot paints the rounded glass; a fill here
        // would show square corners past it (GPUI clips to rectangles).
        v_flex()
            .size_full()
            .min_h_0()
            .child(header)
            .when(self.original_tabs || !files, |d| d.child(tabs))
            .children(search)
            .child(match (self.tab, git_unavailable) {
                (Tab::Files, _) => match files_unavailable {
                    Some(reason) => unavailable(reason).flex_1().into_any_element(),
                    None => self.render_files(cx),
                },
                (_, Some(reason)) => unavailable(reason).flex_1().into_any_element(),
                (Tab::Changes, None) => div()
                    .flex_1()
                    .min_h_0()
                    .child(self.changes.clone())
                    .into_any_element(),
                (Tab::Branches, None) => div()
                    .flex_1()
                    .min_h_0()
                    .child(self.refs.clone())
                    .into_any_element(),
            })
            .children(footer)
    }
}

/// The frame every tree row shares: height, indent, hover and selection.
fn row_shell(id: SharedString, depth: usize, highlighted: bool) -> Stateful<Div> {
    h_flex()
        .id(id)
        .h(rems(ROW_HEIGHT / 16.))
        .w_full()
        .pl(rems((6. + depth as f32 * INDENT) / 16.))
        .pr_2()
        .gap_1p5()
        .rounded_md()
        // The keyboard cursor, as the palette marks its choice: a tint and a
        // hairline that stay readable on any theme (the border is always there
        // so the row never shifts).
        .border_1()
        .when(highlighted, |d| {
            d.bg(ui::accent().opacity(0.14))
                .border_color(ui::accent().opacity(0.45))
        })
        .when(!highlighted, |d| {
            d.border_color(gpui_kit::transparent_black())
                .hover(|s| s.bg(ui::surface_hover()))
        })
}

fn empty_state(icon: IconName, text: String) -> Div {
    v_flex()
        .flex_1()
        .items_center()
        .justify_center()
        .gap_2()
        .p_6()
        .child(Icon::new(icon).text_color(ui::faint()))
        .child(
            div()
                .text_size(rems(12. / 16.))
                .text_color(ui::muted())
                .child(text),
        )
}

/// Untracked files read as `U`, like editors show them.
fn status_letter(status: char) -> char {
    if status == '?' { 'U' } else { status }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn parent_of(path: &Path) -> PathBuf {
    path.parent().unwrap_or(path).to_path_buf()
}

fn paths(state: &GitState) -> Vec<&str> {
    state
        .snapshot
        .files
        .iter()
        .map(|f| f.path.as_str())
        .collect()
}

/// What a click on a tree row does, by click count.
enum ClickOutcome {
    /// Folders toggle open and closed.
    Toggle,
    /// A file opens in the tab's preview pane.
    Open,
    /// The second press of a double click opens nothing more.
    Nothing,
}

fn click_outcome(is_dir: bool, clicks: usize) -> ClickOutcome {
    if is_dir {
        ClickOutcome::Toggle
    } else if clicks == 1 {
        ClickOutcome::Open
    } else {
        ClickOutcome::Nothing
    }
}

fn read_show_ignored(path: &Path) -> bool {
    themes::read_key(path, "showIgnoredFiles")
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

fn write_show_ignored(path: &Path, show: bool) -> std::io::Result<()> {
    themes::write_key(path, "showIgnoredFiles", show.into())
}

#[cfg(test)]
mod show_ignored_tests {
    use super::{read_show_ignored, write_show_ignored};
    use std::path::PathBuf;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "gentle-show-ignored-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[gpui::test]
    fn open_trees_follow_ignored_choice(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::AppContext as _;

        let dir = Scratch::new();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(super::ShowIgnored {
                value: false,
                path: Some(dir.0.join("settings.json")),
            });
        });
        let root = dir.0.clone();
        let (first, cx) =
            cx.add_window_view(|window, cx| super::FileTreeView::new(root.clone(), window, cx));
        let second =
            cx.update(|window, cx| cx.new(|cx| super::FileTreeView::new(root.clone(), window, cx)));
        cx.update(|_, cx| first.update(cx, |tree, cx| tree.toggle_ignored(cx)));
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(first.read(cx).show_ignored);
            assert!(second.read(cx).show_ignored, "other open tree follows");
        });
        let settings = dir.0.join("settings.json");
        assert!(read_show_ignored(&settings));
        let late =
            cx.update(|window, cx| cx.new(|cx| super::FileTreeView::new(root.clone(), window, cx)));
        cx.update(|_, cx| assert!(late.read(cx).show_ignored));
        cx.update(|_, cx| second.update(cx, |tree, cx| tree.toggle_ignored(cx)));
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(!first.read(cx).show_ignored);
            assert!(!second.read(cx).show_ignored);
            assert!(!late.read(cx).show_ignored);
        });
        assert!(!read_show_ignored(&settings));
    }

    #[test]
    fn show_ignored_defaults_to_false_for_missing_or_invalid_settings() {
        let dir = Scratch::new();
        let path = dir.0.join("settings.json");
        assert!(!read_show_ignored(&path));
        std::fs::write(&path, r#"{"showIgnoredFiles":"true"}"#).unwrap();
        assert!(!read_show_ignored(&path));
    }

    #[test]
    fn show_ignored_persists_both_values_and_preserves_other_settings() {
        let dir = Scratch::new();
        let path = dir.0.join("settings.json");
        std::fs::write(&path, r#"{"theme":"Studio","other":{"value":3}}"#).unwrap();
        write_show_ignored(&path, true).unwrap();
        assert!(read_show_ignored(&path));
        let settings: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(settings["theme"], "Studio");
        assert_eq!(settings["other"]["value"], 3);
        write_show_ignored(&path, false).unwrap();
        assert!(!read_show_ignored(&path));
        let settings: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(settings["showIgnoredFiles"], false);
        assert_eq!(settings["theme"], "Studio");
        assert_eq!(settings["other"]["value"], 3);
    }
}

#[cfg(test)]
mod click_tests {
    use super::{ClickOutcome, click_outcome};

    /// A single click opens a file; a folder toggles instead.
    #[test]
    fn a_single_click_opens_a_file_and_a_folder_toggles() {
        assert!(matches!(click_outcome(false, 1), ClickOutcome::Open));
        assert!(matches!(click_outcome(true, 1), ClickOutcome::Toggle));
    }

    /// The second press of a double click opens nothing more.
    #[test]
    fn the_second_press_of_a_double_click_opens_nothing_more() {
        assert!(matches!(click_outcome(false, 2), ClickOutcome::Nothing));
        assert!(matches!(click_outcome(true, 2), ClickOutcome::Toggle));
    }
}

#[cfg(test)]
mod drag_tests {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    use gpui_kit::AppContext as _;
    use gpui_kit::{
        Entity, InteractiveElement as _, IntoElement, Modifiers, MouseButton, ParentElement as _,
        Render, Styled as _, TestAppContext, VisualTestContext, Window, component::h_flex, div,
        point, px,
    };

    use super::{FileTreeEvent, FileTreeView};
    use crate::features::files::FileDrag;

    /// A scratch folder holding `report.pdf` and a `notes` folder, its own
    /// even when both tests run at once.
    fn folder() -> PathBuf {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("gs-tree-drag-src-{}-{n}", std::process::id()));
        std::fs::create_dir_all(dir.join("notes")).unwrap();
        std::fs::write(dir.join("report.pdf"), b"%PDF-1.7\n").unwrap();
        dir
    }

    /// The tree beside a target that keeps what is dropped on it.
    struct Host {
        tree: Entity<FileTreeView>,
        dropped: Rc<RefCell<Vec<FileDrag>>>,
        opened: Rc<RefCell<Vec<PathBuf>>>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            let dropped = self.dropped.clone();
            h_flex()
                .size_full()
                .child(div().w(px(240.)).h_full().child(self.tree.clone()))
                .child(
                    div()
                        .id("drop-receiver")
                        .flex_1()
                        .h_full()
                        .debug_selector(|| "drop-receiver".into())
                        .on_drop(move |drag: &FileDrag, _, _| {
                            dropped.borrow_mut().push(drag.clone())
                        }),
                )
        }
    }

    fn host(cx: &mut TestAppContext, root: PathBuf) -> (Entity<Host>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            cx.set_global(super::ShowIgnored {
                value: false,
                path: None,
            });
        });
        cx.add_window_view(|window, cx| {
            let tree = cx.new(|cx| FileTreeView::new(root, window, cx));
            let dropped = Rc::new(RefCell::new(Vec::new()));
            let opened = Rc::new(RefCell::new(Vec::new()));
            let seen = opened.clone();
            cx.subscribe(&tree, move |_, _, event: &FileTreeEvent, _| {
                if let FileTreeEvent::Open(path) = event {
                    seen.borrow_mut().push(path.clone());
                }
            })
            .detach();
            Host {
                tree,
                dropped,
                opened,
            }
        })
    }

    fn bounds(
        cx: &mut VisualTestContext,
        selector: &'static str,
    ) -> gpui_kit::Bounds<gpui_kit::Pixels> {
        cx.run_until_parked();
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("nothing drawn as {selector}"))
    }

    /// Drag from the row drawn as `from` onto the receiver, in steps, and let
    /// go there.
    fn drag(cx: &mut VisualTestContext, from: &'static str) {
        let start = bounds(cx, from).center();
        let to = bounds(cx, "drop-receiver").center();
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        for step in 1..=6 {
            let t = step as f32 / 6.;
            let at = point(
                start.x + (to.x - start.x) * t,
                start.y + (to.y - start.y) * t,
            );
            cx.simulate_mouse_move(at, Some(MouseButton::Left), Modifiers::none());
            cx.run_until_parked();
        }
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    }

    /// What the tree handed the target so far: each drag's path, name and
    /// whether it is a folder.
    fn dropped(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<(PathBuf, String, bool)> {
        host.read_with(cx, |host, _| {
            host.dropped
                .borrow()
                .iter()
                .map(|drag| (drag.path.clone(), drag.name.to_string(), drag.is_dir))
                .collect()
        })
    }

    /// S12: a row dragged out of the tree carries its path, file or folder, so
    /// an agent tab can take it as a drop.
    #[gpui::test]
    fn a_dragged_row_carries_its_path(cx: &mut TestAppContext) {
        let dir = folder();
        let (host, cx) = host(cx, dir.clone());

        drag(cx, "file-tree-row-report.pdf");
        let carried = dropped(&host, cx);
        assert_eq!(
            carried,
            vec![(dir.join("report.pdf"), "report.pdf".to_string(), false)],
            "the file row dragged its path"
        );

        drag(cx, "file-tree-row-notes");
        let carried = dropped(&host, cx);
        assert_eq!(
            carried,
            vec![
                (dir.join("report.pdf"), "report.pdf".to_string(), false),
                (dir.join("notes"), "notes".to_string(), true),
            ],
            "a folder row drags too, for the tab to refuse"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The tree's own gesture still works beside the drag: a click opens the
    /// file, without moving the pointer so no drag starts.
    #[gpui::test]
    fn clicking_a_file_row_still_opens_it(cx: &mut TestAppContext) {
        let dir = folder();
        let (host, cx) = host(cx, dir.clone());
        let at = bounds(cx, "file-tree-row-report.pdf").center();
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            host.read_with(cx, |host, _| host.opened.borrow().clone()),
            vec![dir.join("report.pdf")],
            "a click on the row still opens the file"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod remote_tests {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use gpui_kit::component::WindowExt as _;
    use gpui_kit::{Entity, TestAppContext, VisualTestContext};

    use super::{
        CopyEntry, CutEntry, Duplicate, FileTreeEvent, FileTreeView, Item, MoveToTrash, NewFile,
        NewFolder, OpenWithDefaultApp, PasteEntry, Rename, RevealInFinder,
    };
    use crate::features::git::{self, Folder};
    use crate::features::remote::{OpenFile, Runner};

    /// A fresh scratch folder named after `tag`.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gs-tree-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The paths the tree shows, in order.
    fn rows(tree: &Entity<FileTreeView>, cx: &mut VisualTestContext) -> Vec<PathBuf> {
        cx.run_until_parked();
        tree.read_with(cx, |tree, _| {
            tree.rows
                .iter()
                .filter_map(|row| match &row.item {
                    Item::Entry(entry) => Some(entry.path.clone()),
                    Item::Draft { .. } => None,
                })
                .collect()
        })
    }

    /// Everything under `dir`, relative, sorted: what changed here.
    fn contents(dir: &Path) -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = ignore::WalkBuilder::new(dir)
            .hidden(false)
            .ignore(false)
            .git_ignore(false)
            .build()
            .filter_map(Result::ok)
            .map(|e| e.path().strip_prefix(dir).unwrap().to_path_buf())
            .collect();
        all.sort();
        all
    }

    /// A remote tab's Files lists its machine's folder there, as the app's
    /// tree lists one here (`.gitignore` honored), every listing asked of
    /// that machine; a file opens read on that machine, never as one of
    /// this computer's. What would change a file, or open it in an app
    /// here, says why it doesn't and changes nothing. Back on this
    /// computer, the tree is this computer's again, listed here.
    #[gpui::test]
    fn another_machines_folder_lists_there_and_changes_nothing(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (here, local) = (scratch("there"), scratch("here"));
        std::fs::write(here.join(".gitignore"), "*.log\n").unwrap();
        std::fs::create_dir_all(here.join("src")).unwrap();
        for file in ["main.rs", "debug.log", "src/lib.rs"] {
            std::fs::write(here.join(file), "x").unwrap();
        }
        std::fs::write(local.join("local.txt"), "x").unwrap();
        let there = PathBuf::from(format!("/gs-tree-nowhere-{}/app", std::process::id()));
        assert!(!there.exists());
        let (machine, heard) = git::tests::machine_at(&there, &here);
        let folder = Folder::on(machine, &there);

        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(super::ShowIgnored {
                value: false,
                path: None,
            });
        });
        let asked: Rc<RefCell<Vec<OpenFile>>> = Rc::default();
        let seen = asked.clone();
        cx.update(|cx| {
            cx.on_action(move |open: &OpenFile, _| seen.borrow_mut().push(open.clone()));
        });
        let root = local.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |window, cx| {
                gpui_kit::AppContext::new(cx, |cx| FileTreeView::new(root, window, cx))
            })
        });
        let (window, tree) = cx.foreground_executor().block_test(opening).unwrap();
        let cx = &mut VisualTestContext::from_window(window, cx);
        let events: Rc<RefCell<Vec<FileTreeEvent>>> = Rc::default();
        let heard_events = events.clone();
        let _events = cx.update(|_, cx| {
            cx.subscribe(&tree, move |_, event: &FileTreeEvent, _| {
                heard_events.borrow_mut().push(event.clone())
            })
        });
        assert_eq!(rows(&tree, cx), vec![local.join("local.txt")]);

        tree.update(cx, |tree, cx| tree.follow_files(Some(folder.clone()), cx));
        let listed: Vec<PathBuf> = pi_rpc::remote::relay::listing::list_dir(&here, false)
            .into_iter()
            .map(|entry| folder.join(entry.name))
            .collect();
        assert_eq!(rows(&tree, cx), listed);
        assert!(listed.contains(&folder.join("main.rs")));
        assert!(!listed.contains(&folder.join("debug.log")), "ignored there");
        let lists = || -> Vec<serde_json::Value> {
            heard
                .lock()
                .unwrap()
                .iter()
                .filter(|m| m["type"] == "fs_list")
                .map(|m| m["path"].clone())
                .collect()
        };
        assert_eq!(lists()[0], there.to_string_lossy().as_ref());
        // A folder opens with its listing there.
        cx.update(|_, cx| tree.update(cx, |tree, cx| tree.toggle_dir(&folder.join("src"), cx)));
        assert!(rows(&tree, cx).contains(&folder.join("src/lib.rs")));
        assert!(lists().contains(&serde_json::json!(folder.join("src").to_string_lossy())));

        // A file opens read on its machine.
        cx.update(|window, cx| {
            tree.update(cx, |tree, cx| {
                let entry = tree.entry(&folder.join("main.rs")).unwrap().clone();
                tree.click_entry(&entry, 1, window, cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(
            *asked.borrow(),
            [OpenFile {
                root: folder.clone(),
                path: folder.join("main.rs"),
            }]
        );

        // Nothing changes it, and each says why: once, in the read-only
        // reason's words (read back from the system's copy of each toast).
        let before = contents(&here);
        cx.update(|_, cx| {
            gpui_kit::component::Theme::global_mut(cx)
                .notification
                .delivery = gpui_kit::component::notification::NotificationDelivery::InAppAndSystem;
            cx.set_app_identity("dev.gentle.shell.test", "Gentle Shell");
        });
        let reason = cx.update(|_, cx| crate::features::remote::read_only("studio", cx));
        type Act =
            fn(&mut FileTreeView, &mut gpui_kit::Window, &mut gpui_kit::Context<FileTreeView>);
        let blocked: [(&str, Act); 10] = [
            ("cut", |t, w, cx| t.cut(&CutEntry, w, cx)),
            ("copy", |t, w, cx| t.copy(&CopyEntry, w, cx)),
            ("paste", |t, w, cx| t.paste(&PasteEntry, w, cx)),
            ("rename", |t, w, cx| t.rename(&Rename, w, cx)),
            ("duplicate", |t, w, cx| t.duplicate(&Duplicate, w, cx)),
            ("trash", |t, w, cx| t.move_to_trash(&MoveToTrash, w, cx)),
            ("new file", |t, w, cx| t.new_file(&NewFile, w, cx)),
            ("new folder", |t, w, cx| t.new_folder(&NewFolder, w, cx)),
            ("reveal", |t, w, cx| t.reveal(&RevealInFinder, w, cx)),
            ("open with", |t, w, cx| {
                t.open_with_default_app(&OpenWithDefaultApp, w, cx)
            }),
        ];
        for (name, act) in blocked {
            let shown = cx.shown_system_notifications().len();
            let toasts = cx.update(|window, cx| window.notifications(cx).len());
            cx.update(|window, cx| {
                tree.update(cx, |tree, cx| {
                    tree.selected = Some(folder.join("main.rs"));
                    act(tree, window, cx);
                    assert!(tree.editing.is_none() && tree.clipboard.is_none());
                })
            });
            cx.run_until_parked();
            let said = cx.shown_system_notifications();
            assert_eq!(said.len(), shown + 1, "{name}: one notification");
            assert_eq!(
                said.last().map(|n| n.title.to_string()),
                Some(reason.clone()),
                "{name}"
            );
            assert_eq!(
                cx.update(|window, cx| window.notifications(cx).len()),
                toasts + 1,
                "{name}: one toast"
            );
        }
        assert_eq!(contents(&here), before);
        assert!(!there.exists());
        assert!(events.borrow().is_empty(), "{:?}", events.borrow());
        // The header's folder asks the owner for another folder, which
        // browses that machine's (the workspace), with nothing to say.
        let shown = cx.shown_system_notifications().len();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let at = cx
            .debug_bounds("file-tree-change-folder")
            .expect("the header's folder")
            .center();
        cx.simulate_click(at, gpui_kit::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(cx.shown_system_notifications().len(), shown);
        assert!(
            matches!(events.borrow().as_slice(), [FileTreeEvent::ChooseFolder]),
            "{:?}",
            events.borrow()
        );
        events.borrow_mut().clear();

        // Back on this computer: its tree as it was, listed here.
        let asked_there = heard.lock().unwrap().len();
        tree.update(cx, |tree, cx| tree.follow_files(None, cx));
        assert_eq!(rows(&tree, cx), vec![local.join("local.txt")]);
        tree.read_with(cx, |tree, _| assert_eq!(tree.files_there(), None));
        assert_eq!(
            heard.lock().unwrap().len(),
            asked_there,
            "nothing asked there"
        );
        let _ = std::fs::remove_dir_all(&here);
        let _ = std::fs::remove_dir_all(&local);
    }

    /// Another machine played over 127.0.0.1 whose server answers each
    /// message as `answer` says; every message it got is heard.
    fn scripted(
        answer: impl Fn(&serde_json::Value) -> serde_json::Value + Send + 'static,
    ) -> (Runner, git::tests::Heard) {
        use pi_rpc::remote::{Connection, Stream};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (theirs, _) = listener.accept().unwrap();
        let ours = Connection::plain(Stream::Tcp(ours), "studio".into()).unwrap();
        let theirs = Connection::plain(Stream::Tcp(theirs), "app".into()).unwrap();
        let heard = git::tests::Heard::default();
        let kept = heard.clone();
        std::thread::spawn(move || {
            let incoming = theirs.incoming();
            while let Ok(message) = incoming.recv_blocking() {
                kept.lock().unwrap().push(message.clone());
                if theirs.send(&answer(&message)).is_err() {
                    break;
                }
            }
        });
        (Runner::over("studio", ours), heard)
    }

    /// An `fs_list_result` for `message` of `entries` (name, is a folder).
    fn listing(
        message: &serde_json::Value,
        entries: &[(&str, bool)],
        truncated: bool,
    ) -> serde_json::Value {
        let entries: Vec<serde_json::Value> = entries
            .iter()
            .map(|(name, is_dir)| {
                serde_json::json!({"name": name, "isDir": is_dir, "hidden": false, "ignored": false})
            })
            .collect();
        serde_json::json!({"type": "fs_list_result", "id": message["id"],
            "entries": entries, "truncated": truncated})
    }

    /// A tree of `local`, in a window of its own.
    fn open_tree(
        local: PathBuf,
        cx: &mut TestAppContext,
    ) -> (Entity<FileTreeView>, &mut VisualTestContext) {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(super::ShowIgnored {
                value: false,
                path: None,
            });
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |window, cx| {
                gpui_kit::AppContext::new(cx, |cx| FileTreeView::new(local, window, cx))
            })
        });
        let (window, tree) = cx.foreground_executor().block_test(opening).unwrap();
        (tree, VisualTestContext::from_window(window, cx).into_mut())
    }

    #[gpui::test]
    fn files_refresh_after_an_external_edit_waits_for_fresh_status(cx: &mut TestAppContext) {
        let Some(local) = git::tests::stat_dirty_repo("files-fresh") else {
            return;
        };
        let (tree, cx) = open_tree(local.to_path_buf(), cx);
        cx.run_until_parked();
        let read = git::observe(&local, None).unwrap();
        let top = read.top;
        let old = read.snapshot.unwrap();
        assert!(!old.files.iter().any(|file| file.path == "same.txt"));
        let edited = top.join("same.txt");
        let earlier = tree.read_with(cx, |tree, _| tree.git_request);
        let pending = git::hold_inventory(top, old);
        std::fs::write(&edited, "external edit\n").unwrap();
        let _next = tree.update(cx, |tree, cx| {
            tree.refresh(cx);
            // Another refresh is queued but has not yet produced a result.
            tree.git_job()
        });
        cx.run_until_parked();
        pending.join().unwrap();
        // A slower, older poll finishing last must not erase the new badge.
        tree.update(cx, |tree, cx| tree.apply_git(earlier, None, cx));
        let badge = tree.read_with(cx, |tree, _| tree.changed.get(&edited).copied());
        std::fs::remove_dir_all(local.path()).unwrap();
        assert_eq!(badge, Some('M'));
    }

    /// The folders `heard` was asked to list, in order.
    fn listed(heard: &git::tests::Heard) -> Vec<String> {
        heard
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m["type"] == "fs_list")
            .filter_map(|m| m["path"].as_str().map(str::to_string))
            .collect()
    }

    /// Whether the tree draws `selector`.
    fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> bool {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.debug_bounds(selector).is_some()
    }

    /// A nested folder and file of another machine's are asked of it with
    /// `/` between names, on every computer: an app on Windows following a
    /// Linux machine asked for `/home/user/demo\docs` and
    /// `/home/user/demo\README.md`, which aren't there.
    #[gpui::test]
    fn a_machines_nested_folder_and_file_are_asked_with_slashes(cx: &mut TestAppContext) {
        let (here, local) = (scratch("slashes-there"), scratch("slashes-here"));
        std::fs::create_dir_all(here.join("docs/guide")).unwrap();
        std::fs::write(here.join("docs/guide/intro.md"), "# Intro\n").unwrap();
        let there = format!("/gs-tree-slashes-{}/demo", std::process::id());
        let (machine, heard) = git::tests::machine_at(Path::new(&there), &here);
        let folder = Folder::on(machine, &there);
        let asked: Rc<RefCell<Vec<OpenFile>>> = Rc::default();
        let seen = asked.clone();
        cx.update(|cx| {
            cx.on_action(move |open: &OpenFile, _| seen.borrow_mut().push(open.clone()));
        });
        let (tree, cx) = open_tree(local.clone(), cx);
        tree.update(cx, |tree, cx| tree.follow_files(Some(folder.clone()), cx));
        let (docs, guide, intro) = (
            format!("{there}/docs"),
            format!("{there}/docs/guide"),
            format!("{there}/docs/guide/intro.md"),
        );
        let shown = |cx: &mut VisualTestContext| -> Vec<String> {
            rows(&tree, cx)
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(shown(cx), std::slice::from_ref(&docs));
        // Opened as the tree shows them: each row's own path.
        for dir in [&docs, &guide] {
            let row = rows(&tree, cx)
                .into_iter()
                .find(|p| p.to_string_lossy() == **dir);
            let row = row.expect("shown");
            cx.update(|_, cx| tree.update(cx, |tree, cx| tree.toggle_dir(&row, cx)));
        }
        assert_eq!(shown(cx), [docs.clone(), guide.clone(), intro.clone()]);
        let lists = listed(&heard);
        for dir in [&there, &docs, &guide] {
            assert!(lists.contains(dir), "{dir} in {lists:?}");
        }

        // The file opens read there, under the same path.
        cx.update(|window, cx| {
            tree.update(cx, |tree, cx| {
                let row = tree.rows.last().map(|row| row.item.clone());
                let Some(Item::Entry(entry)) = row else {
                    panic!("the file's row");
                };
                let entry = tree
                    .entry(&entry.path)
                    .expect("found by its folder")
                    .clone();
                tree.click_entry(&entry, 1, window, cx);
            })
        });
        cx.run_until_parked();
        let open = asked.borrow().first().cloned().expect("opened");
        assert_eq!(open.path.to_string_lossy(), intro);
        let _view = cx.update(|window, cx| {
            gpui_kit::AppContext::new(cx, |cx| {
                crate::features::files::FileView::machine_file(open.root, open.path, window, cx)
            })
        });
        cx.run_until_parked();
        let reads: Vec<serde_json::Value> = heard
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m["type"] == "fs_read")
            .map(|m| m["path"].clone())
            .collect();
        assert!(reads.contains(&serde_json::json!(intro)), "{reads:?}");
        let _ = std::fs::remove_dir_all(&here);
        let _ = std::fs::remove_dir_all(&local);
    }

    /// Another machine's folder is listed one round at a time: refreshes
    /// asked while a round is under way start none of their own, and the
    /// next one after it lists again.
    #[gpui::test]
    fn a_machines_folder_lists_one_round_at_a_time(cx: &mut TestAppContext) {
        let local = scratch("rounds-here");
        let there = PathBuf::from(format!("/gs-tree-rounds-{}/app", std::process::id()));
        let (machine, heard) = scripted(|m| listing(m, &[("a.txt", false)], false));
        let (tree, cx) = open_tree(local.clone(), cx);
        tree.update(cx, |tree, cx| {
            tree.follow_files(Some(Folder::on(machine, &there)), cx)
        });
        assert_eq!(rows(&tree, cx), vec![there.join("a.txt")]);
        let before = listed(&heard).len();
        tree.update(cx, |tree, cx| {
            tree.refresh(cx);
            tree.refresh(cx);
            tree.refresh(cx);
        });
        cx.run_until_parked();
        assert_eq!(listed(&heard).len(), before + 1, "{:?}", listed(&heard));
        tree.update(cx, |tree, cx| tree.refresh(cx));
        cx.run_until_parked();
        assert_eq!(listed(&heard).len(), before + 2, "the next round lists");
        let _ = std::fs::remove_dir_all(&local);
    }

    /// A folder of another machine's that can't be listed says why on its
    /// row; the root that can't be listed after it was says why over the
    /// rows it showed; a folder listed in part says it was cut. Listed
    /// again, the reason goes.
    #[gpui::test]
    fn a_listing_that_fails_there_says_why_where_it_failed(cx: &mut TestAppContext) {
        use std::sync::{Arc, Mutex};
        let local = scratch("fails-here");
        let there = PathBuf::from(format!("/gs-tree-fails-{}/app", std::process::id()));
        let failing: Arc<Mutex<Vec<String>>> = Arc::default();
        let (root, src) = (
            there.to_string_lossy().into_owned(),
            there.join("src").to_string_lossy().into_owned(),
        );
        let (fails, root_path) = (failing.clone(), root.clone());
        let (machine, _) = scripted(move |m| {
            let path = m["path"].as_str().unwrap_or_default().to_string();
            if fails.lock().unwrap().contains(&path) {
                return serde_json::json!({"type": "error", "id": m["id"],
                    "message": format!("{path}: Permission denied")});
            }
            if path == root_path {
                listing(m, &[("src", true), ("main.rs", false)], false)
            } else {
                listing(m, &[("lib.rs", false)], true)
            }
        });
        let (tree, cx) = open_tree(local.clone(), cx);
        tree.update(cx, |tree, cx| {
            tree.follow_files(Some(Folder::on(machine, &there)), cx)
        });
        let shown = vec![there.join("src"), there.join("main.rs")];
        assert_eq!(rows(&tree, cx), shown);
        assert!(!drawn(cx, "file-tree-unlisted"));

        // A folder that fails says why on its row.
        failing.lock().unwrap().push(src.clone());
        cx.update(|_, cx| tree.update(cx, |tree, cx| tree.toggle_dir(&there.join("src"), cx)));
        assert_eq!(rows(&tree, cx), shown);
        assert!(drawn(cx, "file-tree-row-note-src"), "says why on its row");
        let note = |dir: PathBuf, cx: &mut VisualTestContext| {
            cx.update(|_, cx| tree.read(cx).listing_note(&dir, cx).map(|(_, text)| text))
        };
        assert_eq!(
            note(there.join("src"), cx),
            Some(format!("studio: {src}: Permission denied"))
        );

        // Listed, in part: its rows, and that they are only the first.
        failing.lock().unwrap().clear();
        tree.update(cx, |tree, cx| tree.refresh(cx));
        let with_src = vec![
            there.join("src"),
            there.join("src/lib.rs"),
            there.join("main.rs"),
        ];
        assert_eq!(rows(&tree, cx), with_src);
        assert!(drawn(cx, "file-tree-row-note-src"), "says it was cut");
        assert_eq!(
            note(there.join("src"), cx).as_deref(),
            Some("Showing the first 1 entries of this folder")
        );

        // The root failing after it was listed: its rows, and why over them.
        failing.lock().unwrap().push(root.clone());
        tree.update(cx, |tree, cx| tree.refresh(cx));
        assert_eq!(rows(&tree, cx), with_src, "the rows it showed stay");
        assert!(drawn(cx, "file-tree-unlisted"), "says why over them");
        assert_eq!(
            note(there.clone(), cx),
            Some(format!("studio: {root}: Permission denied"))
        );

        // Listed again: the reason goes.
        failing.lock().unwrap().clear();
        tree.update(cx, |tree, cx| tree.refresh(cx));
        assert!(!drawn(cx, "file-tree-unlisted"));
        let _ = std::fs::remove_dir_all(&local);
    }

    /// A folder of another machine's listed in part (past the server's
    /// limit) says it shows only the first entries.
    #[gpui::test]
    fn a_machines_folder_listed_in_part_says_so(cx: &mut TestAppContext) {
        let local = scratch("cut-here");
        let there = PathBuf::from(format!("/gs-tree-cut-{}/app", std::process::id()));
        let (machine, _) = scripted(|m| listing(m, &[("a.txt", false)], true));
        let (tree, cx) = open_tree(local.clone(), cx);
        assert!(!drawn(cx, "file-tree-cut"));
        tree.update(cx, |tree, cx| {
            tree.follow_files(Some(Folder::on(machine, &there)), cx)
        });
        assert_eq!(rows(&tree, cx), vec![there.join("a.txt")]);
        assert!(drawn(cx, "file-tree-cut"), "says it shows the first ones");
        let _ = std::fs::remove_dir_all(&local);
    }

    /// From one machine's folder to another's and back here: this
    /// computer's tree comes back as it was left, open folders included.
    #[gpui::test]
    fn from_machine_to_machine_this_computers_tree_waits(cx: &mut TestAppContext) {
        let local = scratch("parked-here");
        std::fs::create_dir_all(local.join("notes")).unwrap();
        std::fs::write(local.join("notes/a.md"), "x").unwrap();
        std::fs::write(local.join("top.txt"), "x").unwrap();
        let (one, _) = scripted(|m| listing(m, &[("one.rs", false)], false));
        let (two, _) = scripted(|m| listing(m, &[("two.rs", false)], false));
        let first = PathBuf::from(format!("/gs-tree-one-{}/app", std::process::id()));
        let second = PathBuf::from(format!("/gs-tree-two-{}/app", std::process::id()));
        let (tree, cx) = open_tree(local.clone(), cx);
        assert_eq!(rows(&tree, cx).len(), 2);
        cx.update(|_, cx| tree.update(cx, |tree, cx| tree.toggle_dir(&local.join("notes"), cx)));
        let here = vec![
            local.join("notes"),
            local.join("notes/a.md"),
            local.join("top.txt"),
        ];
        assert_eq!(rows(&tree, cx), here);

        tree.update(cx, |tree, cx| {
            tree.follow_files(Some(Folder::on(one, &first)), cx)
        });
        assert_eq!(rows(&tree, cx), vec![first.join("one.rs")]);
        tree.update(cx, |tree, cx| {
            tree.follow_files(Some(Folder::on(two, &second)), cx)
        });
        assert_eq!(rows(&tree, cx), vec![second.join("two.rs")]);
        tree.update(cx, |tree, cx| tree.follow_files(None, cx));
        assert_eq!(rows(&tree, cx), here, "as it was left");
        let _ = std::fs::remove_dir_all(&local);
    }
}
