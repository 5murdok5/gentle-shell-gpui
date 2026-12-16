//! The tailnet listener's trust: the machine's own Tailscale (`tailscaled`)
//! says who each caller is, through its CLI (`tailscale status --json`,
//! `tailscale whois --json`), which knows how to reach `tailscaled` on each
//! system. As Rex's tailnet listener, the server lets in by default only
//! the Tailscale user who owns this machine, from an untagged device; with
//! `--tailnet-allow-identified`, anyone Tailscale identifies (the tailnet's
//! access rules then decide who can reach the port). A tagged machine has
//! no owner, so it lets in nobody without that option.
//!
//! Besides `--tailnet`, this machine's own programs switch the listener on
//! and off while the server runs (Configuration → Remote access, "Reachable
//! from the tailnet"); the switch is kept in `<server state>/tailnet.json`
//! ([`Switch`]), so the server listens again when it starts.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::Value;

/// How long a `tailscale` command may take.
const CLI_DEADLINE: Duration = Duration::from_secs(10);

/// Whether the server listens on the tailnet, and on which port, as this
/// machine's programs last switched it: `{"enabled":bool,"port":n}`. Phone
/// access is switched the same way, in its own file (`web.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Switch {
    pub enabled: bool,
    pub port: u16,
}

impl Switch {
    fn file(state: &Path) -> PathBuf {
        state.join("tailnet.json")
    }

    /// The switch saved in `state`; off on the default port when there is
    /// none or it can't be read.
    pub fn load(state: &Path) -> Self {
        Self::read(&Self::file(state), pi_rpc::remote::tailnet::DEFAULT_PORT)
    }

    pub fn save(&self, state: &Path) -> Result<()> {
        self.write(&Self::file(state))
    }

    /// The switch saved in `file`; off on `port` when there is none or it
    /// can't be read.
    pub fn read(file: &Path, port: u16) -> Self {
        let saved = std::fs::read_to_string(file)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        let saved = saved.as_ref();
        Self {
            enabled: saved.is_some_and(|saved| saved["enabled"] == true),
            port: saved
                .and_then(|saved| saved["port"].as_u64())
                .and_then(|port| u16::try_from(port).ok())
                .filter(|port| *port > 0)
                .unwrap_or(port),
        }
    }

    /// Save it in `file`, owner only.
    pub fn write(&self, file: &Path) -> Result<()> {
        let text = serde_json::json!({"enabled": self.enabled, "port": self.port});
        crate::saved::write_private(file, &text.to_string())
    }
}

/// The Tailscale CLI of this machine.
pub struct Tailscale {
    program: PathBuf,
}

/// What `tailscale status` says about this machine.
#[derive(Debug, PartialEq)]
pub struct Status {
    pub addresses: Vec<IpAddr>,
    /// The user who owns this machine; `None` for a tagged one.
    pub owner: Option<i64>,
    pub owner_login: String,
    /// Its MagicDNS name, without the trailing dot; `None` without MagicDNS.
    pub name: Option<String>,
}

/// Who a caller is, as `tailscale whois` says.
#[derive(Debug, PartialEq)]
pub struct Caller {
    pub user: i64,
    pub login: String,
    /// Its machine's name.
    pub node: String,
    /// Its machine is tagged (a server, CI), owned by no person.
    pub tagged: bool,
}

/// Who the tailnet listener lets in.
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    owner: Option<i64>,
    allow_identified: bool,
}

impl Status {
    /// Its Tailscale machine name: its MagicDNS name's first label (not
    /// `Self.HostName`, the OS's hostname); `None` without MagicDNS.
    pub fn machine(&self) -> Option<&str> {
        let name = self.name.as_deref()?.split('.').next()?;
        (!name.is_empty()).then_some(name)
    }
}

impl Tailscale {
    /// `$GENTLE_SHELL_TAILSCALE`, else `tailscale` on the PATH, else the
    /// macOS app's CLI.
    pub fn find() -> Result<Self> {
        let program = std::env::var_os("GENTLE_SHELL_TAILSCALE")
            .filter(|program| !program.is_empty())
            .map(PathBuf::from)
            .or_else(|| pi_rpc::find_program("tailscale"))
            .or_else(|| {
                let app = PathBuf::from("/Applications/Tailscale.app/Contents/MacOS/Tailscale");
                app.is_file().then_some(app)
            })
            .ok_or_else(|| {
                // The PATH is the one the server started with: Tailscale
                // installed since is found only once it starts again.
                anyhow!(
                    "--tailnet needs Tailscale on this machine, and its tailscale CLI was not \
                     found. Installed since this server started? Restart the server \
                     (`gentle-shell-server stop`, then start it or reopen Gentle Shell Desktop), or set \
                     GENTLE_SHELL_TAILSCALE to the CLI's path"
                )
            })?;
        Ok(Self { program })
    }

    pub fn status(&self) -> Result<Status> {
        parse_status(&self.json(&["status", "--json", "--peers=false"])?)
    }

    pub fn whois(&self, caller: SocketAddr) -> Result<Caller> {
        parse_whois(&self.json(&["whois", "--json", &caller.to_string()])?)
    }

    fn json(&self, args: &[&str]) -> Result<Value> {
        // The server has no window, so a console child would flash one of its
        // own on Windows (`CREATE_NO_WINDOW`, from `pi_rpc::command`): the
        // listener spawns one of these on every request, and the screen would
        // flicker with them while a phone is connected.
        let mut command = pi_rpc::command(&self.program);
        // The server's CLI may be relative to its inherited working directory.
        #[cfg(windows)]
        command.current_dir(std::env::current_dir().context("reading server working directory")?);
        // Its complaints go to the server's log.
        command
            .args(args)
            // The macOS app's binary is GUI and CLI in one: without a
            // terminal it is the GUI unless `TAILSCALE_BE_CLI` is set.
            .env("TAILSCALE_BE_CLI", "1")
            .stdin(Stdio::null())
            .stderr(Stdio::inherit());
        let (ok, out) = pi_rpc::output_within(&mut command, CLI_DEADLINE).ok_or_else(|| {
            anyhow!(
                "{} did not answer within {CLI_DEADLINE:?}",
                self.program.display()
            )
        })?;
        if !ok {
            bail!("tailscale {} failed; see the server's log", args[0]);
        }
        serde_json::from_str(&out)
            .with_context(|| format!("tailscale {} did not print JSON", args[0]))
    }
}

/// This machine, from `tailscale status --json`; why it can't listen.
fn parse_status(status: &Value) -> Result<Status> {
    let state = status["BackendState"].as_str().unwrap_or_default();
    if state != "Running" {
        bail!("Tailscale is not connected here (it is {state:?}); run `tailscale up`");
    }
    let me = &status["Self"];
    let addresses: Vec<IpAddr> = me["TailscaleIPs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|ip| ip.as_str()?.parse().ok())
        .collect();
    if addresses.is_empty() {
        bail!("Tailscale gave this machine no tailnet address");
    }
    let tagged = me["Tags"].as_array().is_some_and(|tags| !tags.is_empty());
    let owner = me["UserID"].as_i64().filter(|_| !tagged);
    let owner_login = owner
        .and_then(|id| status["User"][id.to_string()]["LoginName"].as_str())
        .unwrap_or_default()
        .to_string();
    let name = me["DNSName"]
        .as_str()
        .map(|name| name.trim_end_matches('.'))
        .filter(|name| !name.is_empty())
        .map(str::to_string);
    Ok(Status {
        addresses,
        owner,
        owner_login,
        name,
    })
}

/// A caller, from `tailscale whois --json`.
fn parse_whois(whois: &Value) -> Result<Caller> {
    let user = whois["UserProfile"]["ID"]
        .as_i64()
        .ok_or_else(|| anyhow!("Tailscale did not name the caller's user"))?;
    Ok(Caller {
        user,
        login: whois["UserProfile"]["LoginName"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        node: whois["Node"]["ComputedName"]
            .as_str()
            .or_else(|| whois["Node"]["Name"].as_str())
            .unwrap_or_default()
            .trim_end_matches('.')
            .to_string(),
        tagged: whois["Node"]["Tags"]
            .as_array()
            .is_some_and(|tags| !tags.is_empty()),
    })
}

impl Policy {
    /// For this machine's `status`. A tagged machine without
    /// `allow_identified` would let in nobody, so it refuses to listen.
    pub fn new(status: &Status, allow_identified: bool) -> Result<Self> {
        if status.owner.is_none() && !allow_identified {
            bail!(
                "this machine is tagged in Tailscale, so it has no owner to let in; add \
                 --tailnet-allow-identified and limit who reaches the port with your tailnet's \
                 access rules"
            );
        }
        Ok(Self {
            owner: status.owner,
            allow_identified,
        })
    }

    /// Whether `caller` may connect; why not.
    pub fn admits(&self, caller: &Caller) -> Result<(), String> {
        if self.allow_identified {
            return Ok(());
        }
        if caller.tagged {
            return Err(format!(
                "{} is a tagged machine; only this machine's owner may connect",
                caller.node
            ));
        }
        if !self.is_owner(caller) {
            return Err(format!(
                "{} is not this machine's owner in Tailscale",
                caller.login
            ));
        }
        Ok(())
    }

    /// Whether `caller` is this machine's owner, from an untagged device:
    /// whom `--tailnet-allow-identified` doesn't need to let in.
    pub fn is_owner(&self, caller: &Caller) -> bool {
        !caller.tagged && Some(caller.user) == self.owner
    }

    /// Who it lets in, for the log.
    pub fn describe(&self) -> String {
        if self.allow_identified {
            "tailnet: letting in anyone Tailscale identifies".into()
        } else {
            "tailnet: letting in only this machine's owner".into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn status(tags: Value) -> Value {
        json!({
            "BackendState": "Running",
            "Self": {"UserID": 7, "Tags": tags, "TailscaleIPs": ["100.101.1.2", "fd7a:115c:a1e0::2"]},
            "User": {"7": {"ID": 7, "LoginName": "me@example.com"}}
        })
    }

    fn caller(user: i64, tags: Value) -> Caller {
        parse_whois(&json!({
            "Node": {"ComputedName": "laptop", "Name": "laptop.tail.ts.net.", "Tags": tags},
            "UserProfile": {"ID": user, "LoginName": format!("user{user}@example.com")}
        }))
        .unwrap()
    }

    #[test]
    fn the_status_gives_the_addresses_and_owner_of_an_untagged_machine() {
        let parsed = parse_status(&status(json!(null))).unwrap();
        assert_eq!(parsed.addresses.len(), 2);
        assert_eq!(parsed.owner, Some(7));
        assert_eq!(parsed.owner_login, "me@example.com");
        assert_eq!(
            parse_status(&status(json!(["tag:server"]))).unwrap().owner,
            None
        );
        let stopped = json!({"BackendState": "Stopped", "Self": {}});
        assert!(
            parse_status(&stopped)
                .unwrap_err()
                .to_string()
                .contains("tailscale up")
        );
    }

    #[test]
    fn the_status_names_the_machine_by_its_magicdns_name() {
        let mut named = status(json!(null));
        assert_eq!(parse_status(&named).unwrap().name, None);
        assert_eq!(parse_status(&named).unwrap().machine(), None);
        named["Self"]["DNSName"] = json!("box.tail1234.ts.net.");
        // Its OS hostname is not its Tailscale machine name.
        named["Self"]["HostName"] = json!("gentleman");
        let parsed = parse_status(&named).unwrap();
        assert_eq!(parsed.name.as_deref(), Some("box.tail1234.ts.net"));
        assert_eq!(parsed.machine(), Some("box"));
        named["Self"]["DNSName"] = json!("");
        assert_eq!(parse_status(&named).unwrap().name, None);
    }

    #[test]
    fn only_the_owner_from_an_untagged_machine_gets_in_by_default() {
        let owned = Policy::new(&parse_status(&status(json!(null))).unwrap(), false).unwrap();
        assert!(owned.admits(&caller(7, json!(null))).is_ok());
        assert!(owned.admits(&caller(8, json!(null))).is_err());
        assert!(owned.admits(&caller(7, json!(["tag:ci"]))).is_err());

        let open = Policy::new(&parse_status(&status(json!(null))).unwrap(), true).unwrap();
        assert!(open.admits(&caller(8, json!(["tag:ci"]))).is_ok());
    }

    #[test]
    fn a_tagged_machine_listens_only_when_told_whom_to_let_in() {
        let tagged = parse_status(&status(json!(["tag:server"]))).unwrap();
        assert!(Policy::new(&tagged, false).is_err());
        assert!(Policy::new(&tagged, true).is_ok());
    }

    #[test]
    fn a_caller_is_named_by_its_machine_without_the_trailing_dot() {
        let whois = json!({"Node": {"Name": "laptop.tail.ts.net."}, "UserProfile": {"ID": 1}});
        assert_eq!(parse_whois(&whois).unwrap().node, "laptop.tail.ts.net");
        assert!(parse_whois(&json!({"Node": {}})).is_err());
    }

    /// The macOS app's binary is GUI and CLI in one, and prints JSON only
    /// when told to be the CLI.
    #[cfg(unix)]
    #[test]
    fn the_tailscale_program_is_asked_to_be_a_cli() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("gss-tailnet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("tailscale");
        std::fs::write(
            &program,
            "#!/bin/sh\nif [ \"$TAILSCALE_BE_CLI\" = 1 ]; then echo '{\"BackendState\":\"Running\"}'; fi\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let answer = Tailscale { program }.json(&["status"]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(answer.unwrap(), json!({"BackendState": "Running"}));
    }
}
