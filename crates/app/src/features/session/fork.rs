//! Native /fork selector. The backend supplies stable entry ids rather
//! than the transcript's display indexes.

use crate::shared::button::ActionButton;
use std::path::PathBuf;
use std::time::Duration;

use gentle_core::sessions::fork::{ForkMessage, candidates};
use gpui_kit::assets::IconName;
use gpui_kit::base::A11yDisabledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::json;

use super::{SessionEvent, SessionView};
use crate::shared::ui::ScrollArea as _;
use crate::shared::{language, ui};

pub(crate) struct ForkEvent;

pub(crate) struct ForkView {
    session: Entity<SessionView>,
    conversation: u64,
    original: Option<PathBuf>,
    title: String,
    filter: Entity<InputState>,
    messages: Vec<ForkMessage>,
    selected: Option<String>,
    loading: bool,
    creating: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ForkEvent> for ForkView {}

impl ForkView {
    pub(crate) fn new(
        session: Entity<SessionView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let agent = session.read(cx);
        let (conversation, original, title) =
            (agent.conversation(), agent.session_file(), agent.title());
        let filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder(language::text(cx, "session.fork.search"))
        });
        let subscriptions = vec![
            cx.subscribe_in(
                &filter,
                window,
                |this: &mut Self, _, event: &InputEvent, _, cx| {
                    let query = this.filter.read(cx).value().trim().to_string();
                    if this.selected.as_ref().is_some_and(|id| {
                        !this
                            .messages
                            .iter()
                            .any(|row| &row.entry_id == id && row.matches(&query))
                    }) {
                        this.selected = None;
                    }
                    if matches!(event, InputEvent::PressEnter { .. })
                        && !this.creating
                        && this.selected.is_none()
                    {
                        this.selected = this
                            .messages
                            .iter()
                            .rev()
                            .find(|row| row.matches(&query))
                            .map(|row| row.entry_id.clone());
                    }
                    cx.notify();
                },
            ),
            cx.observe(&session, |this, _, cx| {
                if this.creating && !this.session.read(cx).local_backend_up() {
                    this.creating = false;
                    this.messages.clear();
                    this.selected = None;
                    this.error = Some(language::text(cx, "session.fork.backend_gone"));
                    cx.notify();
                }
            }),
        ];
        filter.update(cx, |state, cx| state.focus(window, cx));
        Self {
            session,
            conversation,
            original,
            title,
            filter,
            messages: Vec::new(),
            selected: None,
            loading: false,
            creating: false,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn is_for(&self, session: &Entity<SessionView>) -> bool {
        &self.session == session
    }

    pub(crate) fn load(&mut self, cx: &mut Context<Self>) {
        if self.original.is_none() {
            self.error = Some(language::text(cx, "session.fork.needs_saved"));
            cx.notify();
            return;
        }
        self.loading = true;
        let target = cx.entity().downgrade();
        let conversation = self.conversation;
        let original = self.original.clone();
        let sent = self.session.update(cx, |agent, cx| {
            if !agent.local_backend_up() || agent.fork_pending {
                return false;
            }
            agent.request(
                json!({"type": "get_fork_messages"}),
                cx,
                move |agent, result, cx| {
                    let changed = language::text(cx, "session.fork.conversation_changed");
                    let invalid = language::text(cx, "session.fork.invalid_response");
                    let result = if agent.conversation() != conversation
                        || agent.session_file() != original
                    {
                        Err(changed)
                    } else {
                        result
                            .map_err(|error| format!("{error:#}"))
                            .and_then(|data| candidates(&data).ok_or(invalid))
                    };
                    let _ = target.update(cx, |view, cx| {
                        if !view.loading {
                            return;
                        }
                        view.loading = false;
                        match result {
                            Ok(messages) => view.messages = messages,
                            Err(error) => view.error = Some(error),
                        }
                        cx.notify();
                    });
                },
            );
            true
        });
        if !sent {
            self.loading = false;
            self.error = Some(language::text(cx, "session.fork.not_ready"));
        } else {
            let no_response = language::text(cx, "session.fork.no_response");
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(15))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    if view.loading {
                        view.loading = false;
                        view.error = Some(no_response);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        if self.creating || self.loading {
            return;
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        if !self.messages.iter().any(|row| row.entry_id == id) {
            return;
        }
        let Some(original) = self.original.clone() else {
            return;
        };
        let conversation = self.conversation;
        let target = cx.entity().downgrade();
        self.error = None;
        let started = self.session.update(cx, |agent, cx| {
            if agent.conversation() != conversation
                || agent.session_file().as_ref() != Some(&original)
            {
                return Err(language::text(cx, "session.fork.conversation_changed"));
            }
            if !agent.local_backend_up()
                || agent.fork_pending
                || agent.stoppable()
                || agent.usage.compacting
                || agent.needs_you()
            {
                return Err(language::text(cx, "session.fork.wait_idle"));
            }
            if !agent.composer.read(cx).value().trim().is_empty()
                || !agent.attachments.is_empty()
                || !agent.files.is_empty()
                || !agent.pasted.is_empty()
            {
                return Err(language::text(cx, "session.fork.clear_draft"));
            }
            agent.fork_pending = true;
            agent.conversation += 1;
            agent.request(
                json!({"type": "fork", "entryId": id}),
                cx,
                move |agent, result, cx| {
                    agent.fork_pending = false;
                    let response = match result {
                        Ok(data) if data["cancelled"].as_bool() == Some(false) => Ok(data),
                        Ok(_) => Err(language::text(cx, "session.fork.cancelled")),
                        Err(error) => Err(format!("{error:#}")),
                    };
                    match response {
                        Ok(data) => {
                            let text = data["text"].as_str().unwrap_or_default().to_owned();
                            agent.reset_conversation();
                            agent.session_file = None;
                            agent.reset_desktop_channel();
                            agent.refresh_state(cx);
                            agent.in_window(cx, move |agent, window, cx| {
                                if agent.conversation() == conversation + 1
                                    && agent.composer.read(cx).value().is_empty()
                                {
                                    agent.composer.update(cx, |state, cx| {
                                        state.set_value(text, window, cx);
                                    });
                                }
                            });
                            cx.emit(SessionEvent::ForkCreated { original });
                        }
                        Err(error) => {
                            agent.conversation = conversation;
                            agent.note(error.clone(), cx);
                            let _ = target.update(cx, |view, cx| {
                                view.creating = false;
                                view.error = Some(error);
                                cx.notify();
                            });
                        }
                    }
                },
            );
            Ok(())
        });
        match started {
            Ok(()) => self.creating = true,
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    fn render_messages(&self, cx: &mut Context<Self>) -> Div {
        let query = self.filter.read(cx).value().trim().to_string();
        let creating = self.creating;
        let reading = language::text(cx, "session.fork.reading");
        let no_messages = language::text(cx, "session.fork.no_messages");
        let no_match = language::text(cx, "session.fork.no_match");
        let message = language::text(cx, "session.fork.message");
        let mut list = v_flex().gap_1();
        if self.loading {
            return list.child(
                h_flex()
                    .py_8()
                    .justify_center()
                    .gap_2()
                    .text_sm()
                    .text_color(ui::muted())
                    .child(Spinner::new().small().color(ui::accent()))
                    .child(reading),
            );
        }
        let matching: Vec<_> = self
            .messages
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, row)| row.matches(&query))
            .collect();
        if matching.is_empty() {
            return list.child(
                v_flex()
                    .py_8()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(IconName::MessageSquare).text_color(ui::faint()))
                    .child(div().text_sm().text_color(ui::muted()).child(
                        if self.messages.is_empty() {
                            no_messages
                        } else {
                            no_match
                        },
                    )),
            );
        }
        list = list.children(matching.into_iter().map(|(index, row)| {
            let id = row.entry_id.clone();
            let selected = self.selected.as_ref() == Some(&id);
            let preview = SharedString::from(row.preview());
            h_flex()
                .id(("fork-message", index))
                .debug_selector(move || format!("fork-message-{index}"))
                .role(Role::ListBoxOption)
                .aria_label(format!("{message} {}", index + 1))
                .aria_selected(selected)
                .aria_description(preview.clone())
                .min_w_0()
                .gap_3()
                .px_3()
                .py_2()
                .rounded_lg()
                .when(selected, |d| d.bg(ui::raised()))
                .when(!selected && !creating, |d| {
                    d.hover(|d| d.bg(ui::surface_hover()))
                })
                .when(!creating, |d| {
                    d.cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected = Some(id.clone());
                            cx.notify();
                        }))
                })
                .child(
                    Icon::new(IconName::MessageSquare)
                        .small()
                        .text_color(ui::muted()),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(format!("{message} {}", index + 1)),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(ui::fg())
                                .min_w_0()
                                .whitespace_normal()
                                .child(preview),
                        ),
                )
                .when(selected, |d| {
                    d.child(Icon::new(IconName::Check).small().text_color(ui::success()))
                })
                .test_support()
                .a11y_disabled(creating)
        }));
        list
    }
}

impl Render for ForkView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.filter.read(cx).value().trim().to_string();
        let count = self
            .messages
            .iter()
            .filter(|row| row.matches(&query))
            .count();
        let creating = self.creating;
        let heading = language::text(cx, "session.fork.title");
        let hint = language::text(cx, "session.fork.hint");
        let creating_label = language::text(cx, "session.fork.creating");
        let count_label = if count == 1 {
            language::text(cx, "session.fork.message_count.one")
        } else {
            language::text(cx, "session.fork.message_count.other")
        };
        let close = language::text(cx, "session.fork.close");
        let cancel = language::text(cx, "session.fork.cancel");
        let create = language::text(cx, "session.fork.create");
        let list = self.render_messages(cx);
        let (backdrop, panel) = ui::workspace_screen(Some(640.));
        backdrop.occlude().child(ui::pop_in(
            "fork-screen",
            panel
                .w_full()
                .max_w(rems(640. / 16.))
                .child(
                    ui::screen_header()
                        .child(
                            Icon::new(IconName::GitBranch)
                                .small()
                                .text_color(ui::muted()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ui::fg())
                                .child(heading),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(self.title.clone()),
                        )
                        .child(
                            ActionButton::new("fork-close")
                                .aria_label(language::text(cx, "session.fork.close"))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::X))
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(ForkEvent))),
                        ),
                )
                .child(
                    v_flex()
                        .px_4()
                        .pt_4()
                        .pb_2()
                        .gap_2()
                        .child(
                            ui::field()
                                .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
                                .child(Input::new(&self.filter).appearance(false).small()),
                        )
                        .child(div().text_xs().text_color(ui::muted()).child(hint))
                        .when_some(self.error.clone(), |d, error| {
                            d.child(div().text_sm().text_color(ui::danger()).child(error))
                        }),
                )
                .child(
                    div()
                        .id("fork-messages")
                        .flex_1()
                        .min_h_0()
                        .max_h(rems(340. / 16.))
                        .scroll_y()
                        .px_4()
                        .pb_3()
                        .child(list),
                )
                .child(
                    h_flex()
                        .px_4()
                        .py_3()
                        .gap_2()
                        .border_t_1()
                        .border_color(ui::border())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(if creating {
                                    creating_label
                                } else {
                                    format!("{count} {count_label}")
                                }),
                        )
                        .child(
                            ActionButton::new("fork-cancel")
                                .small()
                                .label(if creating { close } else { cancel })
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(ForkEvent))),
                        )
                        .child(
                            ActionButton::new("fork-create")
                                .primary()
                                .small()
                                .icon(Icon::new(IconName::GitBranch))
                                .label(create)
                                .loading(creating)
                                .disabled(creating || self.loading || self.selected.is_none())
                                .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                        ),
                ),
        ))
    }
}
