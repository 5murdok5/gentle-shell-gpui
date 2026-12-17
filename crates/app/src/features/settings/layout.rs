//! The Configuration screen's building blocks, so every page reads alike:
//!
//! - [`section`]: a group of settings, a card headed by an icon tile and a
//!   title (optionally [`section_described`], with a line saying what it's
//!   for).
//! - [`setting`]: one setting, its name and what it does on the left and
//!   its control on the right (it wraps below in a narrow page);
//!   [`stacked`] puts a wide control (a text area, a grid) under its name.
//! - [`switch`]: an on/off setting's control.
//! - [`row`] and [`pending_row`]: a read-only fact and its value.
//! - [`note`]: a hint, a warning or an error inside a group.
//! - [`actions`]: a group's buttons, at its end.
//!
//! Rows are separated by the thin Settings line (`border().opacity(0.5)`);
//! no other lines are added.

use gpui_kit::assets::IconName;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::shared::ui;

/// The row line between settings.
fn row_line() -> Hsla {
    ui::border().opacity(0.5)
}

/// A read-only fact: its name, and its value in the code font.
pub(super) fn row(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
) -> impl IntoElement {
    labelled(label).child(
        div()
            .flex_1()
            .min_w_0()
            .text_size(ui::code_rems(12.))
            .font_family(ui::mono())
            .text_color(ui::fg())
            .child(value.into()),
    )
}

/// A row whose value is still being checked: a small spinner and `text`.
pub(super) fn pending_row(
    label: impl Into<SharedString>,
    text: impl Into<SharedString>,
) -> impl IntoElement {
    labelled(label).child(
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .text_xs()
            .text_color(ui::muted())
            .child(Spinner::new().xsmall().color(ui::muted()))
            .child(text.into()),
    )
}

/// A requirement and whether it's met: its name, a check (`Success`) or a
/// warning icon, and what was found.
pub(super) fn status_row(
    label: impl Into<SharedString>,
    tone: Tone,
    value: impl Into<SharedString>,
) -> impl IntoElement {
    let (color, icon) = tone.look();
    labelled(label).child(
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .items_start()
            .child(
                div()
                    .flex_none()
                    .pt(rems(1. / 16.))
                    .child(Icon::new(icon).xsmall().text_color(color)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(ui::code_rems(12.))
                    .font_family(ui::mono())
                    .text_color(ui::fg())
                    .child(value.into()),
            ),
    )
}

fn labelled(label: impl Into<SharedString>) -> Div {
    let label = label.into();
    h_flex()
        .gap_3()
        .py_2()
        .items_start()
        .border_t_1()
        .border_color(row_line())
        .child(
            div()
                .w(relative(0.32))
                .max_w(rems(200. / 16.))
                .flex_shrink_0()
                .truncate()
                .text_sm()
                .text_color(ui::muted())
                .child(label),
        )
}

/// A group of settings: a card headed by the group's icon on a soft tile
/// and its title. Its rows follow.
pub(super) fn section(icon: IconName, title: impl Into<SharedString>) -> Div {
    section_head(icon, title.into(), None)
}

/// [`section`] with a line under its title saying what the group is for.
pub(super) fn section_described(
    icon: IconName,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
) -> Div {
    section_head(icon, title.into(), Some(description.into()))
}

fn section_head(icon: IconName, title: SharedString, description: Option<SharedString>) -> Div {
    ui::card()
        .p_5()
        .gap_1()
        // A soft lift off the page, so groups read as cards.
        .shadow(vec![BoxShadow {
            color: ui::backdrop().opacity(0.14),
            offset: point(px(0.), px(2.)),
            blur_radius: px(10.),
            spread_radius: px(0.),
            inset: false,
        }])
        .child(
            h_flex()
                .pb_3()
                .gap_3()
                .items_start()
                .child(
                    div()
                        .flex_none()
                        .size(rems(32. / 16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_lg()
                        .bg(ui::accent().opacity(0.12))
                        .child(Icon::new(icon).small().text_color(ui::accent())),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ui::fg())
                                .child(title),
                        )
                        .children(
                            description
                                .map(|text| div().text_xs().text_color(ui::muted()).child(text)),
                        ),
                ),
        )
}

/// One setting: its `title` and (optional) `hint` on the left, its
/// `control` on the right. In a narrow page the control wraps below.
pub(super) fn setting(
    title: impl Into<SharedString>,
    hint: Option<SharedString>,
    control: impl IntoElement,
) -> Div {
    h_flex()
        .w_full()
        .py_3()
        .gap_x_4()
        .gap_y_2()
        .flex_wrap()
        .items_center()
        .justify_between()
        .border_t_1()
        .border_color(row_line())
        .child(name(title.into(), hint).flex_1().min_w(rems(180. / 16.)))
        .child(div().flex_none().max_w_full().child(control))
}

/// A setting whose control is wide (a text area, a grid of choices): its
/// name and hint above, the control under them at full width.
pub(super) fn stacked(
    title: impl Into<SharedString>,
    hint: Option<SharedString>,
    content: impl IntoElement,
) -> Div {
    v_flex()
        .w_full()
        .py_3()
        .gap_2()
        .border_t_1()
        .border_color(row_line())
        .child(name(title.into(), hint))
        .child(div().w_full().min_w_0().child(content))
}

/// A setting's name and what it does.
fn name(title: SharedString, hint: Option<SharedString>) -> Div {
    v_flex()
        .gap_0p5()
        .child(div().text_sm().text_color(ui::fg()).child(title))
        .children(hint.map(|hint| div().text_xs().text_color(ui::muted()).child(hint)))
}

/// An on/off setting's control, in the accent color. `on_change` gets the
/// value asked for (pass `cx.listener(|this, on: &bool, window, cx| …)`).
pub(super) fn switch(
    id: impl Into<ElementId>,
    on: bool,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Switch {
    Switch::new(id)
        .checked(on)
        .color(ui::accent())
        .on_click(on_change)
}

/// What a [`note`] is about.
#[derive(Clone, Copy)]
pub(super) enum Tone {
    Info,
    Success,
    Warning,
    Danger,
}

impl Tone {
    fn look(self) -> (Hsla, IconName) {
        match self {
            Tone::Info => (ui::info(), IconName::Info),
            Tone::Success => (ui::success(), IconName::CircleCheck),
            Tone::Warning => (ui::warning(), IconName::TriangleAlert),
            Tone::Danger => (ui::danger(), IconName::CircleX),
        }
    }
}

/// A hint, a warning or an error inside a group: its icon and text on a
/// soft tint of its tone.
pub(super) fn note(tone: Tone, text: impl Into<SharedString>) -> Div {
    let text = text.into();
    #[cfg(test)]
    let detail_selector = format!("remote-error-detail:{text}");
    let (color, icon) = tone.look();
    h_flex()
        .w_full()
        .gap_2()
        .items_start()
        .px_3()
        .py_2()
        .rounded_lg()
        .bg(color.opacity(0.08))
        .child(
            div()
                .flex_none()
                .pt(rems(1. / 16.))
                .child(Icon::new(icon).xsmall().text_color(color)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(ui::muted())
                .when(cfg!(test), |element| {
                    #[cfg(test)]
                    {
                        element.debug_selector(|| detail_selector.clone())
                    }
                    #[cfg(not(test))]
                    {
                        element
                    }
                })
                .child(text),
        )
}

/// A group's buttons, at its end, the main one last.
pub(super) fn actions() -> Div {
    h_flex()
        .w_full()
        .pt_3()
        .gap_2()
        .flex_wrap()
        .justify_end()
        .border_t_1()
        .border_color(row_line())
}

/// A text field in the app's frame (`ui::field`): the well, the input
/// border, the same height everywhere; outlined in the danger color while
/// `invalid`. Pass an `Input::new(..).appearance(false)`.
pub(super) fn field(input: impl IntoElement, invalid: bool) -> Div {
    ui::field()
        .w_full()
        .when(invalid, |d| d.border_color(ui::danger()))
        .child(div().flex_1().min_w_0().child(input))
}

pub(super) fn or_dash(value: &Option<String>, fallback: &str) -> String {
    value.clone().unwrap_or_else(|| fallback.to_string())
}

/// A labelled control: [`setting`] without a hint. `dim` greys its name
/// out while the control doesn't apply.
pub(super) fn control(label: impl Into<SharedString>, dim: bool, control: impl IntoElement) -> Div {
    let label: SharedString = label.into();
    setting(label, None, control).when(dim, |row| row.opacity(0.6))
}
