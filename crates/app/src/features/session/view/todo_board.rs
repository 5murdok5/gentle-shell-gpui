//! The task list as a board (Configuration › Appearance › Task list ›
//! Board): one card above the composer for the run, in the app's quiet
//! card style. A header names the task at work, the turn's clock and the
//! helpers on it; under it, To-dos and Agents on the left, Activity,
//! Background and the changed files on the right (one column when the
//! composer is narrow or a side is empty). The header folds the card, a
//! section's label folds that section.

use crate::shared::button::ActionButton;
use std::time::Duration;

use gentle_core::todo_view::{self, Progress, Step};
use gentle_core::tools::TodoTask;
use gentle_core::transcript::ToolStatus;
use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::todo_island::todo_badge;
use super::todo_styles::{progress_bar, tone};
use crate::features::session::SessionView;
use crate::features::session::agents::{Helper, now_ms, status_color};
use crate::shared::language;
use crate::shared::ui;
use crate::shared::ui::ScrollArea as _;

/// The board's sections, as bits of `TodoIsland::board_shut`.
const TASKS: u8 = 1;
const STEPS: u8 = 2;
const AGENTS: u8 = 4;
const JOBS: u8 = 8;
/// Steps Activity lists, the latest last.
const STEP_ROWS: usize = 6;
/// Helpers and jobs a section lists before "Show N more".
const ROWS: usize = 4;
/// Helpers the header shows as marks.
const HEADER_AVATARS: usize = 4;
/// The composer width from which the sections sit side by side.
const TWO_COLUMNS: f32 = 560.;
/// The body's tallest height before it scrolls.
const MAX_BODY: f32 = 420.;
/// One line of a section: a task, a step.
const ROW: f32 = 22.;
/// The column a row's marker sits in, so titles line up under the label.
const MARKER: f32 = 14.;

fn px16(size: f32) -> Rems {
    rems(size / 16.)
}

/// A fixed box that centers a row's marker.
fn marker_box(marker: impl IntoElement) -> Div {
    div()
        .flex_none()
        .size(px16(MARKER))
        .flex()
        .items_center()
        .justify_center()
        .child(marker)
}

/// A quiet dot: a settled step, a pending task.
fn dot(color: Hsla) -> AnyElement {
    div()
        .size(px(4.))
        .rounded_full()
        .bg(color)
        .into_any_element()
}

/// Counts and clocks, in the code font.
fn figure(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex_none()
        .font_family(ui::mono())
        .text_size(ui::code_rems(10.5))
        .text_color(color)
        .child(text.into())
}

/// A helper's mark: the model's logo (a robot when it has none) on a
/// small disc; an arc turns round it while it works, a finished one that
/// failed wears its color as a ring.
fn avatar(status: &str, model: Option<&str>, size: f32) -> Div {
    let active = gentle_core::activity::is_active_status(status);
    let failed = matches!(
        status,
        "failed" | "error" | "aborted" | "cancelled" | "stopped"
    );
    div()
        .relative()
        .flex_none()
        .size(px16(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(ui::raised())
        .when(failed, |d| {
            d.border_1().border_color(status_color(status).opacity(0.6))
        })
        .when(active, |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .child(ui::ring_spinner(ui::petal(), px16(size))),
            )
        })
        .child(match model.and_then(gentle_core::provider_brand::of) {
            Some(brand) => ui::brand_mark(brand, px16(size * 0.55)),
            None => Icon::new(IconName::Bot)
                .xsmall()
                .text_color(ui::muted())
                .into_any_element(),
        })
}

/// A task: a check once done, the live arc while in progress, a ring
/// while pending; only the one at work reads in full color.
fn task_row(task: &TodoTask, index: usize) -> AnyElement {
    let marker = match task.status.as_str() {
        "done" => Icon::new(IconName::Check)
            .xsmall()
            .text_color(ui::success())
            .into_any_element(),
        "in_progress" => ui::ring_spinner(ui::petal(), px16(11.)).into_any_element(),
        "pending" => div()
            .size(px16(9.))
            .rounded_full()
            .border_1()
            .border_color(ui::border_strong())
            .into_any_element(),
        status => todo_badge(status).size(px16(12.)).into_any_element(),
    };
    let active = task.status == "in_progress";
    let note = task
        .note
        .as_deref()
        .filter(|note| !note.trim().is_empty() && task.status == "blocked");
    h_flex()
        .id(("todo-board-task", index))
        .h(px16(ROW))
        .gap_2()
        .items_center()
        .min_w_0()
        .child(marker_box(marker))
        .child(
            div()
                .flex_shrink(1.)
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(if active { ui::fg() } else { ui::muted() })
                .child(task.title.clone()),
        )
        .when_some(note, |d, note| {
            d.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px16(11.))
                    .text_color(ui::warning())
                    .child(note.to_string()),
            )
        })
        .into_any_element()
}

/// A step: a quiet dot once done, the live arc while it runs, an X if it
/// failed; what it did, what it touched in the code font, and the lines it
/// added and removed.
fn step_row(step: Step) -> AnyElement {
    let running = step.status == ToolStatus::Running;
    let marker = match step.status {
        ToolStatus::Running => ui::ring_spinner(ui::petal(), px16(11.)).into_any_element(),
        ToolStatus::Failed => Icon::new(IconName::X)
            .xsmall()
            .text_color(ui::danger())
            .into_any_element(),
        ToolStatus::Done => dot(ui::border_strong()),
    };
    let lines = |count: Option<usize>, sign: &'static str, color: Hsla| {
        count
            .filter(|n| *n > 0)
            .map(|n| figure(format!("{sign}{n}"), color))
    };
    h_flex()
        .debug_selector(|| "todo-board-step".into())
        .h(px16(ROW))
        .gap_2()
        .items_center()
        .min_w_0()
        .child(marker_box(marker))
        .child(
            div()
                .flex_none()
                .text_xs()
                .text_color(if running { ui::fg() } else { ui::muted() })
                .child(step.title),
        )
        .when(!step.subject.is_empty(), |d| {
            d.child(
                div()
                    .flex_shrink(1.)
                    .min_w_0()
                    .truncate()
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(11.))
                    .text_color(ui::faint())
                    .child(step.subject),
            )
        })
        .children(lines(step.added, "+", ui::success()))
        .children(lines(step.removed, "−", ui::danger()))
        .into_any_element()
}

impl SessionView {
    /// The board has something to show: a list, helpers or jobs, or the
    /// steps of a turn that runs.
    pub(super) fn todo_board_shown(&self) -> bool {
        self.todo_panel_has_content() || self.busy()
    }

    pub(super) fn render_todo_board(
        &self,
        rem_size: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.todo_board_shown() {
            return None;
        }
        let folded = self.todo.board_folded;
        let body = (!folded).then(|| self.board_body(rem_size, cx));
        Some(
            ui::card()
                .debug_selector(|| "todo-board".into())
                .w_full()
                .when_some(super::super::chat_width::cap(720., cx), |d, max| {
                    d.max_w(max)
                })
                .mb_2()
                .child(self.board_header(cx))
                .children(body)
                .with_animation(
                    "todo-board-in",
                    Animation::new(Duration::from_millis(260)),
                    |board, t| {
                        let s = ui::spring(t);
                        board.opacity(s.min(1.)).mt(px(8. * (1. - s)))
                    },
                )
                .into_any_element(),
        )
    }

    /// The task at work (or what the run is doing), the turn's clock, the
    /// helpers' marks and the fold.
    fn board_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tasks = &self.todo.tasks;
        let progress = Progress::of(tasks);
        let busy = self.busy();
        let folded = self.todo.board_folded;
        let title = match todo_view::current(tasks) {
            Some(task) => task.title.clone(),
            None if busy => language::text(cx, "session.todo.board_working"),
            None if !tasks.is_empty() => language::text(cx, "session.todo.all_done"),
            None => language::text(cx, "session.todo.board_title"),
        };
        let marker = if busy {
            ui::ring_spinner(ui::petal(), px16(13.)).into_any_element()
        } else if progress.finished() {
            Icon::new(IconName::Check)
                .small()
                .text_color(ui::success())
                .into_any_element()
        } else if !tasks.is_empty() {
            ui::progress_ring(progress.fraction(), tone(progress), false, px16(14.))
                .into_any_element()
        } else {
            Icon::new(IconName::LayoutDashboard)
                .xsmall()
                .text_color(ui::muted())
                .into_any_element()
        };
        let since = self
            .turn_since()
            .filter(|_| busy)
            .map(|since| super::clock(since.elapsed()));
        let helpers = self.helpers();
        let marks = h_flex().flex_none().gap_0p5().children(
            helpers
                .iter()
                .take(HEADER_AVATARS)
                .map(|helper| avatar(helper.status(), helper.model(), 18.)),
        );
        let fold_key = if folded {
            "session.todo.board_unfold"
        } else {
            "session.todo.board_fold"
        };
        h_flex()
            .id("todo-board-head")
            .debug_selector(|| "todo-board-head".into())
            .role(Role::Button)
            .aria_label(language::text(cx, fold_key))
            .aria_expanded(!folded)
            .px_3()
            .py_2()
            .gap_2()
            .items_center()
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(language::text(cx, fold_key)).build(window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.todo.board_folded = !this.todo.board_folded;
                cx.notify();
            }))
            .child(marker_box(marker))
            .child(
                div()
                    .flex_shrink(1.)
                    .min_w_0()
                    .truncate()
                    .text_size(px16(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ui::fg())
                    .child(title),
            )
            .when_some(since, |d, since| d.child(figure(since, ui::faint())))
            .child(div().flex_1())
            .when(!helpers.is_empty(), |d| d.child(marks))
            .when(!tasks.is_empty(), |d| {
                d.child(figure(
                    progress.label(),
                    if progress.finished() {
                        ui::success()
                    } else {
                        ui::muted()
                    },
                ))
            })
            .child(
                Icon::new(IconName::ChevronDown)
                    .xsmall()
                    .text_color(ui::faint())
                    .rotate(gpui_kit::radians(if folded {
                        0.
                    } else {
                        std::f32::consts::PI
                    })),
            )
            .test_support()
    }

    /// To-dos and Agents stack independently of Activity, Background and Files
    /// when both columns fit and have content; otherwise use reading order.
    fn board_body(&self, rem_size: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let todos = self.board_todos(cx);
        let activity = self.board_activity(cx);
        let agents = self.board_agents(cx);
        let jobs = self.board_jobs(cx);
        let files = self.board_files(cx);
        let max = super::super::chat_width::cap(super::COMPOSER_MAX, cx);
        let two = f32::from(super::composer_width(self.pane_width.get(), rem_size, max))
            >= f32::from(rems(TWO_COLUMNS / 16.).to_pixels(rem_size));
        let split = two
            && (todos.is_some() || agents.is_some())
            && (activity.is_some() || jobs.is_some() || files.is_some());
        let content = if split {
            let column = || v_flex().flex_1().flex_basis(relative(0.)).min_w_0().gap_3();
            h_flex()
                .items_start()
                .gap_6()
                .child(column().children(todos).children(agents))
                .child(column().children(activity).children(jobs).children(files))
        } else {
            v_flex().gap_3().children(
                todos
                    .into_iter()
                    .chain(activity)
                    .chain(agents)
                    .chain(jobs)
                    .chain(files),
            )
        };
        v_flex()
            .id("todo-board-body")
            .max_h(rems(MAX_BODY / 16.))
            .scroll_y()
            .px_3()
            .pb_3()
            .child(content)
            .into_any_element()
    }

    /// A section: its label (name, count, an optional extra) folds it; its
    /// rows under it.
    fn board_section(
        &self,
        bit: u8,
        name: String,
        count: String,
        extra: Option<AnyElement>,
        rows: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shut = self.todo.board_shut & bit != 0;
        v_flex()
            .min_w_0()
            .child(
                h_flex()
                    .id(SharedString::from(format!("todo-board-section-{bit}")))
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .aria_expanded(!shut)
                    .h(px16(20.))
                    .gap_1p5()
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.todo.board_shut ^= bit;
                        cx.notify();
                    }))
                    .child(ui::section_label(name))
                    .child(figure(count, ui::faint()))
                    .children(extra)
                    .child(div().flex_1())
                    .when(shut, |d| {
                        d.child(
                            Icon::new(IconName::ChevronRight)
                                .xsmall()
                                .text_color(ui::faint()),
                        )
                    })
                    .test_support(),
            )
            .when(!shut, |d| d.children(rows))
            .into_any_element()
    }

    fn board_todos(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tasks = &self.todo.tasks;
        if tasks.is_empty() {
            return None;
        }
        let progress = Progress::of(tasks);
        let list = v_flex()
            .id("todo-board-list")
            .max_h(rems(8. * ROW / 16.))
            .scroll_y()
            .children(tasks.iter().enumerate().map(|(i, task)| task_row(task, i)))
            .into_any_element();
        Some(
            self.board_section(
                TASKS,
                language::text(cx, "session.todo.title"),
                progress.label(),
                Some(
                    div()
                        .flex_none()
                        .w(px16(40.))
                        .child(progress_bar(progress).h(px(2.)))
                        .into_any_element(),
                ),
                vec![list],
                cx,
            ),
        )
    }

    fn board_activity(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (total, steps) = todo_view::turn_steps(&self.transcript.items, STEP_ROWS);
        if total == 0 {
            return None;
        }
        Some(self.board_section(
            STEPS,
            language::text(cx, "session.todo.board_activity"),
            total.to_string(),
            None,
            steps.into_iter().map(step_row).collect(),
            cx,
        ))
    }

    /// Each helper with its mark, what it works on, its model and step, and
    /// how long it has run; a click opens its activity.
    fn board_agents(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let helpers = self.helpers();
        if helpers.is_empty() {
            return None;
        }
        let all = self.todo.panel_all;
        let now = now_ms();
        let tip = language::text(cx, "session.todo.show_activity");
        let mut rows: Vec<AnyElement> = helpers
            .iter()
            .take(if all { helpers.len() } else { ROWS })
            .map(|helper| self.board_agent_row(helper, now, tip.clone(), cx))
            .collect();
        let hidden = helpers.len().saturating_sub(ROWS);
        if hidden > 0 {
            rows.push(self.panel_more(hidden, all, cx));
        }
        Some(self.board_section(
            AGENTS,
            language::text(cx, "session.todo.panel_agents"),
            helpers.len().to_string(),
            None,
            rows,
            cx,
        ))
    }

    fn board_agent_row(
        &self,
        helper: &Helper<'_>,
        now: u64,
        tip: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = helper.id().to_string();
        let name = helper
            .label()
            .filter(|label| !label.trim().is_empty())
            .map_or_else(
                || helper.agent().to_string(),
                |label| gentle_core::text::first_line(label, 60),
            );
        // The model without its provider, then the step it is on.
        let model = helper
            .model_effort()
            .map(|model| model.rsplit('/').next().unwrap_or(&model).to_string());
        // A finished helper's step is only how it ended ("completed"): its
        // mark and time already say that.
        let step = helper.last_step().filter(|_| helper.is_active());
        let detail = [model, step]
            .into_iter()
            .flatten()
            .filter(|part| !part.trim().is_empty() && *part != name)
            .collect::<Vec<_>>()
            .join(" · ");
        let status = helper.status().to_string();
        let active = helper.is_active();
        let elapsed = helper.elapsed_ms(now).map(ui::format_duration);
        h_flex()
            .id(SharedString::from(format!("todo-board-agent-{id}")))
            .debug_selector(|| "todo-board-agent".into())
            .py_1()
            .gap_2()
            .items_center()
            .min_w_0()
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(crate::features::session::SessionEvent::OpenAgentActivity(
                        id.clone(),
                    ));
                }),
            )
            .child(avatar(&status, helper.model(), 22.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(if active { ui::fg() } else { ui::muted() })
                                    .child(name),
                            )
                            .children(elapsed.map(|elapsed| {
                                figure(elapsed, if active { ui::muted() } else { ui::faint() })
                            })),
                    )
                    .when(!detail.is_empty(), |d| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px16(11.))
                                .text_color(ui::faint())
                                .child(detail),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Each job: what runs and for how long, Open (its output in Jobs) and,
    /// while it runs, Stop; the actions stay quiet until hovered.
    fn board_jobs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.jobs_visible() {
            return None;
        }
        let all = self.todo.panel_all;
        let rows = self.job_rows(cx);
        let can_stop = self.desktop.cancel_job_supported();
        let now = now_ms();
        let open = language::text(cx, "session.todo.board_open");
        let stop = language::text(cx, "session.agents.stop");
        let mut items: Vec<AnyElement> = rows
            .iter()
            .take(if all { rows.len() } else { ROWS })
            .map(|row| {
                let id = row.id().to_string();
                let marker = if row.is_running() {
                    ui::ring_spinner(ui::petal(), px16(11.)).into_any_element()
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
                let open_id = id.clone();
                let stop_id = id.clone();
                let action = |key: String, label: String| {
                    ActionButton::new(SharedString::from(key))
                        .ghost()
                        .xsmall()
                        .label(label)
                        .text_color(ui::faint())
                };
                h_flex()
                    .debug_selector(|| "todo-board-job".into())
                    .h(px16(ROW))
                    .gap_2()
                    .items_center()
                    .min_w_0()
                    .child(marker_box(marker))
                    .child(
                        div()
                            .flex_shrink(1.)
                            .min_w_0()
                            .truncate()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(11.5))
                            .text_color(if row.is_running() {
                                ui::fg()
                            } else {
                                ui::muted()
                            })
                            .child(row.label().to_string()),
                    )
                    .children(row.elapsed(now).map(|e| figure(e, ui::faint())))
                    .child(div().flex_1())
                    .child(
                        action(format!("todo-board-job-open-{id}"), open.clone()).on_click(
                            cx.listener(move |this, _, _, cx| this.open_job(&open_id, cx)),
                        ),
                    )
                    .when(row.is_running() && can_stop, |d| {
                        d.child(
                            action(format!("todo-board-job-stop-{id}"), stop.clone()).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.cancel_running_job(stop_id.clone(), cx)
                                }),
                            ),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        let hidden = rows.len().saturating_sub(ROWS);
        if hidden > 0 {
            items.push(self.panel_more(hidden, all, cx));
        }
        Some(self.board_section(
            JOBS,
            language::text(cx, "session.todo.board_background"),
            rows.len().to_string(),
            None,
            items,
            cx,
        ))
    }

    /// How many files the working tree changed and by how much, as one
    /// quiet line; a click opens the review.
    fn board_files(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let files = &self.git.snapshot()?.files;
        if files.is_empty() {
            return None;
        }
        let added: u64 = files.iter().filter_map(|f| f.added).sum();
        let removed: u64 = files.iter().filter_map(|f| f.removed).sum();
        let changed = language::text(cx, "session.todo.board_changed");
        let unit = language::text(
            cx,
            if files.len() == 1 {
                "session.activity.files.one"
            } else {
                "session.activity.files.other"
            },
        );
        let tip = format!(
            "{} {} {unit}",
            language::text(cx, "session.activity.review_changes.prefix"),
            files.len()
        );
        Some(
            h_flex()
                .id("todo-board-files")
                .debug_selector(|| "todo-board-files".into())
                .role(Role::Button)
                .aria_label(tip.clone())
                .group("todo-board-files")
                .h(px16(20.))
                .gap_1p5()
                .items_center()
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.emit(crate::features::session::SessionEvent::OpenScreen(
                        gentle_core::commands::Screen::Changes,
                    ))
                }))
                .child(ui::section_label(language::text(
                    cx,
                    "session.todo.board_files",
                )))
                .child(figure(format!("{} {changed}", files.len()), ui::faint()))
                .child(figure(format!("+{added}"), ui::success()))
                .child(figure(format!("−{removed}"), ui::danger()))
                .child(div().flex_1())
                .child(
                    div()
                        .text_color(ui::faint())
                        .group_hover("todo-board-files", |s| s.text_color(ui::muted()))
                        .child(Icon::new(IconName::ChevronRight).xsmall()),
                )
                .test_support()
                .into_any_element(),
        )
    }
}
