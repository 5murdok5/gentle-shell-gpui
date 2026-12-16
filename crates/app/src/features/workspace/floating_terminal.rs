//! One local terminal per window. Visibility and PTY lifetime are separate:
//! the workspace retains the view while it isn't mounted in the render tree.

use super::*;
use crate::features::terminal::{TerminalEvent, TerminalView};
use crate::shared::button::ActionButton;

pub(super) struct FloatingTerminal {
    pub(super) view: Entity<TerminalView>,
    /// Present while shown: the exact control to return to on dismissal.
    return_to: Option<FocusHandle>,
    _subscription: Subscription,
}

impl Workspace {
    pub(crate) fn floating_terminal_visible(&self) -> bool {
        self.floating_terminal
            .as_ref()
            .is_some_and(|f| f.return_to.is_some())
    }

    /// A launcher is about to reveal and focus its destination. Drop only
    /// the presentation, without restoring stale focus or stopping the PTY.
    pub(crate) fn dismiss_floating_terminal(&mut self, cx: &mut Context<Self>) {
        if let Some(float) = self.floating_terminal.as_mut()
            && float.return_to.take().is_some()
        {
            // A spawn error has no session to keep. Retry on the next open.
            if !float.view.read(cx).has_pty() {
                self.floating_terminal = None;
            }
            cx.notify();
        }
    }

    fn hide_floating_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(float) = &self.floating_terminal else {
            return;
        };
        let Some(origin) = float.return_to.clone() else {
            return;
        };
        // A later dialog or launch may already own the keyboard.
        if float.view.focus_handle(cx).is_focused(window) {
            if window.is_action_available_in(&OpenPalette, &origin, cx) {
                origin.focus(window, cx);
            } else if self.overlay.is_some() {
                self.focus.focus(window, cx);
            } else {
                self.focus_active(window, cx);
            }
        }
        self.dismiss_floating_terminal(cx);
    }

    pub(super) fn on_toggle_floating_terminal(
        &mut self,
        _: &ToggleFloatingTerminal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.floating_terminal_visible() {
            self.hide_floating_terminal(window, cx);
            return;
        }
        if window.has_active_dialog(cx) || window.has_active_sheet(cx) {
            return;
        }
        self.close_popups(window, cx);
        self.cancel_leader(window, cx);
        self.sync_pane_mode(true, window, cx);
        self.sync_tab_list(false, window, cx);
        if self.floating_terminal.is_none() {
            let cwd = self.active_cwd(cx);
            let view = cx.new(|cx| TerminalView::new_local(cwd, window, cx));
            let subscription =
                cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
                    // The floating shell moves no pane's folder.
                    TerminalEvent::TitleChanged | TerminalEvent::ShellWrote => {}
                    TerminalEvent::CloseRequested => this.hide_floating_terminal(window, cx),
                    TerminalEvent::Exited => {
                        this.hide_floating_terminal(window, cx);
                        this.floating_terminal = None;
                        cx.notify();
                    }
                });
            self.floating_terminal = Some(FloatingTerminal {
                view,
                return_to: None,
                _subscription: subscription,
            });
        }
        let float = self.floating_terminal.as_mut().unwrap();
        float.return_to = Some(window.focused(cx).unwrap_or_else(|| self.focus.clone()));
        crate::features::browser::reclaim_keyboard(window);
        float.view.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(super) fn render_floating_terminal(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let float = self
            .floating_terminal
            .as_ref()
            .filter(|f| f.return_to.is_some())?;
        let (backdrop, _) = ui::screen(None);
        Some(
            backdrop.occlude().p_3().child(
                div()
                    .debug_selector(|| "floating-terminal".into())
                    .relative()
                    .w_full()
                    .max_w(rems(44.))
                    .h(relative(0.45))
                    .rounded_xl()
                    .border_1()
                    .border_color(crate::shared::panel_borders::edge(cx))
                    // Solid like menus and screens: the app's transparency
                    // would let the dimmed workspace bleed through the text.
                    .bg(ui::popover_bg())
                    .overflow_hidden()
                    .pr_8()
                    .child(float.view.clone())
                    .child(
                        div()
                            .debug_selector(|| "floating-terminal-hide".into())
                            .absolute()
                            .top_1()
                            .right_1()
                            .child(
                                ActionButton::new("hide-floating-terminal")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::Minus))
                                    .tooltip(ui::with_action_keys(
                                        &language::text(cx, "workspace.floating_terminal.hide"),
                                        &ToggleFloatingTerminal,
                                        None,
                                        cx,
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.hide_floating_terminal(window, cx)
                                    })),
                            ),
                    ),
            ),
        )
    }
}
