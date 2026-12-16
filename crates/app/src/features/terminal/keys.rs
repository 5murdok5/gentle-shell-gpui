//! Keystroke → PTY byte mapping (xterm conventions).
//!
//! Plain printable text is delivered through the platform input handler (so
//! dead keys and IMEs compose); everything else — named keys, Ctrl chords and
//! Alt-as-Meta — is encoded here.

use gpui_kit::{Action, Keystroke, actions};

const ESC: u8 = 0x1b;

/// Plain Tab: the shell's own completion.
pub(crate) const TAB: &[u8] = b"\t";
/// Shift+Tab: xterm's back-tab (completion paging, menu navigation).
pub(crate) const BACK_TAB: &[u8] = b"\x1b[Z";

/// The terminal's key context. Plain Tab and Shift+Tab belong to the shell
/// here; the window's Root binds them to focus traversal.
pub(crate) const CONTEXT: &str = "Terminal";

actions!(terminal, [Complete, BackTab, Copy, Paste]);

/// Ctrl+V, the paste key a program inside reads (pi, Gentle Shell): on macOS
/// the pane hands ⌘V over as it while a full-screen program runs.
pub(crate) const CTRL_V: &[u8] = b"\x16";

/// A keystroke the terminal sends to the shell as if it were typed, through
/// the same encoding as its other keys: the leader pressed twice delivers the
/// leader itself (⌃Space twice is NUL).
#[derive(Clone, PartialEq, Action)]
#[action(namespace = terminal, no_json)]
pub(crate) struct SendKeystroke(pub Keystroke);

// The terminal's key bindings, registered from the app's defaults like every
// other feature's `bind_keys`: a keymap reload binds them again instead of
// relying on the first terminal to install them once.
crate::app::shortcuts::define_shortcuts! {
    bind_keys, shortcut_catalog;
    // Plain Tab and Shift+Tab: the two keys the Root would otherwise use to
    // move focus away from the shell.
    ("Terminal", "", "tab", Complete, Some(CONTEXT)),
    ("Terminal", "", "shift-tab", BackTab, Some(CONTEXT)),
    // Bound in the terminal's context, so they outrank the Root's Copy (which
    // would copy text selected elsewhere in the window instead).
    ("Terminal", "Copy selection", if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-shift-c" }, Copy, Some(CONTEXT)),
    ("Terminal", "Paste", if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-shift-v" }, Paste, Some(CONTEXT)),
    #[cfg(not(target_os = "macos"))]
    ("Terminal", "Copy selection (alternative)", "ctrl-insert", Copy, Some(CONTEXT)),
    #[cfg(not(target_os = "macos"))]
    ("Terminal", "Paste (alternative)", "shift-insert", Paste, Some(CONTEXT)),
    // Windows terminals also paste on a plain Ctrl+V; elsewhere it stays the
    // shell's (^V, quoted insert).
    #[cfg(windows)]
    ("Terminal", "Paste (Windows)", "ctrl-v", Paste, Some(CONTEXT)),
    // Off macOS the Root binds Ctrl+C to Copy; in a terminal it is the
    // shell's interrupt, even while text is selected elsewhere in the window.
    #[cfg(not(target_os = "macos"))]
    ("Terminal", "", "ctrl-c", gpui_kit::NoAction, Some(CONTEXT)),
}

/// Whether this keystroke is ordinary text that the platform input handler
/// will deliver (and compose) for us.
pub(crate) fn is_text_input(ks: &Keystroke) -> bool {
    let m = &ks.modifiers;
    if m.control || m.platform || m.function {
        return false;
    }
    if m.alt {
        return alt_composes(ks);
    }
    let Some(text) = ks.key_char.as_deref() else {
        return false;
    };
    !text.is_empty() && !text.chars().any(char::is_control)
}

/// On macOS, Option is also the layout's compose key: Option+2 types `@` and
/// Option+Ñ composes `~` on Spanish layouts. Treat Option as Meta only when
/// the base key is ASCII and does not compose an ASCII character (Option+B →
/// `∫` stays Meta-b).
fn alt_composes(ks: &Keystroke) -> bool {
    if !cfg!(target_os = "macos") || !ks.modifiers.alt {
        return false;
    }
    if ks
        .key_char
        .as_deref()
        .is_some_and(|text| text.chars().any(char::is_control))
    {
        return false;
    }
    // Non-ASCII base keys (e.g. Spanish Option+Ñ) are never ASCII Meta
    // chords: let macOS text input deliver or compose them instead of
    // sending ESC + multi-byte UTF-8.
    if single_char(&ks.key).is_some_and(|c| !c.is_ascii()) {
        return true;
    }
    match ks.key_char.as_deref() {
        Some(text) => {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => c.is_ascii_graphic() && !ks.key.eq_ignore_ascii_case(text),
                // GPUI's macOS platform flushes Option dead keys with Option+Space
                // (NBSP), yielding "<ascii-dead-key>\u{00a0}".
                (Some(c), Some('\u{00a0}')) if chars.next().is_none() => {
                    c.is_ascii_graphic() && !ks.key.eq_ignore_ascii_case(&c.to_string())
                }
                _ => false,
            }
        }
        None => false,
    }
}

/// On Windows AltGr arrives as Ctrl+Alt: AltGr+2 types `@` on Spanish and
/// German layouts. The platform flags keys whose modifiers change the
/// character (`prefer_character_input`); those are text, not Ctrl chords.
pub(crate) fn altgr_composes(ks: &Keystroke, prefer_character_input: bool) -> bool {
    let m = &ks.modifiers;
    prefer_character_input
        && m.control
        && m.alt
        && !m.platform
        && ks
            .key_char
            .as_deref()
            .is_some_and(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

/// xterm modifier parameter: 1 + shift + 2·alt + 4·ctrl.
fn modifier_param(ks: &Keystroke) -> u8 {
    let m = &ks.modifiers;
    1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8
}

fn csi_letter(letter: char, ks: &Keystroke, app_cursor: bool) -> Vec<u8> {
    let param = modifier_param(ks);
    if param > 1 {
        format!("\x1b[1;{param}{letter}").into_bytes()
    } else if app_cursor {
        format!("\x1bO{letter}").into_bytes()
    } else {
        format!("\x1b[{letter}").into_bytes()
    }
}

fn csi_tilde(code: u8, ks: &Keystroke) -> Vec<u8> {
    let param = modifier_param(ks);
    if param > 1 {
        format!("\x1b[{code};{param}~").into_bytes()
    } else {
        format!("\x1b[{code}~").into_bytes()
    }
}

fn ss3_function(letter: char, ks: &Keystroke) -> Vec<u8> {
    let param = modifier_param(ks);
    if param > 1 {
        format!("\x1b[1;{param}{letter}").into_bytes()
    } else {
        format!("\x1bO{letter}").into_bytes()
    }
}

fn with_meta(alt: bool, mut bytes: Vec<u8>) -> Vec<u8> {
    if alt {
        bytes.insert(0, ESC);
    }
    bytes
}

fn control_byte(c: char) -> Option<u8> {
    Some(match c {
        'a'..='z' => c as u8 & 0x1f,
        'A'..='Z' => c as u8 & 0x1f,
        '@' | '2' | ' ' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '-' | '7' | '/' => 0x1f,
        '8' | '?' => 0x7f,
        _ => return None,
    })
}

fn single_char(key: &str) -> Option<char> {
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

/// Bytes to send to the PTY for a keystroke, or `None` when the terminal does
/// not handle it (unknown keys, and ⌘ / Super chords: the app's own, also
/// with Super as the command key on Linux, while its Ctrl chords come here).
pub(crate) fn key_to_bytes(ks: &Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    let m = &ks.modifiers;
    if m.platform {
        return None;
    }
    let named = match ks.key.as_str() {
        "enter" => Some(with_meta(m.alt, b"\r".to_vec())),
        "backspace" => Some(if m.control {
            vec![0x08]
        } else {
            with_meta(m.alt, vec![0x7f])
        }),
        "tab" => Some(if m.shift {
            BACK_TAB.to_vec()
        } else {
            with_meta(m.alt, TAB.to_vec())
        }),
        "escape" => Some(vec![ESC]),
        "space" => Some(if m.control {
            with_meta(m.alt, vec![0])
        } else {
            with_meta(m.alt, b" ".to_vec())
        }),
        "up" => Some(csi_letter('A', ks, app_cursor)),
        "down" => Some(csi_letter('B', ks, app_cursor)),
        "right" => Some(csi_letter('C', ks, app_cursor)),
        "left" => Some(csi_letter('D', ks, app_cursor)),
        "home" => Some(csi_letter('H', ks, app_cursor)),
        "end" => Some(csi_letter('F', ks, app_cursor)),
        "insert" => Some(csi_tilde(2, ks)),
        "delete" => Some(csi_tilde(3, ks)),
        "pageup" => Some(csi_tilde(5, ks)),
        "pagedown" => Some(csi_tilde(6, ks)),
        "f1" => Some(ss3_function('P', ks)),
        "f2" => Some(ss3_function('Q', ks)),
        "f3" => Some(ss3_function('R', ks)),
        "f4" => Some(ss3_function('S', ks)),
        "f5" => Some(csi_tilde(15, ks)),
        "f6" => Some(csi_tilde(17, ks)),
        "f7" => Some(csi_tilde(18, ks)),
        "f8" => Some(csi_tilde(19, ks)),
        "f9" => Some(csi_tilde(20, ks)),
        "f10" => Some(csi_tilde(21, ks)),
        "f11" => Some(csi_tilde(23, ks)),
        "f12" => Some(csi_tilde(24, ks)),
        _ => None,
    };
    if named.is_some() {
        return named;
    }

    if m.control {
        let c = single_char(&ks.key)?;
        return control_byte(c).map(|b| with_meta(m.alt, vec![b]));
    }

    if alt_composes(ks) {
        return ks
            .key_char
            .as_deref()
            .filter(|text| {
                let mut chars = text.chars();
                matches!((chars.next(), chars.next()), (Some(c), None) if !c.is_control())
            })
            .map(|text| text.as_bytes().to_vec());
    }

    if m.alt {
        let c = single_char(&ks.key)?;
        // Meta prefixes (ESC + byte) only exist for ASCII; prepending ESC to
        // multi-byte UTF-8 splits the character in shells like Zsh.
        if !c.is_ascii() {
            return None;
        }
        let c = if m.shift { c.to_ascii_uppercase() } else { c };
        let mut bytes = vec![ESC];
        bytes.extend_from_slice(c.to_string().as_bytes());
        return Some(bytes);
    }

    if let Some(text) = ks.key_char.as_deref().filter(|t| !t.is_empty()) {
        return Some(text.as_bytes().to_vec());
    }
    let c = single_char(&ks.key)?;
    let c = if m.shift { c.to_ascii_uppercase() } else { c };
    Some(c.to_string().into_bytes())
}

/// Whether this keystroke sends the shell an interrupt (ETX, Ctrl+C) and
/// nothing else: the key a double press of closes an idle pane.
pub(crate) fn is_interrupt(ks: &Keystroke) -> bool {
    key_to_bytes(ks, false).as_deref() == Some(&[0x03])
}

#[cfg(test)]
mod tests {
    use super::{altgr_composes, is_interrupt, is_text_input, key_to_bytes};
    use gpui_kit::{KeyContext, Keystroke, Modifiers, TestAppContext};

    /// The action the app's key map routes `key` to while `contexts` (the
    /// window's Root, then the focused view's) apply, if any.
    fn route(
        cx: &mut TestAppContext,
        key: &'static str,
        contexts: &[&str],
    ) -> Option<&'static str> {
        let contexts: Vec<KeyContext> = contexts
            .iter()
            .map(|context| KeyContext::parse(context).unwrap())
            .collect();
        let keymap = cx.update(|cx| cx.key_bindings());
        let (route, pending) = keymap
            .borrow()
            .bindings_for_input(&[Keystroke::parse(key).unwrap()], &contexts);
        assert!(!pending, "{key} starts a longer binding sequence");
        route.first().map(|binding| binding.action().name())
    }

    /// [`route`] for a key that must be bound.
    fn routed_action(
        cx: &mut TestAppContext,
        key: &'static str,
        contexts: &[&str],
    ) -> &'static str {
        route(cx, key, contexts).unwrap_or_else(|| panic!("{key} is not bound in {contexts:?}"))
    }

    /// Plain Tab in a focused terminal is the shell's: it resolves to the
    /// terminal's own action, not to gpui-base's Root focus traversal.
    #[gpui::test]
    fn plain_tab_in_a_focused_terminal_reaches_the_shell(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(super::bind_keys);
        assert_eq!(
            routed_action(cx, "tab", &["Root", "Terminal"]),
            "terminal::Complete",
            "plain Tab in a terminal must reach the shell, not move focus"
        );
    }

    /// Shift+Tab is the shell's back-tab (menus, completion paging), not the
    /// Root's reverse focus traversal.
    #[gpui::test]
    fn shift_tab_in_a_focused_terminal_reaches_the_shell(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(super::bind_keys);
        assert_eq!(
            routed_action(cx, "shift-tab", &["Root", "Terminal"]),
            "terminal::BackTab",
            "Shift+Tab in a terminal must reach the shell, not move focus"
        );
    }

    /// Everywhere else Tab keeps moving focus: the terminal's bindings only
    /// apply inside its own key context.
    #[gpui::test]
    fn tab_outside_a_terminal_still_moves_focus(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        assert_eq!(routed_action(cx, "tab", &["Root", "Session"]), "root::Tab");
        assert_eq!(
            routed_action(cx, "shift-tab", &["Root", "Session"]),
            "root::TabPrev"
        );
    }

    /// A focused terminal's copy and paste keys copy its own selection and
    /// paste to the shell: they outrank the Root's Copy (text selected
    /// elsewhere in the window) and the app's Ctrl+Insert / Shift+Insert for
    /// text fields. Linux keeps Ctrl+V for the shell.
    #[gpui::test]
    fn clipboard_keys_in_a_focused_terminal_are_its_own(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(crate::app::bind_app_shortcuts);
        cx.update(super::bind_keys);
        let (copy, paste): (&[&'static str], &[&'static str]) = if cfg!(target_os = "macos") {
            (&["cmd-c"], &["cmd-v"])
        } else if cfg!(windows) {
            (
                &["ctrl-shift-c", "ctrl-insert"],
                &["ctrl-shift-v", "shift-insert", "ctrl-v"],
            )
        } else {
            (
                &["ctrl-shift-c", "ctrl-insert"],
                &["ctrl-shift-v", "shift-insert"],
            )
        };
        for &key in copy {
            assert_eq!(
                routed_action(cx, key, &["Root", "Terminal"]),
                "terminal::Copy",
                "{key}"
            );
        }
        for &key in paste {
            assert_eq!(
                routed_action(cx, key, &["Root", "Terminal"]),
                "terminal::Paste",
                "{key}"
            );
        }
        if cfg!(target_os = "linux") {
            assert_eq!(route(cx, "ctrl-v", &["Root", "Terminal"]), None);
        }
    }

    /// Ctrl+C in a focused terminal always reaches the key handler as the
    /// shell's interrupt. Off macOS the Root binds it to Copy, which would
    /// take it while text is selected elsewhere in the window.
    #[gpui::test]
    fn ctrl_c_in_a_focused_terminal_is_never_copy(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(super::bind_keys);
        assert_eq!(route(cx, "ctrl-c", &["Root", "Terminal"]), None);
        assert!(is_interrupt(&Keystroke::parse("ctrl-c").unwrap()));
        if !cfg!(target_os = "macos") {
            assert_eq!(
                route(cx, "ctrl-c", &["Root", "Session"]),
                Some("input::Copy"),
                "outside a terminal Ctrl+C still copies"
            );
        }
    }

    /// AltGr+2 (`@`) and AltGr+E (`€`) are text when the platform flags
    /// them; a Ctrl+Alt chord it does not flag, or Ctrl+W, stays a chord.
    #[test]
    fn altgr_characters_are_text() {
        let ctrl_alt = Modifiers {
            control: true,
            alt: true,
            ..Default::default()
        };
        assert!(altgr_composes(&ks("2", Some("@"), ctrl_alt), true));
        assert!(altgr_composes(&ks("e", Some("€"), ctrl_alt), true));
        assert!(!altgr_composes(&ks("2", Some("@"), ctrl_alt), false));
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        assert!(!altgr_composes(&ks("w", None, ctrl), false));
        assert!(!altgr_composes(&ks("w", None, ctrl), true));
    }

    fn ks(key: &str, key_char: Option<&str>, mods: Modifiers) -> Keystroke {
        Keystroke {
            modifiers: mods,
            key: key.into(),
            key_char: key_char.map(Into::into),
        }
    }
    fn none() -> Modifiers {
        Modifiers::default()
    }
    fn ctrl() -> Modifiers {
        Modifiers {
            control: true,
            ..Default::default()
        }
    }
    fn alt() -> Modifiers {
        Modifiers {
            alt: true,
            ..Default::default()
        }
    }
    fn shift() -> Modifiers {
        Modifiers {
            shift: true,
            ..Default::default()
        }
    }
    fn bytes(k: &Keystroke) -> Vec<u8> {
        key_to_bytes(k, false).expect("mapped")
    }

    #[test]
    fn only_a_bare_ctrl_c_interrupts() {
        assert!(is_interrupt(&ks("c", None, ctrl())));
        let meta = Modifiers {
            control: true,
            alt: true,
            ..Default::default()
        };
        assert!(!is_interrupt(&ks("c", None, meta)));
        let cmd = Modifiers {
            platform: true,
            ..Default::default()
        };
        assert!(!is_interrupt(&ks("c", None, cmd)));
        assert!(!is_interrupt(&ks("d", None, ctrl())));
        assert!(!is_interrupt(&ks("c", Some("c"), none())));
    }

    #[test]
    fn printable_text() {
        let a = ks("a", Some("a"), none());
        assert!(is_text_input(&a));
        assert_eq!(bytes(&a), b"a");
        let upper = ks("a", Some("A"), shift());
        assert!(is_text_input(&upper));
        assert_eq!(bytes(&upper), b"A");
        assert_eq!(bytes(&ks("e", Some("é"), none())), "é".as_bytes());
    }

    #[test]
    fn named_keys() {
        assert_eq!(bytes(&ks("enter", None, none())), b"\r");
        assert_eq!(bytes(&ks("backspace", None, none())), b"\x7f");
        assert_eq!(bytes(&ks("backspace", None, alt())), b"\x1b\x7f");
        assert_eq!(bytes(&ks("tab", None, none())), b"\t");
        assert_eq!(bytes(&ks("tab", None, shift())), b"\x1b[Z");
        assert_eq!(bytes(&ks("escape", None, none())), b"\x1b");
        assert_eq!(bytes(&ks("pageup", None, none())), b"\x1b[5~");
        assert_eq!(bytes(&ks("pagedown", None, none())), b"\x1b[6~");
        assert_eq!(bytes(&ks("delete", None, none())), b"\x1b[3~");
        assert_eq!(bytes(&ks("f1", None, none())), b"\x1bOP");
        assert_eq!(bytes(&ks("f5", None, none())), b"\x1b[15~");
        assert!(!is_text_input(&ks("enter", Some("\r"), none())));
    }

    #[test]
    fn cursor_keys_respect_app_cursor_and_modifiers() {
        let up = ks("up", None, none());
        assert_eq!(key_to_bytes(&up, false).unwrap(), b"\x1b[A");
        assert_eq!(key_to_bytes(&up, true).unwrap(), b"\x1bOA");
        assert_eq!(bytes(&ks("home", None, none())), b"\x1b[H");
        assert_eq!(bytes(&ks("end", None, none())), b"\x1b[F");
        assert_eq!(bytes(&ks("left", None, ctrl())), b"\x1b[1;5D");
        assert_eq!(bytes(&ks("right", None, shift())), b"\x1b[1;2C");
        assert_eq!(bytes(&ks("right", None, alt())), b"\x1b[1;3C");
    }

    #[test]
    fn control_chords() {
        let c = ks("c", None, ctrl());
        assert!(!is_text_input(&c));
        assert_eq!(bytes(&c), [0x03]);
        assert_eq!(bytes(&ks("a", None, ctrl())), [0x01]);
        assert_eq!(bytes(&ks("z", None, ctrl())), [0x1a]);
        assert_eq!(bytes(&ks("[", None, ctrl())), [0x1b]);
        assert_eq!(bytes(&ks("space", None, ctrl())), [0x00]);
        assert_eq!(bytes(&ks("backspace", None, ctrl())), [0x08]);
        assert_eq!(key_to_bytes(&ks("1", None, ctrl()), false), None);
    }

    #[test]
    fn alt_is_meta() {
        // Linux/Windows report the base key; macOS reports the composed glyph.
        let b = ks("b", Some("∫"), alt());
        assert!(!is_text_input(&b));
        assert_eq!(bytes(&b), b"\x1bb");
        assert_eq!(bytes(&ks("f", None, alt())), b"\x1bf");
        assert_eq!(
            bytes(&ks(
                "b",
                None,
                Modifiers {
                    alt: true,
                    shift: true,
                    ..Default::default()
                }
            )),
            b"\x1bB"
        );
    }

    #[test]
    fn cmd_chords_are_not_terminal_input() {
        let v = ks(
            "v",
            None,
            Modifiers {
                platform: true,
                ..Default::default()
            },
        );
        assert_eq!(key_to_bytes(&v, false), None);
        assert!(!is_text_input(&v));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn option_composes_ascii_on_macos() {
        // Spanish layout: Option+2 types '@'.
        let at = ks("2", Some("@"), alt());
        assert!(is_text_input(&at));
        assert_eq!(bytes(&at), b"@");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn option_non_ascii_and_dead_keys_compose_on_macos() {
        // Spanish layout: Option+Ñ produces `~` directly or as a dead key
        // (small tilde, empty key_char, or dead key + Option+Space NBSP from
        // GPUI's macOS platform). Every form must yield to NSInputContext instead of
        // sending ESC + UTF-8 `ñ` (`[0x1B, 0xC3, 0xB1]`).
        let direct = ks("ñ", Some("~"), alt());
        assert!(is_text_input(&direct));
        assert_eq!(bytes(&direct), b"~");

        for dead in [
            ks("ñ", Some("˜"), alt()),
            ks("ñ", Some("~\u{00a0}"), alt()),
            ks("ñ", Some("˜\u{00a0}"), alt()),
            ks("ñ", Some(""), alt()),
            ks("ñ", None, alt()),
        ] {
            assert!(is_text_input(&dead), "{dead:?}");
        }
        assert_eq!(
            key_to_bytes(&ks("ñ", Some("~\u{00a0}"), alt()), false),
            None
        );
        assert_eq!(
            key_to_bytes(&ks("ñ", Some("˜\u{00a0}"), alt()), false),
            None
        );
        assert_eq!(key_to_bytes(&ks("ñ", Some(""), alt()), false), None);
        assert_eq!(key_to_bytes(&ks("ñ", None, alt()), false), None);

        // An ASCII key whose Option dead key is flushed with Option+Space NBSP.
        let ascii_dead = ks("4", Some("~\u{00a0}"), alt());
        assert!(is_text_input(&ascii_dead));
        assert_eq!(key_to_bytes(&ascii_dead, false), None);

        // ASCII Meta chords stay Meta.
        let meta_b = ks("b", Some("∫"), alt());
        assert!(!is_text_input(&meta_b));
        assert_eq!(bytes(&meta_b), b"\x1bb");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn option_non_ascii_base_keys_compose_across_layouts_on_macos() {
        // Non-ASCII base keys on non-Spanish layouts (e.g. German Option+ä,
        // French Option+é) follow the same rule as Spanish Option+Ñ: macOS
        // text input composes or delivers them instead of emitting ESC + UTF-8,
        // and an empty/missing key_char yields no raw bytes from key_to_bytes.
        for (base, composed) in [("ä", "æ"), ("é", "ë")] {
            let direct = ks(base, Some(composed), alt());
            assert!(is_text_input(&direct), "{direct:?}");
            assert_eq!(bytes(&direct), composed.as_bytes());

            for empty in [ks(base, Some(""), alt()), ks(base, None, alt())] {
                assert!(is_text_input(&empty), "{empty:?}");
                assert_eq!(key_to_bytes(&empty, false), None);
            }
        }
    }

    #[test]
    fn alt_never_emits_esc_plus_non_ascii_utf8() {
        for base in ["ñ", "ä", "é"] {
            assert_eq!(key_to_bytes(&ks(base, None, alt()), false), None);
            assert_eq!(key_to_bytes(&ks(base, Some(""), alt()), false), None);
        }
        assert_eq!(bytes(&ks("b", None, alt())), b"\x1bb");
    }
}
