//! Screen chrome (`Render`) plus the badge and notice shared by the views.

use crate::shared::button::ActionButton;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Mode, ProvidersEvent, ProvidersView};
use crate::shared::language;
use crate::shared::ui;
use crate::shared::ui::ScrollArea as _;

/// Rounded initial badge for a provider.
pub(super) fn badge(name: &str, signed_in: bool) -> Div {
    let initial = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .unwrap_or('?')
        .to_uppercase()
        .to_string();
    let color = if signed_in {
        ui::success()
    } else {
        ui::petal()
    };
    div()
        .flex_shrink_0()
        .size(rems(30. / 16.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_lg()
        .bg(color.opacity(0.12))
        .border_1()
        .border_color(color.opacity(0.25))
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(initial)
}

/// Inline status message with a leading icon.
pub(super) fn notice(icon: IconName, color: Hsla, text: String) -> Div {
    h_flex()
        .items_start()
        .gap_2()
        .px_3()
        .py_2()
        .rounded_lg()
        .bg(color.opacity(0.08))
        .border_1()
        .border_color(color.opacity(0.22))
        .child(Icon::new(icon).small().text_color(color).mt_0p5())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .text_color(color)
                .child(text),
        )
}

impl ProvidersView {
    /// The header's line: whose credentials these are.
    pub(crate) fn hint(&self, cx: &App) -> String {
        match (self.mode, &self.machine) {
            (Mode::Logout, None) => language::text(cx, "providers.header.logout_hint"),
            (_, None) => language::text(cx, "providers.header.hint"),
            (Mode::Logout, Some((machine, _))) => {
                language::text(cx, "providers.header.machine_logout_hint")
                    .replace("{}", &machine.name)
            }
            (_, Some((machine, _))) => {
                language::text(cx, "providers.header.machine_hint").replace("{}", &machine.name)
            }
        }
    }

    /// Why it can't sign in on the other machine, when it can't.
    #[cfg(test)]
    pub(crate) fn machine_refusal(&self) -> Option<&str> {
        self.machine.as_ref()?.1.as_deref()
    }
}

impl Render for ProvidersView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let listing = self.flow.is_none()
            && self.pending_logout.is_none()
            && !(self.error.is_some() && self.helper.is_none());
        let refused = self
            .machine
            .as_ref()
            .and_then(|(machine, why)| Some((machine, why.as_ref()?)));
        let body: AnyElement = if let Some((machine, why)) = refused {
            let open = crate::features::remote::OpenTerminal {
                machine: machine.fingerprint.clone(),
                name: machine.name.clone(),
                cwd: "~".into(),
            };
            v_flex()
                .gap_3()
                .child(notice(IconName::SquareTerminal, ui::accent(), why.clone()))
                .child(
                    h_flex().child(
                        ActionButton::new("providers-machine-terminal")
                            .debug_selector(|| "providers-machine-terminal".into())
                            .primary()
                            .small()
                            .icon(Icon::new(IconName::SquareTerminal))
                            .label(format!(
                                "{} {}",
                                language::text(cx, "providers.remote.open_terminal_prefix"),
                                machine.name
                            ))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ProvidersEvent::MachineTerminal(open.clone()))
                            })),
                    ),
                )
                .into_any_element()
        } else if let Some((cwd, label)) = &self.remote {
            let (cwd, label) = (cwd.clone(), label.clone());
            let command = if self.mode == Mode::Logout {
                "/logout"
            } else {
                "/login"
            };
            let message = if self.mode == Mode::Manage {
                format!(
                    "{} {label}{} {label}{}",
                    language::text(cx, "providers.remote.agents_run_on"),
                    language::text(cx, "providers.remote.agents_sign_in_there"),
                    language::text(cx, "providers.remote.login_suffix"),
                )
            } else {
                format!(
                    "{} {label}{} {label}{} {command}{}",
                    language::text(cx, "providers.remote.this_agent_runs_on"),
                    language::text(cx, "providers.remote.open_shell_on"),
                    language::text(cx, "providers.remote.and_run"),
                    language::text(cx, "providers.remote.logout_suffix"),
                )
            };
            let open_terminal = format!(
                "{} {label}",
                language::text(cx, "providers.remote.open_terminal_prefix")
            );
            v_flex()
                .gap_3()
                .child(notice(IconName::SquareTerminal, ui::accent(), message))
                // The existing terminal launcher uses the current saved backend.
                // A slash command may concern an older, differently bound agent.
                .when(self.mode == Mode::Manage, |d| {
                    d.child(
                        h_flex().child(
                            ActionButton::new("providers-remote-login")
                                .primary()
                                .small()
                                .icon(Icon::new(IconName::SquareTerminal))
                                .label(open_terminal)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(ProvidersEvent::Terminal(
                                        cwd.clone(),
                                        "gentle-shell".to_string(),
                                    ))
                                })),
                        ),
                    )
                })
                .into_any_element()
        } else if let Some(error) = &self.error
            && self.helper.is_none()
        {
            notice(IconName::CircleAlert, ui::danger(), error.clone()).into_any_element()
        } else if let Some(provider) = &self.pending_logout {
            v_flex()
                .gap_3()
                .child(notice(
                    IconName::LogOut,
                    ui::danger(),
                    format!(
                        "{} {}?{}",
                        language::text(cx, "providers.logout.title_prefix"),
                        provider.name,
                        match &self.machine {
                            Some((machine, _)) =>
                                language::text(cx, "providers.logout.why_machine")
                                    .replace("{}", &machine.name),
                            None => language::text(cx, "providers.logout.why"),
                        },
                    ),
                ))
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1())
                        .child(
                            ActionButton::new("cancel-provider-logout")
                                .small()
                                .label(language::text(cx, "providers.cancel"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pending_logout = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            ActionButton::new("confirm-provider-logout")
                                .primary()
                                .small()
                                .label(language::text(cx, "providers.sign_out"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirm_logout(cx);
                                })),
                        ),
                )
                .into_any_element()
        } else if let Some(flow) = &self.flow {
            self.render_flow(flow, cx).into_any_element()
        } else if self.providers.is_empty() {
            h_flex()
                .py_8()
                .justify_center()
                .gap_2()
                .text_sm()
                .text_color(ui::muted())
                .child(Spinner::new().small().color(ui::accent()))
                .child(language::text(cx, "providers.loading"))
                .into_any_element()
        } else {
            self.render_list(cx).into_any_element()
        };
        let flow_finished = self.flow.as_ref().map(|f| f.finished.is_some());
        let (backdrop, panel) = ui::workspace_screen(Some(640.));
        backdrop
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_option_key))
            .on_action(cx.listener(Self::on_close_overlay))
            .child(ui::pop_in(
                "providers-screen",
                panel
                    .w_full()
                    .max_w(rems(640. / 16.))
                    .child(
                        ui::screen_header()
                            .child(
                                Icon::new(IconName::KeyRound)
                                    .small()
                                    .text_color(ui::muted()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(ui::fg())
                                    .child(match self.mode {
                                        Mode::Manage => language::text(cx, "providers.title"),
                                        Mode::Login => language::text(cx, "providers.sign_in"),
                                        Mode::Logout => language::text(cx, "providers.sign_out"),
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(ui::muted())
                                    .child(self.hint(cx)),
                            )
                            .child(
                                ActionButton::new("providers-close")
                                    .aria_label(language::text(cx, "ui.close"))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::X))
                                    .on_click(
                                        cx.listener(|_, _, _, cx| cx.emit(ProvidersEvent::Close)),
                                    ),
                            ),
                    )
                    .when(listing && !self.providers.is_empty(), |d| {
                        d.child(
                            div().px_4().pt_4().pb_1().child(
                                ui::field()
                                    .child(
                                        Icon::new(IconName::Search).small().text_color(ui::faint()),
                                    )
                                    .child(Input::new(&self.filter).appearance(false).small()),
                            ),
                        )
                    })
                    .child(
                        div()
                            .id("providers-body")
                            .flex_1()
                            .min_h_0()
                            .scroll_y()
                            .p_4()
                            .child(body),
                    )
                    .when_some(flow_finished, |d, finished| {
                        d.child(
                            h_flex()
                                .px_4()
                                .py_3()
                                .gap_2()
                                .border_t_1()
                                .border_color(ui::border())
                                .child(div().flex_1())
                                .child(
                                    ActionButton::new("flow-back")
                                        .small()
                                        .icon(Icon::new(if finished {
                                            IconName::ArrowLeft
                                        } else {
                                            IconName::X
                                        }))
                                        .label(if finished {
                                            language::text(cx, "providers.back")
                                        } else {
                                            language::text(cx, "providers.cancel")
                                        })
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.cancel_flow(cx)),
                                        ),
                                ),
                        )
                    }),
            ))
    }
}
