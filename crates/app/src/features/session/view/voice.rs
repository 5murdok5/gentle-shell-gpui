//! The composer's mic toggle and the install confirmation it opens on first
//! use. Only on a Shell that offers the voice domain and whose first status
//! arrived; older ones show nothing here. The states are the machine's:
//! idle mic, recording stop, transcribing spinner, installing progress.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

use crate::features::session::{CONTEXT, SessionView, ToggleVoice};
use crate::shared::button::ActionButton;
use crate::shared::{language, ui};
use gentle_core::voice::VoicePhase;

/// The human's answer to the install confirmation: approve (`true`) or
/// decline.
type Answer = Rc<dyn Fn(bool, &mut Window, &mut App)>;

impl SessionView {
    /// The mic button beside send: idle mic, recording stop, transcribing
    /// spinner, installing progress. Nothing without the voice domain.
    pub(super) fn render_voice_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let voice = self.desktop.voice();
        if !voice.available() {
            return None;
        }
        let machine = voice.machine();
        let starting = machine.phase() == VoicePhase::Starting && !voice.start_unconfirmed();
        // `keyed`: the tooltip adds Voice's keys, which the name leaves out.
        let (icon, color, tip, active, keyed) = if machine.installing() {
            let installing = language::text(cx, "session.voice.installing");
            let tip = match machine.download().filter(|d| d.total_bytes > 0) {
                Some(d) => format!(
                    "{installing} ({}%)",
                    (d.done_bytes * 100 / d.total_bytes).min(100)
                ),
                None => installing,
            };
            (IconName::Download, ui::faint(), tip, false, false)
        } else {
            match machine.phase() {
                VoicePhase::Transcribing => (
                    IconName::LoaderCircle,
                    ui::faint(),
                    language::text(cx, "session.voice.transcribing"),
                    false,
                    false,
                ),
                VoicePhase::Starting if voice.start_unconfirmed() => (
                    IconName::Mic,
                    ui::danger(),
                    language::text(cx, "session.voice.unconfirmed"),
                    true,
                    false,
                ),
                VoicePhase::Starting => (
                    IconName::LoaderCircle,
                    ui::accent(),
                    language::text(cx, "session.voice.starting"),
                    false,
                    false,
                ),
                VoicePhase::Recording => (
                    IconName::CircleStop,
                    ui::danger(),
                    format!(
                        "{} · {}",
                        language::text(cx, "session.voice.listening"),
                        language::text(cx, "session.voice.stop_tooltip")
                    ),
                    true,
                    false,
                ),
                VoicePhase::Idle => (
                    IconName::Mic,
                    ui::muted(),
                    language::text(cx, "session.voice.tooltip"),
                    true,
                    true,
                ),
            }
        };
        let weak = cx.entity().downgrade();
        let button = ActionButton::new("voice")
            .ghost()
            .small()
            .text_color(color)
            .icon(Icon::new(icon));
        let button = if keyed {
            button.action_tooltip(tip.clone(), &ToggleVoice, Some(CONTEXT), cx)
        } else {
            button.tooltip(tip.clone())
        };
        let button = button
            .disabled(!active)
            .debug_selector(|| "voice-button".into())
            .on_click(move |event, _, cx| {
                // A fast backend can open the mic between two clicks.
                if event.click_count() > 1 {
                    return;
                }
                let _ = weak.update(cx, |this, cx| this.toggle_voice(cx));
            })
            .into_any_element();
        // Only an open mic pulses. Opening and decoding are busy states,
        // not stop buttons.
        Some(if starting || machine.phase() == VoicePhase::Transcribing {
            let (id, selector) = if starting {
                ("voice-starting", "voice-starting")
            } else {
                ("voice-transcribing", "voice-button")
            };
            div()
                .id(id)
                .debug_selector(move || selector.into())
                .child(ui::spinner(gpui_kit::component::Size::Small, color))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .into_any_element()
        } else if machine.phase() == VoicePhase::Recording {
            ui::pulse(
                div()
                    .debug_selector(|| "voice-recording-pulse".into())
                    .child(button),
            )
            .into_any_element()
        } else {
            button
        })
    }

    /// The app's own confirmation before the model download: it names the
    /// size and that everything stays local, before anything is sent.
    pub(super) fn render_voice_confirm(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.desktop.voice().confirming() {
            return None;
        }
        let weak = cx.entity().downgrade();
        Some(voice_confirm_card(
            Rc::new(move |approved, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if approved {
                        this.confirm_voice_install(cx);
                    } else {
                        this.dismiss_voice_install(cx);
                    }
                });
            }),
            cx,
        ))
    }
}

/// The confirmation card: approving queues `voice_install`, declining sends
/// nothing. The download's progress shows in the mic button afterwards.
fn voice_confirm_card(on_answer: Answer, cx: &App) -> AnyElement {
    let approve = on_answer.clone();
    let decline = on_answer;
    let card = v_flex()
        .w_full()
        .gap_3()
        .p_4()
        .rounded_2xl()
        .border_1()
        .border_color(ui::accent().opacity(0.45))
        .bg(ui::surface())
        .shadow_lg()
        .child(
            h_flex()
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
                        .child(
                            Icon::new(IconName::Download)
                                .small()
                                .text_color(ui::accent()),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(rems(14. / 16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ui::fg())
                        .child(language::text(cx, "session.voice.install_title")),
                ),
        )
        .child(
            div()
                .text_size(rems(13. / 16.))
                .text_color(ui::muted())
                .whitespace_normal()
                .child(language::text(cx, "session.voice.install_message")),
        )
        .child(
            h_flex()
                .gap_2()
                .child(
                    ActionButton::new("voice-install-confirm")
                        .primary()
                        .small()
                        .icon(Icon::new(IconName::Check))
                        .label(language::text(cx, "session.voice.install_confirm"))
                        .debug_selector(|| "voice-install-confirm".into())
                        .on_click(move |_, window, cx| approve(true, window, cx)),
                )
                .child(
                    ActionButton::new("voice-install-cancel")
                        .small()
                        .label(language::text(cx, "session.voice.install_cancel"))
                        .debug_selector(|| "voice-install-cancel".into())
                        .on_click(move |_, window, cx| decline(false, window, cx)),
                ),
        );
    ui::pop_in(ElementId::Name("voice-confirm-card".into()), card).into_any_element()
}
