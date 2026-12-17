//! Render: the hero, the grouped checklist rows with their install log, the
//! footer (or the embedded bar in Configuration) and the pixel rose.

use crate::shared::button::ActionButton;
use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::checks::{Tone, all_set, install_plan, is_ok, log_text, required_ok, status_text, tone};
use super::{Mode, OnboardingEvent, OnboardingView};
use crate::features::setup::{Check, Fix, Need, Status};
use crate::shared::banner::pixel_rose;
use crate::shared::language;
use crate::shared::ui;
use crate::shared::ui::ScrollArea as _;

/// Install output lines a running row shows.
const LOG_LINES: usize = 8;
/// Tallest the log grows (px at 100 %) before it scrolls.
const LOG_MAX_HEIGHT: f32 = 200.;

impl OnboardingView {
    fn render_hero(&self, cx: &App) -> Div {
        let checks = self.checks.as_deref();
        let done = checks.is_some_and(all_set);
        let (title, line) = match checks {
            None => (
                "onboarding.hero.welcome_title",
                "onboarding.hero.welcome_line",
            ),
            Some(checks) if !required_ok(checks) => {
                ("onboarding.hero.setup_title", "onboarding.hero.setup_line")
            }
            Some(_) if done => ("onboarding.hero.set_title", "onboarding.hero.set_line"),
            Some(_) if self.first_run => (
                "onboarding.hero.welcome_title",
                "onboarding.hero.ready_line",
            ),
            Some(_) => (
                "onboarding.hero.embedded_title",
                "onboarding.hero.ready_line",
            ),
        };
        let rose_size = if done { 88. } else { 56. };
        let mark = div().flex().justify_center().child(pixel_rose(
            rose_size,
            if done { ui::success() } else { ui::petal() },
        ));
        v_flex()
            .items_center()
            .gap_2()
            .px_8()
            .pt_8()
            .pb_4()
            .child(if done {
                // A new id when the state flips, so the rose blooms again.
                ui::pop_in("onboarding-rose-done", mark).into_any_element()
            } else {
                ui::pop_in("onboarding-rose", mark).into_any_element()
            })
            .child(
                div()
                    .pt_2()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ui::fg())
                    .child(language::text(cx, title)),
            )
            .child(
                div()
                    .max_w(rems(520. / 16.))
                    .text_sm()
                    .text_center()
                    .text_color(ui::muted())
                    .child(language::text(cx, line)),
            )
            .child(
                h_flex()
                    .pt_1()
                    .gap_2()
                    .when_some(self.platform.clone(), |d, platform| {
                        d.child(ui::chip(platform, ui::petal()))
                    })
                    .when(self.checking && self.checks.is_some(), |d| {
                        d.child(
                            h_flex()
                                .gap_1p5()
                                .text_xs()
                                .text_color(ui::faint())
                                .child(Spinner::new().xsmall().color(ui::faint()))
                                .child(language::text(cx, "onboarding.checking_again")),
                        )
                    }),
            )
    }

    fn render_row(&self, check: &Check, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let mine = self.in_progress(check.id);
        let tone = tone(check);
        let color = match tone {
            Tone::Good => ui::success(),
            Tone::Warn => ui::warning(),
            Tone::Bad => ui::danger(),
        };
        let icon = if mine {
            Spinner::new().small().color(ui::petal()).into_any_element()
        } else {
            Icon::new(match tone {
                Tone::Good => IconName::CircleCheck,
                Tone::Warn => IconName::TriangleAlert,
                Tone::Bad => IconName::CircleX,
            })
            .small()
            .text_color(color)
            .into_any_element()
        };
        let label = language::text(cx, self.chip_label(check));
        let action = self.render_action(check, index, cx);
        let log = self
            .render_log(check, LOG_LINES, cx)
            .map(|log| log.ml(rems(32. / 16.)));
        let row = v_flex()
            .gap_2()
            .px_3()
            .py_2p5()
            .rounded(rems(ui::ISLAND_ROW / 16.))
            .when(tone == Tone::Good, |d| d.bg(ui::success().opacity(0.08)))
            .when(mine, |d| d.bg(ui::petal().opacity(0.06)))
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .flex_none()
                            .size_5()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(ui::fg())
                                            .child(language::text(cx, check.title)),
                                    )
                                    .child(ui::chip(label, if mine { ui::petal() } else { color })),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(ui::muted())
                                    .child(language::text(cx, check.summary)),
                            )
                            .child(
                                div()
                                    .text_size(ui::code_rems(12.))
                                    .font_family(ui::mono())
                                    .text_color(ui::faint())
                                    .truncate()
                                    .child(status_text(&check.status).to_string()),
                            ),
                    )
                    .children(action),
            )
            .children(log);
        // Keyed by tone too, so a row that turns green settles in again.
        ui::appear(
            ElementId::Name(format!("onboarding-row-{index}-{tone:?}").into()),
            row,
        )
        .into_any_element()
    }

    /// The key of the chip `check` wears: Installing while its install runs,
    /// Checking while the look after it does, else its status.
    pub(super) fn chip_label(&self, check: &Check) -> &'static str {
        if self.installing == Some(check.id) {
            "onboarding.chip.installing"
        } else if self.rechecking == Some(check.id) {
            "onboarding.chip.checking"
        } else {
            match check.status {
                Status::Ok(_) => "onboarding.chip.ready",
                Status::Missing(_) => "onboarding.chip.missing",
                Status::Outdated(_) => "onboarding.chip.outdated",
                Status::Failed(_) => "onboarding.chip.failed",
            }
        }
    }

    /// `check`'s install output and its failure, while it installs (until
    /// the look after it lands) or after it failed; `None` otherwise.
    /// Running, it shows the tail (`lines` at most); failed, all of it,
    /// scrolled to the end, with "Copy log". Lines wrap: an error's cause
    /// often sits at the end of a long one.
    pub(super) fn render_log(&self, check: &Check, lines: usize, cx: &App) -> Option<Div> {
        let mine = self.in_progress(check.id);
        let failure = self
            .failure
            .as_ref()
            .filter(|(failed, _)| *failed == check.id)
            .map(|(_, message)| message.clone());
        let show_log = self.log_for == Some(check.id) && (mine || failure.is_some());
        show_log.then(|| {
            let start = if failure.is_some() {
                0
            } else {
                self.log.len().saturating_sub(lines)
            };
            let copy = failure.as_deref().map(|message| {
                let text = log_text(&self.log, message);
                ActionButton::new("onboarding-log-copy")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::Copy))
                    .label(language::text(cx, "onboarding.log.copy"))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    })
            });
            let log = v_flex()
                .px_3()
                .py_2()
                .gap_0p5()
                .rounded_lg()
                .bg(ui::well())
                .font_family(ui::mono())
                .text_size(ui::code_rems(12.))
                .when(self.log.is_empty() && mine, |d| {
                    d.child(
                        div()
                            .text_color(ui::faint())
                            .child(language::text(cx, "onboarding.log.starting")),
                    )
                })
                .when(start < self.log.len(), |d| {
                    d.child(
                        div()
                            .relative()
                            .child(
                                v_flex()
                                    .id("onboarding-log")
                                    .max_h(rems(LOG_MAX_HEIGHT / 16.))
                                    .overflow_y_scroll()
                                    .track_scroll(&self.log_scroll)
                                    .gap_0p5()
                                    .children(self.log[start..].iter().map(|line| {
                                        div().text_color(ui::muted()).child(line.clone())
                                    })),
                            )
                            .vertical_scrollbar(&self.log_scroll),
                    )
                })
                .when_some(failure, |d, message| {
                    d.child(div().text_color(ui::danger()).child(message))
                });
            v_flex()
                .gap_1()
                .child(log)
                .when_some(copy, |d, copy| d.child(h_flex().justify_end().child(copy)))
        })
    }

    /// What fixes `check`: Install/Update/Retry, Open terminal, or Sign in.
    /// `None` when it's done or nothing here can fix it.
    pub(super) fn render_action(
        &self,
        check: &Check,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Option<ActionButton> {
        let busy = self.busy();
        let mine = self.in_progress(check.id);
        let id = check.id;
        (!is_ok(check))
            .then(|| match &check.fix {
                Fix::Auto => {
                    let failed = matches!(check.status, Status::Failed(_));
                    let button = ActionButton::new(("onboarding-install", index))
                        .small()
                        .icon(Icon::new(if failed {
                            IconName::RefreshCw
                        } else {
                            IconName::ArrowDown
                        }))
                        .label(language::text(
                            cx,
                            match check.status {
                                Status::Failed(_) => "onboarding.action.retry",
                                Status::Outdated(_) => "onboarding.action.update",
                                _ => "onboarding.action.install",
                            },
                        ))
                        .debug_selector(move || format!("onboarding-install-{index}"))
                        .loading(mine)
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if failed {
                                this.retry(id, cx);
                            } else {
                                this.install(id, cx);
                            }
                        }));
                    Some(if check.need == Need::Required {
                        button.primary()
                    } else {
                        button.secondary()
                    })
                }
                Fix::Terminal(command) => {
                    let command = command.clone();
                    Some(
                        ActionButton::new(("onboarding-terminal", index))
                            .small()
                            .icon(Icon::new(IconName::SquareTerminal))
                            .label(language::text(cx, "onboarding.action.terminal"))
                            .tooltip(command.clone())
                            .disabled(busy)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(OnboardingEvent::Terminal(command.clone()))
                            })),
                    )
                }
                Fix::SignIn => Some(
                    ActionButton::new(("onboarding-sign-in", index))
                        .small()
                        .primary()
                        .icon(Icon::new(IconName::KeyRound))
                        .label(language::text(cx, "onboarding.action.sign_in"))
                        .disabled(busy)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(OnboardingEvent::SignIn))),
                ),
                Fix::None => None,
            })
            .flatten()
    }

    fn render_checks(&self, checks: &[Check], cx: &mut Context<Self>) -> Div {
        let mut column = v_flex()
            .gap_5()
            .when(self.mode == Mode::Screen, |column| column.px_6().pb_2());
        let mut index = 0;
        for (need, label) in [
            (Need::Required, "onboarding.group.required"),
            (Need::Recommended, "onboarding.group.recommended"),
        ] {
            let group: Vec<&Check> = checks.iter().filter(|c| c.need == need).collect();
            if group.is_empty() {
                continue;
            }
            let rows: Vec<AnyElement> = group
                .into_iter()
                .map(|check| {
                    index += 1;
                    self.render_row(check, index, cx)
                })
                .collect();
            column = column.child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .px_1()
                            .child(ui::section_label(language::text(cx, label))),
                    )
                    .child(
                        ui::island(cx)
                            .p(rems(6. / 16.))
                            .child(v_flex().gap_1().children(rows)),
                    ),
            );
        }
        column
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.busy();
        let checks = self.checks.as_deref();
        let ready = checks.is_some_and(required_ok);
        let plan = checks.map(install_plan).unwrap_or_default();
        h_flex()
            .px_6()
            .py_4()
            .gap_2()
            .child(
                ActionButton::new("onboarding-recheck")
                    .small()
                    .icon(Icon::new(IconName::RefreshCw))
                    .label(language::text(cx, "onboarding.footer.check_again"))
                    .loading(self.checking)
                    .disabled(busy || self.checking)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .child(div().flex_1())
            .when(!ready, |d| {
                d.child(
                    ActionButton::new("onboarding-skip")
                        .small()
                        .label(language::text(cx, "onboarding.footer.skip"))
                        .disabled(busy)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(OnboardingEvent::Close))),
                )
            })
            .when(!plan.is_empty() || busy, |d| {
                d.child(
                    ActionButton::new("onboarding-install-all")
                        .small()
                        .primary()
                        .icon(Icon::new(IconName::ArrowDown))
                        .label(language::text(
                            cx,
                            if busy {
                                "onboarding.footer.installing"
                            } else {
                                "onboarding.footer.install_everything"
                            },
                        ))
                        .loading(busy)
                        .disabled(busy || self.checking)
                        .on_click(cx.listener(|this, _, _, cx| this.install_all(cx))),
                )
            })
            .child({
                let button = ActionButton::new("onboarding-continue")
                    .small()
                    .icon(Icon::new(IconName::ArrowRight))
                    .label(language::text(cx, "onboarding.footer.continue"))
                    .disabled(busy || !ready)
                    .on_click(cx.listener(|this, _, _, cx| this.finish(cx)));
                if plan.is_empty() && !busy {
                    button.primary()
                } else {
                    button.secondary()
                }
            })
    }

    /// Configuration's header for the embedded checklist: the platform, then
    /// Check again and Install everything.
    fn render_embedded_bar(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.busy();
        let plan = self.checks.as_deref().map(install_plan).unwrap_or_default();
        h_flex()
            .pb_3()
            .gap_2()
            .items_center()
            .when_some(self.platform.clone(), |d, platform| {
                d.child(ui::chip(platform, ui::muted()).border_0().rounded_full())
            })
            .child(div().flex_1())
            .child(
                ActionButton::new("setup-recheck")
                    .small()
                    .icon(Icon::new(IconName::RefreshCw))
                    .label(language::text(cx, "onboarding.footer.check_again"))
                    .loading(self.checking)
                    .disabled(busy || self.checking)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .when(!plan.is_empty() || busy, |d| {
                d.child(
                    ActionButton::new("setup-install-all")
                        .small()
                        .primary()
                        .icon(Icon::new(IconName::ArrowDown))
                        .label(language::text(
                            cx,
                            if busy {
                                "onboarding.footer.installing"
                            } else {
                                "onboarding.footer.install_everything"
                            },
                        ))
                        .loading(busy)
                        .disabled(busy || self.checking)
                        .on_click(cx.listener(|this, _, _, cx| this.install_all(cx))),
                )
            })
    }
}

impl Render for OnboardingView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.mode == Mode::Sequence {
            return self.render_sequence(cx).into_any_element();
        }
        let body: AnyElement = match &self.checks {
            None => h_flex()
                .py_8()
                .justify_center()
                .gap_2()
                .text_sm()
                .text_color(ui::muted())
                .child(Spinner::new().small().color(ui::petal()))
                .child(language::text(cx, "onboarding.looking"))
                .into_any_element(),
            Some(checks) => self.render_checks(checks, cx).into_any_element(),
        };
        let busy = self.busy();
        if self.mode == Mode::Embedded {
            return v_flex()
                .w_full()
                .child(self.render_embedded_bar(cx))
                .child(body)
                .into_any_element();
        }
        let (backdrop, panel) = ui::screen(Some(720.));
        backdrop
            .occlude()
            .child(ui::pop_in(
                "onboarding-screen",
                panel
                    .w_full()
                    .max_w(rems(720. / 16.))
                    .relative()
                    .child(
                        div()
                            .id("onboarding-body")
                            .flex_1()
                            .min_h_0()
                            .scroll_y()
                            .child(self.render_hero(cx))
                            .child(body),
                    )
                    .child(self.render_footer(cx))
                    .child(
                        h_flex().absolute().top_3().right_3().gap_2().child(
                            ActionButton::new("onboarding-close")
                                .aria_label(language::text(cx, "ui.close"))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::X))
                                .disabled(busy)
                                .on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(OnboardingEvent::Close)),
                                ),
                        ),
                    ),
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use gpui_kit::{
        AppContext as _, Context, Entity, IntoElement, Modifiers, ParentElement as _, Render,
        Styled as _, Subscription, TestAppContext, VisualTestContext, Window, div, px,
    };

    use super::super::{Mode, OnboardingEvent, Probe};
    use super::OnboardingView;
    use crate::features::setup::{Check, CheckId, Fix, Need, Status};

    struct Host {
        view: Entity<OnboardingView>,
        _subscription: Subscription,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(900.)).h(px(500.)).child(self.view.clone())
        }
    }

    fn check(id: CheckId, status: Status) -> Check {
        Check {
            id,
            title: "setup.check.gentle_shell.title",
            summary: "setup.check.gentle_shell.summary",
            need: Need::Required,
            status,
            fix: Fix::Auto,
        }
    }

    fn probe_of(checks: Vec<Check>) -> Probe {
        Probe {
            platform: "test".into(),
            first_run: false,
            checks,
        }
    }

    fn probe(statuses: Vec<Status>) -> Probe {
        let ids = [CheckId::GentleShell, CheckId::Setup];
        probe_of(
            statuses
                .into_iter()
                .enumerate()
                .map(|(i, status)| check(ids[i], status))
                .collect(),
        )
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });
    }

    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..4 {
            draw(cx);
        }
    }

    fn open(
        cx: &mut TestAppContext,
        initial: Vec<Status>,
        on_retry: Vec<Status>,
    ) -> (
        Entity<OnboardingView>,
        Arc<AtomicUsize>,
        Arc<AtomicUsize>,
        &mut VisualTestContext,
    ) {
        open_checks(cx, probe(initial).checks, probe(on_retry).checks)
    }

    fn open_checks(
        cx: &mut TestAppContext,
        initial: Vec<Check>,
        on_retry: Vec<Check>,
    ) -> (
        Entity<OnboardingView>,
        Arc<AtomicUsize>,
        Arc<AtomicUsize>,
        &mut VisualTestContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::shared::language::use_for_test("en", cx);
            cx.set_reduce_motion(true);
        });
        let installs = Arc::new(AtomicUsize::new(0));
        let installs_hook = installs.clone();
        let announced = Arc::new(AtomicUsize::new(0));
        let announced_hook = announced.clone();
        let (host, cx) = cx.add_window_view(move |_, cx| {
            let installs = installs_hook;
            let view = cx.new(move |cx| {
                let mut view = OnboardingView::new(Some(probe_of(initial)), cx);
                view.mode = Mode::Embedded;
                view.test_probe = Some(Arc::new(move || probe_of(on_retry.clone())));
                view.test_install = Some(Arc::new(move |_| {
                    installs.fetch_add(1, Ordering::SeqCst);
                    Err("still failing".into())
                }));
                view
            });
            let subscription =
                cx.subscribe(&view, move |_: &mut Host, _, event: &OnboardingEvent, _| {
                    if matches!(event, OnboardingEvent::Installed) {
                        announced_hook.fetch_add(1, Ordering::SeqCst);
                    }
                });
            Host {
                view,
                _subscription: subscription,
            }
        });
        let view = host.read_with(cx, |host, _| host.view.clone());
        settle(cx);
        (view, installs, announced, cx)
    }

    fn status(view: &Entity<OnboardingView>, cx: &VisualTestContext) -> Status {
        view.read_with(cx, |view, _| {
            view.checks.as_ref().expect("checks")[0].status.clone()
        })
    }

    #[gpui::test]
    fn retry_rechecks_and_skips_install_when_the_row_passes(cx: &mut TestAppContext) {
        let (view, installs, announced, cx) = open(
            cx,
            vec![Status::Failed("not found".into())],
            vec![Status::Ok("found".into())],
        );
        let retry = cx
            .debug_bounds("onboarding-install-1")
            .expect("Retry is drawn");
        cx.simulate_click(retry.center(), Modifiers::none());
        settle(cx);
        assert_eq!(
            installs.load(Ordering::SeqCst),
            0,
            "no install on a passing re-check"
        );
        assert_eq!(
            announced.load(Ordering::SeqCst),
            1,
            "a retry that recovers notifies the workspace"
        );
        assert_eq!(status(&view, cx), Status::Ok("found".into()));
        assert!(!view.read_with(cx, |view, _| view.busy()));
    }

    #[gpui::test]
    fn an_install_completion_overlapping_a_recovering_retry_announces_once(
        cx: &mut TestAppContext,
    ) {
        let (view, installs, announced, cx) = open(
            cx,
            vec![Status::Failed("not found".into())],
            vec![Status::Ok("found".into())],
        );
        // An install just finished (its announce is pending) while the user
        // triggers a Retry whose re-check passes.
        view.update(cx, |view, _| view.announce = true);
        view.update(cx, |view, cx| view.retry(CheckId::GentleShell, cx));
        settle(cx);
        assert_eq!(installs.load(Ordering::SeqCst), 0);
        assert_eq!(
            announced.load(Ordering::SeqCst),
            1,
            "install completion overlapping a recovering Retry announces once"
        );
        view.update(cx, |view, cx| view.check_again(cx));
        settle(cx);
        assert_eq!(
            announced.load(Ordering::SeqCst),
            1,
            "a later look does not re-announce the consumed recovery"
        );
    }

    #[gpui::test]
    fn retry_rechecks_and_installs_once_when_the_row_still_fails(cx: &mut TestAppContext) {
        let (view, installs, announced, cx) = open(
            cx,
            vec![Status::Failed("not found".into())],
            vec![Status::Failed("still not found".into())],
        );
        let retry = cx
            .debug_bounds("onboarding-install-1")
            .expect("Retry is drawn");
        cx.simulate_click(retry.center(), Modifiers::none());
        settle(cx);
        assert_eq!(installs.load(Ordering::SeqCst), 1, "the install runs once");
        assert_eq!(
            announced.load(Ordering::SeqCst),
            0,
            "an unhealthy row does not announce recovery"
        );
        assert!(matches!(status(&view, cx), Status::Failed(_)));
        assert!(!view.read_with(cx, |view, _| view.busy()));
    }

    #[gpui::test]
    fn retry_does_not_announce_a_row_that_lost_its_automatic_fix(cx: &mut TestAppContext) {
        let initial = vec![check(
            CheckId::GentleShell,
            Status::Failed("not found".into()),
        )];
        let mut unhealthily_manual =
            check(CheckId::GentleShell, Status::Failed("still broken".into()));
        unhealthily_manual.fix = Fix::Terminal("run manually".into());
        let (view, installs, announced, cx) = open_checks(cx, initial, vec![unhealthily_manual]);
        let retry = cx
            .debug_bounds("onboarding-install-1")
            .expect("Retry is drawn");
        cx.simulate_click(retry.center(), Modifiers::none());
        settle(cx);
        assert_eq!(installs.load(Ordering::SeqCst), 0);
        assert_eq!(
            announced.load(Ordering::SeqCst),
            0,
            "an unhealthy row does not announce recovery"
        );
        assert!(matches!(status(&view, cx), Status::Failed(_)));
    }

    #[gpui::test]
    fn check_again_that_passes_does_not_announce_recovery(cx: &mut TestAppContext) {
        let (view, installs, announced, cx) = open(
            cx,
            vec![Status::Failed("not found".into())],
            vec![Status::Ok("found".into())],
        );
        cx.update(|_, cx| {
            view.update(cx, |view, cx| view.check_again(cx));
        });
        settle(cx);
        assert_eq!(installs.load(Ordering::SeqCst), 0);
        assert_eq!(
            announced.load(Ordering::SeqCst),
            0,
            "only Retry announces a recovery"
        );
        assert_eq!(status(&view, cx), Status::Ok("found".into()));
    }

    #[gpui::test]
    fn check_again_superseding_retry_does_not_install(cx: &mut TestAppContext) {
        let failed = Status::Failed("still not found".into());
        let (view, installs, announced, cx) = open(cx, vec![failed.clone()], vec![failed]);
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.retry(CheckId::GentleShell, cx);
                view.check_again(cx);
            });
        });
        settle(cx);
        assert_eq!(
            installs.load(Ordering::SeqCst),
            0,
            "a superseding look drops the retry"
        );
        assert_eq!(announced.load(Ordering::SeqCst), 0);
        assert!(!view.read_with(cx, |view, _| view.busy()));
    }

    #[gpui::test]
    fn install_and_update_buttons_still_install_directly(cx: &mut TestAppContext) {
        let initial = vec![
            Status::Missing("not found".into()),
            Status::Outdated("1.0".into()),
        ];
        let (view, installs, announced, cx) = open(cx, initial.clone(), initial);
        for (selector, expected) in [("onboarding-install-1", 1), ("onboarding-install-2", 2)] {
            let button = cx.debug_bounds(selector).expect("button is drawn");
            cx.simulate_click(button.center(), Modifiers::none());
            settle(cx);
            assert_eq!(installs.load(Ordering::SeqCst), expected, "{selector}");
        }
        assert_eq!(announced.load(Ordering::SeqCst), 0);
        assert!(!view.read_with(cx, |view, _| view.busy()));
    }
}
