//! The sign-in helper (`crates/pi-rpc/src/login-helper.mjs`) driven the way
//! the app drives it: the real script, real `node`, JSONL over stdio, against
//! a tiny fake Pi package and a fake gentle-pi root in a temporary directory.
//!
//! What it proves: the helper registers the providers gentle-pi publishes
//! (`runtime/provider-configs.mjs`, NaN) in Pi's runtime, and that every way
//! that optional step can fail leaves the helper working exactly as before.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

/// How long one answer may take before the test fails instead of hanging.
const STEP: Duration = Duration::from_secs(60);

/// How long the helper's optional step (importing the providers gentle-pi
/// publishes) may take before `ready` is overdue. Generous on purpose: the
/// helper's own bound is 3 s and a loaded runner adds Node's start. With no
/// bound, `ready` never comes and the test fails here instead of hanging.
const BOUND: Duration = Duration::from_secs(15);

/// The script the app embeds and writes to its temp directory.
const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/login-helper.mjs");

/// The base URL the published NaN config carries: the fake Pi only accepts a
/// provider that still has it, so listing NaN proves the whole config object
/// reached `registerNativeProvider`.
const NAN_BASE_URL: &str = "https://api.nan.builders/v1";

// ---------------------------------------------------------------------------
// A temporary folder for one test
// ---------------------------------------------------------------------------

/// A test's folder outside the repository: the fake Pi package, the fake
/// gentle-pi root and the agent home. Removed when the test ends.
struct Scratch {
    root: PathBuf,
}

impl Scratch {
    /// The folder, or `None` (with the reason printed) when `node` is missing:
    /// this suite needs a real Node, and one runner without it must not fail
    /// the build.
    fn new(name: &str) -> Option<Self> {
        if pi_rpc::find_program("node").is_none() {
            println!("skipping {name}: node was not found on PATH");
            return None;
        }
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "pi-rpc-login-helper-{}-{}-{name}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Some(Self { root })
    }

    /// A folder inside it, created.
    fn dir(&self, path: &str) -> PathBuf {
        let dir = self.root.join(path);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A file inside it, created with `contents`.
    fn file(&self, path: &str, contents: &str) -> PathBuf {
        let file = self.root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, contents).unwrap();
        file
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

// ---------------------------------------------------------------------------
// The fake Pi package and the fake gentle-pi root
// ---------------------------------------------------------------------------

/// Pi's runtime as far as the helper uses it: one OAuth provider, a login
/// that asks for one secret, and — when the test wants it — Pi's
/// `registerNativeProvider`, which only accepts the published NaN config and
/// then serves it back from `getProviders()`.
const FAKE_PI: &str = r#"const registered = [];
const base = [
	{ id: "anthropic", name: "Anthropic", auth: { oauth: { name: "Anthropic", loginLabel: "Sign in with an account", isSubscription: true } } },
];

export const getAgentDir = () => process.env.PI_CODING_AGENT_DIR;

export class ModelRuntime {
	static async create() {
		return new ModelRuntime();
	}
	getProviders() {
		return [...base, ...registered];
	}
	getProviderAuthStatus() {
		return { configured: false, source: null };
	}
	async login(providerId, type, interaction) {
		if (providerId !== "nan") throw new Error(`unexpected provider ${providerId}`);
		const entered = await interaction.prompt({ type: "secret", message: "Enter API key", signal: interaction.signal });
		const key = String(entered ?? "").trim();
		if (!key) throw new Error("NaN requires a non-empty API key");
		if (key.startsWith("bad-")) throw new Error("the account key was rejected");
		return { type: "api_key", key };
	}
	async logout() {}
	/*register*/
}

export const SettingsManager = { create: () => ({ getOrCreateDeviceId: () => "device-1" }) };
"#;

/// The body of `registerNativeProvider`: Pi's own method refuses a provider
/// it cannot use, and this one also refuses anything but the published config.
fn register_published_config() -> String {
    format!(
        r#"	registerNativeProvider(provider) {{
		if (provider?.id !== "nan" || provider.name !== "NaN" || provider.baseUrl !== "{NAN_BASE_URL}") {{
			throw new Error("not a published provider config");
		}}
		if (typeof provider.auth?.apiKey?.login !== "function") {{
			throw new Error("not a published provider config");
		}}
		registered.push(provider);
	}}"#
    )
}

/// The fake Pi package: `dist/index.js`, the file the helper imports, and a
/// `package.json` declaring the package ESM — a Node without module-syntax
/// detection would otherwise refuse its `export`s before the helper prints
/// `ready`.
fn write_pi(scratch: &Scratch, register: Option<String>) -> PathBuf {
    let root = scratch.dir("pi");
    let manifest = scratch.file("pi/package.json", "{\"type\":\"module\"}\n");
    assert!(
        manifest.is_file(),
        "the fake Pi package must declare its module type"
    );
    let source = FAKE_PI.replace("\t/*register*/\n", register.unwrap_or_default().as_str());
    scratch.file("pi/dist/index.js", &source);
    root
}

/// What gentle-pi publishes: one NaN provider, signed in with an account key.
const PROVIDER_CONFIGS: &str = r#"export function getProviderConfigs() {
	return [{
		id: "nan",
		name: "NaN",
		baseUrl: "https://api.nan.builders/v1",
		auth: { apiKey: { name: "NaN API key", login: async (interaction) => ({ type: "api_key", key: await interaction.prompt({ type: "secret", message: "Enter API key" }) }) } },
		getModels: () => [],
	}];
}
"#;

// ---------------------------------------------------------------------------
// Driving the helper
// ---------------------------------------------------------------------------

/// One running helper: its stdin, and every line its stdout printed.
struct Helper {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Helper {
    fn spawn(scratch: &Scratch, pi: &Path, gentle_pi: Option<&Path>) -> Self {
        let node = pi_rpc::find_program("node").expect("node was found before the scratch folder");
        let mut command = Command::new(node);
        command
            .arg(SCRIPT)
            .arg(pi)
            .args(gentle_pi)
            .current_dir(&scratch.root)
            .env("PI_CODING_AGENT_DIR", scratch.dir("agent"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Discarded, as the app does: stdout is the protocol.
            .stderr(Stdio::null());
        let mut child = command.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&seen);
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                captured.lock().unwrap().push(line.clone());
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin,
            lines,
            seen,
        }
    }

    fn output(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }

    /// The next record, whichever kind it is.
    fn line(&self, what: &str) -> Value {
        match self.lines.recv_timeout(STEP) {
            Ok(line) => serde_json::from_str(&line).unwrap_or_else(|error| {
                panic!(
                    "{what}: {line:?} is not JSON ({error}); output: {:?}",
                    self.output()
                )
            }),
            Err(RecvTimeoutError::Timeout) => panic!(
                "{what}: no answer within {STEP:?}; output: {:?}",
                self.output()
            ),
            Err(RecvTimeoutError::Disconnected) => {
                panic!("{what}: the helper exited; output: {:?}", self.output())
            }
        }
    }

    /// The next record of `kind`, skipping any other.
    fn record(&self, kind: &str) -> Value {
        loop {
            let record = self.line(kind);
            if record["type"] == kind {
                return record;
            }
        }
    }

    /// The next record of `kind` within `within`, or `None`: for steps that
    /// have to stay bounded instead of merely finishing.
    fn record_within(&self, kind: &str, within: Duration) -> Option<Value> {
        let deadline = std::time::Instant::now() + within;
        loop {
            let left = deadline.checked_duration_since(std::time::Instant::now())?;
            let line = self.lines.recv_timeout(left).ok()?;
            let record: Value = serde_json::from_str(&line).ok()?;
            if record["type"] == kind {
                return Some(record);
            }
        }
    }

    /// The helper announces itself with `ready` before it answers anything.
    fn ready(&self) -> Vec<String> {
        let first = self.line("ready");
        assert_eq!(
            first["type"], "ready",
            "the helper must still print ready; got {first}"
        );
        first.to_string();
        self.output()
    }

    fn send(&mut self, record: Value) {
        let mut line = serde_json::to_vec(&record).unwrap();
        line.push(b'\n');
        self.stdin.write_all(&line).unwrap();
        self.stdin.flush().unwrap();
    }

    /// `list`'s answer: the providers the dialog offers.
    fn providers(&mut self) -> Vec<Value> {
        self.send(json!({"type": "list"}));
        let record = self.record("providers");
        record["providers"].as_array().unwrap().clone()
    }

    /// Answers `prompt` with `value` and returns the record that followed.
    fn answer(&mut self, prompt: &Value, value: &str) -> Value {
        self.send(json!({"type": "response", "id": prompt["id"].clone(), "value": value}));
        self.line("after a prompt answer")
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The ids in a `list` answer, in the order the helper sorted them.
fn ids(providers: &[Value]) -> Vec<String> {
    providers
        .iter()
        .map(|provider| provider["id"].as_str().unwrap().to_string())
        .collect()
}

/// The list a Shell without gentle-pi's published providers offers: the Pi
/// runtime's own providers only.
fn today() -> Vec<String> {
    vec!["anthropic".to_string()]
}

// ---------------------------------------------------------------------------
// A Shell that publishes the providers: NaN is offered
// ---------------------------------------------------------------------------

#[test]
fn published_providers_are_registered_and_listed() {
    let Some(scratch) = Scratch::new("published") else {
        return;
    };
    let pi = write_pi(&scratch, Some(register_published_config()));
    let root = scratch.dir("gentle-pi");
    scratch.file("gentle-pi/runtime/provider-configs.mjs", PROVIDER_CONFIGS);

    let mut helper = Helper::spawn(&scratch, &pi, Some(&root));
    helper.ready();
    let providers = helper.providers();

    // NaN comes from the published config: the fake Pi refused anything else.
    assert_eq!(ids(&providers), ["anthropic", "nan"], "{providers:?}");
    let nan = &providers[1];
    assert_eq!(nan["name"], "NaN");
    assert_eq!(nan["oauth"], Value::Null);
    assert_eq!(nan["apiKey"], json!({"interactive": true}));
    // The dialog says where each provider's requests go: the runtime's own
    // `baseUrl`, untouched, and null when the runtime has none.
    assert_eq!(nan["baseUrl"], NAN_BASE_URL);
    assert_eq!(providers[0]["baseUrl"], Value::Null);
    // Nothing was signed in yet, and nothing crossed from the helper to Rust.
    assert_eq!(nan["configured"], false);
    assert_eq!(nan["source"], Value::Null);
    // Nothing about the optional step reached stdout beyond the list itself.
    assert!(
        helper
            .output()
            .iter()
            .all(|line| !line.contains("provider-configs")),
        "{:?}",
        helper.output()
    );
}

// ---------------------------------------------------------------------------
// The optional step failing in every way: exactly today's behaviour
// ---------------------------------------------------------------------------

/// A Shell whose gentle-pi has no `runtime/provider-configs.mjs` (release
/// v5.1.0): the root is given, the file is not.
#[test]
fn a_root_without_the_module_keeps_todays_list() {
    let Some(scratch) = Scratch::new("no-module") else {
        return;
    };
    let pi = write_pi(&scratch, Some(register_published_config()));
    let root = scratch.dir("gentle-pi");

    let mut helper = Helper::spawn(&scratch, &pi, Some(&root));
    helper.ready();
    assert_eq!(ids(&helper.providers()), today());
}

/// A Pi runtime that has no `registerNativeProvider` at all.
#[test]
fn a_runtime_without_register_native_provider_keeps_todays_list() {
    let Some(scratch) = Scratch::new("no-method") else {
        return;
    };
    let pi = write_pi(&scratch, None);
    let root = scratch.dir("gentle-pi");
    scratch.file("gentle-pi/runtime/provider-configs.mjs", PROVIDER_CONFIGS);

    let mut helper = Helper::spawn(&scratch, &pi, Some(&root));
    helper.ready();
    assert_eq!(ids(&helper.providers()), today());
}

/// The module exists but throws while it is imported.
#[test]
fn a_module_that_throws_on_import_keeps_todays_list() {
    let Some(scratch) = Scratch::new("import-throws") else {
        return;
    };
    let pi = write_pi(&scratch, Some(register_published_config()));
    let root = scratch.dir("gentle-pi");
    scratch.file(
        "gentle-pi/runtime/provider-configs.mjs",
        "throw new Error(\"unreadable catalog sk-nan-must-not-be-printed\");",
    );

    let mut helper = Helper::spawn(&scratch, &pi, Some(&root));
    helper.ready();
    assert_eq!(ids(&helper.providers()), today());
    // The error text, and anything the module holds, stays out of stdout.
    assert!(
        helper
            .output()
            .iter()
            .all(|line| !line.contains("unreadable catalog") && !line.contains("sk-nan")),
        "{:?}",
        helper.output()
    );
}

/// The module imports, but its `getProviderConfigs` throws.
#[test]
fn get_provider_configs_that_throws_keeps_todays_list() {
    let Some(scratch) = Scratch::new("configs-throw") else {
        return;
    };
    let pi = write_pi(&scratch, Some(register_published_config()));
    let root = scratch.dir("gentle-pi");
    scratch.file(
        "gentle-pi/runtime/provider-configs.mjs",
        "export function getProviderConfigs() { throw new Error(\"no catalog\"); }",
    );

    let mut helper = Helper::spawn(&scratch, &pi, Some(&root));
    helper.ready();
    assert_eq!(ids(&helper.providers()), today());
    assert!(
        helper
            .output()
            .iter()
            .all(|line| !line.contains("no catalog")),
        "{:?}",
        helper.output()
    );
}

/// The module imports, but never settles: a top-level `await` that never
/// resolves must not keep `ready` from the app, or every provider — not just
/// NaN — would lose its sign-in.
#[test]
fn a_module_that_never_settles_still_prints_ready() {
    let Some(scratch) = Scratch::new("import-hangs") else {
        return;
    };
    let pi = write_pi(&scratch, Some(register_published_config()));
    let root = scratch.dir("gentle-pi");
    scratch.file(
        "gentle-pi/runtime/provider-configs.mjs",
        "await new Promise(() => {});\nexport function getProviderConfigs() { return []; }\n",
    );

    let mut helper = Helper::spawn(&scratch, &pi, Some(&root));
    let started = std::time::Instant::now();
    let Some(ready) = helper.record_within("ready", BOUND) else {
        // Dropping the helper kills it: it is still waiting on the module.
        panic!(
            "ready never arrived within {BOUND:?}; output: {:?}",
            helper.output()
        );
    };
    // Proof the helper really waited for the stuck module instead of giving up
    // on it at once: the bound is what let `ready` through. A lower bound, so
    // a slower machine only helps.
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(2),
        "ready came after {waited:?}: the optional step was abandoned, not bounded"
    );
    assert_eq!(ready["type"], "ready");
    assert_eq!(ids(&helper.providers()), today());
    // Exactly those two records: no error, no word about the abandoned step.
    assert_eq!(helper.output().len(), 2, "{:?}", helper.output());
    assert!(
        helper
            .output()
            .iter()
            .all(|line| !line.contains("provider-configs")),
        "{:?}",
        helper.output()
    );
}

/// No gentle-pi root at all: the helper's arguments are the two of today.
#[test]
fn no_gentle_pi_root_keeps_todays_list() {
    let Some(scratch) = Scratch::new("no-root") else {
        return;
    };
    let pi = write_pi(&scratch, Some(register_published_config()));

    let mut helper = Helper::spawn(&scratch, &pi, None);
    helper.ready();
    assert_eq!(ids(&helper.providers()), today());
}

/// One provider the runtime refuses must not cost the others.
#[test]
fn one_refused_provider_does_not_cost_the_others() {
    let Some(scratch) = Scratch::new("one-refused") else {
        return;
    };
    let pi = write_pi(&scratch, Some(register_published_config()));
    let root = scratch.dir("gentle-pi");
    scratch.file(
        "gentle-pi/runtime/provider-configs.mjs",
        r#"export function getProviderConfigs() {
	return [
		{ id: "broken", name: "Broken" },
		{ id: "nan", name: "NaN", baseUrl: "https://api.nan.builders/v1", auth: { apiKey: { name: "NaN API key", login: async () => ({ type: "api_key", key: "seed" }) } }, getModels: () => [] },
	];
}
"#,
    );

    let mut helper = Helper::spawn(&scratch, &pi, Some(&root));
    helper.ready();
    assert_eq!(ids(&helper.providers()), ["anthropic", "nan"]);
}

// ---------------------------------------------------------------------------
// The sign-in itself
// ---------------------------------------------------------------------------

/// NaN's sign-in asks for one secret; the answer round-trips and the helper
/// reports `done` without printing what the user entered.
#[test]
fn a_secret_prompt_round_trips_and_prints_no_secret() {
    let Some(scratch) = Scratch::new("secret-prompt") else {
        return;
    };
    let pi = write_pi(&scratch, Some(register_published_config()));
    let root = scratch.dir("gentle-pi");
    scratch.file("gentle-pi/runtime/provider-configs.mjs", PROVIDER_CONFIGS);
    let mut helper = Helper::spawn(&scratch, &pi, Some(&root));
    helper.ready();

    helper.send(json!({"type": "login", "provider": "nan", "authType": "api_key"}));
    let prompt = helper.record("prompt");
    assert_eq!(prompt["prompt"]["type"], "secret", "{prompt}");
    assert_eq!(prompt["prompt"]["message"], "Enter API key");

    let next = helper.answer(&prompt, "sk-nan-account-key");
    assert_eq!(next["type"], "done", "{next}");
    assert_eq!(next["provider"], "nan");
    assert!(
        helper
            .output()
            .iter()
            .all(|line| !line.contains("sk-nan-account-key")),
        "{:?}",
        helper.output()
    );
}

/// A failure inside the provider's own `login` still reaches the app as the
/// existing `error` record, and the key it rejected is not echoed.
#[test]
fn a_login_error_surfaces_without_the_key() {
    let Some(scratch) = Scratch::new("login-error") else {
        return;
    };
    let pi = write_pi(&scratch, Some(register_published_config()));
    let root = scratch.dir("gentle-pi");
    scratch.file("gentle-pi/runtime/provider-configs.mjs", PROVIDER_CONFIGS);
    let mut helper = Helper::spawn(&scratch, &pi, Some(&root));
    helper.ready();

    helper.send(json!({"type": "login", "provider": "nan", "authType": "api_key"}));
    let prompt = helper.record("prompt");
    let next = helper.answer(&prompt, "bad-account-key");
    assert_eq!(next["type"], "error", "{next}");
    assert_eq!(next["message"], "the account key was rejected");
    assert!(
        helper
            .output()
            .iter()
            .all(|line| !line.contains("bad-account-key")),
        "{:?}",
        helper.output()
    );
}
