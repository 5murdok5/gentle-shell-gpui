//! The opening of a plain connection to a headless server, however it was
//! reached (its local socket, SSH, the tailnet): each end sends `hello` in
//! [`PROTOCOL_VERSION`] first; the server's adds its version,
//! `"closeUndo": true` ([`closes_with_undo`]), `"exec": true` (it runs
//! `exec` for the machine's owner, [`runs_exec`]), `"engram": true` (it
//! reads its Engram for the same clients, [`runs_engram`]), `"files": true`
//! (it lists and reads its files for them, read-only, [`runs_files`]),
//! `"login": true` (it runs its sign-in helper for them, [`runs_login`]),
//! `"terminalSessions": true`
//! (it opens terminals for the same clients, on Linux and macOS,
//! [`supports_terminal_sessions`]), the system it runs on
//! (`"os"`, [`server_os`]) and whether it keeps the machine list (`"host"`,
//! [`is_host`]; with `"hostMoved"` where the host moved once it stepped
//! down), and the id of this run of the server (`"instance"`, which a host
//! compares with its own to tell itself in its machine list), or the
//! server answers `refused` with why it won't serve this caller.

use super::{Connection, PROTOCOL_VERSION};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::sync::mpsc;
use std::time::Duration;

/// `hello`, as each end sends it first.
pub fn hello() -> Value {
    json!({"type": "hello", "version": PROTOCOL_VERSION})
}

/// The first message `connection` receives, within `deadline`; `None` when
/// the connection closed or the deadline passed first.
pub fn first_message(connection: &Connection, deadline: Duration) -> Option<Value> {
    let incoming = connection.incoming();
    let (sent, received) = mpsc::channel();
    std::thread::Builder::new()
        .name("remote-hello".into())
        .spawn(move || {
            let _ = sent.send(incoming.recv_blocking().ok());
        })
        .ok()?;
    received.recv_timeout(deadline).ok().flatten()
}

/// Whether `message` is a `hello` in this protocol version; why not.
pub fn check_hello(message: &Value) -> Result<()> {
    match message["type"].as_str() {
        Some("hello") if message["version"] == PROTOCOL_VERSION => Ok(()),
        Some("hello") => bail!("the server speaks protocol version {}", message["version"]),
        Some("refused") => bail!(
            "the server refused: {}",
            message["reason"].as_str().unwrap_or("no reason given")
        ),
        _ => bail!("the server sent an unexpected reply"),
    }
}

/// Whether the server whose `hello` this is keeps a session closed with
/// `undo` running for that long (`"closeUndo": true`). One that doesn't
/// say so stops the agent at once, whatever the `close` asks.
pub fn closes_with_undo(hello: &Value) -> bool {
    hello["closeUndo"] == true
}

/// Whether the server whose `hello` this is runs `exec`
/// (`"exec": true`): one that doesn't say so answers it "unknown message
/// type".
pub fn runs_exec(hello: &Value) -> bool {
    hello["exec"] == true
}

/// Whether the server whose `hello` this is reads its machine's Engram
/// for the machine's owner (`"engram": true`): one that doesn't say so
/// answers `engram` "unknown message type".
pub fn runs_engram(hello: &Value) -> bool {
    hello["engram"] == true
}

/// Whether the server whose `hello` this is lists and reads its machine's
/// files for the machine's owner (`"files": true`): one that doesn't say
/// so answers `fs_list` and `fs_read` "unknown message type".
pub fn runs_files(hello: &Value) -> bool {
    hello["files"] == true
}

/// Whether the server whose `hello` this is signs in to model providers
/// on its machine for the machine's owner, with its own sign-in helper and
/// `auth.json` (`"login": true`): one that doesn't say so answers
/// `login_open` "unknown message type".
pub fn runs_login(hello: &Value) -> bool {
    hello["login"] == true
}

/// Whether the server whose `hello` this is opens terminals for the
/// machine's owner (`"terminalSessions": true`: a Linux or macOS server);
/// one that doesn't say so, older or on Windows, has none.
pub fn supports_terminal_sessions(hello: &Value) -> bool {
    hello["terminalSessions"] == true
}

/// The system the server whose `hello` this is runs on, as Rust names it
/// (`"macos"`, `"linux"`, `"windows"`); `None` from one that doesn't say.
pub fn server_os(hello: &Value) -> Option<&str> {
    hello["os"].as_str()
}

/// Whether this local Windows connection offers keyed first-host recovery.
/// Missing, false, or malformed flags never authorize a keyed promotion.
pub fn supports_first_host_recovery(hello: &Value) -> bool {
    hello["firstHostRecovery"] == true
}

/// Whether the server whose `hello` this is is the host: it keeps the
/// machine list (`make_host`).
pub fn is_host(hello: &Value) -> bool {
    hello["host"] == true
}

/// Send `hello` on `connection` and wait up to `deadline` for the server's.
pub fn greet(connection: &Connection, deadline: Duration) -> Result<Option<Value>> {
    connection.send(&hello())?;
    let Some(reply) = first_message(connection, deadline) else {
        return Ok(None);
    };
    check_hello(&reply)?;
    Ok(Some(reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_host_recovery_requires_explicit_true() {
        let mut message = hello();
        assert!(!supports_first_host_recovery(&message));
        for (flag, expected) in [
            (json!(false), false),
            (json!("true"), false),
            (json!(true), true),
        ] {
            message["firstHostRecovery"] = flag;
            assert_eq!(supports_first_host_recovery(&message), expected);
        }
    }

    #[test]
    fn terminal_sessions_require_an_explicit_true_in_v1_hello() {
        assert_eq!(hello(), json!({"type": "hello", "version": 1}));
        let mut reply = json!({
            "type": "hello",
            "version": 1,
            "server": "test",
            "os": "linux",
            "host": true,
            "hostMoved": null,
            "closeUndo": true,
            "instance": "test",
        });
        assert!(check_hello(&reply).is_ok());
        assert!(!supports_terminal_sessions(&reply));
        for (flag, supported) in [
            (json!(false), false),
            (json!(null), false),
            (json!("true"), false),
            (json!(1), false),
            (json!(true), true),
        ] {
            reply["terminalSessions"] = flag;
            assert!(check_hello(&reply).is_ok());
            assert_eq!(supports_terminal_sessions(&reply), supported);
            assert!(closes_with_undo(&reply));
            assert!(is_host(&reply));
            assert_eq!(server_os(&reply), Some("linux"));
        }
    }

    #[test]
    fn hello_is_checked_by_type_and_version() {
        assert!(check_hello(&hello()).is_ok());
        let newer = json!({"type": "hello", "version": PROTOCOL_VERSION + 1});
        assert!(check_hello(&newer).is_err());
        let refused = json!({"type": "refused", "reason": "busy"});
        assert_eq!(
            check_hello(&refused).unwrap_err().to_string(),
            "the server refused: busy"
        );
    }

    #[test]
    fn only_a_server_that_says_so_runs_exec() {
        let mut hello = hello();
        assert!(!runs_exec(&hello), "a server from before exec");
        hello["exec"] = json!("yes");
        assert!(!runs_exec(&hello));
        hello["exec"] = json!(true);
        assert!(runs_exec(&hello));
    }

    #[test]
    fn only_a_server_that_says_so_reads_files() {
        let mut hello = hello();
        assert!(!runs_files(&hello), "a server from before files");
        hello["files"] = json!("yes");
        assert!(!runs_files(&hello));
        hello["files"] = json!(true);
        assert!(runs_files(&hello));
    }

    #[test]
    fn only_a_server_that_says_so_signs_in_there() {
        let mut hello = hello();
        assert!(!runs_login(&hello), "a server from before login");
        hello["login"] = json!("yes");
        assert!(!runs_login(&hello));
        hello["login"] = json!(true);
        assert!(runs_login(&hello));
    }

    #[test]
    fn only_a_server_that_says_so_reads_engram() {
        let mut hello = hello();
        assert!(!runs_engram(&hello), "a server from before engram");
        hello["engram"] = json!("yes");
        assert!(!runs_engram(&hello));
        hello["engram"] = json!(true);
        assert!(runs_engram(&hello));
    }
}
