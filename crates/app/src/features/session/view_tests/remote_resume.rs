//! A tab of another machine and `/resume`: that machine's past
//! conversations, listed and resumed by its Gentle Shell over the relay, in
//! the same tab, and never this computer's session files.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use pi_rpc::Incoming;
use pi_rpc::desktop_rpc::{DesktopMethod, PROMPT_COMMAND, SCHEMA, WIDGET_KEY};
use pi_rpc::remote::relay;
use pi_rpc::remote::{Connection, RemoteSession, Stream};
use serde_json::{Value, json};

use super::super::SessionView;
use super::super::state::{BackendStatus, Link};
use crate::features::session::ReadSupport;
use crate::features::sessions::{Scope, SessionsEvent, SessionsView};

/// The attachment number the played host tags the tab's Desktop requests
/// with.
const TAG: u64 = 3;

/// The machine the tab follows, as its tab names it.
const MACHINE: &str = "studio";

/// The session's folder on [`MACHINE`].
const FOLDER: &str = "/srv/gentle-shell";

/// How long a played exchange may take before the test fails.
const PLAY_DEADLINE: Duration = Duration::from_secs(10);

/// A tab following session "7" of [`MACHINE`]. Its own folder is this
/// computer's (the workspace root): the screen browses [`FOLDER`].
fn remote_tab(cx: &mut TestAppContext) -> (Entity<SessionView>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    cx.add_window_view(|window, cx| {
        let at = crate::features::remote::SessionRef {
            machine: "ssh://me@studio".into(),
            machine_name: MACHINE.into(),
            session: "7".into(),
            title: "agent".into(),
        };
        let mut view = SessionView::new_remote(std::env::temp_dir(), at, window, cx);
        view.backend.started = true;
        view
    })
}

/// [`MACHINE`]'s server as the tab reaches it: what the tab sends arrives
/// on `host`, and what the host sends is handed to `session`, whose items
/// the tab applies.
struct Played {
    session: Arc<RemoteSession>,
    items: async_channel::Receiver<Incoming>,
    host: async_channel::Receiver<Value>,
    _host: Connection,
    /// Every message the tab sent, in order.
    sent: Vec<Value>,
}

impl Played {
    fn pair() -> (Connection, Connection) {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let tab = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let (host, _) = listener.accept().unwrap();
        let tab = Connection::plain(Stream::Tcp(tab), MACHINE.into()).unwrap();
        let host = Connection::plain(Stream::Tcp(host), "tab".into()).unwrap();
        (tab, host)
    }

    /// Follow session "7" through a loopback connection, attached.
    fn attach(view: &Entity<SessionView>, cx: &mut VisualTestContext) -> Self {
        let (tab, host) = Self::pair();
        let (session, items) = RemoteSession::new("7");
        session.attach(Arc::new(tab));
        view.update(cx, |view, _| {
            view.backend.status = BackendStatus::Ready(Link::Remote(session.clone()));
        });
        Self {
            session,
            items,
            host: host.incoming(),
            _host: host,
            sent: Vec::new(),
        }
    }

    /// Answer what the tab asks, as `answer` says, and hand it what comes
    /// back, until `done` holds once everything that arrived on either side
    /// was handled; a condition that doesn't come within [`PLAY_DEADLINE`]
    /// fails the test.
    fn play(
        &mut self,
        view: &Entity<SessionView>,
        cx: &mut VisualTestContext,
        answer: &dyn Fn(&Value) -> Vec<Value>,
        done: impl Fn(&mut VisualTestContext) -> bool,
    ) {
        let deadline = Instant::now() + PLAY_DEADLINE;
        loop {
            cx.run_until_parked();
            let mut moved = false;
            while let Ok(message) = self.host.try_recv() {
                moved = true;
                for reply in answer(&message) {
                    self.session.deliver(&reply);
                }
                self.sent.push(message);
            }
            let items: Vec<Incoming> = std::iter::from_fn(|| self.items.try_recv().ok()).collect();
            if !items.is_empty() {
                moved = true;
                view.update_in(cx, |view, window, cx| view.handle_batch(items, window, cx));
            }
            if !moved && done(cx) {
                return;
            }
            assert!(Instant::now() < deadline, "the played exchange never ended");
            if !moved {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    /// The Desktop requests the tab sent, as their documents.
    fn desktop(&self) -> Vec<Value> {
        self.sent
            .iter()
            .filter(|message| message["type"] == "desktop")
            .map(|message| serde_json::from_str(message["payload"].as_str().unwrap()).unwrap())
            .collect()
    }

    /// The params of every Desktop `method` request the tab sent.
    fn asked(&self, method: &str) -> Vec<Value> {
        self.desktop()
            .into_iter()
            .filter(|document| document["method"] == method)
            .map(|document| document["params"].clone())
            .collect()
    }
}

/// Losing the link after the relay queues its snapshot but before the UI
/// drains it must leave the startup action for the live attachment.
#[gpui::test]
fn workspace_startup_waits_out_a_disconnect(cx: &mut TestAppContext) {
    use super::super::state::{Preload, Provisional};

    let (tab, cx) = super::tab(cx);
    let mut played = Played::attach(&tab, cx);
    tab.update(cx, |view, cx| {
        view.backend.preload = Preload::Reading;
        view.models.provisional = Provisional::Reading;
        view.backend.pending_prompt = Some("!echo queued".into());
        view.workspace_linked(cx);
    });
    let session = played.session.clone();
    let stale = |message: &Value| {
        assert_eq!(message["type"], "attach");
        session.deliver(&relay::snapshot(
            "7",
            json!([]),
            json!({"sessionFile": "stale.jsonl"}),
            vec![],
        ));
        session.lost();
        Vec::new()
    };
    played.play(&tab, cx, &stale, |cx| {
        tab.read_with(cx, |view, _| view.reconnecting)
    });
    tab.read_with(cx, |view, _| {
        assert_eq!(view.backend.pending_prompt.as_deref(), Some("!echo queued"));
        assert!(view.transcript.items.is_empty());
        assert!(view.backend_booting());
    });

    // A replacement may already be ready by the time the UI drains the
    // previous attachment. Its readiness must not validate the stale path.
    let (old, _old_host) = Played::pair();
    played.session.attach(Arc::new(old));
    played.session.deliver(&relay::snapshot(
        "7",
        json!([]),
        json!({"sessionFile": "older.jsonl"}),
        vec![],
    ));
    played.session.lost();
    let (connection, host) = Played::pair();
    played.host = host.incoming();
    played._host = host;
    played.session.attach(Arc::new(connection));
    let snapshot = relay::snapshot(
        "7",
        json!([{"role": "user", "content": "saved"}]),
        json!({"sessionFile": "saved.jsonl", "thinkingLevel": "high"}),
        vec![],
    );
    played.session.deliver(&snapshot);
    tab.update_in(cx, |view, window, cx| {
        view.handle_batch([played.items.try_recv().unwrap()], window, cx);
        assert_eq!(view.backend.pending_prompt.as_deref(), Some("!echo queued"));
        assert!(view.session_file().is_none());
    });
    let answer = |message: &Value| {
        if message["type"] == "attach" {
            Vec::new()
        } else {
            studio(message)
        }
    };
    played.play(&tab, cx, &answer, |cx| {
        tab.read_with(cx, |view, _| {
            !view.reconnecting && view.active_shell.is_none()
        })
    });
    tab.read_with(cx, |view, _| {
        assert_eq!(view.session_file(), Some("saved.jsonl".into()));
        assert_eq!(view.models.thinking, "high");
        assert_eq!(view.models.provisional, Provisional::Off);
        assert_eq!(view.backend.preload, Preload::Off);
        assert!(view.backend.pending_prompt.is_none());
        assert_eq!(view.transcript.items.len(), 2);
    });

    // A request sent after processing another snapshot fences the wire:
    // any duplicate startup command would reach the host before it.
    played.session.deliver(&snapshot);
    tab.update_in(cx, |view, window, cx| {
        view.handle_batch([played.items.try_recv().unwrap()], window, cx);
    });
    let barrier = std::cell::Cell::new(false);
    let _response = played.session.request(json!({"type": "get_state"}));
    played.play(
        &tab,
        cx,
        &|message| {
            if message["command"]["type"] == "get_state" {
                barrier.set(true);
            }
            studio(message)
        },
        |_| barrier.get(),
    );
    let commands: Vec<_> = played
        .sent
        .iter()
        .filter(|message| message["command"]["type"] == "bash")
        .map(|message| &message["command"])
        .collect();
    assert_eq!(
        commands,
        [&json!({"type": "bash", "command": "echo queued", "excludeFromContext": false})]
    );
}

/// One of [`MACHINE`]'s saved sessions, as its Gentle Shell lists it.
fn listed(id: &str, project: &str, current: bool) -> Value {
    json!({"id": id, "name": null, "modified": 1_793_577_600_000u64, "messageCount": 3,
        "firstMessage": format!("Question in {project}"), "project": project, "current": current})
}

/// [`MACHINE`]'s session: a Gentle Shell with the Desktop extension that
/// lists its sessions (two of this folder, one of another) and switches by
/// id, when `sessions`.
fn studio_with(sessions: bool, message: &Value) -> Vec<Value> {
    let id = message["id"].as_str().unwrap_or_default();
    match message["type"].as_str() {
        Some("attach") => vec![relay::snapshot("7", json!([]), json!({}), vec![])],
        Some("request") => {
            let data = match message["command"]["type"].as_str() {
                Some("get_commands") => json!({"commands": [
                    {"name": "gentle:desktop", "description": "Handle a versioned Gentle Desktop RPC request", "source": "extension"},
                ]}),
                _ => json!({}),
            };
            vec![relay::response(
                "7",
                id,
                json!({"type": "response", "command": "x", "success": true, "data": data}),
            )]
        }
        Some("desktop") => {
            let payload = message["payload"].as_str().unwrap();
            let tagged = relay::desktop_command(payload, TAG).unwrap();
            let document: Value = serde_json::from_str(
                tagged["message"]
                    .as_str()
                    .unwrap()
                    .strip_prefix(&format!("{PROMPT_COMMAND} "))
                    .unwrap(),
            )
            .unwrap();
            let mut methods = vec!["capabilities", "get_snapshot"];
            if sessions {
                methods.extend(["list_sessions", "switch_session"]);
            }
            let params = &document["params"];
            let data = match document["method"].as_str() {
                Some("capabilities") => json!({
                    "schema": SCHEMA, "command": PROMPT_COMMAND, "widget": WIDGET_KEY,
                    "methods": methods, "events": [],
                }),
                Some("get_snapshot") => json!({"schema": SCHEMA, "sequence": 1, "state": {}}),
                Some("list_sessions") if sessions => {
                    let mut listed = vec![
                        listed("a", "gentle-shell", true),
                        listed("b", "gentle-shell", false),
                    ];
                    if params["scope"] == "all" {
                        listed.push(listed_other());
                    }
                    json!({"sessions": listed, "nextCursor": null})
                }
                Some("switch_session") if sessions => {
                    json!({"id": params["id"], "changed": true, "cancelled": false})
                }
                _ => return vec![handled(id)],
            };
            let line = json!({"schema": SCHEMA, "kind": "response",
                "requestId": document["requestId"], "ok": true, "data": data});
            let widget = json!({"type": "extension_ui_request", "id": "w", "method": "setWidget",
                "widgetKey": WIDGET_KEY, "widgetLines": [line.to_string()]});
            let record = relay::desktop_record(widget, TAG).expect("the tab's own answer");
            vec![handled(id), relay::event("7", record)]
        }
        _ => Vec::new(),
    }
}

/// Another project's session on [`MACHINE`], listed in "All".
fn listed_other() -> Value {
    listed("c", "other", false)
}

fn studio(message: &Value) -> Vec<Value> {
    studio_with(true, message)
}

/// The host's answer to a Desktop prompt it accepted.
fn handled(id: &str) -> Value {
    relay::response(
        "7",
        id,
        json!({"type": "response", "command": "prompt", "success": true,
            "data": {"disposition": "handled"}}),
    )
}

/// What the screen asked its window for, in order.
type Asked = Rc<RefCell<Vec<&'static str>>>;

/// `/resume` on `session`, as the workspace opens it for a remote tab: the
/// session's folder on its machine, no conversation file of this computer.
fn resume(
    session: &Entity<SessionView>,
    cx: &mut VisualTestContext,
) -> (Entity<SessionsView>, Asked) {
    let session = session.clone();
    let asked: Asked = Rc::default();
    let screen = cx.update(|window, cx| {
        let screen = cx.new(|cx| {
            SessionsView::new(
                PathBuf::from(FOLDER),
                None,
                Some(session),
                Vec::new(),
                window,
                cx,
            )
        });
        let log = asked.clone();
        cx.subscribe(&screen, move |_, event: &SessionsEvent, _| {
            log.borrow_mut().push(match event {
                SessionsEvent::Open { .. } => "open",
                SessionsEvent::NewSession => "new",
                SessionsEvent::Renamed { .. } => "renamed",
                SessionsEvent::Close => "close",
            });
        })
        .detach();
        screen
    });
    cx.run_until_parked();
    (screen, asked)
}

/// Whether `view`'s Shell has said whether it lists and switches sessions.
fn probed(view: &Entity<SessionView>, cx: &mut VisualTestContext) -> bool {
    view.read_with(cx, |view, _| {
        [DesktopMethod::ListSessions, DesktopMethod::SwitchSession]
            .into_iter()
            .all(|method| view.read_support(method) != ReadSupport::NotReady)
    })
}

/// Whether `screen` lists `count` sessions.
fn lists(screen: &Entity<SessionsView>, count: usize, cx: &mut VisualTestContext) -> bool {
    screen.read_with(cx, |screen, _| screen.listed_ids().len() == count)
}

/// `/resume` on a tab of another machine lists that machine's sessions of
/// the session's folder there (and of every project in "All") through its
/// Gentle Shell, and resumes the chosen one there, in the same tab: a
/// `switch_session` by id over the relay. Another project's conversation
/// there says it can't open here, naming the machine, and nothing opens a
/// tab of this computer or reads its session files.
#[gpui::test]
fn resume_on_a_remote_tab_lists_and_switches_on_its_machine(cx: &mut TestAppContext) {
    let (view, cx) = remote_tab(cx);
    let mut played = Played::attach(&view, cx);
    played.play(&view, cx, &studio, |cx| probed(&view, cx));

    let (screen, asked) = resume(&view, cx);
    played.play(&view, cx, &studio, |cx| lists(&screen, 2, cx));
    screen.read_with(cx, |screen, _| {
        assert!(!screen.on_this_computers_files());
        assert_eq!(screen.listed_ids(), ["a", "b"]);
    });
    assert_eq!(
        played.asked("list_sessions"),
        [json!({"scope": "project", "limit": 50})]
    );

    // Another project's conversation on that machine: not here, and not
    // in a new tab of this computer either.
    screen.update(cx, |screen, cx| screen.press_scope(Scope::All, cx));
    played.play(&view, cx, &studio, |cx| lists(&screen, 3, cx));
    screen.update(cx, |screen, cx| {
        assert_eq!(screen.listed_ids(), ["a", "b", "c"]);
        screen.press_open("c", cx);
    });
    cx.run_until_parked();
    screen.read_with(cx, |screen, _| {
        let error = screen.error_text().expect("a reason");
        assert!(error.contains(MACHINE), "{error}");
        assert!(!screen.on_this_computers_files());
    });
    assert!(played.asked("switch_session").is_empty());
    assert!(asked.borrow().is_empty(), "{:?}", asked.borrow());

    // This folder's: switched there by id, and the screen closes.
    screen.update(cx, |screen, cx| screen.press_open("b", cx));
    played.play(&view, cx, &studio, |_| !asked.borrow().is_empty());
    assert_eq!(
        played.asked("switch_session"),
        [json!({"id": "b", "scope": "project"})]
    );
    assert_eq!(*asked.borrow(), ["close"]);
}

#[gpui::test]
fn resume_on_a_served_workspace_shows_the_selected_history(cx: &mut TestAppContext) {
    use gentle_core::transcript::{Item, NoticeLevel};

    let (view, cx) = super::tab_in(cx, PathBuf::from(FOLDER));
    view.update(cx, |view, cx| {
        view.follow_served(Some("7".into()));
        crate::shared::language::use_for_test("es", cx);
    });
    let mut played = Played::attach(&view, cx);
    view.update(cx, |view, cx| view.workspace_linked(cx));
    let initial = |message: &Value| {
        let mut replies = studio(message);
        if message["type"] == "attach" {
            replies[0]["messages"] = json!([{"role":"user", "content":"anterior"}]);
            replies[0]["omittedMessages"] = json!(2);
        }
        replies
    };
    played.play(&view, cx, &initial, |cx| probed(&view, cx));
    view.read_with(cx, |view, _| {
        assert!(matches!(view.transcript.items.as_slice(),
            [Item::User { text, .. }, Item::Notice { level: NoticeLevel::Warning, .. }]
            if text == "anterior"));
    });
    let (screen, asked) = resume(&view, cx);
    played.play(&view, cx, &studio, |cx| lists(&screen, 2, cx));
    screen.update(cx, |screen, cx| screen.press_open("b", cx));
    let selected = |message: &Value| {
        let mut replies = studio(message);
        if message["command"]["type"] == "get_messages" {
            replies[0]["record"]["data"] = json!({
                "messages": [{"role":"user", "content":"elegida"}], "omittedMessages": 1
            });
        }
        replies
    };
    played.play(&view, cx, &selected, |cx| {
        !asked.borrow().is_empty() && view.read_with(cx, |view, _| view.transcript.items.len() == 2)
    });
    assert_eq!(*asked.borrow(), ["close"]);
    assert_eq!(played.asked("switch_session"), [json!({"id":"b"})]);
    view.read_with(cx, |view, _| {
        assert!(matches!(view.transcript.items.as_slice(),
            [Item::User { text, .. }, Item::Notice { level: NoticeLevel::Warning, text: warning }]
            if text == "elegida" && warning == "Se omitieron mensajes porque la conversación era demasiado grande para cargarla completa. La conversación completa sigue guardada en el disco."));
    });
}

#[gpui::test]
fn resume_omitted_history_is_reported_once_even_when_no_message_fits(cx: &mut TestAppContext) {
    use gentle_core::transcript::{Item, NoticeLevel};

    let (view, cx) = remote_tab(cx);
    let mut played = Played::attach(&view, cx);
    const WARNING: &str = "Some messages were left out because the conversation was too large to load in full. The full conversation is still saved on disk.";
    let suffix = json!([{"role":"user", "content":"latest"}]);
    let history = |message: &Value| {
        let mut replies = studio(message);
        if message["type"] == "attach" {
            replies[0]["messages"] = suffix.clone();
            replies[0]["omittedMessages"] = json!(2);
        } else if message["command"]["type"] == "get_messages" {
            replies[0]["record"]["data"] = json!({"messages": suffix, "omittedMessages": 2});
        }
        replies
    };
    let check_suffix = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| {
            assert!(matches!(view.transcript.items.as_slice(),
                [Item::User { text, .. }, Item::Notice { level: NoticeLevel::Warning, text: warning }]
                if text == "latest" && warning == WARNING));
        });
    };
    played.play(&view, cx, &history, |cx| probed(&view, cx));
    check_suffix(cx);
    // Workspace startup requests the same history after the snapshot.
    view.update(cx, |view, cx| {
        view.transcript.notice(NoticeLevel::Info, "stale".into());
        view.refresh_state(cx);
    });
    played.play(&view, cx, &history, |cx| {
        view.read_with(cx, |view, _| view.transcript.items.len() == 2)
    });
    check_suffix(cx);

    let (screen, asked) = resume(&view, cx);
    played.play(&view, cx, &studio, |cx| lists(&screen, 2, cx));
    screen.update(cx, |screen, cx| screen.press_open("b", cx));
    let empty = |message: &Value| {
        let mut replies = studio(message);
        if message["command"]["type"] == "get_messages" {
            replies[0]["record"]["data"] = json!({"messages": [], "omittedMessages": 1});
        }
        replies
    };
    played.play(&view, cx, &empty, |cx| {
        !asked.borrow().is_empty()
            && view.read_with(cx, |view, _| !view.transcript.items.is_empty())
    });
    view.read_with(cx, |view, _| {
        assert!(matches!(view.transcript.items.as_slice(),
            [Item::Notice { level: NoticeLevel::Warning, text }]
            if text == WARNING));
    });

    // A complete reply from an older host carries no omission metadata.
    view.update(cx, |view, cx| view.refresh_state(cx));
    let full = |message: &Value| {
        let mut replies = studio(message);
        if message["command"]["type"] == "get_messages" {
            replies[0]["record"]["data"] = json!({"messages": suffix});
        }
        replies
    };
    played.play(&view, cx, &full, |cx| {
        view.read_with(cx, |view, _| {
            matches!(view.transcript.items.as_slice(), [Item::User { text, .. }] if text == "latest")
        })
    });
}

/// `/resume` on `view` says why it lists nothing, naming [`MACHINE`], and
/// never reads this computer's session files instead.
fn names_the_machine(view: &Entity<SessionView>, cx: &mut VisualTestContext) {
    let (screen, asked) = resume(view, cx);
    // Past the wait for a tab still probing: nothing changes its mind.
    cx.executor()
        .advance_clock(crate::features::session::READ_DECIDE_WAIT * 2);
    cx.run_until_parked();
    screen.read_with(cx, |screen, _| {
        assert!(!screen.on_this_computers_files());
        assert!(screen.listed_ids().is_empty());
        let error = screen.error_text().expect("a reason");
        assert!(error.contains(MACHINE), "{error}");
    });
    // A session id typed into the filter never opens a file of this
    // computer either.
    screen.update(cx, |screen, cx| screen.press_open("a", cx));
    cx.run_until_parked();
    assert!(asked.borrow().is_empty(), "{:?}", asked.borrow());
}

/// A machine whose Gentle Shell doesn't list its sessions (a gentle-pi
/// from before `list_sessions`): the screen says so, naming the machine.
#[gpui::test]
fn resume_on_a_remote_shell_without_sessions_names_the_machine(cx: &mut TestAppContext) {
    let (view, cx) = remote_tab(cx);
    let mut played = Played::attach(&view, cx);
    let studio = |message: &Value| studio_with(false, message);
    played.play(&view, cx, &studio, |cx| probed(&view, cx));
    names_the_machine(&view, cx);
    assert!(played.asked("list_sessions").is_empty());
}

/// A remote session that is gone: the same, never this computer's files.
#[gpui::test]
fn resume_on_a_remote_session_that_ended_names_the_machine(cx: &mut TestAppContext) {
    let (view, cx) = remote_tab(cx);
    view.update(cx, |view, _| {
        view.backend.status = BackendStatus::Exited(None)
    });
    names_the_machine(&view, cx);
}

/// A remote tab still connecting (its Shell hasn't said what it offers):
/// past the wait the screen says so, naming the machine, instead of reading
/// this computer's files.
#[gpui::test]
fn resume_on_a_remote_tab_still_connecting_names_the_machine(cx: &mut TestAppContext) {
    let (view, cx) = remote_tab(cx);
    names_the_machine(&view, cx);
}
