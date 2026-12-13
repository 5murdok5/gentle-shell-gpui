//! How an agent tab shows the agent's task list (the `todo` tool), the
//! person's choice in Configuration › Appearance, saved in the app's
//! `settings.json`: where the list lives ([`TodoStyle`], [`STYLE_KEY`]),
//! which corner the corner widget sits in ([`Corner`], [`CORNER_KEY`]), and
//! two extras: progress on the agent's tab ([`TAB_PROGRESS_KEY`]) and a
//! notice when a task finishes or blocks ([`TOASTS_KEY`]).

use serde_json::Value;

use crate::chat_width::{ChatWidth, READING_WIDTH};
use crate::tools::TodoTask;
use crate::transcript::{Item, ToolStatus};

pub const STYLE_KEY: &str = "todoStyle";
pub const CORNER_KEY: &str = "todoCorner";
pub const TAB_PROGRESS_KEY: &str = "todoTabProgress";
pub const TOASTS_KEY: &str = "todoToasts";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TodoStyle {
    /// A pill floating over the top of the conversation that unfolds down.
    #[default]
    Island,
    /// A chip beside the model and effort that opens the list above it.
    Chip,
    /// A progress line along the conversation's top edge with the current
    /// task under it; the list unfolds below.
    Line,
    /// A column beside the conversation, always open, with the helpers and
    /// background jobs under the list.
    Panel,
    /// A card at the end of the conversation, above the composer.
    Card,
    /// A small widget in a corner of the conversation, moved by dragging.
    Corner,
    /// A ring over the composer; the list rises from behind it.
    Drawer,
    /// A board above the composer with the run's tasks, steps, helpers,
    /// background jobs and changed files, each in its own section.
    Board,
}

impl TodoStyle {
    pub const ALL: [TodoStyle; 8] = [
        TodoStyle::Island,
        TodoStyle::Chip,
        TodoStyle::Line,
        TodoStyle::Panel,
        TodoStyle::Card,
        TodoStyle::Corner,
        TodoStyle::Drawer,
        TodoStyle::Board,
    ];

    /// What the settings file calls it.
    pub fn id(self) -> &'static str {
        match self {
            TodoStyle::Island => "island",
            TodoStyle::Chip => "chip",
            TodoStyle::Line => "line",
            TodoStyle::Panel => "panel",
            TodoStyle::Card => "card",
            TodoStyle::Corner => "corner",
            TodoStyle::Drawer => "drawer",
            TodoStyle::Board => "board",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TodoStyle::Island => "Island",
            TodoStyle::Chip => "Chip",
            TodoStyle::Line => "Line",
            TodoStyle::Panel => "Panel",
            TodoStyle::Card => "Card",
            TodoStyle::Corner => "Corner",
            TodoStyle::Drawer => "Drawer",
            TodoStyle::Board => "Board",
        }
    }

    /// One line for Configuration, under the choice.
    pub fn summary(self) -> &'static str {
        match self {
            TodoStyle::Island => {
                "A pill over the top of the conversation that unfolds into the list."
            }
            TodoStyle::Chip => "A chip beside the model and effort; the list opens above it.",
            TodoStyle::Line => {
                "A progress line along the top with the current task; unfolds below."
            }
            TodoStyle::Panel => {
                "A column beside the conversation with tasks, agents and jobs (an island when narrow)."
            }
            TodoStyle::Card => "A card at the end of the conversation, above the composer.",
            TodoStyle::Corner => "A small widget in a corner; drag it to another one.",
            TodoStyle::Drawer => "A ring over the composer; the list rises from behind it.",
            TodoStyle::Board => {
                "A board above the composer with the tasks, steps, agents, jobs and changed files."
            }
        }
    }

    /// The saved value; anything unreadable (or from a newer build) is the
    /// default.
    pub fn from_json(value: Option<&Value>) -> TodoStyle {
        let text = value.and_then(Value::as_str).unwrap_or_default();
        Self::ALL
            .into_iter()
            .find(|style| style.id() == text)
            .unwrap_or_default()
    }

    pub fn to_json(self) -> Value {
        Value::String(self.id().into())
    }
}

/// Where the corner widget sits in the conversation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [
        Corner::TopLeft,
        Corner::TopRight,
        Corner::BottomLeft,
        Corner::BottomRight,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Corner::TopLeft => "top-left",
            Corner::TopRight => "top-right",
            Corner::BottomLeft => "bottom-left",
            Corner::BottomRight => "bottom-right",
        }
    }

    pub fn top(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::TopRight)
    }

    pub fn left(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::BottomLeft)
    }

    /// The corner of a `width` × `height` area nearest to (`x`, `y`), both
    /// measured from its top-left.
    pub fn nearest(x: f32, y: f32, width: f32, height: f32) -> Corner {
        match (y < height / 2., x < width / 2.) {
            (true, true) => Corner::TopLeft,
            (true, false) => Corner::TopRight,
            (false, true) => Corner::BottomLeft,
            (false, false) => Corner::BottomRight,
        }
    }

    pub fn from_json(value: Option<&Value>) -> Corner {
        let text = value.and_then(Value::as_str).unwrap_or_default();
        Self::ALL
            .into_iter()
            .find(|corner| corner.id() == text)
            .unwrap_or_default()
    }

    pub fn to_json(self) -> Value {
        Value::String(self.id().into())
    }
}

/// The Panel look's column width (px at 100 %).
pub const PANEL_W: f32 = 292.;
/// The narrowest conversation the Panel leaves beside it; below that the
/// list shows as the island.
pub const PANEL_MIN_REST: f32 = 480.;
/// Room the message rail takes on the conversation's left edge while the
/// Panel is the chosen look (px).
pub const RAIL_GUTTER: f32 = 18.;

/// Air the floating Panel keeps from the Reading column on each side.
const PANEL_AIR: f32 = 24.;
/// The agent pane width (px at 100 %) from which the Panel fits in the
/// Reading column's right margin: the column, centered right of the rail's
/// gutter, ends [`PANEL_AIR`] before the panel's left edge.
pub const PANEL_FLOAT_MIN: f32 = READING_WIDTH + RAIL_GUTTER + 2. * (PANEL_W + PANEL_AIR);

/// Whether the Panel floats over the conversation's right side instead of
/// taking its own column, for an agent pane `pane` px wide at 100 %: only
/// beside the Reading column, in its margin. Full-width rows run the pane's
/// width, so there the panel always takes its column.
pub fn panel_floats(pane: f32, chat_width: ChatWidth) -> bool {
    chat_width == ChatWidth::Reading && pane >= PANEL_FLOAT_MIN
}

/// A saved switch: only a JSON `true` turns it on.
pub fn flag_from_json(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool).unwrap_or(false)
}

/// How far along a list is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub blocked: usize,
}

impl Progress {
    /// Dropped tasks count as settled: they will not be done, on purpose.
    pub fn of(tasks: &[TodoTask]) -> Progress {
        Progress {
            done: tasks
                .iter()
                .filter(|t| t.status == "done" || t.status == "dropped")
                .count(),
            total: tasks.len(),
            blocked: tasks.iter().filter(|t| t.status == "blocked").count(),
        }
    }

    /// 0 to 1; an empty list is 0.
    pub fn fraction(self) -> f32 {
        if self.total == 0 {
            0.
        } else {
            self.done as f32 / self.total as f32
        }
    }

    pub fn finished(self) -> bool {
        self.total > 0 && self.done == self.total
    }

    /// "2/5".
    pub fn label(self) -> String {
        format!("{}/{}", self.done, self.total)
    }
}

/// The task a compact view names: the one in progress, else the first
/// blocked one, else the next pending one.
pub fn current(tasks: &[TodoTask]) -> Option<&TodoTask> {
    let first = |status: &str| tasks.iter().find(|t| t.status == status);
    first("in_progress")
        .or_else(|| first("blocked"))
        .or_else(|| first("pending"))
}

/// What a short view of a long list shows: settled tasks (done or
/// dropped) folded into one count, then the open ones in order, up to
/// `limit` rows in all.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Window {
    /// Settled tasks folded into a "N done" row (0: no such row).
    pub settled: usize,
    /// Indices of the tasks shown, in order.
    pub shown: Vec<usize>,
    /// Open tasks left out after them.
    pub more: usize,
}

/// A list that fits in `limit` rows shows whole; a longer one folds what is
/// settled and cuts the open tasks to the rows left.
pub fn window(tasks: &[TodoTask], limit: usize) -> Window {
    if tasks.len() <= limit {
        return Window {
            shown: (0..tasks.len()).collect(),
            ..Window::default()
        };
    }
    let settled = |t: &TodoTask| t.status == "done" || t.status == "dropped";
    let folded = tasks.iter().filter(|t| settled(t)).count();
    let open: Vec<usize> = (0..tasks.len()).filter(|&i| !settled(&tasks[i])).collect();
    let room = limit.saturating_sub(usize::from(folded > 0)).max(1);
    Window {
        settled: folded,
        more: open.len().saturating_sub(room),
        shown: open.into_iter().take(room).collect(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// A task the new list marks done that the old one didn't.
    Done(String),
    /// A task that became blocked, with what it waits for.
    Blocked(String, Option<String>),
}

/// What became done or blocked between two snapshots of the list. Tasks
/// match by title; a task new in `after` counts too, so a list rewritten
/// with a finished step still reports it. A first list (`before` empty)
/// reports nothing: it is the plan, not progress.
pub fn changes(before: &[TodoTask], after: &[TodoTask]) -> Vec<Change> {
    if before.is_empty() {
        return Vec::new();
    }
    after
        .iter()
        .filter(|task| {
            before
                .iter()
                .find(|old| old.title == task.title)
                .is_none_or(|old| old.status != task.status)
        })
        .filter_map(|task| match task.status.as_str() {
            "done" => Some(Change::Done(task.title.clone())),
            "blocked" => Some(Change::Blocked(
                task.title.clone(),
                task.note.clone().filter(|n| !n.trim().is_empty()),
            )),
            _ => None,
        })
        .collect()
}

/// One tool step of the running turn, as the board's Activity lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub title: String,
    pub subject: String,
    pub added: Option<usize>,
    pub removed: Option<usize>,
    pub status: ToolStatus,
}

/// The tool steps since the person's last message: how many there are and
/// the last `limit`, oldest first. The `todo` tool and generative UI are
/// left out: the board shows the list itself, and a surface is content.
pub fn turn_steps(items: &[Item], limit: usize) -> (usize, Vec<Step>) {
    let start = items
        .iter()
        .rposition(|item| matches!(item, Item::User { .. }))
        .map_or(0, |at| at + 1);
    let tools = || {
        items[start..].iter().filter_map(|item| match item {
            Item::Tool {
                name,
                args,
                details,
                status,
                ..
            } if name != "todo" && name != crate::genui::TOOL => {
                Some((name, args, details, *status))
            }
            _ => None,
        })
    };
    let total = tools().count();
    let steps = tools()
        .skip(total.saturating_sub(limit))
        .map(|(name, args, details, status)| {
            let summary = crate::tools::summarize(name, args, details);
            Step {
                title: summary.title,
                subject: summary.subject,
                added: summary.added,
                removed: summary.removed,
                status,
            }
        })
        .collect();
    (total, steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Where the conversation's Reading column ends (px from the pane's
    /// left edge): centered right of the rail's gutter.
    fn reading_right(pane: f32) -> f32 {
        RAIL_GUTTER + (pane - RAIL_GUTTER) / 2. + READING_WIDTH / 2.
    }

    #[test]
    fn the_panel_floats_only_in_the_reading_columns_margin() {
        let threshold = PANEL_FLOAT_MIN;
        // From there on the Reading column ends before the floating panel.
        for pane in [threshold, threshold + 1., 1800., 2400.] {
            assert!(panel_floats(pane, ChatWidth::Reading), "{pane}");
            assert!(reading_right(pane) <= pane - PANEL_W, "{pane}");
        }
        assert!(!panel_floats(threshold - 1., ChatWidth::Reading));
        // Full width rows run the pane's width: the panel takes its column.
        for pane in [1400., 2400.] {
            assert!(!panel_floats(pane, ChatWidth::Full), "{pane}");
        }
        // Where the pane can't spare the column, it shows as the island.
        let island = PANEL_W + PANEL_MIN_REST - 1.;
        for width in ChatWidth::ALL {
            assert!(!panel_floats(island, width));
        }
    }

    fn task(title: &str, status: &str) -> TodoTask {
        TodoTask {
            title: title.into(),
            status: status.into(),
            note: None,
        }
    }

    fn tool(name: &str, path: &str, status: ToolStatus) -> Item {
        Item::Tool {
            call_id: String::new(),
            name: name.into(),
            args: json!({ "path": path }),
            status,
            output: String::new(),
            images: Vec::new(),
            details: json!({}),
            duration_ms: None,
        }
    }

    #[test]
    fn the_board_lists_the_last_steps_of_the_running_turn() {
        let items = vec![
            tool("read", "old.rs", ToolStatus::Done),
            Item::User {
                text: "go".into(),
                images: Vec::new(),
            },
            tool("read", "a.rs", ToolStatus::Done),
            tool("todo", "", ToolStatus::Done),
            tool("edit", "b.rs", ToolStatus::Failed),
            tool("write", "c.rs", ToolStatus::Running),
        ];
        let (total, steps) = turn_steps(&items, 2);
        assert_eq!(total, 3);
        let shown: Vec<_> = steps
            .iter()
            .map(|s| (s.subject.as_str(), s.status))
            .collect();
        assert_eq!(
            shown,
            [("b.rs", ToolStatus::Failed), ("c.rs", ToolStatus::Running)]
        );
        assert_eq!(turn_steps(&items[..2], 5), (0, Vec::new()));
    }

    #[test]
    fn styles_and_corners_round_trip_and_unknown_values_keep_the_default() {
        for style in TodoStyle::ALL {
            assert_eq!(TodoStyle::from_json(Some(&style.to_json())), style);
        }
        assert_eq!(TodoStyle::from_json(None), TodoStyle::Island);
        assert_eq!(
            TodoStyle::from_json(Some(&json!("sidebar"))),
            TodoStyle::Island
        );
        assert_eq!(TodoStyle::from_json(Some(&json!(3))), TodoStyle::Island);
        for corner in Corner::ALL {
            assert_eq!(Corner::from_json(Some(&corner.to_json())), corner);
        }
        assert_eq!(
            Corner::from_json(Some(&json!("middle"))),
            Corner::BottomRight
        );
        assert!(!flag_from_json(None));
        assert!(!flag_from_json(Some(&json!("true"))));
        assert!(flag_from_json(Some(&json!(true))));
    }

    #[test]
    fn a_drop_lands_in_the_nearest_corner() {
        assert_eq!(Corner::nearest(10., 10., 800., 600.), Corner::TopLeft);
        assert_eq!(Corner::nearest(790., 10., 800., 600.), Corner::TopRight);
        assert_eq!(Corner::nearest(10., 590., 800., 600.), Corner::BottomLeft);
        assert_eq!(Corner::nearest(500., 400., 800., 600.), Corner::BottomRight);
    }

    #[test]
    fn progress_counts_dropped_as_settled_and_names_the_current_task() {
        let tasks = [
            task("a", "done"),
            task("b", "dropped"),
            task("c", "pending"),
            task("d", "blocked"),
            task("e", "in_progress"),
        ];
        let progress = Progress::of(&tasks);
        assert_eq!((progress.done, progress.total, progress.blocked), (2, 5, 1));
        assert_eq!(progress.label(), "2/5");
        assert!(!progress.finished());
        assert_eq!(current(&tasks).map(|t| t.title.as_str()), Some("e"));
        assert_eq!(current(&tasks[..4]).map(|t| t.title.as_str()), Some("d"));
        assert_eq!(current(&tasks[..3]).map(|t| t.title.as_str()), Some("c"));
        assert_eq!(current(&tasks[..2]), None);
        assert!(Progress::of(&tasks[..2]).finished());
        assert_eq!(Progress::of(&[]).fraction(), 0.);
    }

    #[test]
    fn a_long_list_folds_what_is_settled_and_cuts_the_rest() {
        let short = [task("a", "done"), task("b", "pending")];
        assert_eq!(window(&short, 6).shown, vec![0, 1]);
        assert_eq!(window(&short, 6).settled, 0);
        let long: Vec<TodoTask> = (0..10)
            .map(|i| task(&i.to_string(), if i < 4 { "done" } else { "pending" }))
            .collect();
        let w = window(&long, 6);
        // One row says "4 done", then 5 of the 6 open tasks.
        assert_eq!(w.settled, 4);
        assert_eq!(w.shown, vec![4, 5, 6, 7, 8]);
        assert_eq!(w.more, 1);
        // Nothing settled: every row goes to open tasks.
        let open: Vec<TodoTask> = (0..8).map(|i| task(&i.to_string(), "pending")).collect();
        let w = window(&open, 6);
        assert_eq!((w.settled, w.shown.len(), w.more), (0, 6, 2));
    }

    #[test]
    fn changes_report_what_finished_or_blocked_since_the_last_list() {
        let before = [
            task("a", "in_progress"),
            task("b", "pending"),
            task("c", "done"),
        ];
        let mut blocked = task("b", "blocked");
        blocked.note = Some("waiting for an admin".into());
        let after = [
            task("a", "done"),
            blocked,
            task("c", "done"),
            task("d", "done"),
        ];
        assert_eq!(
            changes(&before, &after),
            vec![
                Change::Done("a".into()),
                Change::Blocked("b".into(), Some("waiting for an admin".into())),
                Change::Done("d".into()),
            ]
        );
        // The first list is the plan: nothing to announce.
        assert!(changes(&[], &after).is_empty());
        // The same list again announces nothing.
        assert!(changes(&after, &after).is_empty());
    }
}
