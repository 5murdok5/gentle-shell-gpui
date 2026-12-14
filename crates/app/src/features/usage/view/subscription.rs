//! Subscription tab: one card per signed-in provider, a meter per window.

use gentle_core::usage::subscription::{UsageLimit, format_reset};
use gpui_kit::assets::IconName;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pi_rpc::desktop_rpc::UsageRefresh;

use super::status_line;
use crate::features::usage::credentials::{CardState, ProviderCard};
use crate::features::usage::{UsageState, UsageView, now_ms};
use crate::shared::{language, ui};

/// Meter fill by how much of the window is spent. The 80/95 thresholds are
/// gentle-core's `limit_tone`, shared with the plan-limits chip and the
/// legacy limit chips.
fn bar_color(percent: f64) -> Hsla {
    use gentle_core::usage::subscription::LimitTone;
    match gentle_core::usage::subscription::limit_tone(percent) {
        LimitTone::Danger => ui::danger(),
        LimitTone::Warning => ui::warning(),
        // The calm band splits at 50: a half-spent window takes the accent.
        LimitTone::Calm if percent >= 50.0 => ui::accent(),
        LimitTone::Calm => ui::success(),
    }
}

/// The minutes a fetch is old, for the card's freshness line.
fn updated_minutes(fetched_at: i64, now: i64) -> i64 {
    (now - fetched_at) / 60_000
}

/// The Usage screen's "updated Nm ago" line, shared with the session's
/// plan-limits chip. English, because that chip composes it with no `&App`
/// (`session/view/plan_limits.rs`); the card draws [`updated_line`].
pub(crate) fn updated_ago(fetched_at: i64, now: i64) -> String {
    let minutes = updated_minutes(fetched_at, now);
    if minutes < 1 {
        "updated just now".into()
    } else {
        format!("updated {minutes}m ago")
    }
}

/// The same line in the interface language.
fn updated_line(fetched_at: i64, now: i64, cx: &App) -> String {
    let minutes = updated_minutes(fetched_at, now);
    if minutes < 1 {
        language::text(cx, "usage.card.updated_now")
    } else {
        format!(
            "{} {minutes}{}",
            language::text(cx, "usage.card.updated_prefix"),
            language::text(cx, "usage.card.updated_suffix")
        )
    }
}

impl UsageView {
    pub(super) fn render_usage(&self, cx: &App) -> AnyElement {
        let (cards, others, empty) = match &self.usage {
            UsageState::Loading => {
                return h_flex()
                    .gap_2()
                    .text_sm()
                    .text_color(ui::muted())
                    .child(Spinner::new().small().color(ui::muted()))
                    .child(language::text(cx, "usage.loading.subscription"))
                    .into_any_element();
            }
            UsageState::Failed(error) => {
                return ui::card()
                    .p_4()
                    .gap_2()
                    .border_color(ui::danger().opacity(0.35))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Icon::new(IconName::CircleAlert)
                                    .small()
                                    .text_color(ui::danger()),
                            )
                            .child(ui::section_label(language::text(cx, "usage.error.read"))),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(ui::danger())
                            .child(error.clone()),
                    )
                    .into_any_element();
            }
            UsageState::Loaded {
                cards,
                others,
                empty,
            } => (cards, others, empty),
        };
        let now = now_ms();
        v_flex()
            .gap_3()
            .child(ui::section_label(language::text(
                cx,
                "usage.section.subscriptions",
            )))
            .when(cards.is_empty(), |d| {
                d.child(
                    ui::card().p_4().child(
                        div()
                            .text_sm()
                            .text_color(ui::muted())
                            .child(language::text(cx, empty.key())),
                    ),
                )
            })
            .children(
                cards.iter().enumerate().map(|(i, card)| {
                    ui::appear(("usage-card", i), Self::render_card(card, now, cx))
                }),
            )
            .when(!others.is_empty(), |d| {
                d.child(div().text_xs().text_color(ui::faint()).child(format!(
                    "{} {}",
                    language::text(cx, "usage.others.prefix"),
                    others.join(", ")
                )))
            })
            .into_any_element()
    }

    fn render_card(card: &ProviderCard, now: i64, cx: &App) -> Div {
        let (plan, fetched_at) = match &card.state {
            CardState::Ready(usage) => (usage.plan.clone(), Some(usage.fetched_at)),
            CardState::Pending(Some(usage)) | CardState::Stale(Some(usage)) => {
                (usage.plan.clone(), None)
            }
            _ => (None, None),
        };
        let status = match &card.state {
            CardState::Loading => Some(ui::chip(
                language::text(cx, "usage.card.status.fetching"),
                ui::info(),
            )),
            CardState::SignIn(_) => Some(ui::chip(
                language::text(cx, "usage.card.status.signed_out"),
                ui::warning(),
            )),
            CardState::Failed(_) => Some(ui::chip(
                language::text(cx, "usage.card.status.error"),
                ui::danger(),
            )),
            CardState::Pending(_) => Some(ui::chip(
                language::text(cx, "usage.card.status.pending"),
                ui::info(),
            )),
            CardState::Stale(_) => Some(ui::chip(
                language::text(cx, "usage.card.status.stale"),
                ui::warning(),
            )),
            CardState::Unavailable => Some(ui::chip(
                language::text(cx, "usage.card.status.unavailable"),
                ui::muted(),
            )),
            CardState::Note(_) | CardState::Ready(_) => None,
        };
        let body: AnyElement = match &card.state {
            CardState::Loading | CardState::Pending(None) => h_flex()
                .gap_2()
                .text_xs()
                .text_color(ui::muted())
                .child(Spinner::new().xsmall().color(ui::muted()))
                .child(language::text(cx, "usage.card.fetching"))
                .into_any_element(),
            CardState::Note(key) => {
                status_line(ui::muted(), None, language::text(cx, key)).into_any_element()
            }
            CardState::SignIn(key) => status_line(
                ui::warning(),
                Some(IconName::LogIn),
                language::text(cx, key),
            )
            .into_any_element(),
            CardState::Failed(error) => {
                status_line(ui::danger(), Some(IconName::CircleAlert), error.text(cx))
                    .into_any_element()
            }
            CardState::Unavailable => status_line(
                ui::muted(),
                None,
                language::text(cx, "usage.card.unavailable"),
            )
            .into_any_element(),
            CardState::Stale(None) => status_line(
                ui::muted(),
                None,
                language::text(cx, "usage.card.nothing_reported"),
            )
            .into_any_element(),
            CardState::Ready(usage)
            | CardState::Pending(Some(usage))
            | CardState::Stale(Some(usage)) => v_flex()
                .gap_3()
                .children(
                    usage
                        .limits
                        .iter()
                        .map(|limit| Self::render_limit(limit, now, cx)),
                )
                .into_any_element(),
        };
        ui::card()
            .gap_3()
            .p_4()
            .child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ui::champagne())
                            .child(card.title.clone()),
                    )
                    // The agent tab's session spends from it (its model or a
                    // route of its profile), as the terminal panel marks it.
                    .when(card.in_use, |d| {
                        d.child(
                            ui::chip(language::text(cx, "usage.card.in_use"), ui::success())
                                .flex_shrink_0(),
                        )
                    })
                    .when_some(plan, |d, plan| {
                        d.child(ui::chip(plan, ui::accent()).flex_shrink_0())
                    })
                    .children(status)
                    .when_some(card.refresh, |d, refresh| {
                        d.child(Self::refresh_chip(refresh, cx).flex_shrink_0())
                    })
                    .child(div().flex_1())
                    .when_some(fetched_at, |d, at| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(ui::faint())
                                .child(updated_line(at, now, cx)),
                        )
                    }),
            )
            .child(body)
    }

    /// Whether the server can refresh this provider's usage on request.
    fn refresh_chip(refresh: UsageRefresh, cx: &App) -> Div {
        match refresh {
            UsageRefresh::Unsupported => ui::chip(
                language::text(cx, "usage.card.refresh_unsupported"),
                ui::muted(),
            ),
            UsageRefresh::OutOfScope => ui::chip(
                language::text(cx, "usage.card.refresh_out_of_scope"),
                ui::muted(),
            ),
        }
    }

    fn render_limit(limit: &UsageLimit, now: i64, cx: &App) -> AnyElement {
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ui::muted())
                            .child(limit.name.clone()),
                    )
                    .when(limit.limit_reached, |d| {
                        d.child(
                            ui::chip(language::text(cx, "usage.card.limit_reached"), ui::danger())
                                .flex_shrink_0(),
                        )
                    }),
            )
            .children(limit.windows.iter().map(|window| {
                let percent = window.used_percent.max(0.0);
                let color = bar_color(percent);
                let label = if window.label.is_empty() {
                    language::text(cx, "usage.card.period")
                } else {
                    window.label.clone()
                };
                h_flex()
                    .gap_3()
                    .min_w_0()
                    .child(
                        div()
                            .w(rems(52. / 16.))
                            .flex_shrink_0()
                            .truncate()
                            .text_xs()
                            .text_color(ui::muted())
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(rems(60. / 16.))
                            .h(px(6.))
                            .rounded_full()
                            .bg(ui::well())
                            .border_1()
                            .border_color(ui::border())
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative((percent / 100.0).min(1.0) as f32))
                                    .rounded_full()
                                    .bg(color),
                            ),
                    )
                    .child(
                        div()
                            .w(rems(44. / 16.))
                            .flex_shrink_0()
                            .text_size(ui::code_rems(12.))
                            .font_family(ui::mono())
                            .text_color(color)
                            .text_right()
                            // An unlimited window has no ceiling to report
                            // against, so it shows no figure rather than a
                            // misleading 0%.
                            .child(if window.unlimited {
                                String::new()
                            } else {
                                format!("{}%", percent.round() as i64)
                            }),
                    )
                    .child(
                        div()
                            .w(rems(128. / 16.))
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(ui::faint())
                            .child(format_reset(window.reset_at, now)),
                    )
            }))
            .into_any_element()
    }
}
