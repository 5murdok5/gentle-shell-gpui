//! Matching: the rows and group headers shown for the current query and
//! category, from each source.

use gpui_kit::App;
use gpui_kit::assets::IconName;

use crate::shared::language;
use crate::shared::ui;
use gentle_core::fuzzy::{Needle, fuzzy_score, rank_files};

use super::{Branch, Category, Line, PaletteAction, PaletteView, Row, TabRow, WorkspaceRow};

impl PaletteView {
    /// Re-match the rows against the current query and category.
    pub(super) fn refresh_rows(&mut self, cx: &App) {
        let query = self.query.read(cx).value();
        if query.trim() != self.needle.text {
            self.needle = Needle::new(&query);
        }
        let typed = !self.needle.text.is_empty();
        let all = self.category == Category::All;
        let mut rows = Vec::new();
        if matches!(self.category, Category::All | Category::Workspaces) {
            rows.extend(self.workspace_rows(all, cx));
        }
        if matches!(self.category, Category::All | Category::Commands) {
            rows.extend(self.command_rows(if all { 12 } else { 80 }));
        }
        if self.category == Category::Tabs {
            rows.extend(self.tab_rows(cx));
        }
        if self.category == Category::Files || (all && typed) {
            rows.extend(self.file_rows(if all { 8 } else { 60 }, cx));
        }
        if self.category == Category::Branches || (all && typed) {
            rows.extend(self.branch_rows(if all { 5 } else { 60 }, cx));
        }
        if !rows.is_empty() && self.selected >= rows.len() {
            self.selected = rows.len() - 1;
        }
        self.lines = Self::lines(&rows);
        self.rows = rows;
    }

    /// Every tab that matches by title or workspace; unsearched, in the
    /// workspaces' order.
    fn tab_rows(&self, cx: &App) -> Vec<Row> {
        let query = self.needle.lower.as_str();
        // One buffer for every tab's "workspace title".
        let mut both = String::new();
        let mut scored: Vec<(usize, &TabRow)> = self
            .tabs
            .iter()
            .filter_map(|tab| {
                let score = fuzzy_score(query, &tab.title).or_else(|| {
                    both.clear();
                    both.push_str(&tab.workspace);
                    both.push(' ');
                    both.push_str(&tab.title);
                    fuzzy_score(query, &both)
                })?;
                Some((score, tab))
            })
            .collect();
        scored.sort_by_key(|(score, _)| *score);
        scored
            .into_iter()
            .map(|(_, tab)| Row {
                icon: tab.icon,
                title: tab.title.clone(),
                meta: if tab.detached.is_some() {
                    language::text(cx, "workspace.sidebar.detached")
                } else {
                    String::new()
                },
                detail: if tab.current {
                    format!(
                        "{} · {}",
                        tab.workspace,
                        language::text(cx, "palette.workspaces.current")
                    )
                } else {
                    tab.workspace.clone()
                },
                group: language::text(cx, "palette.group.tabs"),
                action: match &tab.detached {
                    Some(at) => PaletteAction::OpenRemoteSession(at.clone()),
                    None => PaletteAction::GoToTab(tab.id),
                },
                pending: false,
                workspace: None,
                current: tab.current,
            })
            .collect()
    }

    fn workspace_rows(&self, all: bool, cx: &App) -> Vec<Row> {
        let query = self.needle.text.as_str();
        let mut scored: Vec<(usize, &WorkspaceRow)> = self
            .workspaces
            .iter()
            .filter_map(|w| Some((fuzzy_score(&self.needle.lower, &w.name)?, w)))
            .collect();
        // Stable: equal scores keep the order the workspaces came in (the sidebar's).
        scored.sort_by_key(|(score, _)| *score);
        let mut rows: Vec<Row> = scored
            .into_iter()
            .take(if all { 6 } else { usize::MAX })
            .map(|(_, w)| {
                let mut meta = format!(
                    "{} {}",
                    w.tabs,
                    language::text(
                        cx,
                        if w.tabs == 1 {
                            "palette.workspaces.tab"
                        } else {
                            "palette.workspaces.tabs"
                        }
                    )
                );
                if w.current {
                    meta.push_str(" · ");
                    meta.push_str(&language::text(cx, "palette.workspaces.current"));
                }
                Row {
                    icon: if w.current {
                        IconName::Check
                    } else {
                        IconName::Layers
                    },
                    title: w.name.clone(),
                    meta,
                    detail: String::new(),
                    group: language::text(cx, "palette.group.workspaces"),
                    action: PaletteAction::SwitchWorkspace(w.index),
                    pending: false,
                    workspace: Some(w.index),
                    current: w.current,
                }
            })
            .collect();
        if all {
            if !query.is_empty() {
                rows.extend(self.machine_rows(cx));
            }
            return rows;
        }
        let exists = self
            .workspaces
            .iter()
            .any(|w| w.name.eq_ignore_ascii_case(query));
        if !query.is_empty() && !exists {
            rows.insert(
                0,
                Row {
                    icon: IconName::Plus,
                    title: format!(
                        "{} \u{201c}{query}\u{201d}",
                        language::text(cx, "palette.workspaces.create.prefix")
                    ),
                    meta: String::new(),
                    detail: format!(
                        "{} {}",
                        language::text(cx, "palette.workspaces.in"),
                        ui::split_path(&self.root).1
                    ),
                    group: language::text(cx, "palette.group.workspaces"),
                    action: PaletteAction::CreateWorkspace {
                        name: query.to_string(),
                    },
                    pending: false,
                    workspace: None,
                    current: false,
                },
            );
        }
        // The explorer opens a folder's workspace, creating it when there is
        // none: the one way to make a workspace from another folder.
        rows.push(Row {
            icon: IconName::Folder,
            title: language::text(cx, "palette.workspaces.browse"),
            meta: String::new(),
            detail: ui::with_action_keys(
                &language::text(cx, "palette.workspaces.browse_why"),
                &crate::features::workspace::OpenExplorer,
                None,
                cx,
            )
            .into(),
            group: language::text(cx, "palette.group.workspaces"),
            action: PaletteAction::OpenExplorer,
            pending: false,
            workspace: None,
            current: false,
        });
        rows.extend(self.machine_rows(cx));
        // Folders last opened or closed as workspaces, most recent first.
        rows.extend(self.recent.iter().filter_map(|folder| {
            let (parent, name) = ui::split_path(folder);
            fuzzy_score(&self.needle.lower, &name)?;
            Some(Row {
                icon: IconName::FolderClock,
                title: name,
                meta: String::new(),
                detail: parent,
                group: language::text(cx, "palette.group.recent_folders"),
                action: PaletteAction::OpenFolder(folder.clone()),
                pending: false,
                workspace: None,
                current: false,
            })
        }));
        rows
    }

    /// The other machines this computer reaches, each with its sessions
    /// and, when connected, a new one: where the sidebar's Machines goes.
    /// This machine's sessions are among the tabs.
    fn machine_rows(&self, cx: &App) -> Vec<Row> {
        use crate::features::remote::{self, MachineState, SessionRef};
        let Some(state) = remote::get(cx) else {
            return Vec::new();
        };
        let found = |text: &str| fuzzy_score(&self.needle.lower, text).is_some();
        let mut rows = Vec::new();
        for machine in state
            .machines()
            .iter()
            .filter(|machine| gentle_core::remote_machines::in_machines(&machine.saved))
        {
            let name = &machine.saved.name;
            let named = found(name);
            let sessions: Vec<_> = machine
                .sessions
                .iter()
                .filter(|info| named || found(&info.title))
                .collect();
            if !named && sessions.is_empty() {
                continue;
            }
            let connected = machine.state == MachineState::Connected;
            let count = machine.sessions.len();
            let unit = language::text(
                cx,
                if count == 1 {
                    "palette.machines.session_one"
                } else {
                    "palette.machines.session_other"
                },
            );
            let on = language::text(cx, "palette.machines.on").replace("{}", name);
            rows.push(Row {
                icon: if machine.saved.is_server() {
                    IconName::Server
                } else {
                    IconName::Monitor
                },
                title: name.clone(),
                meta: if connected {
                    format!("{count} {unit}")
                } else {
                    language::text(cx, "palette.machines.not_connected")
                },
                detail: String::new(),
                group: language::text(cx, "palette.group.machines"),
                action: PaletteAction::SelectMachine(machine.saved.fingerprint.clone()),
                pending: false,
                workspace: None,
                current: false,
            });
            rows.extend(sessions.into_iter().map(|info| {
                Row {
                    icon: IconName::MessageSquare,
                    title: info.title.clone(),
                    // "waiting for you", "working", "last seen 10:42 a.m."…
                    meta: machine
                        .status(info)
                        .map(|status| status.short)
                        .unwrap_or_default(),
                    detail: on.clone(),
                    group: language::text(cx, "palette.group.machines"),
                    action: PaletteAction::OpenRemoteSession(SessionRef {
                        machine: machine.saved.fingerprint.clone(),
                        machine_name: name.clone(),
                        session: info.id.clone(),
                        title: info.title.clone(),
                    }),
                    pending: false,
                    workspace: None,
                    current: false,
                }
            }));
            if connected && named {
                rows.push(Row {
                    icon: IconName::Plus,
                    title: language::text(cx, "workspace.machines.new_session_on")
                        .replace("{}", name),
                    meta: String::new(),
                    detail: String::new(),
                    group: language::text(cx, "palette.group.machines"),
                    action: PaletteAction::NewRemoteSession(machine.saved.fingerprint.clone()),
                    pending: false,
                    workspace: None,
                    current: false,
                });
            }
        }
        rows
    }

    fn command_rows(&self, cap: usize) -> Vec<Row> {
        let query = self.needle.command.as_str();
        let mut scored: Vec<(usize, usize, &Row)> = self
            .commands
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                let score = fuzzy_score(query, &row.title)
                    .or_else(|| fuzzy_score(query, &row.detail).map(|s| s + 500))?;
                Some((score, i, row))
            })
            .collect();
        // Keep groups together when nothing is typed.
        if !query.is_empty() {
            scored.sort_by_key(|(score, i, _)| (*score, *i));
        }
        scored
            .into_iter()
            .take(cap)
            .map(|(_, _, r)| r.clone())
            .collect()
    }

    fn file_rows(&self, cap: usize, cx: &App) -> Vec<Row> {
        let Some(files) = &self.files else {
            return Vec::new();
        };
        rank_files(files, &self.needle.lower, cap)
            .into_iter()
            .map(|i| {
                let file = &files[i];
                let path = &file.path;
                let (dir, name) = match file.name_at {
                    0 => (String::new(), path.clone()),
                    at => (path[..at - 1].to_string(), path[at..].to_string()),
                };
                Row {
                    icon: IconName::File,
                    title: name,
                    meta: String::new(),
                    detail: dir,
                    group: language::text(cx, "palette.group.files"),
                    action: PaletteAction::OpenFile(self.root.join(path)),
                    pending: false,
                    workspace: None,
                    current: false,
                }
            })
            .collect()
    }

    /// Local branches, the current one first. One checked out in another
    /// worktree names that folder and opens an agent tab there (a switch
    /// would fail); a folder that is gone says so and opens nothing.
    fn branch_rows(&self, cap: usize, cx: &App) -> Vec<Row> {
        let Some(branches) = &self.branches else {
            return Vec::new();
        };
        let mut scored: Vec<(usize, &Branch)> = branches
            .iter()
            .filter_map(|b| Some((fuzzy_score(&self.needle.lower, &b.name)?, b)))
            .collect();
        scored.sort_by_key(|(score, b)| (!b.current, *score));
        scored
            .into_iter()
            .take(cap)
            .map(|(_, b)| {
                let (icon, meta, detail, action) = match &b.worktree {
                    Some(folder) => {
                        let (prefix, leaf) = ui::split_path(folder);
                        (
                            IconName::FolderGit,
                            if b.missing {
                                language::text(cx, "palette.branch.missing")
                            } else {
                                language::text(cx, "palette.branch.in_worktree")
                            },
                            format!("{prefix}{leaf}"),
                            PaletteAction::OpenWorktree(folder.clone()),
                        )
                    }
                    None => (
                        if b.current {
                            IconName::Check
                        } else {
                            IconName::GitBranch
                        },
                        if b.current {
                            language::text(cx, "palette.branch.current")
                        } else {
                            String::new()
                        },
                        String::new(),
                        PaletteAction::SwitchBranch(b.name.clone()),
                    ),
                };
                Row {
                    icon,
                    title: b.name.clone(),
                    meta,
                    detail,
                    group: language::text(cx, "palette.group.branches"),
                    action,
                    pending: false,
                    workspace: None,
                    current: b.current,
                }
            })
            .collect()
    }

    /// Group headers and rows in display order; the scroll container's children.
    fn lines(rows: &[Row]) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut group: &str = "";
        for (i, row) in rows.iter().enumerate() {
            if row.group != group {
                group = &row.group;
                lines.push(Line::Header(row.group.clone()));
            }
            lines.push(Line::Row(i));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    // Not a glob: GPUI exports a `test` attribute that would shadow `#[test]`.
    use gpui_kit::{Entity, KeyBinding, TestAppContext, VisualTestContext};

    use std::path::PathBuf;

    use super::super::{Category, PaletteAction, PaletteInput, PaletteView, WorkspaceRow};
    use crate::features::workspaces::TabLayout;

    fn workspaces(cx: &mut TestAppContext) -> (Entity<PaletteView>, &mut VisualTestContext) {
        open(cx, Category::Workspaces, Vec::new(), Vec::new())
    }

    fn open(
        cx: &mut TestAppContext,
        category: Category,
        workspaces: Vec<WorkspaceRow>,
        recent: Vec<PathBuf>,
    ) -> (Entity<PaletteView>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        let input = PaletteInput {
            tabs: Vec::new(),
            commands: Vec::new(),
            workspaces,
            recent,
            root: std::env::temp_dir(),
            category,
            tab_layout: TabLayout::Horizontal,
            browser_card: None,
        };
        cx.add_window_view(|window, cx| PaletteView::new(input, window, cx))
    }

    fn search(view: &Entity<PaletteView>, query: &str, cx: &mut VisualTestContext) {
        view.update_in(cx, |this, window, cx| {
            this.query
                .update(cx, |state, cx| state.set_value(query, window, cx));
            this.refresh_rows(cx);
        });
    }

    fn groups(view: &Entity<PaletteView>, cx: &VisualTestContext) -> Vec<String> {
        view.read_with(cx, |this, _| {
            this.rows.iter().map(|row| row.group.clone()).collect()
        })
    }

    #[gpui::test]
    fn unfiltered_switcher_keeps_sidebar_order_and_original_targets(cx: &mut TestAppContext) {
        let rows = [(0, "A"), (2, "C"), (1, "B")]
            .into_iter()
            .map(|(index, name)| WorkspaceRow {
                index,
                name: name.into(),
                tabs: 1,
                current: index == 0,
                activity: Default::default(),
            })
            .collect();
        let (view, cx) = open(cx, Category::Workspaces, rows, Vec::new());
        assert_eq!(
            &titled(&view, cx)[..3],
            [
                ("A".into(), PaletteAction::SwitchWorkspace(0)),
                ("C".into(), PaletteAction::SwitchWorkspace(2)),
                ("B".into(), PaletteAction::SwitchWorkspace(1)),
            ]
        );
    }

    /// Recent folders follow the workspaces in their own group, most recent
    /// first, and open (or create) the workspace there; a query filters them
    /// by folder name. The open workspaces keep their rows as they were.
    #[gpui::test]
    fn recent_folders_follow_the_workspaces(cx: &mut TestAppContext) {
        let alpha = WorkspaceRow {
            index: 0,
            name: "alpha".into(),
            tabs: 1,
            current: true,
            activity: Default::default(),
        };
        let notes = PathBuf::from("/x/notes-app");
        let beta = PathBuf::from("/y/beta");
        let (view, cx) = open(
            cx,
            Category::Workspaces,
            vec![alpha],
            vec![notes.clone(), beta.clone()],
        );
        assert_eq!(
            titled(&view, cx),
            [
                ("alpha".into(), PaletteAction::SwitchWorkspace(0)),
                ("Browse folders…".into(), PaletteAction::OpenExplorer),
                ("notes-app".into(), PaletteAction::OpenFolder(notes)),
                ("beta".into(), PaletteAction::OpenFolder(beta.clone())),
            ]
        );
        assert_eq!(
            groups(&view, cx),
            [
                "Workspaces",
                "Workspaces",
                "Recent folders",
                "Recent folders"
            ]
        );

        search(&view, "beta", cx);
        let rows = titled(&view, cx);
        let recent: Vec<_> = rows
            .iter()
            .filter(|(_, action)| matches!(action, PaletteAction::OpenFolder(_)))
            .collect();
        assert_eq!(
            recent,
            [&("beta".to_string(), PaletteAction::OpenFolder(beta))]
        );
        assert_eq!(rows.last().map(|(title, _)| title.as_str()), Some("beta"));
    }

    /// All keeps to the open workspaces: recent folders are a Workspaces row.
    #[gpui::test]
    fn recent_folders_stay_out_of_all(cx: &mut TestAppContext) {
        let (view, cx) = open(
            cx,
            Category::All,
            Vec::new(),
            vec![PathBuf::from("/x/notes-app")],
        );
        for query in ["", "notes"] {
            search(&view, query, cx);
            assert!(
                !titled(&view, cx)
                    .iter()
                    .any(|(_, action)| matches!(action, PaletteAction::OpenFolder(_))),
                "query {query:?}"
            );
        }
    }

    fn titled(view: &Entity<PaletteView>, cx: &VisualTestContext) -> Vec<(String, PaletteAction)> {
        view.read_with(cx, |this, _| {
            this.rows
                .iter()
                .map(|row| (row.title.clone(), row.action.clone()))
                .collect()
        })
    }

    /// The details of the rows that run `action`.
    fn details(
        view: &Entity<PaletteView>,
        cx: &VisualTestContext,
        action: &PaletteAction,
    ) -> Vec<String> {
        view.read_with(cx, |this, _| {
            this.rows
                .iter()
                .filter(|row| row.action == *action)
                .map(|row| row.detail.clone())
                .collect()
        })
    }

    /// Making a workspace from a folder is the folder explorer (⌘O), the
    /// same as Browse folders: one row opens it, typed query or not, and
    /// none opens the system's folder dialog. A typed name still offers a
    /// workspace by that name in the current folder.
    #[gpui::test]
    fn a_workspace_from_a_folder_opens_the_explorer(cx: &mut TestAppContext) {
        let (view, cx) = workspaces(cx);
        for query in ["", "notes"] {
            view.update_in(cx, |this, window, cx| {
                this.query
                    .update(cx, |state, cx| state.set_value(query, window, cx));
                this.refresh_rows(cx);
            });
            let rows = titled(&view, cx);
            let explorer: Vec<_> = rows
                .iter()
                .filter(|(_, action)| *action == PaletteAction::OpenExplorer)
                .map(|(title, _)| title.as_str())
                .collect();
            assert_eq!(explorer, ["Browse folders…"], "query {query:?}");
            assert!(
                !rows
                    .iter()
                    .any(|(title, _)| title == "Create workspace from folder…"),
                "query {query:?}: {rows:?}"
            );
            let named = rows
                .iter()
                .any(|(title, _)| title == "Create workspace \u{201c}notes\u{201d}");
            assert_eq!(named, !query.is_empty(), "query {query:?}");
        }
    }

    /// Browse folders names the explorer's keys bound right now, none while
    /// nothing runs it.
    #[gpui::test]
    fn browse_folders_names_the_explorers_live_keys(cx: &mut TestAppContext) {
        let (view, cx) = workspaces(cx);
        let detail = "Open or create a workspace in any folder";
        assert_eq!(details(&view, cx, &PaletteAction::OpenExplorer), [detail]);
        cx.update(|_, cx| {
            cx.bind_keys([KeyBinding::new(
                "ctrl-alt-o",
                crate::features::workspace::OpenExplorer,
                None,
            )])
        });
        view.update(cx, |this, cx| this.refresh_rows(cx));
        let keys = if cfg!(target_os = "macos") {
            "⌃⌥O"
        } else {
            "Ctrl+Alt+O"
        };
        assert_eq!(
            details(&view, cx, &PaletteAction::OpenExplorer),
            [format!("{detail} ({keys})")]
        );
    }
}
