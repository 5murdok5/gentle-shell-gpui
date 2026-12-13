//! The composer's dictation toggle: the mic button's and keybinding's
//! actions, the install confirmation's answer, Esc's cancel, the send-while-
//! recording cut and the error codes' notices. The recording/install rules
//! live in `gentle_core::voice` (pure, tested); the RPC state in
//! `state::desktop::voice`; the draft's provisional region and the paste
//! path in `submit`. Only a send the user asked for while recording
//! auto-submits, and only the recognized text they saw.

use gentle_core::voice::VoiceError;
use gpui_kit::*;

use super::{SessionView, ToggleVoice};

/// The draft region voice owns while recording, in UTF-8 byte offsets:
/// where the live partial sits, how long it is, and the exact text last
/// written — a user edit inside it detaches the tracking, never clobbered.
#[derive(Debug)]
pub(super) struct Provisional {
    pub start: usize,
    pub len: usize,
    pub text: String,
}

impl SessionView {
    /// `ctrl-shift-space`: the mic toggle, only while the composer has the
    /// keyboard (any other focus keeps the keys for itself).
    pub(super) fn on_toggle_voice(
        &mut self,
        _: &ToggleVoice,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.composer_focused {
            cx.propagate();
            return;
        }
        self.toggle_voice(cx);
    }

    /// The mic toggle: start when idle, stop and transcribe when the mic is
    /// open, the install confirmation on first use.
    pub(super) fn toggle_voice(&mut self, cx: &mut Context<Self>) {
        if self.desktop.voice_toggle() {
            self.sync_voice(cx);
        }
        cx.notify();
    }

    /// The human approved the ~670 MB local download.
    pub(super) fn confirm_voice_install(&mut self, cx: &mut Context<Self>) {
        if self.desktop.voice_confirm_install() {
            self.sync_voice(cx);
        }
        cx.notify();
    }

    /// The human declined the download: nothing is sent.
    pub(super) fn dismiss_voice_install(&mut self, cx: &mut Context<Self>) {
        self.desktop.voice_dismiss_install();
        cx.notify();
    }

    /// Discard the recording without transcribing.
    pub(super) fn cancel_voice(&mut self, cx: &mut Context<Self>) {
        if self.desktop.voice_cancel() {
            self.sync_voice(cx);
        }
        cx.notify();
    }

    /// Esc while the mic is opening or open: the recording closes before
    /// anything else Esc would stop (the abort chain's close step). The
    /// provisional region leaves with it; the user's draft stays.
    pub(super) fn voice_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.desktop.voice().recording() {
            self.voice_send_pending = false;
            self.in_window(cx, |this, window, cx| {
                this.voice_remove_provisional(window, cx);
            });
            self.cancel_voice(cx);
            true
        } else {
            false
        }
    }

    /// Enter or send while recording: cut the transcription; its final text
    /// commits over the provisional region and submits once. A second send
    /// while the cut is awaiting its transcript starts nothing.
    pub(super) fn voice_send_cut(&mut self, cx: &mut Context<Self>) {
        if self.desktop.voice_stop() {
            self.voice_send_pending = true;
            self.sync_voice(cx);
        }
        cx.notify();
    }

    /// The backend or conversation was replaced: voice owns nothing any
    /// more. The tracking detaches and any recognized text stays in the
    /// draft as plain text — never clobbered on a reset.
    pub(super) fn voice_detach(&mut self) {
        self.voice_provisional = None;
        self.voice_send_pending = false;
    }

    /// A composer change: if the provisional region no longer holds exactly
    /// the text voice wrote (a user edit inside it, or before it shifting
    /// the offsets), detach the tracking and leave the text as-is. Voice's
    /// own writes are guarded by `voice_writing`.
    pub(super) fn voice_provisional_check(&mut self, cx: &App) {
        if self.voice_writing {
            return;
        }
        let Some(provisional) = &self.voice_provisional else {
            return;
        };
        let value = self.composer.read(cx).value();
        let end = provisional.start + provisional.len;
        if value.get(provisional.start..end) != Some(provisional.text.as_str()) {
            self.voice_provisional = None;
        }
    }
}

/// The notice a voice error code is shown with: one locale key per code,
/// never the server's raw message.
pub(super) fn error_key(code: VoiceError) -> &'static str {
    match code {
        VoiceError::InvalidRequest => "session.voice.error.invalid_request",
        VoiceError::VoiceUnavailable => "session.voice.error.voice_unavailable",
        VoiceError::NotInstalled => "session.voice.error.not_installed",
        VoiceError::AlreadyInstalled => "session.voice.error.already_installed",
        VoiceError::AlreadyInstalling => "session.voice.error.already_installing",
        VoiceError::AlreadyRecording => "session.voice.error.already_recording",
        VoiceError::NotRecording => "session.voice.error.not_recording",
        VoiceError::CaptureFailed => "session.voice.error.capture_failed",
        VoiceError::NoSpeech => "session.voice.error.no_speech",
        VoiceError::DecodeFailed => "session.voice.error.decode_failed",
        VoiceError::InstallFailed => "session.voice.error.install_failed",
    }
}
