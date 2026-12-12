//! A WSL distro's Engram port ([`gentle_core::engram_port`]): before the
//! first agent starts in a distro, ask what its gentle-engram will read and
//! what answers on that port; when another installation's Engram holds it,
//! move this distro's to a free port the app keeps (if nothing in the distro
//! names one) or offer one (if something does). Asked once per distro and
//! kept; Configuration's Change and a taken offer ask again.

use std::path::Path;
use std::sync::{LazyLock, Mutex};

use gentle_core::backend::Backend;
use gentle_core::engram_port::{self as port, By, Decision, Health, Saved, Source};
use serde_json::Value;

use super::{Probed, own_shell, run, run_in};

/// What a distro's Engram uses, for Configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    /// The port it uses; `None` for an `ENGRAM_URL` that isn't loopback here.
    pub port: Option<u16>,
    pub source: Source,
    /// Another installation's Engram was found on this port (and kept, when
    /// the distro names it).
    pub taken: Option<u16>,
}

/// Something a tab says when it starts in the distro.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Another Engram held `taken`: this distro's moved to `port`.
    Moved {
        distro: String,
        taken: u16,
        port: u16,
    },
    /// Another Engram holds `taken`, which `source` names: memory doesn't
    /// start; `free` is the port offered instead.
    Taken {
        distro: String,
        taken: u16,
        source: Source,
        free: Option<u16>,
    },
}

/// What a distro's agents start with, and what Configuration shows.
#[derive(Clone, Default)]
struct Plan {
    env: Vec<(String, String)>,
    state: Option<State>,
}

/// Each WSL distro's [`Plan`], asked once.
static PLANS: LazyLock<Probed<Backend, Plan>> = LazyLock::new(Probed::new);

/// What the plans asked meanwhile want said, for the next tab that starts.
static NOTICES: Mutex<Vec<Notice>> = Mutex::new(Vec::new());

/// The variables an agent starting on `choice` adds for its Engram: a
/// port when the distro's isn't Engram's default. Blocking: a distro's first
/// start asks it.
pub fn launch_env(choice: &Backend) -> Vec<(String, String)> {
    if !matches!(choice, Backend::Wsl { .. }) {
        return Vec::new();
    }
    PLANS.get_or_probe(choice, || plan(choice)).env
}

/// What `choice`'s Engram uses; `None` off WSL. Blocking, like
/// [`launch_env`].
pub fn state(choice: &Backend) -> Option<State> {
    if !matches!(choice, Backend::Wsl { .. }) {
        return None;
    }
    PLANS.get_or_probe(choice, || plan(choice)).state
}

/// The notices the plans left, taken.
pub fn take_notices() -> Vec<Notice> {
    std::mem::take(&mut *NOTICES.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Configuration's Change: a free port for `choice`'s Engram, kept as the
/// person's. Blocking.
pub fn change(choice: &Backend) -> Option<u16> {
    let current = state(choice).and_then(|state| state.port);
    let free = free(choice, current)?;
    keep_chosen(choice, free);
    Some(free)
}

/// Keep `port` for `choice`'s Engram as the person's choice (an offer
/// taken): agents started from now on use it.
pub fn keep_chosen(choice: &Backend, port: u16) {
    let Backend::Wsl { distro } = choice else {
        return;
    };
    save(distro, Some(Saved { port, by: By::You }));
    PLANS.forget_one(choice);
}

fn plan(choice: &Backend) -> Plan {
    let Backend::Wsl { distro } = choice else {
        return Plan::default();
    };
    let found = run(choice, "sh", &["-c", port::ENVIRONMENT_PROBE])
        .map(|(_, out)| port::parse_environment(&out))
        .unwrap_or_default();
    let bundled = own_shell(choice).is_some_and(|shell| {
        pi_rpc::bundled_install(Path::new(&choice.host_path(&shell))).is_some()
    });
    let saved = saved(distro);
    let Some((at, source)) = port::port_to_check(&found, bundled, saved) else {
        return Plan {
            env: Vec::new(),
            state: Some(State {
                port: None,
                source: Source::Url,
                taken: None,
            }),
        };
    };
    let shown = |port: u16, source: Source, taken: Option<u16>| {
        Some(State {
            port: Some(port),
            source,
            taken,
        })
    };
    match port::decide(&found, at, source, &health(choice, at)) {
        Decision::Keep => Plan {
            env: Vec::new(),
            state: shown(at, source, None),
        },
        Decision::Use { port } => Plan {
            env: use_port(port, &found),
            state: shown(port, source, None),
        },
        Decision::Pick { taken } => match free(choice, Some(taken)) {
            Some(free) => {
                save(
                    distro,
                    Some(Saved {
                        port: free,
                        by: By::App,
                    }),
                );
                say(Notice::Moved {
                    distro: distro.clone(),
                    taken,
                    port: free,
                });
                Plan {
                    env: use_port(free, &found),
                    state: shown(free, Source::Managed, Some(taken)),
                }
            }
            None => {
                say(Notice::Taken {
                    distro: distro.clone(),
                    taken,
                    source,
                    free: None,
                });
                Plan {
                    env: Vec::new(),
                    state: shown(at, source, Some(taken)),
                }
            }
        },
        Decision::Offer { taken, source } => {
            // A bundled Gentle Shell turns memory off when `ENGRAM_PORT` is
            // set: no port to offer there.
            let free = (source != Source::Bundled)
                .then(|| free(choice, Some(taken)))
                .flatten();
            say(Notice::Taken {
                distro: distro.clone(),
                taken,
                source,
                free,
            });
            Plan {
                env: Vec::new(),
                state: shown(at, source, Some(taken)),
            }
        }
    }
}

/// The variables that move the distro's Engram to `port`: gentle-engram
/// reads `ENGRAM_PORT` only without an `ENGRAM_URL` (an empty one counts
/// as none).
fn use_port(port: u16, found: &port::Environment) -> Vec<(String, String)> {
    let mut env = vec![("ENGRAM_PORT".to_string(), port.to_string())];
    if found.url.is_some() {
        env.push(("ENGRAM_URL".to_string(), String::new()));
    }
    env
}

fn say(notice: Notice) {
    NOTICES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(notice);
}

/// What answers on `port`, seen from `choice`.
fn health(choice: &Backend, port: u16) -> Health {
    let argv = ["sh", "-c", port::HEALTH_PROBE, "sh", &port.to_string()].map(str::to_string);
    run_in(choice, &argv)
        .map(|(_, out)| port::parse_health(&out))
        .and_then(|answers| answers.into_iter().find(|(at, _)| *at == port))
        .map_or(Health::Unknown, |(_, health)| health)
}

/// A port nothing listens on, seen from `choice` and on this computer (WSL
/// shares its loopback), past Engram's default and other than `not`.
fn free(choice: &Backend, not: Option<u16>) -> Option<u16> {
    let mut argv = ["sh", "-c", port::FREE_PROBE, "sh"]
        .map(str::to_string)
        .to_vec();
    argv.extend(
        port::CANDIDATES
            .filter(|candidate| Some(*candidate) != not)
            .filter(|candidate| std::net::TcpListener::bind(("127.0.0.1", *candidate)).is_ok())
            .take(16)
            .map(|candidate| candidate.to_string()),
    );
    run_in(choice, &argv).and_then(|(_, out)| port::parse_free(&out))
}

/// The port the app keeps for `distro`, if any.
fn saved(distro: &str) -> Option<Saved> {
    let path = crate::shared::themes::store_path()?;
    port::saved(
        crate::shared::themes::read_key(&path, port::KEY).as_ref(),
        distro,
    )
}

fn save(distro: &str, saved: Option<Saved>) {
    let Some(path) = crate::shared::themes::store_path() else {
        return;
    };
    let ports = crate::shared::themes::read_key(&path, port::KEY);
    let next: Value = port::with_saved(ports.as_ref(), distro, saved);
    if let Err(err) = crate::shared::themes::write_key(&path, port::KEY, next) {
        eprintln!("gentle-shell-gpui: could not save {distro}'s Engram port: {err}");
    }
}
