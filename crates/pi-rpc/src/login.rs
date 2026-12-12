//! Provider sign-in without a terminal. Pi has no RPC login command, so this
//! drives Pi's own `ModelRuntime.login` through a small Node helper
//! (`login-helper.mjs`) that speaks JSONL, and which writes `auth.json` itself.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context as _, Result, anyhow};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::home::{Homes, gentle_pi_root, home_dir, pi_package};
use crate::launch::{LaunchSpec, child_path, resolve_node};
use crate::remote::relay;

const SCRIPT: &str = include_str!("login-helper.mjs");

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ProviderInfo {
    pub id: String,
    pub name: String,
    /// Where the provider's requests go, as its runtime config says
    /// (`baseUrl`); `None` when it has none.
    #[serde(rename = "baseUrl")]
    pub base_url: Option<String>,
    pub configured: bool,
    pub source: Option<String>,
    pub oauth: Option<OAuthInfo>,
    #[serde(rename = "apiKey")]
    pub api_key: Option<ApiKeyInfo>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct OAuthInfo {
    pub label: String,
    pub subscription: bool,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ApiKeyInfo {
    pub interactive: bool,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct PromptOption {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuthPrompt {
    Text {
        message: String,
        placeholder: Option<String>,
    },
    Secret {
        message: String,
        placeholder: Option<String>,
    },
    Select {
        message: String,
        options: Vec<PromptOption>,
    },
    ManualCode {
        message: String,
        placeholder: Option<String>,
    },
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuthEvent {
    Info {
        message: String,
    },
    AuthUrl {
        url: String,
        instructions: Option<String>,
    },
    DeviceCode {
        #[serde(rename = "userCode")]
        user_code: String,
        #[serde(rename = "verificationUri")]
        verification_uri: String,
    },
    Progress {
        message: String,
    },
    #[serde(other)]
    Other,
}

/// One request to the helper, as `login-helper.mjs` reads it.
#[derive(Clone, PartialEq, Eq)]
pub enum LoginRequest {
    /// The providers, answered `providers`.
    List,
    /// Sign in to `provider`, with an account (`oauth`) or an API key.
    Login { provider: String, oauth: bool },
    /// Remove `provider`'s stored credentials.
    Logout { provider: String },
    /// The answer to prompt `id` (an API key, a code, a choice).
    Answer { id: u64, value: String },
    /// Prompt `id` goes unanswered: the sign-in it belongs to fails.
    CancelPrompt { id: u64 },
    /// Stop the sign-in in progress.
    Cancel,
}

impl LoginRequest {
    /// As the helper reads it, one JSON line.
    pub fn to_json(&self) -> Value {
        match self {
            Self::List => json!({"type": "list"}),
            Self::Login { provider, oauth } => {
                json!({"type": "login", "provider": provider, "authType": if *oauth { "oauth" } else { "api_key" }})
            }
            Self::Logout { provider } => json!({"type": "logout", "provider": provider}),
            Self::Answer { id, value } => json!({"type": "response", "id": id, "value": value}),
            Self::CancelPrompt { id } => json!({"type": "cancel_prompt", "id": id}),
            Self::Cancel => json!({"type": "cancel"}),
        }
    }
}

/// Never an answer's value: it may be an API key or a code.
impl std::fmt::Debug for LoginRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::List => write!(f, "List"),
            Self::Login { provider, oauth } => write!(f, "Login({provider}, oauth: {oauth})"),
            Self::Logout { provider } => write!(f, "Logout({provider})"),
            Self::Answer { id, .. } => write!(f, "Answer({id})"),
            Self::CancelPrompt { id } => write!(f, "CancelPrompt({id})"),
            Self::Cancel => write!(f, "Cancel"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LoginMessage {
    Ready,
    Providers(Vec<ProviderInfo>),
    Prompt { id: u64, prompt: AuthPrompt },
    PromptDismissed(u64),
    Event(AuthEvent),
    Done,
    Error(String),
    Exited,
}

fn parse(line: &str) -> Option<LoginMessage> {
    parse_message(&serde_json::from_str(line).ok()?)
}

/// One of the helper's messages, as it wrote it (a line of its output, or
/// one relayed from another machine's helper); `None` for anything else.
pub fn parse_message(value: &Value) -> Option<LoginMessage> {
    Some(match value["type"].as_str()? {
        "ready" => LoginMessage::Ready,
        "providers" => {
            LoginMessage::Providers(serde_json::from_value(value["providers"].clone()).ok()?)
        }
        "prompt" => LoginMessage::Prompt {
            id: value["id"].as_u64()?,
            prompt: serde_json::from_value(value["prompt"].clone()).ok()?,
        },
        "prompt_dismissed" => LoginMessage::PromptDismissed(value["id"].as_u64()?),
        "event" => LoginMessage::Event(serde_json::from_value(value["event"].clone()).ok()?),
        "done" => LoginMessage::Done,
        "error" => LoginMessage::Error(
            value["message"]
                .as_str()
                .unwrap_or("Sign-in failed")
                .to_string(),
        ),
        _ => return None,
    })
}

/// The helper's arguments: the script, the Pi package, and — when the launch
/// knows it — the gentle-pi package, which publishes the providers the helper
/// registers ([`gentle_pi_root`], `runtime/provider-configs.mjs`). Without it
/// the helper signs in exactly as it did before.
fn helper_args(script: &Path, package: &Path, gentle_pi: Option<&Path>) -> Vec<OsString> {
    let mut args = vec![
        script.as_os_str().to_owned(),
        package.as_os_str().to_owned(),
    ];
    args.extend(gentle_pi.map(|root| root.as_os_str().to_owned()));
    args
}

pub struct LoginHelper {
    stdin: Mutex<Option<ChildStdin>>,
    child: Arc<Mutex<Child>>,
}

impl LoginHelper {
    /// Start the helper for `spec`'s Gentle Shell, on `homes`' `auth.json`:
    /// its messages, and [`LoginMessage::Exited`] once it ends.
    pub fn spawn(
        spec: &LaunchSpec,
        homes: &Homes,
    ) -> Result<(Self, async_channel::Receiver<LoginMessage>)> {
        let (helper, stdout) = Self::start(spec, homes)?;
        let (tx, rx) = async_channel::unbounded();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Some(message) = parse(&line)
                    && tx.send_blocking(message).is_err()
                {
                    return;
                }
            }
            let _ = tx.send_blocking(LoginMessage::Exited);
        });
        Ok((helper, rx))
    }

    /// [`Self::spawn`], for a server that relays the helper to another
    /// machine (`pi_rpc::remote::relay`'s `login_message`): its messages as
    /// it wrote them, only the ones [`parse_message`] knows, a line longer
    /// than [`relay::LOGIN_LINE_LIMIT`] skipped. The channel closes once it
    /// ends.
    pub fn spawn_relayed(
        spec: &LaunchSpec,
        homes: &Homes,
    ) -> Result<(Self, async_channel::Receiver<Value>)> {
        let (helper, stdout) = Self::start(spec, homes)?;
        let (tx, rx) = async_channel::unbounded();
        std::thread::spawn(move || {
            read_lines(
                stdout,
                relay::LOGIN_LINE_LIMIT,
                |line| match serde_json::from_slice::<Value>(line) {
                    Ok(message) if parse_message(&message).is_some() => {
                        tx.send_blocking(message).is_ok()
                    }
                    _ => true,
                },
            );
        });
        Ok((helper, rx))
    }

    fn start(spec: &LaunchSpec, homes: &Homes) -> Result<(Self, ChildStdout)> {
        let package = pi_package(spec)?;
        // A Shell without a locatable gentle-pi package keeps the providers it
        // already had: the helper treats the argument as optional.
        let gentle_pi = gentle_pi_root(spec);
        // A self-contained or managed install runs its own Node; the PATH may have none.
        let node = match &spec.bundled {
            Some(bundled) => bundled.node.clone(),
            None => resolve_node(&spec.cwd)?,
        };
        let script = prepare_script(&script_dir())?;
        let mut command = crate::command(node);
        command
            .args(helper_args(&script, &package, gentle_pi.as_deref()))
            .current_dir(&spec.cwd)
            .env("PI_CODING_AGENT_DIR", &homes.agent)
            .env("PATH", child_path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command
            .spawn()
            .context("failed to start the sign-in helper")?;
        crate::job::contain(&child);
        let stdin = child.stdin.take().context("helper stdin")?;
        let stdout = child.stdout.take().context("helper stdout")?;
        Ok((
            Self {
                stdin: Mutex::new(Some(stdin)),
                child: Arc::new(Mutex::new(child)),
            },
            stdout,
        ))
    }

    fn send(&self, value: Value) -> Result<()> {
        let mut guard = self.stdin.lock().unwrap();
        let stdin = guard
            .as_mut()
            .ok_or_else(|| anyhow!("sign-in helper closed"))?;
        let mut line = serde_json::to_vec(&value)?;
        line.push(b'\n');
        stdin.write_all(&line)?;
        stdin.flush()?;
        Ok(())
    }

    /// Send `request` to the helper.
    pub fn request(&self, request: &LoginRequest) -> Result<()> {
        self.send(request.to_json())
    }
}

/// The folder this user's copy of the helper runs from, in their own cache
/// (as `dirs::cache_dir` finds it: `%LOCALAPPDATA%` on Windows,
/// `~/Library/Caches` on macOS, `$XDG_CACHE_HOME` or `~/.cache` elsewhere),
/// never the shared temporary folder, where another account could put its
/// own script by that name for this one to run.
fn script_dir() -> PathBuf {
    #[cfg(windows)]
    let cache = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| home_dir().join("AppData").join("Local"));
    #[cfg(target_os = "macos")]
    let cache = home_dir().join("Library").join("Caches");
    #[cfg(not(any(windows, target_os = "macos")))]
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| home_dir().join(".cache"));
    cache.join("gentle-shell-gpui").join("login")
}

/// [`install_script`], its failure said naming `dir` and why: the helper
/// never falls back to the shared temporary folder.
fn prepare_script(dir: &Path) -> Result<PathBuf> {
    install_script(dir).map_err(|why| {
        anyhow!(
            "could not prepare the sign-in helper in {}: {why}. It only runs from that private \
             folder, never the shared temporary one: make sure it can be created, that only you \
             can write to it and that it isn't a link, then try again.",
            dir.display()
        )
    })
}

/// Write the helper into `dir` as a fresh file and say where: Node only
/// ever runs a copy this process just wrote, in a folder only this user
/// can write to, so nobody can swap it between the write and the run. On
/// Unix `dir` is made 0700 when missing; one already there must be a real
/// folder (not a link) of this user's that no one else can write to, or
/// nothing runs. Whatever was at its name before is replaced, never read.
fn install_script(dir: &Path) -> std::io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    match builder.create(dir) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    let name = format!("login-helper-{}.mjs", env!("CARGO_PKG_VERSION"));
    let temp = dir.join(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            // The file just made is this user's: the folder must be too.
            let me = file.metadata()?.uid();
            let folder = std::fs::symlink_metadata(dir)?;
            if !folder.is_dir() || folder.uid() != me || folder.mode() & 0o022 != 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "it is not a folder only this user can write to",
                ));
            }
        }
        file.write_all(SCRIPT.as_bytes())?;
        file.sync_all()?;
        let script = dir.join(&name);
        std::fs::rename(&temp, &script)?;
        Ok(script)
    })();
    drop(file);
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Each line of `reader`, without its newline, to `line` until it ends or
/// `line` says to stop (`false`); one longer than `limit` bytes is skipped
/// whole, never held.
fn read_lines(reader: impl Read, limit: usize, mut line: impl FnMut(&[u8]) -> bool) {
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::new();
    // Up to `limit` bytes and the newline after them.
    let mut next = |buf: &mut Vec<u8>| {
        buf.clear();
        (&mut reader)
            .take(limit as u64 + 1)
            .read_until(b'\n', buf)
            .unwrap_or(0)
    };
    loop {
        if next(&mut buf) == 0 {
            return;
        }
        if buf.last() == Some(&b'\n') {
            buf.pop();
        } else if buf.len() > limit {
            // Too long: what is left of it goes unread up to its newline.
            loop {
                if next(&mut buf) == 0 {
                    return;
                }
                if buf.last() == Some(&b'\n') {
                    break;
                }
            }
            continue;
        }
        if !line(&buf) {
            return;
        }
    }
}

impl Drop for LoginHelper {
    fn drop(&mut self) {
        self.stdin.lock().unwrap().take();
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        // Reaped, or it stays a zombie until the app exits.
        let _ = child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines up to the limit come whole, without their newline, the last
    /// one too; a longer one is skipped whole, and the next comes after it.
    #[test]
    fn lines_past_the_limit_are_skipped_whole() {
        let lines = |text: &str, limit: usize| {
            let mut seen = Vec::new();
            read_lines(text.as_bytes(), limit, |line| {
                seen.push(String::from_utf8_lossy(line).into_owned());
                true
            });
            seen
        };
        assert_eq!(lines("ab\ncd\nef", 4), ["ab", "cd", "ef"]);
        assert_eq!(lines("abcd\nabcde\nxy\n", 4), ["abcd", "xy"]);
        assert_eq!(
            lines(&format!("{}\nok\n", "z".repeat(50)), 4),
            ["ok"],
            "many reads past the limit"
        );
        assert_eq!(lines("abcdefgh", 4), Vec::<String>::new());
        let mut first = Vec::new();
        read_lines("a\nb\n".as_bytes(), 4, |line| {
            first.push(line.to_vec());
            false
        });
        assert_eq!(first, [b"a".to_vec()], "stops when told");
    }

    /// The helper's arguments as the app builds them: the script and the Pi
    /// package as before, and the gentle-pi package only when one is known.
    #[test]
    fn helper_args_carry_the_gentle_pi_root_only_when_known() {
        let args = |gentle_pi: Option<&Path>| {
            helper_args(
                Path::new("helper.mjs"),
                Path::new("pi-coding-agent"),
                gentle_pi,
            )
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
        };
        assert_eq!(args(None), ["helper.mjs", "pi-coding-agent"]);
        assert_eq!(
            args(Some(Path::new("gentle-pi"))),
            ["helper.mjs", "pi-coding-agent", "gentle-pi"]
        );
    }

    /// A scratch folder of its own for test `name`, emptied first.
    #[cfg(unix)]
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pi-rpc-script-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    }

    /// The helper Node runs is never the shared temporary folder's: a
    /// world-writable copy planted where it used to be stays untouched and
    /// unused; the one run is a fresh file of this user's alone, in a
    /// folder made 0700, even when something already had its name there.
    #[cfg(unix)]
    #[test]
    fn the_helper_runs_from_a_private_folder_never_the_shared_one() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        assert!(
            !script_dir().starts_with(std::env::temp_dir()),
            "{}",
            script_dir().display()
        );
        let shared = scratch("shared");
        let planted = shared.join(format!(
            "gentle-shell-gpui-login-{}.mjs",
            env!("CARGO_PKG_VERSION")
        ));
        std::fs::write(&planted, SCRIPT).unwrap();
        std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o666)).unwrap();

        let dir = shared.join("cache").join("login");
        let script = install_script(&dir).unwrap();
        assert_eq!(script.parent(), Some(dir.as_path()));
        assert_ne!(script, planted);
        assert_eq!(mode(&dir), 0o700, "the folder is the user's alone");
        assert_eq!(mode(&script), 0o600);
        assert_eq!(std::fs::read_to_string(&script).unwrap(), SCRIPT);
        assert_eq!(mode(&planted), 0o666, "the planted copy is left alone");

        // Something by its name in the folder is replaced, never run.
        std::fs::write(&script, "evil").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o666)).unwrap();
        let before = std::fs::metadata(&script).unwrap().ino();
        let again = install_script(&dir).unwrap();
        assert_eq!(again, script);
        assert_ne!(std::fs::metadata(&again).unwrap().ino(), before);
        assert_eq!(std::fs::read_to_string(&again).unwrap(), SCRIPT);
        assert_eq!(mode(&again), 0o600);
        std::fs::remove_dir_all(&shared).unwrap();
    }

    /// A folder others can write to, or a link in its place, runs nothing:
    /// what is in it stays as it was and no copy is left behind.
    #[cfg(unix)]
    #[test]
    fn a_folder_others_can_write_to_runs_nothing() {
        use std::os::unix::fs::PermissionsExt as _;
        let shared = scratch("open");
        let open = shared.join("login");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        let planted = open.join(format!("login-helper-{}.mjs", env!("CARGO_PKG_VERSION")));
        std::fs::write(&planted, "evil").unwrap();
        let refused = install_script(&open).unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read_to_string(&planted).unwrap(), "evil");
        assert_eq!(std::fs::read_dir(&open).unwrap().count(), 1, "no copy left");

        let real = shared.join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
        let link = shared.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(
            install_script(&link).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(std::fs::read_dir(&real).unwrap().count(), 0);
        std::fs::remove_dir_all(&shared).unwrap();
    }

    /// A private folder that can't be made, or isn't safe, stops the
    /// sign-in with an error naming it and why (what Sign in shows), never
    /// a copy in the shared temporary folder.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cant_hold_the_helper_is_named_with_why() {
        use std::os::unix::fs::PermissionsExt as _;
        let shared = scratch("named");
        let blocked = shared.join("file");
        std::fs::write(&blocked, "").unwrap();
        let dir = blocked.join("login");
        let error = format!("{:#}", prepare_script(&dir).unwrap_err());
        let why = install_script(&dir).unwrap_err();
        assert_eq!(
            error,
            format!(
                "could not prepare the sign-in helper in {}: {why}. It only runs from that \
                 private folder, never the shared temporary one: make sure it can be created, \
                 that only you can write to it and that it isn't a link, then try again.",
                dir.display()
            )
        );

        let open = shared.join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        let error = format!("{:#}", prepare_script(&open).unwrap_err());
        assert!(
            error.starts_with(&format!(
                "could not prepare the sign-in helper in {}: it is not a folder only this user \
                 can write to.",
                open.display()
            )),
            "{error}"
        );
        assert_eq!(
            std::fs::read_dir(&open).unwrap().count(),
            0,
            "nothing written"
        );
        std::fs::remove_dir_all(&shared).unwrap();
    }

    #[test]
    fn helper_records_parse() {
        let providers = r#"{"type":"providers","providers":[{"id":"anthropic","name":"Anthropic","configured":false,"source":null,"oauth":{"label":"Anthropic (Claude Pro/Max)","subscription":true},"apiKey":{"interactive":true}}]}"#;
        let LoginMessage::Providers(list) = parse(providers).unwrap() else {
            panic!()
        };
        assert_eq!(
            list[0].oauth.as_ref().unwrap().label,
            "Anthropic (Claude Pro/Max)"
        );
        assert!(list[0].api_key.as_ref().unwrap().interactive);

        let prompt = r#"{"type":"prompt","id":3,"prompt":{"type":"select","message":"How?","options":[{"id":"browser","label":"Browser"}]}}"#;
        assert!(matches!(
            parse(prompt),
            Some(LoginMessage::Prompt {
                id: 3,
                prompt: AuthPrompt::Select { .. }
            })
        ));

        let device = r#"{"type":"event","event":{"type":"device_code","userCode":"AB-12","verificationUri":"https://github.com/login/device","intervalSeconds":5}}"#;
        assert_eq!(
            parse(device),
            Some(LoginMessage::Event(AuthEvent::DeviceCode {
                user_code: "AB-12".into(),
                verification_uri: "https://github.com/login/device".into()
            }))
        );
        assert_eq!(
            parse(r#"{"type":"event","event":{"type":"new_kind"}}"#),
            Some(LoginMessage::Event(AuthEvent::Other))
        );
    }
}
