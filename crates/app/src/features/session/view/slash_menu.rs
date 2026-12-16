//! The `/` command menu over the composer.

use gpui_kit::base::A11yDisabledExt as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::features::session::builtins;
use crate::features::session::{self, SessionView};
use crate::shared::{language, ui};
use gentle_core::commands::SlashCommand;

impl SessionView {
    /// The commands the `/` menu offers for the composer's text, in
    /// [`SessionView::commands`]' order (hidden ones left out). Empty when
    /// the text isn't a bare `/name` being typed.
    fn slash_matches(&self, text: &str) -> Vec<SlashCommand> {
        let Some(query) = text.strip_prefix('/') else {
            return Vec::new();
        };
        if query.contains(char::is_whitespace) {
            return Vec::new();
        }
        self.commands()
            .into_iter()
            .filter(|command| command.name.contains(query))
            .collect()
    }

    /// The highlighted row of the `/` menu showing `count` rows for `text`.
    fn slash_cursor(&self, text: &str, count: usize) -> usize {
        if self.live.slash_query == text {
            self.live.slash_cursor.min(count.saturating_sub(1))
        } else {
            0
        }
    }

    /// ↑/↓ move through the `/` menu, Tab fills in the highlighted command,
    /// Enter picks it (see [`Pick`]): a command the app shows natively opens
    /// its screen on that one press, a skill becomes an inline reference in
    /// the prompt, and the rest is filled in for the next Enter to send. Esc
    /// closes the menu. Runs as a keystroke interceptor so it wins over the
    /// composer.
    pub(in crate::features::session) fn slash_menu_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &keystroke.modifiers;
        if m.platform || m.control || m.alt || m.shift {
            return false;
        }
        if !self.composer.focus_handle(cx).is_focused(window) {
            return false;
        }
        let text = self.composer.read(cx).value().to_string();
        if self.live.slash_dismissed.as_deref() == Some(text.as_str()) {
            return false;
        }
        let matches = self.slash_matches(&text);
        let n = matches.len();
        if n == 0 {
            return false;
        }
        let cursor = self.slash_cursor(&text, n);
        match keystroke.key.as_str() {
            "up" | "down" => {
                let next = if keystroke.key == "up" {
                    (cursor + n - 1) % n
                } else {
                    (cursor + 1) % n
                };
                self.live.slash_query = text;
                self.live.slash_cursor = next;
                self.live.slash_scroll.scroll_to_item(next);
            }
            "tab" => {
                if !matches[cursor].is_soon() {
                    self.insert_command(&matches[cursor].name, window, cx);
                }
            }
            "enter" => {
                let picked = &matches[cursor].name;
                if matches[cursor].is_soon() {
                    return true;
                }
                // Typed in full, completion has nothing left to add: Enter
                // is the composer's own send, as it was.
                if pick(picked) == Pick::Complete && text.trim() == format!("/{picked}") {
                    return false;
                }
                self.pick_command(picked, window, cx);
            }
            "escape" => {
                self.live.slash_dismissed = Some(text);
                self.live.escape_closed = Some(std::time::Instant::now());
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// What picking a `/` row does, whether it was highlighted and Enter was
    /// pressed or the pointer clicked it: one press is enough for everything
    /// the row means.
    pub(in crate::features::session) fn pick_command(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.command_pending(name) {
            return;
        }
        match pick(name) {
            // Sent as a command would be: the screen opens on this press.
            Pick::Open => self.open_screen_command(name, window, cx),
            // Nothing opens and nothing is sent: the prompt keeps the skill.
            Pick::Skill => self.insert_skill_reference(name, window, cx),
            // Filled in for the next Enter, as before.
            Pick::Complete => self.insert_command(name, window, cx),
        }
    }

    /// Whether the `/` menu is up (it opens over what is above the composer).
    pub(in crate::features::session) fn slash_menu_open(&self, cx: &App) -> bool {
        let text = self.composer.read(cx).value().to_string();
        self.live.slash_dismissed.as_deref() != Some(text.as_str())
            && !self.slash_matches(&text).is_empty()
    }

    pub(super) fn render_slash_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text = self.composer.read(cx).value().to_string();
        if self.live.slash_dismissed.as_deref() == Some(text.as_str()) {
            return None;
        }
        let matches = self.slash_matches(&text);
        if matches.is_empty() {
            return None;
        }
        let cursor = self.slash_cursor(&text, matches.len());
        Some(
            ui::pop_in(
                "slash-menu",
                v_flex()
                    .w_full()
                    .p_1()
                    .rounded_xl()
                    .border_1()
                    .border_color(ui::border_strong())
                    .bg(ui::surface())
                    .shadow_lg()
                    .font_family(cx.theme().font_family.clone())
                    .child(
                        div()
                            .px_2()
                            .pt_1()
                            .pb_1()
                            .child(ui::section_label(language::text(
                                cx,
                                "session.slash.section",
                            ))),
                    )
                    .child(
                        div()
                            .relative()
                            .child(
                                v_flex()
                                    .id("slash-list")
                                    .max_h(rems(SLASH_MENU_H / 16.))
                                    .overflow_y_scroll()
                                    .track_scroll(&self.live.slash_scroll)
                                    .children(matches.into_iter().enumerate().map(
                                        |(i, command)| {
                                            let pending = command.is_soon();
                                            let SlashCommand {
                                                name,
                                                description,
                                                source,
                                                ..
                                            } = command;
                                            let source = source.map(|source| {
                                                SharedString::from(session::skill_source_text(
                                                    &source, cx,
                                                ))
                                            });
                                            // The app's own built-ins carry a text key here;
                                            // a backend command brings its own sentence.
                                            let description = builtins::description_key(&name)
                                                .map(|key| language::text(cx, key))
                                                .unwrap_or(description);
                                            h_flex()
                                                .id(("command", i))
                                                .debug_selector(move || {
                                                    format!("slash-command-{i}")
                                                })
                                                .role(Role::ListBoxOption)
                                                .aria_label(format!("/{name}"))
                                                .aria_selected(i == cursor)
                                                .w_full()
                                                .px_2()
                                                .py_1p5()
                                                .gap_3()
                                                .rounded_lg()
                                                .when(!pending, |row| {
                                                    row.cursor_pointer()
                                                        .hover(|s| s.bg(ui::surface_hover()))
                                                        .when(i == cursor, |s| {
                                                            s.bg(ui::surface_hover())
                                                        })
                                                })
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .font_family(ui::mono())
                                                        .text_size(ui::code_rems(12.))
                                                        .text_color(if pending {
                                                            ui::faint()
                                                        } else {
                                                            ui::accent()
                                                        })
                                                        .child(format!("/{name}")),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        // The source truncates before the
                                                        // description gives up its last words.
                                                        .when(source.is_some(), |d| {
                                                            d.min_w(rems(96. / 16.))
                                                        })
                                                        .overflow_hidden()
                                                        .text_ellipsis()
                                                        .whitespace_nowrap()
                                                        .text_size(rems(12. / 16.))
                                                        .text_color(if pending {
                                                            ui::faint()
                                                        } else {
                                                            ui::muted()
                                                        })
                                                        .child(description),
                                                )
                                                // Where a skill comes from: supplementary, so it
                                                // truncates first and reads whole in the tooltip.
                                                .when_some(source, |row, source| {
                                                    row.child(
                                                        div()
                                                            .id(("skill-source", i))
                                                            .min_w_0()
                                                            .max_w(rems(200. / 16.))
                                                            .overflow_hidden()
                                                            .text_ellipsis()
                                                            .whitespace_nowrap()
                                                            .text_size(rems(11. / 16.))
                                                            .text_color(ui::faint())
                                                            .child(source.clone())
                                                            .tooltip(move |window, cx| {
                                                                ui::tooltip(source.clone())
                                                                    .build(window, cx)
                                                            }),
                                                    )
                                                })
                                                // Pending commands are visible but disabled.
                                                .when(pending, |row| {
                                                    row.child(div().flex_shrink_0().child(
                                                        ui::chip(
                                                            language::text(
                                                                cx,
                                                                "session.slash.soon",
                                                            ),
                                                            ui::faint(),
                                                        ),
                                                    ))
                                                })
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.pick_command(&name, window, cx)
                                                    },
                                                ))
                                                .test_support()
                                                .a11y_disabled(pending)
                                        },
                                    )),
                            )
                            .vertical_scrollbar(&self.live.slash_scroll),
                    ),
            )
            .into_any_element(),
        )
    }
}

/// The `/` menu shows about eight commands; the rest scroll.
const SLASH_MENU_H: f32 = 256.;

/// What Enter on the highlighted `/` row (or a click on it) means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    /// A Gentle Shell command the app shows natively: one press opens its
    /// screen, instead of filling the text in and waiting for a second.
    Open,
    /// A skill, as this tab's backend lists it (`skill:name`): the prompt
    /// invokes it, so it stays there as a marked reference.
    Skill,
    /// Everything else: filled in, and the next Enter sends it.
    Complete,
}

/// What `name` (a `/` row's command, without the slash) is picked as. Skills
/// are the ones the backend lists as such — never a guess about a command
/// that only looks like one — and only a command with a native screen opens.
fn pick(name: &str) -> Pick {
    if name.starts_with("skill:") {
        return Pick::Skill;
    }
    match builtins::classify(&format!("/{name}")) {
        builtins::Submit::Open(_) => Pick::Open,
        _ => Pick::Complete,
    }
}
