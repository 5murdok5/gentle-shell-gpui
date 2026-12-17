//! The permission mode chip and its picker.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::features::session::SessionView;
use crate::shared::language;
use crate::shared::ui;
use gentle_core::gentle_state::PermissionMode;

impl SessionView {
    pub(crate) fn open_permission_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_model_picker(false, window, cx);
        self.live.effort_picker = false;
        self.live.review_picker = false;
        self.usage.context_details_open = false;
        self.usage.session_details_expanded = false;
        self.live.permission_picker = true;
        self.focus_composer(window, cx);
        cx.notify();
    }

    pub(super) fn render_mode_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // The chip is this session's mode. Picking one switches it now over
        // Desktop RPC; on a Shell without it the backend restarts on the same
        // conversation, mid-turn once the turn ends, and the chip shows both
        // until then.
        let current = self.mode;
        let default = self.default_mode.or(current);
        let pending = default.filter(|d| current.is_some_and(|c| c != *d));
        let (icon, color) = mode_style(current);
        let weak = cx.entity().downgrade();
        let permissions = language::text(cx, "session.permissions.title");
        let label = match (current, pending) {
            (Some(live), Some(next)) => format!(
                "{} → {}",
                language::text(cx, live.label_key()),
                language::text(cx, next.label_key())
            ),
            (Some(live), None) => language::text(cx, live.label_key()),
            (None, _) => permissions.clone(),
        };
        let tooltip = match (current, pending) {
            (Some(_), Some(next)) => {
                let switches = language::text(cx, "session.permissions.switch_soon");
                let when = language::text(cx, "session.permissions.switch_when");
                let next_name = language::text(cx, next.label_key());
                format!("{label} · {switches} {next_name} {when}")
            }
            _ => {
                let mode = language::text(cx, "session.permissions.tooltip");
                format!("{mode} {label}")
            }
        };
        // Every mode is its icon alone, in its color: Normal quiet, the
        // riskier ones in their warning tones; the name is in the tooltip.
        let trigger = Button::new("mode-picker")
            .ghost()
            .xsmall()
            .rounded(px(999.))
            .icon(Icon::new(icon))
            .text_color(if current == Some(PermissionMode::Normal) {
                ui::faint()
            } else {
                color
            })
            .tooltip(tooltip);
        let toggle = weak.clone();
        Popover::new("mode-popover")
            .anchor(Anchor::BottomRight)
            .trigger(trigger)
            .open(self.live.permission_picker)
            .on_open_change(move |open, _, cx| {
                let _ = toggle.update(cx, |this, cx| {
                    this.live.permission_picker = *open;
                    if !*open {
                        this.live.escape_closed = Some(std::time::Instant::now());
                    }
                    cx.notify();
                });
            })
            .w(rems(340. / 16.))
            .appearance(false)
            .content(move |_, window, cx| {
                // ↑/↓ from the mode in force, Enter picks it, as a click.
                let start = PermissionMode::ALL
                    .iter()
                    .position(|mode| default == Some(*mode))
                    .unwrap_or(0);
                let keys = ui::PopoverKeys::new("mode-keys", start, window, cx);
                let cursor = keys.cursor(cx);
                let rows = PermissionMode::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(i, mode)| {
                        let (icon, color) = mode_style(Some(mode));
                        let weak = weak.clone();
                        let is_current = default == Some(mode);
                        h_flex()
                            .id(("mode", i))
                            .role(Role::ListBoxOption)
                            .aria_label(language::text(cx, mode.label_key()))
                            .aria_selected(is_current)
                            // The keyboard's row, apart from the mode in force.
                            .when(i == cursor, |this| this.aria_active_descendant())
                            .relative()
                            .w_full()
                            .gap_3()
                            .px_2()
                            .py_2()
                            .rounded(rems(ui::ISLAND_ROW / 16.))
                            .cursor_pointer()
                            .on_hover(keys.hover(i))
                            .when(i == cursor, |this| this.bg(ui::surface_hover()))
                            .child(
                                div()
                                    .size(rems(28. / 16.))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_lg()
                                    .bg(color.opacity(0.12))
                                    .child(Icon::new(icon).small().text_color(color)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(rems(13. / 16.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(ui::fg())
                                            .child(language::text(cx, mode.label_key())),
                                    )
                                    .child(
                                        div()
                                            .text_size(rems(12. / 16.))
                                            .text_color(ui::muted())
                                            .child(language::text(cx, mode.description_key())),
                                    ),
                            )
                            .when(is_current, |this| {
                                this.child(
                                    Icon::new(IconName::Check).small().text_color(ui::accent()),
                                )
                            })
                            .on_click(cx.listener(
                                move |state: &mut PopoverState, _, window, cx| {
                                    state.dismiss(window, cx);
                                    let _ = weak
                                        .update(cx, |this, cx| this.choose_mode(mode, window, cx));
                                },
                            ))
                            .test_support()
                    });
                // The list holds the keys' focus: a node with a role, so the
                // highlighted row can claim it (`aria_active_descendant`).
                let content = v_flex()
                    .id("mode-list")
                    .role(Role::ListBox)
                    .aria_label(permissions.clone())
                    .w_full()
                    .p(rems(6. / 16.))
                    .font_family(cx.theme().font_family.clone())
                    .child(
                        div()
                            .px_2()
                            .pt_1p5()
                            .pb_1()
                            .child(ui::section_label(permissions.clone())),
                    )
                    .children(rows)
                    .child(
                        div()
                            .px_2()
                            .pt_1p5()
                            .pb_1()
                            .text_size(rems(11. / 16.))
                            .text_color(ui::faint())
                            .child(match pending {
                                Some(next) => {
                                    let switches =
                                        language::text(cx, "session.permissions.switch_soon_start");
                                    let when =
                                        language::text(cx, "session.permissions.switch_when");
                                    let next_name = language::text(cx, next.label_key());
                                    format!("{switches} {next_name} {when}.")
                                }
                                None => language::text(cx, "session.permissions.applies_now"),
                            }),
                    );
                let pick = weak.clone();
                let content = keys.list(
                    content,
                    PermissionMode::ALL.len(),
                    move |i, state, window, cx| {
                        state.dismiss(window, cx);
                        let mode = PermissionMode::ALL[i];
                        let _ = pick.update(cx, |this, cx| this.choose_mode(mode, window, cx));
                    },
                );
                ui::island(cx)
                    .w_full()
                    .child(ui::popover_in(
                        ElementId::Name("mode-popover-in".into()),
                        div().w_full().child(content),
                    ))
                    .into_any_element()
            })
    }
}

fn mode_style(mode: Option<PermissionMode>) -> (IconName, Hsla) {
    match mode {
        Some(PermissionMode::Normal) => (IconName::Shield, ui::muted()),
        Some(PermissionMode::Auto) => (IconName::Sparkles, ui::info()),
        Some(PermissionMode::Yolo) => (IconName::Zap, ui::warning()),
        Some(PermissionMode::SuperYolo) => (IconName::Flame, ui::danger()),
        None => (IconName::Shield, ui::faint()),
    }
}
