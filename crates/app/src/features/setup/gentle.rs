//! Gentle Shell itself: the launcher (`npm install -g gentle-pi`), its
//! one-time `setup`, and the npm prefix decision that keeps sudo out of it.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::probe::{
    Version, capture, go_version, output_of, parse_version, run_logged, show_version,
};
use super::{
    Fix, Log, MIN_GENTLE_SHELL, MIN_GO, MIN_PI, Status, Words, prefix_bin, refresh_paths,
    toolchain_dir, user_home,
};

/// The first launcher with `gentle-shell upgrade`: an older install is
/// replaced with npm instead.
const UPGRADE_SINCE: Version = (4, 1, 0);

/// What `gentle-shell --version` said about Pi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PiVersion {
    Found(String),
    /// `--version` explicitly printed `pi not found` (or an empty `pi` line).
    NotFound,
    /// `--version` omitted the `pi ` line (for example a PATH wrapper around a checkout).
    Omitted,
}

/// What `gentle-shell --version` reported.
#[derive(Debug, Clone, PartialEq)]
pub struct LauncherVersion {
    pub gentle_shell: String,
    pub pi: PiVersion,
    pub home_mode: Option<String>,
    pub home_dir: Option<PathBuf>,
}

/// `gentle-shell 4.6.0` / `pi 1.5.0|not found` / `home <mode> <dir>`.
pub fn parse_launcher_version(text: &str) -> Option<LauncherVersion> {
    let mut version = LauncherVersion {
        gentle_shell: String::new(),
        pi: PiVersion::Omitted,
        home_mode: None,
        home_dir: None,
    };
    for line in text.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("gentle-shell ") {
            version.gentle_shell = v.trim().to_string();
        } else if line == "pi" {
            version.pi = PiVersion::NotFound;
        } else if let Some(v) = line.strip_prefix("pi ") {
            let v = v.trim();
            version.pi = if v.is_empty() || v == "not found" {
                PiVersion::NotFound
            } else {
                PiVersion::Found(v.to_string())
            };
        } else if let Some(rest) = line.strip_prefix("home ") {
            let (mode, dir) = rest.split_once(' ').unwrap_or((rest, ""));
            version.home_mode = Some(mode.to_string());
            version.home_dir =
                Some(PathBuf::from(dir.trim())).filter(|d| !d.as_os_str().is_empty());
        }
    }
    (!version.gentle_shell.is_empty()).then_some(version)
}

/// Extract the version from `pi --version` output: the first line that starts
/// with the version (`1.10.0`, `v1.10.0`) or with `pi <version>`. Other lines,
/// such as `node v20.1.0 warning`, are ignored.
fn parse_pi_cli_version(output: &str) -> Option<String> {
    output
        .lines()
        .map(str::trim)
        .filter_map(|line| {
            let mut tokens = line.split_whitespace();
            let first = tokens.next()?;
            let token = if first == "pi" { tokens.next()? } else { first };
            if !token.contains('.') {
                return None;
            }
            parse_version(token).is_some().then_some(token)
        })
        .map(|token| token.strip_prefix('v').unwrap_or(token).to_string())
        .next()
}

/// Probe `pi --version` on the merged PATH when a local launcher's `--version`
/// omitted the `pi ` line (for example a PATH wrapper around a cloned checkout).
fn path_pi_version() -> Option<String> {
    let pi = pi_rpc::find_program("pi")?;
    let (ok, out) = capture(&pi, &["--version"])?;
    ok.then(|| parse_pi_cli_version(&out)).flatten()
}

/// Fill an omitted `pi ` line using `probe`; an explicit `pi not found` is
/// never overridden by another `pi` on the PATH.
fn resolve_omitted_pi(
    mut version: LauncherVersion,
    probe: impl FnOnce() -> Option<String>,
) -> LauncherVersion {
    if version.pi == PiVersion::Omitted
        && let Some(pi) = probe()
    {
        version.pi = PiVersion::Found(pi);
    }
    version
}

/// The resolved launcher and what it reports, probed once per check run.
pub struct Launcher {
    pub spec: pi_rpc::LaunchSpec,
    pub version: Option<LauncherVersion>,
}

pub fn launcher() -> Result<Launcher, String> {
    let spec = crate::features::backend::home_shell_spec().map_err(|e| format!("{e:#}"))?;
    let is_local = crate::features::backend::saved() == gentle_core::backend::Backend::Local;
    let version = pi_rpc::version_output(&spec)
        .as_deref()
        .and_then(parse_launcher_version)
        .map(|version| {
            if is_local {
                resolve_omitted_pi(version, path_pi_version)
            } else {
                version
            }
        });
    Ok(Launcher { spec, version })
}

pub fn check_gentle_shell(launcher: &Result<Launcher, String>, words: &Words) -> (Status, Fix) {
    let launcher = match launcher {
        Ok(launcher) => launcher,
        Err(_) => {
            return (Status::Missing(words.shell_missing.clone()), Fix::Auto);
        }
    };
    let Some(version) = &launcher.version else {
        let stderr = pi_rpc::version_stderr(&launcher.spec);
        return (
            Status::Failed(gentle_core::setup::failed_version(
                &launcher.spec.launcher,
                stderr.as_deref(),
                &|key| words.text(key),
            )),
            Fix::Auto,
        );
    };
    launcher_status(version, words)
}

/// What a launcher's `--version` says about it: Pi next to it, Pi's floor,
/// and Gentle Shell's own floor (Gentle Desktop). A version that doesn't
/// parse (a source checkout) is not called outdated.
fn launcher_status(version: &LauncherVersion, words: &Words) -> (Status, Fix) {
    let PiVersion::Found(pi) = &version.pi else {
        return (Status::Failed(words.shell_no_pi.clone()), Fix::Auto);
    };
    let shell = &version.gentle_shell;
    if parse_version(shell).is_some_and(|v| v < MIN_GENTLE_SHELL) {
        return (
            Status::Outdated(format!(
                "gentle-shell {shell} — {} {} {} {}",
                words.needs,
                show_version(MIN_GENTLE_SHELL),
                words.or_newer,
                words.for_desktop
            )),
            Fix::Auto,
        );
    }
    match parse_version(pi) {
        Some(v) if v >= MIN_PI => (
            Status::Ok(format!("gentle-shell {shell} · pi {pi}")),
            Fix::None,
        ),
        _ => (
            Status::Outdated(format!(
                "pi {pi} — {} {} {}",
                words.needs,
                show_version(MIN_PI),
                words.or_newer
            )),
            Fix::Auto,
        ),
    }
}

// ── npm prefix ─────────────────────────────────────────────────────────────

/// Where Setup's `npm install -g` writes, resolved once before the
/// replacement check and carried into the install command.
#[derive(Debug, Clone, PartialEq, Eq)]
enum NpmDestination {
    /// npm's own global prefix (the managed Node's is always writable).
    Global(PathBuf),
    /// The app's `toolchain/npm-global`, when the global one needs root.
    User(PathBuf),
}

impl NpmDestination {
    fn prefix(&self) -> &Path {
        match self {
            Self::Global(prefix) | Self::User(prefix) => prefix,
        }
    }
}

/// Where `npm install -g` should go: npm's own global prefix when the managed
/// Node's or the global prefix is writable, else the app's user prefix.
/// `global` is the `npm prefix -g` answer the caller resolved once, so the
/// replacement check and the install use the same destination.
fn choose_prefix(
    npm: &Path,
    managed_node: Option<&Path>,
    global: Option<PathBuf>,
    global_writable: bool,
    user_prefix: Option<&Path>,
) -> Option<NpmDestination> {
    if managed_node.is_some_and(|dir| npm.starts_with(dir)) || global_writable {
        global.map(NpmDestination::Global)
    } else {
        match user_prefix {
            Some(prefix) => Some(NpmDestination::User(prefix.to_path_buf())),
            None => global.map(NpmDestination::Global),
        }
    }
}

fn writable(dir: &Path) -> bool {
    // The nearest existing folder decides: npm creates the rest.
    let Some(dir) = dir.ancestors().find(|d| d.is_dir()) else {
        return false;
    };
    let probe = dir.join(format!(".gentle-shell-write-test-{}", std::process::id()));
    let ok = std::fs::File::create(&probe).is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// npm's own global prefix, when npm reports it.
fn global_prefix(npm: &Path) -> Option<PathBuf> {
    output_of(npm, &["prefix", "-g"]).map(PathBuf::from)
}

/// Whether the folders `prefix` installs into can be written without sudo.
fn prefix_writable(prefix: &Path) -> bool {
    let dirs = if cfg!(windows) {
        vec![prefix.join("node_modules"), prefix.to_path_buf()]
    } else {
        vec![prefix.join("lib").join("node_modules"), prefix.join("bin")]
    };
    dirs.iter().all(|d| writable(d))
}

/// The prefix Setup's `npm install -g` writes to (see `choose_prefix`) and
/// whether npm answered `prefix -g`, asking npm once.
fn npm_install_destination(npm: &Path) -> (Option<NpmDestination>, bool) {
    let toolchain = toolchain_dir();
    let managed_node = toolchain.as_deref().map(|dir| dir.join("node"));
    let user_prefix = toolchain.as_deref().map(|dir| dir.join("npm-global"));
    let global = global_prefix(npm);
    let global_writable = global.as_deref().is_some_and(prefix_writable);
    let known = global.is_some();
    (
        choose_prefix(
            npm,
            managed_node.as_deref(),
            global,
            global_writable,
            user_prefix.as_deref(),
        ),
        known,
    )
}

/// Whether `launcher` has a name `npm install -g gentle-pi` installs: the
/// package's `gentle-shell` launcher plus npm's Windows shims.
fn npm_launcher_name(launcher: &Path) -> bool {
    let Some(name) = launcher.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let names: &[&str] = if cfg!(windows) {
        &["gentle-shell", "gentle-shell.cmd", "gentle-shell.ps1"]
    } else {
        &["gentle-shell"]
    };
    names.iter().any(|expected| {
        if cfg!(windows) {
            name.eq_ignore_ascii_case(expected)
        } else {
            name == *expected
        }
    })
}

/// Whether Setup's `npm install -g` would replace `launcher`: it is npm's own
/// launcher file in the bin folder of the destination already resolved for
/// the install.
fn npm_install_replaces(launcher: &Path, destination: &NpmDestination) -> bool {
    npm_launcher_name(launcher)
        && same_folder(
            launcher.parent(),
            &prefix_bin(destination.prefix(), cfg!(windows)),
        )
}

fn same_folder(left: Option<&Path>, right: &Path) -> bool {
    let Some(left) = left else {
        return false;
    };
    let same = |a: &Path, b: &Path| {
        a == b
            || (cfg!(windows)
                && a.to_string_lossy()
                    .eq_ignore_ascii_case(&b.to_string_lossy()))
    };
    same(left, right)
        || dunce::canonicalize(left)
            .ok()
            .zip(dunce::canonicalize(right).ok())
            .is_some_and(|(left, right)| same(&left, &right))
}

/// Install with npm or upgrade the chosen launcher, but never put a second
/// copy behind a broken self-contained or managed launcher.
pub fn install_gentle_shell(log: &Log, words: &Words) -> Result<(), String> {
    install_found(launcher().ok(), log, words)
}

/// The npm executable and destination resolved once for a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NpmPlan {
    npm: PathBuf,
    destination: Option<NpmDestination>,
    /// Whether `npm prefix -g` answered: a broken launcher is approved for
    /// npm repair only then, even when the fallback destination is known.
    global_known: bool,
}

/// Whether Setup's `npm install -g` would replace this broken launcher, and
/// only when npm reported its global prefix (the refusal rule). The caller
/// also requires the Local backend.
fn npm_repairs(launcher: &Path, plan: &NpmPlan) -> bool {
    plan.global_known
        && plan
            .destination
            .as_ref()
            .is_some_and(|destination| npm_install_replaces(launcher, destination))
}

/// What Setup decided and, when it needs npm, the executable and destination
/// resolved for that decision.
#[derive(Debug, PartialEq, Eq)]
struct InstallDecision {
    action: gentle_core::setup::InstallAction,
    npm: Option<NpmPlan>,
}

fn installation_action_with(
    found: Option<&Launcher>,
    words: &Words,
    local: bool,
    find_npm: impl Fn() -> Option<PathBuf>,
) -> Result<InstallDecision, String> {
    let npm_cell = std::cell::OnceCell::<Option<NpmPlan>>::new();
    let resolve_npm = || {
        npm_cell
            .get_or_init(|| {
                find_npm().map(|npm| {
                    let (destination, global_known) = npm_install_destination(&npm);
                    NpmPlan {
                        destination,
                        npm,
                        global_known,
                    }
                })
            })
            .as_ref()
    };
    let protected = found.is_some_and(|launcher| {
        launcher.version.is_none() && launcher.spec.requires_installer_repair()
    });
    let source_checkout = found.is_some_and(|launcher| {
        launcher
            .version
            .as_ref()
            .is_some_and(|version| parse_version(&version.gentle_shell).is_none())
    });
    let broken = found.filter(|launcher| !protected && launcher.version.is_none());
    // Another backend probes its own launcher while npm runs on this computer.
    let npm_global = local
        && broken.is_some_and(|launcher| {
            resolve_npm().is_some_and(|plan| npm_repairs(&launcher.spec.launcher, plan))
        });
    let stderr = found
        .filter(|launcher| launcher.version.is_none() && (protected || !npm_global))
        .and_then(|launcher| pi_rpc::version_stderr(&launcher.spec));
    let action = gentle_core::setup::install_action(
        found.map(|launcher| gentle_core::setup::Launcher {
            path: &launcher.spec.launcher,
            can_upgrade: launcher.version.as_ref().map(|version| {
                parse_version(&version.gentle_shell).is_some_and(|v| v >= UPGRADE_SINCE)
            }),
            protected,
            source_checkout,
            npm_global,
            stderr: stderr.as_deref(),
        }),
        || {
            resolve_npm()
                .and_then(|plan| plan.destination.as_ref())
                .map(|destination| destination.prefix().to_path_buf())
        },
        &|key| words.text(key),
    )?;
    Ok(InstallDecision {
        action,
        npm: npm_cell.into_inner().flatten(),
    })
}

fn install_found(found: Option<Launcher>, log: &Log, words: &Words) -> Result<(), String> {
    let local = crate::features::backend::saved() == gentle_core::backend::Backend::Local;
    install_found_with(found, log, words, local, || pi_rpc::find_program("npm"))
}

fn install_found_with(
    found: Option<Launcher>,
    log: &Log,
    words: &Words,
    local: bool,
    find_npm: impl Fn() -> Option<PathBuf>,
) -> Result<(), String> {
    let InstallDecision { action, npm } =
        installation_action_with(found.as_ref(), words, local, find_npm)?;
    match (action, found.as_ref()) {
        (gentle_core::setup::InstallAction::Upgrade, Some(launcher)) => {
            upgrade_gentle_shell(&launcher.spec, log, words)
        }
        (gentle_core::setup::InstallAction::Upgrade, None) => {
            unreachable!("an upgrade requires a resolved launcher")
        }
        (gentle_core::setup::InstallAction::Npm { prefix }, _) => {
            if cfg!(windows) {
                let go = pi_rpc::find_program("go")
                    .and_then(|go| output_of(&go, &["version"]))
                    .and_then(|out| go_version(&out));
                if go.is_none_or(|v: Version| v < MIN_GO) {
                    return Err(format!(
                        "{} {} {}",
                        words.shell_needs_go_prefix,
                        show_version(MIN_GO),
                        words.shell_needs_go_suffix
                    ));
                }
            }
            npm_install(prefix, npm, log, words)
        }
    }
}

/// Run `npm install -g gentle-pi` with the destination decided in the check;
/// npm's prefix is never queried again here.
fn npm_install(
    prefix: Option<PathBuf>,
    npm_plan: Option<NpmPlan>,
    log: &Log,
    words: &Words,
) -> Result<(), String> {
    let Some(plan) = npm_plan else {
        return Err(words.shell_no_npm.clone());
    };
    let admin_prefix = matches!(plan.destination, Some(NpmDestination::User(_)));
    let mut command = pi_rpc::command(&plan.npm);
    command.args([
        "install",
        "-g",
        "gentle-pi",
        "--allow-scripts=gentle-pi",
        "--foreground-scripts",
    ]);
    if let Some(prefix) = prefix {
        if admin_prefix {
            log(format!(
                "{} {} {}",
                words.shell_admin_prefix,
                prefix.display(),
                words.shell_admin_suffix
            ));
            std::fs::create_dir_all(prefix_bin(&prefix, cfg!(windows)))
                .map_err(|e| format!("{} {}: {e}", words.error_create, prefix.display()))?;
        }
        command.arg("--prefix").arg(&prefix);
    }
    log(words.shell_npm_installing.clone());
    run_logged(command, "npm install -g gentle-pi", log, words)?;
    refresh_paths();
    let spec = pi_rpc::resolve_backend(&user_home())
        .map_err(|_| words.shell_installed_off_path.clone())?;
    log(format!("{} {}.", words.shell_at, spec.launcher.display()));
    Ok(())
}

/// `gentle-shell upgrade` along the launcher's own channel, then the same
/// check again against the launcher the app resolves now.
fn upgrade_gentle_shell(spec: &pi_rpc::LaunchSpec, log: &Log, words: &Words) -> Result<(), String> {
    log(format!(
        "{} {} {}",
        words.shell_upgrading_prefix,
        spec.launcher.display(),
        words.shell_upgrading_suffix
    ));
    run_logged(
        spec.launcher_command(["upgrade"]),
        "gentle-shell upgrade",
        log,
        words,
    )?;
    refresh_paths();
    match check_gentle_shell(&launcher(), words) {
        (Status::Ok(found), _) => {
            log(format!("{} {found}.", words.shell_now_running));
            Ok(())
        }
        (Status::Missing(why) | Status::Outdated(why) | Status::Failed(why), _) => {
            Err(format!("{} {why}", words.shell_upgrade_failed))
        }
    }
}

// ── Setup marker ───────────────────────────────────────────────────────────

/// How `~/.gentle-shell/config.json` `provisioned[<home>]` compares with the
/// installed gentle-pi (launcher `needsProvisioning`).
#[derive(Debug, Clone, PartialEq)]
pub enum Marker {
    Match { at: String },
    Missing,
    StalePin { recorded: String },
    StaleGentlePi { recorded: Option<String> },
}

/// `pin` is `None` when it can't be read; then only gentle-pi is compared.
/// A non-semver `gentle_pi` (a checkout whose `package.json` can't be read)
/// never matches: without a version to compare, a recorded marker is not proof
/// of a setup, so it is `StaleGentlePi` and Companion setup shows Outdated.
pub fn marker_state(config: &Value, home_key: &str, pin: Option<&str>, gentle_pi: &str) -> Marker {
    let entry = &config["provisioned"][home_key];
    let (Some(gentle_ai), Some(at)) = (entry["gentleAi"].as_str(), entry["at"].as_str()) else {
        return Marker::Missing;
    };
    if pin.is_some_and(|pin| pin != gentle_ai) {
        return Marker::StalePin {
            recorded: gentle_ai.to_string(),
        };
    }
    let recorded = entry["gentlePi"].as_str().map(str::to_string);
    if parse_version(gentle_pi).is_none() {
        return Marker::StaleGentlePi { recorded };
    }
    match recorded.as_deref() {
        Some(v) if v == gentle_pi => Marker::Match { at: at.to_string() },
        _ => Marker::StaleGentlePi { recorded },
    }
}

fn package_version(root: &Path) -> Option<String> {
    read_json(&root.join("package.json"))?["version"]
        .as_str()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

/// Version to compare against `provisioned[<home>].gentlePi`: for a non-semver
/// launcher stamp (for example a cloned `main` checkout), prefer `package.json`'s
/// `version` when the package root is known; otherwise keep the raw stamp.
fn expected_gentle_pi(root: Option<&Path>, reported: &str) -> String {
    if parse_version(reported).is_none()
        && let Some(version) = root.and_then(package_version)
    {
        return version;
    }
    reported.to_string()
}

/// `export const INSTALLER_VERSION = "4.3.1";` → `4.3.1`.
pub fn installer_pin(source: &str) -> Option<String> {
    let re = regex::Regex::new(r#"INSTALLER_VERSION\s*=\s*["']([^"']+)["']"#).ok()?;
    Some(re.captures(source)?[1].to_string())
}

/// The gentle-ai pin of the installed gentle-pi (launcher `resolveSetupGentleAiPin`).
fn gentle_ai_pin(root: Option<&Path>) -> Option<String> {
    if let Ok(pin) = std::env::var("GENTLE_SHELL_GENTLE_AI_PIN")
        && !pin.is_empty()
    {
        return Some(pin);
    }
    let root = root?;
    if let Ok(source) =
        std::fs::read_to_string(root.join("scripts").join("gentle-ai-installer.mjs"))
        && let Some(pin) = installer_pin(&source)
    {
        return Some(pin);
    }
    std::fs::read_dir(root.join(".gentle-ai"))
        .ok()?
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_prefix('v')
                .map(str::to_string)
        })
        .max_by_key(|v| parse_version(v))
}

/// Node's `realpath` of the home (no `\\?\` prefix on Windows).
fn home_key(dir: &Path) -> String {
    dunce::canonicalize(dir)
        .unwrap_or_else(|_| dunce::simplified(dir).to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// `settings.json` `packages` lists `name` (string or `{source}` entries).
pub fn lists_package(agent: &Path, name: &str) -> bool {
    read_json(&agent.join("settings.json")).is_some_and(|settings| settings_list(&settings, name))
}

/// Whether a `settings.json` value's `packages` lists `name`.
pub fn settings_list(settings: &Value, name: &str) -> bool {
    settings["packages"].as_array().is_some_and(|packages| {
        packages
            .iter()
            .filter_map(|p| p.as_str().or(p["source"].as_str()))
            .any(|source| crate::features::settings::npm_name(source) == Some(name))
    })
}

pub fn check_setup(launcher: &Result<Launcher, String>, words: &Words) -> (Status, Fix) {
    let Some((launcher, version)) = launcher
        .as_ref()
        .ok()
        .and_then(|l| Some((l, l.version.as_ref()?)))
    else {
        return (Status::Missing(words.setup_needs_shell.clone()), Fix::Auto);
    };
    let home = version
        .home_dir
        .clone()
        .unwrap_or_else(|| pi_rpc::resolve_homes().agent);
    // `--link` homes are the user's own Pi home: setup runs but records nothing.
    if version.home_mode.as_deref() == Some("link") {
        return if lists_package(&home, "gentle-engram") {
            (
                Status::Ok(format!("{} {}", words.setup_linked, home.display())),
                Fix::None,
            )
        } else {
            (
                Status::Missing(format!("{} {}", home.display(), words.setup_isnt_set_up)),
                Fix::Auto,
            )
        };
    }
    let config = read_json(&pi_rpc::launcher_config_path()).unwrap_or(Value::Null);
    let root = pi_rpc::gentle_pi_root(&launcher.spec);
    let pin = gentle_ai_pin(root.as_deref());
    let expected = expected_gentle_pi(root.as_deref(), &version.gentle_shell);
    match marker_state(&config, &home_key(&home), pin.as_deref(), &expected) {
        Marker::Match { at } => (
            Status::Ok(format!(
                "Gentle AI {} {} {}",
                pin.as_deref().unwrap_or(&words.setup_companion),
                words.setup_set_up_at,
                at.get(..10).unwrap_or(&at)
            )),
            Fix::None,
        ),
        Marker::Missing => (Status::Missing(words.setup_not_yet.clone()), Fix::Auto),
        Marker::StalePin { recorded } => (
            Status::Outdated(format!(
                "{} {recorded}{} {}",
                words.setup_stale_pin,
                words.setup_now_pins,
                pin.unwrap_or_default()
            )),
            Fix::Auto,
        ),
        Marker::StaleGentlePi { recorded } => (
            Status::Outdated(format!(
                "{} {}; {} {}",
                words.setup_stale_gentle_pi,
                recorded.as_deref().unwrap_or(&words.setup_older_version),
                expected,
                words.setup_is_installed
            )),
            Fix::Auto,
        ),
    }
}

/// `gentle-shell setup` (non-interactive: stdin is closed); done once the
/// launcher recorded it.
pub fn run_setup(log: &Log, words: &Words) -> Result<(), String> {
    let spec = pi_rpc::resolve_backend(&user_home()).map_err(|e| format!("{e:#}"))?;
    log(words.setup_running.clone());
    run_logged(
        spec.launcher_command(["setup"]),
        "gentle-shell setup",
        log,
        words,
    )?;
    refresh_paths();
    match check_setup(&launcher(), words) {
        (Status::Ok(_), _) => Ok(()),
        (Status::Missing(why) | Status::Outdated(why) | Status::Failed(why), _) => {
            Err(format!("{} {why}", words.setup_not_recorded))
        }
    }
}

// ── Claude bridge ──────────────────────────────────────────────────────────

pub const BRIDGE: &str = "pi-claude-bridge";

/// The bridge's version when it is listed and installed in the home;
/// `Some(None)` when listed but its package is missing.
pub fn bridge_version(agent: &Path) -> Option<Option<String>> {
    if !lists_package(agent, BRIDGE) {
        return None;
    }
    let package = agent
        .join("npm")
        .join("node_modules")
        .join(BRIDGE)
        .join("package.json");
    Some(read_json(&package).map(|p| p["version"].as_str().unwrap_or("?").to_string()))
}

/// `claude auth status` → signed in?; `None` when Claude Code isn't installed
/// or doesn't answer.
pub fn claude_signed_in(claude: &Path) -> Option<bool> {
    let (_, out) = capture(claude, &["auth", "status"])?;
    let value: Value = serde_json::from_str(out.trim()).ok()?;
    Some(value["loggedIn"] == true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct BrokenLauncher {
        dir: PathBuf,
        path: PathBuf,
    }

    impl BrokenLauncher {
        fn new() -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir()
                .join(format!("gs-failed-launcher-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join(if cfg!(windows) {
                "gentle-shell.cmd"
            } else {
                "gentle-shell"
            });
            let script = if cfg!(windows) {
                "@echo off\r\nrem gentle-shell bundled launcher (generated; do not edit)\r\necho gentle-shell: no active Gentle Shell version; run the Gentle Shell installer again. 1>&2\r\nexit /b 1\r\n"
            } else {
                "#!/bin/sh\n# gentle-shell bundled launcher (generated; do not edit)\necho 'gentle-shell: no active Gentle Shell version; run the Gentle Shell installer again.' >&2\nexit 1\n"
            };
            std::fs::write(&path, script).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            Self { dir, path }
        }

        fn launcher(&self) -> Launcher {
            Launcher {
                spec: pi_rpc::LaunchSpec {
                    program: self.path.clone(),
                    args: Vec::new(),
                    cwd: self.dir.clone(),
                    env: Vec::new(),
                    launcher: self.path.clone(),
                    bundled: None,
                },
                version: None,
            }
        }
    }

    impl Drop for BrokenLauncher {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn failed_launcher_status_shows_the_real_error() {
        let broken = BrokenLauncher::new();
        assert_eq!(
            check_gentle_shell(&Ok(broken.launcher()), &Words::english()),
            (
                Status::Failed(format!(
                    "gentle-shell: no active Gentle Shell version; run the Gentle Shell installer again. ({})",
                    broken.path.display()
                )),
                Fix::Auto
            )
        );
    }

    #[test]
    fn retry_of_a_broken_bundled_launcher_refuses_npm_and_preserves_profiles() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let broken = BrokenLauncher::new();
        let profiles = broken.dir.join("profiles.json");
        std::fs::write(&profiles, "existing profiles").unwrap();
        let log_count = AtomicUsize::new(0);
        let log = |_: String| {
            log_count.fetch_add(1, Ordering::Relaxed);
        };
        assert_eq!(
            install_found(Some(broken.launcher()), &log, &Words::english()),
            Err(format!(
                "gentle-shell: no active Gentle Shell version; run the Gentle Shell installer again. ({})\nNo second gentle-pi copy was installed.",
                broken.path.display()
            ))
        );
        assert_eq!(log_count.load(Ordering::Relaxed), 0);
        assert_eq!(std::fs::read(&profiles).unwrap(), b"existing profiles");
    }

    #[test]
    fn retry_of_a_broken_pnpm_launcher_refuses_npm_and_preserves_profiles() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = TempDir::new("gs-pnpm-retry");
        let prefix = dir.path.join("npm-prefix");
        std::fs::create_dir_all(prefix_bin(&prefix, cfg!(windows))).unwrap();
        let npm = fake_npm(&dir.path.join("fake-npm"), &prefix);
        let launcher_path = dir.path.join("pnpm").join("bin").join(if cfg!(windows) {
            "gentle-shell.cmd"
        } else {
            "gentle-shell"
        });
        write_broken_launcher(&launcher_path);
        let launcher = Launcher {
            spec: pi_rpc::LaunchSpec {
                program: launcher_path.clone(),
                args: Vec::new(),
                cwd: dir.path.clone(),
                env: Vec::new(),
                launcher: launcher_path.clone(),
                bundled: None,
            },
            version: None,
        };
        let profiles = dir.path.join("profiles.json");
        std::fs::write(&profiles, "existing profiles").unwrap();
        let log_count = AtomicUsize::new(0);
        let log = |_: String| {
            log_count.fetch_add(1, Ordering::Relaxed);
        };
        assert_eq!(
            install_found_with(Some(launcher), &log, &Words::english(), true, || {
                Some(npm.clone())
            }),
            Err(format!(
                "gentle-shell: no active Gentle Shell version; run the Gentle Shell installer again. ({})\nNo second gentle-pi copy was installed.",
                launcher_path.display()
            ))
        );
        assert_eq!(log_count.load(Ordering::Relaxed), 0);
        assert_eq!(std::fs::read(&profiles).unwrap(), b"existing profiles");
    }

    #[test]
    fn install_uses_the_destination_decided_in_the_check() {
        let dir = TempDir::new("gs-npm-destination");
        let first = dir.path.join("first-prefix");
        let later = dir.path.join("later-prefix");
        std::fs::create_dir_all(prefix_bin(&first, cfg!(windows))).unwrap();
        std::fs::create_dir_all(prefix_bin(&later, cfg!(windows))).unwrap();
        let npm_dir = dir.path.join("fake-npm");
        let npm = scripted_npm(&npm_dir, &first, &later);
        let launcher_path = prefix_bin(&first, cfg!(windows)).join(if cfg!(windows) {
            "gentle-shell.cmd"
        } else {
            "gentle-shell"
        });
        write_broken_launcher(&launcher_path);
        let launcher = Launcher {
            spec: pi_rpc::LaunchSpec {
                program: launcher_path.clone(),
                args: Vec::new(),
                cwd: dir.path.clone(),
                env: Vec::new(),
                launcher: launcher_path,
                bundled: None,
            },
            version: None,
        };
        let words = Words::english();
        let decision =
            installation_action_with(Some(&launcher), &words, true, || Some(npm.clone())).unwrap();
        let InstallDecision {
            action,
            npm: npm_plan,
        } = decision;
        let prefix = match action {
            gentle_core::setup::InstallAction::Npm { prefix } => prefix,
            other => panic!("expected an npm install, got {other:?}"),
        };
        assert_eq!(prefix.as_deref(), Some(first.as_path()));
        let log = |_: String| {};
        let result = npm_install(prefix, npm_plan, &log, &words);
        let error = result.unwrap_err();
        assert!(
            error.starts_with("npm install -g gentle-pi"),
            "expected the install to run with the first destination, got: {error}"
        );
        let args = std::fs::read_to_string(npm_dir.join("args.log")).unwrap_or_default();
        assert!(
            args.contains("--prefix") && args.contains(&first.display().to_string()),
            "install command did not carry the first destination: {args:?}"
        );
        let queries = std::fs::read_to_string(npm_dir.join("queries.log")).unwrap_or_default();
        assert_eq!(queries.lines().count(), 1, "{queries:?}");
    }

    #[test]
    fn working_launcher_keeps_its_existing_status() {
        let spec = pi_rpc::LaunchSpec {
            program: PathBuf::from("nonexistent-gentle-shell"),
            args: Vec::new(),
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            launcher: PathBuf::from("nonexistent-gentle-shell"),
            bundled: None,
        };
        let version = parse_launcher_version("gentle-shell 4.8.0\npi 1.5.2\n").unwrap();
        assert_eq!(
            check_gentle_shell(
                &Ok(Launcher {
                    spec,
                    version: Some(version)
                }),
                &Words::english()
            ),
            (
                Status::Ok("gentle-shell 4.8.0 · pi 1.5.2".into()),
                Fix::None
            )
        );
    }

    #[test]
    fn installation_keeps_npm_fallback_and_upgrade_threshold() {
        use gentle_core::setup::InstallAction;
        let words = Words::english();
        let dir = TempDir::new("gs-install-action");
        let prefix = dir.path.join("npm-prefix");
        let bin = prefix_bin(&prefix, cfg!(windows));
        std::fs::create_dir_all(&bin).unwrap();
        let npm = fake_npm(&prefix, &prefix);
        let resolved = || InstallDecision {
            action: InstallAction::Npm {
                prefix: Some(prefix.clone()),
            },
            npm: Some(NpmPlan {
                npm: npm.clone(),
                destination: Some(NpmDestination::Global(prefix.clone())),
                global_known: true,
            }),
        };

        // Without a launcher, npm installs into the resolved destination.
        assert_eq!(
            installation_action_with(None, &words, true, || Some(npm.clone())),
            Ok(resolved())
        );
        assert_eq!(
            installation_action_with(None, &words, true, || None),
            Ok(InstallDecision {
                action: InstallAction::Npm { prefix: None },
                npm: None,
            })
        );

        let npm_launcher = bin.join(if cfg!(windows) {
            "gentle-shell.cmd"
        } else {
            "gentle-shell"
        });
        write_broken_launcher(&npm_launcher);
        let mut launcher = Launcher {
            spec: pi_rpc::LaunchSpec {
                program: npm_launcher.clone(),
                args: Vec::new(),
                cwd: dir.path.clone(),
                env: Vec::new(),
                launcher: npm_launcher,
                bundled: None,
            },
            version: None,
        };
        assert_eq!(
            installation_action_with(Some(&launcher), &words, true, || Some(npm.clone())),
            Ok(resolved())
        );

        // An unprotected launcher outside npm's prefix refuses instead of
        // installing a second copy.
        let pnpm_bin = dir.path.join("pnpm").join("bin");
        let pnpm_launcher = pnpm_bin.join(if cfg!(windows) {
            "gentle-shell.cmd"
        } else {
            "gentle-shell"
        });
        write_broken_launcher(&pnpm_launcher);
        launcher.spec.program = pnpm_launcher.clone();
        launcher.spec.launcher = pnpm_launcher.clone();
        let refused = format!(
            "gentle-shell: no active Gentle Shell version; run the Gentle Shell installer again. ({})\nNo second gentle-pi copy was installed.",
            pnpm_launcher.display()
        );
        assert_eq!(
            installation_action_with(Some(&launcher), &words, true, || Some(npm.clone())),
            Err(refused.clone())
        );
        // Without npm the fact can't be known; refusing is the safe side.
        assert_eq!(
            installation_action_with(Some(&launcher), &words, true, || None),
            Err(refused)
        );

        // A working old launcher is replaced with npm into the same resolved
        // destination.
        launcher.version = parse_launcher_version("gentle-shell 4.0.9\n");
        assert_eq!(
            installation_action_with(Some(&launcher), &words, true, || Some(npm.clone())),
            Ok(resolved())
        );
        // Newer working launchers keep their upgrade without asking npm.
        for version in ["4.1.0", "4.8.0", "4.8.0-main.3dc902975591"] {
            launcher.version = parse_launcher_version(&format!("gentle-shell {version}\n"));
            assert_eq!(
                installation_action_with(Some(&launcher), &words, true, || {
                    panic!("npm is not asked for an upgrade")
                })
                .unwrap()
                .action,
                InstallAction::Upgrade,
                "{version}"
            );
        }
    }

    #[test]
    fn reads_launcher_versions() {
        let v = parse_launcher_version(
            "gentle-shell 4.6.0\npi 1.5.0\nhome isolated /Users/me/.gentle-shell/agent\n",
        )
        .unwrap();
        assert_eq!(v.gentle_shell, "4.6.0");
        assert_eq!(v.pi, PiVersion::Found("1.5.0".into()));
        assert_eq!(v.home_mode.as_deref(), Some("isolated"));
        assert_eq!(
            v.home_dir,
            Some(PathBuf::from("/Users/me/.gentle-shell/agent"))
        );
        let none = parse_launcher_version("gentle-shell 4.6.0\npi not found\n").unwrap();
        assert_eq!(none.pi, PiVersion::NotFound);
        let omitted =
            parse_launcher_version("gentle-shell main - 43ea696fc - 10_Dec_2026\n").unwrap();
        assert_eq!(omitted.pi, PiVersion::Omitted);
        assert_eq!(parse_launcher_version(""), None);
    }

    #[test]
    fn flags_a_gentle_shell_without_gentle_desktop() {
        let words = Words::english();
        let status = |text: &str| launcher_status(&parse_launcher_version(text).unwrap(), &words);
        // Issue #62: a main build from before Gentle Desktop chats, but
        // every tab warns; the setup screen must say so too.
        assert_eq!(
            status("gentle-shell 4.7.0-main.ce3ae68fd64e\npi 1.5.2\n"),
            (
                Status::Outdated(
                    "gentle-shell 4.7.0-main.ce3ae68fd64e — needs 4.8.0 or newer for Gentle Desktop"
                        .into()
                ),
                Fix::Auto
            )
        );
        for ready in ["4.8.0", "4.8.0-main.3dc902975591", "4.10.2"] {
            assert!(
                matches!(
                    status(&format!("gentle-shell {ready}\npi 1.5.2\n")),
                    (Status::Ok(_), Fix::None)
                ),
                "{ready}"
            );
        }
        // A version that doesn't parse is not called outdated; Pi still is.
        assert!(matches!(
            status("gentle-shell dev\npi 1.5.2\n"),
            (Status::Ok(_), _)
        ));
        assert!(matches!(
            status("gentle-shell 4.8.0\npi 1.1.0\n"),
            (Status::Outdated(why), _) if why.starts_with("pi 1.1.0")
        ));
    }

    #[test]
    fn matches_the_provisioned_marker() {
        let config = json!({"provisioned": {"/h": {"gentleAi": "4.3.1", "gentlePi": "4.6.0", "at": "2026-11-06T17:08:31.806Z"}}});
        assert_eq!(
            marker_state(&config, "/h", Some("4.3.1"), "4.6.0"),
            Marker::Match {
                at: "2026-11-06T17:08:31.806Z".into()
            }
        );
        assert_eq!(
            marker_state(&config, "/h", Some("4.3.1"), "4.7.0"),
            Marker::StaleGentlePi {
                recorded: Some("4.6.0".into())
            }
        );
        assert_eq!(
            marker_state(&config, "/h", Some("4.4.0"), "4.6.0"),
            Marker::StalePin {
                recorded: "4.3.1".into()
            }
        );
        assert_eq!(
            marker_state(&config, "/other", Some("4.3.1"), "4.6.0"),
            Marker::Missing
        );
        assert_eq!(
            marker_state(&Value::Null, "/h", Some("4.3.1"), "4.6.0"),
            Marker::Missing
        );
        let old = json!({"provisioned": {"/h": {"gentleAi": "4.3.1", "at": "x"}}});
        assert_eq!(
            marker_state(&old, "/h", Some("4.3.1"), "4.6.0"),
            Marker::StaleGentlePi { recorded: None }
        );
        assert!(matches!(
            marker_state(&config, "/h", None, "4.6.0"),
            Marker::Match { .. }
        ));
    }

    #[test]
    fn omitted_pi_line_is_distinguished_from_explicit_not_found() {
        let words = Words::english();
        let omitted =
            parse_launcher_version("gentle-shell main - 43ea696fc - 10_Dec_2026\n").unwrap();
        let explicit_missing =
            parse_launcher_version("gentle-shell 4.6.0\npi not found\n").unwrap();
        assert_ne!(omitted.pi, explicit_missing.pi);

        // Omitted `pi ` falls back to PATH `pi --version` and enforces MIN_PI.
        let resolved = resolve_omitted_pi(omitted.clone(), || Some("1.10.0".into()));
        assert_eq!(
            launcher_status(&resolved, &words),
            (
                Status::Ok("gentle-shell main - 43ea696fc - 10_Dec_2026 · pi 1.10.0".into()),
                Fix::None
            )
        );
        let old_pi = resolve_omitted_pi(omitted.clone(), || Some("1.1.0".into()));
        assert!(matches!(
            launcher_status(&old_pi, &words),
            (Status::Outdated(why), Fix::Auto) if why.starts_with("pi 1.1.0")
        ));
        let missing_on_path = resolve_omitted_pi(omitted, || None);
        assert_eq!(
            launcher_status(&missing_on_path, &words),
            (Status::Failed(words.shell_no_pi.clone()), Fix::Auto)
        );

        // Explicit `pi not found` must never consult PATH.
        let untouched = resolve_omitted_pi(explicit_missing, || {
            panic!("PATH pi must not override explicit `pi not found`")
        });
        assert_eq!(
            launcher_status(&untouched, &words),
            (Status::Failed(words.shell_no_pi.clone()), Fix::Auto)
        );
    }

    #[test]
    fn parses_pi_cli_version_output() {
        assert_eq!(parse_pi_cli_version("1.10.0\n").as_deref(), Some("1.10.0"));
        assert_eq!(parse_pi_cli_version("v1.10.0\n").as_deref(), Some("1.10.0"));
        assert_eq!(
            parse_pi_cli_version("pi 1.10.0\n").as_deref(),
            Some("1.10.0")
        );
        assert_eq!(
            parse_pi_cli_version("2026-12-10 notice\n1.1.0\n").as_deref(),
            Some("1.1.0")
        );
        assert_eq!(parse_pi_cli_version("error: missing\n"), None);
        assert_eq!(
            parse_pi_cli_version("node v20.1.0 warning\n1.10.0\n"),
            Some("1.10.0".into())
        );
        assert_eq!(parse_pi_cli_version("node v20.1.0 warning\n"), None);
    }

    /// A temporary directory removed when the test ends, even after a failed assert.
    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!("{label}-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    /// A fake npm executable whose `prefix -g` prints `prefix`.
    fn fake_npm(dir: &Path, prefix: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let script = if cfg!(windows) {
            format!("@echo off\r\necho {}\r\n", prefix.display())
        } else {
            format!("#!/bin/sh\nprintf '%s\\n' '{}'\n", prefix.display())
        };
        let path = dir.join(if cfg!(windows) { "npm.cmd" } else { "npm" });
        std::fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    /// A fake npm whose `prefix -g` prints `first` the first time and
    /// `later` after that; every query is appended to `queries.log` in
    /// `dir`, and an install writes its arguments to `args.log` there and
    /// fails.
    fn scripted_npm(dir: &Path, first: &Path, later: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let script = if cfg!(windows) {
            format!(
                "@echo off\r\nsetlocal\r\nset \"HERE=%~dp0\"\r\nif \"%1\"==\"prefix\" goto prefix\r\n> \"%HERE%args.log\" echo %*\r\nexit /b 1\r\n:prefix\r\n>> \"%HERE%queries.log\" echo prefix\r\nif exist \"%HERE%asked\" goto later\r\n> \"%HERE%asked\" echo 1\r\necho {}\r\nexit /b 0\r\n:later\r\necho {}\r\nexit /b 0\r\n",
                first.display(),
                later.display()
            )
        } else {
            format!(
                "#!/bin/sh\nhere=${{0%/*}}\nif [ \"$1\" = \"prefix\" ]; then\n  printf 'prefix\\n' >> \"$here/queries.log\"\n  if [ -e \"$here/asked\" ]; then\n    printf '%s\\n' '{later}'\n  else\n    : > \"$here/asked\"\n    printf '%s\\n' '{first}'\n  fi\n  exit 0\nfi\nprintf '%s\\n' \"$@\" > \"$here/args.log\"\nexit 1\n",
                first = first.display(),
                later = later.display()
            )
        };
        let path = dir.join(if cfg!(windows) { "npm.cmd" } else { "npm" });
        std::fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    /// A broken launcher script outside any managed install.
    fn write_broken_launcher(path: &Path) {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).unwrap();
        }
        let script = if cfg!(windows) {
            "@echo off\r\necho gentle-shell: no active Gentle Shell version; run the Gentle Shell installer again. 1>&2\r\nexit /b 1\r\n"
        } else {
            "#!/bin/sh\necho 'gentle-shell: no active Gentle Shell version; run the Gentle Shell installer again.' >&2\nexit 1\n"
        };
        std::fs::write(path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn expected_gentle_pi_prefers_package_version_for_non_semver_checkout() {
        let dir = TempDir::new("gs-pkg-ver");
        std::fs::write(
            dir.path.join("package.json"),
            r#"{"name":"gentle-pi","version":"5.3.0"}"#,
        )
        .unwrap();

        assert_eq!(
            expected_gentle_pi(Some(&dir.path), "main - 43ea696fc - 10_Dec_2026"),
            "5.3.0"
        );
        assert_eq!(expected_gentle_pi(Some(&dir.path), "5.4.0"), "5.4.0");
        assert_eq!(
            expected_gentle_pi(None, "main - 43ea696fc - 10_Dec_2026"),
            "main - 43ea696fc - 10_Dec_2026"
        );
    }

    #[test]
    fn non_semver_stamp_without_package_version_never_matches_the_marker() {
        let config = json!({"provisioned": {"/h": {"gentleAi": "5.3.0", "gentlePi": "5.3.0", "at": "2026-12-10T17:41:08.880Z"}}});
        let stale = Marker::StaleGentlePi {
            recorded: Some("5.3.0".into()),
        };
        assert_eq!(
            marker_state(&config, "/h", None, "main - 43ea696fc - 10_Dec_2026"),
            stale
        );
        assert_eq!(marker_state(&config, "/h", None, "dev"), stale);
        let other = json!({"provisioned": {"/h": {"gentleAi": "5.3.0", "gentlePi": "4.0.0", "at": "2026-12-10T17:41:08.880Z"}}});
        assert_eq!(
            marker_state(&other, "/h", None, "main - 43ea696fc - 10_Dec_2026"),
            Marker::StaleGentlePi {
                recorded: Some("4.0.0".into())
            }
        );
        // Even a marker that records the stamp itself: there is no version to compare.
        let same_stamp = json!({"provisioned": {"/h": {"gentleAi": "5.3.0", "gentlePi": "main - 43ea696fc - 10_Dec_2026", "at": "2026-12-10T17:41:08.880Z"}}});
        assert_eq!(
            marker_state(&same_stamp, "/h", None, "main - 43ea696fc - 10_Dec_2026"),
            Marker::StaleGentlePi {
                recorded: Some("main - 43ea696fc - 10_Dec_2026".into())
            }
        );
        assert_eq!(
            marker_state(
                &config,
                "/h",
                Some("5.4.0"),
                "main - 43ea696fc - 10_Dec_2026"
            ),
            Marker::StalePin {
                recorded: "5.3.0".into()
            }
        );
        assert_eq!(
            marker_state(&Value::Null, "/h", None, "main - 43ea696fc - 10_Dec_2026"),
            Marker::Missing
        );
        let no_pi =
            json!({"provisioned": {"/h": {"gentleAi": "5.3.0", "at": "2026-12-10T17:41:08.880Z"}}});
        assert_eq!(
            marker_state(&no_pi, "/h", None, "main - 43ea696fc - 10_Dec_2026"),
            Marker::StaleGentlePi { recorded: None }
        );
        let empty_pi = json!({"provisioned": {"/h": {"gentleAi": "5.3.0", "gentlePi": "   ", "at": "2026-12-10T17:41:08.880Z"}}});
        assert_eq!(
            marker_state(&empty_pi, "/h", None, "main - 43ea696fc - 10_Dec_2026"),
            Marker::StaleGentlePi {
                recorded: Some("   ".into())
            }
        );
    }

    #[test]
    fn source_checkout_launcher_refuses_npm_install() {
        let words = Words::english();
        let path = PathBuf::from("/local/bin/gentle-shell");
        for version in ["main - 43ea696fc - 10_Dec_2026", "dev"] {
            let launcher = Launcher {
                spec: pi_rpc::LaunchSpec {
                    program: path.clone(),
                    args: Vec::new(),
                    cwd: std::env::temp_dir(),
                    env: Vec::new(),
                    launcher: path.clone(),
                    bundled: None,
                },
                version: parse_launcher_version(&format!("gentle-shell {version}\n")),
            };
            assert_eq!(
                installation_action_with(Some(&launcher), &words, true, || {
                    panic!("npm is not asked when refusing")
                }),
                Err(format!(
                    "{} is a local checkout with no release version; update it directly instead.\nNo second gentle-pi copy was installed.",
                    path.display()
                )),
                "{version}"
            );
        }
    }

    #[test]
    fn reads_the_installer_pin() {
        assert_eq!(
            installer_pin("// x\nexport const INSTALLER_VERSION = \"4.3.1\";\n").as_deref(),
            Some("4.3.1")
        );
        assert_eq!(installer_pin("const OTHER = '1';"), None);
    }

    #[test]
    fn broken_launcher_is_refused_when_npm_prefix_query_fails() {
        let dir = TempDir::new("gs-prefix-fail");
        let prefix = dir.path.join("toolchain").join("npm-global");
        let bin = prefix_bin(&prefix, cfg!(windows));
        std::fs::create_dir_all(&bin).unwrap();
        let launcher = bin.join(if cfg!(windows) {
            "gentle-shell.cmd"
        } else {
            "gentle-shell"
        });
        write_broken_launcher(&launcher);
        let plan = NpmPlan {
            npm: dir.path.join("npm"),
            destination: Some(NpmDestination::User(prefix.clone())),
            global_known: false,
        };
        assert!(
            !npm_repairs(&launcher, &plan),
            "a failed npm prefix query must not approve repairing a broken launcher"
        );
        let known = NpmPlan {
            global_known: true,
            ..plan
        };
        assert!(npm_repairs(&launcher, &known));
    }

    #[test]
    fn npm_repair_requires_the_local_backend() {
        use gentle_core::setup::InstallAction;

        let words = Words::english();
        let dir = TempDir::new("gs-npm-local");
        let prefix = dir.path.join("npm-prefix");
        let bin = prefix_bin(&prefix, cfg!(windows));
        std::fs::create_dir_all(&bin).unwrap();
        let npm = fake_npm(&dir.path.join("fake-npm"), &prefix);
        let launcher_path = bin.join(if cfg!(windows) {
            "gentle-shell.cmd"
        } else {
            "gentle-shell"
        });
        write_broken_launcher(&launcher_path);
        let launcher = Launcher {
            spec: pi_rpc::LaunchSpec {
                program: launcher_path.clone(),
                args: Vec::new(),
                cwd: dir.path.clone(),
                env: Vec::new(),
                launcher: launcher_path.clone(),
                bundled: None,
            },
            version: None,
        };

        // With the Local backend, npm repairs its own global copy.
        let decision =
            installation_action_with(Some(&launcher), &words, true, || Some(npm.clone())).unwrap();
        assert!(matches!(decision.action, InstallAction::Npm { .. }));

        // With another backend the launcher was probed there while npm runs on
        // this computer: a broken launcher is refused, never approved.
        assert_eq!(
            installation_action_with(Some(&launcher), &words, false, || Some(npm.clone())),
            Err(format!(
                "gentle-shell: no active Gentle Shell version; run the Gentle Shell installer again. ({})\nNo second gentle-pi copy was installed.",
                launcher_path.display()
            ))
        );

        // An absent launcher keeps its npm fallback regardless of backend.
        assert!(matches!(
            installation_action_with(None, &words, false, || Some(npm.clone()))
                .unwrap()
                .action,
            InstallAction::Npm { .. }
        ));
    }

    #[test]
    fn npm_repair_requires_npm_launcher_name_in_destination_bin() {
        let dir = TempDir::new("gs-npm-name");
        let prefix = dir.path.join("npm-prefix");
        let bin = prefix_bin(&prefix, cfg!(windows));
        std::fs::create_dir_all(&bin).unwrap();
        let destination = NpmDestination::Global(prefix.clone());
        let plan = NpmPlan {
            npm: dir.path.join("npm"),
            destination: Some(destination.clone()),
            global_known: true,
        };
        let proper = bin.join(if cfg!(windows) {
            "gentle-shell.cmd"
        } else {
            "gentle-shell"
        });
        write_broken_launcher(&proper);
        assert!(npm_install_replaces(&proper, &destination));
        assert!(npm_repairs(&proper, &plan));

        let wrong = bin.join(if cfg!(windows) { "my-gs.cmd" } else { "my-gs" });
        write_broken_launcher(&wrong);
        assert!(!npm_install_replaces(&wrong, &destination));
        assert!(!npm_repairs(&wrong, &plan));

        #[cfg(windows)]
        for name in [
            "gentle-shell",
            "gentle-shell.cmd",
            "gentle-shell.ps1",
            "GENTLE-SHELL.CMD",
        ] {
            let path = bin.join(name);
            assert!(npm_install_replaces(&path, &destination), "{name}");
        }
    }

    #[test]
    fn decides_the_npm_prefix() {
        let user = Path::new("/data/toolchain/npm-global");
        let managed = Path::new("/data/toolchain/node");
        let global = PathBuf::from("/usr/local");
        // The managed Node's own global prefix is used even when it looks
        // unwritable.
        assert_eq!(
            choose_prefix(
                &managed.join("bin/npm"),
                Some(managed),
                Some(global.clone()),
                false,
                Some(user)
            ),
            Some(NpmDestination::Global(global.clone()))
        );
        // A writable global prefix is used without falling back to the app's.
        assert_eq!(
            choose_prefix(
                Path::new("/opt/homebrew/bin/npm"),
                Some(managed),
                Some(global.clone()),
                true,
                Some(user)
            ),
            Some(NpmDestination::Global(global.clone()))
        );
        // Otherwise the app's user prefix is used.
        assert_eq!(
            choose_prefix(
                Path::new("/usr/bin/npm"),
                Some(managed),
                Some(global.clone()),
                false,
                Some(user)
            ),
            Some(NpmDestination::User(user.to_path_buf()))
        );
        // Without a toolchain user prefix, the global answer is still used
        // when npm reported one.
        assert_eq!(
            choose_prefix(
                Path::new("/usr/bin/npm"),
                None,
                Some(global.clone()),
                false,
                None
            ),
            Some(NpmDestination::Global(global))
        );
        assert_eq!(
            choose_prefix(Path::new("/usr/bin/npm"), None, None, false, None),
            None
        );
    }
}
