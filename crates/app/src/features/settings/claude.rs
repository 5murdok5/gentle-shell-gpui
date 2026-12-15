//! The Claude bridge: Claude Code's sign-in (probed, briefly reused), the
//! bridge's plan in `claude-bridge.json` and, read only, Gentle Shell's
//! accounts per profile in `claude-profile-accounts.json`.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use gentle_core::profiles::{AccountsProblem, ClaudeAccounts};
use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pi_rpc::file_cache::Stamp;
use serde_json::Value;

use super::layout::{pending_row, row, section, setting};
use super::snapshot::{Snapshot, read_json};
use super::{SettingsEvent, SettingsView};
use crate::shared::{language, ui};

/// One probe result and what it was valid for.
struct Probe<T> {
    at: Instant,
    stamp: Option<Stamp>,
    value: T,
}

/// Claude Code's sign-in, as `claude auth status` reports it. The probe runs
/// off the interface's thread, so it reports what it found and the screen puts
/// it in words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaudeAuth {
    /// Claude Code is not installed on this machine.
    NotInstalled,
    /// Signed in, with the method it reported (`claude.ai`, …).
    SignedIn(String),
    NotSignedIn,
    /// `claude auth status` gave no answer.
    NoAnswer,
}

/// `claude auth status`, reused briefly: reopening Configuration should not
/// start Node every time.
static CLAUDE_AUTH: Mutex<Option<Probe<Option<ClaudeAuth>>>> = Mutex::new(None);
const CLAUDE_AUTH_TTL: Duration = Duration::from_secs(60);

/// Run `claude auth status` again next time (after anything that may change it).
pub fn forget_claude_auth() {
    *CLAUDE_AUTH.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The bridge rides on Claude Code's own login. Also re-run when Claude
/// Code's `~/.claude.json` (it records the signed-in account) changes.
pub(super) fn claude_auth_status() -> Option<ClaudeAuth> {
    let stamp = dirs::home_dir().and_then(|home| Stamp::of(&home.join(".claude.json")));
    reuse_or_run(&CLAUDE_AUTH, Instant::now(), CLAUDE_AUTH_TTL, stamp, || {
        let Some(program) = pi_rpc::find_program("claude") else {
            return Some(ClaudeAuth::NotInstalled);
        };
        let mut claude = pi_rpc::command(program);
        claude
            .args(["auth", "status"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        claude.env("PATH", pi_rpc::child_path());
        // It may refresh its token over the network: bounded, so a slow
        // answer can't hold the Configuration screen on its loading state.
        match pi_rpc::output_within(&mut claude, Duration::from_secs(15)) {
            Some((_, stdout)) => serde_json::from_str::<Value>(&stdout).ok().map(|v| {
                if v["loggedIn"] == true {
                    ClaudeAuth::SignedIn(
                        v["authMethod"].as_str().unwrap_or("claude.ai").to_string(),
                    )
                } else {
                    ClaudeAuth::NotSignedIn
                }
            }),
            None => Some(ClaudeAuth::NoAnswer),
        }
    })
}

/// `slot`'s value if younger than `ttl` and taken at `stamp`, else `run()`.
/// The lock is held while running so concurrent loads share one run.
fn reuse_or_run<T: Clone>(
    slot: &Mutex<Option<Probe<T>>>,
    now: Instant,
    ttl: Duration,
    stamp: Option<Stamp>,
    run: impl FnOnce() -> T,
) -> T {
    let mut cached = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(probe) = cached.as_ref()
        && probe.stamp == stamp
        && now.saturating_duration_since(probe.at) < ttl
    {
        return probe.value.clone();
    }
    let value = run();
    *cached = Some(Probe {
        at: now,
        stamp,
        value: value.clone(),
    });
    value
}

/// Set `provider.plan` in `claude-bridge.json`, keeping every other key.
pub fn save_bridge_plan(agent: &Path, plan: &str) -> std::io::Result<()> {
    let path = agent.join("claude-bridge.json");
    let mut value = read_json(&path)
        .filter(Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    if !value["provider"].is_object() {
        value["provider"] = serde_json::json!({});
    }
    value["provider"]["plan"] = Value::String(plan.to_string());
    let temp = agent.join(format!(".claude-bridge.json.{}.tmp", std::process::id()));
    std::fs::write(
        &temp,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&value).unwrap_or_default()
        ),
    )?;
    std::fs::rename(temp, path)
}

impl SettingsView {
    fn set_plan(&mut self, plan: &'static str, cx: &mut Context<Self>) {
        let agent = pi_rpc::resolve_homes().agent;
        forget_claude_auth();
        match save_bridge_plan(&agent, plan) {
            Ok(()) => {
                self.package.log = vec![format!(
                    "{} {plan}. {}",
                    language::text(cx, "settings.models.claude.plan_set"),
                    language::text(cx, "settings.models.claude.plan_set_hint")
                )];
                cx.emit(SettingsEvent::Changed);
            }
            Err(e) => {
                self.package.log = vec![format!(
                    "{} {e}",
                    language::text(cx, "settings.models.claude.couldnt_write")
                )]
            }
        }
        self.reload(cx);
    }

    /// An existing bridge install: its package, Claude Code's sign-in, Gentle
    /// Shell's accounts per profile and the Pro/Max plan. `None` without the
    /// bridge: the app doesn't offer it.
    pub(super) fn bridge_section(&self, s: &Snapshot, cx: &mut Context<Self>) -> Option<Div> {
        if !s.has_package("npm:pi-claude-bridge") {
            return None;
        }
        let plan = match s.bridge_plan.as_deref() {
            Some("max") => Some(1),
            Some("pro") | None => Some(0),
            Some(_) => None,
        };
        let plans = vec![
            language::text(cx, "settings.models.claude.choice_plan_pro"),
            language::text(cx, "settings.models.claude.choice_plan_max"),
        ];
        let claude = s.claude_code.as_ref().map_or_else(
            || language::text(cx, "settings.models.claude.checking"),
            |auth| describe_auth(auth, cx),
        );
        Some(
            section(
                IconName::Bot,
                language::text(cx, "settings.models.claude.section"),
            )
            .child(row(
                language::text(cx, "settings.models.claude.package"),
                format!(
                    "pi-claude-bridge {}",
                    language::text(cx, "settings.models.claude.installed")
                ),
            ))
            .child(if self.load.claude_checked() {
                row("Claude Code", claude).into_any_element()
            } else {
                pending_row(
                    "Claude Code",
                    language::text(cx, "settings.models.claude.checking"),
                )
                .into_any_element()
            })
            .when_some(s.claude_accounts.as_ref(), |d, accounts| {
                d.child(row(
                    language::text(cx, "settings.models.claude.accounts"),
                    describe_accounts(accounts, cx),
                ))
            })
            // The control shows Pro or Max; a value it can't select, or
            // none saved, is said under the name.
            .child(setting(
                language::text(cx, "settings.models.claude.plan"),
                match s.bridge_plan.as_deref() {
                    None => Some(language::text(cx, "settings.models.claude.plan_default").into()),
                    Some(other) if plan.is_none() => Some(other.to_string().into()),
                    Some(_) => None,
                },
                ui::segmented(
                    "bridge-plan",
                    language::text(cx, "settings.models.claude.plan"),
                    &plans,
                    plan,
                    cx.listener(|this, index: &usize, _, cx| {
                        this.set_plan(if *index == 1 { "max" } else { "pro" }, cx)
                    }),
                ),
            )),
        )
    }
}

/// Claude Code's sign-in, in words.
fn describe_auth(auth: &ClaudeAuth, cx: &App) -> String {
    match auth {
        ClaudeAuth::NotInstalled => language::text(cx, "settings.models.claude.not_installed"),
        ClaudeAuth::SignedIn(method) => format!(
            "{} ({method})",
            language::text(cx, "settings.models.claude.signed_in")
        ),
        ClaudeAuth::NotSignedIn => language::text(cx, "settings.models.claude.not_signed_in"),
        ClaudeAuth::NoAnswer => language::text(cx, "settings.models.claude.no_answer"),
    }
}

/// Gentle Shell's Claude accounts, or why `claude-profile-accounts.json`
/// can't be used, in words.
fn describe_accounts(accounts: &Result<ClaudeAccounts, AccountsProblem>, cx: &App) -> String {
    match accounts {
        Ok(accounts) => accounts.summary(),
        Err(AccountsProblem::Unreadable) => {
            language::text(cx, "settings.models.claude.accounts_unreadable")
        }
        Err(AccountsProblem::Malformed) => {
            language::text(cx, "settings.models.claude.accounts_malformed")
        }
        Err(AccountsProblem::UnsupportedVersion(version)) => {
            language::text(cx, "settings.models.claude.accounts_version")
                .replace("{}", &version.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Probe, Stamp, reuse_or_run};

    #[test]
    fn probes_are_reused_until_expiry_or_stamp_change() {
        use std::sync::Mutex;
        use std::time::{Duration, Instant, SystemTime};

        let path =
            std::env::temp_dir().join(format!("gentle-settings-probe-{}.json", std::process::id()));
        std::fs::write(&path, "{}").unwrap();
        let set_mtime = |secs: u64| {
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
                .unwrap();
        };
        set_mtime(4_000_000);
        let slot: Mutex<Option<Probe<u32>>> = Mutex::new(None);
        let ttl = Duration::from_secs(60);
        let start = Instant::now();
        let mut runs = 0;
        let mut probe = |now: Instant| {
            reuse_or_run(&slot, now, ttl, Stamp::of(&path), || {
                runs += 1;
                runs
            })
        };
        assert_eq!(probe(start), 1);
        assert_eq!(probe(start + Duration::from_secs(30)), 1);
        // Expired.
        assert_eq!(probe(start + Duration::from_secs(61)), 2);
        // The watched file changed.
        set_mtime(4_000_001);
        assert_eq!(probe(start + Duration::from_secs(62)), 3);
        assert_eq!(probe(start + Duration::from_secs(63)), 3);
        // Forgotten.
        *slot.lock().unwrap() = None;
        assert_eq!(probe(start + Duration::from_secs(64)), 4);
        std::fs::remove_file(&path).unwrap();
    }
}
