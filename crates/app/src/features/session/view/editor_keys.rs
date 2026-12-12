//! The composer's editing chords: Ctrl+U, Ctrl+K and Ctrl+C.

use gpui_kit::*;

use crate::features::session::SessionView;

impl SessionView {
    /// The composer's editing chords, ahead of the key bindings and the
    /// field itself: Ctrl+U deletes to the start of the line, Ctrl+K to its
    /// end, and Ctrl+C clears the composer — a press on an empty one falls
    /// through to [`SessionView::interrupt_key`], which stops the turn or
    /// closes the pane. Only plain Ctrl counts (⌘K stays the command
    /// palette off the composer), only while the composer is focused, and
    /// a selection is left to Copy.
    pub(in crate::features::session) fn composer_edit_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &keystroke.modifiers;
        let plain_ctrl = m.control && !(m.platform || m.alt || m.shift || m.function);
        if !plain_ctrl
            || !matches!(keystroke.key.as_str(), "u" | "k" | "c")
            || !self.composer.focus_handle(cx).is_focused(window)
        {
            return false;
        }
        let (text, caret) = {
            let state = self.composer.read(cx);
            let text = state.value().to_string();
            (text, state.cursor())
        };
        let caret = caret.min(text.len());
        match keystroke.key.as_str() {
            // The caret's line start; nothing before it on the line.
            "u" => {
                let start = text[..caret].rfind('\n').map_or(0, |at| at + 1);
                if start == caret {
                    return true; // Nothing to delete; the chord is still ours.
                }
                let text = format!("{}{}", &text[..start], &text[caret..]);
                self.set_composer_text(text, start, window, cx);
            }
            "k" => {
                let end = text[caret..].find('\n').map_or(text.len(), |at| caret + at);
                if end == caret {
                    return true;
                }
                let text = format!("{}{}", &text[..caret], &text[end..]);
                self.set_composer_text(text, caret, window, cx);
            }
            // Clear what is typed; an empty composer (or a selection to
            // copy) leaves the press to the interrupt.
            "c" => {
                if text.is_empty() || self.composer.read(cx).is_copyable() {
                    return false;
                }
                self.set_composer_text(String::new(), 0, window, cx);
            }
            _ => unreachable!("the chords were matched above"),
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui_kit::{Entity, Focusable, Keystroke, TestAppContext, VisualTestContext};

    use crate::features::session::SessionView;

    /// A folder for a test's tab, named after the test so two tests never
    /// share one.
    fn folder(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gs-editor-keys-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A tab rooted at `cwd`, in a headless window that never starts a
    /// backend.
    fn tab(cx: &mut TestAppContext, cwd: PathBuf) -> (Entity<SessionView>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        cx.add_window_view(|window, cx| {
            let mut view = SessionView::new(cwd, None, window, cx, false);
            view.backend.started = true;
            view
        })
    }

    /// Put `text` in the composer with the caret at byte `caret`, focused as
    /// typing it would leave it.
    fn type_now(view: &Entity<SessionView>, cx: &mut VisualTestContext, text: &str, caret: usize) {
        view.update_in(cx, |view, window, cx| {
            view.composer.update(cx, |state, cx| {
                state.focus(window, cx);
                state.set_value(text, window, cx);
                state.set_selected_range(caret..caret, cx);
            });
        });
    }

    /// A key dispatched as it is pressed.
    fn press(cx: &mut VisualTestContext, key: &str) {
        let keystroke = cx
            .update(|_, cx| Keystroke::parse_with_os(key, cx.platform_info().os))
            .expect("a keystroke");
        cx.update(|window, cx| window.dispatch_keystroke(keystroke, cx));
    }

    /// What the composer holds.
    fn composer_text(view: &Entity<SessionView>, cx: &mut VisualTestContext) -> String {
        view.read_with(cx, |view, cx| view.composer.read(cx).value().to_string())
    }

    /// Where the composer's caret is, in bytes.
    fn caret(view: &Entity<SessionView>, cx: &mut VisualTestContext) -> usize {
        view.read_with(cx, |view, cx| view.composer.read(cx).cursor())
    }

    #[gpui::test]
    fn ctrl_u_deletes_to_the_start_of_the_line(cx: &mut TestAppContext) {
        let dir = folder("ctrl-u");
        let (view, cx) = tab(cx, dir);
        type_now(&view, cx, "first\nsecond line", 10);
        press(cx, "ctrl-u");
        assert_eq!(composer_text(&view, cx), "first\nnd line");
        assert_eq!(caret(&view, cx), 6);

        type_now(&view, cx, "first\nsecond", 6);
        press(cx, "ctrl-u");
        assert_eq!(composer_text(&view, cx), "first\nsecond");
    }

    #[gpui::test]
    fn ctrl_k_deletes_to_the_end_of_the_line(cx: &mut TestAppContext) {
        let dir = folder("ctrl-k");
        let (view, cx) = tab(cx, dir);
        type_now(&view, cx, "first\nsecond line\nthird", 8);
        press(cx, "ctrl-k");
        assert_eq!(composer_text(&view, cx), "first\nse\nthird");
        assert_eq!(caret(&view, cx), 8);

        type_now(&view, cx, "first\nsecond", 8);
        press(cx, "ctrl-k");
        assert_eq!(composer_text(&view, cx), "first\nse");
    }

    #[gpui::test]
    fn ctrl_c_clears_then_falls_to_the_interrupt(cx: &mut TestAppContext) {
        let dir = folder("ctrl-c");
        let (view, cx) = tab(cx, dir);
        type_now(&view, cx, "hello world", 5);
        press(cx, "ctrl-c");
        assert_eq!(composer_text(&view, cx), "");
        press(cx, "ctrl-c");
        assert_eq!(
            view.read_with(cx, |view, _| view.live.close_hints),
            1,
            "the press on the empty composer arms the interrupt's close hint"
        );
    }

    #[gpui::test]
    fn a_selected_composer_keeps_ctrl_c_for_copy(cx: &mut TestAppContext) {
        let dir = folder("ctrl-c-copy");
        let (view, cx) = tab(cx, dir);
        type_now(&view, cx, "hello world", 5);
        view.update_in(cx, |view, _, cx| {
            view.composer
                .update(cx, |state, cx| state.set_selected_range(0..5, cx));
        });
        press(cx, "ctrl-c");
        assert_eq!(composer_text(&view, cx), "hello world");
    }

    #[gpui::test]
    fn the_chords_need_the_composer_focused(cx: &mut TestAppContext) {
        let dir = folder("unfocused");
        let (view, cx) = tab(cx, dir);
        view.update_in(cx, |view, window, cx| {
            view.composer
                .update(cx, |state, cx| state.set_value("kept", window, cx));
            view.dialog_input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        });
        press(cx, "ctrl-u");
        assert_eq!(composer_text(&view, cx), "kept");
    }
}
