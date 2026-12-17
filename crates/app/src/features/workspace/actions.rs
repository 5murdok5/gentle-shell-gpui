//! Keybinding action handlers.

use super::*;

impl Workspace {
    /// `handler` for a shortcut that acts on what a screen covers: it does
    /// nothing while one is open, so nothing behind the screen reacts
    /// (#1179). Shortcuts that open a screen replace the open one instead.
    pub(super) fn behind_screen<A: 'static>(
        handler: impl Fn(&mut Self, &A, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(&mut Self, &A, &mut Window, &mut Context<Self>) + 'static {
        move |this, action, window, cx| {
            if this.overlay.is_none() {
                handler(this, action, window, cx);
            }
        }
    }

    /// A file pane's preview followed a link to another Markdown file: show
    /// it in that pane, or beside it while the pane has unsaved edits.
    pub(super) fn on_show_in_pane(
        &mut self,
        action: &ShowInPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self
            .panes
            .iter()
            .find(|(_, pane)| pane.item.view.entity_id() == action.pane)
            .map(|(id, _)| *id)
        else {
            return;
        };
        let unsaved = self.panes[&id]
            .item
            .unsaved
            .as_ref()
            .is_some_and(|probe| probe(cx));
        let Some(factory) = PaneFactories::get(cx).file.filter(|_| !unsaved) else {
            self.open_file_beside(action.path.clone(), window, cx);
            return;
        };
        let item = factory(action.path.clone(), window, cx);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.item = item;
            pane.cwd = action
                .path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default();
            pane.path = Some(action.path.clone());
            pane.sync_chrome(cx);
        }
        self.focus_pane(id, window, cx);
        self.schedule_save(cx);
        cx.notify();
    }

    pub(super) fn on_new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.ask_for_workspace(window, cx) {
            return;
        }
        let cwd = self.active_cwd(cx);
        self.open_tab(PaneKind::Agent, cwd, None, None, window, cx);
    }

    pub(super) fn on_new_terminal_tab(
        &mut self,
        _: &NewTerminalTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ask_for_workspace(window, cx) || self.open_remote_terminal(false, window, cx) {
            return;
        }
        let cwd = self.active_cwd(cx);
        self.open_tab(PaneKind::Terminal, cwd, None, None, window, cx);
    }

    /// Remote access opened one of another machine's sessions: a tab of the
    /// shown workspace follows it, until it is closed. It is never saved.
    /// One of this machine's opens as a local tab on its agent, in the
    /// workspace whose folder holds the session's (where the sidebar lists
    /// it), else in a new workspace on its folder.
    pub(super) fn on_open_remote_session(
        &mut self,
        action: &crate::features::remote::OpenSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_relay_session(action.0.clone(), false, window, cx);
    }

    pub(super) fn open_relay_session(
        &mut self,
        at: crate::features::remote::SessionRef,
        attach_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A session already followed by a tab shows that tab: a second one
        // would be refused by its machine.
        if let Some(pane) = self.remote_session_pane(&at.machine, &at.session, cx) {
            self.close_overlay(window, cx);
            self.reveal_pane(pane, window, cx);
            return;
        }
        let here = at.machine == gentle_core::remote_machines::THIS_MACHINE;
        let listed = here
            .then(|| {
                let remote = crate::features::remote::get(cx)?;
                let machine = remote
                    .machines()
                    .iter()
                    .find(|m| m.saved.is_this_machine())?;
                let listed = machine.sessions.iter().find(|s| s.id == at.session)?;
                Some((listed.cwd.clone(), listed.session_file.clone()))
            })
            .flatten();
        let (listed_cwd, listed_file) = listed.unwrap_or_default();
        match self.workspace_holding(listed_cwd.as_deref()) {
            Some(index) if index != self.current => self.switch_workspace(index, window, cx),
            Some(_) => {}
            None => {
                if let Some(cwd) = &listed_cwd {
                    self.show_folder(PathBuf::from(cwd), window, cx);
                }
            }
        }
        if self.ask_for_workspace(window, cx) {
            return;
        }
        let cwd = listed_cwd.map_or_else(|| self.root(), PathBuf::from);
        let session = if here && !attach_only {
            let file = listed_file.map(PathBuf::from);
            cx.new(|cx| SessionView::new_served(cwd.clone(), at.session, file, window, cx))
        } else {
            // An assignment is already bound to this exact server session.
            // Use the ordinary attach path even on this machine: a local
            // launch tab can start a different agent if its listing is stale.
            cx.new(|cx| SessionView::new_remote(cwd.clone(), at, window, cx))
        };
        let pane = self.agent_pane(session, cwd, None, window, cx);
        self.close_overlay(window, cx);
        self.push_pane_tab(pane, window, cx);
    }

    pub(super) fn on_new_canvas_tab(
        &mut self,
        _: &NewCanvasTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ask_for_workspace(window, cx) {
            return;
        }
        let cwd = self.active_cwd(cx);
        self.open_tab(PaneKind::Canvas, cwd, None, None, window, cx);
    }

    pub(super) fn on_close_tab(
        &mut self,
        _: &CloseTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.space().map(|space| space.active) else {
            return;
        };
        self.close_tab(active, window, cx);
    }

    pub(super) fn on_activate_tab1(
        &mut self,
        _: &ActivateTab1,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(0, window, cx);
    }

    pub(super) fn on_activate_tab2(
        &mut self,
        _: &ActivateTab2,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(1, window, cx);
    }

    pub(super) fn on_activate_tab3(
        &mut self,
        _: &ActivateTab3,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(2, window, cx);
    }

    pub(super) fn on_activate_tab4(
        &mut self,
        _: &ActivateTab4,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(3, window, cx);
    }

    pub(super) fn on_activate_tab5(
        &mut self,
        _: &ActivateTab5,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(4, window, cx);
    }

    pub(super) fn on_activate_tab6(
        &mut self,
        _: &ActivateTab6,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(5, window, cx);
    }

    pub(super) fn on_activate_tab7(
        &mut self,
        _: &ActivateTab7,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(6, window, cx);
    }

    pub(super) fn on_activate_tab8(
        &mut self,
        _: &ActivateTab8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawn(7, window, cx);
    }

    /// Go to tab 9: the last tab (9 only when there are nine or more).
    pub(super) fn on_activate_tab9(
        &mut self,
        _: &ActivateTab9,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let last = self.space().map_or(0, |s| s.tabs.len()).saturating_sub(1);
        self.activate_drawn(last.min(8), window, cx);
    }

    pub(super) fn on_focus_composer(
        &mut self,
        _: &FocusComposer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // For other pane kinds this focuses the active pane.
        self.focus_active(window, cx);
        // An agent hands the keyboard to a waiting question; this asks for
        // its composer, the pane's own handle.
        if let Some(pane) = self.focused_pane().and_then(|id| self.panes.get(&id))
            && let Some(session) = &pane.session
            && session.read(cx).keyboard_target(cx).is_focused(window)
        {
            pane.item.focus.focus(window, cx);
        }
    }

    pub(super) fn on_focus_files(
        &mut self,
        _: &FocusFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reveal_right_tool(LayoutTool::Files, window, cx);
        cx.emit(WorkspaceEvent::FocusSidebar(SidebarFocus::Files));
    }

    pub(super) fn on_focus_changes(
        &mut self,
        _: &FocusChanges,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reveal_right_tool(LayoutTool::Git, window, cx);
        cx.emit(WorkspaceEvent::FocusSidebar(SidebarFocus::Changes));
    }

    pub(super) fn on_next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.step_drawn(true, window, cx);
    }

    pub(super) fn on_prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.step_drawn(false, window, cx);
    }

    pub(super) fn on_next_workspace(
        &mut self,
        _: &NextWorkspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_workspace(true, window, cx);
    }

    pub(super) fn on_prev_workspace(
        &mut self,
        _: &PrevWorkspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_workspace(false, window, cx);
    }

    pub(super) fn on_next_agent(
        &mut self,
        _: &NextAgent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_agent(true, window, cx);
    }

    pub(super) fn on_prev_agent(
        &mut self,
        _: &PrevAgent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_agent(false, window, cx);
    }

    pub(super) fn on_split_right(
        &mut self,
        _: &SplitRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split(SplitAxis::Horizontal, None, false, window, cx);
    }

    /// ⌘D: a new pane tiled Hyprland-style (dwindle), splitting the focused
    /// pane along its longer side.
    pub(super) fn on_tile_pane(
        &mut self,
        _: &TilePane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tile(None, window, cx);
    }

    pub(super) fn on_split_down(
        &mut self,
        _: &SplitDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split(SplitAxis::Vertical, None, false, window, cx);
    }

    pub(super) fn on_new_agent_pane(
        &mut self,
        _: &NewAgentPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split_with_kind(PaneKind::Agent, window, cx);
    }

    pub(super) fn on_new_terminal_pane(
        &mut self,
        _: &NewTerminalPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split_with_kind(PaneKind::Terminal, window, cx);
    }

    pub(super) fn on_close_pane(
        &mut self,
        _: &ClosePane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A screen is open: ⌘W closes it, as Esc does, never the pane behind
        // it (#1179).
        if self.overlay.is_some() {
            self.dismiss_overlay(window, cx);
            return;
        }
        // Pane mode's selection is a card: leave the hidden pane alone.
        if self.pane_mode_card(cx).is_some() {
            return;
        }
        if let Some(pane) = self.focused_pane() {
            self.close_pane(pane, window, cx);
        }
    }

    pub(super) fn on_reopen_closed(
        &mut self,
        _: &ReopenClosed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reopen_closed(window, cx);
    }

    pub(super) fn on_continue_last_session(
        &mut self,
        _: &ContinueLastSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.continue_last_session(window, cx);
    }

    pub(super) fn on_focus_next_pane(
        &mut self,
        _: &FocusNextPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(next) = self
            .tab()
            .and_then(|t| t.built_tree()?.cycle(&t.focused()?, true))
        {
            self.focus_pane(next, window, cx);
        }
    }

    pub(super) fn on_focus_prev_pane(
        &mut self,
        _: &FocusPrevPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(prev) = self
            .tab()
            .and_then(|t| t.built_tree()?.cycle(&t.focused()?, false))
        {
            self.focus_pane(prev, window, cx);
        }
    }

    pub(super) fn on_toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_sidebar(window, cx);
    }

    /// Compact the vertical tab sidebar to its icon rail, or expand it.
    pub(super) fn on_toggle_compact_sidebar(
        &mut self,
        _: &ToggleCompactSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_sidebar_compact(cx);
    }

    pub(super) fn request_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_visible && self.files_sidebar_motion.suspended {
            self.files_sidebar_motion.requested_at = Some(std::time::Instant::now());
            cx.notify();
        } else {
            self.toggle_sidebar(window, cx);
        }
    }

    pub(super) fn on_focus_pane_left(
        &mut self,
        _: &FocusPaneLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_neighbour(PaneDirection::Left, window, cx);
    }

    pub(super) fn on_focus_pane_right(
        &mut self,
        _: &FocusPaneRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_neighbour(PaneDirection::Right, window, cx);
    }

    pub(super) fn on_focus_pane_up(
        &mut self,
        _: &FocusPaneUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_neighbour(PaneDirection::Up, window, cx);
    }

    pub(super) fn on_focus_pane_down(
        &mut self,
        _: &FocusPaneDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_neighbour(PaneDirection::Down, window, cx);
    }

    pub(super) fn on_resize_pane_left(
        &mut self,
        _: &ResizePaneLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_pane(PaneDirection::Left, window, cx);
    }

    pub(super) fn on_resize_pane_right(
        &mut self,
        _: &ResizePaneRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_pane(PaneDirection::Right, window, cx);
    }

    pub(super) fn on_resize_pane_up(
        &mut self,
        _: &ResizePaneUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_pane(PaneDirection::Up, window, cx);
    }

    pub(super) fn on_resize_pane_down(
        &mut self,
        _: &ResizePaneDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_pane(PaneDirection::Down, window, cx);
    }

    pub(super) fn on_split_left(
        &mut self,
        _: &SplitLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split(SplitAxis::Horizontal, None, true, window, cx);
    }

    pub(super) fn on_split_up(&mut self, _: &SplitUp, window: &mut Window, cx: &mut Context<Self>) {
        self.split(SplitAxis::Vertical, None, true, window, cx);
    }

    pub(super) fn on_toggle_pane_mode(
        &mut self,
        _: &TogglePaneMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pane_mode = !self.pane_mode;
        if self.pane_mode {
            self.mark_card_with_keyboard(window, cx);
            self.pane_mode_focus.focus(window, cx);
        } else {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    pub(super) fn on_exit_pane_mode(
        &mut self,
        _: &ExitPaneMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pane_mode {
            self.pane_mode = false;
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    pub fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hiding = self.sidebar_visible;
        self.files_sidebar_motion
            .retarget(self.sidebar_visible, cx.reduce_motion());
        self.sidebar_visible = !self.sidebar_visible;
        if self.sidebar_visible {
            self.files_sidebar_motion.requested_at = Some(std::time::Instant::now());
        }
        self.files_sidebar_motion.suspended = false;
        if hiding {
            // Hiding the panel must not leave focus on an element that is no
            // longer rendered: with it gone, the dispatch path never reaches
            // the workspace and every shortcut dies. Hand focus back to the
            // active pane while the old focus is still on the dispatch tree.
            self.refocus_after_sidebar_hide(window, cx);
        }
        cx.emit(WorkspaceEvent::FilesVisibilityChanged(
            self.files_sidebar_visible(),
        ));
        self.schedule_save(cx);
        cx.notify();
    }

    /// When the right sidebar closes, move focus out of it (if it was inside
    /// any view the sidebar shows) to the active pane. The container's own
    /// focus handle covers every focusable child, present and future.
    fn refocus_after_sidebar_hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.right_sidebar_focus.contains_focused(window, cx) {
            self.focus_active(window, cx);
        }
    }

    /// Files and Git only poll while their shared view is visible.
    pub fn files_sidebar_visible(&self) -> bool {
        self.sidebar_visible
            && !self.sidebar_memory_active
            && !self.sidebar_history_active
            && !self.sidebar_agents_active
    }

    pub(super) fn on_open_providers(
        &mut self,
        _: &OpenProviders,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_providers(window, cx);
    }

    /// The file view's header ✕ asks to close the pane showing it.
    pub(super) fn on_close_viewer(
        &mut self,
        action: &CloseViewer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self
            .panes
            .iter()
            .find(|(_, pane)| pane.item.view.entity_id() == action.pane)
            .map(|(id, _)| *id)
        else {
            return;
        };
        self.close_pane(id, window, cx);
    }

    /// The Git pane's file row: what a commit changed in that file, placed
    /// like a preview.
    pub(super) fn on_open_commit_diff(
        &mut self,
        action: &OpenCommitDiff,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(factory) = PaneFactories::get(cx).commit_diff else {
            return;
        };
        let item = factory(action, window, cx);
        let id = self.file_pane(item, action.root.join(&action.path), cx);
        self.place_preview(id, window, cx);
    }

    /// A remote tab's change or commit file: its diff, read on its machine,
    /// placed like a preview. Keyed by no path of this computer's (its path
    /// there isn't one here), so it is never taken for a file here.
    pub(super) fn on_open_machine_diff(
        &mut self,
        action: &crate::features::remote::OpenDiff,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|cx| {
            crate::features::files::FileView::machine_diff(
                action.root.clone(),
                action.path.clone(),
                action.commit.clone(),
                window,
                cx,
            )
        });
        self.place_machine_pane(view, window, cx);
    }

    /// A remote tab's file from its Files: shown read-only, read on its
    /// machine, placed like a preview. Keyed by no path of this computer's,
    /// as [`Self::on_open_machine_diff`]'s pane.
    pub(super) fn on_open_machine_file(
        &mut self,
        action: &crate::features::remote::OpenFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|cx| {
            crate::features::files::FileView::machine_file(
                action.root.clone(),
                action.path.clone(),
                window,
                cx,
            )
        });
        self.place_machine_pane(view, window, cx);
    }

    /// Another machine's diff or file `view` as a pane placed like a
    /// preview, with nothing to save.
    fn place_machine_pane(
        &mut self,
        view: Entity<crate::features::files::FileView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title_view = view.clone();
        let item = PaneItem {
            kind: PaneKind::File,
            focus: view.focus_handle(cx),
            view: view.into(),
            title: Rc::new(move |cx: &App| title_view.read(cx).title()),
            unsaved: None,
        };
        let id = self.register_built_pane(item, self.root(), None, cx);
        self.place_preview(id, window, cx);
    }

    /// A new agent tab in `cwd` that starts with `prompt` (Explain with the
    /// agent, in the Git pane).
    pub(super) fn on_ask_agent(
        &mut self,
        action: &AskAgent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_tab(
            PaneKind::Agent,
            action.cwd.clone(),
            Some(action.prompt.clone()),
            None,
            window,
            cx,
        );
    }

    /// A terminal beside the focused pane, in `cwd`.
    pub(super) fn on_open_terminal_at(
        &mut self,
        action: &OpenTerminalAt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tile(Some((PaneKind::Terminal, action.cwd.clone())), window, cx);
    }

    /// A terminal beside the focused pane, on another machine in `cwd`
    /// there, as a remote tab's new terminal opens; or why it can't.
    pub(super) fn on_open_machine_terminal(
        &mut self,
        action: &crate::features::remote::OpenTerminal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = crate::features::remote::terminal_machine(&action.machine, &action.name, cx)
            .map(|_| action.cwd.clone());
        let beside = self.focused_pane();
        self.open_terminal_there(&action.machine, start, beside, window, cx);
    }

    pub(super) fn on_close_overlay(
        &mut self,
        _: &CloseOverlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay.is_some() {
            self.dismiss_overlay(window, cx);
        } else if let Some(session) = self.agents_overlay_session(cx) {
            session.update(cx, |session, cx| session.close_agents_panel(cx));
            self.focus_active(window, cx);
            self.escape_closed_over_active(cx);
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    /// Close the open screen, unless an install running in it keeps it
    /// until it ends.
    fn dismiss_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let busy = match &self.overlay {
            None => return,
            Some((Overlay::Onboarding(view), _)) => view.read(cx).busy(),
            Some((Overlay::Welcome(view), _)) => view.read(cx).busy(cx),
            Some(_) => false,
        };
        if !busy {
            self.close_overlay(window, cx);
        }
    }

    /// An Esc pressed while a screen is open belongs to the screen, whichever
    /// part of it handles it (the workspace's CloseOverlay, the palette's or
    /// the explorer's own keys): when it closed the screen, as the focused
    /// agent pane gets the keyboard back, that Esc's repeats and a quick
    /// second press don't reach it (#1179). An Esc the screen keeps (a menu
    /// in it, a busy install) leaves the agent alone. Checked once the
    /// keystroke and the events it set off have run.
    pub(super) fn escape_over_screen(&self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        if self.overlay.is_some() && keystroke.key == "escape" && !keystroke.modifiers.modified() {
            // Effects run in order: the first defer comes before the
            // palette's or explorer's Close the keystroke set off, so it
            // queues the check behind them, still before the next key.
            let this = cx.weak_entity();
            cx.defer(move |cx| {
                cx.defer(move |cx| {
                    let _ = this.update(cx, |this, cx| {
                        if this.overlay.is_none() {
                            this.escape_closed_over_active(cx);
                        }
                    });
                });
            });
        }
    }

    /// The Esc that closed something over the focused agent pane must not
    /// reach it as it gets the keyboard back (#1179).
    fn escape_closed_over_active(&self, cx: &mut Context<Self>) {
        let session = self
            .focused_pane()
            .and_then(|id| self.panes.get(&id))
            .and_then(|pane| pane.session.clone());
        if let Some(session) = session {
            session.update(cx, |session, _| session.escape_closed_over());
        }
    }

    pub(super) fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let retry = match &self.overlay {
            Some((Overlay::Onboarding(view), _)) => view.read(cx).usable(),
            Some((Overlay::Welcome(view), _)) => view.read(cx).usable(cx),
            _ => false,
        };
        self.overlay = None;
        if retry {
            self.retry_failed_sessions(window, cx);
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn on_open_sessions(
        &mut self,
        _: &OpenSessions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_sessions(window, cx);
    }

    pub(super) fn on_open_palette(
        &mut self,
        _: &OpenPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_palette(Category::All, window, cx);
    }

    /// ⌘, (Ctrl+, elsewhere): Configuration, or closes it when it's open.
    pub(super) fn on_open_settings(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.overlay, Some((Overlay::Settings(_), _))) {
            self.close_overlay(window, cx);
        } else {
            self.open_settings(window, cx);
        }
    }

    pub(super) fn on_open_explorer(
        &mut self,
        _: &OpenExplorer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_explorer(window, cx);
    }

    pub(super) fn on_open_workspaces(
        &mut self,
        _: &OpenWorkspaces,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_palette(Category::Workspaces, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{
        Action, Entity, FocusHandle, KeyBinding, Keystroke, TestAppContext, VisualTestContext,
    };

    use super::super::last_tab::tests::tracked_panes;
    use super::super::render::tests::drawn_workspaces;
    use super::super::tab_panel::tests::space_with;
    use super::super::{
        ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
        ActivateTab7, ActivateTab8, ActivateTab9, ClosePane, CloseTab, ExitPaneMode, FocusChanges,
        FocusComposer, FocusFiles, FocusNextPane, FocusPaneDown, FocusPaneLeft, FocusPaneRight,
        FocusPaneUp, FocusPrevPane, GoToWorkspace1, GoToWorkspace2, GoToWorkspace3, GoToWorkspace4,
        GoToWorkspace5, GoToWorkspace6, GoToWorkspace7, GoToWorkspace8, GoToWorkspace9,
        NewCanvasTab, NewTerminalPane, NewTerminalTab, NextAgent, NextTab, NextWorkspace,
        PrevAgent, PrevTab, PrevWorkspace, ReopenClosed, ResizePaneDown, ResizePaneLeft,
        ResizePaneRight, ResizePaneUp, SplitAxis, SplitDown, SplitLeft, SplitRight, SplitUp,
        TabLayout, TilePane, ToggleCompactSidebar, TogglePaneMode, TogglePaneZoom, ToggleSidebar,
        Workspace,
    };
    use super::super::{Category, CloseOverlay, PaneKind, SavedPane, Space, leader};
    use crate::features::workspaces::SavedState;

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    }

    /// Workspace A with three tabs, the middle one shown and split into two
    /// terminals (the right one has the keyboard), and workspace B with one
    /// tab; tabs drawn vertically.
    fn workspace(cx: &mut TestAppContext) -> (Entity<Workspace>, VisualTestContext) {
        let spaces = vec![space_with("A", &[1, 2, 3]), space_with("B", &[4])];
        let (workspace, mut cx) = drawn_workspaces(cx, spaces, 0, 1000., 1.);
        tracked_panes(&mut cx);
        cx.update(|window, cx| {
            window.activate_window();
            workspace.update(cx, |ws, cx| {
                ws.set_tab_layout(TabLayout::Vertical, cx);
                ws.activate(1, window, cx);
                ws.split(SplitAxis::Horizontal, None, false, window, cx);
            })
        });
        draw(&mut cx);
        (workspace, cx)
    }

    /// Everything a shortcut can change: the saved layout (workspaces, tabs,
    /// panes, sidebars), pane mode, the open screen and who has the keyboard.
    fn state(
        workspace: &Entity<Workspace>,
        cx: &mut VisualTestContext,
    ) -> (SavedState, bool, bool, Option<FocusHandle>) {
        cx.update(|window, cx| {
            let ws = workspace.read(cx);
            (
                ws.snapshot(cx),
                ws.pane_mode,
                ws.overlay.is_some(),
                window.focused(cx),
            )
        })
    }

    fn open_screen(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.open_docs(window, cx)));
        draw(cx);
        cx.update(|window, cx| {
            let ws = workspace.read(cx);
            assert!(ws.overlay.is_some() && ws.focus.is_focused(window));
        });
    }

    fn dispatch(action: &dyn Action, cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.dispatch_action(action.boxed_clone(), cx));
        draw(cx);
    }

    /// The workspace's shortcuts that act on what a screen covers. New agent
    /// tabs and panes are left out: they would start an agent here.
    fn background_shortcuts() -> Vec<Box<dyn Action>> {
        vec![
            Box::new(NewTerminalTab),
            Box::new(NewCanvasTab),
            Box::new(CloseTab),
            Box::new(NextTab),
            Box::new(PrevTab),
            Box::new(ActivateTab1),
            Box::new(ActivateTab2),
            Box::new(ActivateTab3),
            Box::new(ActivateTab4),
            Box::new(ActivateTab5),
            Box::new(ActivateTab6),
            Box::new(ActivateTab7),
            Box::new(ActivateTab8),
            Box::new(ActivateTab9),
            Box::new(NextWorkspace),
            Box::new(PrevWorkspace),
            Box::new(GoToWorkspace1),
            Box::new(GoToWorkspace2),
            Box::new(GoToWorkspace3),
            Box::new(GoToWorkspace4),
            Box::new(GoToWorkspace5),
            Box::new(GoToWorkspace6),
            Box::new(GoToWorkspace7),
            Box::new(GoToWorkspace8),
            Box::new(GoToWorkspace9),
            Box::new(NextAgent),
            Box::new(PrevAgent),
            Box::new(FocusComposer),
            Box::new(FocusFiles),
            Box::new(FocusChanges),
            Box::new(SplitRight),
            Box::new(TilePane),
            Box::new(TogglePaneZoom),
            Box::new(SplitDown),
            Box::new(NewTerminalPane),
            Box::new(ReopenClosed),
            Box::new(FocusNextPane),
            Box::new(FocusPrevPane),
            Box::new(ToggleSidebar),
            Box::new(ToggleCompactSidebar),
            Box::new(FocusPaneLeft),
            Box::new(FocusPaneRight),
            Box::new(FocusPaneUp),
            Box::new(FocusPaneDown),
            Box::new(ResizePaneLeft),
            Box::new(ResizePaneRight),
            Box::new(ResizePaneUp),
            Box::new(ResizePaneDown),
            Box::new(SplitLeft),
            Box::new(SplitUp),
            Box::new(TogglePaneMode),
            Box::new(ExitPaneMode),
        ]
    }

    /// #1179: with a screen open, a shortcut that acts on what it covers
    /// does nothing: the tabs, panes, workspaces and sidebars stay as they
    /// were, the screen stays open and keeps the keyboard.
    #[gpui_kit::test]
    fn background_shortcuts_do_nothing_under_a_screen(cx: &mut TestAppContext) {
        for action in background_shortcuts() {
            let (workspace, mut cx) = workspace(cx);
            open_screen(&workspace, &mut cx);
            let before = state(&workspace, &mut cx);
            dispatch(action.as_ref(), &mut cx);
            assert_eq!(
                state(&workspace, &mut cx),
                before,
                "{} acted behind the screen",
                action.name()
            );
        }
    }

    /// With no screen open the same shortcuts still act. Each one listed here
    /// changes something in [`workspace`]'s layout; the others have nothing
    /// to act on there (one agent-less workspace, no closed pane, ...).
    #[gpui_kit::test]
    fn background_shortcuts_still_act_with_no_screen(cx: &mut TestAppContext) {
        let acting: Vec<Box<dyn Action>> = vec![
            Box::new(NewTerminalTab),
            Box::new(CloseTab),
            Box::new(NextTab),
            Box::new(PrevTab),
            Box::new(ActivateTab1),
            Box::new(ActivateTab3),
            Box::new(ActivateTab9),
            Box::new(NextWorkspace),
            Box::new(PrevWorkspace),
            Box::new(GoToWorkspace2),
            Box::new(GoToWorkspace9),
            Box::new(FocusFiles),
            Box::new(FocusChanges),
            Box::new(SplitRight),
            Box::new(TilePane),
            Box::new(SplitDown),
            Box::new(NewTerminalPane),
            Box::new(ClosePane),
            Box::new(FocusNextPane),
            Box::new(FocusPrevPane),
            Box::new(ToggleSidebar),
            Box::new(ToggleCompactSidebar),
            Box::new(FocusPaneLeft),
            Box::new(ResizePaneLeft),
            Box::new(ResizePaneRight),
            Box::new(SplitLeft),
            Box::new(SplitUp),
            Box::new(TogglePaneMode),
        ];
        for action in acting {
            let (workspace, mut cx) = workspace(cx);
            let before = state(&workspace, &mut cx);
            dispatch(action.as_ref(), &mut cx);
            assert_ne!(
                state(&workspace, &mut cx),
                before,
                "{} did nothing with no screen open",
                action.name()
            );
        }
    }

    /// #1179: ⌘W with a screen open closes the screen, as Esc does, and
    /// never the pane behind it, which gets the keyboard back. With no
    /// screen open it closes the focused pane, as before.
    #[gpui_kit::test]
    fn close_pane_closes_the_screen_and_keeps_the_pane(cx: &mut TestAppContext) {
        let (workspace, mut cx) = workspace(cx);
        cx.update(|_, cx| cx.bind_keys([KeyBinding::new("cmd-w", ClosePane, None)]));
        let (panes, focused) = cx.update(|_, cx| {
            let ws = workspace.read(cx);
            (ws.tab().unwrap().leaves(), ws.focused_pane().unwrap())
        });
        assert_eq!(panes.len(), 2);
        open_screen(&workspace, &mut cx);

        cx.simulate_keystrokes("cmd-w");
        draw(&mut cx);
        cx.update(|window, cx| {
            let ws = workspace.read(cx);
            assert!(ws.overlay.is_none(), "⌘W closed the screen");
            assert_eq!(ws.tab().unwrap().leaves(), panes, "and no pane");
            assert!(ws.panes[&focused].item.focus.is_focused(window));
        });

        cx.simulate_keystrokes("cmd-w");
        draw(&mut cx);
        cx.update(|_, cx| {
            let ws = workspace.read(cx);
            assert_eq!(ws.tab().unwrap().leaves().len(), 1, "⌘W closed the pane");
            assert!(!ws.panes.contains_key(&focused));
        });
    }

    /// #1179: showing a pane or a tab behind an open screen (a notification's
    /// Reveal, an agent's command, a workspace switch) never takes the
    /// keyboard from the screen; closing the screen hands it to the pane
    /// shown then.
    #[gpui_kit::test]
    fn showing_a_pane_behind_a_screen_keeps_its_keyboard(cx: &mut TestAppContext) {
        let (workspace, mut cx) = workspace(cx);
        let left = cx.update(|_, cx| workspace.read(cx).tab().unwrap().leaves()[0]);
        open_screen(&workspace, &mut cx);
        let screen_keeps_it = |cx: &mut VisualTestContext, what: &str| {
            cx.update(|window, cx| {
                let ws = workspace.read(cx);
                assert!(ws.overlay.is_some(), "{what}: the screen is open");
                assert!(ws.focus.is_focused(window), "{what} took the keyboard");
            });
        };
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.reveal_pane(left, window, cx)));
        screen_keeps_it(&mut cx, "reveal_pane");
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.activate(0, window, cx)));
        screen_keeps_it(&mut cx, "activate");
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.switch_workspace(1, window, cx)));
        screen_keeps_it(&mut cx, "switch_workspace");
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.switch_workspace(0, window, cx)));
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.focus_pane(left, window, cx)));
        screen_keeps_it(&mut cx, "focus_pane");

        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.close_overlay(window, cx)));
        draw(&mut cx);
        cx.update(|window, cx| {
            let ws = workspace.read(cx);
            let shown = ws.focused_pane().unwrap();
            assert!(ws.panes[&shown].item.focus.is_focused(window));
        });
        // With no screen, showing a pane hands it the keyboard, as before.
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.activate(1, window, cx)));
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| ws.reveal_pane(left, window, cx));
            let ws = workspace.read(cx);
            assert!(ws.panes[&left].item.focus.is_focused(window));
        });
    }

    /// One agent tab, focused, with the app's Esc binding and the
    /// workspace's keystroke interceptor. Its folder is gone, so no backend
    /// starts.
    fn agent_workspace(cx: &mut TestAppContext) -> (Entity<Workspace>, VisualTestContext) {
        let saved = SavedPane {
            kind: PaneKind::Agent,
            cwd: std::env::temp_dir().join(format!("gs-escape-gone-{}", std::process::id())),
            path: None,
            session: None,
            title: None,
            served: None,
        };
        let space = Space::new("A".into(), std::env::temp_dir());
        let (workspace, mut cx) = drawn_workspaces(cx, vec![space], 0, 1000., 1.);
        cx.update(|window, cx| {
            window.activate_window();
            cx.bind_keys([KeyBinding::new(
                "escape",
                CloseOverlay,
                Some("GentleWorkspace"),
            )]);
            workspace.update(cx, |ws, cx| {
                leader::watch_leader_keys(cx.weak_entity(), cx).detach();
                let pane = ws.restore_pane_in_space(0, &saved, window, cx).unwrap();
                ws.push_pane_tab(pane, window, cx);
            });
        });
        draw(&mut cx);
        assert_eq!(escape_marks(&workspace, &mut cx), (false, false));
        (workspace, cx)
    }

    /// The agent's Esc marks: (held, closed something over it).
    fn escape_marks(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> (bool, bool) {
        cx.update(|_, cx| {
            let session = workspace.read(cx).active_session().unwrap();
            session.read(cx).escape_marks()
        })
    }

    fn screen_open(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> bool {
        cx.update(|_, cx| workspace.read(cx).overlay.is_some())
    }

    /// #1179: the Esc that closes the palette or the explorer, through their
    /// own keys, settles the agent behind them: its repeats and a quick
    /// second press don't cancel the agent's question.
    #[gpui_kit::test]
    fn an_esc_that_closes_a_screen_settles_the_agent(cx: &mut TestAppContext) {
        type Open = fn(&mut Workspace, &mut gpui_kit::Window, &mut gpui_kit::Context<Workspace>);
        let screens: [(&str, Open); 2] = [
            ("palette", |ws, window, cx| {
                ws.open_palette(Category::All, window, cx)
            }),
            ("explorer", |ws, window, cx| ws.open_explorer(window, cx)),
        ];
        for (name, open) in screens {
            let (workspace, mut cx) = agent_workspace(cx);
            cx.update(|window, cx| workspace.update(cx, |ws, cx| open(ws, window, cx)));
            draw(&mut cx);
            assert!(screen_open(&workspace, &mut cx), "{name} open");
            cx.simulate_keystrokes("escape");
            draw(&mut cx);
            assert!(!screen_open(&workspace, &mut cx), "Esc closed the {name}");
            assert_eq!(
                escape_marks(&workspace, &mut cx),
                (true, true),
                "the {name}'s Esc settled the agent"
            );
        }
    }

    /// A screen closed with no Esc (a command, a click) leaves the agent's
    /// next Esc alone.
    #[gpui_kit::test]
    fn a_screen_closed_without_esc_leaves_the_agent_alone(cx: &mut TestAppContext) {
        let (workspace, mut cx) = agent_workspace(cx);
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.open_docs(window, cx)));
        draw(&mut cx);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| ws.on_close_overlay(&CloseOverlay, window, cx))
        });
        draw(&mut cx);
        assert!(!screen_open(&workspace, &mut cx));
        assert_eq!(escape_marks(&workspace, &mut cx), (false, false));
    }

    /// #1179: an Esc a screen keeps for itself (Profiles' model menu and
    /// Settings' shortcut capture take it ahead of the workspace's Esc, as
    /// this stand-in does) leaves the agent alone, even once the screen
    /// closes some other way: its next Esc still answers the question.
    #[gpui_kit::test]
    fn an_esc_that_keeps_the_screen_leaves_the_agent_alone(cx: &mut TestAppContext) {
        let (workspace, mut cx) = agent_workspace(cx);
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.open_docs(window, cx)));
        draw(&mut cx);
        let escape = Keystroke::parse("escape").unwrap();
        let menu = cx.update(|_, cx| {
            cx.intercept_keystrokes(move |event, _, cx| {
                if event.keystroke == escape {
                    cx.stop_propagation();
                }
            })
        });
        cx.simulate_keystrokes("escape");
        draw(&mut cx);
        drop(menu);
        assert!(screen_open(&workspace, &mut cx), "the screen kept its Esc");
        assert_eq!(escape_marks(&workspace, &mut cx), (false, false));
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.close_overlay(window, cx)));
        draw(&mut cx);
        assert_eq!(escape_marks(&workspace, &mut cx), (false, false));
    }
}
