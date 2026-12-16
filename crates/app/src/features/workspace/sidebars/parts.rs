//! The sidebar's pieces, measured like the Files sidebar: a 40 px header,
//! the compact search field, 26 px rows, section labels, and the Agent /
//! Terminal tiles at the bottom.

use super::super::badge::workspace_avatar;
use super::super::menu::WorkspaceMenuSource;
use super::*;
use crate::shared::language;

/// A row, as tall as a Files tree row.
pub(super) const ROW: f32 = 26.;
/// A tab row's indent under its workspace row: the chevron and its gap, so
/// the tab's icon lines up with the workspace's badge.
pub(super) const INDENT: f32 = 22.;

impl Workspace {
    /// The navigator's own compact/expand control, mirroring the right rail.
    pub(super) fn sidebar_compact_button(
        &self,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let name = if compact {
            "workspace.sidebar.expand"
        } else {
            "workspace.sidebar.compact"
        };
        h_flex()
            .id("workspace-sidebar-compact-toggle")
            .role(Role::Button)
            .aria_label(language::text(cx, name))
            .size(rems(34. / 16.))
            .flex_none()
            .items_center()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .text_color(ui::muted())
            .hover(|d| d.bg(ui::surface_hover()))
            .tooltip(move |window, cx| {
                Tooltip::new(ui::with_action_keys(
                    &language::text(cx, name),
                    &ToggleCompactSidebar,
                    None,
                    cx,
                ))
                .build(window, cx)
            })
            .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar_compact(cx)))
            .child(Icon::new(if compact {
                IconName::PanelLeftOpen
            } else {
                IconName::PanelLeftClose
            }))
    }

    /// The search field; it filters the tabs of every workspace.
    pub(super) fn sidebar_search(&self, cx: &mut Context<Self>) -> Div {
        h_flex()
            .flex_none()
            .px_2()
            .pb_1p5()
            .gap_1()
            .child(self.sidebar_compact_button(false, cx).test_support())
            .child(
                ui::field()
                    .flex_1()
                    .min_w_0()
                    .h(rems(30. / 16.))
                    // The field's own Cut/Copy/Paste menu is the only one.
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
                    .child(Input::new(&self.tab_search).appearance(false).small()),
            )
    }

    /// Workspace `index`'s tabs that match the search.
    pub(super) fn visible_tabs(&self, index: usize, cx: &App) -> Vec<TabEntry> {
        let query = self.tab_search.read(cx).value().trim().to_lowercase();
        let mut tabs = self.sidebar_tabs(index, cx);
        if !query.is_empty() {
            let workspace_matches = self.spaces[index].name.to_lowercase().contains(&query);
            tabs.retain(|tab| {
                workspace_matches
                    || tab.title.to_lowercase().contains(&query)
                    || self.spaces[index].tabs[tab.index]
                        .leaves()
                        .iter()
                        .any(|id| self.pane_title(*id).to_lowercase().contains(&query))
                    || self.spaces[index].tabs[tab.index]
                        .state
                        .unbuilt()
                        .is_some_and(|saved| {
                            saved
                                .layout
                                .leaves()
                                .iter()
                                .any(|pane| saved_title(pane, cx).to_lowercase().contains(&query))
                        })
            });
        }
        tabs
    }

    pub(super) fn searching(&self, cx: &App) -> bool {
        !self.tab_search.read(cx).value().trim().is_empty()
    }

    /// A direct workspace creation action, next to the list it affects.
    pub(super) fn workspace_section(&self, cx: &mut Context<Self>) -> Div {
        let workspace = cx.weak_entity();
        h_flex()
            .px_2()
            .pt_2()
            .pb_1()
            .justify_between()
            .drag_over::<WorkspaceDrag>(move |style, drag, _, cx| {
                let grouped = workspace.upgrade().is_some_and(|ws| {
                    ws.read(cx)
                        .spaces
                        .get(drag.index)
                        .is_some_and(|space| space.project_group.is_some())
                });
                if grouped {
                    style.bg(ui::petal().opacity(0.18))
                } else {
                    style
                }
            })
            .on_drop(cx.listener(|this, drag: &WorkspaceDrag, window, cx| {
                this.drop_workspace_on_section(drag.index, window, cx);
            }))
            .child(ui::section_label(language::text(
                cx,
                "workspace.sidebar.workspaces",
            )))
            .child(
                Self::new_workspace_button("sidebar-new-workspace", IconName::FolderPlus, cx)
                    .debug_selector(|| "sidebar-new-workspace".into()),
            )
    }

    /// The row a search with no match leaves, at `indent`.
    pub(super) fn quiet_row(text: String, indent: f32) -> Div {
        div()
            .flex_none()
            .h(rems(ROW / 16.))
            .flex()
            .items_center()
            .pl(rems((6. + indent) / 16.))
            .text_xs()
            .text_color(ui::faint())
            .child(text)
    }

    /// A tab as a 26 px row: kind icon in its state's tone, title, pin,
    /// status dot and pane count; the shown tab raised, with the accent
    /// marker on its left. Selected tabs, the shown one included, are raised
    /// and ringed in petal.
    pub(super) fn tab_row(
        &self,
        tab: &TabEntry,
        indent: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tip = tab.tooltip(cx);
        let selected = self.is_tab_selected(tab.space, tab.id);
        let id = tab.id;
        let close_tip: SharedString = format!(
            "{} \"{}\"",
            language::text(cx, "workspace.tabs.close_tip.prefix"),
            tab.title
        )
        .into();
        let row = h_flex()
            .id(SharedString::from(format!(
                "sidebar-tab-{}-{}",
                tab.space, tab.index
            )))
            .group("sidebar-tab")
            .relative()
            .child(self.track_tab_row(tab.id, TabListKind::Accordion))
            .flex_none()
            .w_full()
            .h(rems(ROW / 16.))
            .pl(rems((6. + indent) / 16.))
            .pr_2()
            .gap_1p5()
            .rounded_md()
            // Every row keeps the ring's width so none shifts when selected.
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .when(tab.shown || selected, |d| d.bg(ui::raised()))
            .when(selected, |d| d.border_color(ui::petal().opacity(0.45)))
            .when(self.is_tab_highlighted(tab.id), |d| {
                d.bg(ui::petal().opacity(0.18))
                    .child(self.reveal_highlight(tab.space))
            })
            .when(!tab.shown && !selected, |d| {
                d.hover(|s| s.bg(ui::surface_hover()))
            })
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .when(tab.shown, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(rems(6. / 16.))
                        .bottom(rems(6. / 16.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(ui::petal()),
                )
            })
            .child(Self::tab_icon(tab))
            .child(self.tab_title(
                tab,
                ui::SIDEBAR_TEXT_SIZE,
                if tab.shown { ui::fg() } else { ui::muted() },
                cx,
            ))
            .when(tab.pinned, |d| {
                d.child(Icon::new(IconName::Pin).xsmall().text_color(ui::faint()))
            })
            .children(tab.status_dot(cx.reduce_motion()))
            .when_some(
                tab.todo
                    .as_ref()
                    .filter(|_| crate::features::session::todo_style::tab_progress(cx)),
                |d, brief| {
                    d.child(crate::features::workspace::view::tab_todo_ring(
                        ("sidebar-tab-todo", tab.id),
                        brief,
                        13.,
                    ))
                },
            )
            .when(tab.panes > 1, |d| {
                d.child(
                    div()
                        .flex_none()
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(ui::SIDEBAR_METADATA_SIZE))
                        .text_color(ui::faint())
                        .child(tab.panes.to_string()),
                )
            })
            .child(
                div()
                    .id(("sidebar-close-tab", id))
                    .role(Role::Button)
                    .aria_label(close_tip.clone())
                    .flex_none()
                    .size(rems(18. / 16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .text_color(ui::faint())
                    // Reserve the same space in every row, even before hover.
                    .when(!tab.shown, |d| {
                        d.invisible().group_hover("sidebar-tab", |s| s.visible())
                    })
                    // No `.occlude()`: it would stop the row from counting as
                    // hovered, hiding this button the moment the pointer
                    // reaches it. Mouse-down (either button) and click stop propagation.
                    .hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
                    .tooltip(move |window, cx| Tooltip::new(close_tip.clone()).build(window, cx))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_tab_by_id(id, window, cx);
                    }))
                    .child(Icon::new(IconName::X).xsmall())
                    .test_support(),
            );
        self.tab_row_behavior(row, tab, cx)
    }

    /// Individual panes under a split tab, including restored placeholders.
    pub(super) fn split_sidebar_rows(
        &self,
        entry: &TabEntry,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let tab = &self.spaces[entry.space].tabs[entry.index];
        let space = entry.space;
        let tab_id = entry.id;
        let items: Vec<_> = match &tab.state {
            TabState::Built { tree, .. } => tree
                .leaves()
                .into_iter()
                .filter_map(|id| {
                    let pane = self.panes.get(&id)?;
                    Some((
                        Some(id),
                        pane.title.clone(),
                        pane.item.kind,
                        pane.running,
                        pane.needs_you,
                    ))
                })
                .collect(),
            TabState::Unbuilt(saved) => saved
                .layout
                .leaves()
                .iter()
                .map(|pane| (None, saved_title(pane, cx), pane.kind, false, false))
                .collect(),
        };
        items
            .into_iter()
            .enumerate()
            .map(|(index, (pane, title, kind, running, needs_you))| {
                let selected = entry.shown && pane.is_some() && pane == entry.pane;
                let color = if needs_you {
                    ui::warning()
                } else if running {
                    ui::accent()
                } else {
                    ui::muted()
                };
                h_flex()
                    .id(SharedString::from(format!(
                        "sidebar-split-{tab_id}-{index}"
                    )))
                    .role(Role::Tab)
                    .aria_label(title.clone())
                    .aria_selected(selected)
                    .relative()
                    .h(rems(ROW / 16.))
                    .pl(rems(30. / 16.))
                    .pr_2()
                    .gap_1p5()
                    .rounded_md()
                    .cursor_pointer()
                    .when(selected, |d| d.bg(ui::raised()))
                    .hover(|d| d.bg(ui::surface_hover()))
                    .child(Icon::new(kind.icon()).small().text_color(color))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(ui::fg())
                            .child(title),
                    )
                    .children(expanded_agent_status(
                        running,
                        needs_you,
                        cx.reduce_motion(),
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(pane) = pane {
                            this.reveal_pane(pane, window, cx);
                        } else if let Some(tab_index) = this
                            .spaces
                            .get(space)
                            .and_then(|s| s.tabs.iter().position(|t| t.id == tab_id))
                        {
                            if let TabState::Unbuilt(saved) =
                                &mut this.spaces[space].tabs[tab_index].state
                            {
                                saved.focused = index;
                            }
                            this.spaces[space].active = tab_index;
                            this.switch_workspace(space, window, cx);
                        }
                    }))
                    .test_support()
                    .into_any_element()
            })
            .collect()
    }

    /// A workspace as a 26 px row: `chevron` (open or closed) when it
    /// folds, its badge, name, activity dot and tab count. A right-click
    /// opens its menu. The chevron only folds the group; the name selects
    /// the workspace with one click. Dragging a row reorders workspaces.
    pub(super) fn space_row(
        &self,
        space: &SpaceEntry,
        chevron: Option<bool>,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let tip = space.tooltip(cx);
        let index = space.index;
        let name = space.name.clone();
        let fold_label = language::text(cx, "workspace.sidebar.toggle_tabs").replace("{}", &name);
        let new_label = language::text(cx, "workspace.sidebar.new_agent_or_terminal");
        h_flex()
            .id((id, space.index))
            .relative()
            .flex_none()
            .w_full()
            .h(rems(ROW / 16.))
            .pl(rems(4. / 16.))
            .pr_2()
            .gap_1p5()
            .rounded_md()
            .cursor_pointer()
            .when(space.current, |d| d.bg(ui::raised()))
            .hover(|d| d.bg(ui::surface_hover()))
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_workspace_menu(
                        index,
                        WorkspaceMenuSource::SidebarRow,
                        event.position,
                        window,
                        cx,
                    );
                }),
            )
            .when_some(chevron, |d, open| {
                d.child(
                    h_flex()
                        .id(("workspace-chevron", index))
                        .role(Role::Button)
                        .aria_label(fold_label)
                        .aria_expanded(open)
                        .flex_none()
                        .h(rems(ROW / 16.))
                        .px_1()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_sidebar_space(index, cx);
                        }))
                        .child(
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .xsmall()
                            .text_color(ui::faint()),
                        )
                        .test_support(),
                )
            })
            .child(
                h_flex()
                    .id(("workspace-select", index))
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .aria_toggled(space.current.into())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap_1p5()
                    .when(
                        !self.renaming_workspace(index, WorkspaceMenuSource::SidebarRow),
                        |d| {
                            d.on_click(cx.listener(move |this, _, window, cx| {
                                this.select_workspace(index, window, cx)
                            }))
                        },
                    )
                    .child(workspace_avatar(&space.mark))
                    .map(|d| {
                        if self.renaming_workspace(index, WorkspaceMenuSource::SidebarRow) {
                            d.child(self.workspace_rename_input(cx))
                        } else {
                            d.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if space.current { ui::fg() } else { ui::muted() })
                                    .child(space.name.clone()),
                            )
                        }
                    })
                    .when_some(space.dot(cx), |d, (color, _)| {
                        d.child(
                            div()
                                .size(rems(6. / 16.))
                                .flex_none()
                                .rounded_full()
                                .bg(color),
                        )
                    })
                    .child(
                        div()
                            .flex_none()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(ui::SIDEBAR_METADATA_SIZE))
                            .text_color(ui::faint())
                            .child(space.tabs.to_string()),
                    )
                    .test_support(),
            )
            .child(
                h_flex()
                    .id(("workspace-new-session", index))
                    .role(Role::Button)
                    .aria_label(new_label)
                    .flex_none()
                    .size(rems(22. / 16.))
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|d| d.bg(ui::surface_hover()))
                    .when(!self.popups_open(), |d| {
                        d.tooltip(|window, cx| {
                            Tooltip::new(language::text(
                                cx,
                                "workspace.sidebar.new_agent_or_terminal",
                            ))
                            .build(window, cx)
                        })
                    })
                    // Open the workspace-owned menu directly. Do not combine
                    // a stopped mouse-down with Button's dropdown trigger.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.open_workspace_add_menu(index, event.position, window, cx);
                        }),
                    )
                    // A screen reader acts through a click, which GPUI offers
                    // only on elements listening for one; its click then
                    // presses the mouse down above.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(Icon::new(IconName::Plus).xsmall().text_color(ui::muted()))
                    .test_support(),
            )
            .on_drag(
                WorkspaceDrag {
                    index,
                    name: name.clone(),
                },
                |drag, _, _, cx| cx.new(|_| DragChip(drag.name.clone())),
            )
            .drag_over::<TabDrag>(|style, _, _, _| style.bg(ui::petal().opacity(0.18)))
            .on_drop(cx.listener(move |this, drag: &TabDrag, window, cx| {
                this.move_tab_to_workspace(drag.tab, index, window, cx);
            }))
            .drag_over::<PaneDrag>(|style, _, _, _| style.bg(ui::petal().opacity(0.18)))
            .on_drop(cx.listener(move |this, drag: &PaneDrag, window, cx| {
                this.drop_pane_on_workspace(drag.pane, index, window, cx);
            }))
            .drag_over::<WorkspaceDrag>(|style, _, _, _| style.bg(ui::petal().opacity(0.18)))
            .on_drop(cx.listener(move |this, drag: &WorkspaceDrag, window, cx| {
                this.drop_workspace_on_row(drag.index, index, window, cx);
            }))
    }
}
