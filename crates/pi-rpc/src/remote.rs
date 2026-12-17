//! Remote hosts: a machine's `gentle-shell-server` accepts other machines'
//! devices over the network, and a device reaches a host it paired with.
//!
//! Trust follows SSH: each host has its own Ed25519 key ([`Identity`]) and its
//! own list of paired devices ([`Device`]); each device pins the host's key
//! fingerprint when it pairs. There is no central registry and nothing here
//! assumes a particular network: the host binds whatever address the caller
//! gives (loopback, a LAN address, a Tailscale address, `0.0.0.0`).
//!
//! The transport is TLS 1.3 with raw public keys (RFC 7250): both ends present
//! their Ed25519 key, and both prove possession of it with the handshake
//! signature, which the provider verifies. The client accepts only the pinned
//! host key. The host accepts a device in its list, or an unknown key whose
//! first message is a pairing request with the current one-time code
//! ([`Host::pairing_link`]): the code is spent, the device shows a short code
//! the host sends it, and it is added once the host's owner, seeing the same
//! code next to its name ([`Host::request`]), confirms it ([`Host::decide`]).
//!
//! After TLS, both ends exchange one JSON object per line. The first lines
//! form the authentication exchange, bounded in size and in time:
//!
//! - `{"type":"pair","code":"…","name":"…"}` → `{"type":"confirming","code":"123 456"}`,
//!   then, once the owner confirms, `{"type":"paired"}` (pairing only; a
//!   device already paired gets `paired` at once), then
//! - `{"type":"hello","version":1}` → `{"type":"hello","version":1}`.
//!
//! A peer whose first message is well formed but not allowed gets
//! `{"type":"refused","reason":"…"}`; a malformed or oversized one, or one
//! that misses the deadline, is closed without it. After `hello` the
//! [`Connection`] is full duplex: either end sends whenever it wants, and an
//! empty line is a keepalive each end sends on its own (the bounds are in
//! `remote/connection.rs`). What they say then is the session relay
//! ([`relay`]).
//!
//! A headless server (`gentle-shell-server`) speaks the same relay without
//! TLS or pairing ([`plain`]): over its owner-only local socket, and from
//! other machines over SSH ([`ssh`]) or Tailscale ([`tailnet`]), which
//! already authenticate and encrypt.

mod client;
mod connection;
mod devices;
mod exec;
mod host;
mod identity;
pub mod images;
pub mod local;
mod pairing;
pub mod phone_serve;
pub mod plain;
pub mod relay;
mod session;
pub mod ssh;
pub mod tailnet;
#[cfg(test)]
mod tests;
mod tls;

pub use client::{Unreachable, connect, pair};
pub use connection::{Connection, Stream};
pub use devices::Device;
pub use exec::Execs;
pub use host::{Host, Listener, PairingRequest};
pub use identity::Identity;
pub use pairing::{CODE_LIFETIME, CONFIRM_LIFETIME, PairingLink};
pub use session::{RECONNECTING, RECORD_DROPPED, RESOLVED, RemoteSession, SNAPSHOT};

use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The protocol version both ends announce in `hello`.
pub const PROTOCOL_VERSION: u64 = 1;

/// How long a peer has, from the TCP connection, to finish the TLS handshake
/// and the authentication exchange.
const AUTH_DEADLINE: Duration = Duration::from_secs(10);

/// How often each end of a [`Connection`] sends a keepalive (an empty line).
/// Shorter than the idle timeouts of common NAT mappings.
const PING_INTERVAL: Duration = Duration::from_secs(15);

/// How long a [`Connection`] waits without receiving anything, keepalives
/// included, or without its peer accepting a write, before it closes: three
/// missed keepalives.
const SILENCE_LIMIT: Duration = Duration::from_secs(45);

/// The longest line accepted after authentication, newline excluded: room
/// for a large session event, still a bound.
pub const LINE_LIMIT: usize = 32 * 1024 * 1024;

/// How many encrypted bytes a [`Connection`] may hold waiting for its peer to
/// read them. Reaching it closes the connection. Room for two lines of
/// [`LINE_LIMIT`].
const MAX_QUEUED_BYTES: usize = 64 * 1024 * 1024;

/// The bounds a host or a device applies. Always [`LIMITS`] outside tests,
/// which shorten them.
#[derive(Clone, Copy, Debug)]
struct Limits {
    auth_deadline: Duration,
    confirm_lifetime: Duration,
    ping_interval: Duration,
    silence_limit: Duration,
    line_limit: usize,
    max_queued: usize,
}

const LIMITS: Limits = Limits {
    auth_deadline: AUTH_DEADLINE,
    confirm_lifetime: CONFIRM_LIFETIME,
    ping_interval: PING_INTERVAL,
    silence_limit: SILENCE_LIMIT,
    line_limit: LINE_LIMIT,
    max_queued: MAX_QUEUED_BYTES,
};

/// Write `bytes` to `dir/name` atomically (a temp file renamed over it),
/// creating `dir` when missing. On Unix the file is readable by its owner
/// only (0600), and so is a directory this creates (0700).
fn write_private(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    let temp = dir.join(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, dir.join(name))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}
