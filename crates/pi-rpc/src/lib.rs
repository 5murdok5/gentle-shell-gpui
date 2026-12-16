//! Client for Pi's RPC mode (`pi --mode rpc`, or `gentle-shell --mode rpc`).
//!
//! The protocol is strict JSONL over the child's stdin/stdout: commands go in,
//! `response` records (correlated by `id`), session events and
//! `extension_ui_request` records come out. Records are split on LF only, never
//! on Unicode line separators, which are valid inside JSON strings.

pub mod desktop_rpc;
pub mod file_cache;
mod home;
mod job;
mod launch;
mod login;
mod process;
mod record;
pub mod remote;

pub use home::{
    Homes, adopt_standalone_config, backend_homes, gentle_pi_root, launcher_config_path,
    pi_package, resolve_homes, use_backend_homes,
};
pub use login::{
    AuthEvent, AuthPrompt, LoginHelper, LoginMessage, LoginRequest, PromptOption, ProviderInfo,
};

#[cfg(windows)]
pub use job::child_job;
pub use job::contain;
#[cfg(windows)]
pub use launch::neutral_dir;
pub use launch::{
    BundledInstall, LaunchOptions, LaunchSpec, PathProbe, backend_version, bundled_install,
    child_path, command, find_program, forget_cached, forget_versions, managed_install_root,
    output_within, path_probe, remote_backend, resolve_backend, resolve_backend_with, resolve_node,
    set_extensions, set_extra_path, set_login_path_file, set_system_prompt, split_args,
    version_output, version_stderr,
};
pub use process::process_cwd;
pub use record::{Record, Response, UiMethod, UiRequest, parse_record};

use anyhow::{Context as _, Result, anyhow};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Everything the child process reports that is not a correlated response.
#[derive(Debug, Clone)]
pub enum Incoming {
    /// A session event (`agent_start`, `message_update`, `tool_execution_end`, …).
    Event(Value),
    /// An extension UI request (dialogs and fire-and-forget updates).
    Ui(UiRequest),
    /// One diagnostic line from stderr. Never protocol data.
    Stderr(String),
    /// The child exited; `None` when it was killed by a signal.
    Exited(Option<i32>),
}

type Pending = Arc<Mutex<HashMap<String, async_channel::Sender<Response>>>>;

/// A running Pi RPC child process.
pub struct PiProcess {
    stdin: Mutex<Option<ChildStdin>>,
    child: Arc<Mutex<Child>>,
    pending: Pending,
    next_id: AtomicU64,
    /// Set by the first [`Self::shutdown`], so Drop after an explicit
    /// shutdown doesn't signal and reap twice.
    stopping: AtomicBool,
    pid: u32,
    traffic: Arc<Traffic>,
    taps: Arc<Mutex<Taps>>,
}

/// Who copies the backend's records, for a relay; see [`PiProcess::tap`].
#[derive(Default)]
struct Taps {
    sinks: Vec<async_channel::Sender<Value>>,
    /// Ids of [`PiProcess::relay`] requests not answered yet.
    relayed: HashSet<String>,
    /// Dialogs asked and not answered, as the backend wrote them, and when
    /// they expire (their `timeout`).
    open: Vec<(String, Option<Instant>, Value)>,
    /// The backend's stdout closed: nothing more comes.
    ended: bool,
}

impl Taps {
    /// Give `record` to every sink; one that is full or whose reader is gone
    /// is closed and dropped.
    fn publish(&mut self, record: &Value) {
        self.sinks.retain(|sink| {
            let kept = sink.try_send(record.clone()).is_ok();
            if !kept {
                sink.close();
            }
            kept
        });
    }

    /// Forget the dialog `id`; whether it was still open. Nothing is told to
    /// the taps here: callers give them the dialog's end only when this
    /// returns `true`, so it reaches them once.
    fn close(&mut self, id: &str) -> bool {
        let before = self.open.len();
        self.open.retain(|(open, _, _)| open != id);
        self.open.len() < before
    }

    /// The dialog `id` ended unanswered, and Pi resolved it as it does a
    /// cancel: when it was still open, forget it and give the taps the
    /// cancel, as `respond_ui` would have written it.
    fn unanswered(&mut self, id: &str) {
        if self.close(id) && !self.sinks.is_empty() {
            self.publish(&json!({"type": "extension_ui_response", "id": id, "cancelled": true}));
        }
    }

    /// End the open dialogs whose timeout has passed: the agent resolved
    /// them itself.
    fn expire(&mut self) {
        let now = Instant::now();
        let expired: Vec<String> = self
            .open
            .iter()
            .filter(|(_, expires, _)| expires.is_some_and(|at| at <= now))
            .map(|(id, _, _)| id.clone())
            .collect();
        for id in expired {
            self.unanswered(&id);
        }
    }
}

/// The JSON object in one stdout line, for the taps.
fn raw(line: &[u8]) -> Option<Value> {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    serde_json::from_slice(line.strip_suffix(b"\r").unwrap_or(line)).ok()
}

/// What a backend has sent so far, for the app's diagnostics: two relaxed
/// counters per stdout line, and when the first line came.
#[derive(Debug, Default)]
struct Traffic {
    records: AtomicU64,
    bytes: AtomicU64,
    first: std::sync::OnceLock<Instant>,
}

impl PiProcess {
    /// Spawn the backend and start the reader threads. `incoming` receives
    /// every event, UI request, stderr line and finally `Exited`.
    pub fn spawn(spec: &LaunchSpec) -> Result<(Arc<Self>, async_channel::Receiver<Incoming>)> {
        let mut command = crate::command(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Its own process group, so the final kill in `shutdown` also reaches
        // Pi and the tool processes it started. Interrupts are RPC commands
        // (`abort`), not signals, and the launcher forwards SIGTERM by pid.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            command.process_group(0);
        }
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        let mut child = command
            .spawn()
            .with_context(|| format!("failed to start {}", spec.program.display()))?;
        // Windows: it and every process it starts (tools, an extension's
        // `engram serve`) end with the app even when `shutdown` never runs.
        job::contain(&child);
        let stdin = child.stdin.take().context("child stdin unavailable")?;
        let stdout = child.stdout.take().context("child stdout unavailable")?;
        let stderr = child.stderr.take().context("child stderr unavailable")?;
        let pid = child.id();
        let traffic = Arc::new(Traffic::default());

        let (tx, rx) = async_channel::unbounded();
        let pending: Pending = Arc::default();
        let taps: Arc<Mutex<Taps>> = Arc::default();
        let child = Arc::new(Mutex::new(child));

        {
            let tx = tx.clone();
            std::thread::Builder::new()
                .name("pi-rpc-stderr".into())
                .spawn(move || read_stderr(stderr, &tx))?;
        }
        {
            let pending = pending.clone();
            let traffic = traffic.clone();
            let child = child.clone();
            let taps = taps.clone();
            std::thread::Builder::new()
                .name("pi-rpc-stdout".into())
                .spawn(move || {
                    read_records(stdout, &pending, &traffic, &taps, &tx);
                    {
                        let mut taps = taps.lock().unwrap();
                        taps.ended = true;
                        for sink in taps.sinks.drain(..) {
                            sink.close();
                        }
                    }
                    // Unblock every caller still waiting for a response.
                    pending.lock().unwrap().clear();
                    let code = wait_child(&child);
                    let _ = tx.send_blocking(Incoming::Exited(code));
                })?;
        }

        let process = Arc::new(Self {
            stdin: Mutex::new(Some(stdin)),
            child,
            pending,
            next_id: AtomicU64::new(1),
            stopping: AtomicBool::new(false),
            pid,
            traffic,
            taps,
        });
        Ok((process, rx))
    }

    /// The backend's process id (the root of its process tree).
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Records and bytes received from the backend since it started.
    pub fn traffic(&self) -> (u64, u64) {
        (
            self.traffic.records.load(Ordering::Relaxed),
            self.traffic.bytes.load(Ordering::Relaxed),
        )
    }

    /// When the backend's first stdout record arrived; `None` before it.
    pub fn first_record(&self) -> Option<Instant> {
        self.traffic.first.get().copied()
    }

    /// Send a command; the future resolves to its correlated response.
    /// `command` must be a JSON object with a `type`; an `id` is assigned
    /// here. The command is written now and the future holds only the
    /// response channel, so a request still waiting (a quiet `bash`, a
    /// compaction) never keeps the process alive.
    pub fn request(&self, command: Value) -> impl Future<Output = Result<Response>> + use<> {
        let sent = self.send(command);
        async move {
            let response = sent?
                .recv()
                .await
                .map_err(|_| anyhow!("gentle-shell exited before answering"))?;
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

    /// [`Self::request`] for a thread that may wait: its response, or an
    /// error once `deadline` passes without one (the response, if it comes
    /// later, is dropped).
    pub fn request_blocking(&self, command: Value, deadline: Duration) -> Result<Response> {
        let rx = self.send(command)?;
        let (tx, waited) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(rx.recv_blocking());
        });
        let response = waited
            .recv_timeout(deadline)
            .map_err(|_| anyhow!("gentle-shell did not answer within {deadline:?}"))?
            .map_err(|_| anyhow!("gentle-shell exited before answering"))?;
        if response.success {
            Ok(response)
        } else {
            Err(anyhow!(
                "{}",
                response.error.unwrap_or_else(|| "command failed".into())
            ))
        }
    }

    /// Give `command` a fresh `id`, which it returns.
    fn stamp(&self, command: &mut Value) -> Result<String> {
        let id = format!("gs-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let object = command
            .as_object_mut()
            .ok_or_else(|| anyhow!("RPC command must be a JSON object"))?;
        object.insert("id".into(), Value::String(id.clone()));
        Ok(id)
    }

    /// Write `command` with a fresh `id`; the receiver gets its response.
    fn send(&self, mut command: Value) -> Result<async_channel::Receiver<Response>> {
        let id = self.stamp(&mut command)?;
        let (tx, rx) = async_channel::bounded(1);
        self.pending.lock().unwrap().insert(id.clone(), tx);
        if let Err(error) = self.write(&command) {
            self.pending.lock().unwrap().remove(&id);
            return Err(error);
        }
        Ok(rx)
    }

    /// Write `command` with a fresh `id`, numbered like [`Self::request`]'s,
    /// whose response goes to the taps as it is instead of to a caller.
    /// Returns that `id`.
    pub fn relay(&self, mut command: Value) -> Result<String> {
        let id = self.stamp(&mut command)?;
        self.taps.lock().unwrap().relayed.insert(id.clone());
        if let Err(error) = self.write(&command) {
            self.taps.lock().unwrap().relayed.remove(&id);
            return Err(error);
        }
        Ok(id)
    }

    /// Copy to `sink`, in the order the backend wrote them, the dialogs
    /// still open and then every record from now on: events, UI requests,
    /// the responses to [`Self::relay`] requests, and each
    /// `extension_ui_response` [`Self::respond_ui`] writes. A dialog that
    /// ends unanswered comes as a cancel too, as Pi resolves it: when its
    /// `timeout` passes ([`Self::expire_ui`], or noticed here first), and
    /// when a run is aborted (an `agent_settled` with `aborted`: Pi writes
    /// nothing for the dialog itself). That last is a deliberate
    /// approximation: the record does not tell whether a dialog was asked
    /// with the run's abort signal, so every dialog open then is taken as
    /// ended. One asked without it still waits in Pi: the tab keeps it and
    /// an answer to it (the window's, or a device's through the tab) still
    /// reaches Pi, but the taps already got its cancel, later taps don't get
    /// it, and that answer reaches no tap. Each dialog ends once for the
    /// taps, whichever of these comes first; what follows writes nothing to
    /// them. Nothing is ever waited for: `sink` is closed when it is full,
    /// and when the backend's output ends ([`Self::ended`]). The tab's own
    /// stream is not affected.
    pub fn tap(&self, sink: async_channel::Sender<Value>) {
        let mut taps = self.taps.lock().unwrap();
        taps.expire();
        let fits = !taps.ended
            && taps
                .open
                .iter()
                .all(|(_, _, record)| sink.try_send(record.clone()).is_ok());
        if fits {
            taps.sinks.push(sink);
        } else {
            sink.close();
        }
    }

    /// Whether the backend's output has ended: no record comes any more.
    pub fn ended(&self) -> bool {
        self.taps.lock().unwrap().ended
    }

    /// The dialog `id`'s `timeout` passed unanswered: Pi resolved it as a
    /// cancel. Nothing is written; the taps get the cancel unless it already
    /// ended (see [`Self::tap`]), and later taps no longer get the dialog.
    pub fn expire_ui(&self, id: &str) {
        self.taps.lock().unwrap().unanswered(id);
    }

    /// Answer an `extension_ui_request` dialog. The taps get the answer
    /// unless the dialog already ended (see [`Self::tap`]).
    pub fn respond_ui(&self, id: &str, answer: UiAnswer) -> Result<()> {
        let record = match answer {
            UiAnswer::Value(value) => {
                json!({"type": "extension_ui_response", "id": id, "value": value})
            }
            UiAnswer::Confirmed(confirmed) => {
                json!({"type": "extension_ui_response", "id": id, "confirmed": confirmed})
            }
            UiAnswer::Cancelled => {
                json!({"type": "extension_ui_response", "id": id, "cancelled": true})
            }
        };
        self.write(&record)?;
        let mut taps = self.taps.lock().unwrap();
        if taps.close(id) && !taps.sinks.is_empty() {
            taps.publish(&record);
        }
        Ok(())
    }

    fn write(&self, record: &Value) -> Result<()> {
        let mut line = serde_json::to_vec(record)?;
        line.push(b'\n');
        let mut guard = self.stdin.lock().unwrap();
        let stdin = guard
            .as_mut()
            .ok_or_else(|| anyhow!("gentle-shell is shutting down"))?;
        stdin.write_all(&line)?;
        stdin.flush()?;
        Ok(())
    }

    /// Request an orderly shutdown and return at once. On Unix it sends
    /// SIGTERM: the launcher forwards it to Pi, whose handler stops the
    /// detached processes its agents started. Elsewhere it closes stdin.
    /// Once the backend exits, or after `grace`, whatever is left of it is
    /// killed (see [`kill_tree`]) and the child reaped. Only the first call
    /// acts.
    pub fn shutdown(&self, grace: Duration) {
        if self.stopping.swap(true, Ordering::AcqRel) {
            return;
        }
        // Taken now so nothing more is written.
        let stdin = self.stdin.lock().unwrap().take();
        let child = self.child.clone();
        // Under the lock nothing reaps the child, so its pid (and group id)
        // is still its own when signalled. One that already exited was just
        // reaped here; its pid may be reused, so nothing is signalled.
        let mut guard = child.lock().unwrap();
        if !matches!(guard.try_wait(), Ok(None)) {
            return;
        }
        #[cfg(unix)]
        let term = signal("-TERM", &guard.id().to_string());
        // On stdin EOF Pi drops its signal handler and exits without stopping
        // its detached processes, so stdin stays open while SIGTERM does
        // that; it closes with the exit, or after `grace`. Without a signal,
        // EOF is the request.
        #[cfg(unix)]
        let stdin = stdin.filter(|_| term.is_some());
        #[cfg(not(unix))]
        let stdin: Option<ChildStdin> = {
            drop(stdin);
            None
        };
        drop(guard);
        let _ = std::thread::Builder::new()
            .name("pi-rpc-shutdown".into())
            .spawn(move || {
                #[cfg(unix)]
                if let Some(mut term) = term {
                    let _ = term.wait();
                }
                let deadline = Instant::now() + grace;
                while Instant::now() < deadline
                    && matches!(child.lock().unwrap().try_wait(), Ok(None))
                {
                    std::thread::sleep(Duration::from_millis(50));
                }
                drop(stdin);
                kill_tree(&mut child.lock().unwrap());
            });
    }
}

impl Drop for PiProcess {
    fn drop(&mut self) {
        self.shutdown(Duration::from_secs(3));
    }
}

/// The answer to a dialog request.
#[derive(Debug, Clone)]
pub enum UiAnswer {
    Value(String),
    Confirmed(bool),
    Cancelled,
}

/// Every line of the backend's stderr until it closes. A line that isn't
/// UTF-8 is passed on with its bad bytes replaced: stopping there would close
/// the pipe, and the backend's next write to stderr would fail or kill it.
fn read_stderr(stderr: impl Read, tx: &async_channel::Sender<Incoming>) {
    let mut reader = BufReader::new(stderr);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let text = line.strip_suffix(b"\n").unwrap_or(&line);
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        let text = String::from_utf8_lossy(text).into_owned();
        if tx.send_blocking(Incoming::Stderr(text)).is_err() {
            return;
        }
    }
}

fn read_records(
    stdout: impl Read,
    pending: &Pending,
    traffic: &Traffic,
    taps: &Mutex<Taps>,
    tx: &async_channel::Sender<Incoming>,
) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::with_capacity(4096);
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                if traffic.records.fetch_add(1, Ordering::Relaxed) == 0 {
                    let _ = traffic.first.set(Instant::now());
                }
                traffic.bytes.fetch_add(n as u64, Ordering::Relaxed);
            }
        }
        let incoming = match parse_record(&line) {
            Ok(Record::Response(response)) => {
                let sender = response
                    .id
                    .as_ref()
                    .and_then(|id| pending.lock().unwrap().remove(id));
                let relayed = sender.is_none() && {
                    let mut taps = taps.lock().unwrap();
                    let relayed = response
                        .id
                        .as_ref()
                        .is_some_and(|id| taps.relayed.remove(id));
                    if relayed && let Some(record) = raw(&line) {
                        taps.publish(&record);
                    }
                    relayed
                };
                if let Some(sender) = sender {
                    let _ = sender.send_blocking(response);
                } else if !relayed && !response.success {
                    let error = response.error.unwrap_or_default();
                    let _ = tx.send_blocking(Incoming::Stderr(format!(
                        "{} failed: {error}",
                        response.command
                    )));
                }
                continue;
            }
            Ok(Record::Ui(request)) => {
                let mut taps = taps.lock().unwrap();
                let dialog = request.method.is_dialog();
                if (dialog || !taps.sinks.is_empty())
                    && let Some(record) = raw(&line)
                {
                    if dialog {
                        taps.expire();
                        let expires = request
                            .timeout
                            .map(|ms| Instant::now() + Duration::from_millis(ms));
                        taps.open
                            .push((request.id.clone(), expires, record.clone()));
                    }
                    taps.publish(&record);
                }
                Incoming::Ui(request)
            }
            Ok(Record::Event(event)) => {
                let mut taps = taps.lock().unwrap();
                if !taps.sinks.is_empty() {
                    taps.publish(&event);
                }
                // Taken as ending every open dialog, though one asked
                // without the run's abort signal still waits: a deliberate
                // approximation (see `PiProcess::tap`).
                if event["type"] == "agent_settled" && event["aborted"] == true {
                    let open: Vec<String> = taps.open.iter().map(|(id, _, _)| id.clone()).collect();
                    for id in open {
                        taps.unanswered(&id);
                    }
                }
                Incoming::Event(event)
            }
            Ok(Record::Empty) => continue,
            Err(error) => Incoming::Stderr(format!("unparseable RPC record: {error}")),
        };
        if tx.send_blocking(incoming).is_err() {
            return;
        }
    }
}

fn wait_child(child: &Mutex<Child>) -> Option<i32> {
    loop {
        match child.lock().unwrap().try_wait() {
            Ok(Some(status)) => return status.code(),
            Ok(None) => {}
            Err(_) => return None,
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Kill what is left of a backend (or any child started in its own process
/// group) and reap it: on Unix its whole process group (the launcher, Pi
/// and the tool processes still in it; a leader that exited moments ago
/// keeps its group id while members remain), on Windows its process tree
/// while it runs (an exited one's pid is not looked up). Then the child
/// itself, in case that failed.
pub fn kill_tree(child: &mut Child) {
    let pid = child.id().to_string();
    #[cfg(unix)]
    if let Some(mut kill) = signal("-KILL", &format!("-{pid}")) {
        let _ = kill.wait();
    }
    #[cfg(windows)]
    if matches!(child.try_wait(), Ok(None)) {
        let _ = crate::command("taskkill")
            .args(["/PID", &pid, "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Stop a child started in its own process group, letting it clean up: on
/// Unix its group is asked to stop (SIGTERM) and given up to `grace` for the
/// child to exit, then whatever is left is killed ([`kill_tree`]); on
/// Windows it is killed at once.
pub fn stop_tree(child: &mut Child, grace: Duration) {
    // One that already exited was just reaped: its pid may be reused, so
    // nothing is asked of it.
    #[cfg(unix)]
    if matches!(child.try_wait(), Ok(None))
        && let Some(mut term) = signal("-TERM", &format!("-{}", child.id()))
    {
        let _ = term.wait();
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    #[cfg(not(unix))]
    let _ = grace;
    kill_tree(child);
}

/// Start `kill <signal> -- <target>` (a negative target is a process
/// group); the caller reaps it. Spawned rather than waited so app quit
/// doesn't wait on it: it delivers the signal even after the app exits.
#[cfg(unix)]
fn signal(signal: &str, target: &str) -> Option<Child> {
    crate::command("kill")
        .args([signal, "--", target])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stderr line that isn't UTF-8 (a tool printing in the console's code
    /// page) is passed on and the reading goes on: stopping would close the
    /// pipe, and the backend's next write to stderr would fail.
    #[test]
    fn a_stderr_line_that_is_not_utf8_does_not_end_the_reading() {
        let (tx, rx) = async_channel::unbounded();
        read_stderr(&b"bad \xff byte\r\nafter\n"[..], &tx);
        let lines: Vec<String> = std::iter::from_fn(|| match rx.try_recv() {
            Ok(Incoming::Stderr(line)) => Some(line),
            _ => None,
        })
        .collect();
        assert_eq!(lines, ["bad \u{FFFD} byte", "after"]);
    }

    /// A stand-in backend: `ask` raises dialog `q1` and an event,
    /// `ask_timed` dialog `q2` with a 50 ms timeout, `fail` also writes a
    /// failed response nobody asked for, `abort` writes the aborted run's
    /// `agent_settled`; every command but an
    /// `extension_ui_response` is answered with success.
    #[cfg(unix)]
    fn stand_in() -> (Arc<PiProcess>, async_channel::Receiver<Incoming>) {
        let script = r#"while IFS= read -r line; do
  case "$line" in *extension_ui_response*) continue ;; esac
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  case "$line" in
    *'"type":"ask"'*) printf '{"type":"extension_ui_request","id":"q1","method":"confirm","title":"Go?"}\n{"type":"tick"}\n' ;;
    *'"type":"ask_timed"'*) printf '{"type":"extension_ui_request","id":"q2","method":"confirm","title":"Go?","timeout":50}\n' ;;
    *'"type":"fail"'*) printf '{"type":"response","id":"nobody","command":"fail","success":false,"error":"no"}\n' ;;
    *'"type":"abort"'*) printf '{"type":"agent_settled","aborted":true}\n' ;;
  esac
  printf '{"type":"response","id":"%s","command":"x","success":true,"data":{}}\n' "$id"
done"#;
        let spec = LaunchSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            launcher: "/bin/sh".into(),
            bundled: None,
        };
        PiProcess::spawn(&spec).unwrap()
    }

    /// Without a tap, requests, events, dialogs and unowned failures reach
    /// the tab as they always did.
    #[cfg(unix)]
    #[test]
    fn without_a_tap_the_tab_gets_every_record_as_before() {
        let (process, rx) = stand_in();
        let asked = pollster::block_on(process.request(json!({"type": "ask"})));
        assert!(asked.unwrap().success);
        assert!(matches!(rx.recv_blocking(), Ok(Incoming::Ui(UiRequest { id, .. })) if id == "q1"));
        assert!(
            matches!(rx.recv_blocking(), Ok(Incoming::Event(event)) if event["type"] == "tick")
        );
        process.respond_ui("q1", UiAnswer::Confirmed(true)).unwrap();
        assert!(pollster::block_on(process.request(json!({"type": "fail"}))).is_ok());
        assert!(
            matches!(rx.recv_blocking(), Ok(Incoming::Stderr(line)) if line == "fail failed: no")
        );
        process.shutdown(Duration::ZERO);
    }

    /// A tap gets the open dialogs, then records in order with its relayed
    /// responses and the answers written; one that is full is closed while
    /// the tab's stream goes on.
    #[cfg(unix)]
    #[test]
    fn a_tap_copies_records_in_order_and_is_closed_when_full() {
        let (process, rx) = stand_in();
        pollster::block_on(process.request(json!({"type": "ask"}))).unwrap();
        let (sink, tapped) = async_channel::bounded(8);
        process.tap(sink);
        assert_eq!(tapped.recv_blocking().unwrap()["id"], "q1");
        let id = process.relay(json!({"type": "ask"})).unwrap();
        let types: Vec<Value> = (0..3).map(|_| tapped.recv_blocking().unwrap()).collect();
        assert_eq!(types[0]["method"], "confirm");
        assert_eq!(types[1]["type"], "tick");
        assert_eq!(
            (&types[2]["type"], &types[2]["id"]),
            (&json!("response"), &json!(id))
        );
        process.respond_ui("q1", UiAnswer::Cancelled).unwrap();
        assert_eq!(
            tapped.recv_blocking().unwrap(),
            json!({"type": "extension_ui_response", "id": "q1", "cancelled": true})
        );
        // Nobody reads the tap: it fills and is closed.
        for _ in 0..8 {
            pollster::block_on(process.request(json!({"type": "ask"}))).unwrap();
        }
        assert!(tapped.is_closed() && !process.ended());
        let tab: Vec<Incoming> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(tab.len(), 4 + 2 * 8, "the tab missed records");
        process.shutdown(Duration::ZERO);
    }

    /// Pi resolves a dialog whose run is aborted without writing anything
    /// for it; the aborted run's `agent_settled` is what the backend writes.
    /// The taps get each open dialog as cancelled, and a later tap no longer
    /// gets it.
    #[cfg(unix)]
    #[test]
    fn an_aborted_run_takes_its_open_dialogs_out_of_the_taps() {
        let (process, _rx) = stand_in();
        let (sink, tapped) = async_channel::bounded(16);
        process.tap(sink);
        pollster::block_on(process.request(json!({"type": "ask"}))).unwrap();
        assert_eq!(next(&tapped)["id"], "q1");
        assert_eq!(next(&tapped)["type"], "tick");
        pollster::block_on(process.request(json!({"type": "abort"}))).unwrap();
        assert_eq!(
            next(&tapped),
            json!({"type": "agent_settled", "aborted": true})
        );
        assert_eq!(
            next(&tapped),
            json!({"type": "extension_ui_response", "id": "q1", "cancelled": true})
        );
        let (later, late) = async_channel::bounded(16);
        process.tap(later);
        let id = process.relay(json!({"type": "noop"})).unwrap();
        assert_eq!(next(&late)["id"], id);
        process.shutdown(Duration::ZERO);
    }

    /// The next record a tap gets within 10 s, or `Null`.
    #[cfg(unix)]
    fn next(tapped: &async_channel::Receiver<Value>) -> Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(record) = tapped.try_recv() {
                return record;
            }
            if Instant::now() > deadline {
                return Value::Null;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A dialog reaches the taps as resolved once, whichever of answer,
    /// expiry and abort comes first: what comes after it resolves nothing.
    #[cfg(unix)]
    #[test]
    fn each_dialog_reaches_the_taps_as_resolved_once() {
        let cancel =
            |id: &str| json!({"type": "extension_ui_response", "id": id, "cancelled": true});
        let (process, _rx) = stand_in();
        let (sink, tapped) = async_channel::bounded(16);
        process.tap(sink);
        // Aborted, then expired by the tab and answered from the window.
        pollster::block_on(process.request(json!({"type": "ask"}))).unwrap();
        assert_eq!(next(&tapped)["id"], "q1");
        assert_eq!(next(&tapped)["type"], "tick");
        pollster::block_on(process.request(json!({"type": "abort"}))).unwrap();
        assert_eq!(next(&tapped)["type"], "agent_settled");
        assert_eq!(next(&tapped), cancel("q1"));
        process.expire_ui("q1");
        process.respond_ui("q1", UiAnswer::Cancelled).unwrap();
        // Its timeout passed, noticed when another tap begins, then expired
        // by the tab.
        pollster::block_on(process.request(json!({"type": "ask_timed"}))).unwrap();
        assert_eq!(next(&tapped)["id"], "q2");
        std::thread::sleep(Duration::from_millis(100));
        let (later, _late) = async_channel::bounded(16);
        process.tap(later);
        assert_eq!(next(&tapped), cancel("q2"));
        process.expire_ui("q2");
        // Answered, then expired by the tab.
        pollster::block_on(process.request(json!({"type": "ask"}))).unwrap();
        assert_eq!(next(&tapped)["id"], "q1");
        assert_eq!(next(&tapped)["type"], "tick");
        process.respond_ui("q1", UiAnswer::Confirmed(true)).unwrap();
        assert_eq!(next(&tapped)["confirmed"], true);
        process.expire_ui("q1");
        let id = process.relay(json!({"type": "noop"})).unwrap();
        assert_eq!(next(&tapped)["id"], id, "a second resolution came first");
        process.shutdown(Duration::ZERO);
    }

    /// The first record's time is when the backend first wrote, not when
    /// it was spawned: a backend that only answers once spoken to has none
    /// until then.
    #[cfg(unix)]
    #[test]
    fn the_first_record_is_stamped_when_the_backend_first_writes() {
        let spec = LaunchSpec {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                r#"read -r line; echo '{"type":"agent_start"}'; exec cat > /dev/null"#.into(),
            ],
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            launcher: "/bin/sh".into(),
            bundled: None,
        };
        let (process, _rx) = PiProcess::spawn(&spec).unwrap();
        assert_eq!(process.first_record(), None);
        let sent = Instant::now();
        drop(process.request(json!({"type": "get_state"})));
        let deadline = Instant::now() + Duration::from_secs(10);
        while process.first_record().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let first = process.first_record().expect("no record arrived");
        assert!(first >= sent);
        assert_eq!(process.traffic().0, 1);
        process.shutdown(Duration::from_secs(1));
    }
}
