//! Gentle Desktop's voice dictation in one tab: the composer's mic toggle.
//!
//! When the backend's `capabilities` advertise `voice_status` and the
//! `voice_update` event, this slice seeds the status once the probe lands
//! and keeps the server's word as the truth: the pure recording/install
//! machine (`gentle_core::voice`) moves on start intent, accepted responses and
//! `voice_update` payloads, including the recording-limit auto-stop and a
//! reconnect mid-decode. The contract is async (spec L5): `voice_start` and
//! `voice_stop` answer immediately, and the recording state, failures and
//! the one-shot transcript travel in the event, so the shared serial slot
//! never blocks on capture or decode.
//!
//! First use without the model shows the app's own confirmation (the ~670 MB
//! local download) before `voice_install` is sent; progress arrives as
//! download bytes in the event. A Shell without the domain shows no mic at
//! all, and nothing shells out instead.

use gentle_core::voice::{VoiceError, VoiceMachine, VoicePhase, VoiceSnapshot, VoiceTranscript};
use gpui_kit::App;
use pi_rpc::desktop_rpc::{
    Capabilities, DesktopEvent, DesktopMethod, DesktopRecord, DesktopResponse, DesktopRpcError,
    DesktopSession, VoiceStatus,
};

use super::Send;
use crate::shared::language;

/// The wire name of the only event this slice applies.
pub(in crate::features::session) const VOICE_UPDATE: &str = "voice_update";

/// What one decision produced: the requests to send, a failure the tab
/// shows through its report path, the one-shot transcript the composer
/// commits, the live partial it writes into the draft's provisional region,
/// and a new error code it notifies once.
#[derive(Debug, Default)]
pub(in crate::features::session) struct Applied {
    pub(in crate::features::session) sends: Vec<Send>,
    pub(in crate::features::session) report: Option<Report>,
    pub(in crate::features::session) transcript: Option<VoiceTranscript>,
    pub(in crate::features::session) partial: Option<String>,
    pub(in crate::features::session) error: Option<VoiceError>,
}

/// Why a voice request stopped. The codes the server refuses with are not
/// here: they travel as [`Applied::error`], the machine's own vocabulary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::features::session) enum Report {
    /// The request timed out before the server answered.
    Timeout,
    /// A transport, server or decoding failure.
    Failure(DesktopRpcError),
    /// A gap in the event sequence: the record was already accepted, so the
    /// wiring resyncs instead of accepting it again.
    OutOfOrderSequence,
}

/// The text this slice's reports are made of: the interface language is read
/// where there is an `&App`, so the report stays pure state.
pub(in crate::features::session) struct Words {
    timeout: String,
    failed_prefix: String,
    resync: String,
}

impl Words {
    pub(in crate::features::session) fn read(cx: &App) -> Self {
        Self {
            timeout: language::text(cx, "session.state.voice.timeout"),
            failed_prefix: language::text(cx, "session.state.voice.failed_prefix"),
            resync: language::text(cx, "session.state.voice.resync"),
        }
    }
}

impl Report {
    /// What the conversation says about it.
    pub(in crate::features::session) fn message(&self, words: &Words) -> String {
        match self {
            Self::Timeout => words.timeout.clone(),
            Self::Failure(error) => format!("{} ({error}).", words.failed_prefix),
            Self::OutOfOrderSequence => words.resync.clone(),
        }
    }
}

/// One user action waiting for the shared slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Install,
    Start,
    Stop,
    Cancel,
}

/// The start reply frees the slot before the worker reports its first
/// state. Keep the original deadline even across intervening status reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartCheck {
    Waiting(u64),
    Due,
    Reading,
    Unconfirmed,
}

/// The dictation state: the pure machine plus the one request this slice
/// may have on the wire, the app-owned install confirmation and the seed
/// read the probe owes.
#[derive(Debug, Default)]
pub(in crate::features::session) struct Voice {
    capabilities: Option<Capabilities>,
    machine: VoiceMachine,
    /// The first status arrived: the mic affordance shows from then.
    seeded: bool,
    /// The seed read failed once: no affordance, no retry loop.
    unavailable: bool,
    /// A `voice_status` read is owed: the probe landed, a refusal or an
    /// unknown outcome left the machine's word stale.
    read_due: bool,
    /// The app's own install confirmation is showing (~670 MB, local).
    confirming: bool,
    /// The user action waiting for the slot.
    queued: Option<Action>,
    /// The action on the wire, so a timeout reconciles the right intent.
    pending: Option<Action>,
    /// Bumped per request, so an old timer cannot drop a newer one.
    generation: u64,
    start_check: Option<StartCheck>,
    /// Resync reads, like the deadline check, can race the worker opening.
    status_for_start: bool,
}

impl Voice {
    /// Adopt the peer's capabilities once the probe completes; the first
    /// status read is owed from here.
    pub(in crate::features::session) fn set_capabilities(&mut self, capabilities: Capabilities) {
        self.capabilities = Some(capabilities);
        self.read_due = self.supported();
    }

    /// Whether the peer offers the voice domain: the status method and the
    /// update event together.
    pub(in crate::features::session) fn supported(&self) -> bool {
        self.capabilities.as_ref().is_some_and(|capabilities| {
            capabilities.supports(DesktopMethod::VoiceStatus) && capabilities.emits(VOICE_UPDATE)
        })
    }

    /// Whether the composer shows the mic: the domain is offered, the first
    /// status arrived and the seed did not fail.
    pub(in crate::features::session) fn available(&self) -> bool {
        self.supported() && self.seeded && !self.unavailable
    }

    /// The recording/install machine, including local start intent.
    pub(in crate::features::session) fn machine(&self) -> &VoiceMachine {
        &self.machine
    }

    /// An inconclusive check cannot prove the mic closed. Keep Esc available
    /// and let the user ask for status again, never a second start.
    pub(in crate::features::session) fn start_unconfirmed(&self) -> bool {
        self.start_check == Some(StartCheck::Unconfirmed)
    }

    /// Whether the install confirmation is showing.
    pub(in crate::features::session) fn confirming(&self) -> bool {
        self.confirming
    }

    /// Start when idle, stop only once the mic is open. Reserve Starting
    /// before the shared slot is free so repeated toggles cannot enqueue
    /// another start or cut off a mic that is still opening.
    pub(in crate::features::session) fn toggle(&mut self) -> bool {
        if !self.available() || self.machine.installing() {
            return false;
        }
        if self.start_unconfirmed() {
            self.start_check = Some(StartCheck::Due);
            return true;
        }
        if self.confirming {
            self.confirming = false;
            return true;
        }
        if !self.machine.installed() {
            self.confirming = true;
            return true;
        }
        match self.machine.phase() {
            VoicePhase::Idle => {
                if self.pending == Some(Action::Start) {
                    return false;
                }
                self.machine.start_accepted();
                self.queued = Some(Action::Start);
            }
            VoicePhase::Recording => return self.stop(),
            VoicePhase::Starting | VoicePhase::Transcribing => return false,
        }
        true
    }

    /// The human approved the install confirmation: queue the download.
    pub(in crate::features::session) fn confirm_install(&mut self) -> bool {
        if !self.confirming {
            return false;
        }
        self.confirming = false;
        self.queued = Some(Action::Install);
        true
    }

    /// The human declined: nothing is sent.
    pub(in crate::features::session) fn dismiss_install(&mut self) {
        self.confirming = false;
    }

    /// Esc while the mic is opening or open: discard the audio.
    pub(in crate::features::session) fn cancel(&mut self) -> bool {
        if !self.recording() {
            return false;
        }
        if self.queued == Some(Action::Start) {
            self.queued = None;
            return self.machine.cancel_accepted();
        }
        self.queued = Some(Action::Cancel);
        true
    }

    /// Only an open mic can be cut. Once Esc owns the recording, neither
    /// the toggle nor Enter may override it or arm a later auto-submit.
    pub(in crate::features::session) fn stop(&mut self) -> bool {
        if !self.available()
            || self.machine.phase() != VoicePhase::Recording
            || self.queued == Some(Action::Cancel)
            || self.pending == Some(Action::Cancel)
        {
            return false;
        }
        self.queued = Some(Action::Stop);
        true
    }

    /// Whether Esc cancels a recording right now.
    pub(in crate::features::session) fn recording(&self) -> bool {
        self.available()
            && matches!(
                self.machine.phase(),
                VoicePhase::Starting | VoicePhase::Recording
            )
    }

    /// Send what is owed once the slot is free: the user's action first,
    /// then the status read.
    pub(in crate::features::session) fn pump(&mut self, session: &mut DesktopSession) -> Applied {
        if session.pending().is_some() || !self.supported() {
            return Applied::default();
        }
        let check_due = self.start_check == Some(StartCheck::Due);
        let request = if let Some(action) = self.queued.take() {
            self.pending = Some(action);
            match action {
                Action::Install => session.issue_voice_install(),
                Action::Start => session.issue_voice_start(),
                Action::Stop => session.issue_voice_stop(),
                Action::Cancel => session.issue_voice_cancel(),
            }
        } else if check_due || (self.read_due && !self.unavailable) {
            if check_due {
                self.start_check = Some(StartCheck::Reading);
            }
            self.status_for_start = self.machine.phase() == VoicePhase::Starting;
            self.read_due = false;
            session.issue_voice_status()
        } else {
            return Applied::default();
        };
        match request {
            Ok(request) => {
                self.generation += 1;
                Applied {
                    sends: vec![Send {
                        request,
                        generation: self.generation,
                    }],
                    ..Applied::default()
                }
            }
            Err(error) => {
                self.fail_pending();
                self.fail_check();
                report(Report::Failure(error))
            }
        }
    }

    /// Pi answered the outer `prompt` of this slice's request.
    pub(in crate::features::session) fn outer(
        &mut self,
        session: &mut DesktopSession,
        generation: u64,
        handled: bool,
    ) -> Applied {
        if handled || generation != self.generation || !owns_pending(session) {
            return Applied::default();
        }
        self.rollback(session);
        report(Report::Failure(DesktopRpcError::UnexpectedDisposition {
            disposition: None,
        }))
    }

    /// The pending timeout for `generation` fired. An action is rolled back
    /// and reported; the seed read silently hides the mic, never retried.
    pub(in crate::features::session) fn expire(
        &mut self,
        session: &mut DesktopSession,
        generation: u64,
    ) -> Applied {
        if self.start_check == Some(StartCheck::Waiting(generation)) {
            self.start_check = Some(StartCheck::Due);
            return Applied::default();
        }
        if generation != self.generation || !owns_pending(session) {
            return Applied::default();
        }
        let was_action = self.pending.is_some();
        self.rollback(session);
        if was_action || self.seeded {
            report(Report::Timeout)
        } else {
            Applied::default()
        }
    }

    /// [`Self::apply_decoded`] for the raw request.
    #[cfg(test)]
    pub(in crate::features::session) fn apply(
        &mut self,
        session: &mut DesktopSession,
        request: &pi_rpc::UiRequest,
    ) -> Applied {
        self.apply_decoded(session, pi_rpc::desktop_rpc::decode_widget(request))
    }

    /// One incoming UI request; applies only the records this slice owns
    /// (its five answers and `voice_update`).
    /// `decoded` is the request's [`pi_rpc::desktop_rpc::decode_widget`]
    /// result, so the record is not decoded again.
    pub(in crate::features::session) fn apply_decoded(
        &mut self,
        session: &mut DesktopSession,
        decoded: Result<Option<DesktopRecord>, DesktopRpcError>,
    ) -> Applied {
        // The session clears the pending request while correlating, so the
        // method it answered is read first.
        let awaiting = session.pending().map(|(_, method)| method);
        match session.accept_decoded(decoded) {
            Ok(Some(DesktopRecord::Response(response))) => match awaiting {
                Some(DesktopMethod::VoiceStatus) => self.apply_status_response(response),
                Some(DesktopMethod::VoiceInstall) => self.apply_action(Action::Install, response),
                Some(DesktopMethod::VoiceStart) => self.apply_action(Action::Start, response),
                Some(DesktopMethod::VoiceStop) => self.apply_action(Action::Stop, response),
                Some(DesktopMethod::VoiceCancel) => self.apply_action(Action::Cancel, response),
                _ => Applied::default(),
            },
            Ok(Some(DesktopRecord::Event(event))) => self.apply_event(event),
            // Events were lost: the status is read again behind the
            // channel's resync. The record was already accepted, so it must
            // not be accepted again.
            Err(DesktopRpcError::OutOfOrderSequence { .. }) => {
                self.rearm();
                report(Report::OutOfOrderSequence)
            }
            // Not this protocol's widget, or a late, repeated or malformed
            // record: never a move of the mic.
            _ => Applied::default(),
        }
    }

    /// Events were lost: a `voice_update` may be among them, so the status
    /// is read again behind the channel's resync.
    pub(in crate::features::session) fn rearm(&mut self) {
        self.read_due = self.supported() && !self.unavailable;
    }

    /// The backend was replaced or exited: nothing it said applies, and the
    /// next probe reads again.
    pub(in crate::features::session) fn reset(&mut self) {
        *self = Self {
            generation: self.generation + 1,
            ..Self::default()
        };
    }

    fn emits(&self, event: &str) -> bool {
        self.capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.emits(event))
    }

    /// A worker event can overtake the check, even allowing the user to
    /// queue a new start before the old status answer arrives.
    fn check_superseded(&self) -> bool {
        self.machine.phase() != VoicePhase::Starting || self.queued == Some(Action::Start)
    }

    fn fail_check(&mut self) {
        if self.start_check == Some(StartCheck::Reading) {
            self.start_check = (!self.check_superseded()).then_some(StartCheck::Unconfirmed);
        }
    }

    /// The `voice_status` answer: the machine reconciles with the server.
    fn apply_status_response(&mut self, response: DesktopResponse) -> Applied {
        let checking = self.start_check == Some(StartCheck::Reading);
        if self.status_for_start && self.check_superseded() {
            self.start_check = None;
            return Applied::default();
        }
        match response.voice_status() {
            Ok(status) => {
                self.seeded = true;
                self.unavailable = false;
                if checking {
                    self.start_check = None;
                }
                let applied = self.apply_snapshot(status, None, None);
                // Even a fresh idle answer can mean the mic is still opening.
                // Keep Esc and block duplicate starts until we have confirmation.
                if checking && self.machine.phase() == VoicePhase::Starting {
                    self.start_check = Some(StartCheck::Unconfirmed);
                }
                applied
            }
            Err(error) if self.seeded => {
                self.fail_check();
                report(Report::Failure(error))
            }
            // A seed that cannot be read hides the mic; never retried.
            Err(_) => {
                self.unavailable = true;
                Applied::default()
            }
        }
    }

    /// One `voice_install`/`voice_start`/`voice_stop`/`voice_cancel` answer.
    fn apply_action(&mut self, action: Action, response: DesktopResponse) -> Applied {
        let accepted = match action {
            Action::Install => response.voice_install().map(|_| ()),
            Action::Start => response.voice_start().map(|_| ()),
            Action::Stop => response.voice_stop().map(|_| ()),
            Action::Cancel => response.voice_cancel().map(|_| ()),
        };
        match accepted {
            Ok(()) => {
                self.pending = None;
                match action {
                    Action::Install => self.machine.install_accepted(),
                    // An event may already have opened or ended the session.
                    Action::Start => {
                        if self.machine.phase() == VoicePhase::Starting {
                            self.start_check = Some(StartCheck::Waiting(self.generation));
                        }
                        return Applied::default();
                    }
                    Action::Stop => self.machine.stop_accepted(),
                    Action::Cancel => {
                        self.start_check = None;
                        self.machine.cancel_accepted()
                    }
                };
                Applied::default()
            }
            Err(error) => {
                self.fail_pending();
                self.refusal(error)
            }
        }
    }

    /// A status snapshot (response or event) into the machine, with the
    /// one-shot transcript when the event carries one and the live partial
    /// while the mic is open. A code outside the documented set is a server
    /// change: refused, never misread.
    fn apply_snapshot(
        &mut self,
        status: VoiceStatus,
        transcript: Option<pi_rpc::desktop_rpc::VoiceTranscript>,
        partial: Option<String>,
    ) -> Applied {
        let error = match status.error {
            None => None,
            Some(code) => match VoiceError::parse(&code) {
                Some(parsed) => Some(parsed),
                None => {
                    return report(Report::Failure(DesktopRpcError::InvalidValue {
                        field: "error",
                        value: code,
                    }));
                }
            },
        };
        let snapshot = VoiceSnapshot {
            installed: status.installed,
            installing: status.installing,
            download: status
                .download
                .map(|download| gentle_core::voice::VoiceDownload {
                    done_bytes: download.done_bytes,
                    total_bytes: download.total_bytes,
                }),
            recording: status.recording,
            transcribing: status.transcribing,
            error,
        };
        let before = self.machine.error();
        self.machine.apply_status(
            snapshot,
            transcript.map(|transcript| VoiceTranscript {
                text: transcript.text,
                truncated: transcript.truncated,
            }),
        );
        // A snapshot can overtake the queued request or its reply.
        if self.machine.phase() != VoicePhase::Starting {
            if self.start_check != Some(StartCheck::Reading) {
                self.start_check = None;
            }
            if self.queued == Some(Action::Start) {
                self.queued = None;
            }
        }
        if !self.recording() && matches!(self.queued, Some(Action::Cancel | Action::Stop)) {
            self.queued = None;
        }
        // The live text only applies while recording; the machine ignores
        // it in any other phase and clears it on every exit.
        if let Some(text) = partial.clone() {
            self.machine.apply_partial(text);
        }
        Applied {
            transcript: self.machine.take_transcript(),
            partial: partial.filter(|_| self.machine.phase() == VoicePhase::Recording),
            error: self.machine.error().filter(|code| Some(*code) != before),
            ..Applied::default()
        }
    }

    /// A `voice_update` event, applied only when the peer advertised that
    /// exact name.
    fn apply_event(&mut self, event: DesktopEvent) -> Applied {
        if event.event != VOICE_UPDATE || !self.emits(VOICE_UPDATE) {
            return Applied::default();
        }
        match event.voice_update() {
            Ok(update) => {
                self.seeded = true;
                self.unavailable = false;
                self.apply_snapshot(update.status, update.transcript, update.partial)
            }
            Err(error) => report(Report::Failure(error)),
        }
    }

    /// A synchronous refusal: the machine keeps its phase, the code is
    /// notified, and the status is read again to reconcile.
    fn refusal(&mut self, error: DesktopRpcError) -> Applied {
        self.read_due = self.supported();
        if let DesktopRpcError::RemoteError(info) = &error
            && let Some(code) = VoiceError::parse(&info.code)
        {
            self.machine.refused(code);
            return Applied {
                error: Some(code),
                ..Applied::default()
            };
        }
        report(Report::Failure(error))
    }

    /// Release only an unconfirmed start. Never undo a recording event
    /// that reached us before the reply or timeout.
    fn fail_pending(&mut self) {
        if self.pending.take() != Some(Action::Start) {
            return;
        }
        // Keep Esc for an open mic, not whatever a status read discovers.
        if self.machine.phase() != VoicePhase::Recording && self.queued == Some(Action::Cancel) {
            self.queued = None;
        }
        if self.machine.phase() == VoicePhase::Starting {
            self.machine.cancel_accepted();
        }
    }

    /// Drop the request in flight. An action's outcome is unknown, so the
    /// status is read again; the generation moves, so a late timer is stale.
    fn rollback(&mut self, session: &mut DesktopSession) {
        session.abandon();
        self.generation += 1;
        if self.pending.is_some() {
            self.fail_pending();
            self.read_due = self.supported();
        } else {
            self.unavailable = !self.seeded;
            self.fail_check();
        }
    }
}

/// Whether the pending request is one this slice issued. The probe and the
/// other slices share the session, so a stale voice timer must not abandon
/// their requests.
fn owns_pending(session: &DesktopSession) -> bool {
    matches!(
        session.pending().map(|(_, method)| method),
        Some(DesktopMethod::VoiceStatus)
            | Some(DesktopMethod::VoiceInstall)
            | Some(DesktopMethod::VoiceStart)
            | Some(DesktopMethod::VoiceStop)
            | Some(DesktopMethod::VoiceCancel)
    )
}

fn report(report: Report) -> Applied {
    Applied {
        report: Some(report),
        ..Applied::default()
    }
}

#[cfg(test)]
mod tests {
    use pi_rpc::desktop_rpc::{PROMPT_COMMAND, SCHEMA, WIDGET_KEY};
    use pi_rpc::{UiMethod, UiRequest};
    use serde_json::{Value, json};

    use super::{Report, VOICE_UPDATE, Voice};
    use gentle_core::voice::{VoiceError, VoicePhase};

    fn widget(record: Value) -> UiRequest {
        UiRequest {
            id: "ui-1".into(),
            timeout: None,
            method: UiMethod::SetWidget {
                key: WIDGET_KEY.into(),
                lines: Some(vec![record.to_string()]),
                placement: None,
            },
        }
    }

    fn capabilities(methods: &[&str], events: &[&str]) -> pi_rpc::desktop_rpc::Capabilities {
        pi_rpc::desktop_rpc::Capabilities {
            methods: methods.iter().map(|name| (*name).to_string()).collect(),
            events: events.iter().map(|name| (*name).to_string()).collect(),
            schema: Some(SCHEMA.into()),
            command: Some(PROMPT_COMMAND.into()),
            widget: Some(WIDGET_KEY.into()),
        }
    }

    const VOICE_METHODS: &[&str] = &[
        "voice_status",
        "voice_install",
        "voice_start",
        "voice_stop",
        "voice_cancel",
    ];

    fn ready() -> (Voice, pi_rpc::desktop_rpc::DesktopSession) {
        let mut voice = Voice::default();
        voice.set_capabilities(capabilities(VOICE_METHODS, &[VOICE_UPDATE]));
        (voice, pi_rpc::desktop_rpc::DesktopSession::new())
    }

    fn ok(request_id: &str, data: Value) -> UiRequest {
        widget(json!({
            "schema": SCHEMA, "kind": "response", "requestId": request_id, "ok": true, "data": data,
        }))
    }

    fn error(request_id: &str, code: &str) -> UiRequest {
        widget(json!({
            "schema": SCHEMA, "kind": "response", "requestId": request_id, "ok": false,
            "error": {"code": code, "message": format!("{code} said the server")},
        }))
    }

    fn status(installed: bool, recording: bool, transcribing: bool) -> Value {
        json!({
            "installed": installed, "installing": false, "download": null,
            "recording": recording, "transcribing": transcribing, "error": null,
        })
    }

    fn event(seq: u64, name: &str, data: Value) -> UiRequest {
        widget(json!({
            "schema": SCHEMA, "kind": "event", "seq": seq, "event": name, "data": data,
        }))
    }

    /// The one request a decision sent, as (id, method wire name).
    fn sent(applied: &super::Applied) -> (String, String) {
        assert_eq!(applied.sends.len(), 1, "one request");
        let request = &applied.sends[0].request;
        (
            request.request_id().to_string(),
            request.method().as_str().to_string(),
        )
    }

    /// A slice whose first status read landed: installed and idle.
    fn seeded() -> (Voice, pi_rpc::desktop_rpc::DesktopSession) {
        let (mut voice, mut session) = ready();
        let (id, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_status");
        let _ = voice.apply(&mut session, &ok(&id, status(true, false, false)));
        assert!(voice.available());
        (voice, session)
    }

    #[test]
    fn a_peer_without_voice_never_shows_or_sends() {
        let mut voice = Voice::default();
        voice.set_capabilities(capabilities(
            &["capabilities", "list_jobs"],
            &["jobs_update"],
        ));
        let mut session = pi_rpc::desktop_rpc::DesktopSession::new();
        assert!(!voice.supported());
        assert!(!voice.available());
        assert!(voice.pump(&mut session).sends.is_empty());
        assert!(!voice.toggle());
        assert!(!voice.cancel());
        assert!(session.pending().is_none());
        // The event alone, without the status method, is not the domain.
        let mut events_only = Voice::default();
        events_only.set_capabilities(capabilities(&["capabilities"], &[VOICE_UPDATE]));
        assert!(!events_only.supported());
    }

    #[test]
    fn the_seed_reads_status_once_and_waits_for_a_busy_slot() {
        let (mut voice, mut session) = ready();
        let _busy = session
            .issue(pi_rpc::desktop_rpc::DesktopMethod::GetSnapshot)
            .unwrap();
        assert!(voice.pump(&mut session).sends.is_empty(), "waits");
        assert!(!voice.available(), "no mic before the first status");
        session.abandon();
        let (id, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_status");
        let _ = voice.apply(&mut session, &ok(&id, status(true, false, false)));
        assert!(voice.available());
        assert!(voice.machine().installed());
        assert_eq!(voice.machine().phase(), VoicePhase::Idle);
        assert!(voice.pump(&mut session).sends.is_empty(), "read once");
    }

    #[test]
    fn the_toggle_round_trip_starts_stops_and_delivers_the_transcript_once() {
        let (mut voice, mut session) = seeded();
        assert!(voice.toggle());
        let (id, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_start");
        assert!(
            !voice.toggle(),
            "ignore a second click before the start reply"
        );
        let _ = voice.apply(&mut session, &ok(&id, json!({"ok": true})));
        assert!(voice.pump(&mut session).sends.is_empty());
        assert_eq!(voice.machine().phase(), VoicePhase::Starting);
        assert!(!voice.toggle(), "the mic is still opening");
        assert!(voice.pump(&mut session).sends.is_empty());
        let _ = voice.apply(
            &mut session,
            &event(1, VOICE_UPDATE, status(true, true, false)),
        );
        assert_eq!(voice.machine().phase(), VoicePhase::Recording);

        assert!(voice.toggle());
        let (id, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_stop");
        let _ = voice.apply(&mut session, &ok(&id, json!({"ok": true})));
        assert_eq!(voice.machine().phase(), VoicePhase::Transcribing);

        let mut idle = status(true, false, false);
        idle["transcript"] = json!({"text": "hola mundo", "truncated": false});
        let applied = voice.apply(&mut session, &event(2, VOICE_UPDATE, idle));
        assert_eq!(voice.machine().phase(), VoicePhase::Idle);
        let transcript = applied.transcript.expect("the decode's text");
        assert_eq!(transcript.text, "hola mundo");
        assert!(!transcript.truncated);
        // Exactly once: a later payload never re-delivers it.
        let applied = voice.apply(
            &mut session,
            &event(3, VOICE_UPDATE, status(true, false, false)),
        );
        assert!(applied.transcript.is_none());
    }

    #[test]
    fn a_queued_start_can_be_dismissed_without_touching_the_mic() {
        let (mut voice, mut session) = seeded();
        assert!(voice.toggle());
        assert!(!voice.toggle());
        assert!(!voice.stop(), "send must not overwrite a queued start");
        assert!(voice.cancel());
        assert_eq!(voice.machine().phase(), VoicePhase::Idle);
        assert!(voice.pump(&mut session).sends.is_empty());
    }

    #[test]
    fn escape_during_start_cancels_only_an_accepted_request() {
        let (mut voice, mut session) = seeded();
        assert!(voice.toggle());
        let (id, _) = sent(&voice.pump(&mut session));
        assert!(voice.cancel());
        let _ = voice.apply(&mut session, &error(&id, "already_recording"));
        let (id, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_status", "do not cancel another recording");
        let _ = voice.apply(&mut session, &ok(&id, status(true, false, false)));

        assert!(voice.toggle());
        let (id, _) = sent(&voice.pump(&mut session));
        assert!(voice.cancel());
        let _ = voice.apply(&mut session, &ok(&id, json!({"ok": true})));
        assert_eq!(sent(&voice.pump(&mut session)).1, "voice_cancel");
    }

    #[test]
    fn start_timeout_preserves_escape_after_the_mic_opens() {
        let (mut voice, mut session) = seeded();
        assert!(voice.toggle());
        let generation = voice.pump(&mut session).sends[0].generation;
        let _ = voice.apply(
            &mut session,
            &event(1, VOICE_UPDATE, status(true, true, false)),
        );
        assert!(voice.cancel());
        let _ = voice.expire(&mut session, generation);
        assert_eq!(sent(&voice.pump(&mut session)).1, "voice_cancel");
    }

    #[test]
    fn an_uncertain_start_reconciles_without_cancelling_another_recording() {
        for timeout in [true, false] {
            let (mut voice, mut session) = seeded();
            assert!(voice.toggle());
            let generation = voice.pump(&mut session).sends[0].generation;
            assert!(voice.cancel());
            let applied = if timeout {
                voice.expire(&mut session, generation)
            } else {
                voice.outer(&mut session, generation, false)
            };
            assert!(applied.report.is_some());
            let (id, method) = sent(&voice.pump(&mut session));
            assert_eq!(method, "voice_status");
            let _ = voice.apply(&mut session, &ok(&id, status(true, true, false)));
            assert!(voice.pump(&mut session).sends.is_empty());
        }
    }

    #[test]
    fn the_start_deadline_survives_an_early_resync_but_not_a_new_take() {
        let (mut voice, mut session) = seeded();
        assert!(voice.toggle());
        let start = voice.pump(&mut session);
        let generation = start.sends[0].generation;
        voice.apply(&mut session, &ok(&sent(&start).0, json!({"ok": true})));
        voice.rearm();
        let (early, _) = sent(&voice.pump(&mut session));
        voice.expire(&mut session, generation);
        voice.apply(&mut session, &ok(&early, status(true, false, false)));
        assert_eq!(voice.machine().phase(), VoicePhase::Starting);
        let (check, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_status");
        voice.apply(&mut session, &ok(&check, status(true, true, false)));
        assert_eq!(voice.machine().phase(), VoicePhase::Recording);
        assert!(voice.cancel());
        let (cancel, _) = sent(&voice.pump(&mut session));
        voice.apply(&mut session, &ok(&cancel, json!({"ok": true})));
        assert!(voice.toggle());
        let (next, _) = sent(&voice.pump(&mut session));
        voice.apply(&mut session, &ok(&next, json!({"ok": true})));
        voice.expire(&mut session, generation);
        assert!(voice.pump(&mut session).sends.is_empty());
    }

    #[test]
    fn an_inconclusive_start_check_preserves_esc_until_cancel_is_acknowledged() {
        let (mut voice, mut session) = seeded();
        assert!(voice.toggle());
        let start = voice.pump(&mut session);
        voice.apply(&mut session, &ok(&sent(&start).0, json!({"ok": true})));
        voice.expire(&mut session, start.sends[0].generation);
        let (check, _) = sent(&voice.pump(&mut session));
        assert!(voice.cancel());
        voice.apply(&mut session, &ok(&check, status(true, false, false)));
        assert!(voice.recording(), "idle also describes a slow startup");
        let (cancel, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_cancel");
        voice.apply(&mut session, &ok(&cancel, json!({"ok": true})));
        assert_eq!(voice.machine().phase(), VoicePhase::Idle);
        assert!(voice.pump(&mut session).sends.is_empty());
    }

    #[test]
    fn a_startup_resync_cannot_override_a_newer_recording_event_or_esc() {
        let (mut voice, mut session) = seeded();
        assert!(voice.toggle());
        let (start, _) = sent(&voice.pump(&mut session));
        voice.apply(&mut session, &ok(&start, json!({"ok": true})));
        voice.rearm();
        let (read, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_status");
        voice.apply(
            &mut session,
            &event(1, VOICE_UPDATE, status(true, true, false)),
        );
        assert!(voice.cancel());
        voice.apply(&mut session, &ok(&read, status(true, false, false)));
        assert_eq!(voice.machine().phase(), VoicePhase::Recording);
        assert_eq!(sent(&voice.pump(&mut session)).1, "voice_cancel");
    }

    #[test]
    fn a_late_check_cannot_hide_an_open_mic_or_cancel_the_next_take() {
        for finished in [false, true] {
            let (mut voice, mut session) = seeded();
            assert!(voice.toggle());
            let start = voice.pump(&mut session);
            voice.apply(&mut session, &ok(&sent(&start).0, json!({"ok": true})));
            voice.expire(&mut session, start.sends[0].generation);
            let (check, _) = sent(&voice.pump(&mut session));
            voice.apply(
                &mut session,
                &event(1, VOICE_UPDATE, status(true, true, false)),
            );
            assert!(voice.cancel());
            if finished {
                voice.apply(
                    &mut session,
                    &event(2, VOICE_UPDATE, status(true, false, false)),
                );
                assert!(voice.toggle());
            }
            voice.apply(&mut session, &ok(&check, status(true, false, false)));
            let expected = if finished {
                "voice_start"
            } else {
                "voice_cancel"
            };
            assert_eq!(sent(&voice.pump(&mut session)).1, expected);
        }
    }

    #[test]
    fn an_early_failure_is_not_reopened_by_the_start_reply() {
        let (mut voice, mut session) = seeded();
        assert!(voice.toggle());
        let (id, _) = sent(&voice.pump(&mut session));
        assert!(!voice.stop());
        let mut failed = status(true, false, false);
        failed["error"] = json!("capture_failed");
        let applied = voice.apply(&mut session, &event(1, VOICE_UPDATE, failed));
        assert_eq!(applied.error, Some(VoiceError::CaptureFailed));
        let _ = voice.apply(&mut session, &ok(&id, json!({"ok": true})));
        assert_eq!(voice.machine().phase(), VoicePhase::Idle);
        assert!(voice.pump(&mut session).sends.is_empty());
        assert!(voice.toggle(), "a new start is possible");
    }

    #[test]
    fn first_use_confirms_before_installing_and_progress_completes() {
        let (mut voice, mut session) = ready();
        let (id, _) = sent(&voice.pump(&mut session));
        let _ = voice.apply(&mut session, &ok(&id, status(false, false, false)));
        assert!(voice.available());
        // The toggle opens the app's confirmation; nothing is sent yet.
        assert!(voice.toggle());
        assert!(voice.confirming());
        assert!(voice.pump(&mut session).sends.is_empty());
        assert!(voice.confirm_install());
        assert!(!voice.confirming());
        let (id, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_install");
        let _ = voice.apply(&mut session, &ok(&id, json!({"started": true})));
        assert!(voice.machine().installing());
        // The toggle does nothing while the download runs.
        assert!(!voice.toggle());

        let mut progress = status(false, false, false);
        progress["installing"] = json!(true);
        progress["download"] = json!({"done_bytes": 100, "total_bytes": 670});
        let _ = voice.apply(&mut session, &event(1, VOICE_UPDATE, progress));
        let download = voice.machine().download().expect("byte progress");
        assert_eq!(download.done_bytes, 100);
        assert_eq!(download.total_bytes, 670);

        let _ = voice.apply(
            &mut session,
            &event(2, VOICE_UPDATE, status(true, false, false)),
        );
        assert!(voice.machine().installed());
        assert!(!voice.machine().installing());
        assert!(voice.toggle(), "ready to record");
    }

    #[test]
    fn dismissing_the_confirmation_sends_nothing() {
        let (mut voice, mut session) = ready();
        let (id, _) = sent(&voice.pump(&mut session));
        let _ = voice.apply(&mut session, &ok(&id, status(false, false, false)));
        assert!(voice.toggle());
        voice.dismiss_install();
        assert!(!voice.confirming());
        assert!(!voice.confirm_install());
        assert!(voice.pump(&mut session).sends.is_empty());
    }

    #[test]
    fn refusals_surface_their_codes_and_read_the_truth_again() {
        let (mut voice, mut session) = seeded();
        assert!(voice.toggle());
        let (id, _) = sent(&voice.pump(&mut session));
        let applied = voice.apply(&mut session, &error(&id, "already_recording"));
        assert_eq!(applied.error, Some(VoiceError::AlreadyRecording));
        assert!(applied.report.is_none());
        assert_eq!(voice.machine().phase(), VoicePhase::Idle, "nothing moved");
        // The server's word is read again to reconcile.
        let (id, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_status");
        let _ = voice.apply(&mut session, &ok(&id, status(true, true, false)));
        assert_eq!(voice.machine().phase(), VoicePhase::Recording);

        // A stop the server says has no recording: same shape.
        assert!(voice.toggle());
        let (id, _) = sent(&voice.pump(&mut session));
        let applied = voice.apply(&mut session, &error(&id, "not_recording"));
        assert_eq!(applied.error, Some(VoiceError::NotRecording));
    }

    #[test]
    fn the_cap_auto_stop_delivers_without_a_stop_call() {
        let (mut voice, mut session) = seeded();
        assert!(voice.toggle());
        let (id, _) = sent(&voice.pump(&mut session));
        let _ = voice.apply(&mut session, &ok(&id, json!({"ok": true})));
        let _ = voice.apply(
            &mut session,
            &event(1, VOICE_UPDATE, status(true, true, false)),
        );
        // The limit stops the session server-side: transcribing, then the
        // transcript, with no voice_stop ever sent.
        let _ = voice.apply(
            &mut session,
            &event(2, VOICE_UPDATE, status(true, false, true)),
        );
        assert_eq!(voice.machine().phase(), VoicePhase::Transcribing);
        let mut idle = status(true, false, false);
        idle["transcript"] = json!({"text": "cut text", "truncated": true});
        let applied = voice.apply(&mut session, &event(3, VOICE_UPDATE, idle));
        assert_eq!(voice.machine().phase(), VoicePhase::Idle);
        assert!(applied.transcript.expect("delivered").truncated);
        assert!(voice.pump(&mut session).sends.is_empty());
    }

    #[test]
    fn the_toggle_waits_while_transcribing_and_cancel_only_records() {
        let (mut voice, mut session) = seeded();
        assert!(!voice.cancel(), "nothing to cancel when idle");
        assert!(voice.toggle());
        let (id, _) = sent(&voice.pump(&mut session));
        let _ = voice.apply(&mut session, &ok(&id, json!({"ok": true})));
        assert!(voice.recording(), "Esc cancels while the mic opens");
        assert!(voice.cancel());
        let (id, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_cancel");
        let _ = voice.apply(&mut session, &ok(&id, json!({"ok": true})));
        assert_eq!(voice.machine().phase(), VoicePhase::Idle);

        let _ = voice.apply(
            &mut session,
            &event(1, VOICE_UPDATE, status(true, false, true)),
        );
        assert!(!voice.toggle(), "the spinner is disabled");
        assert!(!voice.recording());
        assert!(!voice.cancel());
    }

    #[test]
    fn a_timeout_rolls_back_and_reads_again_and_a_stale_timer_does_nothing() {
        let (mut voice, mut session) = seeded();
        assert!(voice.toggle());
        let applied = voice.pump(&mut session);
        let generation = applied.sends[0].generation;
        let (start, _) = sent(&applied);
        assert!(voice.expire(&mut session, generation + 1).report.is_none());
        assert_eq!(
            voice.expire(&mut session, generation).report,
            Some(Report::Timeout)
        );
        assert!(session.pending().is_none());
        assert_eq!(voice.machine().phase(), VoicePhase::Idle);
        let (id, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_status", "the unknown outcome is read");
        let _ = voice.apply(&mut session, &ok(&start, json!({"ok": true})));
        assert_eq!(voice.machine().phase(), VoicePhase::Idle);
        let _ = voice.apply(&mut session, &ok(&id, status(true, true, false)));
        assert_eq!(voice.machine().phase(), VoicePhase::Recording);
    }

    #[test]
    fn a_failed_seed_hides_the_mic_without_retrying() {
        let (mut voice, mut session) = ready();
        let applied = voice.pump(&mut session);
        let generation = applied.sends[0].generation;
        assert!(voice.expire(&mut session, generation).report.is_none());
        assert!(!voice.available());
        assert!(voice.pump(&mut session).sends.is_empty(), "never retried");
        assert!(!voice.toggle());
    }

    #[test]
    fn only_the_advertised_event_applies_and_a_gap_resyncs() {
        let (mut voice, mut session) = seeded();
        // A foreign name that happens to fit the shape never moves the mic.
        let _ = voice.apply(
            &mut session,
            &event(1, "jobs_update", status(true, true, false)),
        );
        assert_eq!(voice.machine().phase(), VoicePhase::Idle);
        let _ = voice.apply(
            &mut session,
            &event(2, VOICE_UPDATE, status(true, true, false)),
        );
        assert_eq!(voice.machine().phase(), VoicePhase::Recording);
        // A gap: reported for the channel's resync, the status read again.
        let applied = voice.apply(
            &mut session,
            &event(9, VOICE_UPDATE, status(true, false, false)),
        );
        assert_eq!(applied.report, Some(Report::OutOfOrderSequence));
        let (_, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_status");
    }

    #[test]
    fn an_unknown_error_code_is_refused_not_misread() {
        let (mut voice, mut session) = seeded();
        let mut bogus = status(true, false, false);
        bogus["error"] = json!("a raw message with C:\\paths");
        let applied = voice.apply(&mut session, &event(1, VOICE_UPDATE, bogus));
        assert!(matches!(applied.report, Some(Report::Failure(_))));
        assert_eq!(voice.machine().error(), None);
        assert_eq!(voice.machine().phase(), VoicePhase::Idle);
    }

    #[test]
    fn reconnect_recovers_transcribing_from_the_first_status() {
        let (mut voice, mut session) = ready();
        let (id, _) = sent(&voice.pump(&mut session));
        let _ = voice.apply(&mut session, &ok(&id, status(true, false, true)));
        assert_eq!(voice.machine().phase(), VoicePhase::Transcribing);
        let mut idle = status(true, false, false);
        idle["transcript"] = json!({"text": "recovered", "truncated": false});
        let applied = voice.apply(&mut session, &event(1, VOICE_UPDATE, idle));
        assert_eq!(applied.transcript.expect("delivered").text, "recovered");
    }

    #[test]
    fn stop_is_queued_only_while_recording() {
        let (mut voice, mut session) = seeded();
        assert!(!voice.stop(), "nothing to stop when idle");
        assert!(voice.toggle());
        let (id, _) = sent(&voice.pump(&mut session));
        let _ = voice.apply(&mut session, &ok(&id, json!({"ok": true})));
        assert!(!voice.stop(), "a start reply does not mean the mic is open");
        assert!(voice.pump(&mut session).sends.is_empty());
        let _ = voice.apply(
            &mut session,
            &event(1, VOICE_UPDATE, status(true, true, false)),
        );
        assert!(voice.stop(), "a send cuts the open mic");
        let (id, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_stop");
        let _ = voice.apply(&mut session, &ok(&id, json!({"ok": true})));
        assert!(!voice.stop(), "already transcribing");
    }

    #[test]
    fn reset_forgets_the_state_and_a_late_answer_is_benign() {
        let (mut voice, mut session) = seeded();
        assert!(voice.toggle());
        let (id, _) = sent(&voice.pump(&mut session));
        voice.reset();
        session.reset();
        assert!(!voice.available());
        assert!(!voice.confirming());
        let applied = voice.apply(&mut session, &ok(&id, json!({"ok": true})));
        assert!(applied.report.is_none());
        assert_eq!(voice.machine().phase(), VoicePhase::Idle);
        assert!(voice.pump(&mut session).sends.is_empty());
    }

    #[test]
    fn live_partials_apply_while_recording_and_clear_on_every_exit() {
        let (mut voice, mut session) = seeded();
        assert!(voice.toggle());
        let (id, _) = sent(&voice.pump(&mut session));
        let _ = voice.apply(&mut session, &ok(&id, json!({"ok": true})));

        let mut speaking = status(true, true, false);
        speaking["partial"] = json!("hola");
        let applied = voice.apply(&mut session, &event(1, VOICE_UPDATE, speaking));
        assert_eq!(applied.partial.as_deref(), Some("hola"));
        assert_eq!(voice.machine().partial(), Some("hola"));
        // Each partial replaces the previous one.
        let mut more = status(true, true, false);
        more["partial"] = json!("hola mundo");
        let _ = voice.apply(&mut session, &event(2, VOICE_UPDATE, more));
        assert_eq!(voice.machine().partial(), Some("hola mundo"));
        // A recording event without a partial keeps the live text.
        let _ = voice.apply(
            &mut session,
            &event(3, VOICE_UPDATE, status(true, true, false)),
        );
        assert_eq!(voice.machine().partial(), Some("hola mundo"));

        // A manual stop clears it; the final transcript still delivers.
        assert!(voice.toggle());
        let (id, _) = sent(&voice.pump(&mut session));
        let _ = voice.apply(&mut session, &ok(&id, json!({"ok": true})));
        assert_eq!(voice.machine().partial(), None);
        let mut idle = status(true, false, false);
        idle["transcript"] = json!({"text": "hola mundo", "truncated": false});
        let applied = voice.apply(&mut session, &event(4, VOICE_UPDATE, idle));
        assert!(applied.transcript.is_some());
        assert_eq!(voice.machine().partial(), None);
    }

    #[test]
    fn a_partial_outside_recording_never_shows_and_cancel_clears() {
        let (mut voice, mut session) = seeded();
        assert!(voice.toggle());
        let (id, _) = sent(&voice.pump(&mut session));
        let _ = voice.apply(&mut session, &ok(&id, json!({"ok": true})));
        // The mic has not opened yet: an early partial is ignored.
        let mut early = status(true, false, false);
        early["partial"] = json!("too soon");
        let applied = voice.apply(&mut session, &event(1, VOICE_UPDATE, early));
        assert_eq!(voice.machine().partial(), None);
        assert!(
            applied.partial.is_none(),
            "a partial outside recording never reaches the composer"
        );

        let mut speaking = status(true, true, false);
        speaking["partial"] = json!("hola");
        let _ = voice.apply(&mut session, &event(2, VOICE_UPDATE, speaking));
        assert_eq!(voice.machine().partial(), Some("hola"));
        // Esc's cancel discards the audio and the live text with it.
        assert!(voice.cancel());
        assert!(!voice.toggle(), "do not overwrite the queued cancel");
        let (id, method) = sent(&voice.pump(&mut session));
        assert_eq!(method, "voice_cancel");
        assert!(!voice.toggle(), "do not stop behind a pending cancel");
        let _ = voice.apply(&mut session, &ok(&id, json!({"ok": true})));
        assert_eq!(voice.machine().partial(), None);
    }
}
