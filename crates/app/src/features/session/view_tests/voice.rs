//! The composer's voice dictation wiring: the mic toggle's round trip, the
//! install confirmation, Esc's cancel and the transcript's insertion, on a
//! real tab whose Desktop channel is fed the records Gentle Shell would
//! send. No backend runs: while an action is asked the shared slot is held
//! by another request, so the intent queues exactly as it does behind a
//! permission dialog, and the pump's request is taken by hand.

use super::{
    SessionView, composer_text, drawn, press_enter, response, rooted_tab, type_text, widget,
};
use gpui_kit::{Entity, TestAppContext, VisualTestContext};
use pi_rpc::desktop_rpc::{DesktopMethod, PROMPT_COMMAND, SCHEMA, WIDGET_KEY};
use serde_json::{Value, json};

fn status(installed: bool, recording: bool, transcribing: bool) -> Value {
    json!({
        "installed": installed, "installing": false, "download": null,
        "recording": recording, "transcribing": transcribing, "error": null,
    })
}

fn event(seq: u64, data: Value) -> pi_rpc::UiRequest {
    widget(json!({
        "schema": SCHEMA, "kind": "event", "seq": seq, "event": "voice_update", "data": data,
    }))
}

/// A tab whose channel advertises the voice domain and whose first status
/// read has landed.
fn voice_tab(
    installed: bool,
    cx: &mut TestAppContext,
) -> (Entity<SessionView>, &mut VisualTestContext) {
    let (view, cx) = rooted_tab(cx);
    view.update(cx, |view, _| {
        let desktop = &mut view.desktop;
        let probe = desktop.ready(true).sends.remove(0);
        let snapshot = desktop
            .ui(&response(
                probe.request.request_id(),
                json!({
                    "schema": SCHEMA, "command": PROMPT_COMMAND, "widget": WIDGET_KEY,
                    "methods": ["capabilities", "get_snapshot", "voice_status",
                                "voice_install", "voice_start", "voice_stop", "voice_cancel"],
                    "events": ["voice_update"],
                }),
            ))
            .sends
            .remove(0);
        desktop.ui(&response(
            snapshot.request.request_id(),
            json!({"schema": SCHEMA, "sequence": 1, "state": {}}),
        ));
        let seed = desktop.voice_pump().sends.remove(0);
        assert_eq!(seed.request.method().as_str(), "voice_status");
        desktop.voice_apply(&response(
            seed.request.request_id(),
            status(installed, false, false),
        ));
    });
    (view, cx)
}

/// Hold the shared slot, as a permission dialog would: the next voice
/// action queues instead of reaching a transport this test does not run.
fn occupy(view: &Entity<SessionView>, cx: &mut VisualTestContext) {
    view.update(cx, |view, _| {
        view.desktop
            .session()
            .issue(DesktopMethod::GetSnapshot)
            .unwrap();
    });
}

/// Free the slot and take the request the voice pump sends, as (id, wire
/// method), without handing it to a transport.
fn pump(view: &Entity<SessionView>, cx: &mut VisualTestContext) -> (String, String) {
    view.update(cx, |view, _| {
        view.desktop.session().abandon();
        let applied = view.desktop.voice_pump();
        let send = applied.sends.into_iter().next().expect("one request");
        (
            send.request.request_id().to_string(),
            send.request.method().as_str().to_string(),
        )
    })
}

/// Answer the pending voice request and run the wiring's effects.
fn answer(view: &Entity<SessionView>, cx: &mut VisualTestContext, id: &str, data: Value) {
    feed(view, cx, &response(id, data));
}

/// Route the widget through the same stream and repaint path as the backend.
fn feed(view: &Entity<SessionView>, cx: &mut VisualTestContext, request: &pi_rpc::UiRequest) {
    view.update_in(cx, |view, window, cx| {
        view.stream_batch([pi_rpc::Incoming::Ui(request.clone())], window, cx);
    });
    cx.run_until_parked();
}

/// Put the caret at the end of the draft, as typing leaves it (`set_value`
/// resets it to the start on a multi-line input).
fn caret_to_end(view: &Entity<SessionView>, cx: &mut VisualTestContext) {
    view.update(cx, |view, cx| {
        view.composer.update(cx, |state, cx| {
            let end = state.value().len();
            state.set_selected_range(end..end, cx);
        });
    });
}

/// Accept a start and retain its deadline token without a live transport.
fn accepted_start(view: &Entity<SessionView>, cx: &mut VisualTestContext) -> u64 {
    occupy(view, cx);
    view.update(cx, |view, cx| view.toggle_voice(cx));
    let start = view.update(cx, |view, _| {
        view.desktop.session().abandon();
        view.desktop.voice_pump().sends.remove(0)
    });
    assert_eq!(start.request.method(), DesktopMethod::VoiceStart);
    answer(view, cx, start.request.request_id(), json!({"ok": true}));
    start.generation
}

fn recording(view: &Entity<SessionView>, cx: &mut VisualTestContext) {
    accepted_start(view, cx);
    feed(view, cx, &event(2, status(true, true, false)));
}

/// Stop the recording: toggle, take the stop request, answer it.
fn stop(view: &Entity<SessionView>, cx: &mut VisualTestContext) {
    occupy(view, cx);
    view.update(cx, |view, cx| view.toggle_voice(cx));
    let (id, method) = pump(view, cx);
    assert_eq!(method, "voice_stop");
    answer(view, cx, &id, json!({"ok": true}));
}

fn partial_event(seq: u64, text: &str) -> pi_rpc::UiRequest {
    let mut speaking = status(true, true, false);
    speaking["partial"] = json!(text);
    event(seq, speaking)
}

fn final_event(seq: u64, text: &str) -> pi_rpc::UiRequest {
    let mut idle = status(true, false, false);
    idle["transcript"] = json!({"text": text, "truncated": false});
    event(seq, idle)
}

#[gpui::test]
fn the_toggle_round_trip_inserts_the_transcript_without_sending(cx: &mut TestAppContext) {
    let (view, cx) = voice_tab(true, cx);
    view.read_with(cx, |view, _| {
        assert!(view.desktop.voice().available());
    });

    occupy(&view, cx);
    view.update(cx, |view, cx| view.toggle_voice(cx));
    cx.run_until_parked();
    assert!(drawn(cx, "voice-starting"));
    assert!(!drawn(cx, "voice-recording-pulse"));
    let (id, method) = pump(&view, cx);
    assert_eq!(method, "voice_start");
    view.update(cx, |view, cx| view.toggle_voice(cx));
    answer(&view, cx, &id, json!({"ok": true}));
    assert!(drawn(cx, "voice-starting"));
    feed(&view, cx, &event(2, status(true, true, false)));
    assert!(!drawn(cx, "voice-starting"));
    assert!(drawn(cx, "voice-recording-pulse"));

    occupy(&view, cx);
    view.update(cx, |view, cx| view.toggle_voice(cx));
    let (id, method) = pump(&view, cx);
    assert_eq!(method, "voice_stop");
    answer(&view, cx, &id, json!({"ok": true}));
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.desktop.voice().machine().phase(),
            gentle_core::voice::VoicePhase::Transcribing
        );
    });

    let mut idle = status(true, false, false);
    idle["transcript"] = json!({"text": "hola mundo", "truncated": false});
    feed(&view, cx, &event(3, idle));
    assert_eq!(composer_text(&view, cx), "hola mundo");
    // Inserted, never sent: no prompt went anywhere, and a later payload
    // never re-inserts the one-shot transcript.
    feed(&view, cx, &event(4, status(true, false, false)));
    assert_eq!(composer_text(&view, cx), "hola mundo");
    view.read_with(cx, |view, _| assert!(view.pasted.is_empty()));
}

#[gpui::test]
fn a_start_without_worker_updates_offers_a_status_check_not_another_start(cx: &mut TestAppContext) {
    let (view, cx) = voice_tab(true, cx);
    type_text(&view, cx, "draft");
    let generation = accepted_start(&view, cx);
    feed(&view, cx, &event(2, status(true, false, false)));
    assert!(drawn(cx, "voice-starting"));

    // The worker exits without a recording or terminal event. Fire the
    // original request's deadline while another slice holds the slot.
    occupy(&view, cx);
    view.update(cx, |view, cx| {
        let applied = view.desktop.voice_expire(generation);
        view.apply_voice(applied, cx);
        view.sync_voice(cx);
        assert_eq!(
            view.desktop.session().pending().unwrap().1,
            DesktopMethod::GetSnapshot
        );
    });
    assert!(drawn(cx, "voice-starting"));
    let (id, method) = pump(&view, cx);
    assert_eq!(method, "voice_status");
    answer(&view, cx, &id, status(true, false, false));
    assert!(!drawn(cx, "voice-starting"));
    assert!(drawn(cx, "voice-button"));
    assert_eq!(composer_text(&view, cx), "draft");
    occupy(&view, cx);
    view.update(cx, |view, cx| view.toggle_voice(cx));
    assert_eq!(pump(&view, cx).1, "voice_status");
}

#[gpui::test]
fn a_failed_start_check_offers_status_not_a_second_start(cx: &mut TestAppContext) {
    let (view, cx) = voice_tab(true, cx);
    let generation = accepted_start(&view, cx);
    view.update(cx, |view, cx| {
        view.desktop.voice_expire(generation);
        // No transport: the normal send path expires the check immediately.
        view.sync_voice(cx);
    });
    assert!(!drawn(cx, "voice-starting"));
    assert!(drawn(cx, "voice-button"));
    occupy(&view, cx);
    view.update(cx, |view, cx| {
        assert!(view.desktop.voice().recording(), "Esc still owns the mic");
        assert!(!view.desktop.voice_stop());
        view.toggle_voice(cx);
    });
    let (id, method) = pump(&view, cx);
    assert_eq!(method, "voice_status");
    answer(&view, cx, &id, status(true, true, false));
    assert!(drawn(cx, "voice-recording-pulse"));
}

#[gpui::test]
fn a_long_transcript_becomes_a_paste_chip(cx: &mut TestAppContext) {
    let (view, cx) = voice_tab(true, cx);
    occupy(&view, cx);
    view.update(cx, |view, cx| view.toggle_voice(cx));
    let (id, _) = pump(&view, cx);
    answer(&view, cx, &id, json!({"ok": true}));
    feed(&view, cx, &event(2, status(true, true, false)));
    occupy(&view, cx);
    view.update(cx, |view, cx| view.toggle_voice(cx));
    let (id, _) = pump(&view, cx);
    answer(&view, cx, &id, json!({"ok": true}));

    let long = "dictated line\n".repeat(8);
    let mut idle = status(true, false, false);
    idle["transcript"] = json!({"text": long, "truncated": true});
    feed(&view, cx, &event(3, idle));
    // The paste path's own semantics: the token chip at the cursor, the
    // text kept for the send, nothing auto-sent.
    assert!(composer_text(&view, cx).contains("[Pasted text #1]"));
    view.read_with(cx, |view, _| {
        assert_eq!(view.pasted.len(), 1);
        assert_eq!(view.pasted[0].text, long);
    });
}

#[gpui::test]
fn first_use_confirms_the_download_before_any_install(cx: &mut TestAppContext) {
    let (view, cx) = voice_tab(false, cx);
    // The toggle opens the app's confirmation; nothing is sent.
    view.update(cx, |view, cx| view.toggle_voice(cx));
    view.update(cx, |view, _| {
        assert!(view.desktop.voice().confirming());
        assert!(view.desktop.session().pending().is_none());
    });
    // Declining sends nothing.
    view.update(cx, |view, cx| view.dismiss_voice_install(cx));
    view.update(cx, |view, cx| view.toggle_voice(cx));
    occupy(&view, cx);
    view.update(cx, |view, cx| view.confirm_voice_install(cx));
    let (id, method) = pump(&view, cx);
    assert_eq!(method, "voice_install");
    answer(&view, cx, &id, json!({"started": true}));
    view.read_with(cx, |view, _| {
        assert!(view.desktop.voice().machine().installing());
    });

    let mut progress = status(false, false, false);
    progress["installing"] = json!(true);
    progress["download"] = json!({"done_bytes": 100, "total_bytes": 670});
    feed(&view, cx, &event(2, progress));
    view.read_with(cx, |view, _| {
        let download = view.desktop.voice().machine().download().expect("progress");
        assert_eq!(download.done_bytes, 100);
        assert_eq!(download.total_bytes, 670);
    });
    feed(&view, cx, &event(3, status(true, false, false)));
    view.read_with(cx, |view, _| {
        assert!(view.desktop.voice().machine().installed());
    });
}

#[gpui::test]
fn esc_while_recording_cancels_and_preserves_the_draft(cx: &mut TestAppContext) {
    let (view, cx) = voice_tab(true, cx);
    type_text(&view, cx, "draft text");
    occupy(&view, cx);
    view.update(cx, |view, cx| view.toggle_voice(cx));
    let (id, _) = pump(&view, cx);
    answer(&view, cx, &id, json!({"ok": true}));
    feed(&view, cx, &event(2, status(true, true, false)));

    // Esc closes the recording first: the cancel queues behind the held
    // slot, exactly as a stop would.
    occupy(&view, cx);
    view.update_in(cx, |view, window, cx| {
        view.abort(&super::super::Abort, window, cx);
    });
    // Enter must neither overwrite a queued cancel nor arm a later
    // transcript for submission while cancel is on the wire.
    press_enter(&view, cx);
    view.read_with(cx, |view, _| assert!(!view.voice_send_pending));
    let (id, method) = pump(&view, cx);
    assert_eq!(method, "voice_cancel");
    press_enter(&view, cx);
    view.read_with(cx, |view, _| assert!(!view.voice_send_pending));
    answer(&view, cx, &id, json!({"ok": true}));
    view.update(cx, |view, _| {
        assert!(view.desktop.voice_pump().sends.is_empty());
        assert_eq!(
            view.desktop.voice().machine().phase(),
            gentle_core::voice::VoicePhase::Idle
        );
    });
    assert_eq!(composer_text(&view, cx), "draft text");
}

#[gpui::test]
fn a_peer_without_voice_or_before_the_seed_shows_no_mic(cx: &mut TestAppContext) {
    // No voice domain at all.
    let (view, cx) = rooted_tab(cx);
    view.update(cx, |view, _| {
        let desktop = &mut view.desktop;
        let probe = desktop.ready(true).sends.remove(0);
        let snapshot = desktop
            .ui(&response(
                probe.request.request_id(),
                json!({
                    "schema": SCHEMA, "command": PROMPT_COMMAND, "widget": WIDGET_KEY,
                    "methods": ["capabilities", "get_snapshot"], "events": [],
                }),
            ))
            .sends
            .remove(0);
        desktop.ui(&response(
            snapshot.request.request_id(),
            json!({"schema": SCHEMA, "sequence": 1, "state": {}}),
        ));
    });
    view.update(cx, |view, cx| view.toggle_voice(cx));
    view.update(cx, |view, _| {
        assert!(!view.desktop.voice().available());
        assert!(view.desktop.session().pending().is_none());
        assert!(view.desktop.voice_pump().sends.is_empty());
    });

    // The domain offered, but the first status not answered yet.
    let (view, cx) = rooted_tab(cx);
    view.update(cx, |view, _| {
        let desktop = &mut view.desktop;
        let probe = desktop.ready(true).sends.remove(0);
        let snapshot = desktop
            .ui(&response(
                probe.request.request_id(),
                json!({
                    "schema": SCHEMA, "command": PROMPT_COMMAND, "widget": WIDGET_KEY,
                    "methods": ["capabilities", "get_snapshot", "voice_status",
                                "voice_install", "voice_start", "voice_stop", "voice_cancel"],
                    "events": ["voice_update"],
                }),
            ))
            .sends
            .remove(0);
        desktop.ui(&response(
            snapshot.request.request_id(),
            json!({"schema": SCHEMA, "sequence": 1, "state": {}}),
        ));
        assert!(!desktop.voice().available(), "no mic before the seed");
        let seed = desktop.voice_pump().sends.remove(0);
        assert_eq!(seed.request.method().as_str(), "voice_status");
    });
}

#[gpui::test]
fn an_error_event_notifies_and_preserves_the_draft(cx: &mut TestAppContext) {
    let (view, cx) = voice_tab(true, cx);
    type_text(&view, cx, "draft text");
    occupy(&view, cx);
    view.update(cx, |view, cx| view.toggle_voice(cx));
    let (id, _) = pump(&view, cx);
    answer(&view, cx, &id, json!({"ok": true}));
    feed(&view, cx, &event(2, status(true, true, false)));

    let mut failed = status(true, false, false);
    failed["error"] = json!("capture_failed");
    feed(&view, cx, &event(3, failed));
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.desktop.voice().machine().error(),
            Some(gentle_core::voice::VoiceError::CaptureFailed)
        );
        assert_eq!(
            view.desktop.voice().machine().phase(),
            gentle_core::voice::VoicePhase::Idle
        );
    });
    assert_eq!(composer_text(&view, cx), "draft text");
}

#[gpui::test]
fn partials_live_inside_the_draft_as_a_provisional_region(cx: &mut TestAppContext) {
    let (view, cx) = voice_tab(true, cx);
    type_text(&view, cx, "draft text");
    caret_to_end(&view, cx);
    recording(&view, cx);

    // The mic opens: the button pulses before any text is recognized, and
    // the draft is still exactly the user's.
    assert!(drawn(cx, "voice-recording-pulse"));
    assert_eq!(composer_text(&view, cx), "draft text");

    // The first partial inserts at the cursor; each later one replaces
    // exactly that region, never appending.
    feed(&view, cx, &partial_event(3, "hola"));
    assert_eq!(composer_text(&view, cx), "draft texthola");
    feed(&view, cx, &partial_event(4, "hola mundo"));
    assert_eq!(composer_text(&view, cx), "draft texthola mundo");

    // Text the user types after the region survives the next replacement.
    view.update_in(cx, |view, window, cx| {
        view.composer.update(cx, |state, cx| {
            state.insert(" tail", window, cx);
        });
    });
    feed(&view, cx, &partial_event(5, "hola mundo cruel"));
    assert_eq!(composer_text(&view, cx), "draft texthola mundo cruel tail");

    // Stop: the pulse leaves, the provisional stays until the final commit.
    stop(&view, cx);
    assert!(!drawn(cx, "voice-recording-pulse"));
    assert_eq!(composer_text(&view, cx), "draft texthola mundo cruel tail");
    feed(&view, cx, &final_event(6, "final text"));
    assert_eq!(composer_text(&view, cx), "draft textfinal text tail");
    view.read_with(cx, |view, _| {
        assert!(view.voice_provisional.is_none(), "committed, tracking gone");
    });
}

#[gpui::test]
fn send_while_recording_cuts_commits_and_submits(cx: &mut TestAppContext) {
    let (view, cx) = voice_tab(true, cx);
    caret_to_end(&view, cx);
    recording(&view, cx);
    feed(&view, cx, &partial_event(3, "hola mundo"));
    assert_eq!(composer_text(&view, cx), "hola mundo");

    // Enter cuts the transcription instead of sending the provisional draft.
    occupy(&view, cx);
    press_enter(&view, cx);
    view.read_with(cx, |view, _| assert!(view.voice_send_pending));
    let (id, method) = pump(&view, cx);
    assert_eq!(method, "voice_stop");
    answer(&view, cx, &id, json!({"ok": true}));

    // The final commits over the provisional and the pending send fires.
    // The headless tab has no backend, so submit's send step is the shared
    // no-op the other submit tests document; the consumed flag is the
    // wiring's observable decision.
    feed(&view, cx, &final_event(4, "hola mundo final"));
    assert_eq!(composer_text(&view, cx), "hola mundo final");
    view.read_with(cx, |view, _| {
        assert!(!view.voice_send_pending, "the pending send was consumed");
        assert!(view.voice_provisional.is_none());
    });
}

#[gpui::test]
fn a_no_speech_send_keeps_the_draft_and_does_not_submit(cx: &mut TestAppContext) {
    let (view, cx) = voice_tab(true, cx);
    type_text(&view, cx, "keep me");
    caret_to_end(&view, cx);
    recording(&view, cx);
    feed(&view, cx, &partial_event(3, "hola"));
    assert_eq!(composer_text(&view, cx), "keep mehola");

    occupy(&view, cx);
    press_enter(&view, cx);
    let (id, method) = pump(&view, cx);
    assert_eq!(method, "voice_stop");
    answer(&view, cx, &id, json!({"ok": true}));

    let mut failed = status(true, false, false);
    failed["error"] = json!("no_speech");
    feed(&view, cx, &event(4, failed));
    // The provisional leaves, the user's draft stays, nothing was submitted.
    assert_eq!(composer_text(&view, cx), "keep me");
    view.read_with(cx, |view, _| {
        assert!(!view.voice_send_pending);
        assert!(view.voice_provisional.is_none());
        assert_eq!(
            view.desktop.voice().machine().error(),
            Some(gentle_core::voice::VoiceError::NoSpeech)
        );
    });
}

#[gpui::test]
fn esc_removes_the_provisional_and_preserves_the_draft(cx: &mut TestAppContext) {
    let (view, cx) = voice_tab(true, cx);
    type_text(&view, cx, "draft text");
    caret_to_end(&view, cx);
    recording(&view, cx);
    feed(&view, cx, &partial_event(3, "hola"));
    assert_eq!(composer_text(&view, cx), "draft texthola");

    occupy(&view, cx);
    view.update_in(cx, |view, window, cx| {
        view.abort(&super::super::Abort, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(composer_text(&view, cx), "draft text");
    let (id, method) = pump(&view, cx);
    assert_eq!(method, "voice_cancel");
    answer(&view, cx, &id, json!({"ok": true}));
    assert_eq!(composer_text(&view, cx), "draft text");
}

#[gpui::test]
fn a_long_final_replaces_the_region_with_a_paste_chip(cx: &mut TestAppContext) {
    let (view, cx) = voice_tab(true, cx);
    type_text(&view, cx, "keep ");
    caret_to_end(&view, cx);
    recording(&view, cx);
    feed(&view, cx, &partial_event(3, "short"));
    stop(&view, cx);

    let long = "dictated line\n".repeat(8);
    feed(&view, cx, &final_event(4, &long));
    let text = composer_text(&view, cx);
    assert!(text.contains("[Pasted text #1]"), "{text}");
    assert!(text.starts_with("keep "), "{text}");
    assert!(!text.contains("short"), "{text}");
    view.read_with(cx, |view, _| {
        assert_eq!(view.pasted.len(), 1);
        assert_eq!(view.pasted[0].text, long);
        assert!(view.voice_provisional.is_none());
    });
}

#[gpui::test]
fn a_user_edit_inside_the_region_detaches_without_clobbering(cx: &mut TestAppContext) {
    let (view, cx) = voice_tab(true, cx);
    caret_to_end(&view, cx);
    recording(&view, cx);
    feed(&view, cx, &partial_event(3, "hola"));
    assert_eq!(composer_text(&view, cx), "hola");

    // The user edits inside the provisional region: tracking detaches and
    // their text is never clobbered by the next partial.
    view.update_in(cx, |view, window, cx| {
        view.composer.update(cx, |state, cx| {
            state.set_selected_range(0..4, cx);
            state.replace("X", window, cx);
        });
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| assert!(view.voice_provisional.is_none()));
    feed(&view, cx, &partial_event(4, "nuevo"));
    let text = composer_text(&view, cx);
    assert!(text.contains('X'), "{text}");
    assert!(text.contains("nuevo"), "{text}");
}
