//! Layout and render logic for the Configuration dialog.
//!
//! Keep the viewport-constrained flex hierarchy and the scrolling body together
//! so future changes to the header or navigation do not hide lower settings.

use crate::shared::button::ActionButton;
use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{SettingsEvent, SettingsView, navigation};
use crate::shared::{language, ui};

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Keep settings usable when there is not enough horizontal space
        // for both a category rail and the existing settings controls.
        let compact = window.viewport_size().width < rems(820. / 16.).to_pixels(window.rem_size());
        let page = self.page;
        let body = self.render_page(page, self.snapshot.as_ref(), cx);
        let (backdrop, panel) = ui::workspace_screen(Some(960.));
        backdrop.occlude().child(ui::pop_in(
            "settings-screen",
            panel
                .w_full()
                .max_w(rems(960. / 16.))
                // A definite, viewport-clamped height is required for nested
                // flex children to shrink and for settings-body to scroll.
                // ui::screen already applies max_h_full() to the panel.
                .h(rems(720. / 16.))
                .child(
                    ui::screen_header()
                        .flex_shrink_0()
                        .child(
                            Icon::new(IconName::Settings)
                                .small()
                                .text_color(ui::muted()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ui::fg())
                                .child(language::text(cx, "settings.title")),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(language::text(cx, "settings.subtitle")),
                        )
                        .child(
                            ActionButton::new("settings-refresh")
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::RefreshCw))
                                .tooltip(language::text(cx, "settings.reload"))
                                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                        )
                        .child(
                            ActionButton::new("settings-close")
                                .aria_label(language::text(cx, "ui.close"))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::X))
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close))),
                        ),
                )
                .child(
                    h_flex()
                        // h_flex defaults to items_center. That lets the
                        // settings column grow taller than this row and clips
                        // its scrollable body instead of constraining it.
                        .items_stretch()
                        .flex_1()
                        .min_h_0()
                        .when(!compact, |container| {
                            container.child(navigation::sidebar(page, &self.settings_search, cx))
                        })
                        .child(
                            v_flex()
                                // Fill the row's bounded height, not the
                                // intrinsic height of every settings card.
                                .h_full()
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .when(compact, |content| {
                                    content.child(navigation::compact(
                                        page,
                                        &self.settings_search,
                                        self.compact_categories_open,
                                        cx,
                                    ))
                                })
                                .child(
                                    v_flex()
                                        .flex_shrink_0()
                                        .px_4()
                                        .py_3()
                                        .gap_1()
                                        // A section's category above its title:
                                        // "Appearance / Themes".
                                        .children(page.parent_label().map(|parent| {
                                            div()
                                                .debug_selector(|| "settings-breadcrumb".into())
                                                .text_xs()
                                                .text_color(ui::faint())
                                                .child(format!(
                                                    "{} / {}",
                                                    language::text(cx, parent),
                                                    language::text(cx, page.label())
                                                ))
                                        }))
                                        .child(
                                            div()
                                                .text_base()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(ui::fg())
                                                .child(language::text(cx, page.label())),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(ui::muted())
                                                .child(language::text(cx, page.description())),
                                        ),
                                )
                                .child(
                                    div()
                                        .relative()
                                        .flex_1()
                                        .min_h_0()
                                        .child(
                                            div()
                                                .id("settings-body")
                                                .debug_selector(|| "settings-body".into())
                                                .size_full()
                                                .overflow_y_scroll()
                                                .track_scroll(&self.body_scroll)
                                                .child(body),
                                        )
                                        .vertical_scrollbar(&self.body_scroll),
                                ),
                        ),
                ),
        ))
    }
}
