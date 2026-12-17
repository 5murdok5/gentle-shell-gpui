//! The notification list inside the bell's popover: header actions (mark all
//! read, clear) and one row per notice, which jumps to its session, or says
//! why it can't (its pane closed, or shows another session now).

use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::popover::PopoverState;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::shared::{language, ui};
use gentle_core::transcript::NoticeLevel;

use super::{Notices, OnSelect, Reach, ReachOf};

/// "now", "42s", "5m", "3h", "2d".
fn ago(elapsed: Duration, now: &str) -> String {
    let s = elapsed.as_secs();
    match s {
        0..10 => now.into(),
        10..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

fn level_style(level: NoticeLevel) -> (IconName, Hsla) {
    match level {
        NoticeLevel::Info => (IconName::Info, ui::info()),
        NoticeLevel::Warning => (IconName::TriangleAlert, ui::warning()),
        NoticeLevel::Error => (IconName::CircleX, ui::danger()),
    }
}

/// What a row says, and a click explains, when its session can't be shown.
fn gone_texts(reach: Reach, cx: &App) -> Option<(String, String)> {
    match reach {
        Reach::Open => None,
        Reach::SessionGone => Some((
            language::text(cx, "notices.reach.session_gone"),
            language::text(cx, "notices.reach.session_gone.why"),
        )),
        Reach::PaneClosed => Some((
            language::text(cx, "notices.reach.pane_closed"),
            language::text(cx, "notices.reach.pane_closed.why"),
        )),
    }
}

/// A row's click, and Enter on it: mark it read, then jump to its session
/// or say why it can't.
fn open_notice(
    id: u64,
    store: &Entity<Notices>,
    on_select: &OnSelect,
    reach: &ReachOf,
    state: &mut PopoverState,
    window: &mut Window,
    cx: &mut Context<PopoverState>,
) {
    store.update(cx, |s, cx| {
        s.mark_read(id);
        cx.notify();
    });
    // Asked again: the pane may have moved on since the list drew.
    let target = store
        .read(cx)
        .iter()
        .find(|n| n.id == id)
        .and_then(|n| n.origin.as_ref())
        .map(|origin| (origin.pane, reach(origin, cx)));
    if let Some((pane, reach)) = target {
        state.dismiss(window, cx);
        match gone_texts(reach, cx) {
            None => on_select(pane, window, cx),
            Some((_, why)) => window.push_notification(Notification::info(why), cx),
        }
    }
    cx.notify();
}

pub(super) fn panel(
    store: &Entity<Notices>,
    on_select: OnSelect,
    reach: ReachOf,
    window: &mut Window,
    cx: &mut Context<PopoverState>,
) -> Div {
    // ↑/↓ through the notices, Enter opens one, as a click.
    let keys = ui::PopoverKeys::new("notices-keys", 0, window, cx);
    let cursor = keys.cursor(cx);
    let notices = store.read(cx);
    let ids: Vec<u64> = notices.iter().map(|notice| notice.id).collect();
    let unread = notices.unread();
    let now = Instant::now();
    let now_label = language::text(cx, "notices.ago.now");
    let mark_all_read = language::text(cx, "notices.mark_all_read");
    let clear = language::text(cx, "notices.clear");
    let unread_suffix = language::text(cx, "notices.unread_suffix");
    let action = |id: &'static str, label: String| {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .debug_selector(move || id.into())
            .flex_none()
            .px_2()
            .h(rems(24. / 16.))
            .flex()
            .items_center()
            .rounded(rems(6. / 16.))
            .text_size(rems(11.5 / 16.))
            .whitespace_nowrap()
            .text_color(ui::muted())
            .cursor_pointer()
            .hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
            .child(label)
    };
    // The title and its count yield first; when the actions still don't fit
    // beside them (longer labels, a larger interface size) they wrap to a
    // row of their own, kept to the right, instead of running past the edge.
    let heading = h_flex()
        .min_w_0()
        .gap_2()
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(rems(13. / 16.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ui::fg())
                .child(language::text(cx, "notices.title")),
        )
        .when(unread > 0, |d| {
            d.child(ui::chip(format!("{unread}{unread_suffix}"), ui::petal()).flex_none())
        });
    let header = h_flex()
        .debug_selector(|| "notices-header".into())
        .flex_wrap()
        .px_3()
        .pt_2p5()
        .pb_2()
        .gap_2()
        .child(heading)
        .when(!notices.is_empty(), |d| {
            let read_store = store.clone();
            let clear_store = store.clone();
            d.child(
                h_flex()
                    .flex_none()
                    .ml_auto()
                    .gap_2()
                    .when(unread > 0, |d| {
                        d.child(
                            action("notices-read", mark_all_read)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    read_store.update(cx, |s, cx| {
                                        s.mark_all_read();
                                        cx.notify();
                                    });
                                    cx.notify();
                                }))
                                .test_support(),
                        )
                    })
                    .child(
                        // Nothing is left to read: close the list instead of
                        // leaving an empty card open.
                        action("notices-clear", clear)
                            .on_click(cx.listener(
                                move |state: &mut PopoverState, _, window, cx| {
                                    clear_store.update(cx, |s, cx| {
                                        s.clear();
                                        cx.notify();
                                    });
                                    state.dismiss(window, cx);
                                },
                            ))
                            .test_support(),
                    ),
            )
        });

    let body = if notices.is_empty() {
        v_flex()
            .py_8()
            .gap_2()
            .items_center()
            .text_color(ui::faint())
            .child(Icon::new(IconName::BellOff).small())
            .child(
                div()
                    .text_size(rems(12. / 16.))
                    .child(language::text(cx, "notices.empty")),
            )
            .into_any_element()
    } else {
        let rows = notices.iter().enumerate().map(|(i, notice)| {
            let (icon, color) = level_style(notice.level);
            let id = notice.id;
            let gone = notice
                .origin
                .as_ref()
                .and_then(|origin| gone_texts(reach(origin, cx), cx));
            let store = store.clone();
            let on_select = on_select.clone();
            let reach = reach.clone();
            let mut meta = notice.source.to_string();
            if let Some((marker, _)) = gone {
                if !meta.is_empty() {
                    meta.push_str("  ·  ");
                }
                meta.push_str(&marker);
            }
            if !meta.is_empty() {
                meta.push_str("  ·  ");
            }
            meta.push_str(&ago(now.saturating_duration_since(notice.at), &now_label));
            if notice.repeats > 0 {
                meta.push_str(&format!("  ·  ×{}", notice.repeats + 1));
            }
            h_flex()
                .id(("notice", id as usize))
                .role(Role::ListBoxOption)
                .aria_label(notice.message.clone())
                .aria_selected(i == cursor)
                .w_full()
                .items_start()
                .gap_2p5()
                .px_2()
                .py_2()
                .rounded(rems(8. / 16.))
                .cursor_pointer()
                .on_hover(keys.hover(i))
                .when(i == cursor, |d| d.bg(ui::surface_hover()))
                .on_click(cx.listener(move |state: &mut PopoverState, _, window, cx| {
                    open_notice(id, &store, &on_select, &reach, state, window, cx)
                }))
                .child(
                    div()
                        .mt(px(1.))
                        .size(rems(22. / 16.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(rems(6. / 16.))
                        .bg(color.opacity(0.12))
                        .child(Icon::new(icon).xsmall().text_color(color)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_size(rems(12.5 / 16.))
                                .line_height(relative(1.4))
                                .text_color(if notice.read { ui::muted() } else { ui::fg() })
                                .child(notice.message.clone()),
                        )
                        .child(
                            div()
                                .text_size(rems(11. / 16.))
                                .text_color(ui::faint())
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(meta),
                        ),
                )
                .child(
                    div()
                        .mt(rems(7. / 16.))
                        .size(rems(6. / 16.))
                        .flex_none()
                        .rounded_full()
                        .when(!notice.read, |d| d.bg(ui::petal())),
                )
                .test_support()
        });
        let scroll = keys.scroll(cx);
        div()
            .relative()
            .child(
                v_flex()
                    .id("notices-list")
                    .max_h(rems(420. / 16.))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .px_1()
                    .pb_1()
                    .children(rows),
            )
            .vertical_scrollbar(&scroll)
            .into_any_element()
    };

    let panel = v_flex()
        .w_full()
        .font_family(cx.theme().font_family.clone())
        .child(header)
        .child(div().h(px(1.)).bg(ui::border()))
        .child(div().pt_1().child(body));
    let store = store.clone();
    keys.list(panel, ids.len(), move |i, state, window, cx| {
        open_notice(ids[i], &store, &on_select, &reach, state, window, cx)
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::ago;

    #[test]
    fn relative_times() {
        assert_eq!(ago(Duration::from_secs(3), "now"), "now");
        assert_eq!(ago(Duration::from_secs(3), "ahora"), "ahora");
        assert_eq!(ago(Duration::from_secs(42), "now"), "42s");
        assert_eq!(ago(Duration::from_secs(300), "now"), "5m");
        assert_eq!(ago(Duration::from_secs(7200), "now"), "2h");
        assert_eq!(ago(Duration::from_secs(200_000), "now"), "2d");
    }
}

#[cfg(test)]
mod layout_tests {
    use std::rc::Rc;
    use std::time::Instant;

    use gentle_core::transcript::NoticeLevel;
    use gpui_kit::{
        AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, Modifiers,
        ParentElement as _, Render, Styled as _, TestAppContext, Window, div, px, size,
    };

    use crate::shared::language;

    use super::super::{Notices, Reach, bell};

    struct Host {
        store: Entity<Notices>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().flex().justify_end().items_start().child(
                div().debug_selector(|| "bell".into()).child(bell(
                    &self.store,
                    Rc::new(|_, _, _| {}),
                    Rc::new(|_, _| Reach::Open),
                    cx,
                )),
            )
        }
    }

    /// Spanish's longer labels used to push "Limpiar" past the card's right
    /// edge (#666): both actions must stay inside the header.
    #[gpui::test]
    fn spanish_header_actions_stay_inside_the_card(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            language::use_for_test("es", cx);
        });
        let (_, cx) = cx.add_window_view(|_, cx| {
            let store = cx.new(|_| Notices::default());
            store.update(cx, |s, _| {
                s.push(
                    NoticeLevel::Info,
                    "Hola".into(),
                    "".into(),
                    None,
                    Instant::now(),
                )
            });
            Host { store }
        });
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.run_until_parked();
        let bell = cx.debug_bounds("bell").expect("bell is drawn");
        cx.simulate_click(bell.center(), Modifiers::none());
        cx.run_until_parked();
        let header = cx.debug_bounds("notices-header").expect("list is open");
        assert_eq!(header.size.width, px(380.), "the card's width");
        for action in ["notices-read", "notices-clear"] {
            let bounds = cx
                .debug_bounds(action)
                .unwrap_or_else(|| panic!("{action} is drawn"));
            assert!(
                bounds.left() >= header.left() && bounds.right() <= header.right(),
                "{action} {bounds:?} runs out of the header {header:?}"
            );
        }
    }
}
