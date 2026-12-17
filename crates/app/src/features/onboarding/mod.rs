//! Onboarding: the first-run screen (and "Setup & requirements" any time).
//! It shows what this machine has for Gentle Shell (`crate::features::setup` checks),
//! installs what can be installed unattended with a live log, hands anything
//! that needs a password or an interactive login to a terminal tab, and sends
//! provider sign-in to the Providers screen.

use std::collections::VecDeque;
use std::sync::Arc;

use gpui_kit::*;

use crate::features::setup::{self, Check, CheckId};
use crate::shared::language;

mod checks;
mod install;
mod sequence;
mod view;

use checks::{install_plan, required_ok, usable, with_registry};

/// Where the checklist is shown.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The onboarding screen: hero, checklist, footer, in a card.
    Screen,
    /// Inside Configuration: the checklist and its actions, without the
    /// screen's hero, footer and frame.
    Embedded,
    /// The welcome screen's install sequence: numbered steps on a progress
    /// rail; the welcome draws the heading and footer.
    Sequence,
}

/// One look at the machine: what the screen shows and whether it must open.
pub struct Probe {
    pub platform: String,
    pub first_run: bool,
    pub checks: Vec<Check>,
}

impl Probe {
    /// BLOCKING: runs every check; call it on the background executor.
    pub fn run(words: &setup::Words) -> Self {
        // The checks run where agents do: the badge says so.
        let platform = match crate::features::backend::saved() {
            gentle_core::backend::Backend::Local => setup::platform_label(),
            choice => format!("Agents on {}", choice.label()),
        };
        Self {
            platform,
            first_run: setup::first_run(),
            checks: setup::run_checks(words),
        }
    }

    /// Onboarding opens by itself on a first run or when something required
    /// is missing.
    pub fn needs_onboarding(&self) -> bool {
        self.first_run || !required_ok(&self.checks)
    }
}

/// Agent tabs don't start a backend while setup installs: Gentle Shell's
/// launcher sets up a home that isn't set up yet by itself when an agent
/// starts, running the installs `gentle-shell setup` runs into the same npm
/// folder, and two at once break each other (npm `ENOTEMPTY`).
#[derive(Default)]
struct SetupGate(Arc<()>);

impl Global for SetupGate {}

/// Setup installs until every clone is dropped: an "Install everything"
/// queue holds one until the look after its last install lands, and each
/// install's own work holds one until it returns, even when its screen
/// closes meanwhile.
#[derive(Clone)]
pub struct SetupHold {
    _gate: Arc<()>,
}

/// Setup counts as installing until this hold and its clones are dropped.
pub fn hold_setup(cx: &mut App) -> SetupHold {
    SetupHold {
        _gate: cx.default_global::<SetupGate>().0.clone(),
    }
}

/// An install from setup is running: agent backends wait for it.
pub fn setup_running(cx: &App) -> bool {
    cx.try_global::<SetupGate>()
        .is_some_and(|gate| Arc::strong_count(&gate.0) > 1)
}

#[derive(Clone, Debug)]
pub enum OnboardingEvent {
    /// Continue (after recording completion) or Skip.
    Close,
    /// An install finished or a Retry found the row healthy; tabs whose
    /// backend failed may start now.
    Installed,
    /// Open the Providers screen.
    SignIn,
    /// Open a terminal tab with this command typed (needs the user: a
    /// password, an interactive login).
    Terminal(String),
}

#[cfg(test)]
type TestProbe = Arc<dyn Fn() -> Probe + Send + Sync>;
#[cfg(test)]
type TestInstall = Arc<dyn Fn(CheckId) -> Result<(), String> + Send + Sync>;

pub struct OnboardingView {
    mode: Mode,
    /// The sequence's steps start coming in after this (the welcome's
    /// intro plays first).
    entrance: std::time::Duration,
    platform: Option<String>,
    first_run: bool,
    /// `None` until the first look finishes.
    checks: Option<Vec<Check>>,
    checking: bool,
    installing: Option<CheckId>,
    /// The step whose install just ended, until the look that follows it
    /// lands: its row says so instead of what it was before the install.
    rechecking: Option<CheckId>,
    /// Held from an install's start until the look after the last queued
    /// one lands (see [`SetupHold`]).
    hold: Option<SetupHold>,
    /// "Install everything": what still runs after the current install.
    queue: VecDeque<CheckId>,
    /// A retry's re-check in flight: if the row still fails, install it.
    pending_retry: Option<CheckId>,
    /// Output of the last install, and the check it belongs to.
    log: Vec<String>,
    log_for: Option<CheckId>,
    /// The log's scroll area, kept at its end as output and a failure land.
    log_scroll: ScrollHandle,
    failure: Option<(CheckId, String)>,
    /// Emit [`OnboardingEvent::Installed`] once the checks after an install land.
    announce: bool,
    /// The provider check as the active agent tab's Gentle Shell answered
    /// it (`get_auth_status`), applied over every look at the machine.
    registry_sign_in: Option<Result<String, String>>,
    _probe: Task<()>,
    _job: Task<()>,
    #[cfg(test)]
    test_probe: Option<TestProbe>,
    #[cfg(test)]
    test_install: Option<TestInstall>,
}

impl EventEmitter<OnboardingEvent> for OnboardingView {}

impl OnboardingView {
    /// `probe` is a look already taken (the startup check); `None` looks now.
    pub fn new(probe: Option<Probe>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            mode: Mode::Screen,
            entrance: std::time::Duration::ZERO,
            platform: None,
            first_run: false,
            checks: None,
            checking: false,
            installing: None,
            rechecking: None,
            hold: None,
            queue: VecDeque::new(),
            pending_retry: None,
            log: Vec::new(),
            log_for: None,
            log_scroll: ScrollHandle::new(),
            failure: None,
            announce: false,
            registry_sign_in: None,
            _probe: Task::ready(()),
            _job: Task::ready(()),
            #[cfg(test)]
            test_probe: None,
            #[cfg(test)]
            test_install: None,
        };
        match probe {
            Some(probe) => this.apply(probe, cx),
            None => this.refresh(cx),
        }
        this
    }

    /// The checklist for Configuration → Setup & requirements: looks at the
    /// machine now, installs and hands off actions like the screen does.
    pub fn embedded(cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(None, cx);
        this.mode = Mode::Embedded;
        this
    }

    /// The install sequence for the welcome screen; its steps come in after
    /// `entrance`.
    pub fn sequence(
        probe: Option<Probe>,
        entrance: std::time::Duration,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(probe, cx);
        this.mode = Mode::Sequence;
        this.entrance = entrance;
        this
    }

    /// Steps come in right away from now on (the intro already played).
    pub fn skip_entrance(&mut self) {
        self.entrance = std::time::Duration::ZERO;
    }

    /// An install, or the look that follows it, is running: the screen must
    /// stay open until it ends.
    pub fn busy(&self) -> bool {
        self.installing.is_some() || self.rechecking.is_some()
    }

    /// `id` is installing, or being looked at again right after its install.
    fn in_progress(&self, id: CheckId) -> bool {
        self.installing == Some(id) || self.rechecking == Some(id)
    }

    /// gentle-shell can start, as of the last look.
    pub fn usable(&self) -> bool {
        self.checks.as_deref().is_some_and(usable)
    }

    /// Everything required is ready, as of the last look.
    pub fn ready(&self) -> bool {
        self.checks.as_deref().is_some_and(required_ok)
    }

    /// No model provider is signed in yet (it can wait; Continue doesn't).
    pub fn needs_sign_in(&self) -> bool {
        self.checks.as_deref().is_some_and(|checks| {
            checks
                .iter()
                .any(|c| c.fix == setup::Fix::SignIn && !checks::is_ok(c))
        })
    }

    /// The first look at the machine is still running.
    pub fn looking(&self) -> bool {
        self.checks.is_none()
    }

    /// A look is running (the first, or "Check again").
    pub fn checking(&self) -> bool {
        self.checking
    }

    /// "Install everything" has something to run.
    pub fn can_install(&self) -> bool {
        self.checks
            .as_deref()
            .is_some_and(|checks| !install_plan(checks).is_empty())
    }

    /// Run every unattended install that's needed, in order.
    pub fn install_everything(&mut self, cx: &mut Context<Self>) {
        self.install_all(cx);
    }

    /// Look at the machine again.
    pub fn check_again(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
    }

    /// Gentle Shell's model registry answered which providers have
    /// credentials (by id): the provider check follows it from now on,
    /// instead of reading `auth.json`, `models.json` and the environment.
    pub fn adopt_signed_in(&mut self, configured: &[&str], cx: &mut Context<Self>) {
        let answer = gentle_core::setup::registry_sign_in(configured.iter().copied(), &|key| {
            language::text(cx, key)
        });
        if let Some(checks) = self.checks.as_mut() {
            with_registry(checks, &answer);
        }
        self.registry_sign_in = Some(answer);
        cx.notify();
    }
}
