//! Local stats tab: range toggle, totals, 30-day chart, model, provider and
//! project tables.

use std::path::Path;

use gentle_core::transcript::format_tokens;
use gentle_core::usage::stats::{DayStats, ProviderStats, StatsRange, StatsSummary, format_cost};
use gentle_core::usage::time::short_date;
use gpui_kit::assets::IconName;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::status_line;
use crate::features::usage::{Metric, StatsSource, StatsState, UsageView};
use crate::shared::{language, ui};

impl UsageView {
    pub(super) fn render_stats(&self, cx: &mut Context<Self>) -> AnyElement {
        let (source, summary) = match &self.stats {
            StatsState::Idle | StatsState::Loading => {
                return h_flex()
                    .gap_2()
                    .text_sm()
                    .text_color(ui::muted())
                    .child(Spinner::new().small().color(ui::muted()))
                    .child(language::text(cx, "usage.loading.stats"))
                    .into_any_element();
            }
            StatsState::Loaded { source, summary } => (source, summary),
        };
        // Every word the screen draws is resolved before the closures below,
        // which hold `cx` themselves.
        let range_label = language::text(cx, "usage.stats.range");
        let range_all = language::text(cx, "usage.stats.range.all");
        let range_month = language::text(cx, "usage.stats.range.30d");
        let range_week = language::text(cx, "usage.stats.range.7d");
        let mut notes = Vec::new();
        match source {
            StatsSource::Files { data, .. } => {
                let skipped = data.skipped_large.len();
                if skipped > 0 {
                    let (prefix, suffix) = if skipped == 1 {
                        (
                            "usage.stats.notes.skipped.one_prefix",
                            "usage.stats.notes.skipped.one_suffix",
                        )
                    } else {
                        (
                            "usage.stats.notes.skipped.other_prefix",
                            "usage.stats.notes.skipped.other_suffix",
                        )
                    };
                    notes.push(format!(
                        "{} {skipped} {}",
                        language::text(cx, prefix),
                        language::text(cx, suffix)
                    ));
                }
                if data.unreadable > 0 {
                    notes.push(format!(
                        "{} {}",
                        data.unreadable,
                        language::text(cx, "usage.stats.notes.unreadable")
                    ));
                }
            }
            StatsSource::Shell { notes: shell, .. } => {
                notes.extend(shell.iter().map(|key| language::text(cx, key)));
            }
        }
        let day_cost = match source {
            StatsSource::Files { .. } => true,
            StatsSource::Shell { day_cost, .. } => *day_cost,
        };
        const RANGES: [StatsRange; 3] = [StatsRange::All, StatsRange::Month, StatsRange::Week];
        let ranges = ui::segmented(
            "usage-range",
            language::text(cx, "usage.stats.range"),
            &[range_all, range_month, range_week],
            RANGES.iter().position(|r| *r == self.range),
            cx.listener(|this, index: &usize, _, cx| this.set_range(RANGES[*index], cx)),
        )
        .flex_shrink_0();
        let totals = Self::render_totals(summary, cx);
        let chart = self.render_chart(summary, day_cost, cx);
        let models = Self::render_models(summary, cx);
        let providers = summary
            .providers
            .as_deref()
            .map(|providers| Self::render_providers(providers, cx));
        let projects = Self::render_projects(summary, cx);
        v_flex()
            .gap_4()
            .child(
                h_flex()
                    .gap_2()
                    .child(ui::section_label(range_label))
                    .child(div().flex_1())
                    .child(ranges),
            )
            .child(totals)
            .child(chart)
            .child(models)
            .children(providers)
            .child(projects)
            .children(
                notes
                    .into_iter()
                    .map(|note| status_line(ui::warning(), Some(IconName::CircleAlert), note)),
            )
            .into_any_element()
    }

    fn render_totals(summary: &StatsSummary, cx: &App) -> AnyElement {
        let tile = |i: usize, label: String, value: String, color: Hsla| {
            ui::appear(
                ("usage-tile", i),
                ui::card()
                    .flex_1()
                    .min_w(rems(104. / 16.))
                    .gap_1()
                    .px_3()
                    .py_2p5()
                    .child(ui::section_label(label))
                    .child(
                        div()
                            .truncate()
                            .text_size(ui::code_rems(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .font_family(ui::mono())
                            .text_color(color)
                            .child(value),
                    ),
            )
        };
        let totals = &summary.totals;
        let detail = |label: String, value: u64| {
            h_flex()
                .gap_1p5()
                .text_xs()
                .child(div().text_color(ui::faint()).child(label))
                .child(
                    div()
                        .text_color(ui::muted())
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(12.))
                        .child(format_tokens(value)),
                )
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(tile(
                        0,
                        language::text(cx, "usage.stats.tile.tokens"),
                        format_tokens(totals.total),
                        ui::fg(),
                    ))
                    .child(tile(
                        1,
                        language::text(cx, "usage.stats.tile.cost"),
                        format_cost(totals.cost),
                        ui::champagne(),
                    ))
                    .child(tile(
                        2,
                        language::text(cx, "usage.stats.tile.sessions"),
                        summary.sessions.to_string(),
                        ui::fg(),
                    ))
                    .child(tile(
                        3,
                        language::text(cx, "usage.stats.tile.messages"),
                        summary.messages.to_string(),
                        ui::fg(),
                    ))
                    .child(tile(
                        4,
                        language::text(cx, "usage.stats.tile.active_days"),
                        summary.active_days.to_string(),
                        ui::fg(),
                    )),
            )
            .child(
                h_flex()
                    .gap_4()
                    .flex_wrap()
                    .px_1()
                    .child(detail(
                        language::text(cx, "usage.stats.detail.input"),
                        totals.input,
                    ))
                    .child(detail(
                        language::text(cx, "usage.stats.detail.output"),
                        totals.output,
                    ))
                    .child(detail(
                        language::text(cx, "usage.stats.detail.cache_read"),
                        totals.cache_read,
                    ))
                    .child(detail(
                        language::text(cx, "usage.stats.detail.cache_write"),
                        totals.cache_write,
                    )),
            )
            .into_any_element()
    }

    /// The daily chart. `day_cost` is false when the days carry no cost
    /// (Gentle Shell's answer): then only tokens are offered.
    fn render_chart(
        &self,
        summary: &StatsSummary,
        day_cost: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let metric = self.metric;
        let value = |day: &DayStats| match metric {
            Metric::Tokens => day.tokens as f64,
            Metric::Cost => day.cost,
        };
        let max = summary.daily.iter().map(value).fold(0.0, f64::max);
        let first = summary
            .daily
            .first()
            .map(|d| short_date(d.day, &|key| language::text(cx, key)))
            .unwrap_or_default();
        let last = summary
            .daily
            .last()
            .map(|d| short_date(d.day, &|key| language::text(cx, key)))
            .unwrap_or_default();
        let bar_color = match metric {
            Metric::Tokens => ui::accent(),
            Metric::Cost => ui::champagne(),
        };
        ui::card()
            .gap_3()
            .p_4()
            .child(
                h_flex()
                    .gap_2()
                    .child(ui::section_label(format!(
                        "{} {} {}",
                        language::text(cx, "usage.stats.chart.prefix"),
                        summary.daily.len(),
                        language::text(cx, "usage.stats.chart.suffix")
                    )))
                    .child(div().flex_1())
                    .when(day_cost, |d| {
                        d.child(
                            ui::segmented(
                                "usage-metric",
                                language::text(cx, "usage.stats.metric"),
                                &["Tokens", "Cost"],
                                Some(if metric == Metric::Tokens { 0 } else { 1 }),
                                cx.listener(|this, index: &usize, _, cx| {
                                    this.metric = if *index == 0 {
                                        Metric::Tokens
                                    } else {
                                        Metric::Cost
                                    };
                                    cx.notify();
                                }),
                            )
                            .flex_shrink_0(),
                        )
                    }),
            )
            .child(
                h_flex()
                    .h(px(110.))
                    .items_end()
                    .gap(px(3.))
                    .p_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(ui::border())
                    .bg(ui::well())
                    .children(summary.daily.iter().map(|day| {
                        let v = value(day);
                        let fraction = if max > 0.0 { (v / max) as f32 } else { 0.0 };
                        let mut tip = format!(
                            "{} · {} tokens",
                            short_date(day.day, &|key| language::text(cx, key)),
                            format_tokens(day.tokens)
                        );
                        if day_cost {
                            tip.push_str(&format!(" · {}", format_cost(day.cost)));
                        }
                        div()
                            .id(SharedString::from(format!("usage-day-{}", day.day)))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .justify_end()
                            .rounded_sm()
                            .hover(|s| s.bg(ui::surface_hover()))
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                            .child(
                                div()
                                    .w_full()
                                    .h(relative(fraction))
                                    .when(v > 0.0, |d| d.min_h(px(2.)))
                                    .rounded_sm()
                                    .bg(bar_color),
                            )
                    })),
            )
            .child(
                h_flex()
                    .text_xs()
                    .text_color(ui::faint())
                    .child(first)
                    .child(div().flex_1())
                    .child(
                        div()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(12.))
                            .child(format!(
                                "{} {}",
                                language::text(cx, "usage.stats.chart.peak"),
                                match metric {
                                    Metric::Tokens => format_tokens(max as u64),
                                    Metric::Cost => format_cost(max),
                                }
                            )),
                    )
                    .child(div().flex_1())
                    .child(last),
            )
            .into_any_element()
    }

    fn table_header(cx: &App, columns: &[(&'static str, f32)]) -> Div {
        h_flex()
            .px_2()
            .pb_1p5()
            .gap_2()
            .border_b_1()
            .border_color(ui::border())
            .text_xs()
            .text_color(ui::faint())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(language::text(cx, columns[0].0)),
            )
            .children(columns[1..].iter().map(|(label, width)| {
                div()
                    .w(rems(*width / 16.))
                    .flex_shrink_0()
                    .text_right()
                    .child(language::text(cx, label))
            }))
    }

    fn numeric(width: f32, text: String) -> Div {
        div()
            .w(rems(width / 16.))
            .flex_shrink_0()
            .text_right()
            .text_size(ui::code_rems(12.))
            .font_family(ui::mono())
            .text_color(ui::muted())
            .child(text)
    }

    /// A table card: section heading, column header, rows.
    fn table(cx: &App, title: &'static str, columns: &[(&'static str, f32)], empty: bool) -> Div {
        ui::card()
            .gap_2()
            .p_3()
            .child(
                div()
                    .px_2()
                    .pt_1()
                    .child(ui::section_label(language::text(cx, title))),
            )
            .child(Self::table_header(cx, columns))
            .when(empty, |d| {
                d.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(language::text(cx, "usage.stats.empty")),
                )
            })
    }

    /// A table row; `id` lets it light up as the pointer enters it.
    fn table_row(id: impl Into<ElementId>) -> Stateful<Div> {
        h_flex()
            .id(id)
            .px_2()
            .py_1p5()
            .gap_2()
            .min_w_0()
            .rounded_lg()
            .text_sm()
            .hover(|s| s.bg(ui::surface_hover()))
    }

    fn render_models(summary: &StatsSummary, cx: &App) -> AnyElement {
        Self::table(
            cx,
            "usage.stats.models",
            &[
                ("usage.stats.column.model", 0.),
                ("usage.stats.column.messages", 64.),
                ("usage.stats.column.tokens", 64.),
                ("usage.stats.column.cost", 72.),
                ("usage.stats.column.share", 44.),
            ],
            summary.models.is_empty(),
        )
        .child(
            v_flex()
                .gap_0p5()
                .children(summary.models.iter().enumerate().map(|(i, model)| {
                    ui::appear(
                        ("usage-model", i),
                        Self::table_row(("usage-model-row", i))
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_color(ui::fg())
                                            .truncate()
                                            .child(model.model.clone()),
                                    )
                                    // Gentle Shell's answer names no provider.
                                    .when(!model.provider.is_empty(), |d| {
                                        d.child(
                                            ui::chip(model.provider.clone(), ui::info())
                                                .flex_shrink_0(),
                                        )
                                    }),
                            )
                            .child(Self::numeric(64., model.messages.to_string()))
                            .child(Self::numeric(64., format_tokens(model.tokens)))
                            .child(Self::numeric(72., format_cost(model.cost)))
                            .child(Self::numeric(
                                44.,
                                format!("{}%", (model.share * 100.0).round() as i64),
                            )),
                    )
                })),
        )
        .into_any_element()
    }

    /// Per provider; only Gentle Shell 5.0.0 on reports it (the file scan
    /// and older Shells show the provider beside each model, or nothing).
    fn render_providers(providers: &[ProviderStats], cx: &App) -> AnyElement {
        Self::table(
            cx,
            "usage.stats.providers",
            &[
                ("usage.stats.column.provider", 0.),
                ("usage.stats.column.messages", 64.),
                ("usage.stats.column.tokens", 64.),
                ("usage.stats.column.cost", 72.),
                ("usage.stats.column.share", 44.),
            ],
            providers.is_empty(),
        )
        .child(
            v_flex()
                .gap_0p5()
                .children(providers.iter().enumerate().map(|(i, provider)| {
                    ui::appear(
                        ("usage-provider", i),
                        Self::table_row(("usage-provider-row", i))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(ui::fg())
                                    .truncate()
                                    .child(provider.provider.clone()),
                            )
                            .child(Self::numeric(64., provider.messages.to_string()))
                            .child(Self::numeric(64., format_tokens(provider.tokens)))
                            .child(Self::numeric(72., format_cost(provider.cost)))
                            .child(Self::numeric(
                                44.,
                                format!("{}%", (provider.share * 100.0).round() as i64),
                            )),
                    )
                })),
        )
        .into_any_element()
    }

    fn render_projects(summary: &StatsSummary, cx: &App) -> AnyElement {
        Self::table(
            cx,
            "usage.stats.projects",
            &[
                ("usage.stats.column.project", 0.),
                ("usage.stats.column.sessions", 60.),
                ("usage.stats.column.messages", 64.),
                ("usage.stats.column.tokens", 64.),
                ("usage.stats.column.cost", 72.),
            ],
            summary.projects.is_empty(),
        )
        .child(
            v_flex()
                .gap_0p5()
                .children(summary.projects.iter().enumerate().map(|(i, project)| {
                    let path = Path::new(&project.project);
                    let (prefix, leaf) = if path.is_absolute() {
                        ui::split_path(path)
                    } else {
                        (String::new(), project.project.clone())
                    };
                    ui::appear(
                        ("usage-project", i),
                        Self::table_row(("usage-project-row", i))
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(ui::faint())
                                            .child(prefix),
                                    )
                                    .child(
                                        div().min_w_0().truncate().text_color(ui::fg()).child(leaf),
                                    ),
                            )
                            .child(Self::numeric(60., project.sessions.to_string()))
                            .child(Self::numeric(64., project.messages.to_string()))
                            .child(Self::numeric(64., format_tokens(project.tokens)))
                            .child(Self::numeric(72., format_cost(project.cost))),
                    )
                })),
        )
        .into_any_element()
    }
}
