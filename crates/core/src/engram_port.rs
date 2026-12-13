//! Which loopback port a WSL distro's Engram uses. WSL2 shares loopback
//! with Windows and with every other distro, so a distro's agent asking
//! `127.0.0.1:7437` can reach another installation's Engram; gentle-engram
//! then refuses it (its `/health` names another `instance_id`) and memory
//! stays off in that distro. Pure side: the probes run in the distro, how
//! their output reads, what to do about what they saw, and the ports the app
//! keeps per distro in its `settings.json` ([`KEY`]).
//!
//! The app never stops the other Engram and never points the distro at it:
//! when it chooses the port (nothing in the distro names one) it moves this
//! distro's Engram to a free port; when the distro names one (`ENGRAM_URL`,
//! `ENGRAM_PORT`) it only offers a free one.

use serde_json::{Map, Value, json};

/// Engram's own default port.
pub const DEFAULT_PORT: u16 = 7437;

/// The app's `settings.json` key: the port each WSL distro's Engram uses,
/// by distro name, when it isn't [`DEFAULT_PORT`].
pub const KEY: &str = "wslEngramPorts";

/// Where a free port is looked for, past the default, so it reads as
/// Engram's.
pub const CANDIDATES: std::ops::RangeInclusive<u16> = 7438..=7537;

/// What gentle-engram will read in the distro, as its agent starts there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    /// `ENGRAM_URL`, when set and not blank.
    pub url: Option<String>,
    /// `ENGRAM_PORT`, when set and not blank.
    pub port: Option<String>,
    /// This installation's ID (`engram instance-id`, 32 hex digits); `None`
    /// without a working Engram there.
    pub instance_id: Option<String>,
}

/// Prints what [`parse_environment`] reads: the two variables
/// gentle-engram starts from and the installation ID its `instance-id`
/// gives (with `ENGRAM_BIN` and `ENGRAM_DATA_DIR` as it would use them).
pub const ENVIRONMENT_PROBE: &str = r#"printf 'url=%s\nport=%s\n' "${ENGRAM_URL-}" "${ENGRAM_PORT-}"; i="$("${ENGRAM_BIN:-engram}" instance-id 2>/dev/null)"; printf 'id=%s\n' "$i""#;

/// The output of [`ENVIRONMENT_PROBE`].
pub fn parse_environment(out: &str) -> Environment {
    let mut found = Environment::default();
    for line in out.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let set = (!value.is_empty()).then(|| value.to_string());
        match key {
            "url" => found.url = set,
            "port" => found.port = set,
            "id" => {
                found.instance_id =
                    set.filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
            }
            _ => {}
        }
    }
    found
}

/// What answers on a loopback port, seen from the distro.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    /// Nothing listens there.
    Refused,
    /// An Engram still starting (503 `starting`).
    Starting,
    /// An Engram, with the installation ID its `/health` gives.
    Engram { instance_id: Option<String> },
    /// Something else holds the port: Engram can't listen there.
    Other,
    /// No answer to go by (a timeout, no `bash` to ask with, a refusal to
    /// tell without a token).
    Unknown,
}

/// Asks `/health` on each loopback port passed after the script (`sh -c
/// HEALTH_PROBE sh <port>…`), through bash's `/dev/tcp` (no `curl` needed),
/// within 5 s each (a refusal can take 2 s, or never come, where loopback
/// goes through Windows, WSL's mirrored networking). Each port prints
/// `@@health <port> refused`, `@@health <port> none`, or `@@health <port>`,
/// the answer and `@@end`.
pub const HEALTH_PROBE: &str = r#"for p in "$@"; do r="$(timeout 5 bash -c 'exec 3<>"/dev/tcp/127.0.0.1/$1"; printf "GET /health HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n" >&3; cat <&3' sh "$p" 2>/dev/null)"; s=$?; if [ -n "$r" ]; then printf '@@health %s\n%s\n@@end\n' "$p" "$r"; elif [ "$s" = 1 ]; then printf '@@health %s refused\n' "$p"; else printf '@@health %s none\n' "$p"; fi; done"#;

/// The output of [`HEALTH_PROBE`]: what each port it asked answered.
pub fn parse_health(out: &str) -> Vec<(u16, Health)> {
    let mut found = Vec::new();
    let mut lines = out.lines();
    while let Some(line) = lines.next() {
        let Some(rest) = line.strip_prefix("@@health ") else {
            continue;
        };
        let mut words = rest.split_whitespace();
        let Some(port) = words.next().and_then(|port| port.parse().ok()) else {
            continue;
        };
        let health = match words.next() {
            Some("refused") => Health::Refused,
            Some(_) => Health::Unknown,
            None => {
                let answer: Vec<&str> = lines.by_ref().take_while(|l| *l != "@@end").collect();
                read_answer(&answer.join("\n"))
            }
        };
        found.push((port, health));
    }
    found
}

/// An HTTP answer to `GET /health`.
fn read_answer(answer: &str) -> Health {
    let answer = answer.replace('\r', "");
    let (head, body) = answer.split_once("\n\n").unwrap_or((&answer, ""));
    let Some(code) = head
        .lines()
        .next()
        .and_then(|status| status.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
    else {
        return Health::Other;
    };
    let json: Option<Value> = serde_json::from_str(body.trim()).ok();
    let engram = json
        .as_ref()
        .is_some_and(|json| json.get("service").and_then(Value::as_str) == Some("engram"));
    match code {
        401 | 403 => Health::Unknown,
        200 if engram => Health::Engram {
            instance_id: json
                .as_ref()
                .and_then(|json| json.get("instance_id"))
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_string),
        },
        503 if engram => Health::Starting,
        _ => Health::Other,
    }
}

/// Prints the first port passed after the script (`sh -c FREE_PROBE sh
/// <port>…`) that no socket in the distro listens on, read from
/// `/proc/net/tcp` and `tcp6` (state `0A`), which list every distro's: WSL2
/// runs them in one network namespace. It doesn't connect: under WSL's
/// mirrored networking a connection to a closed loopback port hangs instead
/// of being refused. Windows' own listeners don't show there; the app checks
/// those itself.
pub const FREE_PROBE: &str = r#"l=' '; for f in /proc/net/tcp /proc/net/tcp6; do [ -r "$f" ] || continue; while read -r _ a _ s _; do [ "$s" = 0A ] && l="$l$((0x${a##*:})) "; done < "$f"; done; for p in "$@"; do case "$l" in *" $p "*) ;; *) echo "$p"; exit 0;; esac; done"#;

/// The output of [`FREE_PROBE`].
pub fn parse_free(out: &str) -> Option<u16> {
    out.lines().next()?.trim().parse().ok()
}

/// Who chose a port the app keeps for a distro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// The app, because another Engram held the port: given up for
    /// whatever the distro itself names.
    App,
    /// The person (an offer taken, Configuration's Change): it wins over
    /// what the distro names.
    You,
}

/// A port the app keeps for a distro's Engram.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Saved {
    pub port: u16,
    pub by: By,
}

/// `distro`'s port in [`KEY`]'s value; distro names compare as WSL does,
/// ignoring case.
pub fn saved(ports: Option<&Value>, distro: &str) -> Option<Saved> {
    let (_, entry) = ports?
        .as_object()?
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(distro))?;
    let port = u16::try_from(entry.get("port")?.as_u64()?).ok()?;
    let by = match entry.get("by")?.as_str()? {
        "app" => By::App,
        "you" => By::You,
        _ => return None,
    };
    (port != 0).then_some(Saved { port, by })
}

/// [`KEY`]'s value with `distro`'s port set to `port` (removed when
/// `None`), keeping the other distros'.
pub fn with_saved(ports: Option<&Value>, distro: &str, port: Option<Saved>) -> Value {
    let mut map: Map<String, Value> = ports
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    map.retain(|name, _| !name.eq_ignore_ascii_case(distro));
    if let Some(Saved { port, by }) = port {
        let by = match by {
            By::App => "app",
            By::You => "you",
        };
        map.insert(distro.to_string(), json!({ "port": port, "by": by }));
    }
    Value::Object(map)
}

/// Where the port the distro's Engram will use comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Nothing names one: Engram's default, or one the app chose.
    Managed,
    /// The distro's `ENGRAM_URL`, on loopback.
    Url,
    /// The distro's `ENGRAM_PORT`.
    Port,
    /// A port the person chose in the app.
    Chosen,
    /// A bundled Gentle Shell, which picks Engram's endpoint itself (and
    /// turns memory off when `ENGRAM_PORT` is set).
    Bundled,
}

/// What to do before an agent starts in the distro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Start it as the distro is set up.
    Keep,
    /// Start it with `ENGRAM_PORT=port` (and no `ENGRAM_URL`).
    Use { port: u16 },
    /// Another Engram holds `taken` and the app chooses the port: find a free
    /// one, keep it ([`By::App`]), use it and say so.
    Pick { taken: u16 },
    /// Another Engram holds `taken`, which `source` names: keep it, and offer
    /// a free one.
    Offer { taken: u16, source: Source },
}

/// Which port to ask about, and why it is the one: the one the distro's
/// Engram will use. `None` when that isn't a loopback port here (an
/// `ENGRAM_URL` elsewhere, an `ENGRAM_PORT` that isn't a port).
pub fn port_to_check(
    found: &Environment,
    bundled: bool,
    saved: Option<Saved>,
) -> Option<(u16, Source)> {
    if let Some(Saved { port, by: By::You }) = saved {
        return Some((port, Source::Chosen));
    }
    if let Some(url) = &found.url {
        return loopback_port(url).map(|port| (port, Source::Url));
    }
    if let Some(port) = &found.port {
        return port.trim().parse().ok().map(|port| (port, Source::Port));
    }
    if bundled {
        return Some((DEFAULT_PORT, Source::Bundled));
    }
    let port = saved.map_or(DEFAULT_PORT, |saved| saved.port);
    Some((port, Source::Managed))
}

/// What to do, given what answers on the port [`port_to_check`] named.
pub fn decide(found: &Environment, port: u16, source: Source, health: &Health) -> Decision {
    let foreign = match (&found.instance_id, health) {
        // Without an Engram of its own there is nothing to protect, nor an ID
        // to tell another one by.
        (None, _) => false,
        (Some(own), Health::Engram { instance_id }) => instance_id.as_ref() != Some(own),
        (Some(_), Health::Other) => true,
        (Some(_), Health::Refused | Health::Starting | Health::Unknown) => false,
    };
    match (source, foreign) {
        (Source::Managed, true) => Decision::Pick { taken: port },
        (_, true) => Decision::Offer {
            taken: port,
            source,
        },
        (Source::Managed, false) if port != DEFAULT_PORT => Decision::Use { port },
        (Source::Chosen, false) => Decision::Use { port },
        _ => Decision::Keep,
    }
}

/// The port of `url` when it names this machine's loopback (`127.0.0.1`,
/// `localhost`, `[::1]`), with HTTP's default when it names none.
pub fn loopback_port(url: &str) -> Option<u16> {
    let rest = url.trim().strip_prefix("http://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (host, after) = v6.split_once(']')?;
            (host, after.strip_prefix(':'))
        }
        None => match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    let local = host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") || host == "::1";
    if !local {
        return None;
    }
    match port {
        Some(port) => port.parse().ok(),
        None => Some(80),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: &str = "0123456789abcdef0123456789abcdef";
    const OTHER: &str = "fedcba9876543210fedcba9876543210";

    fn installed(url: Option<&str>, port: Option<&str>) -> Environment {
        Environment {
            url: url.map(str::to_string),
            port: port.map(str::to_string),
            instance_id: Some(OWN.to_string()),
        }
    }

    fn engram(id: &str) -> Health {
        Health::Engram {
            instance_id: Some(id.to_string()),
        }
    }

    #[test]
    fn the_environment_reads_what_gentle_engram_starts_from() {
        let found = parse_environment(&format!("url=\nport= 7440 \nid={OWN}\n"));
        assert_eq!(found, installed(None, Some("7440")));
        // An Engram too old for `instance-id` prints its usage, not an ID.
        let old = parse_environment("url=http://127.0.0.1:7437\nport=\nid=unknown command\n");
        assert_eq!(old.url.as_deref(), Some("http://127.0.0.1:7437"));
        assert_eq!(old.instance_id, None);
    }

    #[test]
    fn health_tells_engram_apart_from_whatever_else_holds_the_port() {
        let out = format!(
            "@@health 7437\nHTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n\
             {{\"status\":\"ok\",\"service\":\"engram\",\"version\":\"3.7.2\",\"instance_id\":\"{OTHER}\"}}\n@@end\n\
             @@health 7438 refused\n\
             @@health 7439\nHTTP/1.0 503 Service Unavailable\r\n\r\n{{\"service\":\"engram\",\"status\":\"starting\"}}\n@@end\n\
             @@health 7440\nHTTP/1.1 200 OK\r\n\r\n<html>dev server</html>\n@@end\n\
             @@health 7441\nHTTP/1.0 401 Unauthorized\r\n\r\n\n@@end\n\
             @@health 7442 none\n\
             @@health 7443\nHTTP/1.0 200 OK\r\n\r\n{{\"status\":\"ok\",\"service\":\"engram\",\"version\":\"1.9.0\"}}\n@@end\n"
        );
        assert_eq!(
            parse_health(&out),
            vec![
                (7437, engram(OTHER)),
                (7438, Health::Refused),
                (7439, Health::Starting),
                (7440, Health::Other),
                (7441, Health::Unknown),
                (7442, Health::Unknown),
                (7443, Health::Engram { instance_id: None }),
            ]
        );
    }

    #[test]
    fn another_installations_engram_on_the_default_port_moves_this_one() {
        let found = installed(None, None);
        let (port, source) = port_to_check(&found, false, None).unwrap();
        assert_eq!((port, source), (DEFAULT_PORT, Source::Managed));
        assert_eq!(
            decide(&found, port, source, &engram(OTHER)),
            Decision::Pick { taken: 7437 }
        );
        // Its own Engram, nothing there yet, or one too old to name itself
        // (gentle-engram refuses that one too).
        assert_eq!(decide(&found, port, source, &engram(OWN)), Decision::Keep);
        assert_eq!(
            decide(&found, port, source, &Health::Refused),
            Decision::Keep
        );
        assert_eq!(
            decide(&found, port, source, &Health::Engram { instance_id: None }),
            Decision::Pick { taken: 7437 }
        );
        // A port another program holds: Engram couldn't listen there either.
        assert_eq!(
            decide(&found, port, source, &Health::Other),
            Decision::Pick { taken: 7437 }
        );
    }

    #[test]
    fn a_port_the_app_chose_is_kept_until_another_engram_takes_it() {
        let found = installed(None, None);
        let saved = Some(Saved {
            port: 7438,
            by: By::App,
        });
        let (port, source) = port_to_check(&found, false, saved).unwrap();
        assert_eq!((port, source), (7438, Source::Managed));
        assert_eq!(
            decide(&found, port, source, &Health::Refused),
            Decision::Use { port: 7438 }
        );
        assert_eq!(
            decide(&found, port, source, &engram(OTHER)),
            Decision::Pick { taken: 7438 }
        );
        // What the distro names wins over what the app chose.
        let named = installed(None, Some("7500"));
        assert_eq!(
            port_to_check(&named, false, saved),
            Some((7500, Source::Port))
        );
    }

    #[test]
    fn a_port_the_distro_names_is_never_changed_only_offered() {
        let named = installed(None, Some("7437"));
        let (port, source) = port_to_check(&named, false, None).unwrap();
        assert_eq!(
            decide(&named, port, source, &engram(OTHER)),
            Decision::Offer {
                taken: 7437,
                source: Source::Port
            }
        );
        assert_eq!(decide(&named, port, source, &engram(OWN)), Decision::Keep);

        let url = installed(Some("http://localhost:7437/"), None);
        let (port, source) = port_to_check(&url, false, None).unwrap();
        assert_eq!(
            decide(&url, port, source, &engram(OTHER)),
            Decision::Offer {
                taken: 7437,
                source: Source::Url
            }
        );
        // An Engram on another machine is the person's to choose: not asked.
        let remote = installed(Some("https://memory.example.com"), None);
        assert_eq!(port_to_check(&remote, false, None), None);
    }

    #[test]
    fn a_port_the_person_chose_wins_and_is_offered_again_when_taken() {
        let named = installed(Some("http://127.0.0.1:7437"), Some("7437"));
        let chosen = Some(Saved {
            port: 7450,
            by: By::You,
        });
        let (port, source) = port_to_check(&named, false, chosen).unwrap();
        assert_eq!((port, source), (7450, Source::Chosen));
        assert_eq!(
            decide(&named, port, source, &Health::Refused),
            Decision::Use { port: 7450 }
        );
        assert_eq!(
            decide(&named, port, source, &engram(OTHER)),
            Decision::Offer {
                taken: 7450,
                source: Source::Chosen
            }
        );
    }

    #[test]
    fn a_bundled_gentle_shell_is_only_warned_about() {
        let found = installed(None, None);
        let (port, source) = port_to_check(&found, true, None).unwrap();
        assert_eq!(
            decide(&found, port, source, &engram(OTHER)),
            Decision::Offer {
                taken: 7437,
                source: Source::Bundled
            }
        );
    }

    #[test]
    fn without_an_engram_of_its_own_the_distro_starts_as_it_is() {
        let none = Environment::default();
        let (port, source) = port_to_check(&none, false, None).unwrap();
        assert_eq!(decide(&none, port, source, &engram(OTHER)), Decision::Keep);
    }

    #[test]
    fn saved_ports_round_trip_per_distro_and_keep_the_others() {
        let start = json!({ "Debian": { "port": 7440, "by": "you" } });
        let next = with_saved(
            Some(&start),
            "Ubuntu",
            Some(Saved {
                port: 7438,
                by: By::App,
            }),
        );
        assert_eq!(
            saved(Some(&next), "ubuntu"),
            Some(Saved {
                port: 7438,
                by: By::App
            })
        );
        assert_eq!(
            saved(Some(&next), "Debian"),
            Some(Saved {
                port: 7440,
                by: By::You
            })
        );
        let cleared = with_saved(Some(&next), "UBUNTU", None);
        assert_eq!(saved(Some(&cleared), "Ubuntu"), None);
        assert!(saved(Some(&cleared), "Debian").is_some());
        // A hand-edited value that isn't a port or an owner reads as none.
        let broken = json!({ "Ubuntu": { "port": 99999, "by": "app" }, "Arch": { "port": 7438, "by": "?" } });
        assert_eq!(saved(Some(&broken), "Ubuntu"), None);
        assert_eq!(saved(Some(&broken), "Arch"), None);
    }

    #[test]
    fn loopback_urls_name_their_port() {
        assert_eq!(loopback_port("http://127.0.0.1:7437"), Some(7437));
        assert_eq!(loopback_port(" http://localhost:7500/ "), Some(7500));
        assert_eq!(loopback_port("http://[::1]:7437/health"), Some(7437));
        assert_eq!(loopback_port("http://127.0.0.1"), Some(80));
        assert_eq!(loopback_port("http://10.0.0.5:7437"), None);
        assert_eq!(loopback_port("https://127.0.0.1:7437"), None);
    }

    /// The probes as they run in a distro, against a real listener: one
    /// Engram answering `/health`, one port nothing listens on.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_probes_read_a_real_engram_and_a_free_port() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let busy = server.local_addr().unwrap().port();
        let free = {
            let probe = TcpListener::bind("127.0.0.1:0").unwrap();
            probe.local_addr().unwrap().port()
        };
        // `server` stays open for the whole test: the free probe reads it as
        // listening in `/proc`; only the health probe connects.
        let accepting = server.try_clone().unwrap();
        std::thread::spawn(move || {
            for stream in accepting.incoming().take(1) {
                let mut stream = stream.unwrap();
                // Read the whole request: closing with some of it unread
                // resets the connection, and the client can lose the answer.
                let mut request = Vec::new();
                let mut chunk = [0u8; 512];
                while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => request.extend_from_slice(&chunk[..n]),
                    }
                }
                let body =
                    format!(r#"{{"status":"ok","service":"engram","instance_id":"{OTHER}"}}"#);
                let _ = write!(
                    stream,
                    "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let run = |script: &str, ports: &[u16]| {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(script)
                .arg("sh")
                .args(ports.iter().map(u16::to_string))
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        assert_eq!(
            parse_health(&run(HEALTH_PROBE, &[busy, free])),
            vec![(busy, engram(OTHER)), (free, Health::Refused)]
        );
        assert_eq!(parse_free(&run(FREE_PROBE, &[busy, free])), Some(free));
    }
}
