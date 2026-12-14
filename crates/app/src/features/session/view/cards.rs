//! Cards for extension custom messages, styled from their type and details.

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{INPUT_LINES, OUTPUT, Prepared, STEP, fold_key, head_slice, line_count, tail_slice};
use crate::features::session::SessionView;
use crate::shared::language;
use crate::shared::ui;

impl SessionView {
    pub(super) fn render_custom(
        &self,
        ix: usize,
        kind: &str,
        text: &str,
        details: &serde_json::Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prepared = match self.list.prepared(ix) {
            Some(Prepared::Custom(lines, markdown)) => Some((*lines, markdown)),
            _ => None,
        };
        let lines = prepared.map_or_else(|| line_count(text), |(lines, _)| lines);
        let look = custom_look(kind, details, cx);
        let key = fold_key(ix, 0, OUTPUT);
        let open = self.expanded.contains(&key);
        let more = lines.saturating_sub(INPUT_LINES);
        let show_less = language::text(cx, "session.cards.show_less");
        let more_lines = language::text(cx, "session.cards.more_lines");
        let not_shown = language::text(cx, "session.cards.more_lines_hidden");
        let body = match look.body {
            CustomBody::Markdown => self.markdown.get(&(ix, 0)).map(|(state, ..)| {
                // The text its Markdown state was made from, made once.
                let made;
                let markdown: &str = match prepared {
                    Some((_, cell)) => {
                        cell.get_or_init(|| custom_markdown(kind, text).into_owned().into())
                    }
                    None => {
                        made = custom_markdown(kind, text);
                        &made
                    }
                };
                div()
                    .px_3()
                    .pb_2()
                    .text_size(rems(13. / 16.))
                    .text_color(ui::fg())
                    .when(!open && more > 0, |d| {
                        d.max_h(rems((INPUT_LINES as f32 * 21.) / 16.))
                            .overflow_hidden()
                    })
                    .child(self.markdown_view(
                        state,
                        markdown,
                        ("mermaid-install-custom", ix),
                        (ix, 0),
                        cx,
                    ))
                    .into_any_element()
            }),
            CustomBody::Head | CustomBody::Tail => {
                let max = if open { 400 } else { INPUT_LINES };
                let (shown, hidden) = match look.body {
                    CustomBody::Tail => tail_slice(text, lines, max),
                    _ => head_slice(text, lines, max),
                };
                // One text run: line endings normalized the way `str::lines` reads them.
                let shown = if shown.contains('\r') {
                    shown.lines().collect::<Vec<_>>().join("\n")
                } else {
                    shown.to_string()
                };
                (!shown.is_empty()).then(|| {
                    v_flex()
                        .px_3()
                        .pb_2()
                        .gap_1()
                        .when(open && hidden > 0, |this| {
                            this.child(
                                div()
                                    .text_size(rems(11. / 16.))
                                    .text_color(ui::faint())
                                    .child(format!("… {hidden} {not_shown}")),
                            )
                        })
                        .child(
                            div()
                                .text_size(rems(13. / 16.))
                                .text_color(ui::muted())
                                .whitespace_normal()
                                .when(look.body == CustomBody::Tail, |d| {
                                    d.font_family(ui::mono()).text_size(ui::code_rems(12.))
                                })
                                .child(shown),
                        )
                        .into_any_element()
                })
            }
        };
        let color = look.tone.color();
        // A helper card folds to its quiet line like a tool step; the
        // header click unfolds it again.
        let step_key = fold_key(ix, 0, STEP);
        if !self.expanded.contains(&step_key) {
            return self
                .custom_step_line(ix, &look, step_key, false, cx)
                .test_support()
                .into_any_element();
        }
        ui::card()
            .w_full()
            .overflow_hidden()
            .when(matches!(look.tone, Tone::Danger | Tone::Warning), |this| {
                this.border_color(color.opacity(0.35))
            })
            .child(
                self.custom_step_line(ix, &look, step_key, true, cx)
                    .test_support(),
            )
            .children(body)
            .when(more > 0, |this| {
                this.child(
                    div().pb_1().child(
                        self.fold_toggle(
                            key,
                            if open {
                                show_less.clone()
                            } else {
                                format!("{more} {more_lines}")
                            },
                            open,
                            cx,
                        )
                        .aria_expanded(open)
                        .test_support(),
                    ),
                )
            })
            .into_any_element()
    }

    /// A helper card's quiet one-line row (its folded step): faint icon —
    /// the tone's when it is danger or warning — title, badge and chevron.
    fn custom_step_line(
        &self,
        ix: usize,
        look: &CustomLook,
        key: usize,
        up: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let color = match look.tone {
            Tone::Danger | Tone::Warning => look.tone.color(),
            _ => ui::faint(),
        };
        h_flex()
            .id(("custom-step", ix))
            .role(Role::Button)
            .aria_label(look.title.clone())
            .aria_expanded(up)
            .w_full()
            .px_3()
            .py_2()
            .gap_2()
            .min_w_0()
            .cursor_pointer()
            // The same rounded hover as a tool step's quiet line.
            .rounded_lg()
            .hover(|s| s.bg(ui::surface_hover()))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(key, cx)))
            .child(Icon::new(look.icon).small().text_color(color))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(13. / 16.))
                    .text_color(ui::muted())
                    .child(look.title.clone()),
            )
            .when_some(look.badge.clone(), |this, (badge, tone)| {
                this.child(ui::chip(badge, tone.color()).flex_shrink_0())
            })
            .child(div().flex_1())
            .child(
                Icon::new(if up {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                })
                .xsmall()
                .text_color(ui::faint()),
            )
    }
}

/// A card's tint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Success,
    Danger,
    Warning,
    Info,
    Muted,
}

impl Tone {
    fn color(self) -> Hsla {
        match self {
            Tone::Success => ui::success(),
            Tone::Danger => ui::danger(),
            Tone::Warning => ui::warning(),
            Tone::Info => ui::info(),
            Tone::Muted => ui::muted(),
        }
    }
}

/// How a custom message's text shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CustomBody {
    /// Its first lines, as plain text.
    Head,
    /// Rendered Markdown (a helper's answer).
    Markdown,
    /// Its last lines in monospace (a job's output).
    Tail,
}

/// What a custom message's card shows besides its text, from its type and
/// the extension's `details`.
#[derive(Debug, PartialEq)]
struct CustomLook {
    icon: IconName,
    title: String,
    tone: Tone,
    badge: Option<(String, Tone)>,
    body: CustomBody,
}

/// Custom messages whose text is Markdown: every extension message (pi-btw's
/// `btw-note`, unknown types) is drawn like an answer, formatted and
/// selectable; only a job notice keeps its monospace tail of output.
pub(in crate::features::session) fn markdown_custom(kind: &str) -> bool {
    kind != "gentle-jobs.notice"
}

/// The Markdown a custom message's card renders. An extension's own text
/// shows any HTML-looking fragment as typed (`odd/tasks/<existing>.md`,
/// `<placeholder>`), as a message you sent does: the renderer would drop the
/// tag and its text with it. A helper agent's answer renders like any answer.
pub(in crate::features::session) fn custom_markdown<'a>(
    kind: &str,
    text: &'a str,
) -> std::borrow::Cow<'a, str> {
    if kind == "gentle-agents.result" {
        text.into()
    } else {
        gentle_core::markdown::literal_html(text)
    }
}

fn custom_look(kind: &str, details: &serde_json::Value, cx: &App) -> CustomLook {
    let look = |icon, title: String, tone| CustomLook {
        icon,
        title,
        tone,
        badge: None,
        body: if markdown_custom(kind) {
            CustomBody::Markdown
        } else {
            CustomBody::Head
        },
    };
    match kind {
        // gentle-agents.ts `taskDetails`: `{gentleAgents: {agent, status, …}}`.
        "gentle-agents.result" => {
            let agent = &details["gentleAgents"];
            let status = agent["status"].as_str().filter(|s| !s.is_empty());
            let tone = match status {
                None | Some("completed") => Tone::Success,
                Some(_) => Tone::Danger,
            };
            CustomLook {
                icon: IconName::Bot,
                title: agent["agent"]
                    .as_str()
                    .filter(|a| !a.is_empty())
                    .map_or_else(
                        || language::text(cx, "session.cards.agent_answer"),
                        str::to_string,
                    ),
                tone,
                badge: status.map(|s| (s.replace('_', " "), tone)),
                body: CustomBody::Markdown,
            }
        }
        "gentle-agents.message" | "gentle-agents.orchestrator-message" => {
            let agent = details["gentleAgents"]["agent"]
                .as_str()
                .filter(|a| !a.is_empty());
            let title = agent.map_or_else(
                || language::text(cx, "session.cards.message"),
                |a| format!("{} {a}", language::text(cx, "session.cards.message_from")),
            );
            look(IconName::MessageSquare, title, Tone::Info)
        }
        // background-jobs-tools.ts: `{gentleJobs: {label, status, exitCode, kind, event}}`.
        "gentle-jobs.notice" => {
            let job = &details["gentleJobs"];
            let fallback = if job["kind"] == "monitor" {
                language::text(cx, "session.cards.monitor")
            } else {
                language::text(cx, "session.cards.background_job")
            };
            let title = job["label"]
                .as_str()
                .or(job["command"].as_str())
                .filter(|l| !l.is_empty())
                .unwrap_or(&fallback);
            let exit = job["exitCode"].as_i64();
            let (tone, badge) = if job["event"] == "events" {
                (Tone::Info, None)
            } else {
                let exit_label = language::text(cx, "session.cards.exit_code");
                match (job["status"].as_str(), exit) {
                    (Some("exited"), Some(0)) => (Tone::Success, Some(format!("{exit_label} 0"))),
                    (_, Some(code)) => (Tone::Danger, Some(format!("{exit_label} {code}"))),
                    (Some(status), None) => (Tone::Danger, Some(status.replace('_', " "))),
                    (None, None) => (Tone::Muted, None),
                }
            };
            CustomLook {
                icon: IconName::Activity,
                title: title.to_string(),
                tone,
                badge: badge.map(|b| (b, tone)),
                body: CustomBody::Tail,
            }
        }
        "gentle-pi.review-preflight" => look(
            IconName::ShieldCheck,
            language::text(cx, "session.cards.review_preflight"),
            Tone::Info,
        ),
        "gentle-pi.exploration-budget" => look(
            IconName::Gauge,
            language::text(cx, "session.cards.exploration_budget"),
            Tone::Info,
        ),
        "gentle-pi.verifier-settle-reminder" => look(
            IconName::TriangleAlert,
            language::text(cx, "session.cards.verification_reminder"),
            Tone::Warning,
        ),
        other => look(IconName::Info, other.to_string(), Tone::Muted),
    }
}

#[cfg(test)]
mod tests {
    use super::{CustomBody, CustomLook, Tone, custom_look, markdown_custom};
    use gpui_kit::TestAppContext;
    use serde_json::json;

    /// A card's look with the interface language never chosen, so English.
    fn look(cx: &mut TestAppContext, kind: &str, details: &serde_json::Value) -> CustomLook {
        cx.update(|cx| custom_look(kind, details, cx))
    }

    #[gpui::test]
    fn custom_cards_read_extension_details(cx: &mut TestAppContext) {
        let answer = look(
            cx,
            "gentle-agents.result",
            &json!({"gentleAgents": {"agent": "explorer", "status": "completed"}}),
        );
        assert_eq!(answer.title, "explorer");
        assert_eq!(answer.tone, Tone::Success);
        assert_eq!(answer.badge, Some(("completed".into(), Tone::Success)));
        assert_eq!(answer.body, CustomBody::Markdown);
        let failed = look(
            cx,
            "gentle-agents.result",
            &json!({"gentleAgents": {"agent": "reviewer", "status": "timed_out"}}),
        );
        assert_eq!(failed.tone, Tone::Danger);
        assert_eq!(failed.badge, Some(("timed out".into(), Tone::Danger)));
        assert_eq!(
            look(cx, "gentle-agents.result", &json!(null)).title,
            "Agent answer"
        );

        let job = look(
            cx,
            "gentle-jobs.notice",
            &json!({"gentleJobs": {"label": "npm test", "status": "exited", "exitCode": 1}}),
        );
        assert_eq!(job.title, "npm test");
        assert_eq!(job.badge, Some(("exit 1".into(), Tone::Danger)));
        assert_eq!(job.body, CustomBody::Tail);
        let ok = look(
            cx,
            "gentle-jobs.notice",
            &json!({"gentleJobs": {"kind": "monitor", "status": "exited", "exitCode": 0}}),
        );
        assert_eq!(ok.title, "Monitor");
        assert_eq!(ok.tone, Tone::Success);
        let events = look(
            cx,
            "gentle-jobs.notice",
            &json!({"gentleJobs": {"label": "watch", "event": "events", "status": "running"}}),
        );
        assert_eq!((events.tone, events.badge), (Tone::Info, None));

        assert_eq!(
            look(cx, "gentle-pi.review-preflight", &json!({})).title,
            "Review preflight"
        );
        assert_eq!(
            look(cx, "gentle-pi.exploration-budget", &json!({})).title,
            "Exploration budget"
        );
        let reminder = look(cx, "gentle-pi.verifier-settle-reminder", &json!({}));
        assert_eq!(
            (reminder.title.as_str(), reminder.tone),
            ("Verification reminder", Tone::Warning)
        );
        assert_eq!(look(cx, "some.type", &json!({})).title, "some.type");
    }

    /// An extension's own message (pi-btw's `btw-note`, any unknown type)
    /// is Markdown, drawn like an answer: formatted and selectable. Only a
    /// job notice keeps its monospace tail.
    #[gpui::test]
    fn extension_messages_render_as_markdown(cx: &mut TestAppContext) {
        for kind in ["btw-note", "some.type", "gentle-pi.review-preflight"] {
            assert_eq!(
                look(cx, kind, &json!({})).body,
                CustomBody::Markdown,
                "{kind}"
            );
        }
        assert_eq!(
            look(cx, "gentle-jobs.notice", &json!({})).body,
            CustomBody::Tail
        );
        // The card asks for a Markdown body exactly when the view builds its
        // Markdown state; otherwise it would draw no body at all.
        for kind in [
            "btw-note",
            "some.type",
            "gentle-agents.result",
            "gentle-agents.message",
            "gentle-jobs.notice",
            "gentle-pi.exploration-budget",
        ] {
            assert_eq!(
                look(cx, kind, &json!({})).body == CustomBody::Markdown,
                markdown_custom(kind),
                "{kind}"
            );
        }
    }
}
