//! Configuration › Appearance's choices drawn as miniatures
//! (`miniatures.rs`): a grid of tiles per choice, the chosen one marked, a
//! visible keyboard focus, and a summary that follows the tile under the
//! pointer or the focus. The page measures its own width; fewer columns come
//! first, then the miniatures yield to the page's plain controls
//! (`gentle_core::appearance_preview`). Choosing a tile writes the same
//! setting the plain control does.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gentle_core::appearance_preview::{self, Fit, Grid};
use gentle_core::list_nav;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::SettingsView;
use super::navigation::SettingsPage;
use crate::shared::{language, ui};

/// A row of choices drawn as miniatures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Group {
    Input,
    Width,
    TaskList,
    Tabs,
    Navigator,
    /// One of the theme library's groups, by its place on the page.
    Themes(usize),
    BackgroundFit,
    PanelBorders,
}

impl Group {
    fn id(self) -> &'static str {
        const THEMES: [&str; 4] = [
            "appearance-choice-themes-0",
            "appearance-choice-themes-1",
            "appearance-choice-themes-2",
            "appearance-choice-themes-3",
        ];
        match self {
            Group::Input => "appearance-choice-input",
            Group::Width => "appearance-choice-width",
            Group::TaskList => "appearance-choice-task-list",
            Group::Tabs => "appearance-choice-tabs",
            Group::Navigator => "appearance-choice-navigator",
            Group::Themes(group) => THEMES[group.min(THEMES.len() - 1)],
            Group::BackgroundFit => "appearance-choice-background-fit",
            Group::PanelBorders => "appearance-choice-panel-borders",
        }
    }
}

/// One choice: its label, its miniature and, after the label, an action of
/// its own (a theme's Share).
pub(super) struct Choice {
    pub label: SharedString,
    pub thumb: AnyElement,
    pub trailing: Option<AnyElement>,
}

/// What the miniatures keep between frames.
#[derive(Default)]
pub(super) struct Previews {
    /// A settings card's content width, measured last frame, in px at
    /// 100 % (0 until measured).
    width: Rc<Cell<f32>>,
    /// The tile under the pointer, or the one the arrows moved to.
    pointed: Option<(Group, usize)>,
    /// One focus handle per tile, by group, made as a grid first draws that
    /// many (the theme library's groups change with the search).
    focus: RefCell<HashMap<Group, Vec<FocusHandle>>>,
}

impl Previews {
    /// The first `len` tiles' focus handles of `group`.
    fn handles(&self, group: Group, len: usize, cx: &App) -> Vec<FocusHandle> {
        let mut focus = self.focus.borrow_mut();
        let handles = focus.entry(group).or_default();
        while handles.len() < len {
            handles.push(cx.focus_handle());
        }
        handles[..len].to_vec()
    }
}

impl SettingsView {
    /// How the open Appearance page shows its choices at the width measured
    /// last, from that page's grids.
    pub(super) fn preview_fit(&self) -> Fit {
        let grids: &[Grid] = match self.page {
            SettingsPage::AppearanceThemes => &Grid::THEMES,
            SettingsPage::AppearanceEffects => &Grid::EFFECTS,
            SettingsPage::AppearanceTools => &Grid::TOOLS,
            _ => &Grid::WORKSPACE,
        };
        appearance_preview::fit(self.previews.width.get(), grids)
    }

    /// Put in a settings row (full card width): records that width and
    /// redraws when it changes, so a resize, the category list folding or
    /// the interface size reach the grids.
    pub(super) fn measure_previews(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let width = self.previews.width.clone();
        let view = cx.entity().downgrade();
        canvas(
            move |bounds, window, cx| {
                let measured = f32::from(bounds.size.width) / (f32::from(window.rem_size()) / 16.);
                if (measured - width.get()).abs() >= 0.5 {
                    width.set(measured);
                    view.update(cx, |_, cx| cx.notify()).ok();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The choices of `group` as a grid of tiles, `columns` per row, the
    /// `selected` one (if any is in this grid) marked; a click, or Enter /
    /// Space on the focused tile, runs `pick` with its index. The arrows move
    /// the focus through the tiles.
    pub(super) fn choice_grid(
        &self,
        group: Group,
        columns: usize,
        choices: Vec<Choice>,
        selected: Option<usize>,
        pick: impl Fn(usize, &mut SettingsView, &mut Context<SettingsView>) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let len = choices.len();
        let handles = self.previews.handles(group, len, cx);
        let pick = Rc::new(pick);
        div()
            .w_full()
            .grid()
            .grid_cols(columns as u16)
            .gap_2()
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let forward = match event.keystroke.key.as_str() {
                    "right" | "down" => true,
                    "left" | "up" => false,
                    _ => return,
                };
                let handles = this.previews.handles(group, len, cx);
                let Some(at) = handles.iter().position(|h| h.is_focused(window)) else {
                    return;
                };
                let next = list_nav::cycle(at, handles.len(), forward);
                let target = handles[next].clone();
                target.focus(window, cx);
                this.previews.pointed = Some((group, next));
                cx.stop_propagation();
                cx.notify();
            }))
            .children(choices.into_iter().enumerate().map(|(index, choice)| {
                let chosen = Some(index) == selected;
                let pick = pick.clone();
                div()
                    .id((group.id(), index))
                    .role(Role::ListBoxOption)
                    .aria_label(choice.label.clone())
                    .aria_selected(chosen)
                    .debug_selector(move || format!("{}-{index}", group.id()))
                    .track_focus(&handles[index])
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap_1p5()
                    .p_1p5()
                    .rounded_xl()
                    .border_2()
                    .border_color(transparent_black())
                    .cursor_pointer()
                    .bg(if chosen { ui::raised() } else { ui::well() })
                    .when(!chosen, |d| d.hover(|s| s.bg(ui::surface_hover())))
                    .focus_visible(|s| s.border_color(ui::petal()))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        let here = Some((group, index));
                        if *hovered && this.previews.pointed != here {
                            this.previews.pointed = here;
                            cx.notify();
                        } else if !*hovered && this.previews.pointed == here {
                            this.previews.pointed = None;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.previews.pointed = None;
                        pick(index, this, cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w_full()
                            .rounded_lg()
                            .overflow_hidden()
                            .child(choice.thumb),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .px_1()
                            .gap_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(rems(12.5 / 16.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(ui::fg())
                                    .child(choice.label),
                            )
                            .when(chosen, |d| {
                                d.child(
                                    Icon::new(IconName::Check).xsmall().text_color(ui::accent()),
                                )
                            })
                            .children(choice.trailing),
                    )
                    .test_support()
            }))
    }

    /// The line under a grid: the chosen option's summary, or the pointed
    /// or focused one's with how to apply it.
    pub(super) fn choice_summary(
        &self,
        group: Group,
        selected: usize,
        summary_key: impl Fn(usize) -> &'static str,
        cx: &App,
    ) -> Div {
        let pointed = self
            .previews
            .pointed
            .filter(|(g, index)| *g == group && *index != selected)
            .map(|(_, index)| index);
        h_flex()
            .flex_wrap()
            .gap_x_1()
            .text_xs()
            .text_color(ui::muted())
            .child(language::text(cx, summary_key(pointed.unwrap_or(selected))))
            .when(pointed.is_some(), |d| {
                d.child(
                    div()
                        .text_color(ui::accent())
                        .child(language::text(cx, "settings.appearance.preview.apply_hint")),
                )
            })
    }
}

/// A grid of choices over its summary line.
pub(super) fn with_summary(grid: Div, summary: Div) -> Div {
    v_flex().w_full().gap_2().child(grid).child(summary)
}

/// Where a page's miniatures yielded: how to get them back.
pub(super) fn widen_note(cx: &App) -> Div {
    div()
        .pb_2()
        .text_xs()
        .text_color(ui::faint())
        .child(language::text(cx, "settings.appearance.preview.widen"))
}

#[cfg(all(test, unix))]
mod tests {
    use gentle_core::appearance_preview::Fit;
    use gentle_core::input_style::InputStyle;
    use gentle_core::panel_borders::PanelBorders;
    use gpui_kit::{
        Entity, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, TestAppContext, VisualTestContext,
        point, px, size,
    };

    use super::super::SettingsView;
    use super::super::navigation::SettingsPage;
    use crate::features::session::input_style;
    use crate::shared::{panel_borders, themes};

    fn draw(cx: &mut VisualTestContext) {
        // The first frame measures the page; the second draws for it.
        for _ in 0..2 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        }
    }

    /// Scroll the settings body so the tile `selector` is in view.
    fn scroll_to(
        settings: &Entity<SettingsView>,
        selector: &'static str,
        cx: &mut VisualTestContext,
    ) {
        let body = cx.debug_bounds("settings-body").expect("settings body");
        let tile = cx.debug_bounds(selector).expect(selector);
        settings.read_with(cx, |s, _| {
            let offset = s.body_scroll.offset().y;
            s.body_scroll
                .set_offset(point(px(0.), offset + body.top() - tile.top() + px(40.)))
        });
        draw(cx);
    }

    /// A key press and its release, as GPUI clicks the focused element.
    fn press_enter(cx: &mut VisualTestContext) {
        let enter = cx.update(|_, cx| Keystroke::parse_with_os("enter", cx.platform_info().os));
        let enter = enter.unwrap();
        cx.simulate_event(KeyDownEvent {
            keystroke: enter.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(KeyUpEvent { keystroke: enter });
    }

    fn open(settings: &Entity<SettingsView>, page: SettingsPage, cx: &mut VisualTestContext) {
        cx.simulate_resize(size(px(1280.), px(900.)));
        cx.update(|_, cx| {
            settings.update(cx, |this, cx| {
                this.page = page;
                cx.notify();
            })
        });
        draw(cx);
    }

    fn fit(settings: &Entity<SettingsView>, cx: &mut VisualTestContext) -> Fit {
        settings.read_with(cx, |s, _| s.preview_fit())
    }

    #[gpui::test]
    fn panel_border_miniatures_apply_and_yield_to_the_segmented_control(cx: &mut TestAppContext) {
        use crate::features::workspace::{isolate_test_homes, settings_capture_window};
        if isolate_test_homes(
            "features::settings::previews::tests::panel_border_miniatures_apply_and_yield_to_the_segmented_control",
        ) {
            return;
        }
        let (settings, mut cx) = settings_capture_window(cx);
        open(&settings, SettingsPage::AppearanceEffects, &mut cx);
        assert_eq!(fit(&settings, &mut cx), Fit::Spacious);
        scroll_to(&settings, "appearance-choice-panel-borders-0", &mut cx);
        let borders = |cx: &mut VisualTestContext| cx.update(|_, cx| panel_borders::choice(cx));

        let off = cx
            .debug_bounds("appearance-choice-panel-borders-0")
            .unwrap();
        cx.simulate_click(off.center(), Modifiers::none());
        assert_eq!(borders(&mut cx), PanelBorders::Off, "a click applies it");

        cx.simulate_keystrokes("right");
        draw(&mut cx);
        assert_eq!(borders(&mut cx), PanelBorders::Off, "the arrows only move");
        press_enter(&mut cx);
        assert_eq!(borders(&mut cx), PanelBorders::Theme, "Enter applies");

        // Narrower: two per row, still miniatures.
        cx.simulate_resize(size(px(520.), px(900.)));
        draw(&mut cx);
        assert_eq!(fit(&settings, &mut cx), Fit::Constrained);
        assert!(
            cx.debug_bounds("appearance-choice-panel-borders-0")
                .is_some()
        );
        // Narrowest: the segmented control again, with the note to widen.
        cx.simulate_resize(size(px(360.), px(900.)));
        draw(&mut cx);
        assert_eq!(fit(&settings, &mut cx), Fit::Compact);
        assert!(
            cx.debug_bounds("appearance-choice-panel-borders-0")
                .is_none()
        );

        cx.simulate_resize(size(px(1280.), px(900.)));
        draw(&mut cx);
        assert_eq!(fit(&settings, &mut cx), Fit::Spacious);
        assert!(
            cx.debug_bounds("appearance-choice-panel-borders-3")
                .is_some()
        );
        assert_eq!(borders(&mut cx), PanelBorders::Theme);
    }

    #[gpui::test]
    fn a_theme_miniature_applies_its_theme(cx: &mut TestAppContext) {
        use crate::features::workspace::{isolate_test_homes, settings_capture_window};
        if isolate_test_homes(
            "features::settings::previews::tests::a_theme_miniature_applies_its_theme",
        ) {
            return;
        }
        let (settings, mut cx) = settings_capture_window(cx);
        open(&settings, SettingsPage::AppearanceThemes, &mut cx);
        assert_eq!(fit(&settings, &mut cx), Fit::Spacious);
        // The first group is Gentle Shell's own themes, in catalog order.
        let second = cx.update(|_, cx| {
            let state = cx.global::<themes::Themes>();
            state
                .catalog
                .iter()
                .enumerate()
                .filter(|(_, t)| t.source == themes::Source::Gentle)
                .nth(1)
                .map(|(i, _)| i)
                .expect("two Gentle Shell themes")
        });
        scroll_to(&settings, "appearance-choice-themes-0-1", &mut cx);
        let tile = cx.debug_bounds("appearance-choice-themes-0-1").unwrap();
        cx.simulate_click(tile.center(), Modifiers::none());
        let active = cx.update(|_, cx| cx.global::<themes::Themes>().active);
        assert_eq!(active, second);

        // Narrowest: today's theme cards, no miniatures.
        cx.simulate_resize(size(px(360.), px(900.)));
        draw(&mut cx);
        assert_eq!(fit(&settings, &mut cx), Fit::Compact);
        assert!(cx.debug_bounds("appearance-choice-themes-0-0").is_none());
    }

    #[gpui::test]
    fn input_style_miniatures_apply_and_yield_to_the_segmented_control(cx: &mut TestAppContext) {
        use crate::features::workspace::{isolate_test_homes, settings_capture_window};
        if isolate_test_homes(
            "features::settings::previews::tests::input_style_miniatures_apply_and_yield_to_the_segmented_control",
        ) {
            return;
        }
        let (settings, mut cx) = settings_capture_window(cx);
        open(&settings, SettingsPage::AppearanceWorkspace, &mut cx);
        assert_eq!(fit(&settings, &mut cx), Fit::Spacious);
        // Bring the composer's grid into the scrolled body.
        scroll_to(&settings, "appearance-choice-input-3", &mut cx);
        let pill = cx.debug_bounds("appearance-choice-input-3").unwrap();
        cx.simulate_click(pill.center(), Modifiers::none());
        let style = |cx: &mut VisualTestContext| cx.update(|_, cx| input_style::style(cx));
        assert_eq!(
            style(&mut cx),
            InputStyle::Pill,
            "a click applies the style"
        );

        // The arrows move the focus through the styles; Enter applies it.
        cx.simulate_keystrokes("left");
        draw(&mut cx);
        assert_eq!(
            style(&mut cx),
            InputStyle::Pill,
            "moving the focus applies nothing"
        );
        press_enter(&mut cx);
        assert_eq!(
            style(&mut cx),
            InputStyle::Prompt,
            "Enter applies the focused one"
        );

        // Narrow: every choice is the segmented control again.
        cx.simulate_resize(size(px(520.), px(900.)));
        draw(&mut cx);
        assert_eq!(
            settings.read_with(&cx, |s, _| s.preview_fit()),
            Fit::Compact
        );
        assert!(cx.debug_bounds("appearance-choice-input-0").is_none());

        // Wide again: the miniatures come back and the choice is kept.
        cx.simulate_resize(size(px(1280.), px(900.)));
        draw(&mut cx);
        assert_eq!(
            settings.read_with(&cx, |s, _| s.preview_fit()),
            Fit::Spacious
        );
        assert!(cx.debug_bounds("appearance-choice-input-2").is_some());
        assert_eq!(style(&mut cx), InputStyle::Prompt);
    }
}
