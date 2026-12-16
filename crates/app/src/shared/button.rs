//! The app's own button, so actions don't look like the stock kit's and
//! read alike on every screen:
//!
//! - `primary()`: the group's main action, on an accent gradient with a soft
//!   glow.
//! - `secondary()` (or `outline()`): another action in a bar or a row, on a
//!   raised surface whose hairline edge and icon pick up the accent.
//! - `ghost()`: a bare tool (header and toolbar icons, inline links): no
//!   surface until hovered, its icon in the accent.
//! - `danger()`: a destructive main action.
//!
//! Sizes: `xsmall()` 22 px (toolbars), `small()` 28 px (rows, bars), the
//! default 32 px and `large()` 36 px (the welcome); one radius for all. It keeps the kit's
//! builder names (`icon`, `label`, `tooltip`, `disabled`, `loading`,
//! `selected`, `on_click`, `debug_selector`) and is `Selectable`, so it can
//! open a popover.
//!
//! Like the kit's, it is a button to assistive technology and to GPUI Kit's
//! driver: named by its label, or its tooltip when it shows only an icon
//! (without the keys [`ActionButton::action_tooltip`] adds); a toggle,
//! pressed or not, once `selected` is set; expanded or collapsed when it
//! triggers a popover or menu; and disabled as drawn.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::{A11yDisabledExt as _, StyledExt as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Selectable, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{themes, ui};

type OnClick = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type Selector = Box<dyn FnOnce() -> String>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Variant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Height {
    XSmall,
    Small,
    Medium,
    Large,
}

impl Height {
    fn px(self) -> f32 {
        match self {
            Height::XSmall => 22.,
            Height::Small => 28.,
            Height::Medium => 32.,
            Height::Large => 36.,
        }
    }
}

#[derive(IntoElement)]
pub struct ActionButton {
    /// The element it draws on: holds the id, and whatever a caller (a
    /// dropdown menu, `.min_w_0()`) adds through `Styled` or
    /// `InteractiveElement`, applied over the button's own look.
    base: Stateful<Div>,
    variant: Variant,
    height: Height,
    full_width: bool,
    caret: bool,
    muted: bool,
    /// Set by a caller whose button is a toggle; `None` when it isn't one.
    selected: Option<bool>,
    /// Set by the popover or menu it triggers; `None` when it triggers none.
    open: Option<bool>,
    disabled: bool,
    loading: bool,
    icon: Option<Icon>,
    label: Option<SharedString>,
    label_color: Option<Hsla>,
    tooltip: Option<SharedString>,
    /// What an icon-only button is called when its tooltip carries more
    /// than its name (the keys that run it).
    name: Option<SharedString>,
    on_click: Option<OnClick>,
    selector: Option<Selector>,
}

impl ActionButton {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            base: div().id(id.into()),
            variant: Variant::Secondary,
            height: Height::Medium,
            full_width: false,
            caret: false,
            muted: false,
            selected: None,
            open: None,
            disabled: false,
            loading: false,
            icon: None,
            label: None,
            label_color: None,
            tooltip: None,
            name: None,
            on_click: None,
            selector: None,
        }
    }

    /// The group's main action.
    pub fn primary(mut self) -> Self {
        self.variant = Variant::Primary;
        self
    }

    /// Another action of a bar or a row (the default look).
    pub fn secondary(mut self) -> Self {
        self.variant = Variant::Secondary;
        self
    }

    /// The kit's outline: the same as [`Self::secondary`].
    pub fn outline(self) -> Self {
        self.secondary()
    }

    /// A bare tool: no surface until hovered.
    pub fn ghost(mut self) -> Self {
        self.variant = Variant::Ghost;
        self
    }

    /// A destructive main action.
    pub fn danger(mut self) -> Self {
        self.variant = Variant::Danger;
        self
    }

    pub fn xsmall(mut self) -> Self {
        self.height = Height::XSmall;
        self
    }

    pub fn large(mut self) -> Self {
        self.height = Height::Large;
        self
    }

    pub fn small(mut self) -> Self {
        self.height = Height::Small;
        self
    }

    /// Fill the width it's given, the label at the start (a select's
    /// trigger).
    pub fn w_full(mut self) -> Self {
        self.full_width = true;
        self
    }

    /// A chevron at the end: it opens a list.
    pub fn dropdown_caret(mut self, caret: bool) -> Self {
        self.caret = caret;
        self
    }

    /// Draw the label muted (a placeholder value, like "Default").
    pub fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    /// The label's color, in place of the variant's.
    pub fn text_color(mut self, color: impl Into<Hsla>) -> Self {
        self.label_color = Some(color.into());
        self
    }

    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    /// A tooltip of `text` and the keys that run `action` right now
    /// ([`ui::with_action_keys`]); the button is called `text` alone.
    pub fn action_tooltip(
        mut self,
        text: impl Into<SharedString>,
        action: &dyn Action,
        context: Option<&str>,
        cx: &App,
    ) -> Self {
        let text = text.into();
        self.tooltip = Some(ui::with_action_keys(&text, action, context, cx));
        self.name = Some(text);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Working: a spinner takes the icon's place and clicks wait.
    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// Names the button for view tests (a no-op in release builds).
    pub fn debug_selector(mut self, selector: impl FnOnce() -> String + 'static) -> Self {
        self.selector = Some(Box::new(selector));
        self
    }
}

impl Styled for ActionButton {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for ActionButton {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for ActionButton {}

impl gpui_kit::component::menu::DropdownMenu for ActionButton {}

impl Selectable for ActionButton {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    fn is_selected(&self) -> bool {
        self.selected == Some(true)
    }

    // An open popup paints like a selected button, but a screen reader
    // hears it as expanded, not pressed.
    fn open(mut self, open: bool) -> Self {
        self.open = Some(open);
        self
    }

    fn is_open(&self) -> bool {
        self.open == Some(true)
    }
}

fn lift(color: Hsla, alpha: f32, y: f32, blur: f32) -> BoxShadow {
    BoxShadow {
        color: color.opacity(alpha),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.),
        inset: false,
    }
}

impl RenderOnce for ActionButton {
    fn render(mut self, _: &mut Window, _: &mut App) -> impl IntoElement {
        // The caller's styles win over the look below, as the kit's do.
        let caller = std::mem::take(self.base.style());
        let accent = ui::accent();
        let accent_active = ui::petal_active();
        let on_accent = themes::palette(|p| p.on_accent);
        let danger = ui::danger();
        let filled = matches!(self.variant, Variant::Primary | Variant::Danger);
        let height = self.height.px();
        let compact = matches!(self.height, Height::XSmall | Height::Small);
        let icon_only = self.label.is_none() && !self.caret;
        let interactive = !self.disabled && !self.loading;
        let selected = self.is_selected() || self.is_open();
        let icon_color = match self.variant {
            _ if filled => on_accent,
            _ if selected => accent,
            Variant::Ghost if self.label.is_some() => ui::muted(),
            _ => accent,
        };
        let text_color = self.label_color.unwrap_or(match self.variant {
            _ if filled => on_accent,
            _ if self.muted => ui::muted(),
            Variant::Ghost if !selected => ui::muted(),
            _ => ui::fg(),
        });
        let tooltip = self.tooltip.clone();
        let name = self
            .label
            .clone()
            .or_else(|| self.name.clone())
            .or_else(|| tooltip.clone());
        let on_click = self.on_click.clone();
        let selector = self.selector;

        self.base
            .role(Role::Button)
            .when_some(name, |d, name| d.aria_label(name))
            .when_some(self.selected, |d, pressed| {
                d.aria_toggled(if pressed {
                    Toggled::True
                } else {
                    Toggled::False
                })
            })
            .when_some(self.open, |d, open| d.aria_expanded(open))
            .flex()
            .flex_row()
            .h(rems(height / 16.))
            .flex_none()
            .items_center()
            .gap_1p5()
            .rounded_lg()
            .border_1()
            .whitespace_nowrap()
            .font_weight(FontWeight::MEDIUM)
            .text_color(text_color)
            .map(|d| if compact { d.text_xs() } else { d.text_sm() })
            .map(|d| {
                if icon_only {
                    d.w(rems(height / 16.)).justify_center()
                } else {
                    d.px(rems(if compact { 10. } else { 14. } / 16.))
                }
            })
            .when(self.full_width, |d| d.w_full().justify_between())
            .when(!self.full_width && !icon_only, |d| d.justify_center())
            .map(|d| match self.variant {
                Variant::Primary => d
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(accent_active, 0.),
                        linear_color_stop(accent, 1.),
                    ))
                    .border_color(accent_active.opacity(0.7))
                    .shadow(vec![
                        lift(accent, 0.28, 2., 10.),
                        lift(ui::backdrop(), 0.2, 1., 2.),
                    ]),
                Variant::Danger => d
                    .bg(danger)
                    .border_color(danger.opacity(0.8))
                    .shadow(vec![lift(danger, 0.25, 2., 10.)]),
                Variant::Secondary => d
                    .bg(if selected {
                        accent.opacity(0.14)
                    } else {
                        ui::surface()
                    })
                    .border_color(if selected {
                        accent.opacity(0.55)
                    } else {
                        ui::border_strong().opacity(0.8)
                    })
                    .shadow(vec![lift(ui::backdrop(), 0.14, 1., 2.)]),
                Variant::Ghost => d
                    .when(selected, |d| d.bg(accent.opacity(0.14)))
                    .border_color(gpui_kit::transparent_black()),
            })
            .when(interactive, |d| {
                d.cursor_pointer()
                    .map(|d| match self.variant {
                        Variant::Primary => d.hover(|s| s.bg(accent_active)),
                        Variant::Danger => d.hover(|s| s.opacity(0.9)),
                        Variant::Secondary => {
                            d.hover(|s| s.bg(ui::surface_hover()).border_color(accent.opacity(0.5)))
                        }
                        Variant::Ghost => {
                            d.hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
                        }
                    })
                    .active(|s| s.opacity(0.85))
                    // A button with no handler (a menu's trigger, opened on
                    // mouse down) still listens for clicks: GPUI offers a
                    // screen reader the click only then, and that click
                    // presses the mouse down that opens the menu.
                    .map(|d| match on_click {
                        Some(handler) => {
                            d.on_click(move |event, window, cx| handler(event, window, cx))
                        }
                        None => d.on_click(|_, _, _| {}),
                    })
            })
            // A button that can't act still owns its clicks: they don't
            // fall through to a clickable row or card behind it.
            .when(!interactive, |d| {
                d.on_click(|_, _, cx| cx.stop_propagation())
            })
            .when(self.disabled, |d| d.opacity(0.45))
            .when_some(tooltip, |d, text| {
                d.tooltip(move |window, cx| ui::tooltip(text.clone()).build(window, cx))
            })
            .when_some(selector, |d, selector| d.debug_selector(selector))
            .child(
                h_flex()
                    .min_w_0()
                    .gap_1p5()
                    .items_center()
                    .map(|d| {
                        if self.loading {
                            d.child(Spinner::new().xsmall().color(icon_color))
                        } else {
                            d.when_some(self.icon, |d, icon| {
                                d.child(icon.xsmall().text_color(icon_color))
                            })
                        }
                    })
                    .when_some(self.label, |d, label| {
                        d.child(div().min_w_0().truncate().child(label))
                    }),
            )
            .when(self.caret, |d| {
                d.child(Icon::new(IconName::ChevronDown).xsmall().text_color(accent))
            })
            .refine_style(&caller)
            // After `test_support()`, as the Kit's own controls do: the
            // driver's snapshot then reports the disabled state too.
            .test_support()
            .a11y_disabled(!interactive)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::assets::IconName;
    use gpui_kit::component::{Icon, Selectable as _};
    use gpui_kit::{
        Context, IntoElement, KeyBinding, ParentElement as _, Render, TestAppContext, Window,
        actions, div,
    };
    use serde_json::{Value, json};

    use super::ActionButton;

    actions!(action_button_test, [Run]);

    struct Host;

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(
                    ActionButton::new("labeled")
                        .label("Save")
                        .tooltip("Save the file"),
                )
                .child(
                    ActionButton::new("keyed")
                        .icon(Icon::new(IconName::Command))
                        .action_tooltip("Commands", &Run, None, cx),
                )
                .child(
                    ActionButton::new("on")
                        .icon(Icon::new(IconName::Plus))
                        .tooltip("Files")
                        .selected(true),
                )
                .child(
                    ActionButton::new("unpressed")
                        .icon(Icon::new(IconName::Plus))
                        .tooltip("Wrap")
                        .selected(false),
                )
                .child(
                    ActionButton::new("menu")
                        .icon(Icon::new(IconName::Plus))
                        .tooltip("More")
                        .open(true),
                )
                .child(
                    ActionButton::new("off")
                        .icon(Icon::new(IconName::Plus))
                        .tooltip("Git")
                        .disabled(true),
                )
        }
    }

    /// What a screen reader and the driver get for each button: its label,
    /// else its tooltip without the keys `action_tooltip` adds; a toggle's
    /// pressed state either way, and only on a toggle; an open menu's
    /// trigger as expanded, not pressed; and a click, even with no handler
    /// (a menu's trigger has none).
    #[gpui::test]
    fn a_button_is_named_by_its_label_or_its_tooltip_without_keys(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.bind_keys([KeyBinding::new("ctrl-alt-k", Run, None)]);
        });
        let (_, cx) = cx.add_window_view(|_, _| Host);
        cx.simulate_accessibility_activation();
        cx.run_until_parked();
        let tree: Value = cx
            .update(|window, _| window.debug_a11y_tree_json())
            .and_then(|json| serde_json::from_str(&json).ok())
            .expect("an accessibility tree");
        let aria = |id: &str| {
            let element = format!("Name(\"{id}\")");
            tree["nodes"]
                .as_object()
                .and_then(|nodes| nodes.values().find(|node| node["element_id"] == *element))
                .map(|node| node["aria"].clone())
                .unwrap_or_else(|| panic!("no node for {id}"))
        };
        assert_eq!(
            aria("labeled"),
            json!({"role": "Button", "label": "Save", "on_action": ["Click"]})
        );
        assert_eq!(
            aria("keyed"),
            json!({"role": "Button", "label": "Commands", "on_action": ["Click"]})
        );
        assert_eq!(
            aria("on"),
            json!({"role": "Button", "label": "Files", "toggled": "True", "on_action": ["Click"]})
        );
        assert_eq!(
            aria("unpressed"),
            json!({"role": "Button", "label": "Wrap", "toggled": "False", "on_action": ["Click"]})
        );
        assert_eq!(
            aria("menu"),
            json!({"role": "Button", "label": "More", "expanded": true, "on_action": ["Click"]})
        );
        assert_eq!(aria("off")["label"], "Git");
        assert_eq!(aria("off").get("toggled"), None);
    }
}
