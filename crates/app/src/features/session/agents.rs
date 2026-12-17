//! The Agents panel: Gentle Agents subagents for this session, Tern-style.

use crate::shared::button::ActionButton;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::App;
use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::{Icon, Selectable as _, Sizable as _, Size, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use pi_rpc::desktop_rpc::{DesktopAgent, DesktopJob, JobExitCode};

use super::SessionView;
use super::state::desktop;
use super::state::desktop::output::{Failure, JobWatch, ThreadWatch};
use super::view::{
    DiagramEnv, ensure_markdown_block, shown_markdown, sync_markdown_block, thought_text,
};
use crate::shared::language;
use crate::shared::ui;
use crate::shared::ui::ScrollArea as _;
use gentle_core::activity::{
    AgentTally, AgentTask, Progress, ProjectedProgress, Thread, ThreadItem, format_cost,
    helper_progress, is_active_status,
};
use gentle_core::gentle_state::{Job, JobOutcome, JobTally};
use gentle_core::header_layout::label_width;
use gentle_core::transcript::format_tokens;

/// How often the job output on screen is read again while the job runs.
const JOB_OUTPUT_POLL: Duration = Duration::from_secs(1);

/// The agents table's fixed columns after the name: header key and width (px
/// at 100 %), sized for their values; rows and header share them.
const AGENT_COLUMNS: [(&str, f32); 4] = [
    ("session.agents.column.status", 72.),
    ("session.agents.column.time", 56.),
    ("session.agents.column.turns", 40.),
    ("session.agents.column.tools", 40.),
];

/// How close to a helper thread's end still counts as at the end, for the
/// auto-follow: the same read as the transcript's.
const THREAD_FOLLOW_TOLERANCE: Pixels = px(48.);

/// The auto-follow of one helper thread surface's scroll: its handle (the
/// area tracks it, so deciding can read and pin the scroll) and the
/// [`gentle_core::activity::ThreadFollow`] state each render decides with.
/// The Agents window and the docked panel each keep their own, for the one
/// thread each of them can show.
#[derive(Default)]
pub(crate) struct Follow {
    pub(crate) scroll: ScrollHandle,
    state: Cell<gentle_core::activity::ThreadFollow>,
}

impl Follow {
    /// One render of the thread's surface: pin the scroll to the thread's
    /// end while the view sits there, so new output keeps the view at the
    /// end however long the helper runs; scrolled up, the view holds where
    /// the user left it, and the end follows again once they return to it.
    /// The reading is of the last draw: the pin lands at this render's, so
    /// it reaches the end of the output this render shows.
    pub(crate) fn follow(&self) {
        let at_bottom = {
            let scroll = &self.scroll;
            -scroll.offset().y + THREAD_FOLLOW_TOLERANCE >= scroll.max_offset().y
        };
        let (pin, state) = self.state.get().frame(at_bottom);
        self.state.set(state);
        if pin {
            self.scroll.scroll_to_bottom();
        }
    }

    /// Another thread shows, or the surface shows none: follow the next
    /// thread from its end again, however the last one was left scrolled.
    pub(crate) fn reset(&self) {
        self.state.set(Default::default());
    }
}

/// The block index the Activity thread's answers take in the session's
/// Markdown caches (segment plans, open code cards), whose keys are the
/// transcript's `(item, block)` otherwise: no transcript block reaches it.
const THREAD_BLOCK: usize = usize::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentsTab {
    #[default]
    Agents,
    Activity,
    Jobs,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentsFilter {
    #[default]
    All,
    Active,
    Finished,
}

impl AgentsFilter {
    fn next(self) -> Self {
        match self {
            Self::All => Self::Active,
            Self::Active => Self::Finished,
            Self::Finished => Self::All,
        }
    }
    fn label(self, cx: &App) -> String {
        language::text(
            cx,
            match self {
                Self::All => "session.agents.filter.all",
                Self::Active => "session.agents.filter.active",
                Self::Finished => "session.agents.filter.finished",
            },
        )
    }
    fn keeps(self, helper: &Helper) -> bool {
        match self {
            Self::All => true,
            Self::Active => helper.is_active(),
            Self::Finished => !helper.is_active(),
        }
    }
}

/// One helper shown in the panel: the structured channel projection when the
/// peer offers it, or the legacy `gentle-agents` widget entry otherwise. The
/// structured entry is the truth for identity, status, model, usage and
/// cancel, and from Gentle Shell 5.0.0 for in-run progress too (turns, tool
/// calls, the tool running now). The widget's entry for the same task, when
/// it has one, adds time, label and thread, and the live step and counts
/// only for an older Shell whose projection carries none.
#[derive(Clone, Copy)]
pub(super) enum Helper<'a> {
    Structured(&'a DesktopAgent, Option<&'a AgentTask>),
    Legacy(&'a AgentTask),
}

impl<'a> Helper<'a> {
    pub(super) fn id(&self) -> &str {
        match self {
            Self::Structured(agent, _) => &agent.id,
            Self::Legacy(task) => &task.summary.id,
        }
    }

    pub(super) fn agent(&self) -> &str {
        match self {
            Self::Structured(agent, _) => &agent.agent,
            Self::Legacy(task) => &task.summary.agent,
        }
    }

    pub(super) fn status(&self) -> &str {
        match self {
            Self::Structured(agent, _) => &agent.status,
            Self::Legacy(task) => &task.summary.status,
        }
    }

    pub(super) fn is_active(&self) -> bool {
        match self {
            Self::Structured(agent, _) => is_active_status(&agent.status),
            Self::Legacy(task) => task.summary.is_active(),
        }
    }

    /// The widget's entry for this helper, whichever source leads.
    fn live(&self) -> Option<&'a AgentTask> {
        match *self {
            Self::Structured(_, live) => live,
            Self::Legacy(task) => Some(task),
        }
    }

    pub(super) fn label(&self) -> Option<&str> {
        self.live()?.summary.label.as_deref()
    }

    /// What it spent, where the structured channel carries it.
    pub(super) fn cost(&self) -> Option<f64> {
        match self {
            Self::Structured(agent, _) => Some(agent.usage.cost),
            Self::Legacy(_) => None,
        }
    }

    /// Its model and effort (`model · effort`), from the structured channel.
    pub(super) fn model_effort(&self) -> Option<String> {
        match self {
            Self::Structured(agent, _) => gentle_core::activity::model_effort(
                agent.model.as_deref(),
                agent.thinking.as_deref(),
            ),
            Self::Legacy(_) => None,
        }
    }

    /// Tokens, cost and run time, as one line (`34k · $0.2700 · 25.0s`).
    pub(super) fn figures(&self, now: u64) -> String {
        let tokens = match self {
            Self::Structured(agent, _) => Some(agent.usage.total),
            Self::Legacy(_) => None,
        };
        let elapsed = self.elapsed_ms(now).map(ui::format_duration);
        gentle_core::activity::agent_figures(tokens, self.cost(), elapsed.as_deref())
    }

    /// The model Gentle Shell routed this helper to; the legacy widget does
    /// not carry one.
    pub(super) fn model(&self) -> Option<&str> {
        match self {
            Self::Structured(agent, _) => agent.model.as_deref(),
            Self::Legacy(_) => None,
        }
    }

    /// Turns, tool calls and the step, from one source
    /// ([`gentle_core::activity::helper_progress`]).
    fn progress(&self) -> Progress {
        match self {
            Self::Structured(agent, live) => helper_progress(
                ProjectedProgress {
                    active: self.is_active(),
                    step: agent.last_step.as_str(),
                    turns: agent.turns,
                    tool_calls: agent.tool_calls,
                    active_tool: agent.active_tool.as_deref(),
                },
                live.map(|task| &task.summary),
            ),
            Self::Legacy(task) => Progress {
                turns: Some(task.summary.turns),
                tool_calls: Some(task.summary.tool_calls),
                step: task.summary.last_step.clone(),
            },
        }
    }

    pub(super) fn last_step(&self) -> Option<String> {
        self.progress().step
    }

    pub(super) fn elapsed_ms(&self, now: u64) -> Option<u64> {
        self.live()?.summary.elapsed_ms(now)
    }

    fn turns(&self) -> Option<u64> {
        self.progress().turns
    }

    fn tool_calls(&self) -> Option<u64> {
        self.progress().tool_calls
    }
}

/// Token breakdown lines for one typed subagent, with an honest "unavailable"
/// marker where a breakdown field is not recorded (an in-flight task, or a
/// restored run that never recorded one). Its labels are the interface's text,
/// so it takes the app; model and cost are shown separately by the detail pane.
pub fn agent_usage_lines(agent: &DesktopAgent, cx: &App) -> Vec<(String, String)> {
    let usage = &agent.usage;
    let unavailable = language::text(cx, "session.agents.unavailable");
    let token = |value: Option<u64>| value.map_or_else(|| unavailable.clone(), format_tokens);
    vec![
        (
            language::text(cx, "session.agents.usage.tokens"),
            format_tokens(usage.total),
        ),
        (
            language::text(cx, "session.usage.input"),
            token(usage.input),
        ),
        (
            language::text(cx, "session.usage.output"),
            token(usage.output),
        ),
        (
            language::text(cx, "session.usage.cache_read"),
            token(usage.cache),
        ),
        (
            language::text(cx, "session.agents.usage.reasoning"),
            token(usage.reasoning),
        ),
    ]
}

/// The word for `count` of something, as the interface says it: the singular
/// key for one, the plural key otherwise.
fn plural(cx: &App, count: u64, one: &'static str, other: &'static str) -> String {
    language::text(cx, if count == 1 { one } else { other })
}

/// A count (turns, tools) neither source carries for this helper.
fn count(value: Option<u64>) -> String {
    value.map_or_else(|| "–".into(), |value| value.to_string())
}

/// Panel state kept on the session.
#[derive(Default)]
pub struct AgentsPanel {
    pub open: bool,
    pub tab: AgentsTab,
    pub filter: AgentsFilter,
    pub selected: Option<String>,
    pub expanded_tools: std::collections::HashSet<(String, usize)>,
    /// The Markdown of the thread on screen (drawn from `&self`).
    pub(super) thread_markdown: RefCell<ThreadMarkdown>,
    /// The thread's auto-follow scroll (drawn from `&self`).
    pub(crate) follow: Follow,
}

/// The rendered Markdown of the thread the Activity tab shows: one state
/// per text item, kept while the thread updates live and released when
/// another thread shows or the tab closes.
#[derive(Default)]
pub(super) struct ThreadMarkdown {
    /// The helper whose thread this is.
    pub(super) id: String,
    /// Keyed `(item, 0)`, the item counted from the thread's start
    /// (`dropped` + its index in the window), so it keeps its state as
    /// older items leave the window.
    pub(super) blocks: HashMap<(usize, usize), (Entity<TextViewState>, usize, usize)>,
}

/// The docked Agents panel (`features::agents_dock`) on the session it
/// shows: `open` while it shows this session's helpers, `activity` the
/// helper whose activity it shows instead of the list.
#[derive(Default)]
pub struct AgentsDockState {
    pub open: bool,
    pub activity: Option<String>,
    /// The thread's auto-follow scroll (drawn from `&self`).
    pub(crate) follow: Follow,
}

pub fn status_color(status: &str) -> Hsla {
    match status {
        "running" => ui::warning(),
        "waiting" | "queued" => ui::accent(),
        "done" | "finished" | "completed" | "succeeded" => ui::success(),
        "failed" | "error" | "aborted" | "cancelled" | "stopped" => ui::danger(),
        _ => ui::muted(),
    }
}

fn duration(ms: Option<u64>) -> String {
    ms.map(ui::format_duration).unwrap_or_else(|| "–".into())
}

/// The job output on screen and the poll that keeps it current.
pub struct JobOutputView {
    /// When a job's output well last drew: the poll stops once it has not
    /// drawn for a few ticks (the card closed, the tab is hidden).
    seen: Rc<Cell<Option<Instant>>>,
    _poll: Task<()>,
}

impl Default for JobOutputView {
    fn default() -> Self {
        Self {
            seen: Rc::default(),
            _poll: Task::ready(()),
        }
    }
}

/// What a job row shows of the job's output.
#[derive(Clone)]
pub(super) enum JobTail {
    /// This Shell cannot read job output (4.8.0): the row stays as it was.
    Unavailable,
    /// It can; the row folds open on click.
    Folded,
    /// The output well is open.
    Open {
        /// The last tail and whether earlier output was cut.
        output: Option<(String, bool)>,
        failure: Option<Failure>,
        /// When the well last drew, for the poll.
        seen: Rc<Cell<Option<Instant>>>,
    },
}

/// One background job as the Jobs chip's card and the Jobs tab list it, from
/// the structured channel (`list_jobs` / `jobs_update`) or, on a Shell
/// without it, the legacy `details.gentleJobs` records.
pub(super) struct JobRow {
    id: String,
    label: String,
    state: String,
    outcome: JobOutcome,
    exit_code: Option<i64>,
    /// Wall-clock milliseconds; the legacy records carry none.
    started_at: Option<u64>,
    ended_at: Option<u64>,
}

impl JobRow {
    pub(super) fn is_running(&self) -> bool {
        self.outcome == JobOutcome::Running
    }

    pub(super) fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn label(&self) -> &str {
        &self.label
    }

    pub(super) fn outcome(&self) -> JobOutcome {
        self.outcome
    }

    /// `running`, `done` or `failed · exit 2`.
    pub(super) fn status(&self) -> String {
        gentle_core::gentle_state::job_status(self.outcome, self.exit_code)
    }

    /// How long it has run (`12.0s`, `3m4s`), where its start is known.
    pub(super) fn elapsed(&self, now: u64) -> Option<String> {
        gentle_core::gentle_state::job_elapsed_ms(self.started_at, self.ended_at, now)
            .map(ui::format_duration)
    }

    /// Its state: `exit 0`, `no exit code`, or the word the peer sends.
    pub(super) fn state(&self) -> &str {
        &self.state
    }

    pub(super) fn failed(&self) -> bool {
        self.outcome == JobOutcome::Failed
    }

    fn from_legacy(job: &Job) -> Self {
        Self {
            id: job.id.clone(),
            label: job.display_label(),
            state: job.state_text(),
            outcome: job.outcome(),
            exit_code: job.exit_code,
            started_at: None,
            ended_at: None,
        }
    }

    /// Whether the job runs, finished or failed. The tally reads it alone, so
    /// counting jobs never builds the words a row shows.
    fn desktop_outcome(job: &DesktopJob) -> JobOutcome {
        if desktop::output::is_running(job) {
            JobOutcome::Running
        } else if matches!(job.exit_code, Some(JobExitCode::Code(0))) && job.status != "failed" {
            JobOutcome::Succeeded
        } else {
            JobOutcome::Failed
        }
    }

    /// The words come from the catalog: a row is built where the reader is
    /// (`SessionView::job_rows`), for the tabs that have one.
    fn from_desktop(job: &DesktopJob, cx: &App) -> Self {
        let outcome = Self::desktop_outcome(job);
        let label = if job.label.is_empty() {
            let job_word = language::text(cx, "session.agents.job.prefix");
            format!("{job_word} {}", job.id)
        } else {
            job.label.clone()
        };
        Self {
            id: job.id.clone(),
            label,
            state: match &job.exit_code {
                Some(JobExitCode::Code(code)) => {
                    let exit = language::text(cx, "session.cards.exit_code");
                    format!("{exit} {code}")
                }
                Some(JobExitCode::Null) => language::text(cx, "session.agents.job.no_exit_code"),
                None => job.status.clone(),
            },
            outcome,
            exit_code: match job.exit_code {
                Some(JobExitCode::Code(code)) => Some(i64::from(code)),
                _ => None,
            },
            started_at: Some(job.started_at),
            ended_at: job.ended_at,
        }
    }
}

impl SessionView {
    /// This tab's numbers for the resource diagnostics.
    pub fn resources(&self) -> crate::features::diagnostics::TabResources {
        let helpers = self.helpers();
        let jobs = self.job_tally();
        let process = self.process();
        crate::features::diagnostics::TabResources {
            backend: process.as_ref().map(|p| {
                let (records, bytes) = p.traffic();
                (p.pid(), records, bytes)
            }),
            agents: helpers.len(),
            agents_running: helpers.iter().filter(|h| h.is_active()).count(),
            jobs: jobs.total,
            jobs_running: jobs.running,
            items: self.transcript.items.len(),
            startup: self
                .backend
                .startup
                .sample(process.and_then(|p| p.first_record())),
        }
    }

    /// Every background job, newest first: the structured list once the
    /// channel seeded it, the legacy records (already newest first, with no
    /// start time) otherwise.
    pub(super) fn job_rows(&self, cx: &App) -> Vec<JobRow> {
        let mut rows: Vec<JobRow> = if self.desktop.jobs_ready() {
            self.desktop
                .jobs()
                .iter()
                .map(|job| JobRow::from_desktop(job, cx))
                .collect()
        } else {
            self.activity.jobs.iter().map(JobRow::from_legacy).collect()
        };
        gentle_core::gentle_state::newest_first(&mut rows, |row| row.started_at);
        rows
    }

    /// Open the Agents window on its Jobs tab with job `id`'s output open
    /// (where Gentle Shell can read it).
    pub(super) fn show_job(&mut self, id: &str, cx: &mut Context<Self>) {
        self.agents_panel.tab = AgentsTab::Jobs;
        self.open_agents(None, cx);
        if !self.desktop.output().job().is_some_and(|job| job.id == id) {
            self.toggle_job_output(id, cx);
        }
    }

    /// How many jobs run, of how many: the composer's Jobs chip. Counting
    /// reads the outcomes alone, so it needs no words and no reader.
    pub(super) fn job_tally(&self) -> JobTally {
        if self.desktop.jobs_ready() {
            JobTally::of(self.desktop.jobs().iter().map(JobRow::desktop_outcome))
        } else {
            JobTally::of(self.activity.jobs.iter().map(Job::outcome))
        }
    }

    /// What job `id`'s row shows of its output.
    pub(super) fn job_tail(&self, id: &str) -> JobTail {
        let output = self.desktop.output();
        if !output.job_supported() || !self.desktop.jobs_ready() {
            return JobTail::Unavailable;
        }
        match output.job().filter(|job| job.id == id) {
            Some(JobWatch {
                output, failure, ..
            }) => JobTail::Open {
                output: output
                    .as_ref()
                    .map(|read| (read.output.clone(), read.truncated)),
                failure: *failure,
                seen: self.job_output.seen.clone(),
            },
            None => JobTail::Folded,
        }
    }

    /// Open job `id`'s output (closing another's), or close it when open.
    /// While it shows and the job runs, it is read again every
    /// [`JOB_OUTPUT_POLL`].
    pub(super) fn toggle_job_output(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.desktop.output().job().is_some_and(|job| job.id == id) {
            self.stop_job_output(cx);
            return;
        }
        self.desktop.output_mut().watch_job(id);
        if self.desktop.output().job().is_none() {
            return;
        }
        self.job_output.seen.set(Some(Instant::now()));
        self.sync_output(cx);
        self.job_output._poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(JOB_OUTPUT_POLL).await;
                crate::shared::diagnostics::tick();
                let keep = this
                    .update(cx, |this, cx| {
                        let shown = this
                            .job_output
                            .seen
                            .get()
                            .is_some_and(|at| at.elapsed() < JOB_OUTPUT_POLL * 3);
                        if !shown {
                            this.desktop.output_mut().unwatch_job();
                            return false;
                        }
                        let running = this.desktop.output_mut().tick_job();
                        this.sync_output(cx);
                        // Draw again, so a well still on screen says so.
                        cx.notify();
                        running
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        });
        cx.notify();
    }

    /// Open the Agents window's Jobs tab on job `id`, its output unfolded
    /// where the peer offers it.
    pub(super) fn open_job(&mut self, id: &str, cx: &mut Context<Self>) {
        self.agents_panel.tab = AgentsTab::Jobs;
        self.open_agents(None, cx);
        if self.desktop.output().job().is_none_or(|job| job.id != id) {
            self.toggle_job_output(id, cx);
        }
    }

    /// Close the job output on screen and stop its poll.
    pub(super) fn stop_job_output(&mut self, cx: &mut Context<Self>) {
        if self.desktop.output().job().is_some() {
            self.desktop.output_mut().unwatch_job();
            cx.notify();
        }
        self.job_output._poll = Task::ready(());
    }

    /// Read the thread of the helper whose activity is on screen when the
    /// `gentle-agents` widget has none for it (the widget wins when it has
    /// one), and stop reading it otherwise.
    pub(super) fn sync_subagent_thread(&mut self, cx: &mut Context<Self>) {
        let shown = self.shown_thread_helper();
        let shown_id = shown
            .map(|helper| helper.id().to_string())
            .unwrap_or_default();
        let wanted = shown.and_then(|helper| match helper {
            Helper::Structured(agent, None) => Some(agent.id.clone()),
            _ => None,
        });
        // Another thread shows, or none: the last one's Markdown goes.
        if self.agents_panel.thread_markdown.get_mut().id != shown_id {
            self.reset_thread_markdown("");
            self.expanded_code
                .retain(|&(_, block, _)| block != THREAD_BLOCK);
            // A new thread shows, or back to a list: follow whatever
            // appears from its end again, however the last one was read.
            self.agents_dock.follow.reset();
            self.agents_panel.follow.reset();
        }
        match wanted {
            Some(id) => self.desktop.output_mut().watch_thread(&id),
            None => self.desktop.output_mut().unwatch_thread(),
        }
        self.sync_output(cx);
    }

    /// Hand the generative UI's live panels the data they show: jobs,
    /// subagents (also kanban cards with an `agentId`) and the todo list,
    /// built only while a panel shows them (the panel ignores repeats).
    pub(super) fn sync_genui_live(&mut self, cx: &mut Context<Self>) {
        use crate::features::genui::todo_records;
        use gentle_core::genui::live::Source;
        use serde_json::json;

        if self.genui.wants(Source::Jobs, cx) {
            // The job whose output is on screen also carries its tail.
            let watched = self.desktop.output().job().and_then(|job| {
                job.output
                    .as_ref()
                    .map(|read| (job.id.clone(), read.output.clone()))
            });
            let jobs = self
                .job_rows(cx)
                .iter()
                .map(|row| {
                    let status = row.outcome.word();
                    let mut job = json!({"id": row.id, "label": row.label, "status": status, "state": row.state});
                    if let Some((_, output)) = watched.as_ref().filter(|(id, _)| *id == row.id) {
                        job["output"] = output.clone().into();
                    }
                    job
                })
                .collect();
            self.genui
                .feed(Source::Jobs, serde_json::Value::Array(jobs), cx);
        }
        if self.genui.wants(Source::Subagents, cx) {
            let agents = self
                .helpers()
                .iter()
                .map(|helper| {
                    let (model, cost, tokens) = match helper {
                        Helper::Structured(agent, _) => (
                            agent.model.clone(),
                            Some(agent.usage.cost),
                            Some(agent.usage.total),
                        ),
                        Helper::Legacy(_) => (None, None, None),
                    };
                    json!({
                        "id": helper.id(),
                        "agent": helper.agent(),
                        "label": helper.label(),
                        "status": helper.status(),
                        "step": helper.last_step(),
                        "active": helper.is_active(),
                        "model": model,
                        "cost": cost,
                        "tokens": tokens,
                    })
                })
                .collect();
            self.genui
                .feed(Source::Subagents, serde_json::Value::Array(agents), cx);
        }
        if self.genui.wants(Source::Todo, cx) {
            let todo = todo_records(&self.todo.tasks);
            self.genui.feed(Source::Todo, todo, cx);
        }
    }
}

/// One background job: status marker, label, exit code and, while it runs
/// and the peer offers `cancel_job`, a cancel button. When the peer offers
/// `get_job_output`, a click folds its output open below.
pub(super) fn job_row(
    row: &JobRow,
    cancel: bool,
    tail: JobTail,
    view: &WeakEntity<SessionView>,
    cx: &App,
) -> AnyElement {
    // The running marker is an icon, not a text glyph: `⧗` is missing from
    // the fonts of minimal Linux installs (WSLg) and drew as an empty box.
    let marker = match row.outcome {
        JobOutcome::Running => ui::spinner(Size::XSmall, ui::accent()).into_any_element(),
        JobOutcome::Succeeded => div()
            .text_color(ui::success())
            .child("✓")
            .into_any_element(),
        JobOutcome::Failed => div().text_color(ui::danger()).child("✗").into_any_element(),
    };
    let row_id = row.id.clone();
    let summary = h_flex()
        .id(SharedString::from(format!("job-{}", row.id)))
        .debug_selector(move || format!("job-row-{row_id}"))
        .flex_1()
        .min_w_0()
        .gap_2()
        .child(div().flex_none().child(marker))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(ui::mono())
                .text_size(ui::code_rems(16.))
                .text_color(ui::fg())
                .child(row.label.clone()),
        )
        .child(
            div()
                .flex_none()
                .text_color(ui::faint())
                .child(row.state.clone()),
        );
    let job_label = row.label.clone();
    let summary = match &tail {
        JobTail::Unavailable => summary.into_any_element(),
        JobTail::Folded | JobTail::Open { .. } => {
            let open = matches!(tail, JobTail::Open { .. });
            let (id, view) = (row.id.clone(), view.clone());
            summary
                .role(Role::Button)
                .aria_label(job_label)
                .aria_expanded(open)
                .cursor_pointer()
                .child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .xsmall()
                    .text_color(ui::faint()),
                )
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.toggle_job_output(&id, cx));
                })
                .test_support()
                .into_any_element()
        }
    };
    let line = h_flex()
        .gap_2()
        .text_size(rems(12. / 16.))
        .child(summary)
        .when(cancel && row.is_running(), |d| {
            let (id, view) = (row.id.clone(), view.clone());
            d.child(
                ActionButton::new(SharedString::from(format!("job-cancel-{id}")))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::OctagonX))
                    .tooltip(language::text(cx, "session.agents.job.cancel"))
                    .on_click(move |_, _, cx| {
                        // Not a click on the row it sits in.
                        cx.stop_propagation();
                        let _ = view.update(cx, |this, cx| this.cancel_running_job(id.clone(), cx));
                    }),
            )
        });
    match tail {
        JobTail::Open {
            output,
            failure,
            seen,
        } => {
            seen.set(Some(Instant::now()));
            v_flex()
                .gap_1()
                .child(line)
                .child(job_output_well(output, failure, cx))
                .into_any_element()
        }
        JobTail::Unavailable | JobTail::Folded => line.into_any_element(),
    }
}

/// A job's output tail: plain text (Gentle Shell strips terminal control
/// sequences), oldest line first, with a marker when earlier output was cut.
fn job_output_well(
    output: Option<(String, bool)>,
    failure: Option<Failure>,
    cx: &App,
) -> AnyElement {
    let well = v_flex()
        .debug_selector(|| "job-output".into())
        .ml(rems(18. / 16.))
        .px_2()
        .py_1p5()
        .rounded_md()
        .bg(ui::well())
        .border_1()
        .border_color(ui::border())
        .overflow_hidden()
        .font_family(ui::mono())
        .text_size(ui::code_rems(12.))
        .text_color(ui::muted());
    let note = |text: String| div().text_color(ui::faint()).child(text);
    match (output, failure) {
        (_, Some(failure)) => well.child(note(language::text(
            cx,
            match failure {
                Failure::Gone => "session.agents.job_output.gone",
                Failure::Unavailable => "session.agents.job_output.unavailable",
                Failure::Failed => "session.agents.job_output.failed",
            },
        ))),
        (None, None) => well.child(note(language::text(
            cx,
            "session.agents.job_output.reading",
        ))),
        (Some((text, _)), None) if text.trim().is_empty() => {
            well.child(note(language::text(cx, "session.agents.job_output.empty")))
        }
        (Some((text, truncated)), None) => well
            .when(truncated, |d| {
                d.child(note(language::text(
                    cx,
                    "session.agents.job_output.earlier_not_shown",
                )))
            })
            .children(
                text.lines()
                    .map(|line| div().whitespace_nowrap().child(line.to_string())),
            ),
    }
    .into_any_element()
}

/// What a tab shows while it has nothing to list.
pub(super) fn empty_state(icon: IconName, text: impl Into<SharedString>) -> AnyElement {
    let text: SharedString = text.into();
    v_flex()
        .pt_10()
        .items_center()
        .gap_2()
        .child(Icon::new(icon).text_color(ui::faint()))
        .child(
            div()
                .max_w(rems(360. / 16.))
                .text_sm()
                .text_center()
                .text_color(ui::muted())
                .child(text),
        )
        .into_any_element()
}

/// Wall-clock milliseconds, the unit of the activity document's timestamps.
pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl SessionView {
    pub(super) fn open_agents(&mut self, select: Option<String>, cx: &mut Context<Self>) {
        self.agents_panel.open = true;
        if select.is_some() {
            self.agents_panel.selected = select;
        }
        self.run_agents_ticker(cx);
        self.sync_subagent_thread(cx);
        cx.emit(super::SessionEvent::AgentsPanelChanged);
        cx.notify();
    }

    /// Whether the Agents window or the docked panel shows this session.
    fn agents_shown(&self) -> bool {
        self.agents_panel.open || self.agents_dock.open
    }

    /// Tick running times once a second while the Agents window or the
    /// docked panel shows this session.
    fn run_agents_ticker(&mut self, cx: &mut Context<Self>) {
        self._agents_ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                crate::shared::diagnostics::tick();
                let keep = this
                    .update(cx, |this, cx| {
                        let open = this.agents_shown();
                        if open
                            && this
                                .activity
                                .agents
                                .as_ref()
                                .is_some_and(|a| a.tasks.iter().any(|t| t.summary.is_active()))
                        {
                            cx.notify();
                        }
                        // The selection or the widget may have moved: read
                        // the thread the activity on screen now needs, if any.
                        if open {
                            this.sync_subagent_thread(cx);
                        }
                        open
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        });
    }

    pub(super) fn close_agents(&mut self, cx: &mut Context<Self>) {
        self.agents_panel.open = false;
        if !self.agents_dock.open {
            self._agents_ticker = Task::ready(());
        }
        self.sync_subagent_thread(cx);
        self.stop_job_output(cx);
        cx.emit(super::SessionEvent::AgentsPanelChanged);
        cx.notify();
    }

    /// The helpers to show: structured first once the channel seeded them, the
    /// legacy `gentle-agents` widget otherwise.
    pub(super) fn helpers(&self) -> Vec<Helper<'_>> {
        if self.desktop.subagents_ready() {
            let live = |id: &str| {
                self.activity
                    .agents
                    .iter()
                    .flat_map(|activity| activity.tasks.iter())
                    .find(|task| task.summary.id == id)
            };
            self.desktop
                .subagents()
                .iter()
                .map(|agent| Helper::Structured(agent, live(&agent.id)))
                .collect()
        } else {
            self.activity
                .agents
                .iter()
                .flat_map(|activity| activity.tasks.iter())
                .map(Helper::Legacy)
                .collect()
        }
    }

    /// The helper a `subagent_run` call for `agent` started, by its prompt
    /// in the activity widget; else the last helper for that agent.
    pub(super) fn helper_for_run(&self, agent: &str, prompt: Option<&str>) -> Option<String> {
        let helpers = self.helpers();
        self.activity
            .agents
            .as_ref()
            .and_then(|a| gentle_core::activity::task_for_run(&a.tasks, agent, prompt))
            .filter(|id| helpers.iter().any(|helper| helper.id() == *id))
            .or_else(|| {
                helpers
                    .iter()
                    .rev()
                    .find(|helper| helper.agent() == agent)
                    .map(|helper| helper.id())
            })
            .map(str::to_string)
    }

    pub(super) fn selected_helper(&self) -> Option<Helper<'_>> {
        let helpers = self.helpers();
        let id = self.agents_panel.selected.as_deref();
        helpers
            .iter()
            .copied()
            .find(|helper| Some(helper.id()) == id)
            .or_else(|| helpers.first().copied())
    }

    /// Whether the Agents window shows a helper's activity: it then owns
    /// the one thread on screen, and the docked panel shows none.
    pub(super) fn agents_window_on_activity(&self) -> bool {
        self.agents_panel.open && self.agents_panel.tab == AgentsTab::Activity
    }

    /// The helper whose activity the docked panel shows, while it still
    /// exists; the list otherwise.
    pub(super) fn dock_helper(&self) -> Option<Helper<'_>> {
        let id = self.agents_dock.activity.as_deref()?;
        self.helpers().into_iter().find(|helper| helper.id() == id)
    }

    /// The helper whose activity is on screen: the Agents window's on its
    /// Activity tab, else the docked panel's.
    fn shown_thread_helper(&self) -> Option<Helper<'_>> {
        if self.agents_window_on_activity() {
            self.selected_helper()
        } else if self.agents_dock.open {
            self.dock_helper()
        } else {
            None
        }
    }

    /// The docked Agents panel started or stopped showing this session.
    pub fn set_agents_dock(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.agents_dock.open == open {
            return;
        }
        self.agents_dock.open = open;
        if open {
            self.run_agents_ticker(cx);
        } else if !self.agents_panel.open {
            self._agents_ticker = Task::ready(());
        }
        self.sync_subagent_thread(cx);
        cx.notify();
    }

    /// Show helper `id`'s activity: in the docked Agents panel when it
    /// shows this session, else in the Agents window on its Activity tab.
    pub fn show_agent_activity(&mut self, id: String, cx: &mut Context<Self>) {
        if self.agents_dock.open {
            self.show_dock_activity(Some(id), cx);
        } else {
            self.agents_panel.tab = AgentsTab::Activity;
            self.open_agents(Some(id), cx);
        }
    }

    /// The docked panel shows helper `id`'s activity, or the list for none.
    pub(super) fn show_dock_activity(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.agents_dock.activity = id;
        self.sync_subagent_thread(cx);
        cx.notify();
    }

    /// The docked panel's header: how many helpers work, ended and spent.
    pub fn agents_tally(&self) -> AgentTally {
        AgentTally::of(
            self.helpers()
                .iter()
                .map(|helper| (helper.status(), helper.cost())),
        )
    }

    /// Stop one helper over `cancel_subagent`; the legacy prompt stays only for
    /// a peer that genuinely does not offer the method.
    pub(super) fn stop_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        let applied = self.desktop.cancel_subagent(id.to_string());
        match applied.report.as_ref() {
            Some(desktop::supervision::Report::Unsupported) => self.ask_to_stop_agent(id, cx),
            _ => self.apply_supervision(applied, cx),
        }
    }

    /// Gentle Shell has no host-side stop for helpers; ask the agent to cancel it.
    fn ask_to_stop_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        let agent = self
            .desktop
            .subagents()
            .iter()
            .find(|agent| agent.id == id)
            .map(|agent| agent.agent.clone())
            .or_else(|| {
                self.activity.agents.as_ref().and_then(|activity| {
                    activity
                        .tasks
                        .iter()
                        .find(|task| task.summary.id == id)
                        .map(|task| task.summary.agent.clone())
                })
            })
            .unwrap_or_default();
        let text = format!(
            "Stop the subagent task {id} ({agent}) now with subagent_cancel, then tell me what it had done."
        );
        self.send_prompt(text, cx);
    }

    /// Render the session-owned panel at the host's modal layer. Reading the
    /// owner here also makes its notifications invalidate the host render.
    pub(crate) fn agents_overlay(session: &Entity<Self>, cx: &mut App) -> Option<AnyElement> {
        if !session.read(cx).agents_panel_open() {
            return None;
        }
        session.update(cx, |session, cx| session.render_agents_panel(cx))
    }

    fn render_agents_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.agents_panel.open {
            return None;
        }
        let structured = self.desktop.subagents_ready();
        let helpers = self.helpers();
        let now = now_ms();
        let filter = self.agents_panel.filter;
        let visible: Vec<Helper> = helpers
            .iter()
            .copied()
            .filter(|h| filter.keeps(h))
            .collect();
        let selected = self.selected_helper();
        let selected_id = selected.map(|h| h.id().to_string());
        let tab = self.agents_panel.tab;
        let on_jobs = tab == AgentsTab::Jobs;
        let jobs = self.job_rows(cx);
        let (summary_line, running_now, count) = if on_jobs {
            let running = jobs.iter().filter(|j| j.is_running()).count() as u64;
            let finished = jobs.len() as u64 - running;
            (
                format!(
                    "{running} {} · {finished} {}",
                    plural(
                        cx,
                        running,
                        "session.agents.count.running.one",
                        "session.agents.count.running.other"
                    ),
                    plural(
                        cx,
                        finished,
                        "session.agents.count.finished.one",
                        "session.agents.count.finished.other"
                    ),
                ),
                running > 0,
                jobs.len(),
            )
        } else {
            let running = helpers.iter().filter(|h| h.status() == "running").count() as u64;
            let waiting = helpers.iter().filter(|h| h.status() == "waiting").count() as u64;
            let queued = helpers.iter().filter(|h| h.status() == "queued").count() as u64;
            let finished = helpers.iter().filter(|h| !h.is_active()).count() as u64;
            let mut bits = vec![
                format!(
                    "{running} {}",
                    plural(
                        cx,
                        running,
                        "session.agents.count.running.one",
                        "session.agents.count.running.other"
                    )
                ),
                format!(
                    "{waiting} {}",
                    plural(
                        cx,
                        waiting,
                        "session.agents.count.waiting.one",
                        "session.agents.count.waiting.other"
                    )
                ),
                format!(
                    "{queued} {}",
                    plural(
                        cx,
                        queued,
                        "session.agents.count.queued.one",
                        "session.agents.count.queued.other"
                    )
                ),
                format!(
                    "{finished} {}",
                    plural(
                        cx,
                        finished,
                        "session.agents.count.finished.one",
                        "session.agents.count.finished.other"
                    )
                ),
            ];
            // Counts from the widget, or from a projection that carries them
            // (Gentle Shell 5.0.0); an older projection alone has none.
            let counted = !structured
                || helpers
                    .iter()
                    .any(|h| matches!(h, Helper::Structured(agent, _) if agent.turns.is_some()));
            if counted {
                let turns: u64 = helpers.iter().filter_map(|h| h.turns()).sum();
                let tools: u64 = helpers.iter().filter_map(|h| h.tool_calls()).sum();
                bits.push(format!(
                    "{turns} {}",
                    plural(
                        cx,
                        turns,
                        "session.agents.count.turns.one",
                        "session.agents.count.turns.other"
                    )
                ));
                bits.push(format!(
                    "{tools} {}",
                    plural(
                        cx,
                        tools,
                        "session.agents.count.tools.one",
                        "session.agents.count.tools.other"
                    )
                ));
            }
            (bits.join(" · "), running > 0, helpers.len())
        };

        let title = language::text(cx, "session.agents.title");
        let tab_agents = language::text(cx, "session.agents.tab.agents");
        let tab_activity = language::text(cx, "session.agents.tab.activity");
        let tab_jobs = language::text(cx, "session.agents.tab.jobs");
        let no_subagents_text = language::text(cx, "session.agents.empty.subagents");
        let no_jobs_text = language::text(cx, "session.agents.empty.jobs");

        let header = ui::screen_header()
            .child(Icon::new(IconName::Users).small().text_color(ui::muted()))
            .child(
                div()
                    .flex_shrink_0()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ui::fg())
                    .child(title),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(ui::muted())
                    .child(summary_line),
            )
            .when(running_now, |d| {
                d.child(ui::pulse(
                    div()
                        .flex_shrink_0()
                        .size(rems(6. / 16.))
                        .rounded_full()
                        .bg(ui::warning()),
                ))
            })
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(ui::code_rems(12.))
                    .font_family(ui::mono())
                    .text_color(ui::faint())
                    .child(count.to_string()),
            )
            .child(
                ActionButton::new("agents-close")
                    .aria_label(language::text(cx, "session.agents.close"))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::X))
                    .on_click(cx.listener(|this, _, _, cx| this.close_agents(cx))),
            );

        const TABS: [AgentsTab; 3] = [AgentsTab::Agents, AgentsTab::Activity, AgentsTab::Jobs];
        let view = cx.entity().downgrade();
        let tabs = ui::segmented(
            "agents-tab",
            language::text(cx, "session.agents.tabs"),
            &[tab_agents, tab_activity, tab_jobs],
            TABS.iter().position(|t| *t == self.agents_panel.tab),
            move |ix, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.agents_panel.tab = TABS[*ix];
                    this.sync_subagent_thread(cx);
                    cx.notify();
                });
            },
        )
        .self_start();

        let no_subagents = || empty_state(IconName::Bot, no_subagents_text.clone());
        let left_body = match tab {
            AgentsTab::Agents if helpers.is_empty() => no_subagents(),
            AgentsTab::Agents => {
                self.render_agents_table(&visible, selected_id.as_deref(), now, cx)
            }
            AgentsTab::Activity => match selected {
                Some(helper) => {
                    // New output of the helper keeps the window's view at
                    // the thread's end, however long it runs (issue #622).
                    self.agents_panel.follow.follow();
                    self.render_helper_activity(helper, cx)
                }
                None => no_subagents(),
            },
            AgentsTab::Jobs if jobs.is_empty() => empty_state(IconName::Activity, no_jobs_text),
            AgentsTab::Jobs => {
                let (cancel, view) = (self.desktop.cancel_job_supported(), cx.entity().downgrade());
                v_flex()
                    .gap_0p5()
                    .children(jobs.iter().map(|job| {
                        let tail = self.job_tail(job.id());
                        div()
                            .px_3()
                            .py_1p5()
                            .child(job_row(job, cancel, tail, &view, cx))
                    }))
                    .into_any_element()
            }
        };

        let left = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .p_3()
            .gap_3()
            .child(tabs)
            .child(if tab == AgentsTab::Activity {
                // The thread's auto-follow needs the scroll it can pin: an
                // area that keeps one, as `ui` spells it (issue #622).
                div()
                    .id("agents-left")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.agents_panel.follow.scroll)
                    .child(left_body)
                    .vertical_scrollbar(&self.agents_panel.follow.scroll)
                    .into_any_element()
            } else {
                div()
                    .id("agents-left")
                    .flex_1()
                    .min_h_0()
                    .scroll_y()
                    .child(left_body)
                    .into_any_element()
            });

        let right = v_flex()
            .id("agents-detail")
            .w(relative(0.36))
            .min_w(rems(240. / 16.))
            .max_w(rems(420. / 16.))
            .flex_shrink_0()
            .h_full()
            .p_5()
            .gap_3()
            .border_l_1()
            .border_color(ui::border())
            .scroll_y()
            .children(selected.map(|helper| self.render_agent_detail(&helper, now, cx)));

        let stop_text = language::text(cx, "session.agents.stop");
        let stop_tip = language::text(cx, "session.agents.stop.tooltip");
        let ask_stop_text = language::text(cx, "session.agents.ask_to_stop");
        let ask_stop_tip = language::text(cx, "session.agents.ask_to_stop.tooltip");
        let filter_text = filter.label(cx);
        let close_text = language::text(cx, "session.agents.close");
        let transcript_text = if tab == AgentsTab::Activity {
            language::text(cx, "session.agents.back_to_agents")
        } else {
            language::text(cx, "session.agents.open_transcript")
        };

        let footer = h_flex()
            .px_4()
            .py_3()
            .gap_2()
            .border_t_1()
            .border_color(ui::border())
            .when_some(
                selected
                    .filter(|h| !on_jobs && h.is_active())
                    .map(|h| h.id().to_string()),
                |d, id| {
                    let rpc = selected.is_some_and(|h| {
                        matches!(h, Helper::Structured(..))
                            && self.desktop.cancel_subagent_supported()
                    });
                    if rpc {
                        d.child(
                            ActionButton::new("agents-stop")
                                .danger()
                                .outline()
                                .small()
                                .icon(Icon::new(IconName::OctagonX))
                                .label(stop_text.clone())
                                .tooltip(stop_tip.clone())
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.stop_agent(&id, cx)),
                                ),
                        )
                    } else {
                        d.child(
                            ActionButton::new("agents-stop")
                                .danger()
                                .outline()
                                .small()
                                .icon(Icon::new(IconName::OctagonX))
                                .label(ask_stop_text.clone())
                                .tooltip(ask_stop_tip.clone())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.ask_to_stop_agent(&id, cx)
                                })),
                        )
                    }
                },
            )
            .when(!on_jobs, |d| {
                d.child(
                    ActionButton::new("agents-filter")
                        .small()
                        .icon(Icon::new(IconName::Funnel))
                        .label(filter_text)
                        .selected(filter != AgentsFilter::All)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.agents_panel.filter = this.agents_panel.filter.next();
                            cx.notify();
                        })),
                )
            })
            .child(div().flex_1())
            .child(
                ActionButton::new("agents-footer-close")
                    .small()
                    .label(close_text)
                    .on_click(cx.listener(|this, _, _, cx| this.close_agents(cx))),
            )
            .when(!on_jobs, |d| {
                d.child(
                    ActionButton::new("agents-transcript")
                        .primary()
                        .small()
                        .icon(Icon::new(if tab == AgentsTab::Activity {
                            IconName::ArrowLeft
                        } else {
                            IconName::MessageSquare
                        }))
                        .label(transcript_text)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.agents_panel.tab = match this.agents_panel.tab {
                                AgentsTab::Agents => AgentsTab::Activity,
                                AgentsTab::Activity | AgentsTab::Jobs => AgentsTab::Agents,
                            };
                            this.sync_subagent_thread(cx);
                            cx.notify();
                        })),
                )
            });

        let (backdrop, panel) = ui::workspace_screen(None);
        Some(
            backdrop
                .id("agents-overlay")
                .debug_selector(|| "agents-overlay".into())
                .occlude()
                .child(ui::pop_in(
                    "agents-screen",
                    panel
                        .child(header)
                        .child(
                            h_flex()
                                .flex_1()
                                .min_h_0()
                                .child(left)
                                // A job has no detail pane: the list takes the width.
                                .when(!on_jobs, |d| d.child(right)),
                        )
                        .child(footer),
                ))
                .into_any_element(),
        )
    }

    /// A helper's activity, in the Agents window and the docked panel. The
    /// thread is the `gentle-agents` widget's entry for the same task id
    /// when it has one; otherwise `get_subagent_thread` reads it, where the
    /// peer offers that.
    pub(super) fn render_helper_activity(
        &self,
        helper: Helper,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match helper {
            Helper::Legacy(task) | Helper::Structured(_, Some(task)) => {
                self.render_thread(&task.summary.id, &task.thread, false, cx)
            }
            Helper::Structured(agent, None) => {
                match self.desktop.output().thread().filter(|t| t.id == agent.id) {
                    Some(ThreadWatch {
                        thread: Some(thread),
                        ..
                    }) if thread.items.is_empty() => empty_state(
                        IconName::MessageSquare,
                        language::text(cx, "session.agents.activity.empty"),
                    ),
                    Some(ThreadWatch {
                        thread: Some(thread),
                        truncated,
                        ..
                    }) => self.render_thread(&agent.id, thread, *truncated, cx),
                    Some(ThreadWatch {
                        failure: Some(failure),
                        ..
                    }) => empty_state(
                        IconName::MessageSquare,
                        language::text(
                            cx,
                            match failure {
                                Failure::Gone => "session.agents.activity.gone",
                                Failure::Unavailable => "session.agents.activity.unavailable",
                                Failure::Failed => "session.agents.activity.failed",
                            },
                        ),
                    ),
                    Some(_) => empty_state(
                        IconName::MessageSquare,
                        language::text(cx, "session.agents.activity.reading"),
                    ),
                    None => empty_state(
                        IconName::MessageSquare,
                        language::text(cx, "session.agents.activity.none"),
                    ),
                }
            }
        }
    }

    fn render_agents_table(
        &self,
        helpers: &[Helper],
        selected: Option<&str>,
        now: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let column = |w: f32, text: String| {
            div()
                .w(rems(w / 16.))
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_right()
                .child(text)
        };
        // Headers keep the columns' widths (the rows' numbers fit them in any
        // language) and never wrap: a longer translation ends in "…" and the
        // whole label is a hover away.
        let header = |(key, w): (&'static str, f32)| {
            let label: SharedString = language::text(cx, key).into();
            div()
                .id(key)
                .w(rems(w / 16.))
                .flex_shrink_0()
                .text_right()
                .truncate()
                .tooltip({
                    let label = label.clone();
                    move |window, cx| ui::tooltip(label.clone()).build(window, cx)
                })
                .child(label)
        };
        let agent_head = language::text(cx, "session.agents.column.agent");
        let head = h_flex()
            .px_3()
            .pb_1()
            .gap_3()
            .text_xs()
            .text_color(ui::faint())
            .child(div().w(rems(10. / 16.)).flex_shrink_0())
            .child(div().flex_1().min_w_0().truncate().child(agent_head))
            .children(AGENT_COLUMNS.map(header));
        let widths = AGENT_COLUMNS.map(|(_, w)| w);
        let rows = helpers.iter().enumerate().map(|(ix, helper)| {
            let id = helper.id().to_string();
            let is_selected = selected == Some(helper.id());
            let color = status_color(helper.status());
            let (name, kind) = match helper.label() {
                Some(label) if !label.is_empty() => {
                    (label.to_string(), Some(helper.agent().to_string()))
                }
                _ => (helper.agent().to_string(), None),
            };
            let running = helper.status() == "running";
            let row = h_flex()
                .id(SharedString::from(format!("agent-row-{}", helper.id())))
                .role(Role::ListBoxOption)
                .aria_label(name.clone())
                .aria_selected(is_selected)
                .px_3()
                .py_2()
                .gap_3()
                .rounded_lg()
                .cursor_pointer()
                .when(is_selected, |d| d.bg(ui::raised()))
                .when(!is_selected, |d| d.hover(|d| d.bg(ui::surface_hover())))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    this.agents_panel.selected = Some(id.clone());
                    if event.click_count() >= 2 {
                        this.agents_panel.tab = AgentsTab::Activity;
                    }
                    this.sync_subagent_thread(cx);
                    cx.notify();
                }))
                .child(
                    div()
                        .w(rems(10. / 16.))
                        .flex_shrink_0()
                        .flex()
                        .justify_center()
                        .child(if running {
                            ui::pulse(div().size(rems(7. / 16.)).rounded_full().bg(color))
                                .into_any_element()
                        } else {
                            div()
                                .size(rems(7. / 16.))
                                .rounded_full()
                                .bg(color)
                                .into_any_element()
                        }),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .gap_0p5()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(ui::code_rems(14.))
                                .font_family(ui::mono())
                                .text_color(ui::fg())
                                .child(name),
                        )
                        .child(
                            h_flex()
                                .min_w_0()
                                .overflow_hidden()
                                .gap_1()
                                .when_some(kind, |d, kind| d.child(kind_chip(kind)))
                                .when_some(helper.model().map(str::to_string), |d, model| {
                                    d.child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(ui::code_rems(12.))
                                            .font_family(ui::mono())
                                            .text_color(ui::info())
                                            .child(model),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(helper.last_step().unwrap_or_default()),
                        ),
                )
                .child(
                    column(widths[0], helper.status().to_string())
                        .truncate()
                        .text_xs()
                        .text_color(color),
                )
                .child(
                    column(widths[1], duration(helper.elapsed_ms(now)))
                        .text_size(ui::code_rems(12.))
                        .font_family(ui::mono())
                        .text_color(ui::muted()),
                )
                .child(
                    column(widths[2], count(helper.turns()))
                        .text_size(ui::code_rems(12.))
                        .font_family(ui::mono())
                        .text_color(ui::muted()),
                )
                .child(
                    column(widths[3], count(helper.tool_calls()))
                        .text_size(ui::code_rems(12.))
                        .font_family(ui::mono())
                        .text_color(ui::muted()),
                );
            ui::appear(("agent-row-in", ix), div().child(row.test_support()))
        });
        v_flex()
            .gap_0p5()
            .child(head)
            .children(rows)
            .into_any_element()
    }

    fn render_agent_detail(&self, helper: &Helper, now: u64, cx: &App) -> AnyElement {
        let field = |label: String, value: String, mono: bool| {
            v_flex().gap_1().child(ui::section_label(label)).child(
                div()
                    .text_sm()
                    .text_color(ui::fg())
                    .when(mono, |d| {
                        d.font_family(ui::mono()).text_size(ui::code_rems(12.))
                    })
                    .child(value),
            )
        };
        // A card never squeezes its label: it keeps the width its label needs
        // on one line (English labels fit the narrowest pane, so it changes
        // nothing there) and moves to the next line of its row instead.
        let stat = |label: String, value: String| {
            let label = label.to_uppercase();
            ui::card()
                .flex_1()
                .min_w(rems(label_width(&label, 24.) / 16.))
                .px_3()
                .py_2()
                .gap_0p5()
                .child(ui::section_label(label).truncate())
                .child(
                    div()
                        .truncate()
                        .text_size(ui::code_rems(14.))
                        .font_family(ui::mono())
                        .text_color(ui::fg())
                        .child(value),
                )
        };
        let stats = || h_flex().w_full().flex_wrap().gap_2();
        match helper {
            Helper::Structured(agent, _) => {
                let color = status_color(&agent.status);
                v_flex()
                    .gap_4()
                    .child(
                        v_flex().gap_1().child(
                            h_flex()
                                .gap_2()
                                .min_w_0()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_lg()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(ui::fg())
                                        .child(agent.agent.clone()),
                                )
                                .child(ui::chip(agent.status.clone(), color).flex_shrink_0()),
                        ),
                    )
                    .child(
                        stats()
                            .child(stat(
                                language::text(cx, "session.agents.detail.model"),
                                agent.model.clone().unwrap_or_else(|| {
                                    language::text(cx, "session.agents.unavailable")
                                }),
                            ))
                            .child(stat(
                                language::text(cx, "session.agents.detail.cost"),
                                format_cost(agent.usage.cost),
                            )),
                    )
                    .when(helper.live().is_some() || agent.turns.is_some(), |d| {
                        d.child(
                            stats()
                                .child(stat(
                                    language::text(cx, "session.agents.column.time"),
                                    duration(helper.elapsed_ms(now)),
                                ))
                                .child(stat(
                                    language::text(cx, "session.agents.column.turns"),
                                    count(helper.turns()),
                                ))
                                .child(stat(
                                    language::text(cx, "session.agents.column.tools"),
                                    count(helper.tool_calls()),
                                )),
                        )
                    })
                    .child(
                        v_flex()
                            .gap_1()
                            .child(ui::section_label(language::text(
                                cx,
                                "session.agents.detail.usage",
                            )))
                            .children(
                                agent_usage_lines(agent, cx)
                                    .into_iter()
                                    .map(|(label, value)| field(label, value, true)),
                            ),
                    )
                    .when_some(agent.thinking.clone(), |d, thinking| {
                        d.child(field(
                            language::text(cx, "session.agents.detail.thinking"),
                            thinking,
                            false,
                        ))
                    })
                    .child(field(
                        language::text(cx, "session.agents.detail.last_step"),
                        helper.last_step().unwrap_or_default(),
                        true,
                    ))
                    .child(field(
                        language::text(cx, "session.agents.detail.id"),
                        agent.id.clone(),
                        true,
                    ))
            }
            Helper::Legacy(task) => {
                let s = &task.summary;
                let color = status_color(&s.status);
                v_flex()
                    .gap_4()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_lg()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(ui::fg())
                                            .child(s.agent.clone()),
                                    )
                                    .child(ui::chip(s.status.clone(), color).flex_shrink_0()),
                            )
                            .when_some(s.label.clone(), |d, label| {
                                d.child(div().text_xs().text_color(ui::muted()).child(label))
                            }),
                    )
                    .child(
                        stats()
                            .child(stat(
                                language::text(cx, "session.agents.column.time"),
                                duration(s.elapsed_ms(now)),
                            ))
                            .child(stat(
                                language::text(cx, "session.agents.column.turns"),
                                s.turns.to_string(),
                            ))
                            .child(stat(
                                language::text(cx, "session.agents.column.tools"),
                                s.tool_calls.to_string(),
                            )),
                    )
                    .when_some(s.error.clone(), |d, error| {
                        d.child(
                            v_flex()
                                .gap_1()
                                .px_3()
                                .py_2()
                                .rounded_lg()
                                .bg(ui::danger().opacity(0.08))
                                .border_1()
                                .border_color(ui::danger().opacity(0.22))
                                .child(
                                    div()
                                        .text_size(rems(10. / 16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(ui::danger())
                                        .child(language::text(cx, "session.agents.detail.error")),
                                )
                                .child(
                                    div()
                                        .text_size(ui::code_rems(12.))
                                        .font_family(ui::mono())
                                        .text_color(ui::danger())
                                        .child(error),
                                ),
                        )
                    })
                    .when_some(s.last_step.clone(), |d, step| {
                        d.child(field(
                            language::text(cx, "session.agents.detail.last_step"),
                            step,
                            true,
                        ))
                    })
                    .when_some(s.prompt.clone(), |d, prompt| {
                        d.child(
                            v_flex()
                                .gap_1()
                                .child(ui::section_label(language::text(
                                    cx,
                                    "session.agents.detail.task",
                                )))
                                .child(
                                    ui::well_box()
                                        .px_3()
                                        .py_2()
                                        .text_color(ui::fg())
                                        .whitespace_normal()
                                        .child(prompt),
                                ),
                        )
                    })
                    .child(field(
                        language::text(cx, "session.agents.detail.id"),
                        s.id.clone(),
                        true,
                    ))
            }
        }
        .into_any_element()
    }

    /// Start the thread Markdown over for helper `id` (empty: none shows):
    /// the last thread's states and segment plans go.
    fn reset_thread_markdown(&self, id: &str) {
        *self.agents_panel.thread_markdown.borrow_mut() = ThreadMarkdown {
            id: id.to_string(),
            blocks: HashMap::new(),
        };
        self.segment_plans
            .borrow_mut()
            .retain(|&(_, block), _| block != THREAD_BLOCK);
    }

    /// A helper's thread, from the widget or `get_subagent_thread`.
    /// `truncated`: the store holds older items than the window carries.
    /// Its answers read like the transcript's ([`Self::markdown_view`]), each
    /// in a state kept while the thread updates.
    fn render_thread(
        &self,
        id: &str,
        thread: &Thread,
        truncated: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = id.to_string();
        let first = thread.dropped as usize;
        if self.agents_panel.thread_markdown.borrow().id != id {
            self.reset_thread_markdown(&id);
        }
        let window = first..first + thread.items.len();
        self.agents_panel
            .thread_markdown
            .borrow_mut()
            .blocks
            .retain(|(ix, _), _| window.contains(ix));
        let env = DiagramEnv::read(cx);
        let mut jobs = Vec::new();
        let mut column = v_flex()
            .debug_selector(|| "agent-thread".into())
            .gap_2()
            .px_1();
        if thread.dropped > 0 || truncated {
            let text = if thread.dropped > 0 {
                format!(
                    "… {} {}",
                    thread.dropped,
                    language::text(cx, "session.agents.thread.dropped")
                )
            } else {
                format!(
                    "… {}",
                    language::text(cx, "session.agents.thread.not_shown")
                )
            };
            column = column.child(div().text_xs().text_color(ui::faint()).child(text));
        }
        for (ix, item) in thread.items.iter().enumerate() {
            column = column.child(match item {
                ThreadItem::Text { text } => {
                    let key = (first + ix, 0);
                    let (shown, drawn) = shown_markdown(&self.diagrams, &env, text, &mut jobs);
                    let state = {
                        let mut cache = self.agents_panel.thread_markdown.borrow_mut();
                        ensure_markdown_block(&mut cache.blocks, key, (&shown, drawn), cx);
                        sync_markdown_block(&mut cache.blocks, key, (&shown, drawn), cx);
                        cache.blocks[&key].0.clone()
                    };
                    div()
                        .text_size(rems(14. / 16.))
                        .text_color(ui::fg())
                        .child(self.markdown_view(
                            &state,
                            text,
                            ("thread-mermaid-install", key.0),
                            (key.0, THREAD_BLOCK),
                            cx,
                        ))
                        .into_any_element()
                }
                ThreadItem::Thinking { text } => {
                    thought_text(text.trim().to_string().into()).into_any_element()
                }
                ThreadItem::Note { text } => div()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(text.clone())
                    .into_any_element(),
                ThreadItem::Tool {
                    name,
                    args,
                    running,
                    is_error,
                    output,
                } => {
                    let key = (id.clone(), ix);
                    let open = self.agents_panel.expanded_tools.contains(&key);
                    let status: AnyElement = if *running {
                        ui::spinner(Size::XSmall, ui::accent()).into_any_element()
                    } else if *is_error {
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
                    let body = output.clone().unwrap_or_default();
                    let (shown, hidden) = ui::tail(&body, if open { 40 } else { 3 });
                    ui::card()
                        .overflow_hidden()
                        .child(
                            h_flex()
                                .id(SharedString::from(format!("thread-{id}-{ix}")))
                                .role(Role::Button)
                                .aria_label(name.clone())
                                .aria_expanded(open)
                                .px_3()
                                .py_1p5()
                                .gap_2()
                                .text_xs()
                                .cursor_pointer()
                                .hover(|d| d.bg(ui::surface_hover()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.agents_panel.expanded_tools.remove(&key) {
                                        this.agents_panel.expanded_tools.insert(key.clone());
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    Icon::new(if open {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    })
                                    .xsmall()
                                    .text_color(ui::faint()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(ui::champagne())
                                        .child(name.clone()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .font_family(ui::mono())
                                        .text_size(ui::code_rems(12.))
                                        .text_color(ui::muted())
                                        .child(ThreadItem::tool_subject(args)),
                                )
                                .child(status)
                                .test_support(),
                        )
                        .when(!shown.trim().is_empty(), |d| {
                            d.child(
                                v_flex()
                                    .px_3()
                                    .py_1p5()
                                    .border_t_1()
                                    .border_color(ui::border())
                                    .bg(ui::well())
                                    .overflow_hidden()
                                    .font_family(ui::mono())
                                    .text_size(ui::code_rems(12.))
                                    .text_color(ui::muted())
                                    .when(hidden > 0, |d| {
                                        d.child(div().text_color(ui::faint()).child(format!(
                                            "… {hidden} {}",
                                            language::text(cx, "session.agents.thread.more_lines")
                                        )))
                                    })
                                    .children(
                                        shown.lines().map(|l| {
                                            div().whitespace_nowrap().child(l.to_string())
                                        }),
                                    ),
                            )
                        })
                        .into_any_element()
                }
                ThreadItem::Other => div().into_any_element(),
            });
        }
        self.draw_diagrams(jobs, cx);
        column.into_any_element()
    }
}

/// Tern's model pill: outlined, rounded, with a small leading dot.
fn kind_chip(text: String) -> Div {
    h_flex()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .gap_1()
        .px_2()
        .h(rems(18. / 16.))
        .rounded_full()
        .border_1()
        .border_color(ui::border_strong())
        .bg(ui::well())
        .text_size(rems(10.5 / 16.))
        .text_color(ui::muted())
        .child(
            div()
                .flex_shrink_0()
                .size(rems(4. / 16.))
                .rounded_full()
                .bg(ui::faint()),
        )
        .child(text)
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use pi_rpc::desktop_rpc::{DesktopAgent, DesktopAgentStep, DesktopAgentUsage};

    use super::agent_usage_lines;

    fn agent(model: Option<&str>, usage: DesktopAgentUsage) -> DesktopAgent {
        DesktopAgent {
            id: "a1".into(),
            agent: "worker".into(),
            status: "running".into(),
            model: model.map(str::to_string),
            model_source: None,
            fallback_from: None,
            thinking: None,
            last_step: DesktopAgentStep::Writing,
            turns: None,
            tool_calls: None,
            active_tool: None,
            usage,
        }
    }

    #[gpui::test]
    fn usage_lines_report_tokens_and_honest_unavailable_breakdown(cx: &mut TestAppContext) {
        let full = agent(
            Some("anthropic/claude-sonnet-4"),
            DesktopAgentUsage {
                total: 15234,
                cost: 0.0421,
                input: Some(12000),
                output: Some(3234),
                cache: Some(5000),
                reasoning: Some(4000),
            },
        );
        let lines = cx.read(|cx| agent_usage_lines(&full, cx));
        assert_eq!(lines[0].0, "Tokens");
        assert_eq!(lines[0].1, "15.2k");
        assert_eq!(lines[1].0, "Input");
        assert_eq!(lines[1].1, "12k");
        assert_eq!(lines[2].0, "Output");
        assert_eq!(lines[2].1, "3.2k");
        assert_eq!(lines[3].0, "Cache read");
        assert_eq!(lines[3].1, "5k");
        assert_eq!(lines[4].0, "Reasoning");
        assert_eq!(lines[4].1, "4k");

        // Breakdown absent: honest "unavailable", never invented zeroes.
        let partial = agent(
            None,
            DesktopAgentUsage {
                total: 0,
                cost: 0.0,
                input: None,
                output: None,
                cache: None,
                reasoning: None,
            },
        );
        let lines = cx.read(|cx| agent_usage_lines(&partial, cx));
        assert_eq!(lines[0].1, "0");
        assert_eq!(lines[1].1, "unavailable");
        assert_eq!(lines[2].1, "unavailable");
        assert_eq!(lines[3].1, "unavailable");
        assert_eq!(lines[4].1, "unavailable");
    }
}
