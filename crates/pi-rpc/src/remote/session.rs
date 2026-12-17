//! The device side of the session relay: one of a host's sessions followed
//! through this computer's [`Connection`] to it, as a tab follows its own
//! backend. What the host sends for the session comes out as the
//! [`Incoming`] items a [`crate::PiProcess`] gives, plus four events of
//! the relay's own ([`SNAPSHOT`], [`RESOLVED`], [`RECONNECTING`],
//! [`RECORD_DROPPED`]); requests go out as `request` messages and come
//! back by id, answers as `answer`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use super::Connection;
use super::relay as wire;
use crate::{Incoming, Record, Response, UiAnswer, parse_record};

/// The host's snapshot of the session: `messages` and `state` as
/// `get_messages` and `get_state` give them. Its open questions follow as
/// UI requests.
pub const SNAPSHOT: &str = "remote_snapshot";
/// The question `id` was answered, from anywhere, or ended unanswered.
pub const RESOLVED: &str = "remote_resolved";
/// The connection to the host was lost; a [`SNAPSHOT`] comes once it is back.
pub const RECONNECTING: &str = "remote_reconnecting";
/// The host dropped one of the session's records, over the relay's line
/// limit; the session goes on, and the [`SNAPSHOT`] just before this
/// brought the tab up to date without it.
pub const RECORD_DROPPED: &str = "remote_record_dropped";

/// How many items a tab can have queued: many UI updates' worth (an update
/// applies what arrived within a time budget), so a long turn's burst of
/// tool events never fills it while the tab keeps reading. Only a tab that
/// stopped reading reaches it, and then it is brought up to date with a
/// fresh snapshot instead ([`RemoteSession::resync`]). Two slots beyond it
/// stay for a diagnostic and an exit.
const TAB_BACKLOG: usize = 4096;

/// A host's session followed from this computer.
pub struct RemoteSession {
    session: String,
    state: Mutex<Link>,
    next_id: AtomicU64,
    incoming: async_channel::Sender<Incoming>,
    /// The tab's end of `incoming`, to drop what it can no longer use.
    queued: async_channel::WeakReceiver<Incoming>,
}

#[derive(Default)]
struct Link {
    /// Set while attached through a live connection.
    connection: Option<Arc<Connection>>,
    /// Whether the tab still follows the session: the host has not
    /// detached it, nor has the tab.
    following: bool,
    /// Only forward session records once this attachment has its snapshot.
    snapshot: bool,
    history_paging: bool,
    /// A record was dropped and the tab has not been told: the next
    /// snapshot says so.
    dropped: bool,
    /// A resync's detach is not answered yet: until its `detached`, the
    /// attachment it ended may still send (the host sends nothing of it
    /// after that answer).
    stale: bool,
    attachment: u64,
    pending: HashMap<String, async_channel::Sender<Response>>,
}

impl Link {
    /// No request survives the attachment that sent it, even when the next
    /// attachment uses the same machine connection.
    fn disconnect(&mut self) -> Option<Arc<Connection>> {
        self.attachment = self.attachment.wrapping_add(1);
        self.snapshot = false;
        self.stale = false;
        self.history_paging = false;
        self.pending.clear();
        self.connection.take()
    }
}

impl RemoteSession {
    /// Follow the host's session `session`; the receiver gets what it sends.
    pub fn new(session: &str) -> (Arc<Self>, async_channel::Receiver<Incoming>) {
        let (incoming, rx) = async_channel::bounded(TAB_BACKLOG + 2);
        let follower = Arc::new(Self {
            session: session.to_string(),
            state: Mutex::new(Link {
                following: true,
                ..Link::default()
            }),
            next_id: AtomicU64::new(1),
            incoming,
            queued: rx.downgrade(),
        });
        (follower, rx)
    }

    /// The host's id of the session.
    pub fn session(&self) -> &str {
        &self.session
    }

    /// Whether the tab still follows the session.
    pub fn following(&self) -> bool {
        self.state.lock().unwrap().following
    }

    /// A queued snapshot can outlive its attachment, even when the new
    /// attachment has already delivered a snapshot of its own.
    pub fn current_snapshot(&self, event: &Value) -> bool {
        let link = self.state.lock().unwrap();
        link.snapshot && event["attachment"].as_u64() == Some(link.attachment)
    }

    /// Attach through `connection`: the host answers with a fresh snapshot.
    pub fn attach(&self, connection: Arc<Connection>) {
        self.attach_locked(&mut self.state.lock().unwrap(), connection);
    }

    fn attach_locked(&self, link: &mut Link, connection: Arc<Connection>) {
        let previous = link.disconnect();
        let switching_connections = previous
            .as_ref()
            .is_some_and(|old| !Arc::ptr_eq(old, &connection));
        if previous.is_some() {
            self.emit(link, Incoming::Event(json!({"type": RECONNECTING})));
        }
        if link.following {
            match connection.send(&wire::paged_attach(&self.session)) {
                Ok(()) => link.connection = Some(connection),
                Err(error) if switching_connections => {
                    self.end_locked(link, format!("Could not reattach this session: {error}."));
                }
                Err(_) => {}
            }
        }
    }

    /// The connection to the host is gone: requests in flight fail, and
    /// the tab hears it is reconnecting.
    pub fn lost(&self) {
        let mut link = self.state.lock().unwrap();
        link.disconnect();
        if link.following {
            self.emit(&mut link, Incoming::Event(json!({"type": RECONNECTING})));
        }
    }

    /// Act on `message`, one the host sent for this session.
    pub fn deliver(&self, message: &Value) {
        let kind = message["type"].as_str();
        let mut link = self.state.lock().unwrap();
        let Some(connection) = link.connection.as_ref() else {
            return;
        };
        match kind {
            Some("snapshot") => {
                link.snapshot = true;
                link.history_paging = message["historyPage"].is_object();
                let attachment = link.attachment;
                self.emit(
                    &mut link,
                    Incoming::Event(json!({"type": SNAPSHOT, "attachment": attachment,
                        "messages": message["messages"], "state": message["state"],
                        "historyPage": message["historyPage"], "historyError": message["historyError"],
                        "omittedMessages": message["omittedMessages"]})),
                );
                for question in message["questions"].as_array().into_iter().flatten() {
                    if !link.following {
                        break;
                    }
                    self.record(&mut link, question);
                }
                // Not if the snapshot was itself dropped for a resync.
                if link.following && link.snapshot && std::mem::take(&mut link.dropped) {
                    self.emit(&mut link, Incoming::Event(json!({"type": RECORD_DROPPED})));
                }
            }
            Some("error") => self.refused(&mut link, message),
            Some("detached") if link.stale => link.stale = false,
            // A detach names the session, not the attachment. Before the new
            // snapshot it may still belong to the previous attachment.
            _ if !link.snapshot => {}
            Some("detached") => {
                let connection = connection.clone();
                self.attach_locked(&mut link, connection);
            }
            Some("event") => self.record(&mut link, &message["record"]),
            Some("response") => {
                let id = message["id"].as_str().unwrap_or_default();
                if let Some(waiting) = link.pending.remove(id) {
                    let response = serde_json::from_value(message["record"].clone())
                        .inspect(|_| {
                            if message["record"]["command"] == "get_messages"
                                && message["record"]["success"] == true
                                && message["record"]["data"]["historyError"] != "paging_unavailable"
                            {
                                link.history_paging =
                                    message["record"]["data"]["historyPage"].is_object();
                            }
                        })
                        .unwrap_or_else(|_| Response {
                            id: Some(id.to_string()),
                            command: String::new(),
                            success: false,
                            data: Value::Null,
                            error: Some("the connection to the other machine was lost".into()),
                        });
                    let _ = waiting.try_send(response);
                }
            }
            Some("resolved") => {
                self.emit(
                    &mut link,
                    Incoming::Event(json!({"type": RESOLVED, "id": message["id"]})),
                );
            }
            _ => {}
        }
    }

    /// The host refused a message: a request's caller gets the reason; a
    /// refused attach ends the session here. A record the host dropped for
    /// the line limit is not a refusal: once attached, the tab resyncs for
    /// a fresh snapshot, which also covers the ones the ended attachment
    /// sent before its `detached`. After that answer and before the
    /// snapshot, it is the snapshot that did not fit: the attach failed.
    fn refused(&self, link: &mut Link, message: &Value) {
        let reason = message["message"].as_str().unwrap_or("refused").to_string();
        let Some(id) = message["id"].as_str() else {
            if reason == wire::RECORD_TOO_LARGE && (link.snapshot || link.stale) {
                link.dropped = true;
                if link.snapshot {
                    self.resync(link);
                }
                return;
            }
            self.end_locked(
                link,
                format!("The other machine refused this session: {reason}."),
            );
            return;
        };
        if let Some(waiting) = link.pending.remove(id) {
            let _ = waiting.try_send(Response {
                id: Some(id.to_string()),
                command: String::new(),
                success: false,
                data: Value::Null,
                error: Some(reason),
            });
        }
    }

    /// The session is no longer followed: the tab shows it stopped, with why.
    pub fn end(&self, why: String) {
        self.end_locked(&mut self.state.lock().unwrap(), why);
    }

    fn end_locked(&self, link: &mut Link, why: String) {
        if !link.following {
            return;
        }
        link.following = false;
        link.disconnect();
        // Every producer holds the link lock. Only these terminal items
        // use the two reserved slots; neither can encounter a full queue.
        let _ = self.incoming.try_send(Incoming::Stderr(why));
        let _ = self.incoming.try_send(Incoming::Exited(None));
        self.incoming.close();
    }

    /// One of the session's own records, as its backend wrote it.
    fn record(&self, link: &mut Link, record: &Value) {
        let Ok(line) = serde_json::to_vec(record) else {
            return;
        };
        match parse_record(&line) {
            Ok(Record::Ui(request)) => self.emit(link, Incoming::Ui(request)),
            Ok(Record::Event(event)) => self.emit(link, Incoming::Event(event)),
            _ => {}
        }
    }

    fn emit(&self, link: &mut Link, item: Incoming) {
        if self.incoming.len() >= TAB_BACKLOG {
            // The next snapshot covers `item` too, but not a warning.
            link.dropped |= is_dropped_warning(&item);
            self.resync(link);
            return;
        }
        if self.incoming.try_send(item).is_err() {
            // The tab stopped reading: the host stops sending for it.
            self.notify_detach(link);
            self.end_locked(link, "This tab stopped reading its session.".into());
        }
    }

    /// The tab fell [`TAB_BACKLOG`] items behind: what it has queued is
    /// dropped and the session attached again, so the snapshot that answers
    /// brings it up to date. The tab keeps following and is not told it is
    /// reconnecting: its connection is fine, and the snapshot only
    /// continues the conversation it shows. Until that snapshot comes,
    /// nothing more is queued ([`Link::snapshot`]), so one resync is in
    /// flight at a time. Without a connection to reattach through, the tab
    /// waits for its machine's next one, as on a lost connection; a tab
    /// nobody reads any more stops following.
    fn resync(&self, link: &mut Link) {
        let Some(queued) = self.queued.upgrade() else {
            self.notify_detach(link);
            self.end_locked(link, "This tab stopped reading its session.".into());
            return;
        };
        while let Ok(item) = queued.try_recv() {
            link.dropped |= is_dropped_warning(&item);
        }
        if let Some(connection) = link.disconnect()
            && connection.send(&wire::detach(&self.session)).is_ok()
            && connection.send(&wire::paged_attach(&self.session)).is_ok()
        {
            link.connection = Some(connection);
            link.stale = true;
            return;
        }
        let _ = self
            .incoming
            .try_send(Incoming::Event(json!({"type": RECONNECTING})));
    }

    fn notify_detach(&self, link: &Link) {
        if let Some(connection) = &link.connection {
            let _ = connection.send(&wire::detach(&self.session));
        }
    }

    /// Send `command` to the session; the future resolves to its response.
    pub fn request(&self, command: Value) -> impl Future<Output = Result<Response>> + use<> {
        let sent = self.send_request(command);
        async move {
            let response = sent?.recv().await.map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::ConnectionAborted,
                    "the connection to the other machine was lost",
                )
            })?;
            if response.success {
                Ok(response)
            } else {
                Err(anyhow!(
                    "{}",
                    response.error.unwrap_or_else(|| "command failed".into())
                ))
            }
        }
    }

    /// `command` as the relay message it makes: a Desktop channel prompt as
    /// `desktop`, which the host keeps apart from other clients', anything
    /// else as `request`.
    fn send_request(&self, command: Value) -> Result<async_channel::Receiver<Response>> {
        let id = format!("d-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let desktop = (command["type"] == "prompt")
            .then(|| command["message"].as_str())
            .flatten()
            .and_then(|text| text.strip_prefix(crate::desktop_rpc::PROMPT_COMMAND))
            .and_then(|rest| rest.strip_prefix(' '));
        let message = match desktop {
            Some(payload) => wire::desktop(&self.session, &id, payload),
            None => wire::request(&self.session, &id, command),
        };
        let mut link = self.state.lock().unwrap();
        let connection = link
            .connection
            .clone()
            .ok_or_else(|| anyhow!("not connected to the other machine"))?;
        if wire::history_read(&message["command"]) && !link.history_paging {
            return Err(anyhow!("history paging is unavailable"));
        }
        let (tx, rx) = async_channel::bounded(1);
        link.pending.insert(id.clone(), tx);
        if let Err(error) = connection.send(&message) {
            link.pending.remove(&id);
            return Err(error);
        }
        Ok(rx)
    }

    /// Answer the question `id`; the host resolves it for everyone.
    pub fn respond_ui(&self, id: &str, answer: UiAnswer) -> Result<()> {
        let connection = self.state.lock().unwrap().connection.clone();
        connection
            .ok_or_else(|| anyhow!("not connected to the other machine"))?
            .send(&wire::answer_to(&self.session, id, &answer))
    }

    /// Stop following the session: the host is told, and nothing more comes.
    pub fn detach(&self) {
        let mut link = self.state.lock().unwrap();
        link.following = false;
        self.notify_detach(&link);
        link.disconnect();
    }
}

fn is_dropped_warning(item: &Incoming) -> bool {
    matches!(item, Incoming::Event(event) if event["type"] == RECORD_DROPPED)
}

impl Drop for RemoteSession {
    fn drop(&mut self) {
        self.detach();
    }
}
