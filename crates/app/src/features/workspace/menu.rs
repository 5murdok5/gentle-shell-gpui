//! Right-click context menus and inline workspace rename owned by the
//! workspace, so their open state can suppress tooltips and hide native web
//! views under them.

use super::tab_panel::{MultiTabMenu, TabMenu, keyed_menu_item};
use super::*;
use crate::shared::language;

/// A context menu built and positioned by the workspace. Kept here instead
/// of gpui-kit's `ContextMenu` so the workspace knows when any menu is open.
pub(super) struct OpenMenu {
    key: &'static str,
    menu: Entity<PopupMenu>,
    position: Point<Pixels>,
    focus_handle: FocusHandle,
    previous_focus: Option<FocusHandle>,
    _subscription: Subscription,
}

/// Where a workspace menu was opened from: the inline rename field draws in
/// that same place.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkspaceMenuSource {
    Chip,
    SidebarRow,
}

/// The inline rename field of a project group being renamed.
pub(super) struct GroupRename {
    pub name: String,
    pub input: Entity<InputState>,
    pub _subscription: Subscription,
}

/// The inline rename field of a workspace being renamed.
pub(super) struct WorkspaceRename {
    pub index: usize,
    pub source: WorkspaceMenuSource,
    project_group: bool,
    pub input: Entity<InputState>,
    pub _subscription: Subscription,
}

impl Workspace {
    /// Whether any workspace-owned popup (context menu or badge picker) is
    /// open. Tooltips on workspaces and tabs are gated on this being false.
    pub(super) fn popups_open(&self) -> bool {
        self.open_menu.is_some() || self.badge_picker.is_some()
    }

    pub(super) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.open_menu.take() {
            if Some(menu.focus_handle.clone()) == window.focused(cx) {
                if let Some(prev) = menu.previous_focus {
                    prev.focus(window, cx);
                } else {
                    self.focus_active(window, cx);
                }
            }
            crate::features::browser::popover_open(menu.key, false, window, cx);
            cx.notify();
        }
    }

    /// Close every owned popup (menu or badge picker).
    pub(super) fn close_popups(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(window, cx);
        self.close_badge_picker(window, cx);
    }

    pub(super) fn open_owned_menu<F>(
        &mut self,
        key: &'static str,
        position: Point<Pixels>,
        build: F,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) where
        F: FnOnce(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    {
        self.close_popups(window, cx);
        let previous_focus = window.focused(cx);
        let menu = PopupMenu::build(window, cx, build);
        menu.focus_handle(cx).focus(window, cx);
        let menu_for_dismiss = menu.clone();
        let subscription = cx.subscribe_in(
            &menu,
            window,
            move |this, _, _: &DismissEvent, window, cx| {
                if this
                    .open_menu
                    .as_ref()
                    .is_some_and(|m| m.menu == menu_for_dismiss)
                {
                    this.close_menu(window, cx);
                }
            },
        );
        crate::features::browser::popover_open(key, true, window, cx);
        let focus_handle = menu.focus_handle(cx);
        self.open_menu = Some(OpenMenu {
            key,
            menu,
            position,
            focus_handle,
            previous_focus,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// The plus in a workspace row opens a menu of ways to start a tab there
    /// (agent, terminal, or continuing its last session), independent of the
    /// row's selection and drag handlers.
    pub(super) fn open_workspace_add_menu(
        &mut self,
        index: usize,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.spaces.get(index) else {
            return;
        };
        let id = space.id;
        let name = space.name.clone();
        let weak = cx.entity().downgrade();
        self.open_owned_menu(
            "workspace-add-menu",
            position,
            move |menu, window, cx| {
                let mut menu = menu.min_w(rems(160. / 16.).to_pixels(window.rem_size()));
                for (kind, key) in [
                    (PaneKind::Agent, "workspace.menu.new_agent"),
                    (PaneKind::Terminal, "workspace.menu.new_terminal"),
                ] {
                    let weak = weak.clone();
                    let name = name.clone();
                    menu = menu.item(
                        PopupMenuItem::new(language::text(cx, key))
                            .icon(Icon::new(kind.icon()))
                            .on_click(move |_, window, cx| {
                                let name = name.clone();
                                let _ = weak.update(cx, |this, cx| {
                                    this.close_menu(window, cx);
                                    // Leave the popup's event dispatch before
                                    // constructing the session and its backend.
                                    cx.spawn_in(window, async move |this, cx| {
                                        let _ = this.update_in(cx, |this, window, cx| {
                                            if let Some(index) = this
                                                .spaces
                                                .iter()
                                                .position(|space| space.name == name)
                                            {
                                                this.open_workspace_tab(index, kind, window, cx);
                                            }
                                        });
                                    })
                                    .detach();
                                });
                            }),
                    );
                }
                let continue_weak = weak.clone();
                menu = menu.item(
                    PopupMenuItem::new(language::text(cx, "workspace.menu.continue_last_session"))
                        .icon(Icon::new(IconName::RotateCcwClock))
                        .on_click(move |_, window, cx| {
                            let _ = continue_weak.update(cx, |this, cx| {
                                this.close_menu(window, cx);
                                cx.spawn_in(window, async move |this, cx| {
                                    let _ = this.update_in(cx, |this, window, cx| {
                                        if let Some(index) =
                                            this.spaces.iter().position(|space| space.id == id)
                                        {
                                            this.continue_last_session_in(index, window, cx);
                                        }
                                    });
                                })
                                .detach();
                            });
                        }),
                );
                menu
            },
            window,
            cx,
        );
    }

    /// Right-click on a workspace chip, header or row opens this menu.
    pub(super) fn open_workspace_menu(
        &mut self,
        index: usize,
        source: WorkspaceMenuSource,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let can_delete = self.spaces.len() >= 2;
        let weak = cx.entity().downgrade();
        self.open_owned_menu(
            "workspace-menu",
            position,
            move |menu, window, cx| {
                Self::build_workspace_menu(menu, weak, index, source, can_delete, window, cx)
            },
            window,
            cx,
        );
    }

    fn build_workspace_menu(
        menu: PopupMenu,
        weak: WeakEntity<Self>,
        index: usize,
        source: WorkspaceMenuSource,
        can_delete: bool,
        window: &Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let rename = weak.clone();
        let group = weak.clone();
        let badge = weak.clone();
        let agent = weak.clone();
        let terminal = weak.clone();
        let canvas = weak.clone();
        let tower = weak.clone();
        let new_space = weak.clone();
        let delete = weak;
        let menu = menu
            .min_w(rems(220. / 16.).to_pixels(window.rem_size()))
            .item(
                PopupMenuItem::new(language::text(cx, "workspace.menu.rename"))
                    .icon(Icon::new(IconName::Pencil))
                    .on_click(move |_, window, cx| {
                        let _ = rename.update(cx, |this, cx| {
                            this.start_workspace_rename(index, source, window, cx)
                        });
                    }),
            );
        let menu = if source == WorkspaceMenuSource::SidebarRow {
            menu.item(
                PopupMenuItem::new(language::text(cx, "workspace.menu.project_group"))
                    .icon(Icon::new(IconName::FolderPlus))
                    .on_click(move |_, window, cx| {
                        let _ = group.update(cx, |this, cx| {
                            this.start_workspace_edit(index, source, true, window, cx);
                        });
                    }),
            )
        } else {
            menu
        };
        menu.item(
            PopupMenuItem::new(language::text(cx, "workspace.menu.badge"))
                .icon(Icon::new(IconName::Palette))
                .on_click(move |_, window, cx| {
                    let _ = badge.update(cx, |this, cx| {
                        // Open the picker where the menu was.
                        if let Some(position) = this.open_menu.as_ref().map(|m| m.position) {
                            this.open_badge_picker(
                                super::badge::BadgeTarget::Workspace(index),
                                position,
                                window,
                                cx,
                            )
                        }
                    });
                }),
        )
        .separator()
        .item(
            PopupMenuItem::new(language::text(cx, "workspace.menu.new_agent_tab"))
                .icon(Icon::new(IconName::Bot))
                .on_click(move |_, window, cx| {
                    let _ = agent.update(cx, |this, cx| {
                        this.switch_workspace(index, window, cx);
                        let Some(root) = this.space().map(|s| s.root.clone()) else {
                            return;
                        };
                        this.open_tab(PaneKind::Agent, root, None, None, window, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new(language::text(cx, "workspace.menu.new_terminal_tab"))
                .icon(Icon::new(IconName::SquareTerminal))
                .on_click(move |_, window, cx| {
                    let _ = terminal.update(cx, |this, cx| {
                        this.switch_workspace(index, window, cx);
                        let Some(root) = this.space().map(|s| s.root.clone()) else {
                            return;
                        };
                        this.open_tab(PaneKind::Terminal, root, None, None, window, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new(language::text(cx, "workspace.menu.new_canvas_tab"))
                .icon(Icon::new(IconName::PenTool))
                .on_click(move |_, window, cx| {
                    let _ = canvas.update(cx, |this, cx| {
                        this.switch_workspace(index, window, cx);
                        let Some(root) = this.space().map(|s| s.root.clone()) else {
                            return;
                        };
                        this.open_tab(PaneKind::Canvas, root, None, None, window, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new(language::text(cx, "workspace.menu.new_tower_tab"))
                .icon(Icon::new(IconName::Building2))
                .on_click(move |_, window, cx| {
                    let _ = tower.update(cx, |this, cx| {
                        // Gentle Tower is one tab per window: an open one
                        // is revealed wherever it is; only a new one opens
                        // in this workspace.
                        let open = this.panes.values().any(|p| p.item.kind == PaneKind::Tower);
                        if !open {
                            this.switch_workspace(index, window, cx);
                        }
                        this.open_tower(window, cx);
                    });
                }),
        )
        .separator()
        .item(
            PopupMenuItem::new(language::text(cx, "workspace.menu.new_workspace"))
                .icon(Icon::new(IconName::FolderPlus))
                .on_click(move |_, window, cx| {
                    let _ =
                        new_space.update(cx, |this, cx| this.open_workspace_switcher(window, cx));
                }),
        )
        .separator()
        .item(
            PopupMenuItem::new(language::text(cx, "workspace.menu.delete"))
                .icon(Icon::new(IconName::Trash))
                .disabled(!can_delete)
                .on_click(move |_, window, cx| {
                    let _ = delete.update(cx, |this, cx| {
                        this.confirm_delete_workspace(index, window, cx)
                    });
                }),
        )
    }

    /// Right-click on a tab: on one of a 2+ selection, Pin/Unpin and Close
    /// for the whole selection; otherwise the tab's own menu (vertical tabs
    /// keep Move up/down, horizontal ones are compact).
    pub(super) fn open_tab_menu(
        &mut self,
        tab: TabMenu,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        let ids = self.selected_tab_ids(tab.space);
        if ids.len() >= 2 && ids.contains(&tab.id) {
            let selection = MultiTabMenu {
                space: tab.space,
                any_unpinned: self.spaces[tab.space]
                    .tabs
                    .iter()
                    .any(|t| !t.pinned && ids.contains(&t.id)),
                count: ids.len(),
                ids,
            };
            self.open_owned_menu(
                "tab-menu",
                position,
                move |menu, _, cx| Self::multi_tab_actions_menu(menu, weak, selection, cx),
                window,
                cx,
            );
        } else {
            self.open_owned_menu(
                "tab-menu",
                position,
                move |menu, _, cx| Self::tab_actions_menu(menu, weak, tab, cx),
                window,
                cx,
            );
        }
    }

    /// Primary workspace menu stays available in either placement. It lists
    /// the workspaces used most recently (the shown one always), in the
    /// window's order; Search workspaces… reaches the rest. Then the machines
    /// this computer reaches, each with its sessions and, when connected, a
    /// new one: what the sidebar's Machines holds, for horizontal tabs. One
    /// item is checked: the selection the shortcuts act on.
    pub(super) fn open_workspace_selector(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = cx.entity().downgrade();
        let layout = self.tab_layout;
        let current = self.current;
        let compact = self.sidebar_compact;
        let last_active: Vec<u64> = self.spaces.iter().map(|s| s.last_active).collect();
        let names: Vec<_> = gentle_core::workspaces::chip_workspaces(
            &last_active,
            current,
            gentle_core::workspaces::CHIP_WORKSPACES,
        )
        .into_iter()
        .map(|index| (index, self.spaces[index].name.clone()))
        .collect();
        let selected = self.selected_machine.clone();
        let shown = self.focused_pane().and_then(|pane| {
            let at = self
                .panes
                .get(&pane)?
                .session
                .as_ref()?
                .read(cx)
                .remote_session()?;
            Some((at.machine.clone(), at.session.clone()))
        });
        let machines: Vec<_> = crate::features::remote::get(cx)
            .map(|state| {
                state
                    .machines()
                    .iter()
                    // This machine's sessions are the workspaces' tabs.
                    .filter(|m| gentle_core::remote_machines::in_machines(&m.saved))
                    .map(|m| {
                        let sessions: Vec<_> = m
                            .sessions
                            .iter()
                            .map(|info| {
                                let at = crate::features::remote::SessionRef {
                                    machine: m.saved.fingerprint.clone(),
                                    machine_name: m.saved.name.clone(),
                                    session: info.id.clone(),
                                    title: info.title.clone(),
                                };
                                // Its title, and what it does unless idle.
                                let label = match m.status(info) {
                                    Some(status)
                                        if status.tone
                                            != gentle_core::remote_machines::Tone::Quiet
                                            || m.last_seen.is_some() =>
                                    {
                                        format!("{} · {}", info.title, status.short)
                                    }
                                    _ => info.title.clone(),
                                };
                                (at, label)
                            })
                            .collect();
                        (
                            m.saved.fingerprint.clone(),
                            m.saved.name.clone(),
                            m.state == crate::features::remote::MachineState::Connected,
                            m.bots.supported,
                            sessions,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.open_owned_menu(
            "workspace-selector",
            position,
            move |mut menu, _, cx| {
                for (index, name) in names {
                    let weak = workspace.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name)
                            .checked(index == current && selected.is_none())
                            .on_click(move |_, window, cx| {
                                let _ = weak
                                    .update(cx, |ws, cx| ws.switch_workspace(index, window, cx));
                            }),
                    );
                }
                let weak = workspace.clone();
                menu = menu.item(
                    keyed_menu_item(
                        language::text(cx, "workspace.selector.search"),
                        &OpenWorkspaces,
                    )
                    .on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |ws, cx| ws.open_workspace_switcher(window, cx));
                    }),
                );
                menu = menu.item(Self::bots_menu_item(
                    language::text(cx, "bots.title"),
                    gentle_core::remote_machines::THIS_MACHINE.to_owned(),
                    workspace.clone(),
                ));
                if !machines.is_empty() {
                    menu = menu
                        .separator()
                        .label(language::text(cx, "workspace.machines.section"));
                }
                for (fingerprint, name, connected, bots, sessions) in machines {
                    let weak = workspace.clone();
                    let machine = fingerprint.clone();
                    let on_machine = selected.as_deref() == Some(fingerprint.as_str())
                        && shown.as_ref().is_none_or(|(m, _)| *m != fingerprint);
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .icon(Icon::new(IconName::Server))
                            .checked(on_machine)
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |ws, cx| {
                                    ws.selected_machine = Some(machine.clone());
                                    cx.notify();
                                });
                            }),
                    );
                    for (at, label) in sessions {
                        let weak = workspace.clone();
                        let checked = shown.as_ref().is_some_and(|(m, s)| {
                            *m == at.machine
                                && *s == at.session
                                && selected.as_deref() == Some(m.as_str())
                        });
                        menu = menu.item(
                            PopupMenuItem::new(label)
                                .icon(Icon::new(IconName::MessageSquare))
                                .checked(checked)
                                .on_click(move |_, window, cx| {
                                    let _ = weak.update(cx, |ws, cx| {
                                        ws.on_open_remote_session(
                                            &crate::features::remote::OpenSession(at.clone()),
                                            window,
                                            cx,
                                        )
                                    });
                                }),
                        );
                    }
                    if bots {
                        menu = menu.item(Self::bots_menu_item(
                            language::text(cx, "bots.on_machine").replace("{}", &name),
                            fingerprint.clone(),
                            workspace.clone(),
                        ));
                    }
                    if connected {
                        let weak = workspace.clone();
                        menu = menu.item(
                            PopupMenuItem::new(
                                language::text(cx, "workspace.machines.new_session_on")
                                    .replace("{}", &name),
                            )
                            .icon(Icon::new(IconName::Plus))
                            .on_click(move |_, window, cx| {
                                let _ = weak.update(cx, |ws, cx| {
                                    ws.open_remote_explorer(fingerprint.clone(), None, window, cx)
                                });
                            }),
                        );
                    }
                }
                Self::tab_placement_menu(menu.separator(), layout, compact, workspace, cx)
            },
            window,
            cx,
        );
    }

    fn bots_menu_item(label: String, target: String, workspace: WeakEntity<Self>) -> PopupMenuItem {
        PopupMenuItem::new(label)
            .icon(Icon::new(IconName::Bot))
            .on_click(move |_, window, cx| {
                let _ = workspace.update(cx, |ws, cx| ws.reveal_bots(target.clone(), window, cx));
            })
    }

    /// Right-click on empty space of the tab area opens this menu.
    pub(super) fn open_empty_area_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        let layout = self.tab_layout;
        let compact = self.sidebar_compact;
        self.open_owned_menu(
            "workspace-empty-area",
            position,
            move |menu, _, cx| Self::empty_area_menu(menu, weak, layout, compact, cx),
            window,
            cx,
        );
    }

    /// Open the inline name field for workspace `index` in the place the menu
    /// was opened.
    pub(super) fn start_workspace_rename(
        &mut self,
        index: usize,
        source: WorkspaceMenuSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_workspace_edit(index, source, false, window, cx);
    }

    fn start_workspace_edit(
        &mut self,
        index: usize,
        source: WorkspaceMenuSource,
        project_group: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.spaces.get(index) else {
            return;
        };
        let name = if project_group {
            space.project_group.clone().unwrap_or_default()
        } else {
            space.name.clone()
        };
        self.finish_workspace_rename(false, window, cx);
        let len = name.len();
        let input = cx.new(|cx| {
            let input = InputState::new(window, cx).default_value(name);
            if project_group {
                input.placeholder(language::text(
                    cx,
                    "workspace.menu.project_group_placeholder",
                ))
            } else {
                input
            }
        });
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    this.finish_workspace_rename(true, window, cx)
                }
                _ => {}
            },
        );
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.set_selected_range(0..len, cx);
        });
        self.workspace_rename = Some(WorkspaceRename {
            index,
            source,
            project_group,
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(super) fn cancel_workspace_rename(
        &mut self,
        _: &Escape,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_workspace_rename(false, window, cx);
    }

    /// Close the workspace rename field; with `commit`, a non-empty name is
    /// applied via `rename_workspace` (which keeps it unique).
    pub(super) fn finish_workspace_rename(
        &mut self,
        commit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rename) = self.workspace_rename.take() else {
            return;
        };
        let focused = rename.input.focus_handle(cx).is_focused(window);
        let name = rename.input.read(cx).value().trim().to_string();
        cx.notify();
        if focused {
            self.focus_active(window, cx);
        }
        if !commit {
            return;
        }
        if rename.project_group {
            let Some(space) = self.spaces.get_mut(rename.index) else {
                return;
            };
            if name.is_empty() {
                if space.project_group.take().is_some() {
                    self.schedule_save(cx);
                }
            } else if space.project_group.as_ref() != Some(&name) {
                // Committing an unchanged field shouldn't reveal a folded group.
                self.assign_workspace_to_group(rename.index, &name, cx);
            }
        } else if !name.is_empty() {
            self.rename_workspace(rename.index, name, cx);
        }
    }

    /// Cancel the workspace or group rename without moving focus (used when the UI
    /// context that held the field is going away, e.g. layout toggle).
    pub(super) fn cancel_workspace_rename_state(&mut self, cx: &mut Context<Self>) {
        let group = self.group_rename.take().is_some();
        if self.workspace_rename.take().is_some() || group {
            cx.notify();
        }
    }

    /// Whether workspace `index` is being renamed from `source`.
    pub(super) fn renaming_workspace(&self, index: usize, source: WorkspaceMenuSource) -> bool {
        self.workspace_rename
            .as_ref()
            .is_some_and(|r| r.index == index && r.source == source)
    }

    /// Render the owned context menu, if any, deferred and anchored like the
    /// badge picker.
    pub(super) fn render_context_menu(&self, _cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.open_menu.as_ref()?;
        Some(
            deferred(
                anchored()
                    .position(menu.position)
                    .snap_to_window_with_margin(px(8.))
                    .child(menu.menu.clone()),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// The inline rename field shown in place of a workspace name.
    pub(super) fn workspace_rename_input(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(rename) = self.workspace_rename.as_ref() else {
            return div().into_any_element();
        };
        div()
            .flex_1()
            .min_w_0()
            .h(rems(20. / 16.))
            .px_1()
            .rounded_md()
            .bg(ui::well())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // The field's own Cut/Copy/Paste menu is the only one.
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_action(cx.listener(Self::cancel_workspace_rename))
            .child(Input::new(&rename.input).appearance(false).xsmall())
            .into_any_element()
    }
}

/// Project groups: their menu, inline rename, membership changes and the
/// `+` that opens a workspace straight into one.
impl Workspace {
    /// Whether any workspace belongs to project group `name`.
    pub(super) fn project_group_exists(&self, name: &str) -> bool {
        self.spaces
            .iter()
            .any(|space| space.project_group.as_deref() == Some(name))
    }

    /// Right-click on a group header, or its menu button, opens this menu.
    pub(super) fn open_project_menu(
        &mut self,
        name: String,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        self.open_owned_menu(
            "project-menu",
            position,
            move |menu, window, cx| {
                let (rename, badge, add, ungroup) =
                    (weak.clone(), weak.clone(), weak.clone(), weak.clone());
                let (n1, n2, n3, n4) = (name.clone(), name.clone(), name.clone(), name.clone());
                menu.min_w(rems(220. / 16.).to_pixels(window.rem_size()))
                    .item(
                        PopupMenuItem::new(language::text(cx, "workspace.group.rename"))
                            .icon(Icon::new(IconName::Pencil))
                            .on_click(move |_, window, cx| {
                                let name = n1.clone();
                                let _ = rename.update(cx, |this, cx| {
                                    this.start_group_rename(name, window, cx)
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new(language::text(cx, "workspace.group.badge"))
                            .icon(Icon::new(IconName::Palette))
                            .on_click(move |_, window, cx| {
                                let name = n2.clone();
                                let _ = badge.update(cx, |this, cx| {
                                    if let Some(position) =
                                        this.open_menu.as_ref().map(|m| m.position)
                                    {
                                        this.open_badge_picker(
                                            super::badge::BadgeTarget::Group(name),
                                            position,
                                            window,
                                            cx,
                                        )
                                    }
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new(language::text(cx, "workspace.group.new_workspace"))
                            .icon(Icon::new(IconName::FolderPlus))
                            .on_click(move |_, window, cx| {
                                let name = n3.clone();
                                let _ = add.update(cx, |this, cx| {
                                    this.close_menu(window, cx);
                                    this.add_workspace_to_group(name, window, cx)
                                });
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(language::text(cx, "workspace.group.ungroup"))
                            .icon(Icon::new(IconName::FolderOpen))
                            .on_click(move |_, window, cx| {
                                let name = n4.clone();
                                let _ = ungroup.update(cx, |this, cx| {
                                    this.close_menu(window, cx);
                                    this.ungroup_project(&name, cx)
                                });
                            }),
                    )
            },
            window,
            cx,
        );
    }

    /// Put workspace `index` in project group `name` and show the group.
    pub(super) fn assign_workspace_to_group(
        &mut self,
        index: usize,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.spaces.get_mut(index) else {
            return;
        };
        let joining = space.project_group.as_deref() != Some(name);
        if joining {
            space.project_group = Some(name.to_string());
        }
        let folded = self.collapsed_project_groups.len();
        self.collapsed_project_groups.retain(|entry| entry != name);
        if !joining && self.collapsed_project_groups.len() == folded {
            return;
        }
        self.schedule_save(cx);
        cx.notify();
    }

    /// A workspace dropped on another's row takes that row's place and its
    /// project group (or none): it lands where it was dropped, inside or
    /// outside a group.
    pub(super) fn drop_workspace_on_row(
        &mut self,
        from: usize,
        to: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if from == to || from >= self.spaces.len() {
            return;
        }
        let Some(group) = self.spaces.get(to).map(|space| space.project_group.clone()) else {
            return;
        };
        let drawn = self.workspace_sidebar_order();
        let (Some(from_at), Some(to_at)) = (
            drawn.iter().position(|&index| index == from),
            drawn.iter().position(|&index| index == to),
        ) else {
            return;
        };
        // Leaving a project puts the workspace before the loose row. Removing
        // the source first shifts that row up one place on a downward drag.
        let leaving = self.spaces[from].project_group.is_some() && group.is_none();
        let target = if leaving && from_at < to_at {
            to_at - 1
        } else {
            to_at
        };
        self.spaces[from].project_group = group;
        let order = gentle_core::workspaces::reorder_drawn(&drawn, from_at, target);
        self.apply_workspace_order(&order, window, cx);
    }

    /// The Workspaces heading is above every group, even with no loose rows.
    pub(super) fn drop_workspace_on_section(
        &mut self,
        from: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let drawn = self.workspace_sidebar_order();
        let Some(from_at) = drawn.iter().position(|&index| index == from) else {
            return;
        };
        if self.spaces[from].project_group.take().is_none() {
            return;
        }
        // Even the first row needs its membership change saved.
        let order = gentle_core::workspaces::reorder_drawn(&drawn, from_at, 0);
        self.apply_workspace_order(&order, window, cx);
    }

    /// A workspace dropped on a group's header joins it as its last member,
    /// so the header stays where it was. A member dropped on its own header
    /// moves to the end of the group; the member already last stays put.
    pub(super) fn drop_workspace_on_group(
        &mut self,
        from: usize,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.spaces.get(from) else {
            return;
        };
        let already_member = space.project_group.as_deref() == Some(name);
        let drawn = self.workspace_sidebar_order();
        let last = drawn
            .iter()
            .rposition(|&index| self.spaces[index].project_group.as_deref() == Some(name));
        let from_at = drawn.iter().position(|&index| index == from);
        if already_member {
            // A member dropped on its own header reorders to the end; the last
            // member is already there, so it stays put (a no-op keeps it from
            // moving past the group boundary).
            let (Some(last), Some(from_at)) = (last, from_at) else {
                return;
            };
            if from_at == last {
                return;
            }
            let order = gentle_core::workspaces::reorder_drawn(&drawn, from_at, last);
            self.apply_workspace_order(&order, window, cx);
            return;
        }
        self.assign_workspace_to_group(from, name, cx);
        if let (Some(last), Some(from_at)) = (last, from_at) {
            let to = if from_at < last { last } else { last + 1 };
            let order = gentle_core::workspaces::reorder_drawn(&drawn, from_at, to);
            self.apply_workspace_order(&order, window, cx);
        }
    }

    /// Every member of group `name` goes back to the plain list; nothing
    /// else about the workspaces changes.
    pub(super) fn ungroup_project(&mut self, name: &str, cx: &mut Context<Self>) {
        gentle_core::workspaces::ungroup_project(
            self.spaces.iter_mut().map(|space| &mut space.project_group),
            &mut self.collapsed_project_groups,
            name,
        );
        self.project_group_styles.retain(|style| style.name != name);
        self.schedule_save(cx);
        cx.notify();
    }

    /// Pick a folder; it opens as a workspace in group `name` (an existing
    /// workspace on that folder joins the group instead).
    pub(super) fn add_workspace_to_group(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(language::text(cx, "workspace.open_folder").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.pop() else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                this.show_folder(path, window, cx);
                this.assign_workspace_to_group(this.current, &name, cx);
            });
        })
        .detach();
    }

    fn start_group_rename(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(window, cx);
        self.finish_group_rename(false, window, cx);
        let len = name.len();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name.clone()));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    this.finish_group_rename(true, window, cx)
                }
                _ => {}
            },
        );
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.set_selected_range(0..len, cx);
        });
        self.group_rename = Some(GroupRename {
            name,
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn cancel_group_rename(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_group_rename(false, window, cx);
    }

    /// Close the group rename field; with `commit`, a new non-empty name
    /// renames the group (a name in use merges both groups).
    fn finish_group_rename(&mut self, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rename) = self.group_rename.take() else {
            return;
        };
        let focused = rename.input.focus_handle(cx).is_focused(window);
        let to = rename.input.read(cx).value().trim().to_string();
        cx.notify();
        if focused {
            self.focus_active(window, cx);
        }
        if !commit {
            return;
        }
        let merging = self.project_group_exists(&to);
        if gentle_core::workspaces::rename_project_group(
            self.spaces.iter_mut().map(|space| &mut space.project_group),
            &mut self.collapsed_project_groups,
            &rename.name,
            &to,
        ) {
            if merging {
                self.project_group_styles.retain(|s| s.name != rename.name);
            } else if let Some(style) = self
                .project_group_styles
                .iter_mut()
                .find(|s| s.name == rename.name)
            {
                style.name = to;
            }
            self.schedule_save(cx);
        }
    }

    /// Whether project group `name` is being renamed.
    pub(super) fn renaming_group(&self, name: &str) -> bool {
        self.group_rename.as_ref().is_some_and(|r| r.name == name)
    }

    /// The inline field shown in place of a group's name while renaming.
    pub(super) fn group_rename_input(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(rename) = self.group_rename.as_ref() else {
            return div().into_any_element();
        };
        div()
            .flex_1()
            .min_w_0()
            .h(rems(20. / 16.))
            .px_1()
            .rounded_md()
            .bg(ui::well())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_action(cx.listener(Self::cancel_group_rename))
            .child(Input::new(&rename.input).appearance(false).xsmall())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::view::tests::workspace_window;
    use super::*;
    use crate::features::workspaces::{BadgeColor, ProjectGroupStyle};
    // `super::*` brings gpui's `test` too.
    use core::prelude::v1::test;
    use gpui_kit::TestAppContext;

    #[::gpui::test]
    fn group_plus_reopens_an_existing_member_and_reveals_only_its_group(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        let folder = cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                // The fixture starts with both workspaces rooted at the temp directory.
                ws.spaces[0].root = std::env::temp_dir().join("other-workspace");
                ws.spaces[0].project_group = Some("Keep".into());
                ws.spaces[1].project_group = Some("Open".into());
                ws.collapsed_project_groups = vec!["Open".into(), "Keep".into()];
                ws.add_workspace_to_group("Open".into(), window, cx);
                ws.spaces[1].root.clone()
            })
        });
        cx.simulate_path_prompt_response(|_| Some(vec![folder]));
        cx.run_until_parked();
        ws.read_with(&cx, |ws, cx| {
            assert_eq!(ws.current, 1);
            assert_eq!(ws.spaces.len(), 2);
            assert_eq!(ws.collapsed_project_groups, ["Keep"]);
            let state = ws.snapshot(cx);
            assert_eq!(state.workspaces.len(), 2);
            assert_eq!(state.workspaces[state.current].name, "B");
            assert_eq!(state.workspaces[1].project_group.as_deref(), Some("Open"));
            assert_eq!(state.collapsed_project_groups, ["Keep"]);
        });
    }

    #[::gpui::test]
    fn revealing_a_member_schedules_a_save_only_when_folded(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        ws.update(&mut cx, |ws, cx| {
            ws.spaces[0].project_group = Some("P".into());
            ws.collapsed_project_groups = vec!["P".into()];
            // Isolate the group change from the save scheduled by switching workspaces.
            let inert = ws.save_task.take();
            ws.assign_workspace_to_group(0, "P", cx);
            assert!(ws.save_task.take().is_some());
            ws.assign_workspace_to_group(0, "P", cx);
            assert!(ws.save_task.is_none());
            ws.save_task = inert;
        });
    }

    #[::gpui::test]
    fn committing_an_unchanged_project_field_keeps_the_group_folded(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                ws.spaces[0].project_group = Some("P".into());
                ws.start_workspace_edit(0, WorkspaceMenuSource::SidebarRow, true, window, cx);
                ws.collapsed_project_groups = vec!["P".into()];
                ws.finish_workspace_rename(true, window, cx);
                assert_eq!(ws.collapsed_project_groups, ["P"]);
            });
        });
    }

    #[::gpui::test]
    fn empty_project_group_forgets_its_fold(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                ws.spaces[0].project_group = Some("Keep".into());
                ws.spaces[1].project_group = Some("Gone".into());
                ws.collapsed_project_groups = vec!["Keep".into(), "Gone".into()];
                ws.delete_workspace(1, window, cx);
                assert_eq!(ws.collapsed_project_groups, ["Keep"]);
                // Reusing the name must not make the new group start folded.
                ws.spaces[0].project_group = Some("Gone".into());
                assert!(ws.snapshot(cx).collapsed_project_groups.is_empty());
            });
        });
    }

    /// A group whose last member left keeps no style: another group renamed
    /// to its name shows its own style, once.
    #[::gpui::test]
    fn a_group_renamed_to_a_vacated_name_keeps_its_own_style(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        let style = |name: &str, color| ProjectGroupStyle {
            name: name.into(),
            badge: Badge {
                icon: None,
                color: Some(color),
            },
            logo: None,
        };
        ws.update(&mut cx, |ws, cx| {
            ws.spaces[0].project_group = Some("X".into());
            ws.spaces[1].project_group = Some("Y".into());
            ws.project_group_styles =
                vec![style("X", BadgeColor::Danger), style("Y", BadgeColor::Teal)];
            // X's only member leaves, as clearing Project group… does.
            ws.spaces[0].project_group = None;
            ws.schedule_save(cx);
        });
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                ws.start_group_rename("Y".into(), window, cx);
                let input = ws.group_rename.as_ref().unwrap().input.clone();
                input.update(cx, |input, cx| input.set_value("X", window, cx));
                ws.finish_group_rename(true, window, cx);
            })
        });
        ws.read_with(&cx, |ws, _| {
            assert_eq!(
                ws.project_group_style("X").and_then(|s| s.badge.color),
                Some(BadgeColor::Teal)
            );
            let named_x = ws.project_group_styles.iter().filter(|s| s.name == "X");
            assert_eq!(named_x.count(), 1);
        });
    }

    /// Saved order [w1(P), w2, w3(P), w4], drawn as P{w1, w3}, w2, w4.
    fn grouped_four(ws: &mut Workspace) {
        let names = ["w1", "w2", "w3", "w4"];
        ws.spaces = names
            .iter()
            .map(|name| Space::new((*name).into(), std::env::temp_dir()))
            .collect();
        ws.spaces[0].project_group = Some("P".into());
        ws.spaces[2].project_group = Some("P".into());
        ws.current = 0;
    }

    /// Names in saved order, each with its group, and the saved order must
    /// equal the order the sidebar draws.
    fn saved(ws: &Workspace) -> Vec<(String, Option<String>)> {
        assert_eq!(
            ws.workspace_sidebar_order(),
            (0..ws.spaces.len()).collect::<Vec<_>>(),
            "saved order differs from the drawn one"
        );
        ws.spaces
            .iter()
            .map(|s| (s.name.clone(), s.project_group.clone()))
            .collect()
    }

    fn entry(name: &str, group: Option<&str>) -> (String, Option<String>) {
        (name.into(), group.map(Into::into))
    }

    /// Dragging a row up onto another takes its place, as it does without
    /// groups: w2 lands above w3, inside P.
    #[::gpui::test]
    fn dropping_up_on_a_row_lands_above_it(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        ws.update(&mut cx, |ws, _| grouped_four(ws));
        cx.update(|window, cx| ws.update(cx, |ws, cx| ws.drop_workspace_on_row(1, 2, window, cx)));
        ws.read_with(&cx, |ws, _| {
            assert_eq!(
                saved(ws),
                [
                    entry("w1", Some("P")),
                    entry("w2", Some("P")),
                    entry("w3", Some("P")),
                    entry("w4", None)
                ]
            );
        });
    }

    /// Leaving P for a loose row places w3 immediately before w2.
    #[::gpui::test]
    fn dropping_down_out_of_a_project_lands_above_the_loose_row(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        ws.update(&mut cx, |ws, _| grouped_four(ws));
        cx.update(|window, cx| ws.update(cx, |ws, cx| ws.drop_workspace_on_row(2, 1, window, cx)));
        ws.read_with(&cx, |ws, _| {
            assert_eq!(
                saved(ws),
                [
                    entry("w1", Some("P")),
                    entry("w3", None),
                    entry("w2", None),
                    entry("w4", None)
                ]
            );
        });
    }

    #[::gpui::test]
    fn dropping_down_within_a_project_lands_below_the_target(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        ws.update(&mut cx, |ws, _| grouped_four(ws));
        cx.update(|window, cx| ws.update(cx, |ws, cx| ws.drop_workspace_on_row(0, 2, window, cx)));
        ws.read_with(&cx, |ws, _| {
            assert_eq!(
                saved(ws),
                [
                    entry("w3", Some("P")),
                    entry("w1", Some("P")),
                    entry("w2", None),
                    entry("w4", None)
                ]
            );
            assert_eq!(ws.current, 1);
        });
    }

    #[::gpui::test]
    fn dropping_on_workspaces_leaves_a_group_when_all_are_grouped(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                grouped_four(ws);
                ws.spaces[1].project_group = Some("Q".into());
                ws.spaces[3].project_group = Some("Q".into());
                ws.collapsed_project_groups = vec!["P".into()];
                ws.current = 1;
                ws.drop_workspace_on_section(3, window, cx);
            });
        });
        ws.read_with(&cx, |ws, cx| {
            assert_eq!(
                saved(ws),
                [
                    entry("w4", None),
                    entry("w1", Some("P")),
                    entry("w3", Some("P")),
                    entry("w2", Some("Q"))
                ]
            );
            let state = ws.snapshot(cx);
            assert_eq!(state.workspaces[state.current].name, "w2");
            assert_eq!(state.collapsed_project_groups, ["P"]);
            assert_eq!(state.workspaces[0].name, "w4");
            assert_eq!(state.workspaces[0].project_group, None);
        });
    }

    #[::gpui::test]
    fn dropping_the_first_member_on_workspaces_saves_even_without_moving(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                ws.spaces[0].project_group = Some("P".into());
                ws.spaces[1].project_group = Some("P".into());
                // Temporarily remove the harness's inert save task, then cancel
                // the scheduled write before returning to the executor.
                let inert = ws.save_task.take();
                ws.drop_workspace_on_section(0, window, cx);
                assert!(ws.save_task.is_some());
                ws.save_task = inert;
                let state = ws.snapshot(cx);
                assert_eq!(state.current, 0);
                assert_eq!(state.workspaces[0].name, "A");
                assert_eq!(state.workspaces[0].project_group, None);
                assert_eq!(state.workspaces[1].project_group.as_deref(), Some("P"));
            });
        });
    }

    /// A drop on a group header appends to the group as drawn.
    #[::gpui::test]
    fn dropping_on_a_group_joins_it_as_its_last_member(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        ws.update(&mut cx, |ws, _| grouped_four(ws));
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| ws.drop_workspace_on_group(3, "P", window, cx))
        });
        ws.read_with(&cx, |ws, _| {
            assert_eq!(
                saved(ws),
                [
                    entry("w1", Some("P")),
                    entry("w3", Some("P")),
                    entry("w4", Some("P")),
                    entry("w2", None)
                ]
            );
        });
        // Draw w2 above the entire group: w2, P{w1, w3}, w4.
        ws.update(&mut cx, |ws, _| {
            grouped_four(ws);
            ws.spaces.swap(0, 1);
        });
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| ws.drop_workspace_on_group(0, "P", window, cx))
        });
        ws.read_with(&cx, |ws, _| {
            assert_eq!(
                saved(ws),
                [
                    entry("w1", Some("P")),
                    entry("w3", Some("P")),
                    entry("w2", Some("P")),
                    entry("w4", None)
                ]
            );
        });
    }

    /// Dropping a member on its own group header moves it to the end of the
    /// group; the member already last stays put.
    #[::gpui::test]
    fn dropping_a_member_on_its_group_moves_it_to_the_end(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        // Non-last member w1 (index 0) moves behind w3, the current last member.
        ws.update(&mut cx, |ws, _| grouped_four(ws));
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| ws.drop_workspace_on_group(0, "P", window, cx))
        });
        ws.read_with(&cx, |ws, _| {
            assert_eq!(
                saved(ws),
                [
                    entry("w3", Some("P")),
                    entry("w1", Some("P")),
                    entry("w2", None),
                    entry("w4", None)
                ]
            );
        });
        // The last member w3 (index 2) already ends the group: a no-op, so
        // the stored order keeps its original, non-contiguous shape.
        ws.update(&mut cx, |ws, _| grouped_four(ws));
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| ws.drop_workspace_on_group(2, "P", window, cx))
        });
        ws.read_with(&cx, |ws, _| {
            let order: Vec<_> = ws
                .spaces
                .iter()
                .map(|s| (s.name.clone(), s.project_group.clone()))
                .collect();
            assert_eq!(
                order,
                [
                    entry("w1", Some("P")),
                    entry("w2", None),
                    entry("w3", Some("P")),
                    entry("w4", None)
                ]
            );
        });
    }

    /// Switching layouts drops a group rename too: its field is no longer
    /// drawn, so it must not stay alive.
    #[::gpui::test]
    fn cancelling_the_rename_state_drops_a_group_rename(cx: &mut TestAppContext) {
        let (ws, mut cx) = workspace_window(cx);
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                ws.start_group_rename("G".into(), window, cx);
                assert!(ws.group_rename.is_some());
                ws.cancel_workspace_rename_state(cx);
            })
        });
        ws.read_with(&cx, |ws, _| assert!(ws.group_rename.is_none()));
    }
}
