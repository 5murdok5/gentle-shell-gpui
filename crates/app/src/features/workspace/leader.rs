//! The ⌃Space leader: once the prefix is pressed it owns the sequence,
//! whatever view had focus (terminal, composer, Files, Changes, the canvas),
//! so a lone ⌃Space waits for the next key instead of timing out into that
//! view. The leader wins over a key of the focused view with the same keys
//! (text fields bind `ctrl-a`); pressing it twice runs that key's action, or
//! in a terminal sends the leader keystroke to the shell.
//! Esc cancels and gives focus back exactly as it was.

use super::*;
use crate::app::{leader, matches_leader, stroke_string as keystroke_string};
use crate::features::terminal;

/// Holds the leader's keystrokes and the key context they were started in,
/// independently of GPUI's timed pending input (which would replay the prefix
/// into a terminal after ~1 s).
pub(super) struct LeaderSelection {
    input: Vec<Keystroke>,
    context: Vec<KeyContext>,
}

pub(super) enum Choice {
    Keep,
    Cancel,
    Dispatch(Box<dyn Action>),
}

/// The window's keystroke interceptor: a leader pressed with no overlay open
/// and outside pane mode starts the guide, whatever has focus. An Esc pressed
/// while a screen is open is the screen's, whichever part of it handles it.
pub(super) fn watch_leader_keys(weak: WeakEntity<Workspace>, cx: &mut App) -> Subscription {
    cx.intercept_keystrokes(move |event, window, cx| {
        let _ = weak.update(cx, |this, cx| {
            this.escape_over_screen(&event.keystroke, cx);
            this.leader_key(&event.keystroke, window, cx)
        });
    })
}

impl LeaderSelection {
    fn start(
        key: &Keystroke,
        leader: &str,
        context: Vec<KeyContext>,
        map: &Keymap,
    ) -> Option<Self> {
        if !matches_leader(key, leader) {
            return None;
        }
        let input = vec![key.clone()];
        let (_, pending) = map.bindings_for_input(&input, &context);
        pending.then_some(Self { input, context })
    }

    fn choose(&mut self, key: &Keystroke, map: &Keymap) -> Choice {
        if keystroke_string(key) == "escape" {
            return Choice::Cancel;
        }
        self.input.push(key.clone());
        let (bindings, pending) = map.bindings_for_input(&self.input, &self.context);
        if pending {
            return Choice::Keep;
        }
        if let Some(binding) = bindings.first() {
            return Choice::Dispatch(binding.action().boxed_clone());
        }
        self.input.pop();
        // The leader twice: what the leader alone runs in the view it
        // started from. A terminal encodes its keys itself, without a
        // binding, so it gets the leader keystroke to send to the shell.
        if self.input.len() == 1 && keystroke_string(&self.input[0]) == keystroke_string(key) {
            let (bindings, _) = map.bindings_for_input(&self.input, &self.context);
            if let Some(binding) = bindings.first() {
                return Choice::Dispatch(binding.action().boxed_clone());
            }
            if self
                .context
                .iter()
                .any(|c| c.contains(terminal::KEY_CONTEXT))
            {
                return Choice::Dispatch(Box::new(terminal::SendKeystroke(key.clone())));
            }
        }
        Choice::Keep
    }

    /// The which-key panel for the keys pressed so far.
    pub(super) fn hint(&self, map: &Keymap) -> Option<which_key::WhichKey> {
        which_key::sequence_hint(&self.input, &self.context, map)
    }
}

impl Workspace {
    /// Ends the guide. Esc and a choice both call this: `origin` (where focus
    /// was when the leader was pressed) takes it back, with no other change to
    /// that view, or the active pane when nothing was focused.
    pub(super) fn cancel_leader(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((origin, _)) = self.leader.take() {
            if self.pane_mode_focus.is_focused(window) {
                match origin {
                    Some(origin) => origin.focus(window, cx),
                    None => self.focus_active(window, cx),
                }
            }
            cx.notify();
        }
    }

    /// Native page focus is independent of GPUI's last focused editor. The
    /// leader pressed in a page starts from its *card*: the card takes GPUI
    /// focus, so the choice resolves in the card's real key context (user
    /// bindings with a context included) and Esc or the action returns there.
    #[cfg(any(target_os = "macos", test))]
    pub(super) fn start_browser_leader(
        &mut self,
        panel: &Entity<crate::features::browser::BrowserPanel>,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.leader.is_some() || self.pane_mode || self.overlay.is_some() {
            return false;
        }
        window.focus(&panel.read(cx).focus_handle(cx), cx);
        self.start_leader(key, window, cx)
    }

    pub(super) fn leader_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A choice for a pending leader, from the focus the guide parked on.
        if self.pane_mode_focus.is_focused(window)
            && let Some((_, selection)) = self.leader.as_mut()
        {
            let choice = selection.choose(key, &cx.key_bindings().borrow());
            match choice {
                Choice::Keep => cx.notify(),
                Choice::Cancel => self.cancel_leader(window, cx),
                Choice::Dispatch(action) => {
                    // Restore the original focus/scope before dispatch; an
                    // action may move focus elsewhere.
                    self.cancel_leader(window, cx);
                    // Parking focus can dismiss the workspace rename field.
                    // Its handle survives, but the action can no longer reach
                    // the empty workspace through it.
                    if self.tab().is_none()
                        && !window.is_action_available(action.as_ref(), cx)
                        && window.is_action_available_in(action.as_ref(), &self.focus, cx)
                    {
                        self.focus.focus(window, cx);
                    }
                    window.dispatch_action(action, cx);
                }
            }
            cx.stop_propagation();
            return;
        }
        if self.start_leader(key, window, cx) {
            cx.stop_propagation();
        }
    }

    fn start_leader(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.leader.is_some()
            || self.pane_mode
            || self.overlay.is_some()
            || self.floating_terminal_visible()
            || window.has_pending_keystrokes()
        {
            return false;
        }
        // `"leader": null`: the keystroke reaches the focused view untouched.
        let Some(prefix) = leader(cx) else {
            return false;
        };
        let Some(selection) = LeaderSelection::start(
            key,
            &prefix,
            window.context_stack(),
            &cx.key_bindings().borrow(),
        ) else {
            return false;
        };
        self.leader = Some((window.focused(cx), selection));
        self.pane_mode_focus.focus(window, cx);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Choice, LeaderSelection};
    use gentle_core::keymap::DEFAULT_LEADER;
    use gpui_kit::{Action as _, KeyBinding, Keymap, Keystroke, TestAppContext};

    /// The guide ignores GPUI's elapsed pending timeout: a choice after three
    /// seconds still dispatches, and only the configured prefix starts it.
    #[gpui::test]
    fn leader_guide_ignores_elapsed_timeout_and_resolves_the_choice(_cx: &mut TestAppContext) {
        let map = Keymap::new(vec![KeyBinding::new(
            "ctrl-a f",
            crate::features::workspace::FocusFiles,
            None,
        )]);
        let prefix = Keystroke::parse("ctrl-a").unwrap();
        assert!(LeaderSelection::start(&prefix, DEFAULT_LEADER, vec![], &map).is_none());
        let mut selection = LeaderSelection::start(&prefix, "ctrl-a", vec![], &map).unwrap();
        let Choice::Dispatch(action) = selection.choose(&Keystroke::parse("f").unwrap(), &map)
        else {
            panic!("the choice must dispatch");
        };
        assert_eq!(action.name(), crate::features::workspace::FocusFiles.name());
    }

    /// Esc cancels, and an unknown key neither leaks nor dispatches.
    #[gpui::test]
    fn leader_guide_cancels_on_escape_and_keeps_unknown_keys(_cx: &mut TestAppContext) {
        let map = Keymap::new(vec![KeyBinding::new(
            "ctrl-space h",
            crate::features::workspace::FocusPaneLeft,
            None,
        )]);
        let prefix = Keystroke::parse("ctrl-space").unwrap();
        let mut selection = LeaderSelection::start(&prefix, DEFAULT_LEADER, vec![], &map).unwrap();
        assert!(matches!(
            selection.choose(&Keystroke::parse("z").unwrap(), &map),
            Choice::Keep
        ));
        let mut selection = LeaderSelection::start(&prefix, DEFAULT_LEADER, vec![], &map).unwrap();
        assert!(matches!(
            selection.choose(&Keystroke::parse("escape").unwrap(), &map),
            Choice::Cancel
        ));
    }

    /// A configured leader matches however the platform reports the modifier
    /// order: `alt-ctrl-a` in the file starts from a keystroke reported
    /// `ctrl-alt-a`, and a function modifier is spelled `fn-` on both sides.
    #[gpui::test]
    fn configured_leader_matches_reordered_modifiers(_cx: &mut TestAppContext) {
        let map = Keymap::new(vec![KeyBinding::new(
            "ctrl-alt-a f",
            crate::features::workspace::FocusFiles,
            None,
        )]);
        // `Keystroke::unparse` reports ctrl before alt; the file wrote alt
        // first. The two spell the same chord.
        let prefix = Keystroke::parse("ctrl-alt-a").unwrap();
        assert!(
            LeaderSelection::start(&prefix, "alt-ctrl-a", vec![], &map).is_some(),
            "a reordered configured prefix must start the guide"
        );
        // The `fn` modifier is part of the keystroke, not dropped.
        let fn_prefix = Keystroke {
            modifiers: gpui_kit::Modifiers {
                function: true,
                ..Default::default()
            },
            key: "a".into(),
            key_char: None,
        };
        let fn_map = Keymap::new(vec![KeyBinding::new(
            "fn-a f",
            crate::features::workspace::FocusFiles,
            None,
        )]);
        assert!(
            LeaderSelection::start(&fn_prefix, "fn-a", vec![], &fn_map).is_some(),
            "a function modifier must be formatted and matched"
        );
    }

    /// A leader a text field also binds (`ctrl-a` moves to line start) still
    /// starts the guide there; its keys dispatch, and the leader pressed again
    /// runs the field's own action.
    #[gpui::test]
    fn leader_wins_over_a_text_field_key_and_twice_runs_it(_cx: &mut TestAppContext) {
        use crate::features::workspace::{ClosePane, FocusComposer};
        use gpui_kit::KeyContext;

        let map = Keymap::new(vec![
            KeyBinding::new("ctrl-a", FocusComposer, Some("Input")),
            KeyBinding::new("ctrl-a q", ClosePane, None),
        ]);
        let context = vec![
            KeyContext::parse("GentleWorkspace").unwrap(),
            KeyContext::parse("Input").unwrap(),
        ];
        let prefix = Keystroke::parse("ctrl-a").unwrap();
        let mut selection =
            LeaderSelection::start(&prefix, "ctrl-a", context.clone(), &map).unwrap();
        let Choice::Dispatch(action) = selection.choose(&Keystroke::parse("q").unwrap(), &map)
        else {
            panic!("the leader key must dispatch");
        };
        assert_eq!(action.name(), ClosePane.name());
        let mut selection = LeaderSelection::start(&prefix, "ctrl-a", context, &map).unwrap();
        let Choice::Dispatch(action) = selection.choose(&prefix, &map) else {
            panic!("the leader twice must run the field's action");
        };
        assert_eq!(action.name(), FocusComposer.name());
    }

    /// A terminal encodes its keys itself (no binding for the leader there):
    /// the leader pressed twice sends the terminal the leader keystroke, so
    /// ⌃Space ⌃Space is NUL and a `ctrl-a` leader still reaches the shell as
    /// ⌃A. Another view with no key of its own keeps the guide waiting.
    #[gpui::test]
    fn leader_twice_in_a_terminal_sends_the_leader_keystroke(_cx: &mut TestAppContext) {
        use crate::features::terminal::{KEY_CONTEXT, SendKeystroke};
        use crate::features::workspace::FocusPaneLeft;
        use gpui_kit::KeyContext;

        for (leader, keys) in [(DEFAULT_LEADER, "ctrl-space h"), ("ctrl-a", "ctrl-a h")] {
            let map = Keymap::new(vec![KeyBinding::new(keys, FocusPaneLeft, None)]);
            let workspace = KeyContext::parse("GentleWorkspace").unwrap();
            let terminal = vec![workspace.clone(), KeyContext::parse(KEY_CONTEXT).unwrap()];
            let prefix = Keystroke::parse(leader).unwrap();
            let mut selection = LeaderSelection::start(&prefix, leader, terminal, &map).unwrap();
            let Choice::Dispatch(action) = selection.choose(&prefix, &map) else {
                panic!("{leader} twice in a terminal must send the leader");
            };
            let sent = action
                .as_any()
                .downcast_ref::<SendKeystroke>()
                .unwrap_or_else(|| panic!("{leader}: dispatched {}", action.name()));
            assert!(sent.0 == prefix, "{leader}");

            let mut selection =
                LeaderSelection::start(&prefix, leader, vec![workspace], &map).unwrap();
            assert!(matches!(selection.choose(&prefix, &map), Choice::Keep));
        }
    }
}
