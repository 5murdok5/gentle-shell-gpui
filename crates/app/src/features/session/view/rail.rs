//! The conversation's rail: a mark on the right edge for every message you
//! sent, the one you are reading highlighted, and a click that glides there;
//! plus a button back to the latest output. Both show only while the
//! conversation is longer than the pane.

use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::SessionView;
use crate::shared::language;
use crate::shared::ui;
use gentle_core::scroll;

/// Ask only in the direction of travel. A short page (especially a folded
/// message) may fit entirely; either edge must still be reachable by wheel.
fn history_edges(offset: f32, max: f32, viewport: f32, dy: f32) -> (bool, bool) {
    let margin = viewport / 4.;
    (
        dy > 0. && offset <= margin,
        dy < 0. && max - offset <= margin,
    )
}

/// Where a glide goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// A list row, brought to the top of the pane.
    Row(usize),
    /// The latest output.
    End,
}

/// A smooth scroll in progress, one step per frame.
pub(super) struct Glide {
    target: Target,
    started: Instant,
}

/// A glide gives up and lands after this long.
const GLIDE_FOR: Duration = Duration::from_millis(900);
/// The share of the remaining distance each frame covers (ease-out).
const EASE: f32 = 0.24;
/// The most a frame moves. Steps stay inside the list's overdraw, where rows
/// are measured, so `scroll_by` never lands on a guessed height.
const CRUISE: f32 = 420.;
/// How long the scroll thumb stays after the last scroll.
const THUMB_LINGER: Duration = Duration::from_millis(1200);
/// How far above or below a mark's bar the mouse still points at it: the
/// bar centered in a 9 px tall target.
const MARK_REACH: f32 = 4.5;
/// Spacing of the rail's ruler ticks.
const RULER_STEP: f32 = 6.;

/// A thumb drag: where the mouse and the thumb were when it began.
#[derive(Clone, Copy)]
pub(super) struct RailDrag {
    mouse_y: f32,
    thumb_top: f32,
}

/// The rail's layout for one frame.
#[derive(Clone, Copy)]
pub(super) struct RailGeometry {
    content: f32,
    offset: f32,
    viewport: f32,
    rail: f32,
    thumb_top: f32,
    thumb_size: f32,
}

/// The message to show in a mark's tooltip: its first line, shortened.
pub(super) fn preview(text: &str) -> SharedString {
    gentle_core::text::first_line(text.trim(), 90).into()
}

impl SessionView {
    /// Glide to transcript item `ix` (one of your messages).
    fn glide_to_item(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.start_glide(Target::Row(ix + 1), cx);
    }

    fn start_glide(&mut self, target: Target, cx: &mut Context<Self>) {
        self.live.glide = Some(Glide {
            target,
            started: Instant::now(),
        });
        cx.notify();
    }

    /// A wheel or trackpad scroll: it takes over from a glide, and the thumb
    /// shows until shortly after the last one.
    pub(super) fn on_user_scroll(&mut self, cx: &mut Context<Self>) {
        self.live.glide = None;
        self.live.rail_scrolling = true;
        self.live.rail_hide = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(THUMB_LINGER).await;
            let _ = this.update(cx, |this, cx| {
                this.live.rail_scrolling = false;
                cx.notify();
            });
        }));
    }

    pub(super) fn page_on_scroll(&mut self, dy: Pixels, cx: &mut Context<Self>) {
        let state = self.list.state();
        let (top, bottom) = history_edges(
            -f32::from(state.scroll_px_offset_for_scrollbar().y),
            f32::from(state.max_offset_for_scrollbar().y),
            f32::from(state.viewport_bounds().size.height),
            f32::from(dy),
        );
        if top || bottom {
            self.history_scroll(top, bottom, cx);
        }
    }

    /// One frame of the glide in progress; asks for the next frame until it
    /// lands. A target the list has measured eases in; one it hasn't is
    /// approached at cruise speed (rows get measured as they near the pane).
    pub(super) fn step_glide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(glide) = self.live.glide.as_ref() else {
            return;
        };
        let state = self.list.state();
        let viewport = state.viewport_bounds();
        let late = glide.started.elapsed() >= GLIDE_FOR;
        let step = |distance: f32| {
            let eased = distance * EASE;
            let eased = if eased.abs() < 1.5 {
                distance.signum() * distance.abs().min(1.5)
            } else {
                eased
            };
            px(eased.clamp(-CRUISE, CRUISE))
        };
        let offset = -f32::from(state.scroll_px_offset_for_scrollbar().y);
        let remaining = f32::from(state.max_offset_for_scrollbar().y) - offset;
        let done = match glide.target {
            Target::End => {
                if late || remaining <= 1. {
                    state.scroll_to_end();
                    true
                } else {
                    state.scroll_by(step(remaining));
                    false
                }
            }
            Target::Row(row) => {
                let delta = state
                    .bounds_for_item(row)
                    .map(|bounds| f32::from(bounds.top() - viewport.top()));
                match delta {
                    // A row near the end can't reach the top: the bottom is
                    // as close as it gets.
                    Some(delta) if delta > 0. && remaining <= 1. => true,
                    Some(delta) if !late && delta.abs() > 1. => {
                        state.scroll_by(step(delta.min(remaining)));
                        false
                    }
                    None if !late => {
                        let above = row < state.logical_scroll_top().item_ix;
                        state.scroll_by(px(if above { -CRUISE } else { CRUISE }));
                        false
                    }
                    // Arrived (or out of time): land exactly on the row.
                    _ => {
                        state.scroll_to(ListOffset {
                            item_ix: row,
                            offset_in_item: px(0.),
                        });
                        true
                    }
                }
            }
        };
        if done {
            let end = glide.target == Target::End;
            self.live.glide = None;
            if end {
                self.history_scroll(false, true, cx);
            }
        }
        ui::request_animation_frame(window);
    }

    /// The thumb was grabbed at `mouse_y`.
    fn start_rail_drag(&mut self, mouse_y: f32, thumb_top: f32, cx: &mut Context<Self>) {
        self.live.glide = None;
        self.live.rail_hide = None;
        self.live.rail_scrolling = true;
        self.live.rail_drag = Some(RailDrag { mouse_y, thumb_top });
        cx.notify();
    }

    /// The mouse moved while the thumb is held: put the pane where the thumb
    /// is along the track, landing on the row the estimate places there (so
    /// rows the list hasn't laid out yet are reached too).
    fn drag_rail(&mut self, mouse_y: f32, cx: &mut Context<Self>) {
        let Some(drag) = self.live.rail_drag else {
            return;
        };
        let geometry = self.scroll_estimate();
        let track = (geometry.rail - geometry.thumb_size).max(1.);
        let top = (drag.thumb_top + mouse_y - drag.mouse_y).clamp(0., track);
        let max_offset = (geometry.content - geometry.viewport).max(0.);
        let target = top / track * max_offset;
        let (row, within) = self.list.last_estimate().row_at(target);
        self.list.state().scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: px(within.max(0.)),
        });
        // The thumb stays under the mouse.
        self.live.rail_thumb = Some((target, top));
        cx.notify();
    }

    fn end_rail_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.live.rail_drag.take() {
            // Wait for release so a new page cannot move the track mid-drag.
            if let Some((_, top)) = self.live.rail_thumb {
                self.page_on_scroll(px(drag.thumb_top - top), cx);
            }
            // The thumb lingers like after a wheel scroll.
            self.on_user_scroll(cx);
            cx.notify();
        }
    }

    /// Note the heights the pane shows, estimate where it is along the whole
    /// conversation, place the thumb and lay out the marks (see
    /// `gentle_core::scroll`).
    pub(super) fn scroll_estimate(&mut self) -> RailGeometry {
        self.list.record_heights();
        let (estimate, viewport) = self.list.estimate();
        let (content, offset) = (estimate.content, estimate.offset);
        // A running turn grows the conversation with every delta; rescaling
        // the rail for each one shakes its marks and thumb. The rail keeps
        // the scale the turn started with and rescales once when it ends.
        let running = self.transcript.running;
        let scaled = if running {
            *self.live.rail_content.get_or_insert(content)
        } else {
            self.live.rail_content = None;
            content
        };
        // The rail is the pane less its 10 px top and 16 px bottom insets.
        let rail = (viewport - 26.).max(1.);
        self.list.lay_rail(rail, scaled, running);
        let scale = rail / scaled.max(1.);
        let thumb_size = (viewport * scale).clamp(24_f32.min(rail), rail);
        let thumb_top = scroll::steady_thumb(
            self.live.rail_thumb,
            offset,
            offset * scale,
            scale,
            (content - viewport).max(0.),
            rail - thumb_size,
        );
        self.live.rail_thumb = Some((offset, thumb_top));
        RailGeometry {
            content,
            offset,
            viewport,
            rail,
            thumb_top,
            thumb_size,
        }
    }

    /// The marks for your messages and, while you scroll (or point at the
    /// rail), the scroll thumb. Both come from the same estimate, so a mark
    /// sits where the thumb is when that message is at the top. Nothing
    /// while everything fits in the pane. The marks are painted in one
    /// canvas with one hitbox; only the mark under the mouse is a visible
    /// element (its tooltip and click). Every other mark is an unseen node
    /// with no hitbox, so screen readers and the driver still find it.
    pub(super) fn render_rail(
        &self,
        geometry: &RailGeometry,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let RailGeometry {
            content,
            offset,
            viewport,
            rail: _,
            thumb_top,
            thumb_size,
        } = *geometry;
        if content <= viewport + 1. {
            return None;
        }
        let dragging = self.live.rail_drag.is_some();
        // With the task panel chosen, the rail is a ruler on the left edge,
        // clear of the panel's cards; otherwise it keeps the right edge.
        let left = self.todo_rail_left(cx);
        let side = move |d: Div| if left { d.left_0() } else { d.right(px(2.)) };
        let thumb = side(div())
            .id("rail-thumb")
            .absolute()
            .w(px(ui::SCROLL_THUMB_WIDTH))
            .top(px(thumb_top))
            .h(px(thumb_size))
            .rounded_full()
            .cursor_grab()
            .bg(ui::fg().opacity(if dragging {
                ui::SCROLL_THUMB_HELD
            } else {
                ui::SCROLL_THUMB_REST
            }))
            .hover(|s| s.bg(ui::fg().opacity(ui::SCROLL_THUMB_HOVER)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.start_rail_drag(f32::from(event.position.y), thumb_top, cx);
                }),
            )
            .when(
                !self.live.rail_scrolling && self.live.glide.is_none() && !dragging,
                |d| d.invisible().group_hover("rail", |s| s.visible()),
            );
        // While the thumb is held, follow the mouse anywhere in the window.
        let follow = dragging.then(|| {
            let entity = cx.entity();
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let moved = entity.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            let y = f32::from(event.position.y);
                            moved.update(cx, |this, cx| this.drag_rail(y, cx));
                        }
                    });
                    let released = entity.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            released.update(cx, |this, cx| this.end_rail_drag(cx));
                        }
                    });
                },
            )
            .absolute()
            .size_0()
        });
        let marks = self.list.marks();
        let tops = &self.list.last_estimate().tops;
        let rail_marks = self.list.rail().clone();
        // The message you are reading: the last one that starts above the
        // pane's upper third (by its position among the marks).
        let reading = offset + viewport / 3.;
        let read =
            marks.partition_point(|(ix, _)| tops.get(ix + 1).is_some_and(|top| *top <= reading));
        let current = read.checked_sub(1).or((!marks.is_empty()).then_some(0));
        // The drawn mark standing for message `mark`.
        let drawn = |mark: usize| {
            let at = rail_marks.partition_point(|m| m.last < mark);
            rail_marks.get(at).filter(|m| m.first <= mark).map(|_| at)
        };
        let active = current.and_then(drawn);
        let hovered = self.live.rail_hover.and_then(drawn);
        let hover_now = self.live.rail_hover;
        let entity = cx.entity();
        let (accent, faint) = (ui::accent(), ui::faint());
        let ruler = ui::faint().opacity(0.35);
        let painted_marks = rail_marks.clone();
        let painted = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                // A ruler of fine ticks the rail's length; messages are the
                // longer, brighter marks over it.
                let mut y = px(0.);
                while left && y < bounds.size.height {
                    window.paint_quad(fill(
                        Bounds::new(point(bounds.left(), bounds.top() + y), size(px(6.), px(1.))),
                        ruler,
                    ));
                    y += px(RULER_STEP);
                }
                for (at, mark) in painted_marks.iter().enumerate() {
                    // The element over it draws the one under the mouse.
                    if Some(at) == hovered {
                        continue;
                    }
                    let is_active = Some(at) == active;
                    let width = px(if is_active { 12. } else { 9. });
                    let x = if left {
                        bounds.left()
                    } else {
                        bounds.right() - width
                    };
                    let origin = point(x, bounds.top() + px(mark.y - 1.));
                    let color = if is_active { accent } else { faint };
                    window.paint_quad(
                        fill(Bounds::new(origin, size(width, px(3.))), color).corner_radii(px(1.5)),
                    );
                }
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    // Bars sit half a pixel below their mark's y.
                    let y = f32::from(event.position.y - bounds.top()) - 0.5;
                    let mark = hitbox
                        .is_hovered(window)
                        .then(|| scroll::nearest_mark(&painted_marks, y, MARK_REACH))
                        .flatten()
                        .map(|at| painted_marks[at].last);
                    if mark != hover_now {
                        entity.update(cx, |this, cx| {
                            if this.live.rail_hover != mark {
                                this.live.rail_hover = mark;
                                cx.notify();
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .bottom_0()
        .map(|d| if left { d.left_0() } else { d.right(px(2.)) })
        .w(px(16.));
        // The marks the mouse is not on: nodes without a hitbox or a look,
        // jumping to their message on an accessibility click only.
        let glide = cx.entity().downgrade();
        let unseen = rail_marks
            .iter()
            .enumerate()
            .filter(|(at, _)| Some(*at) != hovered)
            .filter_map(|(at, mark)| {
                let (ix, text) = marks.get(mark.last)?.clone();
                let glide = glide.clone();
                Some(
                    side(div())
                        .id(("rail-mark", ix))
                        .role(Role::Button)
                        .aria_label(text)
                        .aria_toggled((Some(at) == active).into())
                        .absolute()
                        .top(px(mark.y))
                        .w(px(16.))
                        .h(px(9.))
                        .mt(px(-4.))
                        .on_a11y_action(AccessibleAction::Click, move |_, _, cx| {
                            let _ = glide.update(cx, |this, cx| this.glide_to_item(ix, cx));
                        })
                        .test_support(),
                )
            });
        let pointed = hovered.and_then(|at| {
            let mark = rail_marks[at];
            let (ix, text) = marks.get(mark.last)?.clone();
            let is_active = Some(at) == active;
            Some(
                side(div())
                    .id(("rail-mark", ix))
                    .role(Role::Button)
                    .aria_label(text.clone())
                    .aria_toggled(is_active.into())
                    .absolute()
                    .top(px(mark.y))
                    .w(px(16.))
                    .h(px(9.))
                    .mt(px(-4.))
                    .flex()
                    .items_center()
                    .map(|d| {
                        if left {
                            d.justify_start()
                        } else {
                            d.justify_end()
                        }
                    })
                    .cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.glide_to_item(ix, cx)))
                    .child(
                        div()
                            .h(px(3.))
                            .w(px(if is_active { 12. } else { 9. }))
                            .rounded_full()
                            .bg(if is_active { ui::accent() } else { ui::fg() }),
                    )
                    .test_support(),
            )
        });
        Some(
            div()
                .group("rail")
                .absolute()
                .top(px(10.))
                .bottom(px(16.))
                .map(|d| {
                    if left {
                        d.left(px(2.))
                    } else {
                        d.right(px(2.))
                    }
                })
                .w(px(16.))
                .child(thumb)
                .children(follow)
                .child(painted)
                .children(unseen)
                .children(pointed)
                .into_any_element(),
        )
    }

    /// Back to the latest output, while it is out of view.
    pub(super) fn render_jump_down(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.list.state();
        if state.max_offset_for_scrollbar().y <= px(0.) || self.list.at_bottom() {
            return None;
        }
        Some(
            h_flex()
                .absolute()
                .bottom(rems(12. / 16.))
                .left_0()
                .right_0()
                .justify_center()
                .child(
                    div()
                        .id("jump-down")
                        .role(Role::Button)
                        .aria_label(language::text(cx, "session.rail.latest_output"))
                        .size(rems(32. / 16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(ui::popover_bg())
                        .border_1()
                        .border_color(ui::border())
                        .text_color(ui::muted())
                        .cursor_pointer()
                        .hover(|s| s.text_color(ui::fg()).bg(ui::surface_hover()))
                        .tooltip(|window, cx| {
                            Tooltip::new(language::text(cx, "session.rail.latest_output"))
                                .build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.start_glide(Target::End, cx)))
                        .child(Icon::new(IconName::ArrowDown).small())
                        .test_support(),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::history_edges;

    #[test]
    fn history_viewport_pages_only_toward_the_approached_edge() {
        assert_eq!(history_edges(100., 500., 400., 1.), (true, false));
        assert_eq!(history_edges(400., 500., 400., -1.), (false, true));
        assert_eq!(history_edges(250., 500., 400., -1.), (false, false));
        assert_eq!(history_edges(0., 500., 400., -1.), (false, false));
        assert_eq!(history_edges(0., 0., 400., 1.), (true, false));
        assert_eq!(history_edges(0., 0., 400., -1.), (false, true));
        assert_eq!(history_edges(0., 0., 400., 0.), (false, false));
    }
}
