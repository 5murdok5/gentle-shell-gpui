//! Registers the terminal, file-viewer and Git panes with the tiling
//! layer, and wires the right-side file explorer to the workspace.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use crate::features::canvas::CanvasView;
use crate::features::files::FileView;
use crate::features::history::HistoryView;
use crate::features::terminal::TerminalView;
use crate::features::tower::TowerView;
use crate::shared::language;
use crate::shared::pane::{OpenCommitDiff, PaneFactories, PaneItem, PaneKind};

/// The git work tree containing `path` (FileView::diff runs git there).
pub fn repo_root(path: &std::path::Path) -> PathBuf {
    let dir = if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    crate::features::git::toplevel(&crate::features::git::Folder::here(dir))
        .map_or_else(|| dir.to_path_buf(), |top| top.to_path_buf())
}

pub fn register(cx: &mut App) {
    crate::features::files::init(cx);
    let terminal: crate::shared::pane::PaneFactory =
        Rc::new(|cwd: PathBuf, window: &mut Window, cx: &mut App| {
            let view = cx.new(|cx| TerminalView::new(cwd, window, cx));
            let focus = view.focus_handle(cx);
            let title_view = view.clone();
            PaneItem {
                kind: PaneKind::Terminal,
                view: view.into(),
                focus,
                title: Rc::new(move |cx: &App| title_view.read(cx).title()),
                unsaved: None,
            }
        });
    let file: crate::shared::pane::PaneFactory =
        Rc::new(|path: PathBuf, window: &mut Window, cx: &mut App| {
            let view = cx.new(|cx| FileView::open(path, window, cx));
            let focus = view.focus_handle(cx);
            let title_view = view.clone();
            PaneItem {
                kind: PaneKind::File,
                view: view.into(),
                focus,
                unsaved: {
                    let view = title_view.clone();
                    Some(Rc::new(move |cx: &App| view.read(cx).has_unsaved()))
                },
                title: Rc::new(move |cx: &App| title_view.read(cx).title()),
            }
        });
    let diff: crate::shared::pane::PaneFactory =
        Rc::new(|path: PathBuf, window: &mut Window, cx: &mut App| {
            let root = repo_root(&path);
            let view = cx.new(|cx| FileView::diff(root, path, window, cx));
            let focus = view.focus_handle(cx);
            let title_view = view.clone();
            PaneItem {
                kind: PaneKind::File,
                view: view.into(),
                focus,
                title: Rc::new(move |cx: &App| title_view.read(cx).title()),
                unsaved: None,
            }
        });
    let commit_diff: crate::shared::pane::CommitDiffFactory =
        Rc::new(|open: &OpenCommitDiff, window: &mut Window, cx: &mut App| {
            let view = cx.new(|cx| {
                FileView::commit_diff(
                    open.root.clone(),
                    open.path.clone(),
                    open.commit.clone(),
                    open.parent.clone(),
                    window,
                    cx,
                )
            });
            let focus = view.focus_handle(cx);
            let title_view = view.clone();
            PaneItem {
                kind: PaneKind::File,
                view: view.into(),
                focus,
                title: Rc::new(move |cx: &App| title_view.read(cx).title()),
                unsaved: None,
            }
        });
    let history: crate::shared::pane::PaneFactory =
        Rc::new(|cwd: PathBuf, window: &mut Window, cx: &mut App| {
            let view = cx.new(|cx| HistoryView::new(cwd, window, cx));
            let focus = view.focus_handle(cx);
            let title_view = view.clone();
            PaneItem {
                kind: PaneKind::History,
                view: view.into(),
                focus,
                title: Rc::new(move |cx: &App| title_view.read(cx).title()),
                unsaved: None,
            }
        });
    let canvas: crate::shared::pane::PaneFactory =
        Rc::new(|path: PathBuf, window: &mut Window, cx: &mut App| {
            let view = cx.new(|cx| CanvasView::open(path, window, cx));
            let focus = view.focus_handle(cx);
            let title_view = view.clone();
            PaneItem {
                kind: PaneKind::Canvas,
                view: view.into(),
                focus,
                title: Rc::new(move |cx: &App| title_view.read(cx).title()),
                unsaved: None,
            }
        });
    let tower: crate::shared::pane::PaneFactory =
        Rc::new(|cwd: PathBuf, _: &mut Window, cx: &mut App| {
            let view = cx.new(|cx| TowerView::new(cwd, cx));
            let focus = view.focus_handle(cx);
            let title_view = view.clone();
            PaneItem {
                kind: PaneKind::Tower,
                view: view.into(),
                focus,
                title: Rc::new(move |cx: &App| title_view.read(cx).title()),
                unsaved: None,
            }
        });
    cx.set_global(PaneFactories {
        terminal: Some(terminal),
        file: Some(file),
        diff: Some(diff),
        commit_diff: Some(commit_diff),
        history: Some(history),
        canvas: Some(canvas),
        tower: Some(tower),
    });
}

/// The right Files | Changes | Branches sidebar for `workspace`, re-rooted when the shown
/// workspace changes. The subscriptions live as long as the workspace.
pub fn attach_sidebar(
    workspace: &Entity<crate::features::workspace::Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    use crate::features::files::{FileTreeEvent, FileTreeView};
    use crate::features::workspace::{SidebarFocus, WorkspaceEvent};

    /// A tree for `root` in the sidebar; the returned subscription keeps it
    /// following the sidebar's visibility.
    fn mount(
        workspace: &Entity<crate::features::workspace::Workspace>,
        root: PathBuf,
        window: &mut Window,
        cx: &mut App,
    ) -> Subscription {
        let tree = cx.new(|cx| FileTreeView::new(root, window, cx));
        let shown = workspace.read(cx).files_sidebar_visible();
        tree.update(cx, |tree, cx| {
            tree.set_visible(shown, cx);
            tree.set_workspace(workspace.downgrade(), cx);
        });
        let target = workspace.downgrade();
        window
            .subscribe(&tree, cx, move |_, event: &FileTreeEvent, window, cx| {
                let _ = target.update(cx, |workspace, cx| match event {
                    FileTreeEvent::Open(path) => workspace.open_file(path.clone(), window, cx),
                    FileTreeEvent::OpenToSide(path) => {
                        workspace.open_file_beside(path.clone(), window, cx)
                    }
                    FileTreeEvent::OpenInNewTab(path) => {
                        workspace.open_file_in_tab(path.clone(), window, cx)
                    }
                    FileTreeEvent::OpenDiff(path) => workspace.open_diff(path.clone(), window, cx),
                    FileTreeEvent::OpenAgent(folder) => {
                        workspace.open_agent_tab(folder.clone(), window, cx)
                    }
                    FileTreeEvent::OpenHistory(repo) => {
                        workspace.open_history(repo.clone(), window, cx)
                    }
                    FileTreeEvent::GitRan(folder) => workspace.reload_docked_history(folder, cx),
                    FileTreeEvent::InsertPath(text) => {
                        if !workspace.insert_into_composer(text, window, cx) {
                            window.push_notification(
                                Notification::info(language::text(
                                    cx,
                                    "files.insert_path.no_agent",
                                )),
                                cx,
                            );
                        }
                    }
                    FileTreeEvent::ChooseFolder => workspace.choose_root(window, cx),
                    FileTreeEvent::SearchFiles => workspace.search_files(window, cx),
                });
            })
            .detach();
        let visible = tree.downgrade();
        let toggled = window.subscribe(
            workspace,
            cx,
            move |_, event: &WorkspaceEvent, window, cx| match event {
                WorkspaceEvent::FilesVisibilityChanged(shown) => {
                    let _ = visible.update(cx, |tree, cx| tree.set_visible(*shown, cx));
                }
                WorkspaceEvent::FocusSidebar(target) => {
                    let _ = visible.update(cx, |tree, cx| match target {
                        SidebarFocus::Files => tree.focus_files(window, cx),
                        SidebarFocus::Changes => tree.focus_changes(window, cx),
                    });
                }
                _ => {}
            },
        );
        workspace.update(cx, |workspace, cx| workspace.set_sidebar(tree, window, cx));
        toggled
    }

    let root = workspace.read(cx).root();
    // Replaced (and so dropped) with the tree, so re-rooting doesn't pile up
    // subscriptions.
    let mut _toggled = mount(workspace, root, window, cx);
    // The handler gets the workspace as the emitter: holding it here would
    // keep it alive forever.
    window
        .subscribe(
            workspace,
            cx,
            move |owner, event: &WorkspaceEvent, window, cx| {
                if let WorkspaceEvent::RootChanged(root) = event {
                    _toggled = mount(&owner, root.clone(), window, cx);
                }
            },
        )
        .detach();
}
