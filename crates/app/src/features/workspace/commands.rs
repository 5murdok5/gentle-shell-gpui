//! Execute typed CLI commands on the live GPUI workspace.

use gentle_core::workspace_commands::{self as protocol, Command, Output, Reply, WorkspaceInfo};

use super::*;

impl Workspace {
    pub(crate) fn workspace_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Reply {
        if matches!(command, Command::OpenTab { .. }) && self.floating_terminal_visible() {
            // Uncover the destination before it takes focus. Keep the entire
            // float until the save succeeds so an error can return to it.
            let float = self.floating_terminal.take().unwrap();
            let reply = self.apply_workspace_command(command, window, cx);
            if reply.is_err() {
                float.view.focus_handle(cx).focus(window, cx);
            }
            self.floating_terminal = Some(float);
            if reply.is_ok() {
                self.dismiss_floating_terminal(cx);
            }
            return reply;
        }
        self.apply_workspace_command(command, window, cx)
    }

    fn apply_workspace_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Reply {
        let message = match command {
            Command::OpenTab { kind, root } => {
                let root = command_root(root)?;
                if self.overlay.is_some() {
                    self.on_close_overlay(&CloseOverlay, window, cx);
                    if self.overlay.is_some() {
                        return Err(
                            "Setup is busy; wait for it to finish before opening a tab.".into()
                        );
                    }
                }
                let kind = match kind {
                    protocol::TabKind::Terminal => PaneKind::Terminal,
                    protocol::TabKind::Agent => PaneKind::Agent,
                };
                let pane = self
                    .new_pane(kind, root.clone(), None, None, window, cx)
                    .ok_or("Could not open the requested pane.")?;
                self.show_folder(root, window, cx);
                self.push_pane_tab(pane, window, cx);
                window.activate_window();
                cx.activate(true);
                format!("Opened tab in '{}'", self.spaces[self.current].name)
            }
            Command::Create { name, root } => {
                self.check_workspace_name(&name, None)?;
                let root = command_root(root)?;
                self.create_workspace(Some(name.clone()), root, window, cx);
                window.activate_window();
                format!("Created workspace '{name}'")
            }
            Command::Switch { name } => {
                let index = self.workspace_index(&name)?;
                self.switch_workspace(index, window, cx);
                window.activate_window();
                format!("Switched to workspace '{}'", self.spaces[index].name)
            }
            Command::Rename { name, new_name } => {
                let index = self.workspace_index(&name)?;
                self.check_workspace_name(&new_name, Some(index))?;
                self.rename_workspace(index, new_name.clone(), cx);
                format!("Renamed workspace '{name}' to '{new_name}'")
            }
            Command::SetRoot { name, root } => {
                let index = self.workspace_index(&name)?;
                let root = command_root(root)?;
                if index == self.current {
                    self.set_root(root.clone(), cx);
                } else {
                    self.spaces[index].root = root.clone();
                    self.schedule_save(cx);
                    cx.notify();
                }
                format!("Workspace '{name}' root: {}", root.display())
            }
            Command::Remove { name, force } => {
                if !force {
                    return Err(
                        "Removal closes tabs and stops agents; use --force to confirm".into(),
                    );
                }
                if self.spaces.len() < 2 {
                    return Err("Cannot remove the last workspace".into());
                }
                let index = self.workspace_index(&name)?;
                self.delete_workspace(index, window, cx);
                format!("Removed workspace '{name}' (files and conversations kept)")
            }
            Command::List => return protocol::select(self.workspace_infos(), false),
            Command::Current => return protocol::select(self.workspace_infos(), true),
        };
        // Acknowledge only after the mutation and its snapshot have been saved.
        // The existing debounce may save the same (or newer) state later.
        self.persist_snapshot(cx)
            .map_err(|error| format!("Change applied in Desktop, but saving failed: {error}"))?;
        Ok(Output::Message(message))
    }

    fn workspace_infos(&self) -> Vec<WorkspaceInfo> {
        self.spaces
            .iter()
            .enumerate()
            .map(|(index, space)| WorkspaceInfo {
                name: space.name.clone(),
                root: space.root.clone(),
                active: self.current == index,
                tabs: space.tabs.len(),
            })
            .collect()
    }

    fn workspace_index(&self, name: &str) -> Result<usize, String> {
        self.spaces
            .iter()
            .position(|space| space.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("Workspace '{name}' not found"))
    }

    fn check_workspace_name(&self, name: &str, except: Option<usize>) -> Result<(), String> {
        if !protocol::valid_name(name) {
            return Err(
                "Workspace name must be non-empty, trimmed and contain no control characters"
                    .into(),
            );
        }
        if self
            .spaces
            .iter()
            .enumerate()
            .any(|(index, space)| Some(index) != except && space.name.eq_ignore_ascii_case(name))
        {
            return Err(format!("Workspace '{name}' already exists"));
        }
        Ok(())
    }
}

fn command_root(root: PathBuf) -> Result<PathBuf, String> {
    if !root.is_absolute() || !root.is_dir() {
        return Err(format!(
            "Not an existing absolute directory: {}",
            root.display()
        ));
    }
    dunce::canonicalize(&root).map_err(|error| format!("Cannot open {}: {error}", root.display()))
}

#[cfg(test)]
mod tests {
    use super::{Command, Output, PaneKind, protocol};
    use gpui_kit::TestAppContext;

    #[cfg(unix)]
    #[gpui::test]
    fn floating_terminal_gsd_hands_focus_to_the_new_tab(cx: &mut TestAppContext) {
        use gpui_kit::Focusable as _;
        if super::super::view::tests::isolated_with_shell(
            "features::workspace::commands::tests::floating_terminal_gsd_hands_focus_to_the_new_tab",
            true,
        ) {
            return;
        }
        cx.executor().allow_parking();
        super::super::tab_panel::tests::with_workspace(cx, vec![], 0, |ws, window, cx| {
            let toggle = super::ToggleFloatingTerminal;
            ws.on_toggle_floating_terminal(&toggle, window, cx);
            let shell = ws.floating_terminal.as_ref().unwrap().view.clone();
            assert!(shell.read(cx).has_pty());
            let request = |root| Command::OpenTab {
                kind: protocol::TabKind::Terminal,
                root,
            };
            let root = std::env::current_dir().unwrap();
            let missing = root.join("missing");
            assert_eq!(
                ws.workspace_command(request(missing.clone()), window, cx)
                    .unwrap_err(),
                format!("Not an existing absolute directory: {}", missing.display())
            );
            assert!(ws.floating_terminal_visible() && shell.focus_handle(cx).is_focused(window));
            assert!(ws.spaces.is_empty());

            ws.workspace_command(request(root.clone()), window, cx)
                .unwrap();
            assert!(!ws.floating_terminal_visible(), "new tab is covered");
            assert!(
                ws.panes[&ws.focused_pane().unwrap()]
                    .item
                    .focus
                    .is_focused(window)
            );
            ws.on_toggle_floating_terminal(&toggle, window, cx);
            assert_eq!(ws.floating_terminal.as_ref().unwrap().view, shell);
            assert!(shell.read(cx).has_pty() && shell.focus_handle(cx).is_focused(window));

            // The tab can open but its snapshot can still fail to save.
            std::fs::create_dir(
                crate::shared::data_dir::app()
                    .unwrap()
                    .join("workspaces.json.tmp"),
            )
            .unwrap();
            assert!(
                ws.workspace_command(request(root), window, cx)
                    .unwrap_err()
                    .starts_with("Change applied in Desktop, but saving failed:")
            );
            assert!(ws.floating_terminal_visible() && shell.focus_handle(cx).is_focused(window));
        });
    }

    #[gpui::test]
    fn gsd_opens_one_tab_in_the_requested_workspace(cx: &mut TestAppContext) {
        if super::super::view::tests::isolated_with_shell(
            "features::workspace::commands::tests::gsd_opens_one_tab_in_the_requested_workspace",
            false,
        ) {
            return;
        }
        super::super::tab_panel::tests::with_workspace(cx, vec![], 0, |ws, window, cx| {
            cx.set_global(crate::features::session::InertTestBackend(
                Default::default(),
            ));
            ws.show_launch(None, None, window, cx);
            // Canonical like `gsd` sends it (Windows: long name, not RUNNER~1).
            let root = dunce::canonicalize(std::env::current_dir().unwrap()).unwrap();
            let other = root.join("other");
            std::fs::create_dir(&other).unwrap();
            for (folder, kind, expected, workspaces, tabs) in [
                (&root, protocol::TabKind::Terminal, PaneKind::Terminal, 1, 1),
                (&other, protocol::TabKind::Agent, PaneKind::Agent, 2, 1),
                (&root, protocol::TabKind::Agent, PaneKind::Agent, 2, 2),
                (
                    &other,
                    protocol::TabKind::Terminal,
                    PaneKind::Terminal,
                    2,
                    2,
                ),
            ] {
                ws.workspace_command(
                    Command::OpenTab {
                        root: folder.clone(),
                        kind,
                    },
                    window,
                    cx,
                )
                .unwrap();
                let Output::Workspaces(infos) =
                    ws.workspace_command(Command::List, window, cx).unwrap()
                else {
                    panic!("expected workspace list")
                };
                assert_eq!(infos.len(), workspaces);
                let current = infos.iter().find(|info| info.active).unwrap();
                assert_eq!((&current.root, current.tabs), (folder, tabs));
                assert_eq!(ws.panes[&ws.focused_pane().unwrap()].item.kind, expected);
                assert_eq!(&ws.active_cwd(cx), folder);
                assert!(ws.overlay.is_none());
            }
        });
    }
}
