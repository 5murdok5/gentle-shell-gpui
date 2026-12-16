//! The task list's other looks (Configuration › Appearance › Task list):
//! a chip by the composer, a progress line, a side panel, a card above the
//! composer, a corner widget and a drawer rising from behind the composer.
//! The board is `todo_board`.
//! The island (the default) is `todo_island`; every look shares its rows,
//! its fold state and its morph.

use std::cell::Cell;
use std::time::{Duration, Instant};

use gentle_core::todo_view::{self, Change, Corner, PANEL_MIN_REST, PANEL_W, Progress, TodoStyle};
use gentle_core::tools::TodoTask;
use gpui_kit::assets::IconName;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::activity::{ChipPopoverOptions, chip_popover};
use super::todo_island::{
    TODO_LIST_PAD, TODO_MAX_BODY, TODO_PILL, TODO_ROW_GAP, ease_out, todo_badge,
    todo_content_height, todo_rows,
};
use crate::features::session::{SessionView, todo_style};
use crate::shared::language;
use crate::shared::ui;
use crate::shared::ui::ScrollArea as _;

/// Helpers and jobs a panel section lists before "Show N more".
const PANEL_ROWS: usize = 4;
/// Rows the Tasks card shows before folding a long list.
const PANEL_TASK_ROWS: usize = 8;
/// The corner widget, folded and open.
const CORNER_W: f32 = 220.;
const CORNER_OPEN_W: f32 = 320.;
const CORNER_EDGE: f32 = 16.;
/// The card's folded rows around the current task.
const CARD_ROWS: usize = 3;
/// The line's bar: its row, its distance from the conversation's top, and
/// the room it keeps there (top + row + segments + border + air).
const LINE_ROW: f32 = 30.;
const LINE_TOP: f32 = 8.;
const LINE_ROOM: f32 = LINE_TOP + LINE_ROW + 3. + 7. + 2. + 6.;
/// How far the drawer's sheet tucks under the composer's top edge.
const DRAWER_TUCK: f32 = 14.;

/// What the window shows of a tab's list on its tab (`Progress on tab`).
#[derive(Clone, PartialEq)]
pub struct TodoBrief {
    pub progress: Progress,
    /// One line per task, for the tab's tooltip.
    pub lines: SharedString,
}

/// The value dragged when the corner widget moves.
#[derive(Clone)]
pub(in crate::features::session) struct TodoCornerDrag(SharedString);

impl Render for TodoCornerDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_1p5()
            .px_2()
            .py_1()
            .rounded_lg()
            .bg(ui::raised())
            .border_1()
            .border_color(ui::petal().opacity(0.5))
            .shadow_lg()
            .text_xs()
            .text_color(ui::fg())
            .child(
                Icon::new(IconName::ListTodo)
                    .xsmall()
                    .text_color(ui::petal()),
            )
            .child(self.0.clone())
    }
}

pub(super) fn tone(progress: Progress) -> Hsla {
    if progress.finished() {
        ui::success()
    } else if progress.blocked > 0 {
        ui::warning()
    } else {
        ui::accent()
    }
}

/// A status's color on the progress line and in compact views.
fn status_color(status: &str) -> Hsla {
    match status {
        "done" => ui::success(),
        "in_progress" => ui::accent(),
        "blocked" => ui::warning(),
        "dropped" => ui::faint(),
        _ => ui::border_strong(),
    }
}

/// The list's name and "2/5", the header every view opens with.
fn heading(progress: Progress, cx: &App) -> Div {
    h_flex()
        .gap_1p5()
        .items_center()
        .child(
            Icon::new(IconName::ListTodo)
                .xsmall()
                .text_color(tone(progress)),
        )
        .child(
            div()
                .text_size(rems(11.5 / 16.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(ui::fg())
                .child(language::text(cx, "session.todo.title")),
        )
        .child(
            div()
                .font_family(ui::mono())
                .text_size(ui::code_rems(10.5))
                .text_color(if progress.finished() {
                    ui::success()
                } else {
                    ui::muted()
                })
                .child(progress.label()),
        )
}

/// One of the panel's floating cards: a quiet header (name, count, an
/// optional progress bar), then its rows.
fn panel_card(name: String, count: String, bar: Option<Div>, rows: Vec<AnyElement>) -> Div {
    v_flex()
        .flex_none()
        .p_1p5()
        .gap_0p5()
        .rounded_xl()
        .bg(ui::popover_bg().opacity(0.82))
        .border_1()
        .border_color(ui::border_strong().opacity(0.5))
        .shadow_sm()
        .child(
            h_flex()
                .px_2()
                .pt_1()
                .pb_1()
                .gap_1p5()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(ui::muted())
                        .child(name),
                )
                .child(
                    div()
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(10.))
                        .text_color(ui::faint())
                        .child(count),
                ),
        )
        .when_some(bar, |d, bar| d.child(div().px_2().pb_1p5().child(bar)))
        .children(rows)
}

/// A one-line panel row: a marker, a name and a quieter detail after it,
/// hover-lit and clickable (the caller adds the press).
fn compact_row(
    id: SharedString,
    selector: &'static str,
    marker: AnyElement,
    name: String,
    detail: String,
    tip: String,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .debug_selector(move || selector.into())
        .h(rems(28. / 16.))
        .px_2()
        .gap_2()
        .items_center()
        .rounded_lg()
        .cursor_pointer()
        .hover(|d| d.bg(ui::surface_hover()))
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(
            div()
                .flex_none()
                .size(rems(14. / 16.))
                .flex()
                .items_center()
                .justify_center()
                .child(marker),
        )
        .child(
            div()
                .flex_none()
                .max_w(relative(0.6))
                .truncate()
                .text_size(rems(12. / 16.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(ui::fg())
                .child(name),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(rems(11.5 / 16.))
                .text_color(ui::muted())
                .child(detail),
        )
}

pub(in crate::features::session) struct TaskTooltip(pub(in crate::features::session) String);

impl Render for TaskTooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.0.clone();
        let content = self.0.clone();
        div()
            .debug_selector(move || format!("todo-panel-task-tooltip:{title}"))
            .child(
                Tooltip::element(move |_, _| {
                    h_flex()
                        .debug_selector(|| "todo-tooltip-content".into())
                        .max_w(rems(22.))
                        .child(
                            div()
                                .debug_selector(|| "todo-tooltip-text".into())
                                .flex_1()
                                .min_w_0()
                                .child(content.clone()),
                        )
                })
                .p_2()
                .max_w(rems(24.))
                .build(window, cx),
            )
    }
}

fn task_overflow_measure(
    text: String,
    size: f32,
    overflow: Entity<Cell<bool>>,
) -> impl IntoElement {
    let multiline = text.contains(['\n', '\r']);
    let text = text.replace(['\n', '\r'], " ");
    canvas(
        move |bounds, window, cx| {
            let run = window.text_style().to_run(text.len());
            let size = rems(size / 16.).to_pixels(window.rem_size());
            let width = window
                .text_system()
                .shape_line(text.clone().into(), size, &[run], None)
                .width;
            let is_clipped = multiline || width > bounds.size.width;
            if overflow.read(cx).replace(is_clipped) != is_clipped {
                let view = window.current_view();
                cx.defer(move |cx| cx.notify(view));
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

#[derive(IntoElement)]
struct PanelTaskRow {
    index: usize,
    task: TodoTask,
}

impl RenderOnce for PanelTaskRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let task = &self.task;
        let overflow = window.use_keyed_state(
            SharedString::from(format!("todo-panel-overflow-{}", self.index)),
            cx,
            |_, _| Cell::new(false),
        );
        let clipped = overflow.read(cx).get();
        let note_overflow = window.use_keyed_state(
            SharedString::from(format!("todo-panel-note-overflow-{}", self.index)),
            cx,
            |_, _| Cell::new(false),
        );
        let note_clipped = note_overflow.read(cx).get();
        let title = task.title.replace(['\n', '\r'], " ");
        let full_title = task.title.clone();
        let done = task.status == "done" || task.status == "dropped";
        let note = task
            .note
            .as_deref()
            .filter(|n| !n.trim().is_empty() && !done)
            .map(str::to_string);
        let note_color = match task.status.as_str() {
            "blocked" => ui::warning(),
            "in_progress" => ui::accent(),
            _ => ui::faint(),
        };
        h_flex()
            .id(SharedString::from(format!(
                "todo-panel-task-{}",
                self.index
            )))
            .min_h(rems(26. / 16.))
            .px_2()
            .gap_2()
            .items_start()
            .rounded_lg()
            .when(task.status == "in_progress", |d| {
                d.bg(ui::accent().opacity(0.07))
            })
            .child(
                div()
                    .pt_1()
                    .child(todo_badge(&task.status).size(rems(14. / 16.))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .py_1()
                    .child(
                        div()
                            .id("todo-panel-task-title")
                            .debug_selector(|| "todo-panel-task-title".into())
                            .when(clipped, |title| {
                                title.tooltip(move |_, cx| {
                                    cx.new(|_| TaskTooltip(full_title.clone())).into()
                                })
                            })
                            .relative()
                            .min_w_0()
                            .truncate()
                            .text_size(rems(12. / 16.))
                            .text_color(if done { ui::faint() } else { ui::fg() })
                            .when(done, |d| d.line_through())
                            .child(title)
                            .child(task_overflow_measure(task.title.clone(), 12., overflow)),
                    )
                    .when_some(note, |d, note| {
                        let displayed = note.replace(['\n', '\r'], " ");
                        let measured = note.clone();
                        d.child(
                            div()
                                .id("todo-panel-task-note")
                                .debug_selector(|| "todo-panel-task-note".into())
                                .when(note_clipped, |line| {
                                    line.tooltip(move |_, cx| {
                                        cx.new(|_| TaskTooltip(note.clone())).into()
                                    })
                                })
                                .relative()
                                .min_w_0()
                                .truncate()
                                .text_size(rems(11. / 16.))
                                .text_color(note_color)
                                .child(displayed)
                                .child(task_overflow_measure(measured, 11., note_overflow)),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// A thin bar filled to the list's progress.
pub(super) fn progress_bar(progress: Progress) -> Div {
    div()
        .h(px(4.))
        .w_full()
        .rounded_full()
        .overflow_hidden()
        .bg(ui::border())
        .child(
            div()
                .h_full()
                .w(relative(progress.fraction()))
                .rounded_full()
                .bg(tone(progress)),
        )
}

/// The task a compact view names, with its badge.
fn current_row(tasks: &[TodoTask]) -> Option<Div> {
    let task = todo_view::current(tasks)?;
    Some(
        h_flex()
            .min_w_0()
            .flex_1()
            .gap_1p5()
            .items_center()
            .child(todo_badge(&task.status))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(rems(12. / 16.))
                    .text_color(ui::fg())
                    .child(task.title.clone()),
            ),
    )
}

impl SessionView {
    /// The look the list takes now: the chosen one, except that the panel
    /// becomes the island where the pane can't spare its column.
    pub(super) fn todo_style_now(&self, rem_size: Pixels, cx: &App) -> TodoStyle {
        let style = todo_style::style(cx);
        if style != TodoStyle::Panel {
            return style;
        }
        let pane = self.todo_pane_width(rem_size);
        if pane - PANEL_W >= PANEL_MIN_REST {
            TodoStyle::Panel
        } else {
            TodoStyle::Island
        }
    }

    /// The agent pane's width (px at 100 %), the panel column included
    /// while it takes room beside the conversation.
    fn todo_pane_width(&self, rem_size: Pixels) -> f32 {
        let rem = f32::from(rems(1. / 16.).to_pixels(rem_size));
        let column = self.todo.panel_shown.get() && !self.todo.panel_floats.get();
        self.pane_width.get() / rem + if column { PANEL_W } else { 0. }
    }

    /// The panel floats over the conversation's right side when the pane is
    /// wide enough for the centered Reading column and the panel side by
    /// side, so the conversation stays centered in the pane; at Full width
    /// it always takes its column ([`todo_view::panel_floats`]).
    pub(super) fn todo_panel_floats(&self, rem_size: Pixels, cx: &App) -> bool {
        todo_view::panel_floats(
            self.todo_pane_width(rem_size),
            super::super::chat_width::width(cx),
        )
    }

    /// The message rail sits on the conversation's left edge, as a ruler,
    /// while the task panel is the chosen look.
    pub(super) fn todo_rail_left(&self, cx: &App) -> bool {
        todo_style::style(cx) == TodoStyle::Panel
    }

    /// The list is unfolded.
    #[cfg(test)]
    pub(crate) fn todo_open(&self) -> bool {
        self.todo.open
    }

    /// The list's progress and lines for the tab, while it has tasks.
    pub fn todo_brief(&self, cx: &App) -> Option<TodoBrief> {
        if self.todo.tasks.is_empty() {
            return None;
        }
        let progress = Progress::of(&self.todo.tasks);
        let brief = language::text(cx, "session.todo.brief.prefix");
        let mut lines = format!("{brief} {}", progress.label());
        for task in &self.todo.tasks {
            let mark = match task.status.as_str() {
                "done" => "✓",
                "in_progress" => "●",
                "blocked" => "!",
                "dropped" => "–",
                _ => "○",
            };
            lines.push_str(&format!("\n{mark} {}", task.title));
        }
        Some(TodoBrief {
            progress,
            lines: lines.into(),
        })
    }

    /// A new list from the agent: show it, draw in what just finished and,
    /// with Task notices on, announce only finished tasks.
    pub(crate) fn apply_todo(&mut self, tasks: Vec<TodoTask>, cx: &mut Context<Self>) {
        let changes = self.todo.apply(tasks);
        if self.todo.drawing() {
            self.repaint_for(super::super::state::TODO_FRESH, cx);
        }
        if changes.is_empty() || !todo_style::toasts(cx) {
            return;
        }
        let progress = Progress::of(&self.todo.tasks);
        let done = language::text(cx, "session.todo.task_done.prefix");
        for change in changes {
            let note = match change {
                Change::Done(title) => {
                    Notification::success(title).title(format!("{done} {}", progress.label()))
                }
                // A task can wait on a tool while the session continues.
                Change::Blocked(..) => continue,
            };
            // A click only shows the agent: unfolding the list here left it
            // open on every later visit to that tab.
            self.toast(note, cx);
        }
    }

    /// Repaint every frame for `span`, for timed effects that aren't an
    /// element animation.
    fn repaint_for(&self, span: Duration, cx: &mut Context<Self>) {
        let until = Instant::now() + span;
        cx.spawn(async move |this, cx| {
            while Instant::now() < until {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// A: a chip beside the model and effort; the list opens above it.
    pub(super) fn render_todo_chip(&self, collapse: bool, cx: &App) -> Option<AnyElement> {
        if self.todo.tasks.is_empty() {
            return None;
        }
        let progress = Progress::of(&self.todo.tasks);
        let label = match todo_view::current(&self.todo.tasks) {
            Some(task) if !collapse => {
                let title: String = task.title.chars().take(22).collect();
                let more = if task.title.chars().count() > 22 {
                    "…"
                } else {
                    ""
                };
                format!("{} · {title}{more}", progress.label())
            }
            _ => progress.label(),
        };
        let tasks = self.todo.tasks.clone();
        let options = ChipPopoverOptions::new("todo", IconName::ListTodo, tone(progress), label)
            .title(language::text(cx, "session.todo.title"))
            .count(progress.label());
        Some(
            div()
                .id("todo-chip")
                .debug_selector(|| "todo-chip".into())
                .flex_shrink_0()
                .child(chip_popover(options, move || {
                    let list = crate::features::session::state::TodoIsland {
                        tasks: tasks.clone(),
                        ..Default::default()
                    };
                    todo_rows(&list, 0..list.tasks.len())
                }))
                .into_any_element(),
        )
    }

    /// B's room at the top of the conversation: the line itself is drawn
    /// over it by [`Self::render_todo_line_bar`], after the conversation, so
    /// its unfolded list lies over the messages while the folded bar never
    /// covers one.
    pub(super) fn render_todo_line(&self) -> Option<AnyElement> {
        (!self.todo.tasks.is_empty()).then(|| {
            div()
                .flex_none()
                .w_full()
                .h(rems(LINE_ROOM / 16.))
                .into_any_element()
        })
    }

    /// B: a slim bar across the top of the conversation, as wide as its
    /// column: the current task, the count and one segment per task along
    /// its bottom edge. A click unfolds the list inside the same card.
    pub(super) fn render_todo_line_bar(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tasks = &self.todo.tasks;
        if tasks.is_empty() {
            return None;
        }
        let progress = Progress::of(tasks);
        let t = self.todo_morph();
        let content = todo_content_height(tasks).min(TODO_MAX_BODY);
        let segments = h_flex()
            .mx_3()
            .mb(rems(7. / 16.))
            .h(px(3.))
            .gap(px(3.))
            .children(tasks.iter().map(|task| {
                div()
                    .flex_1()
                    .h_full()
                    .rounded_full()
                    .bg(status_color(&task.status))
            }));
        let row = h_flex()
            .id("todo-line-row")
            .debug_selector(|| "todo-line".into())
            .role(Role::Button)
            .aria_label(language::text(
                cx,
                if self.todo.open {
                    "session.todo.hide"
                } else {
                    "session.todo.show"
                },
            ))
            .aria_expanded(self.todo.open)
            .w_full()
            .h(rems(LINE_ROW / 16.))
            .px_3()
            .gap_2()
            .items_center()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.toggle_todo(cx)))
            .tooltip({
                let key = if self.todo.open {
                    "session.todo.hide"
                } else {
                    "session.todo.show"
                };
                move |window, cx| Tooltip::new(language::text(cx, key)).build(window, cx)
            })
            .children(current_row(tasks))
            .when(todo_view::current(tasks).is_none(), |d| {
                d.child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(ui::success())
                        .child(language::text(cx, "session.todo.all_done")),
                )
            })
            .child(
                div()
                    .flex_shrink_0()
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(10.5))
                    .text_color(ui::muted())
                    .child(progress.label()),
            )
            .child(
                Icon::new(IconName::ChevronDown)
                    .xsmall()
                    .text_color(ui::faint())
                    .rotate(gpui_kit::radians(std::f32::consts::PI * t)),
            )
            .test_support();
        let list = (t > 0.01).then(|| {
            div()
                .h(rems(content * t / 16.))
                .overflow_hidden()
                .border_t_1()
                .border_color(ui::border())
                .opacity((t / 0.5).clamp(0., 1.))
                .child(
                    v_flex()
                        .id("todo-line-list")
                        .size_full()
                        .scroll_y()
                        .p(rems(TODO_LIST_PAD / 16.))
                        .gap(rems(TODO_ROW_GAP / 16.))
                        .children(todo_rows(&self.todo, 0..tasks.len())),
                )
        });
        Some(
            h_flex()
                .absolute()
                .top(rems(LINE_TOP / 16.))
                .left_0()
                .right_0()
                .justify_center()
                .map(|d| if narrow { d.px_3() } else { d.px_6() })
                .child(
                    v_flex()
                        .w_full()
                        .max_w(rems(720. / 16.))
                        .overflow_hidden()
                        .rounded_xl()
                        .bg(ui::popover_bg())
                        .border_1()
                        .border_color(ui::border_strong().opacity(0.6))
                        .when(t > 0.01, |d| d.shadow_lg())
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| this.fold_todo_outside(cx)))
                        .child(row)
                        .child(segments)
                        .children(list),
                )
                .into_any_element(),
        )
    }

    /// The panel column has something to show: tasks, helpers or jobs.
    pub(super) fn todo_panel_has_content(&self) -> bool {
        !self.todo.tasks.is_empty() || self.helpers_visible() || self.jobs_visible()
    }

    /// C: a column beside the conversation, always open: the task list,
    /// then the helpers (subagents) and the background jobs, which leave
    /// their chips over the composer while it shows.
    pub(super) fn render_todo_panel(
        &self,
        rem_size: Pixels,
        floats: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let shown =
            self.todo_panel_has_content() && self.todo_style_now(rem_size, cx) == TodoStyle::Panel;
        self.todo.panel_shown.set(shown);
        self.todo.panel_floats.set(floats);
        if !shown {
            return None;
        }
        let all = self.todo.panel_all;
        let show_less = language::text(cx, "session.todo.show_less");
        let show_all = language::text(cx, "session.todo.show_all.prefix");
        let tasks = (!self.todo.tasks.is_empty()).then(|| {
            let progress = Progress::of(&self.todo.tasks);
            // A long list folds what is settled into one row and cuts the
            // open tasks; "Show all" lists every one.
            let tasks = &self.todo.tasks;
            let window = if self.todo.panel_all_tasks {
                todo_view::Window {
                    shown: (0..tasks.len()).collect(),
                    ..Default::default()
                }
            } else {
                todo_view::window(tasks, PANEL_TASK_ROWS)
            };
            let cut = window.settled > 0 || window.more > 0;
            let mut rows: Vec<AnyElement> = Vec::new();
            if window.settled > 0 {
                let done_unit = language::text(
                    cx,
                    if window.settled == 1 {
                        "session.todo.done.one"
                    } else {
                        "session.todo.done.other"
                    },
                );
                rows.push(
                    h_flex()
                        .h(rems(26. / 16.))
                        .px_2()
                        .gap_2()
                        .items_center()
                        .child(todo_badge("done").size(rems(14. / 16.)))
                        .child(
                            div()
                                .text_size(rems(12. / 16.))
                                .text_color(ui::faint())
                                .child(format!("{} {done_unit}", window.settled)),
                        )
                        .into_any_element(),
                );
            }
            rows.extend(window.shown.iter().map(|&i| {
                PanelTaskRow {
                    index: i,
                    task: tasks[i].clone(),
                }
                .into_any_element()
            }));
            if cut || self.todo.panel_all_tasks {
                rows.push(
                    div()
                        .id("todo-panel-tasks-more")
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(ui::muted())
                        .cursor_pointer()
                        .hover(|d| d.text_color(ui::fg()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.todo.panel_all_tasks = !this.todo.panel_all_tasks;
                                cx.notify();
                            }),
                        )
                        .child(if self.todo.panel_all_tasks {
                            show_less
                        } else {
                            format!("{show_all} {}", tasks.len())
                        })
                        .into_any_element(),
                );
            }
            panel_card(
                language::text(cx, "session.todo.panel_tasks"),
                progress.label(),
                Some(progress_bar(progress).h(px(3.))),
                rows,
            )
            .debug_selector(|| "todo-panel-tasks-card".into())
        });
        let helpers = self.helpers_visible().then(|| {
            let (active, rows) = self.helper_rows();
            let hidden = rows.len().saturating_sub(PANEL_ROWS);
            let mut items: Vec<AnyElement> = rows
                .iter()
                .take(if all { rows.len() } else { PANEL_ROWS })
                .map(|(id, agent, status, color, label, _)| {
                    // A click opens its activity.
                    let id = id.clone();
                    compact_row(
                        SharedString::from(format!("todo-panel-agent-{id}")),
                        "todo-panel-agent",
                        div()
                            .size(rems(7. / 16.))
                            .rounded_full()
                            .bg(*color)
                            .into_any_element(),
                        agent.clone(),
                        // The model without its provider: "claude-haiku-5-5 · low".
                        label.as_deref().map_or_else(
                            || status.clone(),
                            |label| label.rsplit('/').next().unwrap_or(label).to_string(),
                        ),
                        language::text(cx, "session.todo.show_activity"),
                    )
                    // On press, as the rail's buttons: the panel may redraw
                    // before the release.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            // As a row of the Helpers card: in the docked
                            // Agents panel when it is open, else the window.
                            cx.emit(crate::features::session::SessionEvent::OpenAgentActivity(
                                id.clone(),
                            ));
                        }),
                    )
                    .into_any_element()
                })
                .collect();
            if hidden > 0 {
                items.push(self.panel_more(hidden, all, cx));
            }
            let active_unit = language::text(
                cx,
                if active == 1 {
                    "session.activity.active.one"
                } else {
                    "session.activity.active.other"
                },
            );
            panel_card(
                language::text(cx, "session.todo.panel_agents"),
                format!("{active} {active_unit} · {}", rows.len()),
                None,
                items,
            )
        });
        let jobs = self.jobs_visible().then(|| {
            let rows = self.job_rows(cx);
            let running = rows.iter().filter(|row| row.is_running()).count();
            let hidden = rows.len().saturating_sub(PANEL_ROWS);
            let mut items: Vec<AnyElement> = rows
                .iter()
                .take(if all { rows.len() } else { PANEL_ROWS })
                .map(|row| {
                    // A click opens the Agents window's Jobs tab with this
                    // job's output unfolded.
                    let id = row.id().to_string();
                    let marker = if row.is_running() {
                        ui::spinner(gpui_kit::component::Size::XSmall, ui::accent())
                            .into_any_element()
                    } else if row.failed() {
                        Icon::new(IconName::X)
                            .xsmall()
                            .text_color(ui::danger())
                            .into_any_element()
                    } else {
                        Icon::new(IconName::Check)
                            .xsmall()
                            .text_color(ui::success())
                            .into_any_element()
                    };
                    compact_row(
                        SharedString::from(format!("todo-panel-job-{id}")),
                        "todo-panel-job",
                        marker,
                        row.label().to_string(),
                        row.state().to_string(),
                        language::text(cx, "session.todo.open_in_jobs"),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_job(&id, cx);
                        }),
                    )
                    .into_any_element()
                })
                .collect();
            if hidden > 0 {
                items.push(self.panel_more(hidden, all, cx));
            }
            let running_unit = language::text(
                cx,
                if running == 1 {
                    "session.todo.running.one"
                } else {
                    "session.todo.running.other"
                },
            );
            panel_card(
                language::text(cx, "session.todo.panel_jobs"),
                if running > 0 {
                    format!("{running} {running_unit} · {}", rows.len())
                } else {
                    rows.len().to_string()
                },
                None,
                items,
            )
        });
        Some(
            v_flex()
                .debug_selector(|| "todo-panel".into())
                .when(floats, |d| d.absolute().top_0().right_0().bottom_0())
                .flex_none()
                .w(rems(PANEL_W / 16.))
                .h_full()
                .child(
                    v_flex()
                        .id("todo-panel-list")
                        .size_full()
                        .scroll_y()
                        .py_3()
                        // Clear of the conversation's scroll rail, whose ticks
                        // sit on its right edge.
                        .pl_3()
                        .pr_3()
                        // One floating card per section, separated by space.
                        .gap_3()
                        .children(tasks)
                        .children(helpers)
                        .children(jobs),
                )
                .with_animation(
                    "todo-panel-in",
                    Animation::new(Duration::from_millis(280)),
                    |panel, t| {
                        let s = ui::spring(t);
                        panel.opacity(s.min(1.)).ml(px(24. * (1. - s)))
                    },
                )
                .into_any_element(),
        )
    }

    /// "Show 3 more" / "Show less" under a panel section.
    pub(super) fn panel_more(
        &self,
        hidden: usize,
        all: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let more = if all {
            language::text(cx, "session.todo.show_less")
        } else {
            format!(
                "{} {hidden} {}",
                language::text(cx, "session.todo.show_more.prefix"),
                language::text(cx, "session.todo.show_more.suffix"),
            )
        };
        div()
            .id(SharedString::from(format!("todo-panel-more-{hidden}")))
            .px_2()
            .py_1()
            .text_xs()
            .text_color(ui::muted())
            .cursor_pointer()
            .hover(|d| d.text_color(ui::fg()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.todo.panel_all = !this.todo.panel_all;
                    cx.notify();
                }),
            )
            .child(more)
            .into_any_element()
    }

    /// D: a card at the end of the conversation, above the composer: the
    /// current task and its neighbours, all of them once unfolded.
    pub(super) fn render_todo_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tasks = &self.todo.tasks;
        if tasks.is_empty() {
            return None;
        }
        let progress = Progress::of(tasks);
        let open = self.todo.open;
        let at = todo_view::current(tasks)
            .and_then(|current| tasks.iter().position(|t| std::ptr::eq(t, current)))
            .unwrap_or(tasks.len().saturating_sub(1));
        let range = if open || tasks.len() <= CARD_ROWS {
            0..tasks.len()
        } else {
            let start = at.saturating_sub(1).min(tasks.len() - CARD_ROWS);
            start..start + CARD_ROWS
        };
        let hidden = tasks.len() - range.len();
        let more = if open {
            language::text(cx, "session.todo.show_less")
        } else {
            format!("+{hidden} {}", language::text(cx, "session.todo.more"))
        };
        Some(
            v_flex()
                .debug_selector(|| "todo-card".into())
                .w_full()
                .when_some(super::super::chat_width::cap(720., cx), |d, max| {
                    d.max_w(max)
                })
                .mb_2()
                .p_3()
                .gap_2()
                .rounded_xl()
                .bg(ui::surface().opacity(0.55))
                .border_1()
                .border_color(ui::border())
                .child(
                    h_flex()
                        .gap_3()
                        .items_center()
                        .child(heading(progress, cx))
                        .child(div().flex_1().child(progress_bar(progress))),
                )
                .child(
                    v_flex()
                        .id("todo-card-list")
                        .max_h(rems(TODO_MAX_BODY / 16.))
                        .scroll_y()
                        .gap(rems(TODO_ROW_GAP / 16.))
                        .children(todo_rows(&self.todo, range)),
                )
                .when(tasks.len() > CARD_ROWS, |d| {
                    d.child(
                        div()
                            .id("todo-card-more")
                            .debug_selector(|| "todo-card-more".into())
                            .role(Role::Button)
                            .aria_label(more.clone())
                            .aria_expanded(open)
                            .px_2()
                            .text_xs()
                            .text_color(ui::muted())
                            .cursor_pointer()
                            .hover(|d| d.text_color(ui::fg()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.todo.open = !this.todo.open;
                                cx.notify();
                            }))
                            .child(more)
                            .test_support(),
                    )
                })
                .with_animation(
                    "todo-card-in",
                    Animation::new(Duration::from_millis(260)),
                    |card, t| {
                        let s = ui::spring(t);
                        card.opacity(s.min(1.)).mt(px(10. * (1. - s)))
                    },
                )
                .into_any_element(),
        )
    }

    /// F: a small widget in a corner of the conversation: progress, the
    /// current task and the next one; a click unfolds the list, a drag
    /// moves it to another corner.
    pub(super) fn render_todo_corner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tasks = &self.todo.tasks;
        if tasks.is_empty() {
            return None;
        }
        let progress = Progress::of(tasks);
        let corner = todo_style::corner(cx);
        let t = self.todo_morph();
        let width = CORNER_W + (CORNER_OPEN_W - CORNER_W) * t;
        let content = todo_content_height(tasks).min(TODO_MAX_BODY);
        let next = todo_view::current(tasks)
            .and_then(|current| tasks.iter().position(|t| std::ptr::eq(t, current)))
            .and_then(|at| tasks[at + 1..].iter().find(|t| t.status == "pending"));
        let todo_title = language::text(cx, "session.todo.title");
        let all_done = language::text(cx, "session.todo.all_done");
        let next_prefix = language::text(cx, "session.todo.next.prefix");
        let head = h_flex()
            .id("todo-corner-head")
            .role(Role::Button)
            .aria_label(language::text(
                cx,
                if self.todo.open {
                    "session.todo.hide"
                } else {
                    "session.todo.show"
                },
            ))
            .aria_expanded(self.todo.open)
            .gap_2()
            .items_center()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.toggle_todo(cx)))
            .on_drag(
                TodoCornerDrag(format!("{todo_title} {}", progress.label()).into()),
                |drag, _, _, cx| cx.new(|_| drag.clone()),
            )
            .child(ui::progress_ring(
                progress.fraction(),
                tone(progress),
                false,
                rems(22. / 16.),
            ))
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(
                                div()
                                    .font_family(ui::mono())
                                    .text_size(ui::code_rems(10.5))
                                    .text_color(ui::muted())
                                    .child(progress.label()),
                            )
                            .child(div().flex_1())
                            .child(
                                Icon::new(IconName::GripHorizontal)
                                    .xsmall()
                                    .text_color(ui::faint()),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(rems(11.5 / 16.))
                            .text_color(match todo_view::current(tasks) {
                                Some(task) if task.status == "blocked" => ui::warning(),
                                _ => ui::fg(),
                            })
                            .child(
                                todo_view::current(tasks)
                                    .map_or_else(|| all_done.clone(), |t| t.title.clone()),
                            ),
                    )
                    .when_some(next.filter(|_| t < 0.5), |d, next| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(rems(10.5 / 16.))
                                .text_color(ui::faint())
                                .child(format!("{next_prefix} {}", next.title)),
                        )
                    }),
            )
            .test_support();
        let list = (t > 0.01).then(|| {
            div()
                .h(rems(content * t / 16.))
                .overflow_hidden()
                .opacity((t / 0.5).clamp(0., 1.))
                .child(
                    v_flex()
                        .id("todo-corner-list")
                        .size_full()
                        .scroll_y()
                        .pt_2()
                        .gap(rems(TODO_ROW_GAP / 16.))
                        .children(todo_rows(&self.todo, 0..tasks.len())),
                )
        });
        let edge = rems(CORNER_EDGE / 16.);
        Some(
            v_flex()
                .debug_selector(|| "todo-corner".into())
                .absolute()
                .map(|d| {
                    if corner.top() {
                        d.top(edge)
                    } else {
                        d.bottom(edge)
                    }
                })
                .map(|d| {
                    if corner.left() {
                        d.left(edge)
                    } else {
                        d.right(edge)
                    }
                })
                .w(rems(width / 16.))
                .p_2p5()
                .rounded_xl()
                .bg(ui::popover_bg())
                .border_1()
                .border_color(ui::border_strong().opacity(0.8))
                .shadow_lg()
                .occlude()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.fold_todo_outside(cx)))
                // Bottom corners grow upward: the list comes first.
                .map(|d| {
                    if corner.top() {
                        d.child(head).children(list)
                    } else {
                        d.children(list).child(head)
                    }
                })
                .into_any_element(),
        )
    }

    /// A click anywhere outside an unfolded list folds it.
    fn fold_todo_outside(&mut self, cx: &mut Context<Self>) {
        if self.todo.open {
            self.toggle_todo(cx);
            self.todo.folded_outside_at = Some(Instant::now());
        }
    }

    /// Drop the corner widget where the pointer is: the nearest corner.
    pub(super) fn drop_todo_corner(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(area) = self.todo.area.get() else {
            return;
        };
        let at = window.mouse_position() - area.origin;
        let corner = Corner::nearest(
            f32::from(at.x),
            f32::from(at.y),
            f32::from(area.size.width),
            f32::from(area.size.height),
        );
        todo_style::set_corner(corner, cx);
        cx.notify();
    }

    /// H's trigger: a progress ring over the composer, by Engram and the
    /// review. It pops when a task finishes and breathes amber while one is
    /// blocked.
    pub(super) fn render_todo_ring(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.todo.tasks.is_empty() || todo_style::style(cx) != TodoStyle::Drawer {
            return None;
        }
        let progress = Progress::of(&self.todo.tasks);
        let color = tone(progress);
        let reduce = cx.reduce_motion();
        let ring = h_flex()
            .id("todo-ring")
            .debug_selector(|| "todo-ring".into())
            .role(Role::Button)
            .aria_label(language::text(
                cx,
                if self.todo.open {
                    "session.todo.hide"
                } else {
                    "session.todo.show"
                },
            ))
            .aria_expanded(self.todo.open)
            .flex_none()
            .h_5()
            .px_1()
            .gap_0p5()
            .items_center()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(ui::surface_hover()))
            .tooltip({
                let key = if self.todo.open {
                    "session.todo.hide"
                } else {
                    "session.todo.show"
                };
                move |window, cx| Tooltip::new(language::text(cx, key)).build(window, cx)
            })
            .on_click(cx.listener(|this, _, _, cx| this.toggle_todo(cx)))
            .child(
                div()
                    .relative()
                    .size(rems(1.))
                    .child(ui::progress_ring(
                        progress.fraction(),
                        color,
                        false,
                        rems(1.),
                    ))
                    .when(progress.blocked > 0 && !reduce, |d| {
                        d.child(ui::pulse(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded_full()
                                .border_1()
                                .border_color(ui::warning()),
                        ))
                    }),
            )
            .child(
                div()
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(10.5))
                    .text_color(if progress.finished() {
                        ui::success()
                    } else {
                        ui::muted()
                    })
                    .child(progress.label()),
            )
            .test_support();
        if reduce {
            return Some(ring.into_any_element());
        }
        // A pop each time another task finishes: the id changes with the
        // count, so the animation plays once per step.
        Some(
            ring.with_animation(
                ElementId::Name(format!("todo-ring-pop-{}", progress.done).into()),
                Animation::new(Duration::from_millis(420)),
                |ring, t| {
                    let lift = (1. - ui::spring(t)).abs();
                    ring.mt(px(-3. * lift))
                },
            )
            .into_any_element(),
        )
    }

    /// H: the list as a sheet that rises from behind the composer's top
    /// edge, its rows following one after another from the bottom.
    pub(super) fn render_todo_drawer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tasks = &self.todo.tasks;
        let t = self.todo_morph();
        if tasks.is_empty() || t <= 0.001 {
            return None;
        }
        let progress = Progress::of(tasks);
        let content = todo_content_height(tasks).min(TODO_MAX_BODY);
        let sheet_h = TODO_PILL + content + DRAWER_TUCK;
        // Behind the composer: the clip's bottom edge is the composer's top
        // (plus the tuck), so the sheet seems to slide out from under it.
        let rise = ui::spring(t.min(1.));
        let offset = (1. - rise) * sheet_h;
        let count = tasks.len();
        let rows = todo_rows(&self.todo, 0..count)
            .into_iter()
            .enumerate()
            .map(|(i, row)| {
                // The bottom row first, then upward.
                let from_bottom = (count - 1 - i) as f32;
                let start = 0.25 + from_bottom * 0.06;
                let shown = ((t - start) / 0.3).clamp(0., 1.);
                div()
                    .opacity(ease_out(shown))
                    .relative()
                    .top(px(4. * (1. - ease_out(shown))))
                    .child(row)
            });
        Some(
            div()
                .debug_selector(|| "todo-drawer".into())
                .absolute()
                .left_0()
                .right_0()
                .bottom(relative(1.))
                .mb(rems(-DRAWER_TUCK / 16.))
                .h(rems((sheet_h + 12.) / 16.))
                .overflow_hidden()
                .child(
                    v_flex()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(rems(-offset / 16.))
                        .h(rems(sheet_h / 16.))
                        .debug_selector(|| "todo-drawer-sheet".into())
                        .rounded_t_xl()
                        .bg(ui::popover_bg())
                        .border_1()
                        .border_b_0()
                        .border_color(ui::border_strong().opacity(0.8))
                        .shadow_lg()
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| this.fold_todo_outside(cx)))
                        .child(
                            h_flex()
                                .h(rems(TODO_PILL / 16.))
                                .px_3()
                                .gap_3()
                                .items_center()
                                .child(heading(progress, cx))
                                .child(div().flex_1().child(progress_bar(progress).w(relative(
                                    // The bar fills as the sheet settles.
                                    ease_out(t).min(1.),
                                ))))
                                // The sheet covers the ring that opened it:
                                // it closes from here.
                                .child(
                                    div()
                                        .id("todo-drawer-close")
                                        .role(Role::Button)
                                        .aria_label(language::text(cx, "session.todo.hide"))
                                        .flex_none()
                                        .size(rems(22. / 16.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .text_color(ui::faint())
                                        .hover(|d| d.text_color(ui::fg()).bg(ui::surface_hover()))
                                        .tooltip(|window, cx| {
                                            Tooltip::new(language::text(cx, "session.todo.hide"))
                                                .build(window, cx)
                                        })
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.toggle_todo(cx)),
                                        )
                                        .child(Icon::new(IconName::ChevronDown).xsmall())
                                        .test_support(),
                                ),
                        )
                        .child(
                            v_flex()
                                .id("todo-drawer-list")
                                .h(rems((content + DRAWER_TUCK) / 16.))
                                .scroll_y()
                                .px(rems(TODO_LIST_PAD / 16.))
                                .pb(rems(DRAWER_TUCK / 16.))
                                .gap(rems(TODO_ROW_GAP / 16.))
                                .children(rows),
                        )
                        // The conversation's live indicators (the Working pulse
                        // at its end) don't show through the sheet. Only its
                        // part above the composer's top covers: the composer
                        // paints over the rest, and its own indicators (the
                        // ring round Stop) stay lit.
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .bottom(rems((DRAWER_TUCK + offset) / 16.))
                                .child(self.live_slots.cover()),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// The ring on an agent's tab (`Progress on tab`): progress, amber while a
/// task is blocked, green once all are done.
pub fn tab_ring(brief: &TodoBrief, size: Rems) -> impl IntoElement {
    ui::progress_ring(brief.progress.fraction(), tone(brief.progress), false, size)
}
