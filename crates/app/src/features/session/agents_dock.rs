//! The session's side of the docked Agents panel (`features::agents_dock`):
//! its helpers as a narrow list, and one helper's activity with a way back.

use crate::shared::button::ActionButton;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::SessionView;
use super::agents::{Helper, empty_state, now_ms, status_color};
use crate::shared::language;
use crate::shared::ui;
use crate::shared::ui::ScrollArea as _;
use gpui_kit::component::scroll::ScrollableElement as _;

impl SessionView {
    /// The docked panel's body: the helper it shows (back to the list), or
    /// the list. The panel draws the header around it.
    pub(crate) fn render_agents_dock(&self, cx: &mut Context<Self>) -> AnyElement {
        let now = now_ms();
        match self.dock_helper() {
            Some(helper) => self.render_dock_activity(helper, now, cx),
            None => self.render_dock_list(now, cx),
        }
    }

    fn render_dock_list(&self, now: u64, cx: &mut Context<Self>) -> AnyElement {
        let helpers = self.helpers();
        if helpers.is_empty() {
            return empty_state(
                IconName::Bot,
                language::text(cx, "session.agents.empty.subagents"),
            );
        }
        v_flex()
            .id("agents-dock-list")
            .debug_selector(|| "agents-dock-list".into())
            .size_full()
            .min_h_0()
            .scroll_y()
            .p_2()
            .gap_0p5()
            .children(helpers.iter().map(|helper| {
                let id = helper.id().to_string();
                let selector = format!("agents-dock-row-{id}");
                v_flex()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .role(Role::Button)
                    .aria_label(match helper.label() {
                        Some(label) if !label.is_empty() => {
                            format!("{} {label}", helper.agent())
                        }
                        _ => helper.agent().to_string(),
                    })
                    .px_2()
                    .py_1p5()
                    .gap_0p5()
                    .rounded_lg()
                    .cursor_pointer()
                    .hover(|d| d.bg(ui::surface_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_dock_activity(Some(id.clone()), cx);
                    }))
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap_2()
                            .child(status_dot(helper))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(ui::mono())
                                    .text_size(ui::code_rems(13.))
                                    .text_color(ui::fg())
                                    .child(helper.agent().to_string()),
                            )
                            .when_some(helper.label().map(str::to_string), |d, label| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(ui::muted())
                                        .child(label),
                                )
                            }),
                    )
                    .child(figures_line(helper, now))
                    .test_support()
                    .into_any_element()
            }))
            .into_any_element()
    }

    fn render_dock_activity(&self, helper: Helper, now: u64, cx: &mut Context<Self>) -> AnyElement {
        let status = helper.status().to_string();
        let head = v_flex()
            .flex_none()
            .px_2()
            .py_2()
            .gap_1()
            .child(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .child(
                        ActionButton::new("agents-dock-back")
                            .debug_selector(|| "agents-dock-back".into())
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::ArrowLeft))
                            .tooltip(language::text(cx, "session.agents.back_to_agents"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.show_dock_activity(None, cx)),
                            ),
                    )
                    .child(status_dot(&helper))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(13.))
                            .text_color(ui::fg())
                            .child(helper.agent().to_string()),
                    )
                    .child(ui::chip(status.clone(), status_color(&status)).flex_none()),
            )
            .when_some(helper.label().map(str::to_string), |d, label| {
                d.child(
                    div()
                        .pl(rems(28. / 16.))
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(label),
                )
            })
            .child(figures_line(&helper, now));
        // The Agents window, open over the panel on its Activity tab, owns
        // the one thread on screen (and its Markdown states).
        let body = if self.agents_window_on_activity() {
            let same = self
                .selected_helper()
                .is_some_and(|shown| shown.id() == helper.id());
            let elsewhere = language::text(
                cx,
                if same {
                    "session.agents.dock.open_elsewhere"
                } else {
                    "session.agents.dock.other_helper"
                },
            );
            div()
                .debug_selector(|| "agents-dock-elsewhere".into())
                .child(empty_state(IconName::MessageSquare, elsewhere))
                .into_any_element()
        } else {
            // New output of the helper keeps the panel's view at the
            // thread's end, however long it runs (issue #622).
            self.agents_dock.follow.follow();
            self.render_helper_activity(helper, cx)
        };
        v_flex()
            .debug_selector(|| "agents-dock-activity".into())
            .size_full()
            .min_h_0()
            .child(head)
            .child(
                div()
                    .id("agents-dock-thread")
                    .debug_selector(|| "agents-dock-thread".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.agents_dock.follow.scroll)
                    .px_2()
                    .pb_2()
                    .child(body)
                    .vertical_scrollbar(&self.agents_dock.follow.scroll),
            )
            .into_any_element()
    }
}

/// The status dot of the Agents window's rows: breathing while it runs.
fn status_dot(helper: &Helper) -> AnyElement {
    let dot = div()
        .flex_none()
        .size(rems(7. / 16.))
        .rounded_full()
        .bg(status_color(helper.status()));
    if helper.status() == "running" {
        ui::pulse(dot).into_any_element()
    } else {
        dot.into_any_element()
    }
}

/// `model · effort` on the left, `tokens · cost · time` kept whole on the
/// right, as Gentle Shell's agents card.
fn figures_line(helper: &Helper, now: u64) -> impl IntoElement {
    h_flex()
        .min_w_0()
        .gap_2()
        .pl(rems(14. / 16.))
        .font_family(ui::mono())
        .text_size(ui::code_rems(11.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(ui::info())
                .child(helper.model_effort().unwrap_or_default()),
        )
        .child(
            div()
                .flex_none()
                .text_color(ui::muted())
                .child(helper.figures(now)),
        )
}
