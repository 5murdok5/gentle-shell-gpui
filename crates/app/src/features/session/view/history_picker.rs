//! Search the current agent's existing prompt history without sending a turn.

use crate::shared::button::ActionButton;
use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::features::session::SessionView;
use crate::shared::language;
use crate::shared::ui;

impl SessionView {
    /// A composer holding long pastes or images is left alone, as ↑ leaves
    /// it: a picked prompt would replace the text and drop their tokens.
    pub(crate) fn open_history_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.pasted.is_empty() || !self.attachments.is_empty() {
            self.note(language::text(cx, "session.history.blocked"), cx);
            return;
        }
        self.set_model_picker(false, window, cx);
        self.live.effort_picker = false;
        self.live.permission_picker = false;
        self.live.review_picker = false;
        self.usage.context_details_open = false;
        self.usage.session_details_expanded = false;
        self.live.history_picker = true;
        self.live.history_cursor = 0;
        self.live.history_scroll.scroll_to_item(0);
        self.history_search.update(cx, |state, cx| {
            state.set_value("", window, cx);
            state.focus(window, cx);
        });
        cx.notify();
    }

    fn close_history_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.live.history_picker = false;
        self.focus_composer(window, cx);
        cx.notify();
    }

    fn pick_history_prompt(&mut self, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_history.leave();
        self.pasted.clear();
        let end = prompt.len();
        self.set_composer_text(prompt, end, window, cx);
        self.close_history_picker(window, cx);
    }

    pub(in crate::features::session) fn history_picker_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.live.history_picker || !self.history_search.focus_handle(cx).is_focused(window) {
            return false;
        }
        if key.modifiers.platform || key.modifiers.control || key.modifiers.alt {
            return false;
        }
        let query = self.history_search.read(cx).value().to_string();
        let matches = self.prompt_history.search(&query);
        match key.key.as_str() {
            "escape" => {
                self.live.escape_closed = Some(std::time::Instant::now());
                self.close_history_picker(window, cx);
            }
            "up" if !matches.is_empty() => {
                self.live.history_cursor = self.live.history_cursor.saturating_sub(1);
                self.live
                    .history_scroll
                    .scroll_to_item(self.live.history_cursor);
                cx.notify();
            }
            "down" if !matches.is_empty() => {
                self.live.history_cursor = (self.live.history_cursor + 1).min(matches.len() - 1);
                self.live
                    .history_scroll
                    .scroll_to_item(self.live.history_cursor);
                cx.notify();
            }
            "enter" => {
                if let Some(prompt) = matches.get(self.live.history_cursor).map(|p| p.to_string()) {
                    self.pick_history_prompt(prompt, window, cx);
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn render_history_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.live.history_picker {
            return None;
        }
        let query = self.history_search.read(cx).value().to_string();
        let matches = self.prompt_history.search(&query);
        let empty = matches.is_empty();
        let section = language::text(cx, "session.history.section");
        let no_match = language::text(cx, "session.history.empty");
        let rows = matches.into_iter().enumerate().map(|(index, prompt)| {
            let prompt = prompt.to_string();
            let picked = prompt.clone();
            let preview = prompt.lines().collect::<Vec<_>>().join(" ");
            h_flex()
                .id(("prompt-history-row", index))
                .debug_selector(move || format!("prompt-history-row-{index}"))
                .role(Role::ListBoxOption)
                .aria_label(preview.clone())
                .aria_selected(index == self.live.history_cursor)
                .w_full()
                // Rows must keep their height when the result list scrolls.
                .flex_shrink_0()
                .h(rems(32. / 16.))
                .items_center()
                .px_3()
                .rounded_lg()
                .cursor_pointer()
                .when(index == self.live.history_cursor, |row| {
                    row.bg(ui::surface_hover())
                })
                .hover(|s| s.bg(ui::surface_hover()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(rems(14. / 16.))
                        .text_color(ui::fg())
                        .child(preview),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick_history_prompt(picked.clone(), window, cx);
                }))
                .test_support()
        });
        Some(
            v_flex()
                .id("prompt-history-picker")
                .debug_selector(|| "prompt-history-picker".into())
                .w_full()
                .gap_2()
                .p_2()
                .rounded_xl()
                .border_1()
                .border_color(ui::border_strong())
                .bg(ui::surface())
                .shadow_lg()
                .font_family(cx.theme().font_family.clone())
                .text_size(rems(14. / 16.))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    // Let the clicked control keep its focus and handle the click.
                    this.live.history_picker = false;
                    cx.notify();
                }))
                .child(
                    h_flex()
                        .justify_between()
                        .child(ui::section_label(section))
                        .child(
                            ActionButton::new("close-prompt-history")
                                .aria_label(language::text(cx, "ui.close"))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::X))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_history_picker(window, cx);
                                })),
                        ),
                )
                .child(ui::search_well(&self.history_search))
                .child(
                    div()
                        .relative()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(
                            v_flex()
                                .id("prompt-history-results")
                                .w_full()
                                .min_h_0()
                                .max_h(rems(240. / 16.))
                                .overflow_y_scroll()
                                .track_scroll(&self.live.history_scroll)
                                .children(rows),
                        )
                        .vertical_scrollbar(&self.live.history_scroll),
                )
                .children(empty.then(|| {
                    div()
                        .p_2()
                        .text_size(rems(13. / 16.))
                        .text_color(ui::muted())
                        .child(no_match)
                }))
                .into_any_element(),
        )
    }
}
