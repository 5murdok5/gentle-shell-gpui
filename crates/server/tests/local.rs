//! The server's local endpoint on every system (a socket on Unix, a
//! loopback port with a token on Windows): `start`, a client through
//! `stdio`, `status`, `stop`. No agent is started.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use pi_rpc::remote::{Connection, Stream, plain};
use serde_json::json;

const SERVER: &str = env!("CARGO_BIN_EXE_gentle-shell-server");

/// How long one command may take to end and close its output. One that
/// doesn't (a server it started holding that output open, say) fails the
/// test instead of hanging it.
const DEADLINE: Duration = Duration::from_secs(30);

/// `command`'s output, or `None` when it isn't all in within [`DEADLINE`].
fn finish(mut command: Command) -> Option<Output> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || sender.send(command.output()));
    receiver.recv_timeout(DEADLINE).ok().map(Result::unwrap)
}

struct State(PathBuf);

impl State {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("gss-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn command(&self, arg: &str) -> Command {
        let mut command = Command::new(SERVER);
        command.arg(arg).env("GENTLE_SHELL_SERVER_DIR", &self.0);
        command
    }

    fn output(&self, arg: &str) -> String {
        let output = finish(self.command(arg))
            .unwrap_or_else(|| panic!("{arg}: its output did not close within {DEADLINE:?}"));
        assert!(output.status.success(), "{arg}: {output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }
}

impl Drop for State {
    fn drop(&mut self) {
        let _ = finish(self.command("stop"));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn relay_client(state: &State) -> (Connection, serde_json::Value) {
    let bridge = state
        .command("stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let client = Connection::plain(Stream::Child(bridge), "test".into()).unwrap();
    let hello = plain::greet(&client, DEADLINE).unwrap().unwrap();
    (client, hello)
}

fn receive(client: &Connection) -> serde_json::Value {
    plain::first_message(client, DEADLINE).expect("relay response")
}

fn request(client: &Connection, message: serde_json::Value) -> serde_json::Value {
    client.send(&message).unwrap();
    receive(client)
}

/// Windows: the server has no terminals, says so in no `hello`, and
/// answers every terminal request why.
#[cfg(windows)]
#[test]
fn a_windows_server_has_no_terminal_sessions() {
    let state = State::new("term-off");
    let (client, hello) = relay_client(&state);
    assert!(hello.get("terminalSessions").is_none(), "{hello}");
    for message in [
        json!({"type":"terminal_list", "id":"list"}),
        json!({"type":"terminal_open", "id":"open", "cwd":state.0, "rows":24, "cols":80}),
        json!({"type":"terminal_attach", "id":"attach", "terminal":"missing"}),
        json!({"type":"terminal_input", "id":"input", "terminal":"missing", "data":"Cg=="}),
        json!({"type":"terminal_resize", "id":"resize", "terminal":"missing", "rows":30, "cols":90}),
        json!({"type":"terminal_close", "id":"close", "terminal":"missing"}),
    ] {
        let id = message["id"].clone();
        assert_eq!(
            request(&client, message),
            json!({"type":"error", "id":id, "message":"terminal sessions are unavailable"})
        );
    }
    assert_eq!(
        request(&client, json!({"type":"list"})),
        json!({"type":"sessions", "sessions":[]})
    );
}

#[cfg(unix)]
fn terminal_output_until(client: &Connection, terminal: &str, marker: &[u8]) -> Vec<u8> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    let until = std::time::Instant::now() + DEADLINE;
    let mut output = Vec::new();
    while !output.windows(marker.len()).any(|window| window == marker) {
        let record = plain::first_message(
            client,
            until.saturating_duration_since(std::time::Instant::now()),
        )
        .unwrap_or_else(|| panic!("missing {marker:?}: {:?}", String::from_utf8_lossy(&output)));
        assert_eq!(record["type"], "terminal_output", "{record}");
        assert_eq!(record["terminal"], terminal);
        output.extend(STANDARD.decode(record["data"].as_str().unwrap()).unwrap());
    }
    output
}

#[cfg(unix)]
fn terminal_child(client: &Connection, terminal: &str) -> u32 {
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    client.send(&json!({"type":"terminal_input", "id":"pid", "terminal":terminal, "data":STANDARD.encode("printf '\\nchild-%s-end\\n' \"$$\"\n")})).unwrap();
    let output = terminal_output_until(client, terminal, b"-end\r\n");
    let output = String::from_utf8_lossy(&output);
    let pid = output
        .lines()
        .find_map(|line| {
            line.strip_prefix("child-")?
                .strip_suffix("-end")?
                .parse::<u32>()
                .ok()
        })
        .expect("child PID");
    assert!(alive(pid), "shell did not start: {pid}");
    pid
}

/// Whether process `pid` exists, a zombie not yet reaped included.
#[cfg(unix)]
fn alive(pid: u32) -> bool {
    let pid = libc::pid_t::try_from(pid).unwrap();
    // SAFETY: signal 0 only checks that the process exists.
    let found = unsafe { libc::kill(pid, 0) } == 0;
    found || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Unix (Linux and macOS): every server has terminals, with no option to
/// switch them on, and its `hello` says so.
#[cfg(unix)]
#[test]
fn terminal_sessions_survive_disconnect_and_end_on_close_exit_or_stop() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::time::Instant;

    let state = State::new("term-life");
    std::fs::create_dir(&state.0).unwrap();
    let mut start = state.command("start");
    start
        .env("SHELL", "/bin/sh")
        .env("HOME", &state.0)
        .env_remove("ENV");
    let started = finish(start).expect("start returned");
    assert!(started.status.success(), "{started:?}");
    assert!(String::from_utf8_lossy(&started.stdout).starts_with("started; endpoint "));
    assert!(started.stderr.is_empty(), "{started:?}");

    let (first, hello) = relay_client(&state);
    assert_eq!(hello["terminalSessions"], true);
    let list = |client: &Connection| request(client, json!({"type":"terminal_list", "id":"list"}));
    let empty = json!({"type":"terminals", "id":"list", "terminals":[]});
    assert_eq!(list(&first), empty);
    let error = |id: &str, message: &str| json!({"type":"error", "id":id, "message":message});
    let open = |client: &Connection, cwd: &std::path::Path| {
        request(
            client,
            json!({"type":"terminal_open", "id":"open", "cwd":cwd, "rows":24, "cols":80}),
        )
    };
    assert_eq!(
        open(&first, std::path::Path::new("relative")),
        error(
            "open",
            "relative is not an absolute folder (start it with / or ~)"
        )
    );
    assert_eq!(list(&first), empty);
    let opened = open(&first, &state.0);
    let terminal = opened["terminal"].as_str().expect("terminal id");
    assert_eq!(
        opened,
        json!({"type":"terminal_opened", "id":"open", "terminal":terminal})
    );
    let cwd = state.0.canonicalize().unwrap();
    let (second, _) = relay_client(&state);
    assert_eq!(
        list(&second),
        json!({"type":"terminals", "id":"list", "terminals":[{"terminal":terminal,"cwd":cwd}]})
    );
    let attach = |client: &Connection| {
        request(
            client,
            json!({"type":"terminal_attach", "id":"attach", "terminal":terminal}),
        )
    };
    assert_eq!(
        attach(&second),
        error("attach", "that terminal already has a controller")
    );
    let input = |terminal: &str, data: &str| json!({"type":"terminal_input", "id":"input", "terminal":terminal, "data":STANDARD.encode(data)});
    let resize = |rows, cols| json!({"type":"terminal_resize", "id":"resize", "terminal":terminal, "rows":rows, "cols":cols});
    assert_eq!(
        request(&second, input(terminal, "exit\n")),
        error("input", "this client is not attached to that terminal")
    );
    assert_eq!(
        request(&second, resize(4, 9)),
        error("resize", "this client is not attached to that terminal")
    );
    first
        .send(&input(
            terminal,
            "stty size; pwd; printf 'initial-%s\\n' done\n",
        ))
        .unwrap();
    let initial = terminal_output_until(&first, terminal, b"initial-done\r\n");
    assert!(String::from_utf8_lossy(&initial).contains(&format!("24 80\r\n{}\r\n", cwd.display())));
    first.send(&resize(32, 99)).unwrap();
    first
        .send(&input(terminal, "stty size; printf 'resized-%s\\n' done\n"))
        .unwrap();
    let resized = terminal_output_until(&first, terminal, b"resized-done\r\n");
    assert!(resized.windows(7).any(|window| window == b"32 99\r\n"));
    drop(first);

    let until = Instant::now() + DEADLINE;
    let attached = loop {
        let reply = attach(&second);
        if reply != error("attach", "that terminal already has a controller") {
            break reply;
        }
        assert!(Instant::now() < until, "EOF did not release control");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(
        attached,
        json!({"type":"terminal_attached", "id":"attach", "terminal":terminal})
    );
    terminal_output_until(&second, terminal, b"resized-done\r\n");
    second
        .send(&input(terminal, "printf 'attached-%s\\n' done\n"))
        .unwrap();
    terminal_output_until(&second, terminal, b"attached-done\r\n");
    let closed_child = terminal_child(&second, terminal);
    second
        .send(&json!({"type":"terminal_close", "id":"close", "terminal":terminal}))
        .unwrap();
    loop {
        let record = receive(&second);
        if record["type"] != "terminal_output" {
            assert_eq!(
                record,
                json!({"type":"terminal_closed", "id":"close", "terminal":terminal})
            );
            break;
        }
        assert_eq!(record["terminal"], terminal);
    }
    assert!(
        !alive(closed_child),
        "shell was not reaped before terminal_closed: {closed_child}"
    );
    assert_eq!(list(&second), empty);
    assert_eq!(
        attach(&second),
        error("attach", "there is no such terminal")
    );

    let exiting = open(&second, &cwd);
    let terminal = exiting["terminal"].as_str().unwrap();
    second.send(&input(terminal, "exit 7\n")).unwrap();
    loop {
        let record = receive(&second);
        if record["type"] != "terminal_output" {
            assert_eq!(record, json!({"type":"terminal_exit", "terminal":terminal}));
            break;
        }
        assert_eq!(record["terminal"], terminal);
    }
    assert_eq!(list(&second), empty);

    let running = open(&second, &cwd);
    let terminal = running["terminal"].as_str().unwrap();
    let stopped_child = terminal_child(&second, terminal);
    assert_eq!(state.output("stop").trim(), "stopped");
    assert!(
        !alive(stopped_child),
        "shell was not reaped: {stopped_child}"
    );
}

/// A Unix server started with `shell` as `$SHELL`, and a terminal it opened.
#[cfg(unix)]
fn shell_terminal(name: &str, shell: &str) -> (State, Connection, String) {
    let state = State::new(name);
    std::fs::create_dir(&state.0).unwrap();
    let mut start = state.command("start");
    start
        .env("SHELL", shell)
        .env("HOME", &state.0)
        .env_remove("ENV");
    let started = finish(start).expect("start returned");
    assert!(started.status.success(), "{started:?}");
    let (client, _) = relay_client(&state);
    let opened = request(
        &client,
        json!({"type":"terminal_open","id":"o","cwd":state.0,"rows":24,"cols":80}),
    );
    let terminal = opened["terminal"]
        .as_str()
        .expect("terminal id")
        .to_string();
    (state, client, terminal)
}

/// Start `command` in the background of `terminal`'s shell: its PID.
#[cfg(unix)]
fn background_job(client: &Connection, terminal: &str, command: &str) -> u32 {
    // `$!` unquoted: bash as `sh` expands history at `!"`.
    job(
        client,
        terminal,
        &format!("{command} & printf 'job-%s-end\\n' $!\n"),
    )
}

/// Type `input`, which prints `job-<PID>-end`, in `terminal`: that PID.
#[cfg(unix)]
fn job(client: &Connection, terminal: &str, input: &str) -> u32 {
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    let input = STANDARD.encode(input);
    client
        .send(&json!({"type":"terminal_input","id":"i","terminal":terminal,"data":input}))
        .unwrap();
    let out = terminal_output_until(client, terminal, b"-end\r\n");
    // The shell's prompt may land on the same line when the input arrives
    // before it is printed (`$ job-8302-end`): take what follows the marker.
    let pid: u32 = String::from_utf8_lossy(&out)
        .lines()
        .find_map(|l| l.rsplit_once("job-")?.1.strip_suffix("-end")?.parse().ok())
        .expect("job PID");
    assert!(alive(pid));
    pid
}

/// Whether `pid` (a job this test started) is still running `wait` on;
/// one that is gets killed.
#[cfg(unix)]
fn outlives(pid: u32, wait: Duration) -> bool {
    let until = std::time::Instant::now() + wait;
    while alive(pid) && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    let survived = alive(pid);
    // SAFETY: only this test's own job.
    if survived {
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGKILL);
        }
    }
    survived
}

/// Closing a terminal ends what its shell left in the background too.
#[cfg(unix)]
#[test]
fn closing_a_terminal_ends_its_background_jobs() {
    let (_state, client, terminal) = shell_terminal("term-jobs", "/bin/sh");
    let pid = background_job(&client, &terminal, "sleep 300");
    client
        .send(&json!({"type":"terminal_close","id":"c","terminal":terminal}))
        .unwrap();
    loop {
        let r = receive(&client);
        if r["type"] != "terminal_output" {
            assert_eq!(r["type"], "terminal_closed");
            break;
        }
    }
    assert!(
        !outlives(pid, Duration::from_secs(5)),
        "background job {pid} outlived terminal_close"
    );
}

/// `terminal_list` reports the folder each shell works in now: after a
/// `cd`, the new one, not the one it opened in (Linux and macOS read it
/// from the shell's process).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn terminal_list_reports_where_each_shell_is_now() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    let (state, client, terminal) = shell_terminal("term-cwd", "/bin/sh");
    let moved = state.0.join("moved here");
    std::fs::create_dir(&moved).unwrap();
    let input = STANDARD.encode("cd 'moved here' && printf 'cd-%s\\n' done\n");
    client
        .send(&json!({"type":"terminal_input","id":"i","terminal":terminal,"data":input}))
        .unwrap();
    terminal_output_until(&client, &terminal, b"cd-done\r\n");
    // The shell's prompt may still arrive after `cd-done`: skip it.
    client
        .send(&json!({"type":"terminal_list", "id":"list"}))
        .unwrap();
    let listed = loop {
        let record = receive(&client);
        if record["type"] != "terminal_output" {
            break record;
        }
        assert_eq!(record["terminal"], terminal);
    };
    assert_eq!(
        listed,
        json!({"type":"terminals", "id":"list",
            "terminals":[{"terminal":terminal, "cwd":moved.canonicalize().unwrap()}]})
    );
}

/// Stopping the server ends its terminals' background jobs too, whichever
/// shell runs them.
#[cfg(unix)]
#[test]
fn stopping_the_server_ends_its_terminals_background_jobs() {
    for shell in ["/bin/sh", "/bin/bash"] {
        if !std::path::Path::new(shell).exists() {
            continue;
        }
        let name = format!("term-stop-{}", shell.rsplit('/').next().unwrap());
        let (state, client, terminal) = shell_terminal(&name, shell);
        let pid = background_job(&client, &terminal, "sleep 300");
        assert_eq!(state.output("stop").trim(), "stopped");
        assert!(
            !outlives(pid, Duration::from_secs(5)),
            "{shell}: background job {pid} outlived stop"
        );
    }
}

/// A shell that exits sends all its output before `terminal_exit`, however
/// much it had left to read.
#[cfg(unix)]
#[test]
fn an_exiting_shell_sends_all_its_output() {
    let (_state, client, terminal) = shell_terminal("term-drain", "/bin/sh");
    let output = until_exit(&client, &terminal, "seq 1 20000; exit\n");
    assert!(
        output.contains("\r\n19999\r\n20000\r\n"),
        "output ends: {:?}",
        &output[output.len().saturating_sub(200)..]
    );
}

/// A shell that exits leaves what it put in the background running, as a
/// local shell does: nothing hangs it up.
#[cfg(unix)]
#[test]
fn an_exiting_shell_leaves_its_background_jobs() {
    let (_state, client, terminal) = shell_terminal("term-exit-jobs", "/bin/sh");
    let pid = background_job(&client, &terminal, "sleep 300");
    until_exit(&client, &terminal, "exit\n");
    assert!(
        outlives(pid, Duration::from_secs(2)),
        "background job {pid} ended with its shell"
    );
}

/// Closing a terminal hangs it up as closing a local terminal window does:
/// a plain background job ends, and so does a foreground one that ignores
/// the hangup (killed after the grace), but a job that ignores it on
/// purpose in the background (`nohup`) keeps running.
#[cfg(unix)]
#[test]
fn closing_a_terminal_leaves_what_ignores_hangup_in_the_background() {
    let (_state, client, terminal) = shell_terminal("term-nohup", "/bin/sh");
    let plain = background_job(&client, &terminal, "sleep 300");
    // The shell's `$!` is the job before `nohup` runs, so a marker taken
    // from it would let the close below beat the hangup handler. This job
    // prints its own PID instead: the shell `nohup` execs writes it after
    // `nohup` made it ignore hangup, and that reading survives the `exec`
    // that turns it into the `sleep`. Writing to `/dev/tty` keeps it out
    // of the output `nohup` redirects.
    let nohup = job(
        &client,
        &terminal,
        "nohup sh -c 'printf \"job-%s-end\\n\" $$ >/dev/tty; exec sleep 300' >/dev/null 2>&1 &\n",
    );
    let foreground = job(
        &client,
        &terminal,
        "sh -c 'trap \"\" HUP; printf \"job-%s-end\\n\" $$; exec sleep 300'\n",
    );
    client
        .send(&json!({"type":"terminal_close","id":"c","terminal":terminal}))
        .unwrap();
    loop {
        let r = receive(&client);
        if r["type"] != "terminal_output" {
            assert_eq!(r["type"], "terminal_closed");
            break;
        }
    }
    let plain_survived = outlives(plain, Duration::from_secs(5));
    let foreground_survived = outlives(foreground, Duration::from_secs(5));
    let nohup_survived = outlives(nohup, Duration::from_secs(2));
    assert!(
        !plain_survived,
        "background job {plain} outlived terminal_close"
    );
    assert!(
        !foreground_survived,
        "foreground job {foreground} outlived terminal_close"
    );
    assert!(
        nohup_survived,
        "nohup job {nohup} ended with terminal_close"
    );
}

/// Type `input` in `terminal` and read its output until `terminal_exit`.
#[cfg(unix)]
fn until_exit(client: &Connection, terminal: &str, input: &str) -> String {
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    client
        .send(
            &json!({"type":"terminal_input","id":"i","terminal":terminal,
            "data":STANDARD.encode(input)}),
        )
        .unwrap();
    let mut output = Vec::new();
    loop {
        let record = receive(client);
        if record["type"] != "terminal_output" {
            assert_eq!(record, json!({"type":"terminal_exit", "terminal":terminal}));
            break;
        }
        output.extend(STANDARD.decode(record["data"].as_str().unwrap()).unwrap());
    }
    String::from_utf8_lossy(&output).into_owned()
}

#[cfg(windows)]
#[test]
fn first_host_recovery_fences_late_requests_and_survives_restart() {
    let state = State::new("first-host-wire");
    let (client, hello) = relay_client(&state);
    let (reconnected, reconnect_hello) = relay_client(&state);
    assert_eq!(hello["firstHostRecovery"], true);
    assert_eq!(reconnect_hello["firstHostRecovery"], true);
    let cancel = json!({"type":"first_host_resolve", "id":"r", "key":"late"});
    assert_eq!(
        request(&reconnected, cancel),
        json!({"type":"first_host_result", "id":"r", "key":"late", "outcome":"cancelled"})
    );
    let apply = json!({"type":"first_host_apply", "id":"a", "key":"late", "machines":[]});
    assert_eq!(
        request(&client, apply),
        json!({"type":"first_host_result", "id":"a", "key":"late", "outcome":"cancelled"})
    );
    assert_eq!(
        request(&client, json!({"type":"machines"})),
        json!({"type":"machines", "host":false, "hostMoved":null, "machines":[]})
    );
    let original = json!({"name":"original", "host":"", "port":0, "fingerprint":"original-key"});
    let replacement =
        json!({"name":"replacement", "host":"", "port":0, "fingerprint":"replacement-key"});
    client
        .send(&json!({"type":"first_host_apply", "id":"b", "key":"applied", "machines":[original]}))
        .unwrap();
    loop {
        let reply = receive(&client);
        if reply["type"] == "first_host_result" {
            assert_eq!(
                reply,
                json!({"type":"first_host_result", "id":"b", "key":"applied", "outcome":"applied", "role":{"type":"machines", "host":true, "hostMoved":null, "machines":[original]}})
            );
            break;
        }
    }
    reconnected
        .send(&json!({"type":"first_host_resolve", "id":"r1", "key":"applied"}))
        .unwrap();
    loop {
        let reply = receive(&reconnected);
        if reply["type"] == "first_host_result" {
            assert_eq!(
                reply,
                json!({"type":"first_host_result", "id":"r1", "key":"applied", "outcome":"applied", "role":{"type":"machines", "host":true, "hostMoved":null, "machines":[original]}})
            );
            break;
        }
    }
    assert_eq!(
        request(
            &client,
            json!({"type":"first_host_apply", "id":"again", "key":"applied", "machines":[replacement]})
        ),
        json!({"type":"first_host_result", "id":"again", "key":"applied", "outcome":"applied", "role":{"type":"machines", "host":true, "hostMoved":null, "machines":[original]}})
    );
    assert_eq!(
        request(
            &client,
            json!({"type":"first_host_apply", "id":"other", "key":"other", "machines":[replacement]})
        ),
        json!({"type":"first_host_result", "id":"other", "key":"other", "outcome":"unknown"})
    );
    assert_eq!(
        request(&client, json!({"type":"machines"})),
        json!({"type":"machines", "host":true, "hostMoved":null, "machines":[original]})
    );
    drop(reconnected);
    drop(client);
    assert_eq!(state.output("stop").trim(), "stopped");
    let (client, _) = relay_client(&state);
    assert_eq!(
        request(
            &client,
            json!({"type":"first_host_resolve", "id":"r2", "key":"applied"})
        ),
        json!({"type":"first_host_result", "id":"r2", "key":"applied", "outcome":"applied", "role":{"type":"machines", "host":true, "hostMoved":null, "machines":[original]}})
    );
    assert_eq!(
        request(&client, json!({"type":"step_down", "host":"ssh://other"})),
        json!({"type":"machines", "host":false, "hostMoved":"ssh://other", "machines":[]})
    );
    client
        .send(&json!({"type":"first_host_resolve", "id":"r3", "key":"applied"}))
        .unwrap();
    loop {
        let reply = receive(&client);
        if reply["type"] == "first_host_result" {
            assert_eq!(
                reply,
                json!({"type":"first_host_result", "id":"r3", "key":"applied", "outcome":"applied", "role":{"type":"machines", "host":false, "hostMoved":"ssh://other", "machines":[]}})
            );
            break;
        }
        assert_eq!(reply["type"], "hosting");
    }
    assert_eq!(
        request(
            &client,
            json!({"type":"first_host_apply", "id":"a3", "key":"applied", "machines":[]})
        ),
        json!({"type":"first_host_result", "id":"a3", "key":"applied", "outcome":"applied", "role":{"type":"machines", "host":false, "hostMoved":"ssh://other", "machines":[]}})
    );
}

/// A real filesystem obstruction must not confirm a first-host cancellation.
#[cfg(windows)]
#[test]
fn first_host_obstructed_initialization_recovers_after_restart() {
    let state = State::new("first-host-obstruction");
    std::fs::create_dir(&state.0).unwrap();
    let machines = state.0.join("machines.json");
    let original = br#"{"host":false,"machines":[]}"#;
    std::fs::write(&machines, original).unwrap();
    assert!(state.output("start").starts_with("started"));
    let (client, hello) = relay_client(&state);
    assert_eq!(hello["firstHostRecovery"], true);
    let obstruction = state.0.join("first-host-format.json");
    std::fs::create_dir(&obstruction).unwrap();
    let content = obstruction.join("keep");
    std::fs::write(&content, b"obstruction").unwrap();
    assert_eq!(
        request(
            &client,
            json!({"type":"first_host_resolve", "id":"r", "key":"blocked"})
        ),
        json!({"type":"first_host_result", "id":"r", "key":"blocked", "outcome":"unknown"})
    );
    assert_eq!(std::fs::read(&content).unwrap(), b"obstruction");
    assert_eq!(std::fs::read_dir(&obstruction).unwrap().count(), 1);
    assert_eq!(std::fs::read(&machines).unwrap(), original);
    assert_eq!(
        request(&client, json!({"type":"machines"})),
        json!({"type":"machines", "host":false, "hostMoved":null, "machines":[]})
    );
    std::fs::remove_file(&content).unwrap();
    std::fs::remove_dir(&obstruction).unwrap();
    drop(client);
    assert_eq!(state.output("stop").trim(), "stopped");
    assert!(state.output("start").starts_with("started"));
    let (client, _) = relay_client(&state);
    assert_eq!(
        request(
            &client,
            json!({"type":"first_host_resolve", "id":"r2", "key":"blocked"})
        ),
        json!({"type":"first_host_result", "id":"r2", "key":"blocked", "outcome":"cancelled"})
    );
    assert_eq!(
        request(
            &client,
            json!({"type":"first_host_apply", "id":"a", "key":"blocked", "machines":[]})
        ),
        json!({"type":"first_host_result", "id":"a", "key":"blocked", "outcome":"cancelled"})
    );
}

/// A sharing violation must not turn an uncertain publication into a receipt.
#[cfg(windows)]
#[test]
fn first_host_locked_receipts_preserve_cancelled_after_restart() {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_SHARE_READ: u32 = 0x00000001;
    const FILE_SHARE_WRITE: u32 = 0x00000002;
    let name = format!(
        "gss-locked-receipts-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let state = State(std::env::temp_dir().join(name));
    std::fs::create_dir(&state.0).unwrap();
    assert!(state.output("start").starts_with("started"));
    let (client, hello) = relay_client(&state);
    assert_eq!(hello["firstHostRecovery"], true);
    assert_eq!(
        request(
            &client,
            json!({"type":"first_host_resolve", "id":"r", "key":"prior"})
        ),
        json!({"type":"first_host_result", "id":"r", "key":"prior", "outcome":"cancelled"})
    );
    let machines = state.0.join("machines.json");
    let original = std::fs::read(&machines).unwrap();

    // Prove replacement is obstructed independently, without touching machines.json.
    let destination = state.0.join("probe-destination");
    let source = state.0.join("probe-source");
    std::fs::write(&destination, b"destination").unwrap();
    std::fs::write(&source, b"source").unwrap();
    let probe = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&destination)
        .unwrap();
    let error = std::fs::rename(&source, &destination).expect_err("replacement must fail");
    eprintln!(
        "disposable rename error: {error:?}, OS code: {:?}",
        error.raw_os_error()
    );
    assert!(
        error.raw_os_error().is_some(),
        "expected an OS error: {error:?}"
    );
    assert_eq!(std::fs::read(&destination).unwrap(), b"destination");
    drop(probe);

    let lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&machines)
        .unwrap();
    assert_eq!(
        request(
            &client,
            json!({"type":"first_host_resolve", "id":"new", "key":"new"})
        ),
        json!({"type":"first_host_result", "id":"new", "key":"new", "outcome":"unknown"})
    );
    assert_eq!(std::fs::read(&machines).unwrap(), original);
    assert_eq!(
        request(&client, json!({"type":"machines"})),
        json!({"type":"machines", "host":false, "hostMoved":null, "machines":[]})
    );
    assert_eq!(
        request(
            &client,
            json!({"type":"first_host_resolve", "id":"prior-before", "key":"prior"})
        ),
        json!({"type":"first_host_result", "id":"prior-before", "key":"prior", "outcome":"unknown"})
    );
    drop(lock);
    drop(client);
    assert_eq!(state.output("stop").trim(), "stopped");
    assert!(state.output("start").starts_with("started"));
    let (client, _) = relay_client(&state);
    for (id, message) in [
        (
            "resolve",
            json!({"type":"first_host_resolve", "id":"resolve", "key":"prior"}),
        ),
        (
            "apply",
            json!({"type":"first_host_apply", "id":"apply", "key":"prior", "machines":[]}),
        ),
    ] {
        assert_eq!(
            request(&client, message),
            json!({"type":"first_host_result", "id":id, "key":"prior", "outcome":"cancelled"})
        );
    }
}

#[cfg(windows)]
#[test]
fn first_host_unreadable_receipts_return_unknown_on_both_operations() {
    let state = State::new("first-host-unknown");
    std::fs::create_dir(&state.0).unwrap();
    std::fs::write(state.0.join("machines.json"), "invalid json").unwrap();
    let (client, _) = relay_client(&state);
    for (id, message) in [
        (
            "r",
            json!({"type":"first_host_resolve", "id":"r", "key":"uncertain"}),
        ),
        (
            "a",
            json!({"type":"first_host_apply", "id":"a", "key":"uncertain", "machines":[]}),
        ),
    ] {
        assert_eq!(
            request(&client, message),
            json!({"type":"first_host_result", "id":id, "key":"uncertain", "outcome":"unknown"})
        );
    }
    assert_eq!(
        std::fs::read_to_string(state.0.join("machines.json")).unwrap(),
        "invalid json"
    );
}

#[test]
fn a_local_server_starts_answers_and_stops() {
    let state = State::new("local");
    assert!(state.output("status").starts_with("not running"));
    assert!(state.output("start").starts_with("started"));
    assert!(state.output("start").starts_with("already running"));

    let bridge = state
        .command("stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let client = Connection::plain(Stream::Child(bridge), "test".into()).unwrap();
    let hello = plain::greet(&client, Duration::from_secs(10)).unwrap();
    assert_eq!(hello.unwrap()["server"], env!("CARGO_PKG_VERSION"));
    client.send(&json!({"type": "list"})).unwrap();
    let listed = plain::first_message(&client, Duration::from_secs(10)).unwrap();
    assert_eq!(listed["sessions"], json!([]));
    drop(client);

    assert!(state.output("status").contains("0 session(s)"));
    assert_eq!(state.output("stop").trim(), "stopped");
    assert!(state.output("status").starts_with("not running"));
}

#[test]
fn phone_access_serves_on_ipv4_loopback_and_stops_when_disabled() {
    use pi_rpc::remote::relay;
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};

    let state = State::new("phone-access");
    let port = TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut start = state.command("start");
    start.arg(format!("--web={port}")).arg("--web-local");
    let output = finish(start).expect("start returned");
    assert!(output.status.success(), "{output:?}");
    let (client, _) = relay_client(&state);
    client.send(&relay::web(Some(false))).unwrap();
    loop {
        if let Some(web) = relay::WebStatus::parse(&receive(&client)) {
            assert!(!web.on);
            break;
        }
    }
    client.send(&relay::make_host(&[])).unwrap();
    client.send(&relay::web(Some(true))).unwrap();
    let prefix = loop {
        if let Some(web) = relay::WebStatus::parse(&receive(&client))
            && web.on
            && !web.prefix.is_empty()
        {
            assert_eq!(web.error, None);
            break web.prefix;
        }
    };
    let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket.set_read_timeout(Some(DEADLINE)).unwrap();
    write!(
        socket,
        "GET /{prefix}/ HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    socket.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    for path in ["/wrong/", "/"] {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket.set_read_timeout(Some(DEADLINE)).unwrap();
        write!(
            socket,
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 404"), "{path}: {response}");
    }
    assert!(
        TcpStream::connect(("127.0.0.2", port)).is_err(),
        "listener must not bind all IPv4 addresses"
    );
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(DEADLINE)).unwrap();
    write!(
        stream,
        "GET /{prefix}/api/events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
    )
    .unwrap();
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    assert!(stream.read_line(&mut line).unwrap() > 0);
    assert!(line.starts_with("HTTP/1.1 200"), "{line}");
    let mut is_event_stream = false;
    loop {
        line.clear();
        assert!(stream.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        is_event_stream |= line.trim_end() == "Content-Type: text/event-stream";
    }
    assert!(is_event_stream);
    client.send(&relay::web(Some(false))).unwrap();
    loop {
        if let Some(web) = relay::WebStatus::parse(&receive(&client))
            && !web.on
        {
            break;
        }
    }
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    let deadline = std::time::Instant::now() + DEADLINE;
    let mut pending = [0; 1024];
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "event stream stayed open after disable"
        );
        stream.get_ref().set_read_timeout(Some(remaining)).unwrap();
        if stream.read(&mut pending).expect("event stream must close") == 0 {
            break;
        }
    }
}

/// Windows: another account can reach the loopback port, but without the
/// token in the account's `server.port` it is never served.
#[cfg(windows)]
#[test]
fn without_the_token_the_port_serves_nothing() {
    use std::io::{Read as _, Write as _};

    let state = State::new("token");
    state.output("start");
    let record: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(state.0.join("server.port")).unwrap())
            .unwrap();
    let port = record["port"].as_u64().unwrap() as u16;
    let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let wrong = json!({"type": "local", "token": "0".repeat(64)});
    socket
        .write_all(format!("{wrong}\n{}\n{}\n", plain::hello(), json!({"type": "list"})).as_bytes())
        .unwrap();
    let mut answer = Vec::new();
    let _ = socket.read_to_end(&mut answer);
    let answer = String::from_utf8_lossy(&answer);
    assert!(
        !answer.contains("hello") && !answer.contains("sessions"),
        "{answer}"
    );
}

/// Closing a terminal signals only its own session: a process in a
/// session of its own keeps running, whichever shell the terminal runs.
#[cfg(unix)]
#[test]
fn closing_a_terminal_leaves_other_sessions_alone() {
    use std::os::unix::process::CommandExt as _;
    for shell in ["/bin/sh", "/bin/bash"] {
        if !std::path::Path::new(shell).exists() {
            continue;
        }
        let mut other = Command::new("sleep");
        other.arg("300");
        // SAFETY: setsid only, between fork and exec.
        unsafe {
            other.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut other = other.spawn().unwrap();
        let name = format!("term-other-{}", shell.rsplit('/').next().unwrap());
        let (_state, client, terminal) = shell_terminal(&name, shell);
        let job = background_job(&client, &terminal, "sleep 300");
        client
            .send(&json!({"type":"terminal_close","id":"c","terminal":terminal}))
            .unwrap();
        loop {
            let r = receive(&client);
            if r["type"] != "terminal_output" {
                assert_eq!(r["type"], "terminal_closed");
                break;
            }
        }
        assert!(
            !outlives(job, Duration::from_secs(5)),
            "{shell}: job {job} outlived close"
        );
        let unrelated = alive(other.id());
        let _ = other.kill();
        let _ = other.wait();
        assert!(
            unrelated,
            "{shell}: a process in another session was signalled"
        );
    }
}

/// A server that `stdio` run over SSH starts on demand keeps none of that SSH
/// session's environment, so its sessions don't believe they run over SSH
/// (issue #1042).
#[cfg(unix)]
#[test]
fn a_server_started_by_stdio_over_ssh_keeps_no_ssh_environment() {
    let state = State::new("ssh-env");
    std::fs::create_dir(&state.0).unwrap();
    let bridge = state
        .command("stdio")
        .env("SSH_CLIENT", "203.0.113.7 51234 22")
        .env("SSH_CONNECTION", "203.0.113.7 51234 198.51.100.2 22")
        .env("SSH_TTY", "/dev/pts/9")
        .env("SHELL", "/bin/sh")
        .env("HOME", &state.0)
        .env_remove("ENV")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let client = Connection::plain(Stream::Child(bridge), "test".into()).unwrap();
    plain::greet(&client, DEADLINE).unwrap().unwrap();
    let opened = request(
        &client,
        json!({"type":"terminal_open","id":"o","cwd":state.0,"rows":24,"cols":80}),
    );
    let terminal = opened["terminal"]
        .as_str()
        .expect("terminal id")
        .to_string();
    let output = until_exit(
        &client,
        &terminal,
        "printf 'ENV[%s|%s|%s]\\n' \"$SSH_CLIENT\" \"$SSH_CONNECTION\" \"$SSH_TTY\"; exit\n",
    );
    assert!(
        output.contains("ENV[||]"),
        "the server's shell sees SSH_*: {output:?}"
    );
}
