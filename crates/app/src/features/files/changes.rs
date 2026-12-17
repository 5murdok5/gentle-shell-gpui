//! The sidebar's Changes tab, after Tern: a commit box on top (the
//! summary, an optional description, and one commit button whose menu holds
//! push, amend and the message Gentle Shell can write from the staged diff),
//! then the working tree in three groups, Staged first, then Unstaged
//! (tracked files' edits) and Untracked, as a list or by folder; each file
//! stages or unstages from its row.

use crate::shared::button::ActionButton;
use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::time::Duration;

use gentle_core::git::commit::{CommitButton, Submit};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{file_icon, status_color};
use crate::features::git::{self, ChangeGroup, EntryKind, Folder, StatusEntry, WorkTree};
use crate::shared::{language, themes, ui};

const POLL: Duration = Duration::from_secs(3);
const ROW_HEIGHT: f32 = 26.;
/// The status letter's column at the end of each row; section headers keep
/// it empty so their action lines up with the rows'.
const STATUS_COLUMN: f32 = 12.;
/// Group name for the hover that shows a header's action.
const HEADER_GROUP: &str = "changes-header";

/// The most diff handed to the model for a commit message.
const DIFF_LIMIT: usize = 24_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangesEvent {
    /// A change was clicked: show its diff (absolute path).
    OpenDiff(PathBuf),
    /// "Open file" from a change's menu (absolute path).
    OpenFile(PathBuf),
    /// [`ChangesView::change_count`] changed.
    Changed,
    /// "Show stashes" from the clean view: open the stashes in Branches.
    ShowStashes,
}

actions!(
    changes,
    [
        SelectPrev,
        SelectNext,
        SelectFirst,
        SelectLast,
        OpenSelected,
        ToggleSelected,
        StageSelected,
        UnstageSelected,
    ]
);

/// Bindings for the changes list. Arrows, Enter and Space work always;
/// j/k/gg/G/s/u/d are gated by the opt-in vim-keys setting.
pub fn bind_keys(cx: &mut App) {
    let ctx = Some("GentleChanges && !Input");
    let vim_ctx = Some("GentleChanges && vim && !Input");
    cx.bind_keys([
        KeyBinding::new("up", SelectPrev, ctx),
        KeyBinding::new("down", SelectNext, ctx),
        KeyBinding::new("enter", OpenSelected, ctx),
        KeyBinding::new("space", ToggleSelected, ctx),
        KeyBinding::new("j", SelectNext, vim_ctx),
        KeyBinding::new("k", SelectPrev, vim_ctx),
        KeyBinding::new("g g", SelectFirst, vim_ctx),
        KeyBinding::new("shift-g", SelectLast, vim_ctx),
        KeyBinding::new("s", StageSelected, vim_ctx),
        KeyBinding::new("u", UnstageSelected, vim_ctx),
        KeyBinding::new("d", OpenSelected, vim_ctx),
    ]);
}

#[derive(Clone, PartialEq)]
struct Repo {
    /// Status paths are relative to this, not to the sidebar's root.
    toplevel: Folder,
    tree: WorkTree,
    /// Shortened path of the repository when the sidebar's root sits inside a larger one.
    repository: Option<String>,
    /// Stashes kept, counted only while the working tree is clean.
    stashes: usize,
}

impl Repo {
    fn read(root: &Path, toplevel: Folder) -> Option<Self> {
        let tree = git::work_tree(&toplevel)?;
        let repository = git::repository_path(&Folder::here(root), &toplevel);
        let stashes = if tree.entries.is_empty() {
            git::stash_count(&toplevel)
        } else {
            0
        };
        Some(Repo {
            toplevel,
            tree,
            repository,
            stashes,
        })
    }
}

/// One row of the virtualized list; every kind is [`ROW_HEIGHT`] tall.
enum Line {
    Header {
        group: ChangeGroup,
        count: usize,
        folded: bool,
    },
    Dir {
        group: ChangeGroup,
        dir: String,
        count: usize,
        collapsed: bool,
    },
    Entry {
        group: ChangeGroup,
        /// Index into the work tree's entries.
        entry: usize,
        badge: char,
        /// Under a folder row in the by-folder view.
        nested: bool,
    },
    /// The quiet line under an empty Staged group.
    Hint,
}

pub struct ChangesView {
    root: PathBuf,
    /// `None` until the first read, `Some(None)` outside a git work tree.
    repo: Option<Option<Repo>>,
    /// The work tree shown once the sidebar picked it from the focused tab
    /// ([`Self::show_worktree`]); until then the root's, found by the first
    /// read. Another machine's for a tab following one of its sessions.
    worktree: Option<Folder>,
    /// [`Self::worktree`]'s shortened path when it is another worktree than
    /// the root's, named over the list.
    worktree_label: Option<String>,
    /// Group by folder (the default) or the flat list; the choice is saved
    /// in the app's settings as `changesGroupByFolder`.
    tree_mode: bool,
    /// Groups folded to their header (Staged, Unstaged, Untracked).
    folded: HashSet<ChangeGroup>,
    /// Folders folded in the by-folder view, per group.
    collapsed: HashSet<(ChangeGroup, String)>,
    selected: Option<(ChangeGroup, String)>,
    /// Kept in view state rather than `group_hover` `Display::None`/`Flex`,
    /// which skips `prepaint` when a shifted row lands under a stationary cursor.
    hovered: Option<(ChangeGroup, String)>,
    /// The list's rows, rebuilt when the tree, mode or folded groups or folders change.
    lines: Rc<Vec<Line>>,
    scroll: UniformListScrollHandle,
    summary: Entity<InputState>,
    description: Entity<TextareaState>,
    stash_message: Entity<InputState>,
    amend: bool,
    generating: bool,
    /// What a running commit/push is doing, for the status line: a text key.
    busy: Option<&'static str>,
    error: Option<String>,
    visible: bool,
    /// [`Self::open_diff`] came before the first read: run it once it lands.
    open_pending: bool,
    /// The clean view offers "Show stashes" (the sidebar; the review has
    /// no Branches tab to show them in).
    pub(super) offers_stashes: bool,
    focus: FocusHandle,
    _poll: Task<()>,
    _commit: Task<()>,
    _generate: Task<()>,
    _subscriptions: Vec<Subscription>,
    _vim_keys: Subscription,
}

impl EventEmitter<ChangesEvent> for ChangesView {}
impl EventEmitter<super::GitRan> for ChangesView {}

impl Focusable for ChangesView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ChangesView {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let summary = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(language::text(cx, "files.changes.summary_placeholder"))
        });
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .placeholder(language::text(cx, "files.changes.description_placeholder"))
        });
        let stash_message = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(language::text(cx, "files.changes.message_placeholder"))
        });
        let focus = cx.focus_handle();
        // The commit button follows the summary.
        let subscriptions = vec![
            cx.subscribe(&summary, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            // A language chosen later: the commit box's three fields keep the
            // prompts they were made with until they are given the new ones.
            cx.observe_global_in::<language::InterfaceLanguage>(window, |this, window, cx| {
                this.refresh_placeholders(window, cx)
            }),
        ];
        let vim_keys = crate::shared::vim_keys::follow(cx);
        let mut this = Self {
            root,
            repo: None,
            worktree: None,
            worktree_label: None,
            tree_mode: themes::store_path()
                .as_deref()
                .is_none_or(read_group_by_folder),
            folded: HashSet::new(),
            collapsed: HashSet::new(),
            selected: None,
            hovered: None,
            lines: Rc::new(Vec::new()),
            scroll: UniformListScrollHandle::new(),
            summary,
            description,
            stash_message,
            amend: false,
            generating: false,
            busy: None,
            error: None,
            visible: true,
            open_pending: false,
            offers_stashes: false,
            focus,
            _poll: Task::ready(()),
            _commit: Task::ready(()),
            _generate: Task::ready(()),
            _subscriptions: subscriptions,
            _vim_keys: vim_keys,
        };
        this._poll = cx.spawn_in(window, async move |this, cx| {
            loop {
                // Only while shown and the window is in front.
                let Ok(due) = this.update_in(cx, |this, window, _| {
                    (this.visible && window.is_window_active()).then(|| this.status_job())
                }) else {
                    break;
                };
                if let Some(job) = due {
                    let repo = cx.background_executor().spawn(job).await;
                    if this.update(cx, |this, cx| this.apply(repo, cx)).is_err() {
                        break;
                    }
                }
                cx.background_executor().timer(POLL).await;
                crate::shared::diagnostics::tick();
            }
        });
        this
    }

    /// A language chosen later: the commit summary, the description and the
    /// stash message keep the prompt they were made with until they are given
    /// the new one.
    fn refresh_placeholders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let summary = language::text(cx, "files.changes.summary_placeholder");
        self.summary
            .update(cx, |state, cx| state.set_placeholder(summary, window, cx));
        let description = language::text(cx, "files.changes.description_placeholder");
        self.description.update(cx, |state, cx| {
            state.set_placeholder(description, window, cx)
        });
        let message = language::text(cx, "files.changes.message_placeholder");
        self.stash_message
            .update(cx, |state, cx| state.set_placeholder(message, window, cx));
        cx.notify();
    }

    /// Pause polling while hidden; showing the tab re-reads status.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let shown = visible && !self.visible;
        self.visible = visible;
        if shown {
            self.refresh(cx);
        }
    }

    /// Files with any change, staged or not (one per path).
    pub fn change_count(&self) -> usize {
        self.tree().map_or(0, |tree| tree.entries.len())
    }

    fn tree(&self) -> Option<&WorkTree> {
        self.repo.as_ref()?.as_ref().map(|repo| &repo.tree)
    }

    /// The line over the list saying where the changes are: another
    /// worktree the focused tab works in, or the repository the root is
    /// nested in.
    fn location(&self, cx: &App) -> Option<String> {
        let repo = self.repo.as_ref()?.as_ref()?;
        match &self.worktree_label {
            Some(label) if self.worktree.as_ref() == Some(&repo.toplevel) => Some(format!(
                "{} {label}",
                language::text(cx, "files.changes.worktree")
            )),
            _ => repo.repository.as_ref().map(|path| {
                format!(
                    "{} {}",
                    language::text(cx, "files.changes.repository"),
                    path
                )
            }),
        }
    }

    fn toplevel(&self) -> Option<Folder> {
        self.repo
            .as_ref()?
            .as_ref()
            .map(|repo| repo.toplevel.clone())
    }

    /// Show the work tree at `toplevel`: the root's, or (`other`) another
    /// worktree of its repository the focused tab works in, or the one on
    /// another machine a tab following one of its sessions works in.
    pub fn show_worktree(&mut self, toplevel: Folder, other: bool, cx: &mut Context<Self>) {
        if self.worktree.as_ref() == Some(&toplevel) {
            return;
        }
        self.worktree_label = other.then(|| git::short_path(&toplevel));
        let moved = self.toplevel().as_ref() != Some(&toplevel);
        self.worktree = Some(toplevel);
        if moved {
            // An error from the work tree shown before is not this one's.
            self.error = None;
            if self.visible {
                self.refresh(cx);
            }
        }
        cx.notify();
    }

    /// The work tree shown, once one was ([`Self::show_worktree`]).
    #[cfg(all(test, unix))]
    pub fn shown_worktree(&self) -> Option<&Folder> {
        self.worktree.as_ref()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let job = self.status_job();
        cx.spawn(async move |this, cx| {
            let repo = cx.background_executor().spawn(job).await;
            let _ = this.update(cx, |this, cx| this.apply(repo, cx));
        })
        .detach();
    }

    fn status_job(&self) -> impl Future<Output = Option<Repo>> + Send + 'static + use<> {
        let root = self.root.clone();
        let known = self.worktree.clone().or_else(|| self.toplevel());
        async move {
            let toplevel = known.or_else(|| git::toplevel(&Folder::here(&root)))?;
            Repo::read(&root, toplevel)
        }
    }

    /// Adopt a read; one of a work tree no longer shown
    /// ([`Self::show_worktree`]) is dropped.
    fn apply(&mut self, repo: Option<Repo>, cx: &mut Context<Self>) {
        if self.repo.as_ref() == Some(&repo)
            || repo.as_ref().is_some_and(|repo| {
                self.worktree
                    .as_ref()
                    .is_some_and(|shown| *shown != repo.toplevel)
            })
        {
            return;
        }
        let before = self.change_count();
        self.repo = Some(repo);
        self.relayout();
        if self.change_count() != before {
            cx.emit(ChangesEvent::Changed);
        }
        if std::mem::take(&mut self.open_pending) {
            self.open_diff(cx);
        }
        cx.notify();
    }

    /// Show a diff (the composer's review button): the selected file's, else
    /// the first listed. Before the first read, once it lands.
    pub fn open_diff(&mut self, cx: &mut Context<Self>) {
        if self.repo.is_none() {
            self.open_pending = true;
            return;
        }
        let Some(tree) = self.tree() else { return };
        // The selected file while it's still changed, else the first listed.
        let target = self
            .selected
            .clone()
            .filter(|(_, path)| tree.entries.iter().any(|e| e.path == *path))
            .or_else(|| {
                self.lines.iter().find_map(|line| match line {
                    Line::Entry { group, entry, .. } => {
                        Some((*group, tree.entries.get(*entry)?.path.clone()))
                    }
                    _ => None,
                })
            });
        if let Some((group, path)) = target {
            self.click_entry(&path, group, cx);
        }
    }

    /// Rebuild the flat row model: per group (Staged, Unstaged, Untracked) a
    /// header with its count, then, unless the group is folded, its entries
    /// (under folder rows of its own in the by-folder view).
    fn relayout(&mut self) {
        let mut lines = Vec::new();
        if let Some(tree) = self.tree() {
            for (group, entries) in git::change_groups(&tree.entries) {
                let folded = self.folded.contains(&group);
                lines.push(Line::Header {
                    group,
                    count: entries.len(),
                    folded,
                });
                if folded {
                    continue;
                }
                // An empty Staged keeps its place and says how to fill it.
                if entries.is_empty() {
                    lines.push(Line::Hint);
                    continue;
                }
                if !self.tree_mode {
                    lines.extend(entries.into_iter().map(|(entry, badge)| Line::Entry {
                        group,
                        entry,
                        badge,
                        nested: false,
                    }));
                    continue;
                }
                let mut folders: BTreeMap<&str, Vec<(usize, char)>> = BTreeMap::new();
                for (entry, badge) in entries {
                    let path = &tree.entries[entry].path;
                    let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
                    folders.entry(dir).or_default().push((entry, badge));
                }
                for (dir, files) in folders {
                    let nested = !dir.is_empty();
                    if nested {
                        let collapsed = self.collapsed.contains(&(group, dir.to_string()));
                        lines.push(Line::Dir {
                            group,
                            dir: dir.to_string(),
                            count: files.len(),
                            collapsed,
                        });
                        if collapsed {
                            continue;
                        }
                    }
                    lines.extend(files.into_iter().map(|(entry, badge)| Line::Entry {
                        group,
                        entry,
                        badge,
                        nested,
                    }));
                }
            }
        }
        // The selection lives only on a visible row: when its file moved
        // to another group (staged, unstaged, or a `git add` elsewhere) it
        // follows the file; when the row is folded away or gone, it clears.
        self.selected = self.selected.take().and_then(|(group, path)| {
            let tree = self.tree()?;
            let visible = |want: Option<ChangeGroup>| {
                lines.iter().find_map(|line| match line {
                    Line::Entry {
                        group: g, entry, ..
                    } if want.is_none_or(|want| want == *g)
                        && tree.entries.get(*entry).is_some_and(|e| e.path == path) =>
                    {
                        Some(*g)
                    }
                    _ => None,
                })
            };
            let group = visible(Some(group)).or_else(|| visible(None))?;
            Some((group, path))
        });
        self.hovered = self.hovered.take().filter(|(group, path)| {
            let Some(tree) = self.tree() else {
                return false;
            };
            lines.iter().any(|line| match line {
                Line::Entry {
                    group: g, entry, ..
                } => *g == *group && tree.entries.get(*entry).is_some_and(|e| e.path == *path),
                _ => false,
            })
        });
        self.lines = Rc::new(lines);
    }

    /// Fold or unfold a group to its header; staging is left alone.
    fn toggle_fold(&mut self, group: ChangeGroup, cx: &mut Context<Self>) {
        if !self.folded.remove(&group) {
            self.folded.insert(group);
        }
        self.relayout();
        cx.notify();
    }

    /// Run a git operation in the background, then re-read status; a
    /// failure shows git's message under the commit box.
    fn git_op(
        &mut self,
        job: impl FnOnce(&Folder) -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(toplevel) = self.toplevel() else {
            return;
        };
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let (result, tree) = cx
                .background_executor()
                .spawn(async move {
                    let result = job(&toplevel);
                    let tree = Repo::read(&root, toplevel);
                    (result, tree)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.error = result.err();
                this.apply(tree, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle(&mut self, entry: &StatusEntry, group: ChangeGroup, cx: &mut Context<Self>) {
        let mut paths = vec![entry.path.clone()];
        // Unstaging a rename has to bring its source back to the index too.
        paths.extend(entry.orig.clone());
        match group {
            ChangeGroup::Unstaged | ChangeGroup::Untracked => {
                self.git_op(move |top| git::stage(top, &paths), cx)
            }
            ChangeGroup::Staged => self.git_op(move |top| git::unstage(top, &paths), cx),
        }
    }

    /// A click or Enter on a change: its diff; another machine's is read
    /// there ([`crate::features::remote::OpenDiff`]).
    fn open_entry(
        &mut self,
        path: &str,
        group: ChangeGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.click_entry(path, group, cx);
        if let Some(root) = self.toplevel().filter(|top| top.is_remote()) {
            let open = crate::features::remote::OpenDiff {
                root,
                path: path.to_string(),
                commit: None,
            };
            window.dispatch_action(Box::new(open), cx);
        }
    }

    /// The context menu's Open file: the change's file in the editor; on
    /// another machine whose server reads its files, read there, read-only,
    /// as its Files open one; or why it can't open here.
    fn open_file(&self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(top) = self.toplevel() else {
            return;
        };
        if top
            .machine()
            .is_some_and(|machine| crate::features::remote::offers_files(machine, cx) == Some(true))
        {
            let open = crate::features::remote::OpenFile {
                path: top.join(path),
                root: top,
            };
            window.dispatch_action(Box::new(open), cx);
            return;
        }
        if !self.say_why_not_here(window, cx) {
            cx.emit(ChangesEvent::OpenFile(top.join(path)));
        }
    }

    /// Why a change of another machine's repository doesn't open here, as a
    /// notification; whether it is one (nothing for a repository here).
    fn say_why_not_here(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(top) = self.toplevel() else {
            return false;
        };
        let Some(machine) = top.machine() else {
            return false;
        };
        let reason = crate::features::remote::opens_later(machine.name(), cx);
        window.push_notification(Notification::info(reason), cx);
        true
    }

    fn click_entry(&mut self, path: &str, group: ChangeGroup, cx: &mut Context<Self>) {
        let Some(toplevel) = self.toplevel() else {
            return;
        };
        self.selected = Some((group, path.to_string()));
        // A path on another machine isn't one on this computer: its diff
        // opens from `open_entry`, read there.
        if !toplevel.is_remote() {
            cx.emit(ChangesEvent::OpenDiff(toplevel.join(path)));
        }
        cx.notify();
    }

    /// Whether a line is selectable for keyboard navigation.
    fn line_selectable(&self, line: &Line) -> bool {
        matches!(line, Line::Entry { .. })
    }

    fn selectable_rows(&self) -> Vec<bool> {
        self.lines.iter().map(|l| self.line_selectable(l)).collect()
    }

    fn selected_index(&self) -> Option<usize> {
        let (group, path) = self.selected.as_ref()?;
        self.lines.iter().position(|line| match line {
            Line::Entry {
                group: g, entry, ..
            } => self
                .tree()
                .and_then(|tree| tree.entries.get(*entry))
                .is_some_and(|e| *g == *group && e.path == *path),
            _ => false,
        })
    }

    fn select_index(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(Line::Entry { group, entry, .. }) = self.lines.get(ix) else {
            return;
        };
        let Some(tree) = self.tree() else { return };
        let Some(entry) = tree.entries.get(*entry) else {
            return;
        };
        self.selected = Some((*group, entry.path.clone()));
        self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        let current = self.selected_index();
        if let Some(ix) = gentle_core::list_nav::prev(current, &self.selectable_rows()) {
            self.select_index(ix, cx);
        }
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        let current = self.selected_index();
        if let Some(ix) = gentle_core::list_nav::next(current, &self.selectable_rows()) {
            self.select_index(ix, cx);
        }
    }

    fn select_first(&mut self, _: &SelectFirst, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = gentle_core::list_nav::first(&self.selectable_rows()) {
            self.select_index(ix, cx);
        }
    }

    fn select_last(&mut self, _: &SelectLast, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = gentle_core::list_nav::last(&self.selectable_rows()) {
            self.select_index(ix, cx);
        }
    }

    fn open_selected(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        let Some((group, path)) = self.selected.clone() else {
            return;
        };
        self.open_entry(&path, group, window, cx);
    }

    /// The entry on the highlighted row: the keys act only on what the list
    /// shows.
    fn selected_entry(&self) -> Option<(ChangeGroup, StatusEntry)> {
        let Line::Entry { group, entry, .. } = self.lines.get(self.selected_index()?)? else {
            return None;
        };
        Some((*group, self.tree()?.entries.get(*entry)?.clone()))
    }

    fn toggle_selected(&mut self, _: &ToggleSelected, _: &mut Window, cx: &mut Context<Self>) {
        let Some((group, entry)) = self.selected_entry() else {
            return;
        };
        self.toggle(&entry, group, cx);
    }

    /// `s` stages the selected entry; untracked files count as unstaged.
    fn stage_selected(&mut self, _: &StageSelected, _: &mut Window, cx: &mut Context<Self>) {
        let Some((group, entry)) = self.selected_entry() else {
            return;
        };
        if group == ChangeGroup::Staged {
            return;
        }
        self.toggle(&entry, group, cx);
    }

    /// `u` unstages the selected entry; only staged entries can be unstaged.
    fn unstage_selected(&mut self, _: &UnstageSelected, _: &mut Window, cx: &mut Context<Self>) {
        let Some((group, entry)) = self.selected_entry() else {
            return;
        };
        if group != ChangeGroup::Staged {
            return;
        }
        self.toggle(&entry, group, cx);
    }

    fn confirm_discard(
        &mut self,
        entry: StatusEntry,
        group: ChangeGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = entry
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&entry.path)
            .to_string();
        let title = format!(
            "{} \u{201c}{name}\u{201d}?",
            language::text(cx, "files.changes.discard_title")
        );
        let why = match (group, entry.index) {
            (ChangeGroup::Untracked, _) => "files.changes.discard_untracked",
            (ChangeGroup::Unstaged, _) => "files.changes.discard_unstaged",
            (ChangeGroup::Staged, 'A' | 'C') => "files.changes.discard_new_staged",
            (ChangeGroup::Staged, _) => "files.changes.discard_staged",
        };
        let description = format!(
            "{} {}",
            language::text(cx, why),
            language::text(cx, "files.changes.discard_no_undo")
        );
        let discard = language::text(cx, "files.changes.discard");
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, entry) = (this.clone(), entry.clone());
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(discard.clone())
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let entry = entry.clone();
                    let staged = group == ChangeGroup::Staged;
                    let _ = this.update(cx, |this, cx| {
                        this.git_op(move |top| git::discard(top, &entry, staged), cx)
                    });
                    true
                })
        });
    }

    fn open_stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stash_message
            .update(cx, |state, cx| state.set_value("", window, cx));
        let input = self.stash_message.clone();
        let this = cx.entity().downgrade();
        let first = Cell::new(true);
        let title = language::text(cx, "files.changes.stash_title");
        let why = language::text(cx, "files.changes.stash_why");
        let stash = language::text(cx, "files.changes.stash");
        window.open_alert_dialog(cx, move |alert, window, cx| {
            if first.replace(false) {
                input.update(cx, |state, cx| state.focus(window, cx));
            }
            let (this, message) = (this.clone(), input.clone());
            alert
                .title(title.clone())
                .description(why.clone())
                .child(
                    div()
                        .pt_2()
                        .child(ui::field().child(Input::new(&input).appearance(false).small())),
                )
                .ok_text(stash.clone())
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let message = message.read(cx).value().to_string();
                    let _ = this.update(cx, |this, cx| {
                        this.git_op(move |top| git::stash_push(top, &message), cx)
                    });
                    true
                })
        });
    }

    // ── Commit box ──────────────────────────────────────────────────────────

    fn summary_text(&self, cx: &App) -> String {
        self.summary.read(cx).value().trim().to_string()
    }

    /// Changed files and those with staged changes.
    fn counts(&self) -> (usize, usize) {
        self.tree().map_or((0, 0), |tree| {
            let staged = tree.entries.iter().filter(|e| e.staged().is_some());
            (tree.entries.len(), staged.count())
        })
    }

    fn commit_button(&self, cx: &App) -> CommitButton {
        let (changes, staged) = self.counts();
        let summary = !self.summary.read(cx).value().trim().is_empty();
        CommitButton::new(changes, staged, summary, self.amend)
    }

    /// Cmd/Ctrl+Enter: commit, or write the message first when the summary
    /// is still empty.
    fn primary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.commit_button(cx).submit() {
            Submit::Commit => self.commit(false, window, cx),
            Submit::Generate => self.generate(window, cx),
            Submit::Nothing => {}
        }
    }

    fn commit(&mut self, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(toplevel) = self.toplevel() else {
            return;
        };
        let summary = self.summary_text(cx);
        if summary.is_empty() && !self.amend {
            self.error = Some(language::text(cx, "files.changes.no_summary"));
            cx.notify();
            return;
        }
        let description = self.description.read(cx).value().to_string();
        let amend = self.amend;
        let root = self.root.clone();
        self.busy = Some(if push {
            "files.changes.committing_push"
        } else {
            "files.changes.committing"
        });
        let push_failed = language::text(cx, "files.changes.push_failed");
        self.error = None;
        cx.notify();
        let ran = toplevel.clone();
        self._commit = cx.spawn_in(window, async move |this, cx| {
            let (committed, result, tree) = cx
                .background_executor()
                .spawn(async move {
                    let mut committed = false;
                    let result =
                        git::commit(&toplevel, &summary, &description, amend).and_then(|()| {
                            committed = true;
                            if push {
                                git::push(&toplevel).map_err(|e| format!("{push_failed} {e}"))
                            } else {
                                Ok(())
                            }
                        });
                    let tree = Repo::read(&root, toplevel);
                    (committed, result, tree)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                this.error = result.err();
                if committed {
                    this.amend = false;
                    this.summary
                        .update(cx, |state, cx| state.set_value("", window, cx));
                    this.description
                        .update(cx, |state, cx| state.set_value("", window, cx));
                }
                this.apply(tree, cx);
                // Even when the change count stays (an amend): HEAD may have moved.
                cx.emit(super::GitRan(ran));
                cx.notify();
            });
        });
    }

    /// Commit what is staged with `summary`, as the commit button does.
    #[cfg(test)]
    pub(crate) fn commit_as(&mut self, summary: &str, window: &mut Window, cx: &mut Context<Self>) {
        let summary = summary.to_string();
        self.summary
            .update(cx, |state, cx| state.set_value(summary, window, cx));
        self.commit(false, window, cx);
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.generating {
            return;
        }
        let Some(toplevel) = self.toplevel() else {
            return;
        };
        self.generating = true;
        self.error = None;
        cx.notify();
        self._generate = cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { generate_message(&toplevel) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.generating = false;
                match result {
                    Ok((summary, description)) => {
                        this.summary
                            .update(cx, |state, cx| state.set_value(summary, window, cx));
                        this.description
                            .update(cx, |state, cx| state.set_value(description, window, cx));
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        });
    }

    /// Amending with empty fields starts from the last commit's message.
    fn toggle_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.amend = !self.amend;
        cx.notify();
        let empty =
            self.summary_text(cx).is_empty() && self.description.read(cx).value().trim().is_empty();
        let Some(toplevel) = self.toplevel().filter(|_| self.amend && empty) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let message = cx
                .background_executor()
                .spawn(async move { git::last_commit_message(&toplevel) })
                .await;
            let Some((summary, description)) = message else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.amend && this.summary_text(cx).is_empty() {
                    this.summary
                        .update(cx, |state, cx| state.set_value(summary, window, cx));
                    this.description
                        .update(cx, |state, cx| state.set_value(description, window, cx));
                }
            });
        })
        .detach();
    }

    fn on_commit_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "enter" && event.keystroke.modifiers.secondary(cx) {
            self.primary(window, cx);
            cx.stop_propagation();
        }
    }

    // ── Rendering ───────────────────────────────────────────────────────────

    /// Where the changes are, over the list: another worktree the focused
    /// tab works in, or the repository the root is nested in.
    fn render_location(&self, cx: &App) -> Option<Stateful<Div>> {
        let line = self.location(cx)?;
        // The tail (the repository's or worktree's own name) is what a
        // narrow sidebar cuts, so the tooltip carries the whole line.
        let tip = line.clone();
        Some(
            div()
                .id("changes-repository")
                .flex_none()
                .px_3()
                .pb_1()
                .truncate()
                .text_size(rems(11. / 16.))
                .text_color(ui::muted())
                .tooltip(move |window, cx| ui::tooltip(tip.clone()).build(window, cx))
                .child(line),
        )
    }

    /// The list's own tools, on the first header's line: the list /
    /// by-folder switch and Stash.
    fn render_list_tools(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let tree = self.tree_mode;
        let (view_icon, view_tip) = if tree {
            (IconName::List, "files.changes.view_list")
        } else {
            (IconName::ListTree, "files.changes.group_by_folder")
        };
        h_flex()
            .id("changes-list-tools")
            .flex_none()
            .gap(px(2.))
            // A tool must not also fold the group.
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                ActionButton::new("changes-view-mode")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(view_icon))
                    .tooltip(language::text(cx, view_tip))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tree_mode = !tree;
                        if let Some(path) = themes::store_path()
                            && let Err(err) = write_group_by_folder(&path, !tree)
                        {
                            eprintln!("gentle-shell-gpui: could not save the Changes view: {err}");
                        }
                        this.relayout();
                        cx.notify();
                    })),
            )
            .child(
                ActionButton::new("changes-stash")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::Archive))
                    .tooltip(language::text(cx, "files.changes.stash_title"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_stash(window, cx))),
            )
    }

    /// A group's header, like the Branches tab's: the chevron, name and
    /// count fold it; Stage all or Unstage all shows on hover, lined up
    /// with the rows' own stage buttons. Staged always comes first and
    /// carries the list's tools at its end, so its hover action sits just
    /// left of them; empty, it stays quiet with nothing to act on.
    fn render_section_header(
        &self,
        group: ChangeGroup,
        count: usize,
        folded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (label, action, id, icon) = match group {
            ChangeGroup::Staged => (
                "files.changes.staged",
                "files.changes.unstage_all",
                "changes-unstage-all",
                IconName::Minus,
            ),
            ChangeGroup::Unstaged => (
                "files.changes.unstaged",
                "files.changes.stage_all",
                "changes-stage-all",
                IconName::Plus,
            ),
            ChangeGroup::Untracked => (
                "files.changes.untracked",
                "files.changes.stage_all",
                "changes-stage-untracked",
                IconName::Plus,
            ),
        };
        let empty = count == 0;
        let tools = group == ChangeGroup::Staged;
        h_flex()
            .id(SharedString::from(format!("{id}-fold")))
            .role(Role::Button)
            .aria_label(language::text(cx, label))
            .aria_expanded(!folded)
            .group(HEADER_GROUP)
            .w_full()
            .h(rems(ROW_HEIGHT / 16.))
            .px_1p5()
            .gap_1p5()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(ui::surface_hover()))
            .child(
                Icon::new(if folded {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .xsmall()
                .text_color(ui::faint()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(rems(12.5 / 16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if empty { ui::faint() } else { ui::muted() })
                    .child(language::text(cx, label)),
            )
            .child(
                div()
                    .flex_1()
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(10.5))
                    .text_color(ui::faint())
                    .child(count.to_string()),
            )
            .when(!empty, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("{id}-wrap")))
                        .flex_none()
                        .opacity(0.)
                        .group_hover(HEADER_GROUP, |s| s.opacity(1.))
                        // Staging must not also fold the group.
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            ActionButton::new(id)
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(icon))
                                .tooltip(language::text(cx, action))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.stage_group(group, cx)),
                                ),
                        ),
                )
            })
            .map(|d| {
                if tools {
                    d.child(self.render_list_tools(cx))
                } else {
                    d.child(div().flex_none().w(rems(STATUS_COLUMN / 16.)))
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_fold(group, cx)))
            .test_support()
            .into_any_element()
    }

    /// Stage every file of `group`, or unstage every staged one.
    fn stage_group(&mut self, group: ChangeGroup, cx: &mut Context<Self>) {
        match group {
            ChangeGroup::Staged => self.git_op(git::unstage_all, cx),
            ChangeGroup::Unstaged => self.git_op(git::stage_tracked, cx),
            ChangeGroup::Untracked => {
                let paths: Vec<String> = self.tree().map_or_else(Vec::new, |tree| {
                    tree.entries
                        .iter()
                        .filter(|e| e.kind == EntryKind::Untracked)
                        .map(|e| e.path.clone())
                        .collect()
                });
                if !paths.is_empty() {
                    self.git_op(move |top| git::stage(top, &paths), cx);
                }
            }
        }
    }

    /// A list item is laid out as its own root, so a row only gets the
    /// list's width (and its text only gives way) when it asks for it: the
    /// wrapper takes the full width, the row fills it inside the inset.
    fn render_line(&self, line: &Line, cx: &mut Context<Self>) -> AnyElement {
        let row = match line {
            Line::Header {
                group,
                count,
                folded,
            } => self.render_section_header(*group, *count, *folded, cx),
            Line::Dir {
                group,
                dir,
                count,
                collapsed,
            } => self
                .render_dir(*group, dir, *count, *collapsed, cx)
                .test_support()
                .into_any_element(),
            Line::Entry {
                group,
                entry,
                badge,
                nested,
            } => match self.tree().and_then(|tree| tree.entries.get(*entry)) {
                Some(status) => {
                    let indent = if *nested { 18. } else { 0. };
                    self.render_entry(status, *group, *badge, indent, cx)
                }
                None => div().h(rems(ROW_HEIGHT / 16.)).into_any_element(),
            },
            // Lined up with the files' names.
            Line::Hint => div()
                .h(rems(ROW_HEIGHT / 16.))
                .pl(rems(28. / 16.))
                .flex()
                .items_center()
                .truncate()
                .text_size(rems(11.5 / 16.))
                .text_color(ui::faint())
                .child(language::text(cx, "files.changes.nothing_staged_why"))
                .into_any_element(),
        };
        div().w_full().px_1p5().child(row).into_any_element()
    }

    fn render_dir(
        &self,
        group: ChangeGroup,
        dir: &str,
        count: usize,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = (group, dir.to_string());
        h_flex()
            .id(SharedString::from(format!("changes-dir-{group:?}-{dir}")))
            .role(Role::Button)
            .aria_label(dir.to_string())
            .aria_expanded(!collapsed)
            .h(rems(ROW_HEIGHT / 16.))
            .w_full()
            .px_1p5()
            .gap_1p5()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(ui::surface_hover()))
            .child(
                Icon::new(if collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .xsmall()
                .text_color(ui::faint()),
            )
            .child(
                Icon::new(if collapsed {
                    IconName::Folder
                } else {
                    IconName::FolderOpen
                })
                .small()
                .text_color(ui::muted()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(12.5 / 16.))
                    .text_color(ui::muted())
                    .child(dir.to_string()),
            )
            .child(
                div()
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(10.5))
                    .text_color(ui::faint())
                    .child(count.to_string()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.collapsed.remove(&key) {
                    this.collapsed.insert(key.clone());
                }
                this.relayout();
                cx.notify();
            }))
    }

    fn render_entry(
        &self,
        entry: &StatusEntry,
        group: ChangeGroup,
        badge: char,
        indent: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self
            .selected
            .as_ref()
            .is_some_and(|(g, path)| *g == group && *path == entry.path);
        let hovered = self
            .hovered
            .as_ref()
            .is_some_and(|(g, path)| *g == group && *path == entry.path);
        let show_actions = selected || hovered;
        // The name first, always whole; its folder after it, quieter, giving
        // way from its start so the part nearest the file stays readable.
        let (dir, name) = match entry.path.rsplit_once('/') {
            Some((dir, name)) if indent == 0. => (dir, name),
            Some((_, name)) => ("", name),
            None => ("", entry.path.as_str()),
        };
        let (icon, tint) = file_icon(name);
        let deleted = badge == 'D';
        let lines = match group {
            ChangeGroup::Staged => entry.staged_lines,
            ChangeGroup::Unstaged | ChangeGroup::Untracked => entry.unstaged_lines,
        }
        .filter(|&(added, removed)| added + removed > 0);
        let staged = group == ChangeGroup::Staged;
        let conflict = entry.kind == EntryKind::Conflict;
        let id = format!("change-{group:?}-{}", entry.path);
        let weak = cx.entity().downgrade();
        // A rename names where it came from.
        let tip = match &entry.orig {
            Some(orig) => format!("{orig} \u{2192} {}", entry.path),
            None => entry.path.clone(),
        };
        // Discard and stage take the line counts' place while the row is
        // hovered or holds the keyboard cursor; at rest they take no room,
        // so the folder keeps it.
        let actions = show_actions.then(|| {
            let toggle = {
                let (weak, entry) = (weak.clone(), entry.clone());
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    let _ = weak.update(cx, |this, cx| this.toggle(&entry, group, cx));
                }
            };
            let discard = {
                let (weak, entry) = (weak.clone(), entry.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let entry = entry.clone();
                    let _ = weak.update(cx, |this, cx| {
                        this.confirm_discard(entry, group, window, cx)
                    });
                }
            };
            let actions_id = format!("{id}-actions");
            let toggle_id = format!("{id}-toggle");
            h_flex()
                .id(SharedString::from(actions_id.clone()))
                .debug_selector(move || actions_id)
                .flex_none()
                .gap(px(2.))
                // A row action must not also open the diff.
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    ActionButton::new(SharedString::from(format!("{id}-discard")))
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::Undo2))
                        .tooltip(language::text(cx, "files.changes.discard_menu"))
                        .disabled(conflict)
                        .on_click(discard),
                )
                .child(
                    ActionButton::new(SharedString::from(toggle_id.clone()))
                        .debug_selector(move || toggle_id)
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(if staged {
                            IconName::Minus
                        } else {
                            IconName::Plus
                        }))
                        .tooltip(language::text(
                            cx,
                            if staged {
                                "files.changes.unstage"
                            } else {
                                "files.changes.stage"
                            },
                        ))
                        .on_click(toggle),
                )
        });
        let path = entry.path.clone();
        let hover_path = entry.path.clone();
        let menu_entry = entry.clone();
        h_flex()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .role(Role::ListBoxOption)
            .aria_label(tip.clone())
            .aria_selected(selected)
            .w_full()
            .h(rems(ROW_HEIGHT / 16.))
            .pl(rems((6. + indent) / 16.))
            .pr_1p5()
            .gap_1p5()
            .rounded_md()
            .cursor_pointer()
            // The keyboard cursor, as the palette marks its choice: a tint and a
            // hairline that stay readable on any theme (the border is always there
            // so the row never shifts).
            .border_1()
            .when(selected, |d| {
                d.bg(ui::accent().opacity(0.14))
                    .border_color(ui::accent().opacity(0.45))
            })
            .when(!selected, |d| {
                d.border_color(gpui_kit::transparent_black())
                    .hover(|s| s.bg(ui::surface_hover()))
            })
            .child(
                Icon::new(icon)
                    .small()
                    .text_color(if deleted { ui::faint() } else { tint }),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1p5()
                    .items_baseline()
                    .text_size(rems(13. / 16.))
                    .child(
                        div()
                            .flex_none()
                            .max_w_full()
                            .truncate()
                            .text_color(if deleted { ui::muted() } else { ui::fg() })
                            .when(deleted, |d| d.line_through())
                            .child(name.to_string()),
                    )
                    .when(!dir.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis_start()
                                .text_size(rems(11.5 / 16.))
                                .text_color(ui::faint())
                                .child(dir.to_string()),
                        )
                    }),
            )
            .when_some(lines.filter(|_| !show_actions), |d, (added, removed)| {
                d.child(
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(11.))
                        .when(added > 0, |d| {
                            d.child(div().text_color(ui::success()).child(format!("+{added}")))
                        })
                        .when(removed > 0, |d| {
                            d.child(
                                div()
                                    .text_color(ui::danger())
                                    .child(format!("\u{2212}{removed}")),
                            )
                        }),
                )
            })
            .children(actions)
            .child(status_letter(badge))
            .tooltip(move |window, cx| ui::tooltip(tip.clone()).build(window, cx))
            .on_hover(cx.listener(move |this, &entered, _, cx| {
                let key = (group, hover_path.clone());
                if entered {
                    if this.hovered.as_ref() != Some(&key) {
                        this.hovered = Some(key);
                        cx.notify();
                    }
                } else if this.hovered.as_ref() == Some(&key) {
                    this.hovered = None;
                    cx.notify();
                }
            }))
            .on_click(
                cx.listener(move |this, _, window, cx| this.open_entry(&path, group, window, cx)),
            )
            .context_menu(move |menu, _, cx| {
                let entry = menu_entry.clone();
                let deleted = match group {
                    ChangeGroup::Staged => entry.index == 'D',
                    ChangeGroup::Unstaged | ChangeGroup::Untracked => entry.worktree == 'D',
                };
                let open = {
                    let (weak, path) = (weak.clone(), entry.path.clone());
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |this, cx| this.open_file(&path, window, cx));
                    }
                };
                let discard = {
                    let (weak, entry) = (weak.clone(), entry.clone());
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        let entry = entry.clone();
                        let _ = weak.update(cx, |this, cx| {
                            this.confirm_discard(entry, group, window, cx)
                        });
                    }
                };
                let toggle = {
                    let (weak, entry) = (weak.clone(), entry.clone());
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |this, cx| this.toggle(&entry, group, cx));
                    }
                };
                menu.item(
                    PopupMenuItem::new(language::text(cx, "files.changes.open_file"))
                        .icon(Icon::new(IconName::File))
                        .disabled(deleted)
                        .on_click(open),
                )
                .item(
                    PopupMenuItem::new(language::text(
                        cx,
                        match group {
                            ChangeGroup::Staged => "files.changes.unstage",
                            ChangeGroup::Unstaged | ChangeGroup::Untracked => "files.changes.stage",
                        },
                    ))
                    .icon(Icon::new(match group {
                        ChangeGroup::Staged => IconName::Minus,
                        ChangeGroup::Unstaged | ChangeGroup::Untracked => IconName::Plus,
                    }))
                    .on_click(toggle),
                )
                .separator()
                .item(
                    PopupMenuItem::new(language::text(cx, "files.changes.discard_menu"))
                        .icon(Icon::new(IconName::Undo2))
                        .disabled(entry.kind == EntryKind::Conflict)
                        .on_click(discard),
                )
            })
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let repo = match &self.repo {
            None => {
                return empty_state(
                    IconName::RefreshCw,
                    language::text(cx, "files.changes.reading_status"),
                )
                .into_any_element();
            }
            Some(None) => {
                return empty_state(
                    IconName::GitBranch,
                    language::text(cx, "files.not_a_git_repo"),
                )
                .into_any_element();
            }
            Some(Some(repo)) => repo,
        };
        if repo.tree.entries.is_empty() {
            // Nothing to commit: the commit box steps aside, and Amend (once
            // there is a commit to amend) brings it back with the last
            // message.
            let amend = (!self.amend && repo.tree.branch.oid.is_some()).then(|| {
                ActionButton::new("changes-amend-last")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::GitCommitHorizontal))
                    .label(language::text(cx, "files.changes.amend_last"))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_amend(window, cx)))
            });
            let stashes = (self.offers_stashes && repo.stashes > 0).then(|| {
                ActionButton::new("changes-show-stashes")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::Archive))
                    .label(language::text(cx, "files.changes.show_stashes"))
                    .tooltip(language::text(cx, "files.changes.show_stashes_why"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ChangesEvent::ShowStashes)))
            });
            return empty_state(
                IconName::CircleCheck,
                language::text(cx, "files.changes.clean"),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_1()
                    .children(stashes)
                    .children(amend),
            )
            .into_any_element();
        }
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                uniform_list(
                    "changes-list",
                    self.lines.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let lines = this.lines.clone();
                        lines[range]
                            .iter()
                            .map(|line| this.render_line(line, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .py_1()
                .track_scroll(&self.scroll),
            )
            .vertical_scrollbar(&self.scroll)
            .into_any_element()
    }

    /// The commit box shows while there is something to commit, while
    /// amending (which may only rewrite the message) and while a commit runs.
    fn shows_commit(&self) -> bool {
        matches!(self.repo, Some(Some(_)))
            && (self.change_count() > 0 || self.amend || self.busy.is_some())
    }

    /// Git's last complaint, under the commit box (or alone, when the box
    /// is put away).
    fn render_error(&self) -> Option<Stateful<Div>> {
        let error = self.error.clone()?;
        Some(
            div()
                .id("changes-error")
                .flex_none()
                .max_h(rems(96. / 16.))
                .overflow_y_scroll()
                .mx_2()
                .mb_1p5()
                .px_1()
                .text_size(rems(11.5 / 16.))
                .text_color(ui::danger())
                .child(error),
        )
    }

    /// The commit box, on top: one field, like the app's search wells (the
    /// summary, with the sparkles that write it, over a description that
    /// starts as one line and grows), then the commit button at the same
    /// width and radius. The button always commits; when it can't, it is a
    /// plain label saying why. Its menu keeps push, amend and writing the
    /// message.
    fn render_commit(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let (_, staged) = self.counts();
        let button = self.commit_button(cx);
        let working = self.busy.is_some() || self.generating;
        let acts = !working && button.enabled();
        let focused = self.summary.read(cx).focus_handle(cx).is_focused(window)
            || self
                .description
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
        let label = match self
            .busy
            .or(self.generating.then_some("files.changes.writing"))
        {
            Some(key) => language::text(cx, key),
            None => match button {
                CommitButton::Commit { files } | CommitButton::NeedsSummary { files } => format!(
                    "{} {files} {}",
                    language::text(cx, "files.changes.commit"),
                    language::text(
                        cx,
                        if files == 1 {
                            "files.changes.file.one"
                        } else {
                            "files.changes.file.other"
                        }
                    )
                ),
                CommitButton::NothingStaged => language::text(cx, "files.changes.nothing_staged"),
                CommitButton::NothingToCommit => {
                    language::text(cx, "files.changes.nothing_to_commit")
                }
                CommitButton::Amend => language::text(cx, "files.changes.amend_last"),
            },
        };
        let tip = match button {
            CommitButton::Commit { .. } | CommitButton::Amend => {
                format!("{label} ({})", ui::shortcut("↵"))
            }
            CommitButton::NeedsSummary { .. } => format!(
                "{} ({})",
                language::text(cx, "files.changes.no_summary"),
                ui::shortcut("↵")
            ),
            CommitButton::NothingStaged => language::text(cx, "files.changes.nothing_staged_why"),
            CommitButton::NothingToCommit => language::text(cx, "files.changes.clean"),
        };
        let weak = cx.entity().downgrade();
        let amend = self.amend;
        let menu = move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
            let on = |action: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                let weak = weak.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let _ = weak.update(cx, |this, cx| action(this, window, cx));
                }
            };
            menu.item(
                PopupMenuItem::new(language::text(cx, "files.changes.commit"))
                    .icon(Icon::new(IconName::GitCommitHorizontal))
                    .disabled(!button.enabled())
                    .on_click(on(|this, window, cx| this.commit(false, window, cx))),
            )
            .item(
                PopupMenuItem::new(language::text(cx, "files.changes.commit_push"))
                    .icon(Icon::new(IconName::Upload))
                    .disabled(!button.enabled())
                    .on_click(on(|this, window, cx| this.commit(true, window, cx))),
            )
            .separator()
            .item(
                PopupMenuItem::new(language::text(cx, "files.changes.amend_last"))
                    .checked(amend)
                    .on_click(on(Self::toggle_amend)),
            )
            .item(
                PopupMenuItem::new(language::text(cx, "files.changes.generate_message"))
                    .icon(Icon::new(IconName::Sparkles))
                    .disabled(staged == 0)
                    .on_click(on(Self::generate)),
            )
        };
        let caret = ActionButton::new("changes-commit")
            .small()
            .disabled(working)
            .icon(Icon::new(IconName::ChevronDown))
            .tooltip(language::text(cx, "files.changes.more_commit"));
        let commit = if acts || working {
            // The accent split button: the commit, and its menu.
            h_flex()
                .w_full()
                .gap(px(1.))
                .child(
                    ActionButton::new("changes-commit-main")
                        .primary()
                        .small()
                        .flex_1()
                        .min_w_0()
                        .rounded_r_none()
                        .label(label)
                        .loading(working)
                        .disabled(!acts)
                        .tooltip(tip)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.commit(false, window, cx)),
                        ),
                )
                .child(caret.primary().rounded_l_none().dropdown_menu(menu))
        } else {
            // Waiting: one quiet surface with the reason, the menu's caret
            // inside it.
            h_flex()
                .w_full()
                .h(rems(28. / 16.))
                .pr(px(3.))
                .rounded_lg()
                .bg(ui::surface())
                .child(
                    div()
                        .id("changes-commit-main")
                        .flex_1()
                        .min_w_0()
                        .pl(rems(25. / 16.))
                        .flex()
                        .justify_center()
                        .truncate()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(ui::faint())
                        .tooltip(move |window, cx| ui::tooltip(tip.clone()).build(window, cx))
                        .child(label),
                )
                .child(caret.ghost().xsmall().dropdown_menu(menu))
        };
        v_flex()
            .flex_none()
            .mx_2()
            .mb_1p5()
            .gap_1p5()
            .capture_key_down(cx.listener(Self::on_commit_key))
            .child(
                v_flex()
                    .w_full()
                    .pl_1()
                    .pr(px(3.))
                    .py_1()
                    .rounded_lg()
                    .bg(ui::well())
                    // No frame at rest, as the search wells; the accent
                    // only while typing in it.
                    .border_1()
                    .border_color(if focused {
                        ui::accent().opacity(0.5)
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(rems(13. / 16.))
                                    .child(Input::new(&self.summary).appearance(false).small()),
                            )
                            .child(
                                ActionButton::new("changes-write")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::Sparkles))
                                    .loading(self.generating)
                                    .disabled(working || staged == 0)
                                    .tooltip(language::text(cx, "files.changes.write_message_why"))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.generate(window, cx)
                                        }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .text_size(rems(12.5 / 16.))
                            .text_color(ui::muted())
                            .child(Textarea::new(&self.description).appearance(false).small()),
                    ),
            )
            .child(commit)
    }
}

impl Render for ChangesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The sidebar slot paints the glass; no fill here.
        let ctx = if crate::shared::vim_keys::enabled(cx) {
            "GentleChanges vim"
        } else {
            "GentleChanges"
        };
        v_flex()
            .track_focus(&self.focus)
            .key_context(ctx)
            .size_full()
            .min_h_0()
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_first))
            .on_action(cx.listener(Self::select_last))
            .on_action(cx.listener(Self::open_selected))
            .on_action(cx.listener(Self::toggle_selected))
            .on_action(cx.listener(Self::stage_selected))
            .on_action(cx.listener(Self::unstage_selected))
            .when(self.shows_commit(), |d| {
                d.child(self.render_commit(window, cx))
            })
            .children(self.render_error())
            .children(self.render_location(cx))
            .child(self.render_list(cx))
    }
}

/// The status letter, in its color like the Files tab's: A, M, D, R, `?`
/// untracked, `U` conflict.
fn status_letter(badge: char) -> Div {
    let color = if badge == 'U' {
        ui::danger()
    } else {
        status_color(badge)
    };
    div()
        .flex_none()
        .w(rems(STATUS_COLUMN / 16.))
        .flex()
        .justify_center()
        .font_family(ui::mono())
        .text_size(ui::code_rems(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(badge.to_string())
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

/// Changes groups by folder unless the list was chosen: a missing or
/// invalid `changesGroupByFolder` reads as by folder.
fn read_group_by_folder(path: &Path) -> bool {
    themes::read_key(path, "changesGroupByFolder")
        .and_then(|value| value.as_bool())
        .unwrap_or(true)
}

fn write_group_by_folder(path: &Path, by_folder: bool) -> std::io::Result<()> {
    themes::write_key(path, "changesGroupByFolder", by_folder.into())
}

// ── Commit messages from Gentle Shell ──────────────────────────────────────

fn commit_prompt(diff: &str) -> String {
    format!(
        "Write a git commit message for the staged changes below, following Conventional \
         Commits (`type(scope): summary`, types: feat, fix, refactor, perf, docs, test, build, \
         ci, chore, style). Reply with the message only, no code fences, quotes or commentary: \
         a summary line of at most 72 characters in the imperative mood, then a blank line, \
         then a short body wrapped at 72 columns explaining what changed and why. Omit the body \
         for trivial changes.\n\n<diff>\n{diff}</diff>\n"
    )
}

/// Run the user's Gentle Shell once, in print mode without a session or
/// tools, on the staged diff. Blocking; call off the UI thread.
fn generate_message(toplevel: &Folder) -> Result<(String, String), String> {
    let diff = git::staged_diff(toplevel, DIFF_LIMIT)?;
    if diff.trim().is_empty() {
        return Err("Stage some changes first; the message is written from the staged diff".into());
    }
    // Another machine's diff is written up by this computer's Gentle Shell.
    let spec = if toplevel.is_remote() {
        crate::features::backend::home_shell_spec()
    } else {
        crate::features::backend::shell_spec(toplevel)
    }
    .map_err(|e| format!("{e:#}"))?;
    // Launcher options (home selectors) come before Pi's own arguments;
    // interactive-host dialogs make no sense for a one-shot print run.
    let mut command = spec.print_command(["--print", "--no-session", "--no-tools"]);
    command.arg(commit_prompt(&diff)).stdin(Stdio::null());
    let out = command
        .output()
        .map_err(|e| format!("Could not start gentle-shell: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = if stderr.trim().is_empty() {
            stdout
        } else {
            stderr
        };
        let (tail, _) = ui::tail(detail.trim(), 6);
        return Err(format!("gentle-shell failed: {tail}"));
    }
    parse_commit_message(&stdout).ok_or_else(|| "gentle-shell returned no message".into())
}

/// `(summary, description)` from a model reply: code fences, a leading
/// "Commit message:" label and wrapping quotes are dropped.
fn parse_commit_message(reply: &str) -> Option<(String, String)> {
    let lines: Vec<&str> = reply
        .lines()
        .filter(|line| !line.trim_start().starts_with("```"))
        .collect();
    let start = lines.iter().position(|line| {
        let line = line.trim();
        !line.is_empty()
            && !line
                .trim_end_matches(':')
                .eq_ignore_ascii_case("commit message")
    })?;
    let summary = lines[start].trim();
    let summary = summary
        .strip_prefix("Summary:")
        .unwrap_or(summary)
        .trim()
        .trim_matches(|c| c == '"' || c == '`' || c == '\'')
        .trim()
        .to_string();
    let description = lines[start + 1..].join("\n").trim().to_string();
    (!summary.is_empty()).then_some((summary, description))
}

#[cfg(test)]
mod tests {
    use super::{
        ChangeGroup, ChangesView, Folder, Line, Repo, parse_commit_message, read_group_by_folder,
        write_group_by_folder,
    };
    use gentle_core::git::status::parse_status_v2;

    /// The list's rows: each header with whether it is folded, each entry
    /// with its path.
    fn rows(view: &ChangesView) -> Vec<String> {
        let tree = view.tree().unwrap();
        view.lines
            .iter()
            .map(|line| match line {
                Line::Header { group, folded, .. } => format!("{group:?} folded={folded}"),
                Line::Entry { group, entry, .. } => {
                    format!("{group:?} {}", tree.entries[*entry].path)
                }
                Line::Dir { group, dir, .. } => format!("{group:?} dir {dir}"),
                Line::Hint => "Staged hint".to_string(),
            })
            .collect()
    }

    #[gpui::test]
    fn folded_group_keeps_its_header_and_survives_a_status_refresh(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let root = std::env::temp_dir();
        let (view, cx) =
            cx.add_window_view(|window, cx| ChangesView::new(root.clone(), window, cx));
        let repo = |raw: &str| Repo {
            toplevel: Folder::here(&root),
            tree: parse_status_v2(raw),
            repository: None,
            stashes: 0,
        };
        let first = repo("1 .M N... 100644 100644 100644 aaaa bbbb a.rs\0? b.txt\0");
        let refreshed = repo("1 .M N... 100644 100644 100644 aaaa bbbb a.rs\0? b.txt\0? c.txt\0");
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                // The flat list, whatever the saved choice is.
                view.tree_mode = false;
                view.apply(Some(first), cx);
                view.toggle_fold(ChangeGroup::Untracked, cx);
                assert_eq!(
                    rows(view),
                    [
                        "Staged folded=false",
                        "Staged hint",
                        "Unstaged folded=false",
                        "Unstaged a.rs",
                        "Untracked folded=true"
                    ]
                );
                view.apply(Some(refreshed), cx);
                assert_eq!(
                    rows(view),
                    [
                        "Staged folded=false",
                        "Staged hint",
                        "Unstaged folded=false",
                        "Unstaged a.rs",
                        "Untracked folded=true"
                    ]
                );
                view.toggle_fold(ChangeGroup::Untracked, cx);
                assert_eq!(
                    rows(view),
                    [
                        "Staged folded=false",
                        "Staged hint",
                        "Unstaged folded=false",
                        "Unstaged a.rs",
                        "Untracked folded=false",
                        "Untracked b.txt",
                        "Untracked c.txt"
                    ]
                );
            });
        });
    }

    #[gpui::test]
    fn a_followed_worktree_drops_reads_of_the_one_shown_before(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let root = std::env::temp_dir().join("shop");
        let linked = std::env::temp_dir().join("shop.worktrees").join("login");
        let (view, cx) =
            cx.add_window_view(|window, cx| ChangesView::new(root.clone(), window, cx));
        let repo = |toplevel: &std::path::PathBuf, file: &str| Repo {
            toplevel: Folder::here(toplevel),
            tree: parse_status_v2(&format!("? {file}\0")),
            repository: None,
            stashes: 0,
        };
        let files = |view: &ChangesView| -> Vec<String> {
            rows(view)
                .into_iter()
                .filter(|row| !row.contains("folded") && row != "Staged hint")
                .collect()
        };
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                // Hidden, so no git runs on these made-up folders.
                view.visible = false;
                view.tree_mode = false;
                view.apply(Some(repo(&root, "root.txt")), cx);
                view.show_worktree(Folder::here(&linked), true, cx);
                // A read of the root still running when the tab moved.
                view.apply(Some(repo(&root, "late.txt")), cx);
                assert_eq!(files(view), ["Untracked root.txt"]);
                view.apply(Some(repo(&linked, "login.txt")), cx);
                assert_eq!(files(view), ["Untracked login.txt"]);
                let location = view.location(cx).unwrap();
                assert!(location.starts_with("Worktree: ") && location.ends_with("login"));
                // Back on a tab at the root.
                view.show_worktree(Folder::here(&root), false, cx);
                view.apply(Some(repo(&linked, "login-late.txt")), cx);
                assert_eq!(files(view), ["Untracked login.txt"]);
                view.apply(Some(repo(&root, "root.txt")), cx);
                assert_eq!(files(view), ["Untracked root.txt"]);
                assert_eq!(view.location(cx), None);
            });
        });
    }

    /// A remote tab's change opens its diff read on its machine: a click
    /// (a tracked or an untracked file) asks for it there, says nothing and
    /// opens nothing of this computer's; its Open file still says why it
    /// doesn't open here.
    #[gpui::test]
    fn a_remote_change_opens_its_diff_on_its_machine(cx: &mut gpui_kit::TestAppContext) {
        use crate::features::remote::OpenDiff;
        use gpui_kit::component::WindowExt as _;
        cx.update(gpui_kit::init);
        let asked: std::rc::Rc<std::cell::RefCell<Vec<OpenDiff>>> = Default::default();
        let seen = asked.clone();
        cx.update(|cx| {
            cx.on_action(move |action: &OpenDiff, _| seen.borrow_mut().push(action.clone()));
        });
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_theirs, _) = listener.accept().unwrap();
        let connection =
            pi_rpc::remote::Connection::plain(pi_rpc::remote::Stream::Tcp(ours), "studio".into());
        let machine = crate::features::remote::Runner::over("studio", connection.unwrap());
        let there = Folder::on(machine, "/home/me/app");
        let root = std::env::temp_dir();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |window, cx| {
                gpui_kit::AppContext::new(cx, |cx| ChangesView::new(root, window, cx))
            })
        });
        let (window, view) = cx.foreground_executor().block_test(opening).unwrap();
        let cx = &mut gpui_kit::VisualTestContext::from_window(window, cx);
        let opened = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = opened.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &super::ChangesEvent, _| {
                if matches!(
                    event,
                    super::ChangesEvent::OpenDiff(_) | super::ChangesEvent::OpenFile(_)
                ) {
                    counted.set(counted.get() + 1);
                }
            })
            .detach();
        });
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.visible = false;
                view.apply(
                    Some(Repo {
                        toplevel: there.clone(),
                        tree: parse_status_v2("1 .M N... 100644 100644 100644 0 0 b.rs\0? a.rs\0"),
                        repository: None,
                        stashes: 0,
                    }),
                    cx,
                );
                let before = window.notifications(cx).len();
                view.open_entry("a.rs", ChangeGroup::Untracked, window, cx);
                view.open_entry("b.rs", ChangeGroup::Unstaged, window, cx);
                assert_eq!(window.notifications(cx).len(), before);
                // The context menu's Open file says why it doesn't.
                view.open_file("a.rs", window, cx);
                assert_eq!(window.notifications(cx).len(), before + 1);
            });
        });
        cx.run_until_parked();
        assert_eq!(opened.get(), 0);
        let diff = |path: &str| OpenDiff {
            root: there.clone(),
            path: path.into(),
            commit: None,
        };
        assert_eq!(*asked.borrow(), [diff("a.rs"), diff("b.rs")]);
    }

    /// On a remote tab whose machine reads its files, the context menu's
    /// Open file opens the change's file there, read-only, the way its
    /// Files open one (`remote::OpenFile`), with nothing said; a machine
    /// whose server doesn't read files says why instead.
    #[gpui::test]
    fn a_remote_changes_open_file_reads_it_there(cx: &mut gpui_kit::TestAppContext) {
        use crate::features::remote::{self, OpenFile, SavedMachine, SessionRef};
        use gentle_core::remote_machines::SshAddress;
        use gpui_kit::component::WindowExt as _;
        use pi_rpc::remote::relay::SessionInfo;
        cx.update(gpui_kit::init);
        let scratch = std::env::temp_dir().join(format!(
            "gentle-changes-open-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let asked: std::rc::Rc<std::cell::RefCell<Vec<OpenFile>>> = Default::default();
        let seen = asked.clone();
        let (store, dir) = (scratch.join("settings.json"), scratch.join("remote"));
        cx.update(|cx| {
            cx.on_action(move |action: &OpenFile, _| seen.borrow_mut().push(action.clone()));
            remote::load(Some(store), Some(dir), false, cx);
        });
        let mut pairs = Vec::new();
        let mut folder = |host: &str, hello: serde_json::Value, cx: &mut gpui_kit::App| {
            let saved = SavedMachine::over_ssh(&SshAddress::parse(&format!("me@{host}")).unwrap());
            let at = SessionRef {
                machine: saved.fingerprint.clone(),
                machine_name: saved.name.clone(),
                session: "far".into(),
                title: "far".into(),
            };
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let ours = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            pairs.push(listener.accept().unwrap().0);
            let connection =
                pi_rpc::remote::Connection::plain(pi_rpc::remote::Stream::Tcp(ours), host.into());
            let session = SessionInfo {
                cwd: Some("/home/me/app".into()),
                ..SessionInfo::named("far", "far")
            };
            remote::serve_machine(saved, connection.unwrap(), &hello, vec![session], cx);
            remote::session_folder(&at, cx).unwrap()
        };
        let reads = cx.update(|cx| {
            folder(
                "reads",
                serde_json::json!({"type": "hello", "version": 1, "exec": true, "files": true}),
                cx,
            )
        });
        let older = cx.update(|cx| {
            folder(
                "older",
                serde_json::json!({"type": "hello", "version": 1, "exec": true}),
                cx,
            )
        });
        let root = std::env::temp_dir();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |window, cx| {
                gpui_kit::AppContext::new(cx, |cx| ChangesView::new(root, window, cx))
            })
        });
        let (window, view) = cx.foreground_executor().block_test(opening).unwrap();
        let cx = &mut gpui_kit::VisualTestContext::from_window(window, cx);
        let opened = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = opened.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &super::ChangesEvent, _| {
                if matches!(event, super::ChangesEvent::OpenFile(_)) {
                    counted.set(counted.get() + 1);
                }
            })
            .detach();
        });
        let open = |top: &Folder, cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                let before = window.notifications(cx).len();
                view.update(cx, |view, cx| {
                    view.visible = false;
                    view.apply(
                        Some(Repo {
                            toplevel: top.clone(),
                            tree: parse_status_v2("? src/a.rs\0"),
                            repository: None,
                            stashes: 0,
                        }),
                        cx,
                    );
                    view.open_file("src/a.rs", window, cx);
                });
                window.notifications(cx).len() - before
            })
        };
        assert_eq!(open(&reads, cx), 0, "nothing to say");
        cx.run_until_parked();
        assert_eq!(
            *asked.borrow(),
            [OpenFile {
                root: reads.clone(),
                path: std::path::PathBuf::from("/home/me/app/src/a.rs"),
            }]
        );
        assert_eq!(open(&older, cx), 1, "says why");
        cx.run_until_parked();
        assert_eq!(asked.borrow().len(), 1);
        assert_eq!(opened.get(), 0, "never one of this computer's");
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// The context menu's Open file opens a change of a repository here.
    #[gpui::test]
    fn open_file_opens_a_change_here(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let root = std::env::temp_dir();
        let (view, cx) =
            cx.add_window_view(|window, cx| ChangesView::new(root.clone(), window, cx));
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = opened.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &super::ChangesEvent, _| {
                if let super::ChangesEvent::OpenFile(path) = event {
                    seen.borrow_mut().push(path.clone());
                }
            })
            .detach();
        });
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.visible = false;
                view.apply(
                    Some(Repo {
                        toplevel: Folder::here(&root),
                        tree: parse_status_v2("? a.rs\0"),
                        repository: None,
                        stashes: 0,
                    }),
                    cx,
                );
                view.open_file("a.rs", window, cx);
            });
        });
        assert_eq!(*opened.borrow(), [root.join("a.rs")]);
    }

    #[gpui::test]
    fn keyboard_selection_follows_the_visible_rows(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let root = std::env::temp_dir();
        let (view, cx) =
            cx.add_window_view(|window, cx| ChangesView::new(root.clone(), window, cx));
        let repo = |raw: &str| Repo {
            toplevel: Folder::here(&root),
            tree: parse_status_v2(raw),
            repository: None,
            stashes: 0,
        };
        let unstaged = "1 .M N... 100644 100644 100644 aaaa bbbb a.rs\0\
                        1 .M N... 100644 100644 100644 aaaa bbbb src/c.txt\0";
        let staged = "1 .M N... 100644 100644 100644 aaaa bbbb a.rs\0\
                      1 M. N... 100644 100644 100644 aaaa bbbb src/c.txt\0";
        let committed = "1 .M N... 100644 100644 100644 aaaa bbbb a.rs\0";
        let select = |view: &mut ChangesView, cx: &mut gpui::Context<ChangesView>, row: &str| {
            let ix = rows(view).iter().position(|r| r == row).unwrap();
            view.select_index(ix, cx);
        };
        let c = |group| Some((group, "src/c.txt".to_string()));
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.tree_mode = true;
                view.apply(Some(repo(unstaged)), cx);

                // Collapsing the folder that holds the selection hides it:
                // the selection clears, so Space has nothing to act on.
                select(view, cx, "Unstaged src/c.txt");
                view.collapsed
                    .insert((ChangeGroup::Unstaged, "src".to_string()));
                view.relayout();
                assert_eq!(view.selected, None);
                assert!(view.selected_entry().is_none());
                view.collapsed.clear();
                view.relayout();

                // The file changes group (Space, then the status refresh,
                // or a `git add` elsewhere): the highlight follows it.
                select(view, cx, "Unstaged src/c.txt");
                view.apply(Some(repo(staged)), cx);
                assert_eq!(view.selected, c(ChangeGroup::Staged));
                assert_eq!(
                    view.selected_entry().map(|(g, e)| (g, e.path)),
                    c(ChangeGroup::Staged)
                );
                assert_eq!(
                    view.selected_index().map(|ix| rows(view)[ix].clone()),
                    Some("Staged src/c.txt".to_string())
                );
                // And back again.
                view.apply(Some(repo(unstaged)), cx);
                assert_eq!(view.selected, c(ChangeGroup::Unstaged));

                // The file is no longer changed: nothing stays selected.
                view.apply(Some(repo(committed)), cx);
                assert_eq!(view.selected, None);
            });
        });
    }

    #[test]
    fn group_by_folder_is_the_default_and_a_saved_list_is_kept() {
        let dir = std::env::temp_dir().join(format!(
            "gentle-changes-view-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        assert!(read_group_by_folder(&path), "no settings file");
        std::fs::write(&path, r#"{"changesGroupByFolder":"no"}"#).unwrap();
        assert!(read_group_by_folder(&path), "invalid value");
        std::fs::write(&path, r#"{"theme":"Studio"}"#).unwrap();
        write_group_by_folder(&path, false).unwrap();
        assert!(!read_group_by_folder(&path));
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["theme"], "Studio");
        write_group_by_folder(&path, true).unwrap();
        assert!(read_group_by_folder(&path));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn commit_message_summary_and_body() {
        let reply = "feat(files): add changes tab\n\nSplit the working tree into staged\nand unstaged sections.\n";
        assert_eq!(
            parse_commit_message(reply),
            Some((
                "feat(files): add changes tab".into(),
                "Split the working tree into staged\nand unstaged sections.".into()
            ))
        );
    }

    #[test]
    fn commit_message_strips_fences_labels_and_quotes() {
        let reply = "Commit message:\n```\n\"fix: handle detached HEAD\"\n```\n";
        assert_eq!(
            parse_commit_message(reply),
            Some(("fix: handle detached HEAD".into(), String::new()))
        );
        assert_eq!(parse_commit_message("\n```\n```\n"), None);
    }

    struct ChangesWorktree {
        folder: Folder,
        _dir: crate::TestDir,
    }

    impl ChangesWorktree {
        fn new(files: usize) -> Self {
            let dir = crate::TestDir::new();
            let repo = Self {
                folder: Folder::here(&dir.0),
                _dir: dir,
            };
            repo.git(&["init", "-q", "--template=", "-b", "main"]);
            for i in 0..files {
                std::fs::write(repo.folder.join(format!("{i:02}.rs")), "fn main() {}\n").unwrap();
            }
            repo
        }

        fn git(&self, args: &[&str]) -> String {
            super::git::run(&self.folder, args).unwrap()
        }

        fn open<'a>(
            &self,
            cx: &'a mut gpui_kit::TestAppContext,
        ) -> (
            gpui_kit::Entity<ChangesView>,
            &'a mut gpui_kit::VisualTestContext,
        ) {
            cx.update(gpui_kit::init);
            let root = self.folder.path().to_path_buf();
            let (view, cx) = cx.add_window_view(|window, cx| ChangesView::new(root, window, cx));
            cx.update(|_, cx| {
                view.update(cx, |view, cx| {
                    view.show_worktree(self.folder.clone(), false, cx)
                });
            });
            cx.run_until_parked();
            (view, cx)
        }
    }

    #[gpui::test]
    fn changes_git_report_scroll_replaces_the_row_under_a_stationary_pointer(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{Modifiers, ScrollDelta, ScrollEvent, point, px};

        let repo = ChangesWorktree::new(80);
        let (_, cx) = repo.open(cx);
        let first = cx.debug_bounds("change-Untracked-00.rs").unwrap();
        let at = first.center();
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("change-Untracked-00.rs-actions").is_some());
        assert!(cx.debug_bounds("change-Untracked-01.rs-actions").is_none());

        // The wheel moves the rows, not the mouse; no click or staging.
        cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.), -first.size.height)),
            ..Default::default()
        });
        cx.run_until_parked();

        assert_eq!(cx.debug_bounds("change-Untracked-01.rs"), Some(first));
        assert!(cx.debug_bounds("change-Untracked-00.rs-actions").is_none());
        assert!(cx.debug_bounds("change-Untracked-01.rs-actions").is_some());
        assert_eq!(repo.git(&["ls-files", "--cached"]), "");
    }

    #[gpui::test]
    fn changes_git_report_opening_diffs_and_staging_use_the_clicked_rows(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::Modifiers;

        let repo = ChangesWorktree::new(2);
        let (view, cx) = repo.open(cx);
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = opened.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &super::ChangesEvent, _| {
                if let super::ChangesEvent::OpenDiff(path) = event {
                    seen.borrow_mut().push(path.clone());
                }
            })
            .detach();
        });
        let click = |cx: &mut gpui_kit::VisualTestContext, selector| {
            let at = cx.debug_bounds(selector).unwrap().center();
            cx.simulate_click(at, Modifiers::none());
            cx.run_until_parked();
        };

        click(cx, "change-Untracked-00.rs");
        assert_eq!(*opened.borrow(), [repo.folder.join("00.rs")]);
        assert_eq!(repo.git(&["ls-files", "--cached"]), "");

        click(cx, "change-Untracked-00.rs-toggle");
        assert_eq!(*opened.borrow(), [repo.folder.join("00.rs")]);
        assert_eq!(repo.git(&["ls-files", "--cached", "-z"]), "00.rs\0");
        assert!(cx.debug_bounds("change-Staged-00.rs").is_some());
        assert!(cx.debug_bounds("change-Untracked-00.rs").is_none());

        click(cx, "change-Untracked-01.rs");
        assert_eq!(
            *opened.borrow(),
            [repo.folder.join("00.rs"), repo.folder.join("01.rs")]
        );
        assert_eq!(repo.git(&["ls-files", "--cached", "-z"]), "00.rs\0");
    }

    #[gpui::test]
    fn staging_a_hovered_row_does_not_panic_when_another_row_takes_its_place(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let root = std::env::temp_dir();
        let (view, cx) =
            cx.add_window_view(|window, cx| ChangesView::new(root.clone(), window, cx));
        let repo = |raw: &str| Repo {
            toplevel: Folder::here(&root),
            tree: parse_status_v2(raw),
            repository: None,
            stashes: 0,
        };
        let before = repo(
            "1 .M N... 100644 100644 100644 aaaa bbbb a.rs\0\
             1 .M N... 100644 100644 100644 aaaa bbbb b.rs\0",
        );
        let after = repo(
            "1 M. N... 100644 100644 100644 aaaa bbbb a.rs\0\
             1 .M N... 100644 100644 100644 aaaa bbbb b.rs\0",
        );
        let all_staged = repo(
            "1 M. N... 100644 100644 100644 aaaa bbbb a.rs\0\
             1 M. N... 100644 100644 100644 aaaa bbbb b.rs\0",
        );
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.visible = false;
                view.tree_mode = false;
                view.apply(Some(before), cx);
            });
            _ = window.draw(cx);
        });
        assert!(cx.debug_bounds("change-Unstaged-a.rs-actions").is_none());
        let row_bounds = cx
            .debug_bounds("change-Unstaged-a.rs")
            .expect("unstaged a.rs row bounds");
        cx.simulate_mouse_move(row_bounds.center(), None, gpui_kit::Modifiers::none());
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });
        assert!(cx.debug_bounds("change-Unstaged-a.rs-actions").is_some());
        assert!(cx.debug_bounds("change-Unstaged-b.rs-actions").is_none());

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.apply(Some(after), cx);
            });
            _ = window.draw(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });
        assert!(cx.debug_bounds("change-Unstaged-a.rs-actions").is_none());
        assert!(cx.debug_bounds("change-Unstaged-b.rs-actions").is_some());

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.apply(Some(all_staged), cx);
            });
            _ = window.draw(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });
        assert!(view.read_with(cx, |view, _| view.hovered.is_none()));
    }
}
