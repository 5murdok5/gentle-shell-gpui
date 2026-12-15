//! The effort (thinking level) control and its slider card.

use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::features::session::SessionView;
use crate::shared::language;
use crate::shared::ui;

impl SessionView {
    /// Open the same effort card as the composer's thinking button.
    pub(crate) fn open_effort_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.models.current.as_ref().is_some_and(|m| m.reasoning)
            || self.models.thinking_levels.is_empty()
        {
            self.note(language::text(cx, "session.picker.no_reasoning_levels"), cx);
            return;
        }
        self.set_model_picker(false, window, cx);
        self.focus_composer(window, cx);
        self.usage.context_details_open = false;
        self.usage.session_details_expanded = false;
        self.live.effort_picker = true;
        cx.notify();
    }

    /// The effort (thinking level) control: the level's icon and name in
    /// the composer bar (the name drops only in a tiny pane, where the
    /// tooltip still says it). It opens a card with a slider in Gentle
    /// Shell's rose gradient, one stop per level the model accepts; click,
    /// drag or pick a label below it; or ←/→ (↓/↑) a level at a time, and
    /// Enter or Esc to close it.
    pub(super) fn render_effort_picker(
        &self,
        tiny: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let levels = self.models.thinking_levels.clone();
        let current = self.models.thinking.clone();
        let name = effort_name(cx, &current);
        let index = effort_index(&levels, &current);
        let fraction = effort_fraction(&levels, &current);
        // Glide only right after a change: the card's elements are rebuilt
        // each time it opens, and a finished glide must not replay then.
        let from = match self.live.effort_moved_at {
            Some(at) if at.elapsed() < EFFORT_MOTION => self.live.effort_from,
            _ => fraction,
        };
        let moves = self.live.effort_moves;
        let weak = cx.entity().downgrade();
        let effort_tip = format!(
            "{} {name}. {}",
            language::text(cx, "session.picker.effort.tooltip.prefix"),
            language::text(cx, "session.picker.effort.tooltip.suffix"),
        );
        let trigger = Button::new("thinking")
            .ghost()
            .xsmall()
            .text_color(ui::muted())
            .icon(Icon::new(effort_icon(&current)))
            .tooltip(effort_tip)
            .when(!tiny, |b| b.label(name.clone()));
        let toggle = weak.clone();
        Popover::new("effort-popover")
            .anchor(Anchor::BottomLeft)
            .trigger(trigger)
            .open(self.live.effort_picker)
            .on_open_change(move |open, _, cx| {
                let _ = toggle.update(cx, |this, cx| {
                    this.live.effort_picker = *open;
                    if *open {
                        this.live.model_picker = false;
                        this.usage.context_details_open = false;
                        this.usage.session_details_expanded = false;
                    } else {
                        this.live.escape_closed = Some(Instant::now());
                    }
                    cx.notify();
                });
            })
            .w(rems(EFFORT_W / 16.))
            .appearance(false)
            .content(move |_, window, cx| {
                let keys = ui::PopoverKeys::new("effort-keys", 0, window, cx);
                let step = {
                    let (levels, current, weak) = (levels.clone(), current.clone(), weak.clone());
                    move |up: bool, _: &mut Window, cx: &mut App| {
                        if let Some(level) = effort_step(&levels, &current, up) {
                            let level = level.to_string();
                            let _ = weak.update(cx, |this, cx| this.set_thinking(level, cx));
                        }
                    }
                };
                let (title, detail) = effort_copy(&current);
                let (title, detail) = (language::text(cx, title), language::text(cx, detail));
                let card = v_flex()
                    .p(rems(EFFORT_PAD / 16.))
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Icon::new(effort_icon(&current))
                                    .small()
                                    .text_color(ui::petal()),
                            )
                            .child(ui::section_label(language::text(
                                cx,
                                "session.picker.effort",
                            )))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .font_family(ui::mono())
                                    .text_size(ui::code_rems(11.))
                                    .text_color(ui::muted())
                                    .child(name.clone()),
                            ),
                    )
                    .child(
                        v_flex()
                            .items_center()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(rems(17. / 16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(ui::petal())
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(rems(12. / 16.))
                                    .text_color(ui::muted())
                                    .child(detail),
                            ),
                    )
                    .child(effort_slider(
                        &levels, &current, fraction, from, moves, &weak,
                    ))
                    .child(effort_labels(cx, &levels, index, &weak))
                    .child(thinking_switch(cx));
                let card = keys.slider(card, step);
                ui::island(cx)
                    .w_full()
                    .child(ui::popover_in(ElementId::Name("effort-in".into()), card))
                    .into_any_element()
            })
    }

    /// Set the thinking level from the effort card; the knob springs from
    /// where it was. Goes back if the backend refuses the level.
    fn set_thinking(&mut self, level: String, cx: &mut Context<Self>) {
        if self.models.thinking == level {
            return;
        }
        self.live.effort_from =
            effort_fraction(&self.models.thinking_levels, &self.models.thinking);
        self.live.effort_moved_at = Some(Instant::now());
        self.live.effort_moves += 1;
        let previous = std::mem::replace(&mut self.models.thinking, level.clone());
        cx.notify();
        self.request(
            serde_json::json!({"type": "set_thinking_level", "level": level}),
            cx,
            move |this, result, cx| {
                if this.report(result).is_none() {
                    this.models.thinking = previous;
                    cx.notify();
                } else {
                    cx.emit(crate::features::session::SessionEvent::Effort(
                        this.models.thinking.clone(),
                    ));
                }
            },
        );
    }
}

/// The effort card's width and padding.
const EFFORT_W: f32 = 320.;
const EFFORT_PAD: f32 = 16.;
/// The slider fills the card inside its padding and 1 px border.
const EFFORT_TRACK_W: f32 = EFFORT_W - 2. * EFFORT_PAD - 2.;
const EFFORT_TRACK_H: f32 = 40.;
/// Gap between the track's edge and the knob.
const EFFORT_INSET: f32 = 3.;
const EFFORT_KNOB: f32 = EFFORT_TRACK_H - 2. * EFFORT_INSET;
/// How far the knob's left edge travels from the lowest to the highest stop.
const EFFORT_SPAN: f32 = EFFORT_TRACK_W - 2. * EFFORT_INSET - EFFORT_KNOB;
/// Knob glide after a change.
const EFFORT_MOTION: Duration = Duration::from_millis(420);
/// Pixel sparkles in the slider's fill, after the rose's pixel art: x along
/// the track (0..=1), y and size in px, and a twinkle phase. The fill clips
/// them, so more show the higher the effort.
const EFFORT_SPARKLES: [(f32, f32, f32, f32); 16] = [
    (0.07, 13., 2., 0.10),
    (0.12, 25., 3., 0.55),
    (0.18, 9., 2., 0.80),
    (0.24, 21., 2., 0.30),
    (0.30, 14., 3., 0.65),
    (0.37, 27., 2., 0.05),
    (0.43, 8., 2., 0.45),
    (0.49, 18., 3., 0.90),
    (0.55, 28., 2., 0.20),
    (0.61, 11., 2., 0.70),
    (0.67, 22., 3., 0.35),
    (0.72, 7., 2., 0.85),
    (0.78, 16., 2., 0.15),
    (0.84, 26., 3., 0.60),
    (0.90, 12., 2., 0.40),
    (0.95, 20., 2., 0.95),
];

fn effort_index(levels: &[String], level: &str) -> usize {
    levels.iter().position(|l| l == level).unwrap_or(0)
}

/// The level an arrow moves to from `level`: one stop up or down, staying
/// at the ends. `None` when the model has no levels.
fn effort_step<'a>(levels: &'a [String], level: &str, up: bool) -> Option<&'a str> {
    let stops = vec![true; levels.len()];
    let at = Some(effort_index(levels, level));
    let to = if up {
        gentle_core::list_nav::next(at, &stops)
    } else {
        gentle_core::list_nav::prev(at, &stops)
    }?;
    levels.get(to).map(String::as_str)
}

/// Where `level` sits along the slider: 0 at the lowest stop, 1 at the
/// highest. Unknown levels sit at the start.
fn effort_fraction(levels: &[String], level: &str) -> f32 {
    if levels.len() < 2 {
        return 0.;
    }
    effort_index(levels, level) as f32 / (levels.len() - 1) as f32
}

/// The x of stop `index`'s center, where the knob's center rests.
fn effort_stop_x(index: usize, count: usize) -> f32 {
    let fraction = if count < 2 {
        0.
    } else {
        index as f32 / (count - 1) as f32
    };
    EFFORT_INSET + EFFORT_KNOB / 2. + EFFORT_SPAN * fraction
}

/// The fill reaches just past the knob at `fraction`.
fn effort_fill_w(fraction: f32) -> f32 {
    2. * EFFORT_INSET + EFFORT_KNOB + EFFORT_SPAN * fraction
}

/// The card's headline and what the level costs, as their keys.
fn effort_copy(level: &str) -> (&'static str, &'static str) {
    match level {
        "off" => (
            "session.picker.effort.off.title",
            "session.picker.effort.off.detail",
        ),
        "minimal" => (
            "session.picker.effort.minimal.title",
            "session.picker.effort.minimal.detail",
        ),
        "low" => (
            "session.picker.effort.low.title",
            "session.picker.effort.low.detail",
        ),
        "medium" => (
            "session.picker.effort.medium.title",
            "session.picker.effort.medium.detail",
        ),
        "high" => (
            "session.picker.effort.high.title",
            "session.picker.effort.high.detail",
        ),
        "xhigh" => (
            "session.picker.effort.xhigh.title",
            "session.picker.effort.xhigh.detail",
        ),
        "max" => (
            "session.picker.effort.max.title",
            "session.picker.effort.max.detail",
        ),
        _ => (
            "session.picker.effort.other.title",
            "session.picker.effort.other.detail",
        ),
    }
}

/// The level's name in the interface language, from the catalog. A level
/// the catalog does not know keeps its raw id.
fn effort_name(cx: &App, level: &str) -> String {
    language::text_or(cx, &effort_level_key(level, "name"), level)
}

/// The level's short name, for the label under its stop on the slider.
fn effort_short_name(cx: &App, level: &str) -> String {
    language::text_or(cx, &effort_level_key(level, "short"), level)
}

/// The catalog key for a level's name or short name
/// (`session.picker.effort.medium.name`).
fn effort_level_key(level: &str, form: &str) -> String {
    format!("session.picker.effort.{level}.{form}")
}

/// The wine the rose's pixels fade into: the start of the slider's gradient.
fn effort_deep() -> Hsla {
    let petal = ui::petal();
    hsla(petal.h, petal.s * 0.7, petal.l * 0.32, 1.)
}

/// Each level's mark, from resting to all-out. No brain: that is Engram's
/// memory mark, right next to this chip.
fn effort_icon(level: &str) -> IconName {
    match level {
        "off" => IconName::Moon,
        "minimal" => IconName::Feather,
        "low" => IconName::Leaf,
        "high" => IconName::Atom,
        "xhigh" => IconName::Zap,
        "max" => IconName::Flame,
        _ => IconName::Lightbulb,
    }
}

/// The slider: a pill whose rose fill glides with the knob, twinkling pixel
/// sparkles inside it, and one hit zone per stop (click or drag across).
fn effort_slider(
    levels: &[String],
    current: &str,
    fraction: f32,
    from: f32,
    moves: u64,
    weak: &WeakEntity<SessionView>,
) -> Div {
    let count = levels.len();
    let sparkle = {
        let petal = ui::petal();
        hsla(petal.h, 0.9, 0.93, 1.)
    };
    let glide = move |t: f32| from + (fraction - from) * ui::spring(t);
    let fill = div()
        .absolute()
        .left_0()
        .top_0()
        .bottom_0()
        .rounded_full()
        .overflow_hidden()
        .bg(linear_gradient(
            90.,
            linear_color_stop(effort_deep(), 0.),
            linear_color_stop(ui::petal(), 1.),
        ))
        .children(
            EFFORT_SPARKLES
                .iter()
                .enumerate()
                .map(|(i, &(x, y, size, phase))| {
                    div()
                        .absolute()
                        .left(rems((x * EFFORT_TRACK_W) / 16.))
                        .top(rems(y / 16.))
                        .size(px(size))
                        .bg(sparkle)
                        .with_animation(
                            ElementId::NamedInteger("effort-sparkle".into(), i as u64),
                            Animation::new(Duration::from_millis(1400 + (i as u64 % 5) * 260))
                                .repeat(),
                            move |el, t| {
                                let wave = 0.5 + 0.5 * (std::f32::consts::TAU * (t + phase)).sin();
                                el.opacity(0.15 + 0.85 * wave)
                            },
                        )
                }),
        )
        .with_animation(
            ElementId::NamedInteger("effort-fill".into(), moves),
            Animation::new(EFFORT_MOTION),
            move |el, t| el.w(rems(effort_fill_w(glide(t)) / 16.)),
        );
    let knob = div()
        .absolute()
        .top(rems(EFFORT_INSET / 16.))
        .size(rems(EFFORT_KNOB / 16.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(ui::fg())
        .shadow(vec![
            BoxShadow {
                color: ui::backdrop().opacity(0.4),
                offset: point(px(0.), px(2.)),
                blur_radius: px(6.),
                spread_radius: px(0.),
                inset: false,
            },
            BoxShadow {
                color: ui::petal().opacity(0.2 + 0.4 * fraction),
                offset: point(px(0.), px(0.)),
                blur_radius: px(18.),
                spread_radius: px(1.),
                inset: false,
            },
        ])
        .child(
            Icon::new(effort_icon(current))
                .xsmall()
                .text_color(effort_deep()),
        )
        .with_animation(
            ElementId::NamedInteger("effort-knob".into(), moves),
            Animation::new(EFFORT_MOTION),
            move |el, t| el.left(rems((EFFORT_INSET + EFFORT_SPAN * glide(t)) / 16.)),
        );
    let zones = levels.iter().enumerate().map(|(i, level)| {
        let left = if i == 0 {
            0.
        } else {
            (effort_stop_x(i - 1, count) + effort_stop_x(i, count)) / 2.
        };
        let right = if i + 1 == count {
            EFFORT_TRACK_W
        } else {
            (effort_stop_x(i, count) + effort_stop_x(i + 1, count)) / 2.
        };
        let (down, drag) = (weak.clone(), weak.clone());
        let (pick, over) = (level.clone(), level.clone());
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(rems(left / 16.))
            .w(rems((right - left) / 16.))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                let _ = down.update(cx, |this, cx| this.set_thinking(pick.clone(), cx));
            })
            .on_mouse_move(move |event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    let _ = drag.update(cx, |this, cx| this.set_thinking(over.clone(), cx));
                }
            })
    });
    div()
        .relative()
        .w(rems(EFFORT_TRACK_W / 16.))
        .h(rems(EFFORT_TRACK_H / 16.))
        .rounded_full()
        .bg(ui::well())
        .child(fill)
        .child(knob)
        .children(zones)
}

/// Level names under their stops; the current one in the brand color.
fn effort_labels(cx: &App, levels: &[String], index: usize, weak: &WeakEntity<SessionView>) -> Div {
    let count = levels.len();
    div()
        .relative()
        .w(rems(EFFORT_TRACK_W / 16.))
        .h(rems(1.))
        .children(levels.iter().enumerate().map(|(i, level)| {
            let weak = weak.clone();
            let pick = level.clone();
            div()
                .id(("effort-label", i))
                .role(Role::ListBoxOption)
                .aria_label(effort_name(cx, level))
                .aria_selected(i == index)
                .absolute()
                .top_0()
                .left(rems((effort_stop_x(i, count) - 22.) / 16.))
                .w(rems(44. / 16.))
                .flex()
                .justify_center()
                .font_family(ui::mono())
                .text_size(ui::code_rems(10.5))
                .cursor_pointer()
                .text_color(if i == index { ui::petal() } else { ui::faint() })
                .hover(|s| s.text_color(ui::fg()))
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| this.set_thinking(pick.clone(), cx));
                })
                .child(effort_short_name(cx, level))
                .test_support()
        }))
}

/// Whether thinking shows in the chat: beside the effort, since the two are
/// easy to confuse, and saying that hiding it changes only the view.
fn thinking_switch(cx: &App) -> Div {
    let choices = [
        language::text(cx, "session.picker.effort.thinking.hide"),
        language::text(cx, "session.picker.effort.thinking.show"),
    ];
    let shown = crate::features::session::thinking_view::shown(cx);
    h_flex()
        .w_full()
        .pt_1()
        .gap_3()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .text_size(rems(12. / 16.))
                        .text_color(ui::fg())
                        .child(language::text(cx, "session.picker.effort.thinking.label")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(ui::faint())
                        .child(language::text(cx, "session.picker.effort.thinking.hint")),
                ),
        )
        .child(ui::segmented(
            "effort-thinking-shown",
            language::text(cx, "session.picker.effort.thinking.label"),
            &choices,
            Some(usize::from(shown)),
            |choice, _, cx| crate::features::session::thinking_view::set_shown(*choice == 1, cx),
        ))
}

#[cfg(test)]
mod tests {
    use super::{
        EFFORT_INSET, EFFORT_KNOB, EFFORT_TRACK_W, effort_fill_w, effort_fraction,
        effort_level_key, effort_name, effort_short_name, effort_step, effort_stop_x,
    };
    use crate::shared::language;
    use gpui_kit::TestAppContext;

    /// The level names the interface draws are the catalog's, in every
    /// language: a level is the app's own text, not Pi's id.
    #[test]
    fn every_effort_level_has_a_name_and_a_short_form_in_the_catalog() {
        let catalog = gentle_core::locale::Catalog::builtin();
        for level in gentle_core::profiles::THINKING_LEVELS {
            for form in ["name", "short"] {
                // The key the code asks for, so the two cannot drift apart.
                let key = effort_level_key(level, form);
                assert!(
                    catalog.lookup("en", &key).is_some(),
                    "`{key}` has no English text"
                );
                assert!(
                    catalog.lookup("es", &key).is_some(),
                    "`{key}` has no Spanish text"
                );
            }
        }
    }

    /// The names the interface draws come from the catalog, in the language
    /// in use, and a level the catalog does not know keeps its raw id
    /// (#689).
    #[gpui::test]
    fn the_level_names_come_from_the_catalog(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            language::use_for_test("es", cx);
        });
        cx.update(|cx| {
            assert_eq!(effort_name(cx, "medium"), "medio");
            assert_eq!(effort_name(cx, "high"), "alto");
            assert_eq!(effort_short_name(cx, "max"), "máx");
            // Pi's id is what the catalog falls back to for a level it
            // does not know.
            assert_eq!(effort_name(cx, "ultra"), "ultra");
            assert_eq!(effort_short_name(cx, "ultra"), "ultra");
        });
    }

    #[test]
    fn arrows_step_one_level_and_stop_at_the_ends() {
        let levels: Vec<String> = ["off", "low", "medium", "high"].map(String::from).to_vec();
        assert_eq!(effort_step(&levels, "low", true), Some("medium"));
        assert_eq!(effort_step(&levels, "low", false), Some("off"));
        // A slider doesn't wrap: the ends stay where they are.
        assert_eq!(effort_step(&levels, "high", true), Some("high"));
        assert_eq!(effort_step(&levels, "off", false), Some("off"));
        // A model without levels has nothing to step through.
        assert_eq!(effort_step(&[], "off", true), None);
    }

    #[test]
    fn effort_stops_span_the_track_and_unknown_levels_sit_at_the_start() {
        let levels: Vec<String> = ["off", "low", "medium", "high", "xhigh"]
            .map(String::from)
            .to_vec();
        assert_eq!(effort_fraction(&levels, "off"), 0.);
        assert_eq!(effort_fraction(&levels, "medium"), 0.5);
        assert_eq!(effort_fraction(&levels, "xhigh"), 1.);
        // A level the model doesn't list (e.g. after a model switch).
        assert_eq!(effort_fraction(&levels, "max"), 0.);
        // A model with one level has nowhere to slide.
        assert_eq!(effort_fraction(&levels[..1], "off"), 0.);
        // The knob's center rests inside the track at both ends.
        assert_eq!(effort_stop_x(0, 5), EFFORT_INSET + EFFORT_KNOB / 2.);
        assert_eq!(
            effort_stop_x(4, 5),
            EFFORT_TRACK_W - EFFORT_INSET - EFFORT_KNOB / 2.
        );
        // At the top the fill reaches the track's end, never past it.
        assert_eq!(effort_fill_w(1.), EFFORT_TRACK_W);
    }
}
