//! `gentle-screen launch` answers and lets go of its caller's pipes even
//! while the app it started keeps running: the agent's tool reads the
//! answer until the pipes close, so a launched app holding a copy of them
//! hangs the tool (and its Stop) until that app exits.

use std::io::Read as _;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// A long-lived command with no window, so `launch` times out after its
/// one-second wait while the process stays alive.
fn long_lived() -> Vec<&'static str> {
    if cfg!(windows) {
        vec!["ping", "-n", "20", "127.0.0.1"]
    } else {
        vec!["sleep", "20"]
    }
}

/// The pid in "<program> started (pid N) but showed no window …".
fn started_pid(answer: &str) -> Option<u32> {
    let rest = &answer[answer.find("(pid ")? + 5..];
    rest[..rest.find(')')?].parse().ok()
}

#[test]
fn launch_answers_without_waiting_for_the_launched_app() {
    let data = std::env::temp_dir().join(format!("gsg-screen-launch-{}", std::process::id()));
    let op = serde_json::json!({ "op": "launch", "command": long_lived(), "wait": 1 });
    let mut screen = Command::new(env!("CARGO_BIN_EXE_gentle-shell-gpui"))
        .args(["--screen", "--json", &op.to_string()])
        .env("GENTLE_SHELL_GPUI_DATA_DIR", &data)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start gentle-screen");
    let mut stdout = screen.stdout.take().unwrap();
    let mut stderr = screen.stderr.take().unwrap();

    // Read both pipes to the end, as the tool does, off the test thread.
    let (done, answered) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut out, mut err) = (String::new(), String::new());
        let _ = stdout.read_to_string(&mut out);
        let _ = stderr.read_to_string(&mut err);
        let _ = done.send((out, err));
    });
    let status = screen.wait().expect("gentle-screen exits");
    let result = answered.recv_timeout(Duration::from_secs(8));

    // Stop the launched process whatever happened.
    if let Some(pid) = result.as_ref().ok().and_then(|(out, _)| started_pid(out)) {
        let quit = serde_json::json!({ "op": "quit", "pid": pid }).to_string();
        let _ = Command::new(env!("CARGO_BIN_EXE_gentle-shell-gpui"))
            .args(["--screen", "--json", &quit])
            .env("GENTLE_SHELL_GPUI_DATA_DIR", &data)
            .output();
    }
    let _ = std::fs::remove_dir_all(&data);

    let (out, err) = result.expect(
        "gentle-screen exited but its stdout/stderr stayed open: the launched app inherited them",
    );
    assert_eq!(status.code(), Some(124), "stdout: {out}\nstderr: {err}");
    let answer: serde_json::Value = serde_json::from_str(out.trim()).expect("a JSON answer");
    assert_eq!(answer["error"]["kind"], "timeout", "{answer}");
    assert!(started_pid(&out).is_some(), "{answer}");
    assert_eq!(err, "");
}
