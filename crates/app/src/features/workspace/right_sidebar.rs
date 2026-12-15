//! Workspace tools share the existing sidebar slot and its resize/slide state.

use super::*;
use crate::shared::language;

pub(super) const ACTIVITY_BAR_WIDTH: f32 = 42.;

#[derive(Clone, Copy)]
struct ShortcutDrag(LayoutTool);

impl Workspace {
    pub(super) fn active_right_tool(&self, cx: &App) -> LayoutTool {
        if self.sidebar_history_active {
            LayoutTool::History
        } else if self.sidebar_memory_active {
            LayoutTool::Engram
        } else if self.sidebar_agents_active {
            LayoutTool::Agents
        } else if self
            .sidebar
            .as_ref()
            .is_some_and(|tree| tree.read(cx).is_git_tab())
        {
            LayoutTool::Git
        } else {
            self.sidebar
                .as_ref()
                .map_or(self.layout_profiles.current().dock, |_| LayoutTool::Files)
        }
    }

    pub(super) fn right_sidebar_view(&self) -> Option<AnyView> {
        if self.sidebar_history_active {
            self.sidebar_history
                .as_ref()
                .map(|(_, view)| view.clone().into())
        } else if self.sidebar_memory_active {
            self.sidebar_memory
                .as_ref()
                .map(|(view, _)| view.clone().into())
        } else if self.sidebar_agents_active {
            self.sidebar_agents
                .as_ref()
                .map(|(view, _)| view.clone().into())
        } else {
            self.sidebar.clone().map(Into::into)
        }
    }

    pub(super) fn ensure_sidebar_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_memory.is_some() {
            return;
        }
        // The folder the focused tab works in, as the Memory screen opens on.
        let folder = crate::features::git::Folder::here(self.active_cwd(cx));
        let view = cx.new(|cx| MemoryView::new_docked(folder, window, cx));
        let subscription =
            cx.subscribe_in(&view, window, |this, _, _: &MemoryEvent, window, cx| {
                if this.sidebar_memory_active && this.sidebar_visible {
                    this.toggle_sidebar(window, cx);
                }
            });
        // A machine chosen in its picker holds while this tab is shown.
        cx.subscribe_in(
            &view,
            window,
            |this, memory, picked: &crate::features::memory::PickMachine, window, cx| {
                let pick = crate::features::memory::MachinePick {
                    machine: picked.0.clone(),
                    tab: this.tab().map(|tab| tab.id),
                };
                memory.update(cx, |memory, _| memory.set_pick(Some(pick)));
                this.sync_docked(window, cx);
                cx.notify();
            },
        )
        .detach();
        self.sidebar_memory = Some((view, subscription));
    }

    pub(super) fn ensure_sidebar_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_agents.is_some() {
            return;
        }
        let view = cx.new(|_| crate::features::agents_dock::AgentsDock::default());
        let subscription = cx.subscribe_in(
            &view,
            window,
            |this, _, _: &crate::features::agents_dock::Close, window, cx| {
                if this.sidebar_agents_active && this.sidebar_visible {
                    this.toggle_sidebar(window, cx);
                }
            },
        );
        self.sidebar_agents = Some((view, subscription));
    }

    /// Point the docked Agents panel at the shown tab's agent while it is on
    /// screen, and at none otherwise (its session then stops ticking and
    /// reading a helper's thread).
    pub(super) fn sync_agents_dock(&mut self, shown: bool, cx: &mut Context<Self>) {
        let Some((dock, _)) = self.sidebar_agents.as_ref() else {
            return;
        };
        let dock = dock.clone();
        let session = shown.then(|| self.tab_session(cx, |_| true)).flatten();
        dock.update(cx, |dock, cx| dock.follow(session, cx));
    }

    /// A helper picked in an agent's Helpers card (`pane` is that agent's
    /// pane): its activity shows in the docked Agents panel when that is on
    /// screen, which then follows that agent, else in the Agents window.
    pub(super) fn open_agent_activity(
        &mut self,
        pane: PaneId,
        session: &Entity<SessionView>,
        helper: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_visible
            && self.sidebar_agents_active
            && !self.files_sidebar_motion.suspended
            && let Some((dock, _)) = self.sidebar_agents.as_ref()
        {
            let dock = dock.clone();
            self.focus_pane(pane, window, cx);
            dock.update(cx, |dock, cx| dock.follow(Some(session.clone()), cx));
        }
        session.update(cx, |session, cx| session.show_agent_activity(helper, cx));
        cx.notify();
    }

    pub(super) fn ensure_sidebar_history(
        &mut self,
        cwd: crate::features::git::Folder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let integrated = self.layout_profiles.active == LayoutPreset::Expanded;
        if let Some((path, view)) = &self.sidebar_history
            && *path == cwd
        {
            view.update(cx, |view, cx| view.set_integrated_git(integrated, cx));
            return;
        }
        let view = cx.new(|cx| {
            let mut view =
                crate::features::history::HistoryView::new_docked(cwd.clone(), window, cx);
            view.set_integrated_git(integrated, cx);
            view
        });
        cx.subscribe_in(
            &view,
            window,
            |this, _, event: &crate::features::history::OpenFullHistory, window, cx| {
                let Some(id) =
                    this.new_factory_pane(PaneKind::History, event.0.clone(), window, cx)
                else {
                    return;
                };
                if let Some(view) = this.panes.get(&id).and_then(|pane| {
                    pane.item
                        .view
                        .clone()
                        .downcast::<crate::features::history::HistoryView>()
                        .ok()
                }) {
                    view.update(cx, |view, cx| view.show(event.1.clone(), cx));
                }
                this.push_pane_tab(id, window, cx);
                if this.sidebar_visible && this.sidebar_history_active {
                    this.toggle_sidebar(window, cx);
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &view,
            window,
            |this, _, section: &crate::features::history::GitSection, window, cx| {
                if this.layout_profiles.active == LayoutPreset::Expanded {
                    this.return_to_git_section(*section, window, cx);
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &view,
            window,
            |this, _, _: &crate::features::history::ChooseGitFolder, window, cx| {
                this.choose_root(window, cx);
            },
        )
        .detach();
        self.sidebar_history = Some((cwd, view));
    }

    /// Changes or Branches ran a Git action in the work tree at `toplevel`
    /// (here or on another machine): the docked history reads it again when
    /// it shows that repository, shown or not.
    pub fn reload_docked_history(
        &mut self,
        toplevel: &crate::features::git::Folder,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, history)) = &self.sidebar_history {
            history.update(cx, |history, cx| history.reload_if_shows(toplevel, cx));
        }
    }

    /// The Git history of the repository at `folder` (another machine's
    /// for a tab following one of its sessions), docked.
    pub fn show_git_history(
        &mut self,
        folder: crate::features::git::Folder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_sidebar_history(folder, window, cx);
    }

    /// Point the docked Git history and Memory at the focused tab: the
    /// history reads another machine's repository while that tab follows
    /// one of its sessions and its server runs git (the root here again
    /// once a tab here is focused), and says why not when that server
    /// can't; Memory reads that machine's Engram for the session's folder
    /// there when its server reads it, also while a diff or file of that
    /// machine is focused, and otherwise says why it shows nothing. A tab of
    /// this computer brings the folder it works in (its agent's, or a
    /// shell's after `cd`), as the Memory screen opens on it (#767). A
    /// machine picked in Memory's picker overrides that while the tab it was
    /// picked in is shown (and that machine still reads its Engram).
    pub(super) fn sync_docked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.follow_focused_shell(cx);
        let remote = self.focused_remote_git(cx);
        let tab = self.tab().map(|tab| tab.id);
        let picked = self.sidebar_memory.as_ref().and_then(|(memory, _)| {
            let pick = memory.read(cx).pick()?;
            let folder = (pick.tab == tab)
                .then(|| self.picked_memory_folder(pick.machine.as_deref(), cx))
                .flatten();
            Some((memory.clone(), folder))
        });
        if let Some((memory, folder)) = picked {
            match folder {
                Some((folder, project)) => memory.update(cx, |memory, cx| {
                    memory.set_unavailable(None, cx);
                    if project {
                        memory.read_for(folder, cx);
                    } else {
                        memory.read_anywhere(folder, cx);
                    }
                }),
                None => memory.update(cx, |memory, _| memory.set_pick(None)),
            }
        }
        if let Some((memory, _)) = &self.sidebar_memory
            && memory.read(cx).pick().is_none()
        {
            let there = self.focused_remote_memory(cx);
            let reason = match (&there, &remote) {
                (Some(_), _) | (None, None) => None,
                (None, Some(Ok(folder))) => folder
                    .machine()
                    .map(|machine| crate::features::remote::git_only(machine.name(), false, cx)),
                (None, Some(Err(reason))) => Some(reason.clone()),
            };
            // A shell of another machine whose folder isn't listed yet
            // keeps what Memory shows: this computer's isn't that machine's.
            let remote_shell = self
                .focused_pane()
                .and_then(|id| self.panes.get(&id))
                .and_then(|pane| pane.terminal_view())
                .is_some_and(|view| view.read(cx).is_remote());
            let folder = there.or_else(|| {
                (remote.is_none() && !remote_shell)
                    .then(|| crate::features::git::Folder::here(self.active_cwd(cx)))
            });
            memory.update(cx, |memory, cx| {
                memory.set_unavailable(reason, cx);
                if let Some(folder) = folder {
                    memory.read_for(folder, cx);
                }
            });
        }
        let Some((shown, history)) = self.sidebar_history.clone() else {
            return;
        };
        let reason = match &remote {
            Some(Err(reason)) => Some(reason.clone()),
            _ => None,
        };
        history.update(cx, |history, cx| history.set_unavailable(reason, cx));
        if !self.sidebar_history_active {
            return;
        }
        let wanted = match remote {
            Some(Ok(folder)) => Some(folder),
            _ if shown.is_remote() => Some(crate::features::git::Folder::here(self.root())),
            _ => None,
        };
        if let Some(folder) = wanted.filter(|folder| *folder != shown) {
            self.ensure_sidebar_history(folder, window, cx);
        }
    }

    pub(super) fn show_sidebar_history(
        &mut self,
        cwd: crate::features::git::Folder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_sidebar_history(cwd, window, cx);
        self.files_sidebar_motion.requested_at = Some(std::time::Instant::now());
        self.sidebar_history_active = true;
        self.sidebar_memory_active = false;
        self.sidebar_agents_active = false;
        self.layout_profiles.current_mut().dock = LayoutTool::History;
        self.schedule_save(cx);
        if self.sidebar_visible {
            cx.emit(WorkspaceEvent::FilesVisibilityChanged(false));
            cx.notify();
        } else {
            self.toggle_sidebar(window, cx);
        }
    }

    fn return_to_git_section(
        &mut self,
        section: crate::features::history::GitSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_history_active = false;
        self.sidebar_memory_active = false;
        self.sidebar_agents_active = false;
        self.layout_profiles.current_mut().dock = LayoutTool::Git;
        self.files_sidebar_motion.requested_at = Some(std::time::Instant::now());
        if let Some(tree) = self.sidebar.clone() {
            tree.update(cx, |tree, cx| tree.show_git_section(section, window, cx));
        }
        if self.sidebar_visible {
            cx.emit(WorkspaceEvent::FilesVisibilityChanged(true));
        } else {
            self.toggle_sidebar(window, cx);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    /// Show `tool` in the right dock without ever hiding it: unlike
    /// `select_right_tool`, a tool already shown stays shown. In Expanded,
    /// History is a section of Git, so Git counts as shown there.
    pub(super) fn reveal_right_tool(
        &mut self,
        tool: LayoutTool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self.sidebar_visible
            && match self.active_right_tool(cx) {
                LayoutTool::History => {
                    tool == LayoutTool::Git && self.layout_profiles.active == LayoutPreset::Expanded
                }
                active => active == tool,
            };
        if !shown {
            self.select_right_tool(tool, window, cx);
        }
    }

    pub(super) fn select_right_tool(
        &mut self,
        tool: LayoutTool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // History is a section of Git in Expanded, including when the dock
        // is closed and reopened with the Git shortcut.
        if tool == LayoutTool::Git
            && self.layout_profiles.active == LayoutPreset::Expanded
            && self.sidebar_history_active
        {
            self.request_sidebar(window, cx);
            return;
        }
        if self.sidebar_visible && self.active_right_tool(cx) == tool {
            self.request_sidebar(window, cx);
            return;
        }
        self.files_sidebar_motion.requested_at = Some(std::time::Instant::now());
        if tool == LayoutTool::History {
            let cwd = self.history_folder(cx);
            self.show_sidebar_history(cwd, window, cx);
            return;
        }
        self.sidebar_history_active = false;
        self.sidebar_memory_active = tool == LayoutTool::Engram;
        self.sidebar_agents_active = tool == LayoutTool::Agents;
        self.layout_profiles.current_mut().dock = tool;
        self.schedule_save(cx);
        if self.sidebar_memory_active {
            self.ensure_sidebar_memory(window, cx);
        } else if self.sidebar_agents_active {
            self.ensure_sidebar_agents(window, cx);
        } else if let Some(tree) = self.sidebar.clone() {
            tree.update(cx, |tree, cx| {
                tree.select_sidebar_tool(tool == LayoutTool::Git, window, cx);
            });
        }
        if self.sidebar_visible {
            cx.emit(WorkspaceEvent::FilesVisibilityChanged(
                self.files_sidebar_visible(),
            ));
            cx.notify();
        } else {
            self.toggle_sidebar(window, cx);
        }
    }

    /// Tower has its own tab, unlike the docked tools and overlay screens.
    fn shown_tower(&self) -> Option<PaneId> {
        self.tab()?.leaves().into_iter().find(|id| {
            self.panes
                .get(id)
                .is_some_and(|pane| pane.item.kind == PaneKind::Tower)
        })
    }

    /// Keep the owning session, but only display panels from the visible tab.
    pub(super) fn agents_overlay_session(&self, cx: &App) -> Option<Entity<SessionView>> {
        self.tab_session(cx, |session| session.read(cx).agents_panel_open())
    }

    /// The shown tab's agent that `keep` accepts: the focused pane's, else
    /// the first pane's (a canvas pane's is the agent floating over it).
    fn tab_session(
        &self,
        cx: &App,
        keep: impl Fn(&Entity<SessionView>) -> bool,
    ) -> Option<Entity<SessionView>> {
        let tab = self.tab()?;
        let session = |id: PaneId| {
            self.panes
                .get(&id)
                .and_then(|pane| pane.session.clone())
                .or_else(|| self.canvas_view(id)?.read(cx).visible_agent_session())
                .filter(&keep)
        };
        tab.focused()
            .and_then(session)
            .or_else(|| tab.leaves().into_iter().find_map(session))
    }

    fn agents_window_open(&self, cx: &App) -> bool {
        self.agents_overlay_session(cx).is_some()
    }

    fn toggle_rail_command(
        &mut self,
        action: PaletteAction,
        selected: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay.is_some() {
            self.close_overlay(window, cx);
        }
        match action {
            PaletteAction::Devices => self.devices.update(cx, |panel, cx| panel.toggle(cx)),
            PaletteAction::Screen(Screen::Tower) if self.shown_tower().is_some() => {
                if let Some(id) = self.shown_tower() {
                    self.close_pane(id, window, cx);
                }
            }
            _ if !selected => self.run_palette_action(action, window, cx),
            _ => {}
        }
        cx.notify();
    }

    fn rail_has_open_panel(&self, cx: &App) -> bool {
        self.sidebar_visible
            || self.overlay.is_some()
            || self.devices.read(cx).visible()
            || self.agents_window_open(cx)
    }

    fn toggle_rail_panels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.rail_has_open_panel(cx) {
            self.toggle_sidebar(window, cx);
            return;
        }
        if self.overlay.is_some() {
            self.close_overlay(window, cx);
        }
        if self.devices.read(cx).visible() {
            self.devices.update(cx, |panel, cx| panel.hide(cx));
        }
        if let Some(session) = self.agents_overlay_session(cx) {
            session.update(cx, |session, cx| session.close_agents_panel(cx));
        }
        if self.sidebar_visible {
            self.toggle_sidebar(window, cx);
        }
        cx.notify();
    }

    pub(super) fn navigation_visible(&self) -> bool {
        self.layout_profiles.current().navigation_visible()
    }

    /// Capture live resize/visibility changes in just the active preset.
    pub(crate) fn presentation_snapshot(&self, cx: &App) -> LayoutProfiles {
        let mut profiles = self.layout_profiles.clone();
        let p = profiles.current_mut();
        p.tab_layout = self.tab_layout;
        p.tabs_sidebar_hidden = self.tabs_sidebar_hidden;
        p.sidebar_visible = self.sidebar_visible;
        p.dock = self.active_right_tool(cx);
        p.tabs_width = self.tabs_sidebar_width;
        p.files_width = self.files_sidebar_width;
        profiles
    }

    pub(super) fn apply_presentation(
        &mut self,
        mut profiles: LayoutProfiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        profiles.normalize();
        let p = profiles.current().clone();
        let switched = profiles.active != self.layout_profiles.active;
        let old_nav = self.navigation_visible();
        let old_dock = self.active_right_tool(cx);
        self.cancel_workspace_rename_state(cx);
        self.layout_profiles = profiles;
        let integrated = self.layout_profiles.active == LayoutPreset::Expanded;
        if let Some(tree) = self.sidebar.clone() {
            tree.update(cx, |tree, cx| {
                tree.set_original_tabs(p.original_controls, cx);
                tree.set_integrated_history(integrated, cx);
            });
        }
        if let Some((_, view)) = &self.sidebar_history {
            view.update(cx, |view, cx| view.set_integrated_git(integrated, cx));
        }
        self.tab_layout = p.tab_layout;
        self.sidebar_compact = p.navigation_compact();
        self.tabs_sidebar_hidden = p.tabs_sidebar_hidden;
        self.tabs_sidebar_width = p.tabs_width;
        self.files_sidebar_width = p.files_width;
        if old_nav != self.navigation_visible() {
            // Switching placement is atomic: the other tab list is already
            // gone, so never animate the new one from zero width.
            self.tabs_sidebar_motion.retarget(old_nav, true);
        }
        if old_dock != p.dock {
            self.sidebar_memory_active = p.dock == LayoutTool::Engram;
            self.sidebar_history_active = p.dock == LayoutTool::History;
            self.sidebar_agents_active = p.dock == LayoutTool::Agents;
            if self.sidebar_memory_active {
                self.ensure_sidebar_memory(window, cx);
            } else if self.sidebar_agents_active {
                self.ensure_sidebar_agents(window, cx);
            } else if self.sidebar_history_active {
                self.ensure_sidebar_history(self.history_folder(cx), window, cx);
            } else if let Some(tree) = self.sidebar.clone() {
                tree.update(cx, |tree, cx| {
                    tree.select_sidebar_tool(p.dock == LayoutTool::Git, window, cx);
                });
            }
        }
        if switched && !p.sidebar_visible {
            // A focus layout hides auxiliary surfaces without closing any
            // agent session, device, or central work tab.
            if self.devices.read(cx).visible() {
                self.devices.update(cx, |panel, cx| panel.hide(cx));
            }
            if let Some(session) = self.agents_overlay_session(cx) {
                session.update(cx, |session, cx| session.close_agents_panel(cx));
            }
        }
        if self.sidebar_visible != p.sidebar_visible {
            self.toggle_sidebar(window, cx);
        } else {
            cx.emit(WorkspaceEvent::FilesVisibilityChanged(
                self.files_sidebar_visible(),
            ));
        }
        self.schedule_save(cx);
        cx.notify();
    }

    fn shortcut_selected(&self, tool: LayoutTool, cx: &App) -> bool {
        if tool.docked() {
            let active = self.active_right_tool(cx);
            let integrated_history = self.layout_profiles.active == LayoutPreset::Expanded
                && tool == LayoutTool::Git
                && active == LayoutTool::History;
            return self.sidebar_visible
                && !self.files_sidebar_motion.suspended
                && (active == tool || integrated_history);
        }
        match tool {
            LayoutTool::Devices => {
                let devices = self.devices.read(cx);
                devices.visible() && !devices.responsive_suspended()
            }
            LayoutTool::Tower => self.shown_tower().is_some(),
            LayoutTool::Docs => matches!(self.overlay, Some((Overlay::Docs(_), _))),
            LayoutTool::Usage => matches!(self.overlay, Some((Overlay::Usage(_), _))),
            LayoutTool::Profiles => matches!(self.overlay, Some((Overlay::Profiles(_), _))),
            LayoutTool::Sessions => matches!(self.overlay, Some((Overlay::Sessions(_), _))),
            LayoutTool::Providers => matches!(self.overlay, Some((Overlay::Providers(_), _))),
            LayoutTool::Configuration => matches!(self.overlay, Some((Overlay::Settings(_), _))),
            _ => false,
        }
    }

    fn activate_shortcut(&mut self, tool: LayoutTool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.agents_overlay_session(cx) {
            session.update(cx, |session, cx| session.close_agents_panel(cx));
        }
        if tool.docked() {
            if self.overlay.is_some() {
                self.close_overlay(window, cx);
            }
            self.select_right_tool(tool, window, cx);
            return;
        }
        let selected = self.shortcut_selected(tool, cx);
        let action = match tool {
            LayoutTool::Docs => PaletteAction::Docs,
            LayoutTool::Devices => PaletteAction::Devices,
            LayoutTool::Usage => PaletteAction::Usage,
            LayoutTool::Tower => PaletteAction::Screen(Screen::Tower),
            LayoutTool::Profiles => PaletteAction::Profiles,
            LayoutTool::Sessions => PaletteAction::Sessions,
            LayoutTool::Providers => PaletteAction::Providers,
            LayoutTool::Configuration => PaletteAction::Settings,
            _ => return,
        };
        self.toggle_rail_command(action, selected, window, cx);
    }

    fn move_shortcut(
        &mut self,
        tool: LayoutTool,
        placement: ToolPlacement,
        before: Option<LayoutTool>,
        cx: &mut Context<Self>,
    ) {
        let p = self.layout_profiles.current_mut();
        p.place(tool, placement);
        if let Some(target) = before {
            p.move_before(tool, target);
        }
        // A context-menu edit while Configuration is open must not be
        // overwritten by the settings view's next edit.
        if let Some((Overlay::Settings(view), _)) = &self.overlay {
            let view = view.clone();
            let profiles = self.presentation_snapshot(cx);
            view.update(cx, |view, cx| view.sync_presentation(profiles, cx));
        }
        self.schedule_save(cx);
        cx.notify();
    }

    fn shortcut_menu(
        &mut self,
        tool: LayoutTool,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        let current = self
            .layout_profiles
            .current()
            .shortcuts
            .iter()
            .find(|s| s.tool == tool)
            .map(|s| s.placement);
        let names = ToolPlacement::ALL.map(|placement| language::text(cx, placement.label_key()));
        self.open_owned_menu(
            "layout-tool-menu",
            position,
            move |mut menu, _, _| {
                for (placement, name) in ToolPlacement::ALL.into_iter().zip(&names) {
                    let weak = weak.clone();
                    let label = if current == Some(placement) {
                        format!("✓ {name}")
                    } else {
                        name.clone()
                    };
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.close_menu(window, cx);
                            this.move_shortcut(tool, placement, None, cx);
                        });
                    }));
                }
                menu
            },
            window,
            cx,
        );
    }

    fn shortcut_button(
        &self,
        tool: LayoutTool,
        placement: ToolPlacement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.shortcut_selected(tool, cx);
        let size = if placement == ToolPlacement::Title {
            28.
        } else {
            34.
        };
        h_flex()
            .id(("layout-shortcut", tool as usize))
            .role(Role::Button)
            .aria_label(language::text(cx, tool.label_key()))
            .aria_toggled(selected.into())
            .size(rems(size / 16.))
            .flex_none()
            .items_center()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .when(selected, |d| d.bg(ui::raised()).text_color(ui::fg()))
            .when(!selected, |d| {
                d.text_color(ui::muted())
                    .hover(|d| d.bg(ui::surface_hover()))
            })
            .tooltip(move |window, cx| {
                Tooltip::new(language::text(cx, tool.label_key())).build(window, cx)
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.shortcut_menu(tool, event.position, window, cx);
                }),
            )
            .on_click(
                cx.listener(move |this, _, window, cx| this.activate_shortcut(tool, window, cx)),
            )
            .on_drag(ShortcutDrag(tool), |drag, _, _, cx| {
                let label = language::text(cx, drag.0.label_key());
                cx.new(|_| DragChip(label.into()))
            })
            .drag_over::<ShortcutDrag>(|style, _, _, _| style.bg(ui::petal().opacity(0.18)))
            .on_drop(cx.listener(move |this, drag: &ShortcutDrag, _, cx| {
                cx.stop_propagation();
                this.move_shortcut(drag.0, placement, Some(tool), cx);
            }))
            .child(Icon::new(tool.icon()))
            .test_support()
            .into_any_element()
    }

    pub(super) fn render_title_shortcuts(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let placement = ToolPlacement::Title;
        h_flex()
            .id("layout-title-tools")
            .gap_1()
            .min_w(rems(20. / 16.))
            .drag_over::<ShortcutDrag>(|style, _, _, _| style.bg(ui::petal().opacity(0.18)))
            .on_drop(cx.listener(move |this, drag: &ShortcutDrag, _, cx| {
                this.move_shortcut(drag.0, placement, None, cx);
            }))
            .children(
                self.layout_profiles
                    .current()
                    .shortcuts
                    .iter()
                    .filter(|s| s.placement == placement)
                    .map(|s| self.shortcut_button(s.tool, placement, cx)),
            )
    }

    pub(super) fn render_activity_bar(
        &self,
        placement: ToolPlacement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let panel_open = self.rail_has_open_panel(cx);
        let id = if placement == ToolPlacement::Left {
            "layout-left-rail"
        } else {
            "layout-right-rail"
        };
        let mut rail = v_flex()
            .id(id)
            .w(rems(ACTIVITY_BAR_WIDTH / 16.))
            .h_full()
            .flex_none()
            .items_center()
            .gap_1()
            .py_2()
            .rounded_xl()
            .bg(ui::panel())
            .border_1()
            .border_color(crate::shared::panel_borders::edge(cx))
            .drag_over::<ShortcutDrag>(|style, _, _, _| style.bg(ui::petal().opacity(0.18)))
            .on_drop(cx.listener(move |this, drag: &ShortcutDrag, _, cx| {
                this.move_shortcut(drag.0, placement, None, cx);
            }));
        if placement == ToolPlacement::Right {
            let toggle_label = language::text(
                cx,
                if panel_open {
                    "workspace.rail.hide_panels"
                } else {
                    "workspace.rail.show_panel"
                },
            );
            rail = rail.child(
                h_flex()
                    .id("right-sidebar-toggle")
                    .role(Role::Button)
                    .aria_label(toggle_label)
                    .size(rems(34. / 16.))
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(ui::muted())
                    .hover(|d| d.bg(ui::surface_hover()))
                    .tooltip(move |window, cx| {
                        Tooltip::new(language::text(
                            cx,
                            if panel_open {
                                "workspace.rail.hide_panels"
                            } else {
                                "workspace.rail.show_panel"
                            },
                        ))
                        .build(window, cx)
                    })
                    .on_click(
                        cx.listener(|this, _, window, cx| this.toggle_rail_panels(window, cx)),
                    )
                    .child(Icon::new(if panel_open {
                        IconName::PanelRightClose
                    } else {
                        IconName::PanelRightOpen
                    }))
                    .test_support(),
            );
        }
        let scroll_id = if placement == ToolPlacement::Left {
            "layout-left-scroll"
        } else {
            "layout-right-scroll"
        };
        let profile = self.layout_profiles.current();
        let footer = profile
            .rail_tools(placement, true)
            .map(|tool| self.shortcut_button(tool, placement, cx))
            .collect::<Vec<_>>();
        rail.child(
            // No scrollbar: the kit's thumb (6–8 px plus its inset) is wider
            // than the 4 px beside the 34 px buttons and would cover them.
            v_flex()
                .id(scroll_id)
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .gap_1()
                .overflow_y_scroll()
                .children(
                    profile
                        .rail_tools(placement, false)
                        .map(|tool| self.shortcut_button(tool, placement, cx)),
                ),
        )
        .when(!footer.is_empty(), |rail| {
            rail.child(
                v_flex()
                    .flex_none()
                    .w_full()
                    .items_center()
                    .gap_1()
                    .pt_1()
                    .border_t_1()
                    .border_color(ui::border())
                    .children(footer),
            )
        })
    }
}

#[cfg(test)]
mod history_refresh_tests {
    use std::path::Path;

    use gpui_kit::{Entity, TestAppContext, VisualTestContext};

    use super::super::{Space, Workspace, render::tests::drawn_workspace};
    use crate::features::git::{self, Folder};
    use crate::features::history::GitSection;
    use crate::features::workspaces::LayoutTool;

    /// A repository at `dir` on `main` with one commit, `first`, that
    /// commits without signing whatever the user's configuration says.
    fn repository(dir: &Path, first: &str) -> bool {
        if pi_rpc::command("git").arg("--version").output().is_err() {
            return false;
        }
        std::fs::create_dir_all(dir).unwrap();
        let here = Folder::here(dir);
        git::run(&here, &["init", "-q", "-b", "main"]).unwrap();
        for (key, value) in [
            ("user.name", "T"),
            ("user.email", "t@example.com"),
            ("commit.gpgsign", "false"),
        ] {
            git::run(&here, &["config", key, value]).unwrap();
        }
        commit(dir, "a.txt", first);
        true
    }

    /// `file` written and committed in `dir` with `subject`, outside the app.
    fn commit(dir: &Path, file: &str, subject: &str) {
        std::fs::write(dir.join(file), subject).unwrap();
        let here = Folder::here(dir);
        git::run(&here, &["add", file]).unwrap();
        git::run(&here, &["commit", "-q", "-m", subject]).unwrap();
    }

    /// A workspace at `root` with its sidebar mounted as the app mounts it,
    /// the docked history showing the repository at `shown`, then the Git
    /// tool (Changes, or Branches) on screen instead, both read.
    fn workspace(
        cx: &mut TestAppContext,
        root: &Path,
        shown: &Path,
        section: GitSection,
    ) -> (Entity<Workspace>, VisualTestContext) {
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), root.to_path_buf()), 1280., 1.);
        cx.update(|window, cx| {
            crate::features::files::init(cx);
            crate::app::integration::attach_sidebar(&workspace, window, cx);
            workspace.update(cx, |ws, cx| {
                ws.show_git_history(Folder::here(shown), window, cx)
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.select_right_tool(LayoutTool::Git, window, cx);
                let tree = ws.sidebar.clone().unwrap();
                tree.update(cx, |tree, cx| tree.show_git_section(section, window, cx));
            })
        });
        cx.run_until_parked();
        (workspace, cx)
    }

    #[gpui_kit::test]
    fn changes_poll_updates_the_matching_review_count(cx: &mut TestAppContext) {
        let scratch = crate::TestDir::new();
        let root = scratch.0.join("app");
        if !repository(&root, "first") {
            return;
        }
        let (workspace, mut cx) = workspace(cx, &root, &root, GitSection::Changes);
        let (changes, session) = cx.update(|window, cx| {
            window.activate_window();
            cx.set_global(crate::features::session::InertTestBackend(
                Default::default(),
            ));
            workspace.update(cx, |ws, cx| {
                ws.open_agent_tab(root.clone(), window, cx);
                let session = ws.sessions().pop().unwrap();
                session.update(cx, |s, cx| s.refresh_git(cx));
                let tree = ws.sidebar.as_ref().unwrap();
                (tree.read(cx).git_views().0, session)
            })
        });
        cx.run_until_parked();
        session.read_with(&cx, |s, _| assert_eq!(s.review_count(), Some(0)));
        std::fs::write(root.join("external.txt"), "outside editor").unwrap();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(3));
        cx.run_until_parked();
        changes.read_with(&cx, |changes, _| assert_eq!(changes.change_count(), 1));
        session.read_with(&cx, |s, _| assert_eq!(s.review_count(), Some(1)));
    }

    fn workspace_with_child(
        cx: &mut TestAppContext,
        root: &Path,
    ) -> (Entity<Workspace>, VisualTestContext) {
        let sub = root.join("package");
        std::fs::create_dir_all(&sub).unwrap();
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), root.into()), 1280., 1.);
        cx.update(|window, cx| {
            cx.set_global(crate::features::session::InertTestBackend(
                Default::default(),
            ));
            crate::features::files::init(cx);
            crate::app::integration::attach_sidebar(&workspace, window, cx);
            workspace.update(cx, |ws, cx| {
                ws.open_agent_tab(sub, window, cx);
                ws.sessions()[0].update(cx, |s, cx| s.refresh_git(cx));
            });
        });
        cx.run_until_parked();
        (workspace, cx)
    }

    #[gpui_kit::test]
    fn files_updates_review_counts_after_missing_child_identity(cx: &mut TestAppContext) {
        let scratch = crate::TestDir::new();
        let root = scratch.0.join("app");
        // Git reports the physical spelling, not necessarily the opened path.
        #[cfg(windows)]
        let root = {
            std::fs::create_dir(&root).unwrap();
            scratch.0.join("APP")
        };
        // The child's first root lookup fails before the repository exists.
        let (workspace, mut cx) = workspace_with_child(cx, &root);
        let (tree, child) = workspace.read_with(&cx, |ws, _| {
            (ws.sidebar.clone().unwrap(), ws.sessions().pop().unwrap())
        });
        child.read_with(&cx, |s, _| assert_eq!(s.review_count(), None));
        if !repository(&root, "first") {
            return;
        }
        std::fs::write(root.join("external.txt"), "new").unwrap();
        let poll = git::observe(&Folder::here(&root), None).unwrap();
        assert_eq!(poll.snapshot.as_ref().unwrap().files.len(), 1);
        assert!(poll.still_covers(&Folder::here(root.join("package"))));
        tree.update(&mut cx, |_, cx| cx.emit(poll));
        cx.run_until_parked();
        child.read_with(&cx, |s, _| assert_eq!(s.review_count(), Some(1)));
    }

    #[gpui_kit::test]
    fn files_updates_review_counts_when_parent_gains_an_index(cx: &mut TestAppContext) {
        let scratch = crate::TestDir::new();
        let root = Folder::here(&scratch.0);
        git::run(&root, &["init", "-q"]).unwrap();
        std::fs::write(scratch.0.join("external.txt"), "new").unwrap();
        let (workspace, mut cx) = workspace_with_child(cx, &scratch.0);
        let (tree, child) = workspace.read_with(&cx, |ws, _| {
            (ws.sidebar.clone().unwrap(), ws.sessions().pop().unwrap())
        });
        child.read_with(&cx, |s, _| assert_eq!(s.review_count(), Some(0)));

        git::run(&root, &["add", "external.txt"]).unwrap();
        let poll = git::observe(&root, None).unwrap();
        tree.update(&mut cx, |_, cx| cx.emit(poll));
        cx.run_until_parked();
        child.read_with(&cx, |s, _| assert_eq!(s.review_count(), Some(1)));
    }

    #[gpui_kit::test]
    fn files_updates_review_counts_rejects_dirty_child_after_equal_poll(cx: &mut TestAppContext) {
        let scratch = crate::TestDir::new();
        let root = scratch.0.join("app");
        if !repository(&root, "first") {
            return;
        }
        let (workspace, mut cx) = workspace_with_child(cx, &root);
        let (tree, child) = workspace.read_with(&cx, |ws, _| {
            (ws.sidebar.clone().unwrap(), ws.sessions().pop().unwrap())
        });
        child.read_with(&cx, |s, _| assert_eq!(s.review_count(), Some(0)));
        let temporary = root.join("temporary.txt");
        std::fs::write(&temporary, "new").unwrap();
        let delayed = git::observe(&Folder::here(root.join("package")), None).unwrap();
        assert_eq!(delayed.snapshot.as_ref().unwrap().files.len(), 1);
        std::fs::remove_file(temporary).unwrap();
        let poll = git::observe(&Folder::here(&root), None).unwrap();
        tree.update(&mut cx, |_, cx| cx.emit(poll));
        cx.run_until_parked();
        child.update(&mut cx, |s, cx| s.observe_sidebar_git(&delayed, cx));
        child.read_with(&cx, |s, _| assert_eq!(s.review_count(), Some(0)));
    }

    #[gpui_kit::test]
    fn files_updates_review_counts_in_every_matching_tab(cx: &mut TestAppContext) {
        let scratch = crate::TestDir::new();
        let root = scratch.0.join("app");
        if !repository(&root, "first") {
            return;
        }
        for n in 0..4 {
            std::fs::write(root.join(format!("{n}.txt")), "new").unwrap();
        }
        check_review_counts(cx, &root, 4, Subfolder::Shared);
    }

    #[gpui_kit::test]
    fn files_does_not_publish_parent_changes_to_a_new_nested_repo(cx: &mut TestAppContext) {
        let scratch = crate::TestDir::new();
        let root = scratch.0.join("app");
        if !repository(&root, "first") {
            return;
        }
        std::fs::write(root.join("dirty.txt"), "new").unwrap();
        check_review_counts(cx, &root, 1, Subfolder::BecomesRepository);
    }

    #[gpui_kit::test]
    fn files_updates_review_counts_under_an_unindexed_parent(cx: &mut TestAppContext) {
        let scratch = crate::TestDir::new();
        let root = scratch.0.join("selected");
        std::fs::create_dir_all(&root).unwrap();
        git::run(&Folder::here(&scratch.0), &["init", "-q"]).unwrap();
        std::fs::write(scratch.0.join("outside.txt"), "outside").unwrap();
        std::fs::write(root.join("inside.txt"), "inside").unwrap();
        check_review_counts(cx, &root, 1, Subfolder::Scoped);
    }

    enum Subfolder {
        Shared,
        Scoped,
        BecomesRepository,
    }

    fn check_review_counts(
        cx: &mut TestAppContext,
        root: &Path,
        initial: usize,
        subfolder: Subfolder,
    ) {
        let sub = root.join("package");
        std::fs::create_dir(&sub).unwrap();
        if !matches!(subfolder, Subfolder::Scoped) {
            commit(root, "package/lib.txt", "package");
        }
        let second = root.join("second");
        if matches!(subfolder, Subfolder::Shared) {
            std::fs::create_dir(&second).unwrap();
        }
        let other = root.with_file_name("other");
        assert!(repository(&other, "independent"));
        let (workspace, mut cx) =
            drawn_workspace(cx, Space::new("app".into(), root.into()), 1280., 1.);
        let (tree, sessions) = cx.update(|window, cx| {
            cx.set_global(crate::features::session::InertTestBackend(
                Default::default(),
            ));
            crate::features::files::init(cx);
            crate::app::integration::attach_sidebar(&workspace, window, cx);
            workspace.update(cx, |ws, cx| {
                for dir in [other.as_path(), &sub, &sub, root, root] {
                    ws.open_agent_tab(dir.into(), window, cx);
                }
                let shared = matches!(subfolder, Subfolder::Shared);
                if shared {
                    ws.open_agent_tab(second.clone(), window, cx);
                }
                let sessions = ws.sessions();
                assert_eq!(sessions.len(), 5 + usize::from(shared));
                for tab in &sessions {
                    tab.update(cx, |s, cx| s.refresh_git(cx));
                }
                (ws.sidebar.clone().unwrap(), sessions)
            })
        });
        let check = |cx: &mut VisualTestContext, count| {
            cx.run_until_parked();
            for tab in &sessions {
                tab.read_with(cx, |s, _| {
                    let expected = if s.cwd() == &other {
                        0
                    } else if s.cwd() == &sub {
                        match subfolder {
                            Subfolder::Shared => count,
                            Subfolder::Scoped => 0,
                            Subfolder::BecomesRepository => initial,
                        }
                    } else {
                        count
                    };
                    assert_eq!(s.review_count(), Some(expected), "{}", s.cwd().display());
                });
            }
        };
        check(&mut cx, initial);
        if matches!(subfolder, Subfolder::BecomesRepository) {
            // The tab's last successful inventory still belongs to the parent.
            git::run(&Folder::here(&sub), &["init", "-q"]).unwrap();
        }
        let added = root.join("external.txt");
        std::fs::write(&added, "outside editor").unwrap();
        if matches!(subfolder, Subfolder::Shared) {
            // A newer direct read leaves only package eligible for the first
            // poll. Both need its successor before verification can run.
            let first = git::observe(&Folder::here(root), None).unwrap();
            let direct = git::observe(&Folder::here(&second), None).unwrap();
            for tab in &sessions {
                tab.update(&mut cx, |s, cx| s.observe_sidebar_git(&direct, cx));
            }
            let extra = root.join("another.txt");
            std::fs::write(&extra, "second poll").unwrap();
            let latest = git::observe(&Folder::here(root), None).unwrap();
            tree.update(&mut cx, |_, cx| {
                cx.emit(first);
                cx.emit(latest);
            });
            check(&mut cx, initial + 2);
            std::fs::remove_file(extra).unwrap();
        }
        tree.update(&mut cx, |tree, cx| tree.refresh(cx));
        check(&mut cx, initial + 1);
        std::fs::remove_file(added).unwrap();
        tree.update(&mut cx, |tree, cx| tree.refresh(cx));
        check(&mut cx, initial);
    }

    /// The subjects the docked history lists, without pressing its refresh
    /// button.
    fn docked(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
        cx.run_until_parked();
        cx.update(|_, cx| {
            let ws = workspace.read(cx);
            ws.sidebar_history.as_ref().unwrap().1.read(cx).subjects()
        })
    }

    /// Commit what is staged at `root` from the sidebar's Changes.
    fn commit_from_changes(
        workspace: &Entity<Workspace>,
        summary: &str,
        cx: &mut VisualTestContext,
    ) {
        cx.update(|window, cx| {
            let tree = workspace.read(cx).sidebar.clone().unwrap();
            let (changes, _) = tree.read(cx).git_views();
            changes.update(cx, |changes, cx| changes.commit_as(summary, window, cx));
        });
        cx.run_until_parked();
    }

    /// A commit from Changes shows in the docked history of its repository
    /// at once, with no refresh pressed.
    #[gpui_kit::test]
    fn a_commit_from_changes_shows_in_the_docked_history(cx: &mut TestAppContext) {
        let scratch = crate::TestDir::new();
        let root = scratch.0.join("app");
        if !repository(&root, "first") {
            return;
        }
        let (workspace, mut cx) = workspace(cx, &root, &root, GitSection::Changes);
        assert_eq!(docked(&workspace, &mut cx), ["first"]);

        std::fs::write(root.join("b.txt"), "b").unwrap();
        git::run(&Folder::here(&root), &["add", "b.txt"]).unwrap();
        commit_from_changes(&workspace, "second", &mut cx);
        let log = git::run(&Folder::here(&root), &["log", "-1", "--format=%s"]).unwrap();
        assert_eq!(log.trim(), "second");
        assert_eq!(docked(&workspace, &mut cx), ["second", "first"]);
    }

    /// A branch switched to from Branches shows in the docked history of its
    /// repository at once, with no refresh pressed.
    #[gpui_kit::test]
    fn a_switch_from_branches_shows_in_the_docked_history(cx: &mut TestAppContext) {
        let scratch = crate::TestDir::new();
        let root = scratch.0.join("app");
        if !repository(&root, "first") {
            return;
        }
        let here = Folder::here(&root);
        git::run(&here, &["switch", "-q", "-c", "other"]).unwrap();
        commit(&root, "b.txt", "on other");
        git::run(&here, &["switch", "-q", "main"]).unwrap();
        let (workspace, mut cx) = workspace(cx, &root, &root, GitSection::Branches);
        assert_eq!(docked(&workspace, &mut cx), ["first"]);

        cx.update(|window, cx| {
            let tree = workspace.read(cx).sidebar.clone().unwrap();
            let (_, refs) = tree.read(cx).git_views();
            refs.update(cx, |refs, cx| refs.switch_to("other", window, cx));
        });
        cx.run_until_parked();
        let head = git::run(&here, &["branch", "--show-current"]).unwrap();
        assert_eq!(head.trim(), "other");
        assert_eq!(docked(&workspace, &mut cx), ["on other", "first"]);
    }

    /// A docked history showing another repository is not read again for
    /// a commit from Changes in the sidebar's: it keeps what it listed.
    #[gpui_kit::test]
    fn a_docked_history_of_another_repository_is_not_read_again(cx: &mut TestAppContext) {
        let scratch = crate::TestDir::new();
        let (root, other) = (scratch.0.join("app"), scratch.0.join("other"));
        if !repository(&root, "first") || !repository(&other, "other first") {
            return;
        }
        let (workspace, mut cx) = workspace(cx, &root, &other, GitSection::Changes);
        assert_eq!(docked(&workspace, &mut cx), ["other first"]);

        commit(&other, "b.txt", "other second");
        std::fs::write(root.join("b.txt"), "b").unwrap();
        git::run(&Folder::here(&root), &["add", "b.txt"]).unwrap();
        commit_from_changes(&workspace, "second", &mut cx);
        assert_eq!(docked(&workspace, &mut cx), ["other first"]);
        let log = git::run(&Folder::here(&root), &["log", "--format=%s"]).unwrap();
        assert_eq!(log.lines().collect::<Vec<_>>(), ["second", "first"]);
    }
}

#[cfg(test)]
mod memory_follow_tests {
    use std::path::{Path, PathBuf};

    use gpui_kit::{Entity, TestAppContext, VisualTestContext};

    use super::super::{
        Space, Workspace, render::tests::drawn_workspaces, tab_panel::tests::space_with,
    };

    /// The folder the docked Memory reads for once the workspace synced it,
    /// with the loads it starts dropped before they ask Engram.
    fn shown(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> PathBuf {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            workspace.update(cx, |ws, cx| {
                ws.ensure_sidebar_memory(window, cx);
                ws.sync_docked(window, cx);
                let memory = ws.sidebar_memory.as_ref().unwrap().0.clone();
                memory.update(cx, |memory, _| memory.without_engram());
                memory.read(cx).folder().path().to_path_buf()
            })
        })
    }

    /// #767: the docked Memory reads the folder the focused tab works in, as
    /// the Memory screen does, not the folder it was opened on.
    #[gpui_kit::test]
    fn docked_memory_follows_the_folder_the_focused_tab_works_in(cx: &mut TestAppContext) {
        let empty = std::env::temp_dir().join("gentle-memory-follow-empty");
        // `app`'s only tab works in `/x`; `empty` has no tab.
        let spaces = vec![
            space_with("app", &[1]),
            Space::new("empty".into(), empty.clone()),
        ];
        let (workspace, mut cx) = drawn_workspaces(cx, spaces, 1, 1280., 1.);
        assert_eq!(shown(&workspace, &mut cx), empty, "no tab: the root");

        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.switch_workspace(0, window, cx);
                ws.focus_active(window, cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(shown(&workspace, &mut cx), Path::new("/x"));

        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.switch_workspace(1, window, cx)));
        cx.run_until_parked();
        assert_eq!(shown(&workspace, &mut cx), empty, "back to the empty one");
    }
}
