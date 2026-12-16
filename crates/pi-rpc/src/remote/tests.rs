//! The remote rules through the public API, over `127.0.0.1` port 0.

use super::client::connect_any;
use super::connection::INCOMING_MESSAGES;
use super::host::{MAX_AUTHENTICATING, MAX_AUTHENTICATING_PER_ADDRESS, Slots};
use super::tls::{Handshake, client_config, server_config};
use super::*;
use rustls::sign::CertifiedKey;
use serde_json::{Value, json};
use std::io::{ErrorKind, Read as _};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A fresh directory under the system temp dir, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("pi-rpc-remote-{}-{name}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        Self(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn start(dir: &Path) -> (Arc<Host>, Listener) {
    start_with(dir, LIMITS)
}

/// A host whose owner confirms every device that asks to pair.
fn start_with(dir: &Path, limits: Limits) -> (Arc<Host>, Listener) {
    let (host, listener) = start_asking(dir, limits);
    confirm_every_device(&host, &listener);
    (host, listener)
}

/// Confirm each device that asks `host` to pair through `listener`.
fn confirm_every_device(host: &Arc<Host>, listener: &Listener) {
    let (owner, requests) = (host.clone(), listener.requests());
    std::thread::spawn(move || {
        while requests.recv_blocking().is_ok() {
            if let Some(request) = owner.request() {
                owner.decide(&request.key, true);
            }
        }
    });
}

/// A host whose owner confirms or declines by hand ([`Host::decide`]).
fn start_asking(dir: &Path, limits: Limits) -> (Arc<Host>, Listener) {
    let host = Host::open_with(dir, limits).unwrap();
    let listener = host.listen("127.0.0.1:0".parse().unwrap()).unwrap();
    (host, listener)
}

/// Pair, not looking at the code the device would show.
fn pair(link: &PairingLink, name: &str, identity: &Identity) -> anyhow::Result<Connection> {
    super::pair(link, name, identity, |_| {}).map(|(connection, _)| connection)
}

/// Start pairing `identity` with `link` on its own thread: the code the
/// device shows comes on the first receiver, the outcome on the second.
fn pair_in_background(
    link: &PairingLink,
    name: &str,
    identity: &Identity,
) -> (
    std::sync::mpsc::Receiver<String>,
    std::sync::mpsc::Receiver<anyhow::Result<Connection>>,
) {
    let (shown, code) = std::sync::mpsc::channel();
    let (done, outcome) = std::sync::mpsc::channel();
    let (link, name, identity) = (link.clone(), name.to_string(), identity.clone());
    std::thread::spawn(move || {
        let paired = super::pair(&link, &name, &identity, move |code| {
            let _ = shown.send(code.to_string());
        })
        .map(|(connection, _)| connection);
        let _ = done.send(paired);
    });
    (code, outcome)
}

/// Whether `listener` says, within ten seconds, that a pairing request
/// came or ended.
fn request_changed(listener: &Listener) -> bool {
    let requests = listener.requests();
    let (done, changed) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(requests.recv_blocking().is_ok());
    });
    changed
        .recv_timeout(Duration::from_secs(10))
        .unwrap_or(false)
}

/// The request waiting on `host`, once `listener` says one came.
fn asked(host: &Host, listener: &Listener) -> PairingRequest {
    assert!(request_changed(listener), "no device asked to pair");
    host.request().expect("a device asks to pair")
}

fn link(host: &Host, listener: &Listener, issued: SystemTime) -> PairingLink {
    host.pairing_link("127.0.0.1", listener.local_addr().port(), issued)
        .unwrap()
}

fn device(temp: &TempDir, name: &str) -> Identity {
    Identity::load_or_create(&temp.join(name)).unwrap()
}

fn reconnect(host: &Host, listener: &Listener, identity: &Identity) -> anyhow::Result<Connection> {
    connect(
        "127.0.0.1",
        listener.local_addr().port(),
        &host.identity().fingerprint(),
        identity,
    )
    .map(|(connection, _)| connection)
}

/// A TLS session to the host as `identity`, before any message.
fn raw_session(host: &Host, listener: &Listener, identity: &Identity) -> Handshake {
    session_with(host, listener, identity.certified_key().unwrap()).unwrap()
}

/// A TLS session to the host presenting `key`, before any message.
fn session_with(
    host: &Host,
    listener: &Listener,
    key: Arc<CertifiedKey>,
) -> anyhow::Result<Handshake> {
    let config = client_config(key, &host.identity().fingerprint())?;
    let socket = TcpStream::connect(listener.local_addr())?;
    let name = rustls::pki_types::ServerName::from(listener.local_addr().ip());
    let tls = rustls::ClientConnection::new(config, name)?;
    Handshake::complete(tls.into(), socket, Instant::now() + LIMITS.auth_deadline)
}

/// `public`'s key with `signer`'s private key: a peer claiming a key it
/// does not hold.
fn mismatched(public: &Identity, signer: &Identity) -> Arc<CertifiedKey> {
    let public = public.certified_key().unwrap();
    let signer = signer.certified_key().unwrap();
    Arc::new(CertifiedKey::new(public.cert.clone(), signer.key.clone()))
}

/// A one-connection host on 127.0.0.1 presenting `key`, answering `hello`
/// with `version`. Its port, and the thread to join.
fn fake_host(
    key: Arc<CertifiedKey>,
    version: u64,
) -> (u16, std::thread::JoinHandle<anyhow::Result<()>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let host = std::thread::spawn(move || {
        let (socket, _) = listener.accept()?;
        let tls = rustls::ServerConnection::new(server_config(key)?)?;
        let deadline = Instant::now() + LIMITS.auth_deadline;
        let mut session = Handshake::complete(tls.into(), socket, deadline)?;
        session.receive_line()?;
        session.send(&json!({"type": "hello", "version": version}))?;
        // Stay until the client has read the answer and gone.
        let _ = session.receive_line();
        Ok(())
    });
    (port, host)
}

/// `identity` as a paired device, authenticated over a raw TLS session, and
/// the host's side of that connection.
fn authenticated(host: &Host, listener: &Listener, identity: &Identity) -> (Handshake, Connection) {
    host.add_device("Device", &identity.public_key(), SystemTime::now())
        .unwrap();
    let mut session = raw_session(host, listener, identity);
    session
        .send(&json!({"type": "hello", "version": PROTOCOL_VERSION}))
        .unwrap();
    assert_eq!(session.receive_line().unwrap()["type"], "hello");
    let served = listener.connections().recv_blocking().unwrap();
    (session, served)
}

/// Both ends of one connection with `limits`; the client is built from a raw
/// handshake, since [`connect`] always uses [`LIMITS`].
fn both_with(temp: &TempDir, limits: Limits) -> (Arc<Host>, Listener, Connection, Connection) {
    let (host, listener) = start_with(&temp.join("host"), limits);
    let phone = device(temp, "phone");
    host.add_device("Phone", &phone.public_key(), SystemTime::now())
        .unwrap();
    let mut session = raw_session(&host, &listener, &phone);
    session
        .send(&json!({"type": "hello", "version": PROTOCOL_VERSION}))
        .unwrap();
    assert_eq!(session.receive_line().unwrap()["type"], "hello");
    let peer = session.peer_key().unwrap();
    let client = session.into_connection(peer, limits).unwrap();
    let served = listener.connections().recv_blocking().unwrap();
    (host, listener, client, served)
}

/// Keepalives every 100 ms, silence limit 600 ms.
fn short_liveness() -> Limits {
    Limits {
        ping_interval: Duration::from_millis(100),
        silence_limit: Duration::from_millis(600),
        ..LIMITS
    }
}

/// Everything `incoming` delivers until it closes, when that is within
/// `within`; `None` when it stays open.
fn closes_within(incoming: async_channel::Receiver<Value>, within: Duration) -> Option<Vec<Value>> {
    let (done, closed) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut received = Vec::new();
        while let Ok(message) = incoming.recv_blocking() {
            received.push(message);
        }
        let _ = done.send(received);
    });
    closed.recv_timeout(within).ok()
}

/// The first message `incoming` delivers within `within`.
fn first_within(incoming: async_channel::Receiver<Value>, within: Duration) -> Option<Value> {
    let (done, first) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if let Ok(message) = incoming.recv_blocking() {
            let _ = done.send(message);
        }
    });
    first.recv_timeout(within).ok()
}

/// Read `socket` until the other end closes it, within `within`: how many
/// bytes came, or `None` when it stayed open.
fn read_until_closed(socket: &TcpStream, within: Duration) -> Option<usize> {
    let mut socket = socket.try_clone().unwrap();
    let deadline = Instant::now() + within;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0;
    loop {
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())?;
        socket.set_read_timeout(Some(left)).unwrap();
        match socket.read(&mut buffer) {
            Ok(0) => return Some(total),
            Ok(n) => total += n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return None;
            }
            Err(_) => return Some(total),
        }
    }
}

/// Wait up to `within` for the host to close `socket`; how long it took, or
/// `None` when it stayed open.
fn closed_within(socket: &mut TcpStream, within: Duration) -> Option<Duration> {
    socket.set_read_timeout(Some(within)).unwrap();
    let start = Instant::now();
    match socket.read(&mut [0u8; 1]) {
        Ok(0) => Some(start.elapsed()),
        Err(e) if !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
            Some(start.elapsed())
        }
        _ => None,
    }
}

fn error_text<T>(result: anyhow::Result<T>) -> String {
    format!("{:#}", result.err().expect("expected a refusal"))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
fn identity_persists_across_loads_and_is_private() {
    let temp = TempDir::new("identity");
    let dir = temp.join("nested/keys");
    let first = Identity::load_or_create(&dir).unwrap();
    let again = Identity::load_or_create(&dir).unwrap();
    assert_eq!(first.public_key(), again.public_key());
    assert_eq!(first.fingerprint(), again.fingerprint());
    // base64url of 32 bytes, and `SHA256:` + base64url of a 32-byte digest.
    assert_eq!(first.public_key().len(), 43);
    assert!(first.fingerprint().starts_with("SHA256:"));
    assert_eq!(first.fingerprint().len(), "SHA256:".len() + 43);
    // Another directory is another identity.
    let other = Identity::load_or_create(&temp.join("other")).unwrap();
    assert_ne!(first.public_key(), other.public_key());
    assert_ne!(first.fingerprint(), other.fingerprint());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir.join("identity.key")), 0o600);
        assert_eq!(mode(&dir), 0o700);
    }
}

#[test]
fn pairing_link_round_trips() {
    let temp = TempDir::new("link");
    let (host, listener) = start(&temp.join("host"));
    let minted = link(&host, &listener, SystemTime::now());
    let text = minted.to_string();
    assert!(text.starts_with("gentle-shell://pair?v=1&"), "{text}");
    assert_eq!(PairingLink::parse(&text).unwrap(), minted);
    assert_eq!(minted.host, "127.0.0.1");
    assert_eq!(minted.port, listener.local_addr().port());
    assert_eq!(minted.fingerprint, host.identity().fingerprint());
    for host in ["::1", "100.101.102.103", "my-box.tailnet.ts.net"] {
        let other = PairingLink {
            host: host.into(),
            ..minted.clone()
        };
        assert_eq!(PairingLink::parse(&other.to_string()).unwrap(), other);
    }
}

#[test]
fn malformed_pairing_links_are_rejected() {
    let fp = format!("SHA256:{}", "A".repeat(43));
    let good = format!("gentle-shell://pair?v=1&host=10.0.0.2&port=7700&code=abc_-1&fp={fp}");
    assert!(PairingLink::parse(&good).is_ok());
    let bad = [
        String::new(),
        "gentle-shell://pair?".into(),
        good.replace("gentle-shell://pair?", "https://pair?"),
        good.replace("&port=7700", ""),
        good.replace("port=7700", "port=0"),
        good.replace("port=7700", "port=70000"),
        good.replace("port=7700", "port=x"),
        good.replace("host=10.0.0.2", "host="),
        good.replace("host=10.0.0.2", "host=a/b"),
        good.replace("code=abc_-1", "code="),
        good.replace("code=abc_-1", "code=a+b"),
        good.replace(&fp, "SHA256:short"),
        good.replace(&fp, &"A".repeat(50)),
        format!("{good}&port=7700"),
        format!("{good}&extra=1"),
        format!("{good}&novalue"),
        good.replace("v=1&", ""),
        "gentle-shell://pair?v=1&host=\u{e9}&port=1&code=a&fp=b".into(),
    ];
    for link in bad {
        assert!(PairingLink::parse(&link).is_err(), "accepted {link:?}");
    }
}

#[test]
fn unknown_pairing_link_version_is_rejected() {
    let fp = format!("SHA256:{}", "A".repeat(43));
    for version in ["2", "0", "x", ""] {
        let link = format!("gentle-shell://pair?v={version}&host=h&port=1&code=c&fp={fp}");
        let error = format!("{:#}", PairingLink::parse(&link).err().unwrap());
        assert!(error.contains("version"), "{error}");
    }
}

/// A device hears the `hello` its host was given, pairing and reconnecting,
/// in this protocol's type and version whatever it was given.
#[test]
fn a_device_hears_the_hello_its_host_answers_with() {
    let temp = TempDir::new("hello");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    let code = link(&host, &listener, SystemTime::now());
    let (_, hello) = super::pair(&code, "Phone", &phone, |_| {}).unwrap();
    assert_eq!(hello, json!({"type": "hello", "version": PROTOCOL_VERSION}));

    host.answer_hello_with(json!({"type": "other", "version": 9, "exec": true}));
    let port = listener.local_addr().port();
    let fingerprint = host.identity().fingerprint();
    let (_, hello) = connect("127.0.0.1", port, &fingerprint, &phone).unwrap();
    assert_eq!(
        hello,
        json!({"type": "hello", "version": PROTOCOL_VERSION, "exec": true})
    );
    assert!(plain::runs_exec(&hello));
}

#[test]
fn pairing_with_a_valid_code_lists_the_device_and_reconnects_without_a_code() {
    let temp = TempDir::new("pair");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    let before = unix_now();
    let client = pair(&link(&host, &listener, SystemTime::now()), "Phone", &phone).unwrap();
    let devices = host.devices().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].name, "Phone");
    assert_eq!(devices[0].key, phone.public_key());
    assert!((before..=unix_now()).contains(&devices[0].added));
    assert_eq!(client.peer_key(), host.identity().public_key());

    // The host gets the authenticated connection, and both ends send freely.
    let served = listener.connections().recv_blocking().unwrap();
    assert_eq!(served.peer_key(), phone.public_key());
    served.send(&json!({"type": "event", "n": 1})).unwrap();
    client.send(&json!({"type": "request", "n": 2})).unwrap();
    assert_eq!(
        client.incoming().recv_blocking().unwrap(),
        json!({"type": "event", "n": 1})
    );
    assert_eq!(
        served.incoming().recv_blocking().unwrap(),
        json!({"type": "request", "n": 2})
    );
    drop(client);
    assert!(served.incoming().recv_blocking().is_err());

    // Later, the paired device connects with no code at all.
    let again = reconnect(&host, &listener, &phone).unwrap();
    assert_eq!(again.peer_key(), host.identity().public_key());
    let served = listener.connections().recv_blocking().unwrap();
    assert_eq!(served.peer_key(), phone.public_key());
    assert_eq!(host.devices().unwrap(), devices);
}

#[test]
fn a_device_is_paired_once_the_owner_confirms_the_code_it_shows() {
    let temp = TempDir::new("confirm");
    let (host, listener) = start_asking(&temp.join("host"), LIMITS);
    let phone = device(&temp, "phone");
    let (code, outcome) =
        pair_in_background(&link(&host, &listener, SystemTime::now()), "Phone", &phone);

    // The owner sees who asks and the code it shows; nothing is listed yet.
    let request = asked(&host, &listener);
    let shown = code.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(
        request,
        PairingRequest {
            name: "Phone".into(),
            key: phone.public_key(),
            code: shown.clone(),
        }
    );
    assert!(pairing::valid_confirmation_code(&shown), "{shown:?}");
    assert!(host.devices().unwrap().is_empty());
    assert!(
        outcome.try_recv().is_err(),
        "paired before the owner confirmed"
    );

    // Only the key that asks can be confirmed.
    assert!(!host.decide(&device(&temp, "other").public_key(), true));
    assert!(host.decide(&phone.public_key(), true));
    let client = outcome
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    assert_eq!(client.peer_key(), host.identity().public_key());
    let listed = host.devices().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].name.as_str(), listed[0].key.as_str()),
        ("Phone", phone.public_key().as_str())
    );
    assert_eq!(
        listener.connections().recv_blocking().unwrap().peer_key(),
        phone.public_key()
    );
    // Answered, it is no longer asked about.
    assert_eq!(host.request(), None);
    assert!(!host.decide(&phone.public_key(), true));
    assert!(request_changed(&listener));
}

#[test]
fn a_declined_device_is_refused_and_its_code_is_spent() {
    let temp = TempDir::new("decline");
    let (host, listener) = start_asking(&temp.join("host"), LIMITS);
    let phone = device(&temp, "phone");
    let code = link(&host, &listener, SystemTime::now());
    let (_, outcome) = pair_in_background(&code, "Phone", &phone);
    let request = asked(&host, &listener);
    assert!(host.decide(&request.key, false));
    let error = error_text(outcome.recv_timeout(Duration::from_secs(10)).unwrap());
    assert!(error.contains("declined"), "{error}");
    assert!(host.devices().unwrap().is_empty());
    assert_eq!(host.request(), None);

    // The link paired nobody, and can't be used again.
    let error = error_text(pair(&code, "Phone", &phone));
    assert!(error.contains("pairing code"), "{error}");
    assert!(host.devices().unwrap().is_empty());
}

#[test]
fn a_request_nobody_answers_ends_refused() {
    let temp = TempDir::new("unanswered");
    let limits = Limits {
        confirm_lifetime: Duration::from_millis(300),
        ..LIMITS
    };
    let (host, listener) = start_asking(&temp.join("host"), limits);
    let phone = device(&temp, "phone");
    let error = error_text(pair(
        &link(&host, &listener, SystemTime::now()),
        "Phone",
        &phone,
    ));
    assert!(error.contains("in time"), "{error}");
    assert_eq!(host.request(), None);
    assert!(host.devices().unwrap().is_empty());
}

#[test]
fn a_device_waiting_when_the_host_stops_listening_is_refused() {
    let temp = TempDir::new("withdrawn");
    let (host, listener) = start_asking(&temp.join("host"), LIMITS);
    let phone = device(&temp, "phone");
    let (_, outcome) =
        pair_in_background(&link(&host, &listener, SystemTime::now()), "Phone", &phone);
    let request = asked(&host, &listener);
    drop(listener);
    let error = error_text(outcome.recv_timeout(Duration::from_secs(10)).unwrap());
    assert!(error.contains("stopped listening"), "{error}");
    assert_eq!(host.request(), None);
    assert!(!host.decide(&request.key, true));
    assert!(host.devices().unwrap().is_empty());
}

#[test]
fn unknown_key_without_a_code_is_refused() {
    let temp = TempDir::new("unknown");
    let (host, listener) = start(&temp.join("host"));
    let stranger = device(&temp, "stranger");
    let error = error_text(reconnect(&host, &listener, &stranger));
    assert!(error.contains("not paired"), "{error}");
    assert!(host.devices().unwrap().is_empty());
}

#[test]
fn wrong_code_is_refused_and_the_valid_code_still_works() {
    let temp = TempDir::new("wrong");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    let valid = link(&host, &listener, SystemTime::now());
    let mut wrong = valid.clone();
    // Change the first character to one it is not, so the code always differs.
    let first = if valid.code.starts_with('x') {
        'y'
    } else {
        'x'
    };
    wrong.code = format!("{first}{}", &valid.code[1..]);
    let error = error_text(pair(&wrong, "Phone", &phone));
    assert!(error.contains("pairing code"), "{error}");
    assert!(host.devices().unwrap().is_empty());

    pair(&valid, "Phone", &phone).unwrap();
    assert_eq!(host.devices().unwrap().len(), 1);
}

#[test]
fn expired_code_is_refused() {
    let temp = TempDir::new("expired");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    let issued = SystemTime::now() - CODE_LIFETIME - Duration::from_secs(1);
    let error = error_text(pair(&link(&host, &listener, issued), "Phone", &phone));
    assert!(error.contains("pairing code"), "{error}");
    assert!(host.devices().unwrap().is_empty());
}

#[test]
fn a_used_code_presented_by_a_second_key_is_refused() {
    let temp = TempDir::new("used");
    let (host, listener) = start(&temp.join("host"));
    let code = link(&host, &listener, SystemTime::now());
    let phone = device(&temp, "phone");
    let laptop = device(&temp, "laptop");
    pair(&code, "Phone", &phone).unwrap();
    let paired = host.devices().unwrap();
    let error = error_text(pair(&code, "Laptop", &laptop));
    assert!(error.contains("pairing code"), "{error}");
    assert_eq!(host.devices().unwrap(), paired);
    assert_eq!(paired.len(), 1);
    assert_eq!(paired[0].key, phone.public_key());
}

#[test]
fn a_revoked_device_is_refused() {
    let temp = TempDir::new("revoked");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    let laptop = device(&temp, "laptop");
    pair(&link(&host, &listener, SystemTime::now()), "Phone", &phone).unwrap();
    pair(
        &link(&host, &listener, SystemTime::now()),
        "Laptop",
        &laptop,
    )
    .unwrap();
    let laptop_entry = host.devices().unwrap()[1].clone();

    assert!(host.revoke(&phone.public_key()).unwrap());
    assert_eq!(host.devices().unwrap(), vec![laptop_entry.clone()]);
    assert!(!host.revoke(&phone.public_key()).unwrap());

    let error = error_text(reconnect(&host, &listener, &phone));
    assert!(error.contains("not paired"), "{error}");
    reconnect(&host, &listener, &laptop).unwrap();
    assert_eq!(host.devices().unwrap(), vec![laptop_entry]);
}

#[test]
fn the_client_refuses_a_host_whose_key_is_not_pinned() {
    let temp = TempDir::new("pinned");
    let (host, listener) = start(&temp.join("host"));
    let impostor = device(&temp, "impostor");
    let phone = device(&temp, "phone");
    let mut code = link(&host, &listener, SystemTime::now());
    code.fingerprint = impostor.fingerprint();
    let error = error_text(pair(&code, "Phone", &phone));
    assert!(error.contains("pinned"), "{error}");
    assert!(host.devices().unwrap().is_empty());

    let error = error_text(connect(
        "127.0.0.1",
        listener.local_addr().port(),
        &impostor.fingerprint(),
        &phone,
    ));
    assert!(error.contains("pinned"), "{error}");
}

#[test]
fn an_oversized_first_message_is_refused() {
    let temp = TempDir::new("oversized");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    let code = link(&host, &listener, SystemTime::now());
    assert!(pair(&code, &"n".repeat(5000), &phone).is_err());
    assert!(host.devices().unwrap().is_empty());
    // The code was never spent.
    pair(&code, "Phone", &phone).unwrap();
    assert_eq!(host.devices().unwrap().len(), 1);
}

#[test]
fn a_pairing_link_never_shows_its_code() {
    let secret = "SeCrEtC0dE_-xyz";
    let fp = format!("SHA256:{}", "A".repeat(43));
    let code = format!("code={secret}");
    let good = format!("gentle-shell://pair?v=1&host=h&port=1&{code}&fp={fp}");
    let parsed = PairingLink::parse(&good).unwrap();
    assert_eq!(parsed.code, secret);
    let debug = format!("{parsed:?}");
    assert!(!debug.contains(secret), "{debug}");
    assert!(debug.contains(&fp), "{debug}");
    let malformed = [
        good.replace("port=1", "port=x"),
        good.replace(&code, &format!("code{secret}")),
        good.replace(&code, &format!("{secret}=1")),
        format!("{good}&{code}"),
        good.replace("v=1", &format!("v={secret}")),
        good.replace("host=h", &format!("host={secret}/")),
        good.replace(&code, &format!("{code}+")),
    ];
    for link in malformed {
        let error = format!("{:#}", PairingLink::parse(&link).expect_err("rejected"));
        assert!(!error.contains(secret), "{error}");
    }
}

#[test]
fn connections_over_an_address_bound_are_closed_at_once() {
    let temp = TempDir::new("bound");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    let idle: Vec<TcpStream> = (0..MAX_AUTHENTICATING_PER_ADDRESS)
        .map(|_| TcpStream::connect(listener.local_addr()).unwrap())
        .collect();
    let mut extra = TcpStream::connect(listener.local_addr()).unwrap();
    let closed = closed_within(&mut extra, Duration::from_secs(3));
    assert!(
        closed.is_some(),
        "the connection over the bound stayed open"
    );
    assert!(host.devices().unwrap().is_empty());

    // Their slots free as the host sees them close; then pairing works.
    drop(idle);
    let code = link(&host, &listener, SystemTime::now());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match pair(&code, "Phone", &phone) {
            Ok(_) => break,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => panic!("{error:#}"),
        }
    }
    assert_eq!(host.devices().unwrap().len(), 1);
}

#[test]
fn authentication_slots_bound_each_address_and_the_total() {
    let mut slots = Slots::default();
    let first = IpAddr::from([10, 0, 0, 1]);
    for _ in 0..MAX_AUTHENTICATING_PER_ADDRESS {
        assert!(slots.take(first));
    }
    assert!(!slots.take(first));
    // Other addresses take the rest, up to the total.
    let mut taken = MAX_AUTHENTICATING_PER_ADDRESS;
    let mut next = 2;
    while taken < MAX_AUTHENTICATING {
        let address = IpAddr::from([10, 0, 0, next]);
        for _ in 0..MAX_AUTHENTICATING_PER_ADDRESS.min(MAX_AUTHENTICATING - taken) {
            assert!(slots.take(address));
            taken += 1;
        }
        next += 1;
    }
    assert!(!slots.take(IpAddr::from([10, 0, 0, 200])));
    // A released slot is free again, for its address too.
    slots.release(first);
    assert!(slots.take(first));
    assert!(!slots.take(first));
}

#[test]
fn a_device_revoked_before_its_first_message_is_refused() {
    let temp = TempDir::new("revoked-late");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    pair(&link(&host, &listener, SystemTime::now()), "Phone", &phone).unwrap();
    listener.connections().recv_blocking().unwrap();

    // Authenticated by TLS as a paired device, then revoked before it speaks.
    let mut session = raw_session(&host, &listener, &phone);
    assert!(host.revoke(&phone.public_key()).unwrap());
    session
        .send(&json!({"type": "hello", "version": PROTOCOL_VERSION}))
        .unwrap();
    let reply = session.receive_line().unwrap();
    assert_eq!(reply["type"], "refused", "{reply}");
    assert!(reply["reason"].as_str().unwrap().contains("not paired"));
    assert!(host.devices().unwrap().is_empty());
}

#[test]
fn concurrent_pairings_with_one_code_add_exactly_one_device() {
    let temp = TempDir::new("concurrent");
    let (host, listener) = start(&temp.join("host"));
    let code = link(&host, &listener, SystemTime::now());
    let devices: Vec<Identity> = (0..8).map(|n| device(&temp, &format!("d{n}"))).collect();
    let paired: Vec<bool> = std::thread::scope(|scope| {
        let pairings: Vec<_> = devices
            .iter()
            .map(|identity| scope.spawn(|| pair(&code, "Device", identity).is_ok()))
            .collect();
        pairings.into_iter().map(|p| p.join().unwrap()).collect()
    });
    assert_eq!(paired.iter().filter(|ok| **ok).count(), 1, "{paired:?}");
    let listed = host.devices().unwrap();
    assert_eq!(listed.len(), 1);
    let winner = paired.iter().position(|ok| *ok).unwrap();
    assert_eq!(listed[0].key, devices[winner].public_key());
}

#[test]
fn malformed_first_lines_leave_the_device_list_unchanged() {
    let temp = TempDir::new("malformed");
    let (host, listener) = start(&temp.join("host"));
    let code = link(&host, &listener, SystemTime::now());
    let stranger = device(&temp, "stranger");
    for line in [&b"garbage\n"[..], b"[1]\n", b"\n", b"{\"type\":\"list\"}\n"] {
        let mut session = raw_session(&host, &listener, &stranger);
        session.send_bytes(line).unwrap();
        // Wait for the host's answer: a refusal, or the connection closing.
        let _ = session.receive_line();
        assert!(host.devices().unwrap().is_empty());
    }
    pair(&code, "Stranger", &stranger).unwrap();
    assert_eq!(host.devices().unwrap().len(), 1);
}

#[test]
fn a_silent_peer_is_dropped_at_the_deadline() {
    let temp = TempDir::new("silent");
    let deadline = Duration::from_secs(1);
    let limits = Limits {
        auth_deadline: deadline,
        ..LIMITS
    };
    let (host, listener) = start_with(&temp.join("host"), limits);
    let mut silent = TcpStream::connect(listener.local_addr()).unwrap();
    let closed = closed_within(&mut silent, deadline * 5).expect("never closed");
    assert!(
        (deadline * 9 / 10..=deadline * 2).contains(&closed),
        "closed after {closed:?}"
    );
    assert!(host.devices().unwrap().is_empty());
}

#[test]
fn a_peer_that_goes_silent_is_dropped() {
    let temp = TempDir::new("vanished");
    let limits = Limits {
        ping_interval: Duration::from_millis(100),
        silence_limit: Duration::from_millis(500),
        ..LIMITS
    };
    let (host, listener) = start_with(&temp.join("host"), limits);
    let phone = device(&temp, "phone");
    // From here on the peer neither reads nor writes, like a phone that
    // left the network without a FIN or a RST.
    let (session, served) = authenticated(&host, &listener, &phone);
    assert_eq!(
        closes_within(served.incoming(), Duration::from_secs(5)),
        Some(vec![]),
        "the host never noticed the silence"
    );
    // The host closed its socket: after its keepalives, the peer reads EOF.
    assert!(read_until_closed(session.socket(), Duration::from_secs(5)).is_some());
    assert!(served.send(&json!({"type": "late"})).is_err());
}

#[test]
fn a_peer_that_stops_reading_is_closed_when_the_queue_is_full() {
    let temp = TempDir::new("not-reading");
    let limits = Limits {
        max_queued: 1024 * 1024,
        ..LIMITS
    };
    let (host, listener) = start_with(&temp.join("host"), limits);
    let phone = device(&temp, "phone");
    let (_session, served) = authenticated(&host, &listener, &phone);
    let filler = json!({"type": "fill", "data": "x".repeat(64 * 1024)});
    // Never waits: each send either queues or fails at once.
    let refused = (0..1000).position(|_| served.send(&filler).is_err());
    assert!(refused.is_some(), "the queue kept growing");
    assert_eq!(
        closes_within(served.incoming(), Duration::from_secs(5)),
        Some(vec![])
    );
    assert!(served.send(&json!({"type": "late"})).is_err());
}

#[test]
fn messages_nobody_takes_hold_the_peer_back_without_loss() {
    let temp = TempDir::new("backlog");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    let client = pair(&link(&host, &listener, SystemTime::now()), "Phone", &phone).unwrap();
    let served = listener.connections().recv_blocking().unwrap();
    let total = INCOMING_MESSAGES * 4;
    for n in 0..total {
        client.send(&json!({"type": "n", "n": n})).unwrap();
    }
    let incoming = served.incoming();
    let deadline = Instant::now() + Duration::from_secs(5);
    while incoming.len() < INCOMING_MESSAGES && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(incoming.len(), INCOMING_MESSAGES);
    for n in 0..total {
        assert_eq!(incoming.recv_blocking().unwrap()["n"], n);
    }
}

#[test]
fn a_stalled_consumer_keeps_the_connection() {
    let temp = TempDir::new("stall");
    let (_host, _listener, client, served) = both_with(&temp, short_liveness());
    let total = INCOMING_MESSAGES + 6;
    for n in 0..total {
        client.send(&json!({"type": "n", "n": n})).unwrap();
    }
    // Nobody takes messages for more than three silence limits.
    std::thread::sleep(Duration::from_millis(2000));
    let incoming = served.incoming();
    for n in 0..total {
        assert_eq!(incoming.recv_blocking().unwrap()["n"], n);
    }
    std::thread::sleep(Duration::from_millis(300));
    client.send(&json!({"type": "up"})).unwrap();
    assert_eq!(
        first_within(served.incoming(), Duration::from_secs(3)),
        Some(json!({"type": "up"}))
    );
}

#[test]
fn a_peer_that_vanishes_while_the_consumer_is_stalled_is_dropped_once_it_reads() {
    let temp = TempDir::new("stall-vanished");
    let (host, listener) = start_with(&temp.join("host"), short_liveness());
    let phone = device(&temp, "phone");
    let (mut session, served) = authenticated(&host, &listener, &phone);
    let total = INCOMING_MESSAGES + 6;
    for n in 0..total {
        session.send(&json!({"type": "n", "n": n})).unwrap();
    }
    // From here the peer neither reads nor writes, and nobody takes
    // messages for more than three silence limits.
    std::thread::sleep(Duration::from_millis(2000));
    let received = closes_within(served.incoming(), Duration::from_secs(5))
        .expect("the silence was never noticed once the consumer read");
    assert_eq!(received.len(), total);
}

#[test]
fn an_idle_connection_stays_usable_in_both_directions() {
    let temp = TempDir::new("idle");
    let (_host, _listener, client, served) = both_with(&temp, short_liveness());
    std::thread::sleep(Duration::from_millis(2500));
    assert!(
        client.incoming().is_empty() && served.incoming().is_empty(),
        "a keepalive was delivered"
    );
    assert!(
        !client.incoming().is_closed() && !served.incoming().is_closed(),
        "closed while idle"
    );
    client.send(&json!({"type": "up"})).unwrap();
    served.send(&json!({"type": "down"})).unwrap();
    assert_eq!(
        first_within(served.incoming(), Duration::from_secs(3)),
        Some(json!({"type": "up"}))
    );
    assert_eq!(
        first_within(client.incoming(), Duration::from_secs(3)),
        Some(json!({"type": "down"}))
    );
}

#[test]
fn a_peer_that_writes_but_never_reads_is_closed() {
    let temp = TempDir::new("write-timeout");
    let (host, listener) = start_with(&temp.join("host"), short_liveness());
    let phone = device(&temp, "phone");
    let (mut session, served) = authenticated(&host, &listener, &phone);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopper = stop.clone();
    // The peer keeps talking, so only the blocked write can close it.
    let pinger = std::thread::spawn(move || {
        while !stopper.load(Ordering::SeqCst) && session.send_bytes(b"\n").is_ok() {
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let megabyte = json!({"type": "fill", "data": "x".repeat(1024 * 1024)});
    for _ in 0..16 {
        let _ = served.send(&megabyte);
    }
    let closed = closes_within(served.incoming(), Duration::from_secs(6));
    stop.store(true, Ordering::SeqCst);
    let _ = pinger.join();
    assert!(
        closed.is_some(),
        "a blocked writer never closed the connection"
    );
}

#[test]
fn dropping_a_connection_closes_its_socket_even_when_its_writer_is_blocked() {
    let temp = TempDir::new("drop-blocked");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    let (session, served) = authenticated(&host, &listener, &phone);
    // The peer reads nothing, so the writer blocks once the socket's
    // buffers are full; most of this stays queued in the connection.
    // 16 MiB is well past the kernel's buffers on loopback (about 1.4 MB
    // here, a few MB on Linux).
    let megabyte = json!({"type": "fill", "data": "x".repeat(1024 * 1024)});
    let queued = 16 * 1024 * 1024;
    for _ in 0..16 {
        served.send(&megabyte).unwrap();
    }
    drop(served);
    let received = read_until_closed(session.socket(), Duration::from_secs(10))
        .expect("the socket stayed open");
    assert!(
        received < queued,
        "the dropped connection still sent everything ({received} bytes)"
    );
}

#[test]
fn a_finished_connection_delivers_what_it_queued_before_it_closes() {
    let temp = TempDir::new("finish");
    let (_host, _listener, client, served) = both_with(&temp, LIMITS);
    // 16 MiB is well past the kernel's buffers on loopback, so most of it
    // is still queued in the connection when it finishes.
    let megabyte = json!({"type": "fill", "data": "x".repeat(1024 * 1024)});
    for _ in 0..16 {
        served.send(&megabyte).unwrap();
    }
    served.send(&json!({"type": "last"})).unwrap();
    served.finish();
    assert!(served.send(&json!({"type": "late"})).is_err());
    drop(served);
    let received = closes_within(client.incoming(), Duration::from_secs(20))
        .expect("the finished connection stayed open");
    assert_eq!(received.len(), 17);
    assert_eq!(received[16], json!({"type": "last"}));
}

#[test]
fn a_finished_connection_ends_within_the_silence_limit_even_if_the_peer_pings() {
    let temp = TempDir::new("finish-stalled");
    let (_host, _listener, _client, served) = both_with(&temp, short_liveness());
    let wire = served.wire();
    // The client takes none of these: its reader stops at
    // `INCOMING_MESSAGES` while its writer goes on pinging.
    for n in 0..(INCOMING_MESSAGES + 6) {
        served.send(&json!({"n": n})).unwrap();
    }
    served.finish();
    drop(served);
    let deadline = Instant::now() + Duration::from_secs(3);
    while wire.strong_count() > 0 {
        assert!(
            Instant::now() < deadline,
            "the finished connection outlived its silence limit"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn revoking_a_device_closes_its_live_connections_and_only_those() {
    let temp = TempDir::new("revoke-live");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    let laptop = device(&temp, "laptop");
    let phone_client = pair(&link(&host, &listener, SystemTime::now()), "Phone", &phone).unwrap();
    let phone_served = listener.connections().recv_blocking().unwrap();
    let laptop_client = pair(
        &link(&host, &listener, SystemTime::now()),
        "Laptop",
        &laptop,
    )
    .unwrap();
    let laptop_served = listener.connections().recv_blocking().unwrap();

    assert!(host.revoke(&phone.public_key()).unwrap());
    let within = Duration::from_secs(5);
    assert_eq!(closes_within(phone_served.incoming(), within), Some(vec![]));
    assert_eq!(closes_within(phone_client.incoming(), within), Some(vec![]));

    laptop_client.send(&json!({"type": "up"})).unwrap();
    laptop_served.send(&json!({"type": "down"})).unwrap();
    assert_eq!(
        first_within(laptop_served.incoming(), within),
        Some(json!({"type": "up"}))
    );
    assert_eq!(
        first_within(laptop_client.incoming(), within),
        Some(json!({"type": "down"}))
    );
}

#[test]
fn dropping_the_listener_frees_its_port_and_delivers_nothing_more() {
    let temp = TempDir::new("listener-drop");
    let (host, listener) = start(&temp.join("host"));
    let address = listener.local_addr();
    let phone = device(&temp, "phone");
    host.add_device("Phone", &phone.public_key(), SystemTime::now())
        .unwrap();
    // A device still authenticating when the listener goes.
    let mut session = raw_session(&host, &listener, &phone);
    let connections = listener.connections();
    drop(listener);
    let again = host.listen(address).unwrap();
    assert_eq!(again.local_addr(), address);

    session
        .send(&json!({"type": "hello", "version": PROTOCOL_VERSION}))
        .unwrap();
    let _ = session.receive_line();
    assert!(connections.recv_blocking().is_err());
}

/// A child started with fork (a `Command` with `pre_exec`, or one that sets
/// `PATH` for a bare program name) holds a copy of every descriptor until it
/// execs, the listener's included. Dropping the listener closes its port all
/// the same: a connection is refused, and the port can be listened on again.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn dropping_the_listener_frees_its_port_while_a_forked_child_waits_to_exec() {
    use std::io::Write as _;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt as _;

    let temp = TempDir::new("listener-fork");
    let (_host, listener) = start(&temp.join("host"));
    let address = listener.local_addr();
    // The child says it forked, then waits for the word to exec.
    let (forked, mut forked_seen) = UnixStream::pair().unwrap();
    let (mut go, go_seen) = UnixStream::pair().unwrap();
    let mut command = std::process::Command::new("/usr/bin/true");
    // SAFETY: between fork and exec the closure only writes and reads its
    // own sockets, which allocates nothing.
    unsafe {
        command.pre_exec(move || {
            (&forked).write_all(b"f")?;
            (&go_seen).read_exact(&mut [0])?;
            Ok(())
        });
    }
    let child = std::thread::spawn(move || command.status());
    forked_seen.read_exact(&mut [0]).unwrap();

    drop(listener);
    // Before the port is listened on again, which would accept it.
    let refused = TcpStream::connect_timeout(&address, Duration::from_secs(2));
    let free = TcpListener::bind(address);
    go.write_all(b"g").unwrap();
    assert!(child.join().unwrap().unwrap().success());
    assert_eq!(
        refused.map(|_| ()).map_err(|error| error.kind()),
        Err(ErrorKind::ConnectionRefused),
        "the old port still accepts"
    );
    free.expect("the port is still taken");
}

#[test]
fn revoking_during_admission_never_leaves_the_device_connected() {
    let temp = TempDir::new("revoke-race");
    let (host, listener) = start(&temp.join("host"));
    for i in 0..40u64 {
        let phone = device(&temp, &format!("p{i}"));
        host.add_device("Phone", &phone.public_key(), SystemTime::now())
            .unwrap();
        // Spread the revocation over the whole admission, 0 to 25 ms.
        let delay = Duration::from_micros(i * 625);
        let client = std::thread::scope(|scope| {
            let client = scope.spawn(|| reconnect(&host, &listener, &phone));
            std::thread::sleep(delay);
            assert!(host.revoke(&phone.public_key()).unwrap());
            client.join().unwrap()
        });
        std::thread::sleep(Duration::from_millis(100));
        while let Ok(served) = listener.connections().try_recv() {
            assert!(
                closes_within(served.incoming(), Duration::from_secs(3)).is_some(),
                "iteration {i}: host side open"
            );
        }
        if let Ok(client) = client {
            assert!(
                closes_within(client.incoming(), Duration::from_secs(3)).is_some(),
                "iteration {i}: client open"
            );
        }
    }
}

#[cfg(not(windows))]
#[test]
fn one_address_cannot_hold_every_authentication_slot() {
    let temp = TempDir::new("per-address");
    let host = Host::open(&temp.join("host")).unwrap();
    // Dual stack: IPv4 peers arrive as IPv4-mapped addresses.
    let listener = host.listen("[::]:0".parse().unwrap()).unwrap();
    confirm_every_device(&host, &listener);
    let port = listener.local_addr().port();
    let idle: Vec<TcpStream> = (0..MAX_AUTHENTICATING)
        .map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap())
        .collect();
    let phone = device(&temp, "phone");
    let code = host.pairing_link("::1", port, SystemTime::now()).unwrap();
    pair(&code, "Phone", &phone).unwrap();
    assert_eq!(host.devices().unwrap().len(), 1);
    drop(idle);
}

#[test]
fn the_client_tries_every_address_with_a_share_of_the_time() {
    let temp = TempDir::new("addresses");
    let (_host, listener) = start(&temp.join("host"));
    // TEST-NET-1 (RFC 5737): nothing answers there.
    let unanswered: SocketAddr = "192.0.2.1:9".parse().unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let socket = connect_any(&[unanswered, listener.local_addr()], deadline)
        .expect("the reachable address was never tried");
    assert_eq!(socket.peer_addr().unwrap(), listener.local_addr());
}

#[test]
fn a_line_over_the_limit_closes_the_connection() {
    let temp = TempDir::new("long-line");
    let limits = Limits {
        line_limit: 1024,
        ..LIMITS
    };
    let (host, listener) = start_with(&temp.join("host"), limits);
    let phone = device(&temp, "phone");
    let client = pair(&link(&host, &listener, SystemTime::now()), "Phone", &phone).unwrap();
    let served = listener.connections().recv_blocking().unwrap();
    // `{"type":"big","data":""}` is 24 bytes.
    let at_limit = json!({"type": "big", "data": "x".repeat(1000)});
    assert_eq!(serde_json::to_vec(&at_limit).unwrap().len(), 1024);
    let over = json!({"type": "big", "data": "x".repeat(1001)});
    client.send(&at_limit).unwrap();
    client.send(&over).unwrap();
    assert_eq!(
        closes_within(served.incoming(), Duration::from_secs(5)),
        Some(vec![at_limit])
    );
    assert_eq!(
        closes_within(client.incoming(), Duration::from_secs(5)),
        Some(vec![])
    );
}

#[test]
fn bytes_left_from_authentication_are_delivered_at_once() {
    let temp = TempDir::new("leftover");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    host.add_device("Phone", &phone.public_key(), SystemTime::now())
        .unwrap();
    let mut session = raw_session(&host, &listener, &phone);
    // `hello` and a message larger than one authentication read, at once.
    let early = json!({"type": "early", "data": "x".repeat(8 * 1024)});
    let mut bytes =
        serde_json::to_vec(&json!({"type": "hello", "version": PROTOCOL_VERSION})).unwrap();
    bytes.push(b'\n');
    bytes.extend(serde_json::to_vec(&early).unwrap());
    bytes.push(b'\n');
    session.send_bytes(&bytes).unwrap();
    assert_eq!(session.receive_line().unwrap()["type"], "hello");
    let served = listener.connections().recv_blocking().unwrap();
    assert_eq!(
        first_within(served.incoming(), Duration::from_secs(2)),
        Some(early)
    );
}

#[test]
fn a_hello_with_another_version_is_refused() {
    let temp = TempDir::new("host-version");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    host.add_device("Phone", &phone.public_key(), SystemTime::now())
        .unwrap();
    let listed = host.devices().unwrap();
    let mut session = raw_session(&host, &listener, &phone);
    session
        .send(&json!({"type": "hello", "version": PROTOCOL_VERSION + 1}))
        .unwrap();
    let reply = session.receive_line().unwrap();
    assert_eq!(reply["type"], "refused", "{reply}");
    assert!(
        reply["reason"]
            .as_str()
            .unwrap()
            .contains("protocol version")
    );
    assert_eq!(host.devices().unwrap(), listed);
}

#[test]
fn a_paired_device_whose_first_line_is_not_hello_is_refused() {
    let temp = TempDir::new("not-hello");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    host.add_device("Phone", &phone.public_key(), SystemTime::now())
        .unwrap();
    let listed = host.devices().unwrap();
    let mut session = raw_session(&host, &listener, &phone);
    session.send(&json!({"type": "list"})).unwrap();
    let reply = session.receive_line().unwrap();
    assert_eq!(reply["type"], "refused", "{reply}");
    assert!(reply["reason"].as_str().unwrap().contains("expected hello"));
    assert_eq!(host.devices().unwrap(), listed);
}

#[test]
fn the_client_refuses_a_host_with_another_version() {
    let temp = TempDir::new("client-version");
    let impostor = device(&temp, "host");
    let phone = device(&temp, "phone");
    let (port, host) = fake_host(impostor.certified_key().unwrap(), PROTOCOL_VERSION + 1);
    let error = error_text(connect("127.0.0.1", port, &impostor.fingerprint(), &phone));
    assert!(error.contains("protocol version"), "{error}");
    let _ = host.join().unwrap();
}

#[test]
fn a_paired_device_that_pairs_again_keeps_its_entry_and_the_code() {
    let temp = TempDir::new("pair-again");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    let laptop = device(&temp, "laptop");
    pair(&link(&host, &listener, SystemTime::now()), "Phone", &phone).unwrap();
    let listed = host.devices().unwrap();
    let code = link(&host, &listener, SystemTime::now());
    pair(&code, "Renamed", &phone).unwrap();
    assert_eq!(host.devices().unwrap(), listed);
    // The code was not spent on the device already paired.
    pair(&code, "Laptop", &laptop).unwrap();
    let listed = host.devices().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[1].name, "Laptop");
}

#[test]
fn a_line_that_is_not_a_json_object_closes_the_connection() {
    let temp = TempDir::new("not-object");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    let (mut session, served) = authenticated(&host, &listener, &phone);
    session.send_bytes(b"[1]\n").unwrap();
    assert_eq!(
        closes_within(served.incoming(), Duration::from_secs(5)),
        Some(vec![])
    );
}

#[test]
fn a_panic_in_admission_gives_its_slot_back() {
    let temp = TempDir::new("admit-panic");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    host.add_device("Phone", &phone.public_key(), SystemTime::now())
        .unwrap();
    let stranger = device(&temp, "stranger");
    let code = link(&host, &listener, SystemTime::now());
    // Every pairing now panics in its admission thread.
    host.poison_code();
    for _ in 0..=MAX_AUTHENTICATING {
        assert!(pair(&code, "Stranger", &stranger).is_err());
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while listener.authenticating() > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(listener.authenticating(), 0);
    reconnect(&host, &listener, &phone).unwrap();
}

#[test]
fn a_peer_that_does_not_hold_a_paired_key_is_not_admitted() {
    let temp = TempDir::new("stolen-key");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    let thief = device(&temp, "thief");
    host.add_device("Phone", &phone.public_key(), SystemTime::now())
        .unwrap();
    let listed = host.devices().unwrap();
    // The phone's public key, signed with another private key.
    let answer = session_with(&host, &listener, mismatched(&phone, &thief)).and_then(|mut s| {
        s.send(&json!({"type": "hello", "version": PROTOCOL_VERSION}))?;
        s.receive_line()
    });
    assert!(answer.is_err(), "admitted: {answer:?}");
    assert!(listener.connections().try_recv().is_err());
    assert_eq!(host.devices().unwrap(), listed);

    // Control: a coherent key gets past TLS, to a refusal.
    let mut session = raw_session(&host, &listener, &thief);
    session
        .send(&json!({"type": "hello", "version": PROTOCOL_VERSION}))
        .unwrap();
    assert_eq!(session.receive_line().unwrap()["type"], "refused");
    assert_eq!(host.devices().unwrap(), listed);
}

#[test]
fn the_client_refuses_a_host_that_does_not_hold_its_key() {
    let temp = TempDir::new("host-signer");
    let real = device(&temp, "host");
    let impostor = device(&temp, "impostor");
    let phone = device(&temp, "phone");
    let (port, host) = fake_host(mismatched(&real, &impostor), PROTOCOL_VERSION);
    assert!(connect("127.0.0.1", port, &real.fingerprint(), &phone).is_err());
    let _ = host.join().unwrap();

    // Control: the coherent key connects.
    let (port, host) = fake_host(real.certified_key().unwrap(), PROTOCOL_VERSION);
    connect("127.0.0.1", port, &real.fingerprint(), &phone).unwrap();
    let _ = host.join().unwrap();
}

#[test]
fn an_unknown_key_is_refused_for_every_malformed_pairing_request() {
    let temp = TempDir::new("pair-variants");
    let (host, listener) = start(&temp.join("host"));
    let stranger = device(&temp, "stranger");
    let refused = |line: Value| {
        let mut session = raw_session(&host, &listener, &stranger);
        session.send(&line).unwrap();
        let reply = session.receive_line().unwrap();
        assert_eq!(reply["type"], "refused", "{line} got {reply}");
        assert!(host.devices().unwrap().is_empty(), "{line} added a device");
    };
    // Before any code was issued.
    refused(json!({"type": "pair", "code": "AAAAAAAAAAAAAAAAAAAAAA", "name": "Phone"}));
    let link = link(&host, &listener, SystemTime::now());
    let code = link.code.as_str();
    for line in [
        json!({"type": "pair", "name": "Phone"}),
        json!({"type": "pair", "code": null, "name": "Phone"}),
        json!({"type": "pair", "code": "", "name": "Phone"}),
        json!({"type": "pair", "code": &code[..code.len() - 1], "name": "Phone"}),
        json!({"type": "pair", "code": format!("{code}A"), "name": "Phone"}),
        json!({"type": "pair", "code": [code], "name": "Phone"}),
        json!({"type": "PAIR", "code": code, "name": "Phone"}),
        json!({"type": ["pair"], "code": code, "name": "Phone"}),
        json!({"type": "pair", "code": code, "name": ""}),
        json!({"type": "pair", "code": code, "name": "   "}),
        json!({"type": "pair", "code": code, "name": 7}),
        json!({"type": "pair", "code": code}),
        json!({"type": "hello", "version": PROTOCOL_VERSION}),
    ] {
        refused(line);
    }
    // The code still works, exactly once.
    pair(&link, "Phone", &stranger).unwrap();
    let other = device(&temp, "other");
    assert!(pair(&link, "Other", &other).is_err());
    assert_eq!(host.devices().unwrap().len(), 1);
}

#[test]
fn the_first_line_is_bounded_before_authentication() {
    let temp = TempDir::new("auth-line");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    let link = link(&host, &listener, SystemTime::now());
    // A pairing request exactly `length` bytes long, newline excluded.
    let request = |length: usize| {
        let bare = serde_json::to_vec(&json!({"type": "pair", "code": link.code, "name": ""}));
        let name = "n".repeat(length - bare.unwrap().len());
        let mut line =
            serde_json::to_vec(&json!({"type": "pair", "code": link.code, "name": name})).unwrap();
        assert_eq!(line.len(), length);
        line.push(b'\n');
        line
    };
    let mut session = raw_session(&host, &listener, &phone);
    session.send_bytes(&request(4097)).unwrap();
    assert!(session.receive_line().is_err());
    assert!(host.devices().unwrap().is_empty());

    let mut session = raw_session(&host, &listener, &phone);
    session.send_bytes(&request(4096)).unwrap();
    assert_eq!(session.receive_line().unwrap()["type"], "confirming");
    assert_eq!(session.receive_line().unwrap()["type"], "paired");
    assert_eq!(host.devices().unwrap().len(), 1);
}

#[test]
fn authentication_slots_are_counted_right_after_a_burst() {
    // The verifier's version filled the 32 global slots from one address;
    // one address now holds at most MAX_AUTHENTICATING_PER_ADDRESS of them,
    // so this fills those instead.
    let temp = TempDir::new("slot-burst");
    let (host, listener) = start(&temp.join("host"));
    let phone = device(&temp, "phone");
    host.add_device("Phone", &phone.public_key(), SystemTime::now())
        .unwrap();
    // Authenticated connections hold no slot.
    let authenticated: Vec<Connection> = (0..40)
        .map(|_| reconnect(&host, &listener, &phone).unwrap())
        .collect();
    let mut idle: Vec<TcpStream> = (0..MAX_AUTHENTICATING_PER_ADDRESS - 1)
        .map(|_| TcpStream::connect(listener.local_addr()).unwrap())
        .collect();
    // The last slot still authenticates a device.
    reconnect(&host, &listener, &phone).unwrap();
    // Held by one more idle connection, the next is closed at once.
    idle.push(TcpStream::connect(listener.local_addr()).unwrap());
    let mut extra = TcpStream::connect(listener.local_addr()).unwrap();
    assert!(closed_within(&mut extra, Duration::from_secs(3)).is_some());
    assert_eq!(listener.authenticating(), MAX_AUTHENTICATING_PER_ADDRESS);

    drop(idle);
    drop(authenticated);
    let deadline = Instant::now() + Duration::from_secs(5);
    while listener.authenticating() > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    reconnect(&host, &listener, &phone).unwrap();
}

mod remote_session {
    use super::*;
    use crate::Incoming;
    use std::task::{Context, Poll, Waker};

    fn next(peer: &Connection) -> Value {
        first_within(peer.incoming(), Duration::from_secs(2)).expect("missing device message")
    }

    fn snapshot(tab: &RemoteSession) {
        tab.deliver(&relay::snapshot(
            tab.session(),
            json!([]),
            json!({}),
            vec![],
        ));
    }

    fn poll<F: Future>(future: std::pin::Pin<&mut F>) -> Poll<F::Output> {
        future.poll(&mut Context::from_waker(Waker::noop()))
    }

    // Both ways to move a live tab to a new attachment, without lost() intervening.
    fn changes_attachment(replace: bool) {
        let temp = TempDir::new("session-change");
        let (host, listener, client, served) = both_with(&temp, LIMITS);
        let (tab, _rx) = RemoteSession::new("s");
        tab.attach(Arc::new(client));
        assert_eq!(next(&served), relay::paged_attach("s"));
        snapshot(&tab);
        let mut old = std::pin::pin!(tab.request(json!({"type":"get_state"})));
        let old_id = next(&served)["id"].as_str().unwrap().to_string();
        assert!(poll(old.as_mut()).is_pending());
        let peer = if replace {
            let new = reconnect(&host, &listener, &device(&temp, "phone")).unwrap();
            tab.attach(Arc::new(new));
            listener.connections().recv_blocking().unwrap()
        } else {
            tab.deliver(&relay::detached("s", "the session's agent stopped"));
            served
        };
        assert_eq!(next(&peer), relay::paged_attach("s"));
        assert!(matches!(poll(old.as_mut()), Poll::Ready(Err(_))));
        snapshot(&tab);
        let mut fresh = std::pin::pin!(tab.request(json!({"type":"get_state"})));
        let id = next(&peer)["id"].as_str().unwrap().to_string();
        let reply = |id: &str| relay::response("s", id, json!({"success":true}));
        tab.deliver(&reply(&old_id));
        assert!(poll(fresh.as_mut()).is_pending());
        tab.deliver(&reply(&id));
        assert!(matches!(poll(fresh.as_mut()), Poll::Ready(Ok(_))));
    }

    #[test]
    fn host_detach_releases_waiters() {
        changes_attachment(false);
    }

    #[test]
    fn replacing_connection_releases_waiters() {
        changes_attachment(true);
    }

    #[test]
    fn a_detach_before_the_new_snapshot_does_not_end_the_tab() {
        let temp = TempDir::new("session-reattach");
        let (_host, _listener, client, served) = both_with(&temp, LIMITS);
        let (tab, rx) = RemoteSession::new("s");
        let client = Arc::new(client);
        tab.attach(client.clone());
        assert_eq!(next(&served), relay::paged_attach("s"));
        // A previous tab's detach acknowledgement isn't a host-side loss.
        tab.deliver(&relay::detached("s", "the device detached"));
        snapshot(&tab);
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == SNAPSHOT));
        let stopped = relay::detached("s", "the session's agent stopped");
        tab.deliver(&stopped);
        assert_eq!(next(&served), relay::paged_attach("s"));
        tab.deliver(&stopped);
        tab.deliver(&relay::detached("s", "the host stopped"));
        assert!(tab.following());
        snapshot(&tab);
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == RECONNECTING));
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == SNAPSHOT));
        client.send(&json!({"type":"list"})).unwrap();
        assert_eq!(next(&served), json!({"type":"list"}));
        // A stopping host can close the same socket before we read its detach.
        client.finish();
        tab.deliver(&relay::detached("s", "the host stopped"));
        assert!(
            tab.following(),
            "the next machine connection must reattach this tab"
        );
    }

    #[test]
    fn switching_to_a_closed_connection_ends_the_tab_with_the_send_error() {
        let temp = TempDir::new("session-switch-failed");
        let (host, listener, client, served) = both_with(&temp, LIMITS);
        let (tab, rx) = RemoteSession::new("s");
        tab.attach(Arc::new(client));
        assert_eq!(next(&served), relay::paged_attach("s"));
        snapshot(&tab);
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == SNAPSHOT));
        let replacement = reconnect(&host, &listener, &device(&temp, "phone")).unwrap();
        replacement.finish();
        tab.attach(Arc::new(replacement));
        assert!(!tab.following());
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == RECONNECTING));
        let Ok(Incoming::Stderr(reason)) = rx.try_recv() else {
            panic!("missing replacement error");
        };
        assert!(matches!(
            reason.as_str(),
            "Could not reattach this session: the connection is closing."
                | "Could not reattach this session: the connection is closed."
        ));
        assert!(matches!(rx.try_recv(), Ok(Incoming::Exited(None))));
    }

    #[test]
    fn a_burst_well_past_one_ui_update_reaches_the_tab_in_full_and_in_order() {
        let temp = TempDir::new("session-burst");
        let (_host, _listener, client, served) = both_with(&temp, LIMITS);
        let (tab, rx) = RemoteSession::new("s");
        tab.attach(Arc::new(client));
        assert_eq!(next(&served), relay::paged_attach("s"));
        snapshot(&tab);
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == SNAPSHOT));
        // Far more than the old 64-item queue and a 128-item UI update.
        let burst = 2000;
        for n in 0..burst {
            tab.deliver(&relay::event(
                "s",
                json!({"type":"tool_execution_update", "n":n}),
            ));
        }
        for n in 0..burst {
            assert!(
                matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["n"] == n),
                "{n}"
            );
        }
        assert!(rx.try_recv().is_err());
        assert!(tab.following());
        // Nothing went to the host: no detach, no reattach.
        assert!(first_within(served.incoming(), Duration::from_millis(200)).is_none());
    }

    #[test]
    fn a_lagging_tab_reattaches_for_a_fresh_snapshot_without_holding_up_its_peer() {
        let temp = TempDir::new("session-lag");
        let (_host, _listener, client, served) = both_with(&temp, LIMITS);
        let client = Arc::new(client);
        let (slow, backlog) = RemoteSession::new("slow");
        let (live, rx) = RemoteSession::new("live");
        for tab in [&slow, &live] {
            tab.attach(client.clone());
            assert_eq!(next(&served), relay::paged_attach(tab.session()));
            snapshot(tab);
        }
        assert!(backlog.try_recv().is_ok());
        assert!(rx.try_recv().is_ok());
        let capacity = backlog.capacity().expect("unbounded tab backlog");
        let mut waiting = std::pin::pin!(slow.request(json!({"type":"get_state"})));
        let _ = next(&served);
        for n in 0..=capacity {
            let record = json!({"type":"message_update", "n":n});
            slow.deliver(&relay::event("slow", record.clone()));
            live.deliver(&relay::event("live", record.clone()));
            assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v == record));
        }
        // The stale backlog goes, without an exit or a diagnostic, and the
        // tab reattaches for the current transcript.
        assert_eq!(next(&served), relay::detach("slow"));
        assert_eq!(next(&served), relay::paged_attach("slow"));
        assert!(slow.following());
        assert!(matches!(poll(waiting.as_mut()), Poll::Ready(Err(_))));
        assert!(backlog.try_recv().is_err());
        // One resync at a time: until its snapshot comes, nothing is queued
        // and no other resync starts, however much the session sends.
        for n in 0..2 * capacity {
            slow.deliver(&relay::event(
                "slow",
                json!({"type":"message_update", "n":n}),
            ));
        }
        assert!(backlog.try_recv().is_err());
        // The host answers the resync's detach before its attach's snapshot;
        // that `detached` is not another reason to attach.
        slow.deliver(&relay::detached("slow", "the device detached"));
        snapshot(&slow);
        let record = json!({"type":"message_update", "n":"after"});
        slow.deliver(&relay::event("slow", record.clone()));
        assert!(matches!(backlog.try_recv(), Ok(Incoming::Event(v)) if v["type"] == SNAPSHOT));
        assert!(matches!(backlog.try_recv(), Ok(Incoming::Event(v)) if v == record));
        assert!(backlog.try_recv().is_err());
        assert!(slow.following());
        assert!(live.following());
        // Exactly one detach and one attach went out for the resync.
        assert!(first_within(served.incoming(), Duration::from_millis(200)).is_none());
    }

    #[test]
    fn an_oversized_record_keeps_the_tab_following_and_brings_it_up_to_date() {
        let temp = TempDir::new("session-oversized");
        let (_host, _listener, client, served) = both_with(&temp, LIMITS);
        let (tab, rx) = RemoteSession::new("s");
        tab.attach(Arc::new(client));
        assert_eq!(next(&served), relay::paged_attach("s"));
        snapshot(&tab);
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == SNAPSHOT));
        let queued = json!({"type":"message_update", "n":"queued"});
        tab.deliver(&relay::event("s", queued));
        // What the host sends in place of a record over the line limit.
        let dropped = json!({"type":"error","session":"s",
            "message":relay::RECORD_TOO_LARGE});
        // One huge tool result is several records in a row; the ones after
        // the first still come before the fresh snapshot.
        for _ in 0..3 {
            tab.deliver(&dropped);
        }
        assert!(tab.following());
        // One resync: the queue goes, and no stop reaches the tab.
        assert_eq!(next(&served), relay::detach("s"));
        assert_eq!(next(&served), relay::paged_attach("s"));
        assert!(rx.try_recv().is_err());
        snapshot(&tab);
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == SNAPSHOT));
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == RECORD_DROPPED));
        let after = json!({"type":"message_update", "n":"after"});
        tab.deliver(&relay::event("s", after.clone()));
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v == after));
        assert!(rx.try_recv().is_err());
        // Prompts still go out and come back.
        let mut prompt = std::pin::pin!(tab.request(json!({"type":"prompt","message":"hi"})));
        let id = next(&served)["id"].as_str().unwrap().to_string();
        tab.deliver(&relay::response("s", &id, json!({"success":true})));
        assert!(matches!(poll(prompt.as_mut()), Poll::Ready(Ok(_))));
        // A later oversized record warns once more, after its own snapshot.
        tab.deliver(&dropped);
        assert_eq!(next(&served), relay::detach("s"));
        assert_eq!(next(&served), relay::paged_attach("s"));
        snapshot(&tab);
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == SNAPSHOT));
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == RECORD_DROPPED));
        assert!(rx.try_recv().is_err());
        assert!(tab.following());
        assert!(first_within(served.incoming(), Duration::from_millis(200)).is_none());
    }

    #[test]
    fn an_oversized_replacement_snapshot_ends_the_tab_with_its_reason() {
        let temp = TempDir::new("session-oversized-resync");
        let (_host, _listener, client, served) = both_with(&temp, LIMITS);
        let (tab, rx) = RemoteSession::new("s");
        tab.attach(Arc::new(client));
        assert_eq!(next(&served), relay::paged_attach("s"));
        snapshot(&tab);
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == SNAPSHOT));
        let dropped = json!({"type":"error","session":"s","message":relay::RECORD_TOO_LARGE});
        tab.deliver(&dropped);
        assert_eq!(next(&served), relay::detach("s"));
        assert_eq!(next(&served), relay::paged_attach("s"));
        // Still the ended attachment's: it comes before the detach's answer.
        tab.deliver(&dropped);
        assert!(tab.following());
        tab.deliver(&relay::detached("s", "the client detached"));
        // After it, the same error is the replacement snapshot's.
        tab.deliver(&dropped);
        assert!(!tab.following());
        assert!(matches!(rx.try_recv(),
            Ok(Incoming::Stderr(why)) if why == "The other machine refused this session: session record exceeds the relay line limit."));
        assert!(matches!(rx.try_recv(), Ok(Incoming::Exited(None))));
    }

    #[test]
    fn a_backlog_resync_after_a_drop_still_delivers_the_warning() {
        let temp = TempDir::new("session-oversized-backlog");
        let (_host, _listener, client, served) = both_with(&temp, LIMITS);
        let (tab, rx) = RemoteSession::new("s");
        tab.attach(Arc::new(client));
        assert_eq!(next(&served), relay::paged_attach("s"));
        snapshot(&tab);
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == SNAPSHOT));
        tab.deliver(&json!({"type":"error","session":"s","message":relay::RECORD_TOO_LARGE}));
        assert_eq!(next(&served), relay::detach("s"));
        assert_eq!(next(&served), relay::paged_attach("s"));
        tab.deliver(&relay::detached("s", "the client detached"));
        snapshot(&tab);
        // The tab reads neither the snapshot nor the warning before it falls
        // a backlog behind: the resync drops both.
        let room = rx.capacity().expect("unbounded tab backlog") - 2;
        for n in 0..room {
            tab.deliver(&relay::event("s", json!({"type":"message_update", "n":n})));
        }
        assert_eq!(next(&served), relay::detach("s"));
        assert_eq!(next(&served), relay::paged_attach("s"));
        assert!(rx.try_recv().is_err());
        // A huge record the ended attachment sent meanwhile stops nothing.
        tab.deliver(&json!({"type":"error","session":"s","message":relay::RECORD_TOO_LARGE}));
        assert!(tab.following());
        tab.deliver(&relay::detached("s", "the client detached"));
        snapshot(&tab);
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == SNAPSHOT));
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == RECORD_DROPPED));
        assert!(rx.try_recv().is_err());
        assert!(tab.following());
    }

    #[test]
    fn a_refused_attach_still_ends_the_tab() {
        let temp = TempDir::new("session-refused");
        let (_host, _listener, client, served) = both_with(&temp, LIMITS);
        let (tab, rx) = RemoteSession::new("s");
        tab.attach(Arc::new(client));
        assert_eq!(next(&served), relay::paged_attach("s"));
        tab.deliver(&relay::error(
            &relay::attach("s"),
            "that session hibernated",
        ));
        assert!(!tab.following());
        assert!(matches!(rx.try_recv(),
            Ok(Incoming::Stderr(why)) if why == "The other machine refused this session: that session hibernated."));
        assert!(matches!(rx.try_recv(), Ok(Incoming::Exited(None))));
    }

    #[test]
    fn a_full_tab_nobody_reads_any_more_stops_following_instead_of_resyncing() {
        let temp = TempDir::new("session-full-closed");
        let (_host, _listener, client, served) = both_with(&temp, LIMITS);
        // The machine keeps its connection.
        let client = Arc::new(client);
        let (tab, rx) = RemoteSession::new("s");
        tab.attach(client.clone());
        assert_eq!(next(&served), relay::paged_attach("s"));
        snapshot(&tab);
        let room = rx.capacity().expect("unbounded tab backlog") - 2;
        for n in 0..room - 1 {
            tab.deliver(&relay::event("s", json!({"type":"message_update", "n":n})));
        }
        assert_eq!(rx.len(), room);
        // The tab closes with its queue full.
        drop(rx);
        tab.deliver(&relay::event("s", json!({"type":"message_update"})));
        assert_eq!(next(&served), relay::detach("s"));
        assert!(!tab.following());
        // The host's answers start nothing: no attach, ever.
        tab.deliver(&relay::detached("s", "the device detached"));
        snapshot(&tab);
        tab.deliver(&relay::event("s", json!({"type":"message_update"})));
        assert!(first_within(served.incoming(), Duration::from_millis(200)).is_none());
    }

    #[test]
    fn a_full_tab_that_cannot_reattach_reconnects_instead_of_skipping_records() {
        let temp = TempDir::new("session-full-unsent");
        let (host, listener, client, served) = both_with(&temp, LIMITS);
        let client = Arc::new(client);
        let (tab, rx) = RemoteSession::new("s");
        tab.attach(client.clone());
        assert_eq!(next(&served), relay::paged_attach("s"));
        snapshot(&tab);
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == SNAPSHOT));
        let room = rx.capacity().expect("unbounded tab backlog") - 2;
        for n in 0..room {
            tab.deliver(&relay::event("s", json!({"type":"message_update", "n":n})));
        }
        // The connection is going: the resync's detach and attach can't go out.
        client.finish();
        tab.deliver(&relay::event(
            "s",
            json!({"type":"message_update", "n":"late"}),
        ));
        // The stale backlog goes and the tab waits for its machine, as on a
        // lost connection: no record after the gap, no stop.
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == RECONNECTING));
        assert!(rx.try_recv().is_err());
        assert!(tab.following());
        tab.deliver(&relay::event("s", json!({"type":"message_update"})));
        assert!(rx.try_recv().is_err());
        // The machine's next connection attaches it for a fresh snapshot.
        let again = reconnect(&host, &listener, &device(&temp, "phone")).unwrap();
        tab.attach(Arc::new(again));
        let peer = listener.connections().recv_blocking().unwrap();
        assert_eq!(next(&peer), relay::paged_attach("s"));
        snapshot(&tab);
        assert!(matches!(rx.try_recv(), Ok(Incoming::Event(v)) if v["type"] == SNAPSHOT));
        assert!(rx.try_recv().is_err());
    }
}

/// How long after `start` the wire stays alive, up to `cap`.
fn gone_after(
    wire: &std::sync::Weak<super::connection::Wire>,
    start: Instant,
    cap: Duration,
) -> Duration {
    while wire.strong_count() > 0 && start.elapsed() < cap {
        std::thread::sleep(Duration::from_millis(5));
    }
    start.elapsed()
}

#[test]
fn finish_ends_a_connection_whose_peer_keeps_sending_and_never_reads() {
    let temp = TempDir::new("finish-chatty");
    let (_host, _listener, client, served) = both_with(&temp, short_liveness());
    let client = Arc::new(client);
    let talker = {
        let client = client.clone();
        std::thread::spawn(move || {
            let mut n = 0u64;
            while client.send(&json!({"chat": n})).is_ok() && n < 2000 {
                n += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    };
    for n in 0..(INCOMING_MESSAGES + 6) {
        served.send(&json!({"n": n})).unwrap();
    }
    std::thread::sleep(Duration::from_millis(300));
    let wire = served.wire();
    let start = Instant::now();
    served.finish();
    drop(served);
    let took = gone_after(&wire, start, Duration::from_secs(5));
    assert!(took < Duration::from_millis(600 + 400), "{took:?}");
    drop(client);
    let _ = talker.join();
}

#[test]
fn finish_ends_a_connection_with_a_slow_reader() {
    let temp = TempDir::new("finish-slow");
    let (_host, _listener, client, served) = both_with(&temp, short_liveness());
    let big = json!({"pad": "y".repeat(64 * 1024)});
    let incoming = client.incoming();
    let reader = std::thread::spawn(move || {
        while incoming.recv_blocking().is_ok() {
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    for _ in 0..300 {
        served.send(&big).unwrap();
    }
    let wire = served.wire();
    let start = Instant::now();
    served.finish();
    drop(served);
    let took = gone_after(&wire, start, Duration::from_secs(10));
    assert!(took < Duration::from_millis(600 + 400), "{took:?}");
    drop(client);
    reader.join().unwrap();
}

#[test]
fn a_reading_peer_that_keeps_talking_gets_every_message_before_finish_closes() {
    for _ in 0..5 {
        let temp = TempDir::new("finish-reading");
        let (_host, _listener, client, served) = both_with(&temp, short_liveness());
        let client = Arc::new(client);
        let talker = {
            let client = client.clone();
            std::thread::spawn(move || {
                let mut n = 0u64;
                while client.send(&json!({"chat": n})).is_ok() && n < 2000 {
                    n += 1;
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
        };
        for n in 0..200 {
            served
                .send(&json!({"n": n, "pad": "z".repeat(4096)}))
                .unwrap();
        }
        served.send(&json!({"type": "last"})).unwrap();
        let wire = served.wire();
        let start = Instant::now();
        served.finish();
        drop(served);
        let received = closes_within(client.incoming(), Duration::from_secs(5))
            .expect("the client never saw the close");
        let took = gone_after(&wire, start, Duration::from_secs(5));
        assert_eq!(received.len(), 201);
        assert_eq!(received[200], json!({"type": "last"}));
        assert!(took < Duration::from_millis(600 + 400), "{took:?}");
        drop(client);
        let _ = talker.join();
    }
}
