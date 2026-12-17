//! Extension dialogs (`select`, `confirm`, `input`, `editor`): the card over
//! the composer and its keyboard handling.

use crate::shared::button::ActionButton;
use gentle_core::questionnaire::{self, Step};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::{Icon, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pi_rpc::{UiAnswer, UiMethod};

use crate::features::session::SessionView;
use crate::shared::language;
use crate::shared::ui::{self, ScrollArea as _};

impl SessionView {
    /// The option the front select's cursor is on.
    #[cfg(test)]
    pub(crate) fn dialog_choice(&self) -> usize {
        self.dialog_cursor()
    }

    fn dialog_cursor(&self) -> usize {
        let Some(dialog) = self.extension.dialogs.front() else {
            return 0;
        };
        if let Some((id, cursor)) = &self.live.dialog_cursor
            && *id == dialog.id
        {
            return *cursor;
        }
        match &dialog.method {
            UiMethod::Select { title, options } => split_current(title)
                .1
                .and_then(|current| options.iter().position(|o| option_matches(o, current)))
                .unwrap_or(0),
            _ => 0,
        }
    }

    /// ↑/↓, Enter and 1–9 for select dialogs; Enter/y/n for confirms. Only
    /// while the session itself holds focus (the dialog takes it on arrival),
    /// so typing in the composer is never hijacked.
    pub(super) fn on_dialog_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus_handle.is_focused(window) {
            return;
        }
        let m = &event.keystroke.modifiers;
        if m.platform || m.control || m.alt {
            return;
        }
        let key = event.keystroke.key.as_str();
        let cursor = self.dialog_cursor();
        let Some(dialog) = self.extension.dialogs.front() else {
            return;
        };
        let answer = match &dialog.method {
            UiMethod::Select { options, .. } if !options.is_empty() => {
                let n = options.len();
                let cursor = cursor.min(n - 1);
                match key {
                    "up" => {
                        self.live.dialog_cursor = Some((dialog.id.clone(), (cursor + n - 1) % n));
                        None
                    }
                    "down" => {
                        self.live.dialog_cursor = Some((dialog.id.clone(), (cursor + 1) % n));
                        None
                    }
                    "enter" => Some(UiAnswer::Value(options[cursor].clone())),
                    digit => match digit.parse::<usize>() {
                        Ok(d) if (1..=9).contains(&d) && d <= n => {
                            Some(UiAnswer::Value(options[d - 1].clone()))
                        }
                        _ => return,
                    },
                }
            }
            UiMethod::Confirm { .. } => match key {
                "enter" | "y" => Some(UiAnswer::Confirmed(true)),
                "n" => Some(UiAnswer::Confirmed(false)),
                _ => return,
            },
            _ => return,
        };
        cx.stop_propagation();
        match answer {
            Some(answer) => self.answer_dialog(answer, window, cx),
            None => cx.notify(),
        }
    }

    pub(super) fn render_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.extension.dialogs.front()?;
        let cursor = self.dialog_cursor();
        let request = language::text(cx, "session.dialogs.extension_request");
        let (icon, raw_title) = match &dialog.method {
            UiMethod::Select { title, .. } => (IconName::ListTodo, title.as_str()),
            UiMethod::Confirm { title, .. } => (IconName::ShieldCheck, title.as_str()),
            UiMethod::Input { title, .. } => (IconName::SquareTerminal, title.as_str()),
            UiMethod::Editor { title, .. } => (IconName::FilePen, title.as_str()),
            _ => (IconName::Info, request.as_str()),
        };
        // Only the visible text changes. Mouse, keyboard and hint actions all
        // answer with the original RPC option, even after a language switch.
        let review = match &dialog.method {
            UiMethod::Select { options, .. } => review_labels(raw_title, options, cx),
            _ => None,
        };
        let (title, current) = split_current(
            review
                .as_ref()
                .map_or(raw_title, |(title, _, _)| title.as_str()),
        );
        let title = if title.is_empty() {
            language::text(cx, "session.dialogs.choose")
        } else {
            title.to_string()
        };
        let progress = match &dialog.method {
            UiMethod::Select { title, .. } => self.questionnaire_progress(cx, title),
            _ => None,
        };
        let current_label = language::text(cx, "session.dialogs.current");

        let header = h_flex()
            .gap_2p5()
            .child(
                div()
                    .size(rems(28. / 16.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_lg()
                    .bg(ui::accent().opacity(0.12))
                    .child(Icon::new(icon).small().text_color(ui::accent())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(rems(14. / 16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ui::fg())
                    .child(title),
            )
            .when_some(current, |this, current| {
                this.child(
                    ui::chip(format!("{current_label} {current}"), ui::accent()).flex_shrink_0(),
                )
            });

        let mut hints: Vec<(&str, String, Option<KeyAction>)> = Vec::new();
        let body: AnyElement = match &dialog.method {
            UiMethod::Select { options, .. } => {
                let choose = options
                    .get(cursor.min(options.len().saturating_sub(1)))
                    .map(|o| KeyAction::Answer(UiAnswer::Value(o.clone())));
                hints = vec![
                    (
                        "↑↓",
                        language::text(cx, "session.dialogs.hint_navigate"),
                        None,
                    ),
                    (
                        "↵",
                        language::text(cx, "session.dialogs.hint_choose"),
                        choose,
                    ),
                    (
                        "esc",
                        language::text(cx, "session.dialogs.hint_cancel"),
                        Some(KeyAction::Answer(UiAnswer::Cancelled)),
                    ),
                ];
                let multi = options.iter().any(|o| checkbox_option(o).is_some());
                let mut rows = v_flex().w_full().gap_0p5();
                let mut actions = h_flex().gap_2().justify_end();
                let mut primary_used = false;
                for (i, option) in options.iter().enumerate() {
                    let value = option.clone();
                    let choose = cx.listener(move |this, _, window, cx| {
                        this.answer_dialog(UiAnswer::Value(value.clone()), window, cx)
                    });
                    let selected = i == cursor;
                    let checkbox = checkbox_option(option);
                    if multi && checkbox.is_none() {
                        // `Done` and friends of a multi-select are actions, not rows.
                        let primary = !primary_used;
                        primary_used = true;
                        actions = actions.child(
                            ActionButton::new(("dialog-action", i))
                                .small()
                                .when(primary, |b| b.primary())
                                .selected(selected)
                                .when(selected, |b| b.aria_active_descendant())
                                .label(option.clone())
                                .on_click(choose),
                        );
                        continue;
                    }
                    let label = match &review {
                        Some((_, labels, _)) => labels[i].clone(),
                        None => checkbox
                            .map_or(option.as_str(), |(_, rest)| rest)
                            .to_string(),
                    };
                    let is_current = match &review {
                        Some((_, _, Some(index))) => i == *index,
                        _ => current.is_some_and(|c| option_matches(option, c)),
                    };
                    rows = rows.child(
                        ui::option_row(("option", i), selected)
                            .debug_selector(move || format!("dialog-option-{i}"))
                            .aria_label(label.clone())
                            // Selected is what is checked (or in force); the
                            // keyboard's row is the active one.
                            .aria_selected(checkbox.map_or(is_current, |(checked, _)| checked))
                            .when(selected, |this| this.aria_active_descendant())
                            .when_some(checkbox, |this, (checked, _)| {
                                this.child(checkbox_box(checked))
                            })
                            .child(div().flex_1().min_w_0().child(label))
                            .when(is_current, |this| {
                                this.child(
                                    Icon::new(IconName::Check).xsmall().text_color(ui::accent()),
                                )
                            })
                            .when(i < 9, |this| this.child(ui::kbd(format!("{}", i + 1))))
                            .on_click(choose)
                            .test_support(),
                    );
                }
                v_flex()
                    .gap_2()
                    .child(rows)
                    .when(primary_used, |this| this.child(actions))
                    .into_any_element()
            }
            UiMethod::Confirm { message, .. } => {
                hints = vec![
                    (
                        "↵",
                        language::text(cx, "session.dialogs.hint_yes"),
                        Some(KeyAction::Answer(UiAnswer::Confirmed(true))),
                    ),
                    (
                        "n",
                        language::text(cx, "session.dialogs.hint_no"),
                        Some(KeyAction::Answer(UiAnswer::Confirmed(false))),
                    ),
                    (
                        "esc",
                        language::text(cx, "session.dialogs.hint_cancel"),
                        Some(KeyAction::Answer(UiAnswer::Cancelled)),
                    ),
                ];
                v_flex()
                    .gap_3()
                    .when(!message.is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(rems(13. / 16.))
                                .text_color(ui::muted())
                                .whitespace_normal()
                                .child(message.clone()),
                        )
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                ActionButton::new("confirm-yes")
                                    .primary()
                                    .small()
                                    .icon(Icon::new(IconName::Check))
                                    .label(language::text(cx, "session.dialogs.yes"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.answer_dialog(UiAnswer::Confirmed(true), window, cx)
                                    })),
                            )
                            .child(
                                ActionButton::new("confirm-no")
                                    .small()
                                    .label(language::text(cx, "session.dialogs.no"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.answer_dialog(UiAnswer::Confirmed(false), window, cx)
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            UiMethod::Input { .. } | UiMethod::Editor { .. } => {
                let editor = matches!(dialog.method, UiMethod::Editor { .. });
                hints = vec![
                    (
                        if editor {
                            ui::platform_shortcut("⌘↵", "Ctrl+↵")
                        } else {
                            "↵"
                        },
                        language::text(cx, "session.dialogs.hint_submit"),
                        Some(KeyAction::SubmitInput),
                    ),
                    (
                        "esc",
                        language::text(cx, "session.dialogs.hint_cancel"),
                        Some(KeyAction::Answer(UiAnswer::Cancelled)),
                    ),
                ];
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .w_full()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(ui::well())
                            .border_1()
                            .border_color(ui::border_strong())
                            .text_size(rems(13. / 16.))
                            .child(Textarea::new(&self.dialog_input).appearance(false)),
                    )
                    .child(
                        h_flex().justify_end().child(
                            ActionButton::new("dialog-submit")
                                .primary()
                                .small()
                                .label(language::text(cx, "session.dialogs.submit"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let value = this.dialog_input.read(cx).value().to_string();
                                    this.answer_dialog(UiAnswer::Value(value), window, cx)
                                })),
                        ),
                    )
                    .into_any_element()
            }
            _ => div().into_any_element(),
        };

        let waiting = self.extension.dialogs.len() - 1;
        let more_waiting = language::text(cx, "session.dialogs.more_waiting");
        let footer = h_flex()
            .flex_shrink_0()
            .gap_3()
            .pt_2()
            .border_t_1()
            .border_color(ui::border())
            .text_size(rems(11. / 16.))
            .text_color(ui::faint())
            .children(
                hints
                    .into_iter()
                    .enumerate()
                    .map(|(i, (key, what, action))| {
                        let cap = match action {
                            Some(action) => ui::key_button(("dialog-key", i), key)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.run_dialog_key(&action, window, cx)
                                }))
                                .into_any_element(),
                            None => ui::kbd(key).into_any_element(),
                        };
                        h_flex().gap_1().child(cap).child(what)
                    }),
            )
            .child(div().flex_1())
            .when(waiting > 0, |this| {
                this.child(ui::chip(format!("{waiting} {more_waiting}"), ui::warning()))
            })
            .child(
                ActionButton::new("dialog-cancel")
                    .debug_selector(|| "dialog-cancel".into())
                    .xsmall()
                    .label(language::text(cx, "session.dialogs.cancel"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.answer_dialog(UiAnswer::Cancelled, window, cx)
                    })),
            );

        let card = v_flex()
            .debug_selector(|| "extension-dialog".into())
            .min_h_0()
            .max_h_full()
            .w_full()
            .gap_3()
            .p_4()
            .rounded_2xl()
            .border_1()
            .border_color(ui::accent().opacity(0.45))
            .bg(ui::surface())
            .shadow_lg()
            .when_some(progress, |this, progress| {
                this.child(progress.flex_shrink_0())
            })
            .map(|card| match dialog.method {
                UiMethod::Select { .. } => card.child(
                    v_flex()
                        .id(SharedString::from(format!("dialog-content-{}", dialog.id)))
                        .min_h_0()
                        .scroll_y()
                        .gap_3()
                        .child(header)
                        .child(body),
                ),
                _ => card.child(header).child(body),
            })
            .child(footer);
        Some(
            ui::pop_in(
                ElementId::Name(format!("dialog-{}", dialog.id).into()),
                card,
            )
            .into_any_element(),
        )
    }

    /// A clicked footer key: the same answer its keystroke gives.
    fn run_dialog_key(&mut self, action: &KeyAction, window: &mut Window, cx: &mut Context<Self>) {
        let answer = match action {
            KeyAction::Answer(answer) => answer.clone(),
            KeyAction::SubmitInput => {
                UiAnswer::Value(self.dialog_input.read(cx).value().to_string())
            }
        };
        self.answer_dialog(answer, window, cx);
    }
}

/// What a clickable footer key of a dialog does.
enum KeyAction {
    Answer(UiAnswer),
    /// Submit the input/editor's text, like its submit button.
    SubmitInput,
}

impl SessionView {
    /// `Question 2 of 3` and the questionnaire's steps, when this Select is
    /// one question of the pending `ask_user_question` (its title is
    /// `"<header>: <question>"`). Multi-select rounds repeat the title, so
    /// they keep their step.
    fn questionnaire_progress(&self, cx: &App, title: &str) -> Option<Div> {
        let questionnaire = self.desktop.sections().questionnaire()?;
        let questions = &questionnaire.questions;
        let Step { index, total } = questionnaire::step(
            title,
            questions
                .iter()
                .map(|q| (q.header.as_deref(), q.question.as_str())),
        )?;
        let question_label = language::text(cx, "session.dialogs.question");
        let of_label = language::text(cx, "session.dialogs.question_of");
        let steps = questions.iter().enumerate().map(|(i, question)| {
            let header = question.header.as_deref().unwrap_or_default();
            let header = gentle_core::text::first_line(header, 16);
            let header = if header.is_empty() {
                format!("{question_label} {}", i + 1)
            } else {
                header
            };
            if i == index {
                // The current step keeps its room; the others yield first.
                return ui::chip(header, ui::accent())
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .font_weight(FontWeight::SEMIBOLD);
            }
            let done = i < index;
            h_flex()
                .min_w_0()
                .gap_1()
                .text_size(rems(10.5 / 16.))
                .text_color(if done { ui::muted() } else { ui::faint() })
                .when(done, |this| {
                    this.child(
                        Icon::new(IconName::Check)
                            .xsmall()
                            .flex_shrink_0()
                            .text_color(ui::success()),
                    )
                })
                .child(div().min_w_0().truncate().child(header))
        });
        Some(
            h_flex()
                .w_full()
                .min_w_0()
                .gap_3()
                .child(
                    div()
                        .flex_none()
                        .text_size(rems(11. / 16.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(ui::muted())
                        .child(format!("{question_label} {} {of_label} {total}", index + 1)),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .overflow_hidden()
                        .children(steps),
                ),
        )
    }
}

pub(super) fn checkbox_box(checked: bool) -> Div {
    div()
        .size(rems(1.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .border_1()
        .map(|this| {
            if checked {
                this.bg(ui::accent())
                    .border_color(ui::accent())
                    .child(Icon::new(IconName::Check).xsmall().text_color(ui::well()))
            } else {
                this.border_color(ui::border_strong()).bg(ui::well())
            }
        })
}

/// `ask_user_question` multi-select rows: `[x] label` / `[ ] label`.
fn checkbox_option(option: &str) -> Option<(bool, &str)> {
    [
        ("[x] ", true),
        ("[X] ", true),
        ("[ ] ", false),
        ("☑ ", true),
        ("☐ ", false),
    ]
    .into_iter()
    .find_map(|(prefix, checked)| option.strip_prefix(prefix).map(|rest| (checked, rest)))
}

/// `Persona (current: gentleman)` → (`Persona`, `gentleman`).
fn split_current(title: &str) -> (&str, Option<&str>) {
    if let Some(start) = title.rfind("(current: ")
        && title.ends_with(')')
    {
        let current = title[start + "(current: ".len()..title.len() - 1].trim();
        return (
            title[..start].trim_end(),
            Some(current).filter(|c| !c.is_empty()),
        );
    }
    (title, None)
}

fn option_matches(option: &str, current: &str) -> bool {
    let option = checkbox_option(option)
        .map_or(option, |(_, rest)| rest)
        .trim();
    option.eq_ignore_ascii_case(current)
        || option
            .get(..current.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(current))
            && option[current.len()..].starts_with([' ', '—', '-', '('])
}

/// Pi selects carry plain strings, not action IDs. Recognize only the known
/// host copy, never a position alone. Unknown versions display verbatim.
/// Gives the heading, the options' labels and, for the permission, which
/// option is in force.
fn review_labels(
    title: &str,
    options: &[String],
    cx: &App,
) -> Option<(String, Vec<String>, Option<usize>)> {
    let catalog = language::catalog();
    let wire = |key| catalog.text("en", key);
    let allow = "session.review.permission_allow";
    match options {
        [ask_value, allow_value]
            if ask_value == wire("session.review.permission_ask") && allow_value == wire(allow) =>
        {
            let (heading, rest) = title.split_once('\n')?;
            let root = heading.strip_prefix(wire("session.review.permission_title").strip_suffix("{}")?)?;
            let (current, detail) = rest.split_once('\n')?;
            if detail != wire("session.review.permission_scope") {
                return None;
            }
            let index = options.iter().position(|value| {
                current == wire("session.review.permission_current").replace("{}", value)
            })?;
            let labels = vec![
                language::text(cx, "session.review.permission_ask"),
                language::text(cx, "session.review.permission_allow"),
            ];
            let heading = [
                language::text(cx, "session.review.permission_title").replace("{}", root),
                language::text(cx, "session.review.permission_current").replace("{}", &labels[index]),
                language::text(cx, "session.review.permission_scope"),
            ].join("\n");
            Some((heading, labels, Some(index)))
        }
        [_, _, session] if title.contains("\nOwnership: The first two actions are provider-owned and apply only to this candidate. The third action is owned by the Pi host.") => {
            let effect = "session.review.permission_effect";
            if session != &format!("3. {}\n{}", wire(allow), wire(effect)) {
                return None;
            }
            let mut labels = options.to_vec();
            labels[2] = format!("3. {}\n{}", language::text(cx, allow), language::text(cx, effect));
            Some((title.to_owned(), labels, None))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{checkbox_option, language, option_matches, review_labels, split_current};
    use gpui_kit::TestAppContext;

    #[gpui::test]
    fn rdd_picker_uses_the_live_language_for_both_states(cx: &mut TestAppContext) {
        let options = [
            "Ask every time",
            "Always allow (this session and repository)",
        ]
        .map(String::from);
        let spanish = [
            "Preguntar siempre",
            "Autorizar siempre (esta sesión y este repositorio)",
        ];
        cx.update(|cx| {
            gpui_kit::init(cx);
            for (index, current) in options.iter().enumerate() {
                let title = format!("RDD review permission — C:\\repo\\prueba\nCurrent: {current}\nAllow eligible reviews without asking in this session, including sibling worktrees of this clone. Does not authorize delivery.");
                language::use_for_test("en", cx);
                let (heading, labels, in_force) = review_labels(&title, &options, cx).unwrap();
                assert_eq!(heading, title);
                assert_eq!(labels, options);
                assert_eq!(in_force, Some(index));
                language::use_for_test("es", cx);
                let (heading, labels, _) = review_labels(&title, &options, cx).unwrap();
                assert_eq!(labels, spanish);
                assert_eq!(heading, format!("Permiso de revisión de RDD — C:\\repo\\prueba\nActual: {}\nPermite las revisiones sin volver a preguntar en esta sesión, incluidos los demás árboles de trabajo de este clon. No autoriza la publicación de cambios.", spanish[index]));
                assert!(review_labels("Unrelated", &options, cx).is_none());
                assert!(review_labels(&title, &[options[1].clone(), options[0].clone()], cx).is_none());
            }
        });
    }

    #[gpui::test]
    fn rdd_consent_localizes_only_the_host_action(cx: &mut TestAppContext) {
        let title = "Review?\n\nOwnership: The first two actions are provider-owned and apply only to this candidate. The third action is owned by the Pi host.";
        let options = ["1. Review this change", "2. Skip this time", "3. Always allow (this session and repository)\nEffect: Reviews this change and allows later reviews in this session and repository; revoke anytime."].map(String::from);
        cx.update(|cx| {
            gpui_kit::init(cx);
            language::use_for_test("es", cx);
            let (heading, labels, _) = review_labels(title, &options, cx).unwrap();
            assert_eq!(heading, title);
            assert_eq!(labels[..2], options[..2]);
            assert_eq!(labels[2], "3. Autorizar siempre (esta sesión y este repositorio)\nEfecto: Revisa este cambio y permite futuras revisiones en esta sesión y este repositorio. Puedes revocar el permiso en cualquier momento.");
            assert!(review_labels("Unrelated", &options, cx).is_none());
            language::use_for_test("en", cx);
            assert_eq!(review_labels(title, &options, cx).unwrap().1, options);
        });
    }

    #[test]
    fn dialog_titles_expose_the_current_value() {
        assert_eq!(
            split_current("el Gentleman persona (current: gentleman)"),
            ("el Gentleman persona", Some("gentleman"))
        );
        assert_eq!(split_current("Pick one"), ("Pick one", None));
        assert!(option_matches("gentleman", "gentleman"));
        assert!(option_matches("Gentleman — formal", "gentleman"));
        assert!(!option_matches("gentlemanly", "gentleman"));
    }

    #[test]
    fn multi_select_options_are_checkboxes() {
        assert_eq!(checkbox_option("[x] Rust"), Some((true, "Rust")));
        assert_eq!(checkbox_option("[ ] Go"), Some((false, "Go")));
        assert_eq!(checkbox_option("Done"), None);
    }
}
