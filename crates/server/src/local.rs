//! The server's endpoint on its own machine, which `stdio`, `status` and
//! `stop` join.
//!
//! - Unix: a socket in the 0700 state folder; who can open it is the owner.
//! - Windows (no Unix sockets for us to rely on): a TCP listener on
//!   `127.0.0.1`, any free port, and a random 256-bit token. Both go in
//!   `server.port` in the state folder (`%LOCALAPPDATA%`, which only the
//!   account can read), and a client's first line must carry that token,
//!   `{"type":"local","token":"…"}`, or it is dropped: another account on
//!   the machine can reach the port but can't read the token.

use std::io::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use pi_rpc::remote::Stream;

use crate::paths::Paths;

#[cfg(unix)]
pub type LocalStream = std::os::unix::net::UnixStream;
#[cfg(not(unix))]
pub type LocalStream = std::net::TcpStream;

/// The listening endpoint; dropping it removes its socket or port file.
pub struct Listener {
    #[cfg(unix)]
    inner: std::os::unix::net::UnixListener,
    #[cfg(not(unix))]
    inner: std::net::TcpListener,
    /// What clients must present first (Windows).
    token: Option<String>,
    endpoint: std::path::PathBuf,
}

impl Listener {
    /// Listen at `paths`' endpoint, replacing one a server that is gone left
    /// behind; refused while a server answers there.
    pub fn bind(paths: &Paths) -> Result<Self> {
        ensure_available(paths)?;
        let _ = std::fs::remove_file(&paths.endpoint);
        #[cfg(unix)]
        {
            let inner = std::os::unix::net::UnixListener::bind(&paths.endpoint)
                .with_context(|| format!("could not listen on {}", paths.endpoint.display()))?;
            Ok(Self {
                inner,
                token: None,
                endpoint: paths.endpoint.clone(),
            })
        }
        #[cfg(not(unix))]
        {
            let inner = std::net::TcpListener::bind(("127.0.0.1", 0))
                .context("could not listen on a loopback port")?;
            let token = token()?;
            let record = serde_json::json!({"port": inner.local_addr()?.port(), "token": token});
            write_atomically(&paths.endpoint, record.to_string().as_bytes())?;
            Ok(Self {
                inner,
                token: Some(token),
                endpoint: paths.endpoint.clone(),
            })
        }
    }

    pub fn accept(&self) -> std::io::Result<LocalStream> {
        self.inner.accept().map(|(stream, _)| stream)
    }

    /// What a client's first line must carry, on Windows.
    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    /// Where it listens, for the log.
    pub fn describe(&self) -> String {
        #[cfg(not(unix))]
        if let Ok(address) = self.inner.local_addr() {
            return format!("{address} ({})", self.endpoint.display());
        }
        self.endpoint.display().to_string()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.endpoint);
    }
}

/// Refuse an endpoint still served by an older server that ignores the lock.
pub fn ensure_available(paths: &Paths) -> Result<()> {
    if connect(paths).is_ok() {
        bail!("a server already listens at {}", paths.endpoint.display());
    }
    Ok(())
}

/// Join the server at `paths`' endpoint. On Windows the token line is
/// already sent: what follows is the relay.
pub fn connect(paths: &Paths) -> std::io::Result<LocalStream> {
    #[cfg(unix)]
    {
        LocalStream::connect(&paths.endpoint)
    }
    #[cfg(not(unix))]
    {
        let (port, token) = read_endpoint(&paths.endpoint)?;
        let mut stream = LocalStream::connect(("127.0.0.1", port))?;
        let line = serde_json::json!({"type": "local", "token": token});
        stream.write_all(format!("{line}\n").as_bytes())?;
        Ok(stream)
    }
}

/// The relay's stream over a local connection.
pub fn relay_stream(stream: LocalStream) -> Stream {
    #[cfg(unix)]
    {
        Stream::Unix(stream)
    }
    #[cfg(not(unix))]
    {
        Stream::Tcp(stream)
    }
}

/// Whether `message`, a local client's first, carries `token`.
#[cfg_attr(unix, allow(dead_code))]
pub fn presents(message: &serde_json::Value, token: &str) -> bool {
    use subtle::ConstantTimeEq as _;
    message["type"] == "local"
        && message["token"]
            .as_str()
            .is_some_and(|given| given.as_bytes().ct_eq(token.as_bytes()).into())
}

/// The port and token in a Windows `server.port`.
#[cfg_attr(unix, allow(dead_code))]
fn read_endpoint(file: &Path) -> std::io::Result<(u16, String)> {
    let text = std::fs::read_to_string(file)?;
    let record: serde_json::Value = serde_json::from_str(&text)?;
    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidData, "a damaged server.port");
    let port = record["port"]
        .as_u64()
        .and_then(|port| u16::try_from(port).ok())
        .ok_or_else(invalid)?;
    let token = record["token"].as_str().ok_or_else(invalid)?.to_string();
    Ok((port, token))
}

/// 32 random bytes, in hex.
pub fn token() -> Result<String> {
    use ring::rand::SecureRandom as _;
    let mut bytes = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("the system gave no random bytes"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Write `bytes` to `file` through a temporary file renamed over it, so a
/// client never reads half of it.
#[cfg_attr(unix, allow(dead_code))]
fn write_atomically(file: &Path, bytes: &[u8]) -> Result<()> {
    let temp = file.with_extension(format!("tmp-{}", std::process::id()));
    let written = std::fs::File::create(&temp)
        .and_then(|mut out| out.write_all(bytes).and_then(|()| out.sync_all()))
        .and_then(|()| std::fs::rename(&temp, file));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written.with_context(|| format!("could not write {}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_right_token_opens_the_door() {
        let token = token().unwrap();
        assert_eq!(token.len(), 64);
        assert!(presents(&json!({"type": "local", "token": token}), &token));
        assert!(!presents(
            &json!({"type": "local", "token": "0".repeat(64)}),
            &token
        ));
        assert!(!presents(&json!({"type": "hello", "version": 1}), &token));
        assert!(!presents(&json!({"type": "local"}), &token));
    }

    #[test]
    fn the_port_file_round_trips_and_a_damaged_one_is_refused() {
        let dir = std::env::temp_dir().join(format!("gss-local-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("server.port");
        write_atomically(&file, br#"{"port":4242,"token":"ab"}"#).unwrap();
        assert_eq!(read_endpoint(&file).unwrap(), (4242, "ab".to_string()));
        write_atomically(&file, br#"{"port":70000,"token":"ab"}"#).unwrap();
        assert!(read_endpoint(&file).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
