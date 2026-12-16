//! Render: the search field, category chips, grouped rows and key hints.

use crate::shared::button::ActionButton;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::shared::language;
use crate::shared::ui;

use super::{Activity, CATEGORIES, Category, Line, PaletteAction, PaletteEvent, PaletteView, Row};

impl PaletteView {
    fn render_categories(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .id("palette-categories")
            .role(Role::TabList)
            .aria_label(language::text(cx, "palette.categories"))
            .px_4()
            .py_2()
            .gap_1()
            // At 150% or in a narrow window the last chips take a second line.
            .flex_wrap()
            .flex_none()
            .border_b_1()
            .border_color(ui::border())
            .children(CATEGORIES.iter().map(|category| {
                let category = *category;
                let label = category.label(cx);
                let active = category == self.category;
                div()
                    .id(SharedString::from(format!("palette-cat-{category:?}")))
                    .role(Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(active)
                    .debug_selector(move || format!("palette-cat-{category:?}"))
                    .flex_none()
                    .h(rems(28. / 16.))
                    .px_3()
                    .flex()
                    .items_center()
                    .rounded_full()
                    .border_1()
                    .text_size(rems(13. / 16.))
                    .cursor_pointer()
                    .when(active, |d| {
                        d.bg(ui::accent().opacity(0.14))
                            .border_color(ui::accent().opacity(0.45))
                            .text_color(ui::accent())
                    })
                    .when(!active, |d| {
                        d.border_color(gpui_kit::transparent_black())
                            .text_color(ui::muted())
                            .hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_category(category, window, cx)
                    }))
                    .child(label)
                    .test_support()
            }))
    }

    fn render_row(&self, i: usize, row: &Row, cx: &mut Context<Self>) -> impl IntoElement {
        let pending = row.pending;
        let selected = i == self.selected && !pending;
        let action = row.action.clone();
        let renaming = self
            .renaming
            .as_ref()
            .filter(|(index, _)| Some(*index) == row.workspace)
            .map(|(_, state)| state.clone());
        let activity = row
            .workspace
            .and_then(|index| self.workspaces.iter().find(|w| w.index == index))
            .and_then(|w| activity_badge(w.activity, cx));
        h_flex()
            .id(("palette-row", i))
            .role(Role::ListBoxOption)
            .aria_label(row.title.clone())
            .aria_selected(selected)
            .group("palette-row")
            .relative()
            .h(rems(44. / 16.))
            .flex_none()
            .pl_3()
            .pr_2()
            .gap_3()
            .rounded_lg()
            .when(!pending, |d| d.cursor_pointer())
            .when(selected, |d| d.bg(ui::raised()))
            .when(!selected && !pending, |d| {
                d.hover(|s| s.bg(ui::surface_hover()))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.renaming.is_none() {
                    Self::run(&action, pending, cx);
                }
            }))
            .when(selected, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(rems(11. / 16.))
                        .h(rems(22. / 16.))
                        .w(rems(3. / 16.))
                        .rounded_full()
                        .bg(ui::accent()),
                )
            })
            .child(
                div()
                    .size(rems(28. / 16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_lg()
                    .border_1()
                    .border_color(ui::border_strong())
                    .bg(ui::well())
                    .text_color(if pending {
                        ui::faint()
                    } else if selected || row.current {
                        ui::accent()
                    } else {
                        ui::muted()
                    })
                    .child(Icon::new(row.icon).small()),
            )
            .map(|d| match renaming {
                Some(state) => d.child(
                    ui::field()
                        .h(rems(30. / 16.))
                        .w(rems(280. / 16.))
                        .child(div().flex_1().child(Input::new(&state).appearance(false)))
                        .child(
                            ui::key_button("palette-rename-enter", "↵")
                                .aria_label(language::text(cx, "palette.row.rename"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.press_enter(window, cx);
                                }))
                                .test_support(),
                        ),
                ),
                None => d.child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .max_w(rems(360. / 16.))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_size(rems(14. / 16.))
                                .text_color(if pending { ui::faint() } else { ui::fg() })
                                .child(row.title.clone()),
                        )
                        .when(!row.meta.is_empty(), |d| {
                            // Supplementary (a skill's source can be a long
                            // package spec): truncated, whole in the tooltip.
                            let meta = SharedString::from(row.meta.clone());
                            d.child(
                                div()
                                    .id(("palette-row-meta", i))
                                    .min_w_0()
                                    .max_w(rems(240. / 16.))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_xs()
                                    .text_color(ui::faint())
                                    .child(meta.clone())
                                    .tooltip(move |window, cx| {
                                        ui::tooltip(meta.clone()).build(window, cx)
                                    }),
                            )
                        })
                        .children(activity)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_xs()
                                .text_color(if pending { ui::faint() } else { ui::muted() })
                                .child(row.detail.clone()),
                        ),
                ),
            })
            .when_some(row.workspace, |d, index| {
                let deletable = self.workspaces.len() > 1;
                d.child(
                    h_flex()
                        .gap_0p5()
                        .flex_none()
                        .invisible()
                        .when(selected, |d| d.visible())
                        .group_hover("palette-row", |s| s.visible())
                        .child(
                            ActionButton::new(("ws-rename", index))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::Pencil))
                                .tooltip(language::text(cx, "palette.row.rename"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.start_rename(index, window, cx);
                                })),
                        )
                        .when(deletable, |d| {
                            d.child(
                                ActionButton::new(("ws-delete", index))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::X))
                                    .tooltip(language::text(cx, "palette.row.delete_workspace"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.emit(PaletteEvent::Run(PaletteAction::DeleteWorkspace(
                                            index,
                                        )));
                                    })),
                            )
                        }),
                )
            })
            .test_support()
    }

    fn render_empty(&self, cx: &App) -> AnyElement {
        let loading = match self.category {
            Category::Files => self.files.is_none(),
            Category::Branches => self.branches.is_none(),
            _ => false,
        };
        let text = if loading {
            if self.category == Category::Files {
                language::text(cx, "palette.empty.indexing_files")
            } else {
                language::text(cx, "palette.empty.reading_branches")
            }
        } else if self.category == Category::Branches && self.needle.text.is_empty() {
            language::text(cx, "palette.empty.no_branches")
        } else {
            language::text(cx, "palette.empty.no_matches")
        };
        h_flex()
            .justify_center()
            .gap_2()
            .py_8()
            .text_sm()
            .text_color(ui::muted())
            .when(loading, |d| d.child(Spinner::new().small()))
            .child(text)
            .into_any_element()
    }
}

/// "needs you" or "working", with a dot in the tab bar's colors; nothing
/// while every agent of the workspace is idle.
fn activity_badge(activity: Activity, cx: &App) -> Option<Div> {
    let (count, one, many, color) = if activity.needs_you > 0 {
        (
            activity.needs_you,
            "palette.activity.needs_you",
            "palette.activity.needs_you_other",
            ui::warning(),
        )
    } else if activity.working > 0 {
        (
            activity.working,
            "palette.activity.working",
            "palette.activity.working",
            ui::accent(),
        )
    } else {
        return None;
    };
    let label = if count == 1 {
        language::text(cx, one)
    } else {
        format!("{count} {}", language::text(cx, many))
    };
    Some(
        h_flex()
            .flex_none()
            .gap_1()
            .text_xs()
            .text_color(color)
            .child(div().size(rems(6. / 16.)).rounded_full().bg(color))
            .child(label),
    )
}

impl Render for PaletteView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.rows.is_empty();
        let mut list = v_flex()
            .id("palette-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_2()
            .pb_2();
        for line in &self.lines {
            list = match line {
                Line::Header(group) => list.child(
                    div()
                        .flex_none()
                        .px_3()
                        .pt_3()
                        .pb_1p5()
                        .text_size(rems(12. / 16.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(ui::muted())
                        .child(group.clone()),
                ),
                Line::Row(i) => list.child(self.render_row(*i, &self.rows[*i], cx)),
            };
        }
        if empty {
            list = list.child(self.render_empty(cx));
        }
        // Enter and Escape finish a rename in progress (`press_enter`,
        // `press_escape`), so their controls say so.
        let renaming = self.renaming.is_some();
        let enter_label = language::text(
            cx,
            if renaming {
                "palette.footer.rename"
            } else {
                "palette.footer.run"
            },
        );
        let escape_label = language::text(
            cx,
            if renaming {
                "palette.footer.cancel_rename"
            } else {
                "palette.footer.close"
            },
        );
        let panel = v_flex()
            .id("palette")
            .w(rems(680. / 16.))
            .h(rems(560. / 16.))
            .max_w_full()
            .max_h_full()
            .rounded_2xl()
            .border_1()
            .border_color(ui::border_strong())
            .bg(ui::screen_bg())
            .shadow_2xl()
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .h(rems(56. / 16.))
                    .flex_none()
                    .px_4()
                    .gap_3()
                    .border_b_1()
                    .border_color(ui::border())
                    .child(Icon::new(IconName::Search).text_color(ui::muted()))
                    .child(
                        div()
                            .flex_1()
                            .text_size(rems(1.))
                            .child(Input::new(&self.query).appearance(false)),
                    )
                    .child(
                        ActionButton::new("palette-close")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::X))
                            .tooltip(escape_label.clone())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.press_escape(window, cx)),
                            ),
                    ),
            )
            .child(self.render_categories(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(list)
                    .vertical_scrollbar(&self.scroll),
            )
            .child(
                h_flex()
                    .h(rems(44. / 16.))
                    .flex_none()
                    .px_4()
                    .gap_4()
                    .border_t_1()
                    .border_color(ui::border())
                    .child(
                        ui::hint_row([
                            ui::hint(
                                ["↑", "↓"].map(ui::kbd),
                                language::text(cx, "palette.footer.navigate"),
                            ),
                            ui::hint(
                                [ui::key_button("palette-run", "↵")
                                    .aria_label(enter_label)
                                    .debug_selector(|| "palette-run".into())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.press_enter(window, cx)
                                    }))
                                    .test_support()],
                                language::text(cx, "palette.footer.run"),
                            ),
                            ui::hint(
                                ["←", "→"].map(ui::kbd),
                                language::text(cx, "palette.footer.category"),
                            ),
                            ui::hint(
                                self.switch_keys.iter().map(|k| ui::kbd(k.clone())),
                                language::text(cx, "palette.footer.switch_workspaces"),
                            ),
                        ])
                        .debug_selector(|| "palette-hints".into()),
                    )
                    .child(ui::hint(
                        [ui::key_button("palette-close", "esc")
                            .aria_label(escape_label)
                            .debug_selector(|| "palette-esc".into())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.press_escape(window, cx)),
                            )
                            .test_support()],
                        language::text(cx, "palette.footer.close"),
                    )),
            );

        div()
            .id("palette-backdrop")
            .absolute()
            .inset_0()
            .flex()
            // Centered like every other screen (`ui::screen`); the fixed
            // height keeps it from jumping as results change.
            .items_center()
            .justify_center()
            .p(rems(32. / 16.))
            .occlude()
            .capture_key_down(cx.listener(Self::on_key_down))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Close)))
            .child(ui::pop_in(
                "palette-in",
                div().flex().max_w_full().max_h_full().child(panel),
            ))
    }
}
