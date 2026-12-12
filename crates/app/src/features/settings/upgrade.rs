//! Gentle Shell's own updates: the "is available" card, `gentle-shell
//! upgrade`, and how it ended as the app sees it afterwards.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::shared::button::ActionButton;
use gentle_core::backend::Backend;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pi_rpc::desktop_rpc::{DesktopMethod, UpdateStatus};

use super::claude::forget_claude_auth;
use super::snapshot::Snapshot;
use super::{SettingsEvent, SettingsView};
use crate::features::session::{ReadFailure, ReadOutcome, ReadRequest, ReadSupport, ReadTicket};
use crate::features::updates::UpdateOffer;
use crate::features::updates::status::offer_from_status;
use crate::shared::{language, ui};

/// How long "Waiting for the agent tab to start…" shows. A tab whose probe
/// never answers stays undecided, so the section then shows what the npm
/// path found, as before the wait (the Versions row and any update it
/// offers); the read is still asked if the tab gets ready later.
const TAB_START_WAIT: Duration = Duration::from_secs(60);

/// Gentle Shell's update status, when the active agent tab's Shell reports
/// it.
#[derive(Default)]
pub(super) struct ShellUpdates {
    pub(super) status: Option<UpdateStatus>,
    /// The read in flight, and whether it refreshes.
    pending: Option<(ReadTicket, bool)>,
    /// The tab's Shell did not answer: the npm path, until Configuration
    /// opens again.
    failed: bool,
    /// A read asked while the tab was still starting (its probe had not
    /// answered), and whether it refreshes: asked if the probe answers. A
    /// refresh asked meanwhile is kept by later plain reads.
    awaiting: Option<bool>,
    /// Hides the waiting notice after `TAB_START_WAIT`.
    wait_notice: Option<Task<()>>,
    /// The waiting notice timed out; the read stays awaited.
    wait_expired: bool,
    /// The environment Where agents run selects while the active tab's agent
    /// runs in another one: its status names that other install, so the card
    /// reads the selected environment's npm check instead and says so.
    elsewhere: Option<Backend>,
    /// The tab's status was set aside for that reason: its own environment
    /// selected again asks it afresh, so its full status returns.
    ask_again: bool,
}

impl ShellUpdates {
    /// Whether the active tab's Shell speaks for the environment Where agents
    /// run selects. When it does not, nothing is asked of it and the npm path
    /// of the selected environment runs instead.
    pub(super) fn tab_reports(&self) -> bool {
        self.elsewhere.is_none()
    }

    /// The selected environment the card has no tab for, when the active
    /// tab's agent runs elsewhere.
    pub(super) fn elsewhere(&self) -> Option<&Backend> {
        self.elsewhere.as_ref()
    }

    /// A refresh is in flight: a plain ask now would take its ticket and show
    /// an answer that may predate it, so the refresh is kept.
    fn refresh_pending(&self) -> bool {
        matches!(self.pending, Some((_, true)))
    }

    /// The tab is gone: nothing is awaited of it (a refresh left marked pending
    /// would keep later asks off the npm path).
    fn forget_pending(&mut self) {
        self.forget_refresh();
        self.wait_notice = None;
        self.wait_expired = false;
    }

    /// A refresh whose tab cannot answer it any more: the ask takes its own
    /// path instead of reporting it handled.
    fn forget_refresh(&mut self) {
        self.pending = None;
        self.awaiting = None;
    }

    /// Where agents run now selects `selected` while the active tab's agent
    /// runs in `tab`, where it started (`runs_on.rs` never moves an open tab):
    /// the status shown belongs to the other environment, so it is dropped
    /// without a restart. A Shell that failed before is retried once its own
    /// environment is selected again.
    fn follow(&mut self, tab: Option<&Backend>, selected: &Backend) -> Follow {
        let mut followed = Follow::default();
        if tab_speaks_for(tab, selected) {
            followed.changed = self.elsewhere.take().is_some();
            followed.retry = std::mem::take(&mut self.ask_again);
            if followed.retry {
                // Asked once more, refresh included: a Shell that failed before
                // belongs to the environment selected again, not to the others.
                self.failed = false;
            }
            return followed;
        }
        followed.changed = self.elsewhere.as_ref() != Some(selected);
        self.elsewhere = Some(selected.clone());
        let status = self.status.take().is_some();
        let pending = self.pending.take().is_some();
        let awaiting = self.awaiting.take().is_some();
        // A failure left nothing else to drop, and it is worth retrying too:
        // the retry is kept until the tab's own environment is selected again.
        let failed = std::mem::take(&mut self.failed);
        if status || pending || awaiting || failed {
            // Nothing is waited on for a status the card no longer shows; the
            // tab answers afresh when its own environment returns.
            self.wait_notice = None;
            self.wait_expired = false;
            self.ask_again = true;
            followed.changed = true;
            followed.dropped = true;
        }
        followed
    }
}

/// What a re-evaluation of Where agents run decided for the update card.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Follow {
    /// The tab must be asked again: its own environment is selected again (or
    /// a refresh was asked).
    pub(super) retry: bool,
    /// What the card shows changed: its rows, the notice or the button.
    pub(super) changed: bool,
    /// The tab's answer, read or waiting notice was set aside. The reload that
    /// asked the tab skipped the selected environment's own check, so that one
    /// has to start now (and not again while it stays here).
    pub(super) dropped: bool,
}

/// Whether the active tab's update status speaks for `selected`, the
/// environment Where agents run selects: `tab` is the environment the active
/// tab's agent runs in, `None` when Configuration has no tab to ask.
fn tab_speaks_for(tab: Option<&Backend>, selected: &Backend) -> bool {
    tab.is_none_or(|tab| tab == selected)
}

/// Whether the card's Check-for-updates button shows and whether a check is
/// running. `tab` is the tab's own state (`Some(checking)` when its Shell
/// reports updates, `None` when it does not) and applies only while it reports
/// for `selected`; without it the selected environment's own check decides,
/// and shows while it runs.
fn check_control(tab: Option<bool>, tab_reports: bool, elsewhere_checking: bool) -> Option<bool> {
    tab.or_else(|| (!tab_reports).then_some(elsewhere_checking))
}

/// What an ask does with a refresh already in flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InFlight {
    /// Kept: the tab's Shell can still answer it.
    Keep,
    /// Dropped: its tab cannot answer it any more, so the ask takes its own
    /// path and the same refresh is asked of whichever tab answers next.
    Drop,
    /// Nothing was in flight: the request is made.
    Ask,
}

fn in_flight(session: Option<ReadSupport>, refresh_pending: bool) -> InFlight {
    match (session, refresh_pending) {
        // Only a tab whose Shell answers the read can hold one.
        (Some(ReadSupport::Rpc), true) => InFlight::Keep,
        (_, true) => InFlight::Drop,
        (_, false) => InFlight::Ask,
    }
}

impl SettingsView {
    /// Ask the active agent tab's Gentle Shell for its update status
    /// (`refresh` looks it up, bounded by the Shell); `false` when it cannot
    /// answer (not advertised, its tab still starting, it failed before, or its
    /// agent runs in another environment than the one selected), and then the
    /// npm path runs as before. A refresh already in flight is kept instead of
    /// being replaced by a plain read.
    pub(super) fn ask_update_status(&mut self, mut refresh: bool, cx: &mut Context<Self>) -> bool {
        if !self.shell_updates.tab_reports() {
            return false;
        }
        if self.shell_updates.failed {
            return false;
        }
        let Some(session) = self.session.clone() else {
            // Nothing is there to answer what was asked of it: the npm path.
            self.shell_updates.forget_pending();
            return false;
        };
        let support = session
            .read(cx)
            .read_support(DesktopMethod::GetUpdateStatus);
        match in_flight(Some(support), self.shell_updates.refresh_pending()) {
            InFlight::Keep => return true,
            InFlight::Drop => {
                // Its tab cannot answer it any more: nothing stays in flight, and
                // the same refresh is asked of whichever tab answers next.
                self.shell_updates.forget_refresh();
                refresh = true;
            }
            InFlight::Ask => {}
        }
        match support {
            ReadSupport::Rpc => {}
            ReadSupport::NotReady => {
                let refresh = refresh || self.shell_updates.awaiting == Some(true);
                self.shell_updates.awaiting = Some(refresh);
                if self.shell_updates.wait_notice.is_none() {
                    self.shell_updates.wait_notice = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(TAB_START_WAIT).await;
                        let _ = this.update(cx, |this, cx| {
                            this.shell_updates.wait_expired = true;
                            cx.notify();
                        });
                    }));
                }
                return false;
            }
            ReadSupport::Legacy => return false,
        }
        match session.update(cx, |session, cx| {
            session.read(ReadRequest::UpdateStatus { refresh }, cx)
        }) {
            Ok(ticket) => {
                self.shell_updates.pending = Some((ticket, refresh));
                true
            }
            Err(_) => false,
        }
    }

    /// Where agents run decides whose update status the card shows: the
    /// active tab's Gentle Shell speaks for the environment its agent runs in,
    /// which an open tab keeps when the choice changes.
    pub(super) fn follow_runs_on(&mut self, refresh: bool, cx: &App) -> Follow {
        let selected = crate::features::backend::for_tab(&self.cwd);
        let tab = self
            .session
            .as_ref()
            .map(|session| session.read(cx).credential_backend());
        let mut followed = self.shell_updates.follow(tab.as_ref(), &selected);
        followed.retry |= refresh;
        followed
    }

    /// The card's Check-for-updates control: whether it shows and whether a
    /// check is running. The active tab's answer drives it, or the selected
    /// environment's own check when the tab runs in another one.
    pub(super) fn update_check(&self) -> Option<bool> {
        check_control(
            self.shell_reports_updates(),
            self.shell_updates.tab_reports(),
            self.load.updates_checking(),
        )
    }

    /// The name of the environment the card cannot report from, when the
    /// active tab's agent runs in another one: named in the card's
    /// explanation of why its full status is missing.
    pub(super) fn status_elsewhere(&self, cx: &App) -> Option<String> {
        let environment = self.shell_updates.elsewhere()?;
        let name = environment.label_text(&|key| language::text(cx, key));
        Some(language::text(cx, "settings.updates.needs_tab").replace("{environment}", &name))
    }

    /// Configuration reads Gentle Shell's own update status (not the npm
    /// path), and whether a refresh is in flight.
    pub(super) fn shell_reports_updates(&self) -> Option<bool> {
        let checking =
            matches!(self.shell_updates.pending, Some((_, true))) || self.waiting_for_tab();
        (self.shell_updates.status.is_some()
            || self.shell_updates.pending.is_some()
            || self.waiting_for_tab())
        .then_some(checking)
    }

    /// The "Waiting for the agent tab to start…" notice shows: a read waits
    /// for the tab and `TAB_START_WAIT` has not passed.
    pub(super) fn waiting_for_tab(&self) -> bool {
        self.shell_updates.awaiting.is_some() && !self.shell_updates.wait_expired
    }

    /// The tab changed: take Gentle Shell's answer once it arrived. A plain
    /// read that knows nothing yet (no launcher record, no earlier refresh)
    /// is looked up once, as the npm path would on a stale cache. A Shell
    /// that fails falls back to the npm path; one replaced meanwhile (an
    /// upgrade restarts the tabs) keeps the last answer, and a refresh it
    /// dropped is asked again of the new one once its tab is ready.
    pub(super) fn update_status_changed(&mut self, cx: &mut Context<Self>) {
        // A tab that was starting settles where it runs once it is up, which
        // may be elsewhere than Where agents run has pointed since: its answer
        // counts only for the environment selected now, so the comparison runs
        // again before anything it reported is used.
        let follow = self.follow_runs_on(false, cx);
        if follow.retry {
            // Its own environment is selected again: asked afresh, as a reload
            // would.
            self.ask_update_status(true, cx);
            cx.notify();
            return;
        }
        if !self.shell_updates.tab_reports() {
            // Nothing of what it reported is shown: the card reads the selected
            // environment and says which one needs an agent tab. The reload that
            // asked this tab skipped that check, so it starts now; one that
            // drops nothing (the steady mismatch) leaves it running, so this
            // never repeats itself.
            if follow.dropped {
                self.reload(cx);
            }
            if follow.changed {
                cx.notify();
            }
            return;
        }
        if follow.changed {
            // Its own environment is back: the notice goes.
            cx.notify();
        }
        if self.shell_updates.pending.is_none()
            && let Some(refresh) = self.shell_updates.awaiting.take()
        {
            // Asked again: it waits once more while the probe is still out.
            let asked = self.ask_update_status(refresh, cx);
            if self.shell_updates.awaiting.is_none() {
                // Decided (asked, or the npm path): the notice goes.
                self.shell_updates.wait_notice = None;
                self.shell_updates.wait_expired = false;
            }
            if asked || self.shell_updates.awaiting.is_none() {
                cx.notify();
            }
            return;
        }
        let (Some((ticket, refreshed)), Some(session)) =
            (self.shell_updates.pending, self.session.clone())
        else {
            return;
        };
        let Some(outcome) = session.update(cx, |session, _| session.take_read(ticket)) else {
            return;
        };
        self.shell_updates.pending = None;
        match outcome {
            ReadOutcome::UpdateStatus(status) => {
                let unknown =
                    !refreshed && !status.offline && status.gentle_shell.checked_at.is_none();
                self.shell_updates.status = Some(status);
                if unknown {
                    self.ask_update_status(true, cx);
                }
            }
            ReadOutcome::Failed(ReadFailure::Dropped) => {
                if refreshed {
                    self.ask_update_status(true, cx);
                }
            }
            _ => {
                self.shell_updates.failed = true;
                self.shell_updates.status = None;
                self.reload(cx);
            }
        }
        cx.notify();
    }

    /// Keep the offer the running upgrade started with. Otherwise use Gentle
    /// Shell's reported offer, or the npm path if it did not report status.
    pub(super) fn update_offer(&self, s: &Snapshot) -> Option<UpdateOffer> {
        self.shell_update
            .release_offer(|| match &self.shell_updates.status {
                Some(status) => offer_from_status(
                    &status.gentle_shell,
                    s.managed,
                    s.skipped_release.as_deref(),
                ),
                None => s.update.clone(),
            })
    }
}

/// How `gentle-shell upgrade` ended, as the app sees it afterwards.
#[derive(Clone, Debug, PartialEq)]
enum UpgradeOutcome {
    /// The launcher the app resolves now runs this version.
    Installed(String),
    /// The upgrade ran, but the launcher the app resolves still runs
    /// `running` (another install comes first).
    Stale {
        running: String,
        launcher: String,
    },
    /// The upgrade exited with an error, but the launcher the app resolves
    /// now runs this newer main build: Gentle Shell moved, something after
    /// it did not finish.
    Incomplete(String),
    Failed,
}

#[derive(Clone)]
pub(super) struct UpgradeResult {
    target: String,
    outcome: UpgradeOutcome,
    /// Gentle Shell's last output lines.
    lines: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UpgradeChannel {
    Default,
    Main,
}

impl UpgradeChannel {
    fn args(self) -> &'static [&'static str] {
        match self {
            Self::Default => &[],
            Self::Main => &["--channel", "main"],
        }
    }

    fn matches_version(self, target: &str, running: &str) -> bool {
        running == target
            || (matches!(self, Self::Main)
                && running
                    .split_once("-main.")
                    .is_some_and(|(_, build)| build.rsplit('.').next() == Some(target)))
    }
}

/// `<version>-main.<commit>`, the version a main build reports.
fn is_main_build(version: &str) -> bool {
    version.split_once("-main.").is_some_and(|(_, commit)| {
        !commit.is_empty() && commit.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

/// Decide the outcome from the upgrade's exit and what the launcher the app
/// now resolves (`launcher`) reports as its version (`running`). On main the
/// upgrade installs main's tip, which can be newer than the commit offered
/// (`target`): any main build other than the one running before (`before`)
/// counts.
fn upgrade_outcome(
    succeeded: bool,
    target: &str,
    channel: UpgradeChannel,
    before: Option<&str>,
    running: Option<&str>,
    launcher: Option<&Path>,
) -> UpgradeOutcome {
    let Some(running) = running else {
        return UpgradeOutcome::Failed;
    };
    let moved_on_main = matches!(channel, UpgradeChannel::Main)
        && is_main_build(running)
        && before != Some(running);
    match succeeded {
        true if channel.matches_version(target, running) || moved_on_main => {
            UpgradeOutcome::Installed(running.to_string())
        }
        false if moved_on_main => UpgradeOutcome::Incomplete(running.to_string()),
        false => UpgradeOutcome::Failed,
        true => UpgradeOutcome::Stale {
            running: running.to_string(),
            launcher: launcher.map_or_else(
                || "gentle-shell".to_string(),
                |path| path.display().to_string(),
            ),
        },
    }
}

/// The offer accepted when `gentle-shell upgrade` started.
enum UpgradeTarget {
    Default(UpdateOffer),
    Main(String),
}

impl UpgradeTarget {
    fn channel(&self) -> UpgradeChannel {
        match self {
            Self::Default(_) => UpgradeChannel::Default,
            Self::Main(_) => UpgradeChannel::Main,
        }
    }

    fn version(&self) -> String {
        match self {
            Self::Default(offer) => offer.latest.clone(),
            Self::Main(commit) => commit.clone(),
        }
    }
}

/// Gentle Shell and Pi update progress and output.
#[derive(Default)]
pub(super) struct ShellUpdateUiState {
    upgrading: Option<UpgradeTarget>,
    pub(super) result: Option<UpgradeResult>,
    skip_error: Option<String>,
    pi_running: bool,
    pi_result: Option<(Vec<String>, bool)>,
    /// When the running upgrade or Pi update started, for its elapsed time.
    started: Option<Instant>,
    /// Redraws once a second while one runs, so the elapsed time moves.
    ticker: Option<Task<()>>,
}

impl ShellUpdateUiState {
    /// Both Shell upgrade channels and Pi share the package task slot.
    pub(super) fn blocks_packages(&self) -> bool {
        self.upgrading.is_some() || self.pi_running
    }

    fn release_offer(&self, live: impl FnOnce() -> Option<UpdateOffer>) -> Option<UpdateOffer> {
        match &self.upgrading {
            Some(UpgradeTarget::Default(offer)) => Some(offer.clone()),
            _ => live(),
        }
    }

    pub(super) fn main_commit<'a>(&'a self, live: Option<&'a str>) -> Option<&'a str> {
        match &self.upgrading {
            Some(UpgradeTarget::Main(commit)) => Some(commit),
            _ => live,
        }
    }
}

impl SettingsView {
    /// Starts the elapsed time of the upgrade or Pi update that just began.
    fn start_clock(&mut self, cx: &mut Context<Self>) {
        self.shell_update.started = Some(Instant::now());
        self.shell_update.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let running = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.shell_update.blocks_packages()
                    })
                    .unwrap_or(false);
                if !running {
                    break;
                }
            }
        }));
    }

    fn stop_clock(&mut self) {
        self.shell_update.started = None;
        self.shell_update.ticker = None;
    }

    /// "`label` 1:42": the busy label with the time since it started.
    fn busy_label(&self, label: &str) -> String {
        let seconds = self
            .shell_update
            .started
            .map_or(0, |started| started.elapsed().as_secs());
        format!("{label} {}", gentle_core::text::elapsed_clock(seconds))
    }

    /// The shell upgrade on `channel` runs: its button shows the spinner.
    fn upgrading_on(&self, channel: UpgradeChannel, cx: &App) -> Option<String> {
        (self
            .shell_update
            .upgrading
            .as_ref()
            .map(UpgradeTarget::channel)
            == Some(channel))
        .then(|| self.busy_label(&language::text(cx, "settings.updates.updating")))
    }

    fn shell_job_running(&self) -> bool {
        self.shell_update.blocks_packages() || self.package.running.is_some()
    }

    /// Gentle Shell's own `upgrade` toward `target` (it knows how it was
    /// installed; since 4.7 it moves to its self-contained install), then ask
    /// the launcher the app resolves now which version it runs: that's the
    /// result shown.
    fn run_upgrade(&mut self, target: UpgradeTarget, cx: &mut Context<Self>) {
        if self.shell_job_running() {
            return;
        }
        let channel = target.channel();
        let target_version = target.version();
        self.shell_update.upgrading = Some(target);
        self.shell_update.result = None;
        self.start_clock(cx);
        let cwd = self.cwd.clone();
        self._job = cx.spawn(async move |this, cx| {
            let upgrade = cx
                .background_executor()
                .spawn(async move {
                    // Until the tabs restart below, what changes on disk is this update's.
                    let _upgrading = crate::features::backend::Upgrading::begin();
                    let upgrade = super::services::updates::upgrade_shell(&cwd, channel.args());
                    // Another version runs now: load it once while the tabs
                    // keep working on the old one, so they switch to it warm.
                    if upgrade.running.is_some() && upgrade.running != upgrade.before {
                        super::services::updates::prewarm_shell(&cwd);
                    }
                    upgrade
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let target = target_version;
                this.shell_update.upgrading = None;
                this.stop_clock();
                forget_claude_auth();
                let outcome = upgrade_outcome(
                    upgrade.succeeded,
                    &target,
                    channel,
                    upgrade.before.as_deref(),
                    upgrade.running.as_deref(),
                    upgrade.launcher.as_deref(),
                );
                // A new build runs, even if the upgrade did not finish after it.
                if matches!(
                    outcome,
                    UpgradeOutcome::Installed(_) | UpgradeOutcome::Incomplete(_)
                ) {
                    cx.emit(SettingsEvent::BackendUpdated);
                }
                this.shell_update.result = Some(UpgradeResult {
                    target,
                    outcome,
                    lines: last_output_lines(&upgrade.text),
                });
                // Look the update status up again: the one cached names the
                // commit offered before the upgrade.
                this.reload_with(true, cx);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn skip_update(&mut self, version: String, cx: &mut Context<Self>) {
        if let Err(error) = crate::features::updates::skip(&version) {
            self.shell_update.skip_error = Some(format!(
                "{} {error}",
                language::text(cx, "settings.updates.skip_error")
            ));
        }
        self.reload(cx);
    }

    /// "Gentle Shell X is available": update, release notes or skip, as the
    /// terminal's startup prompt offers.
    pub(super) fn render_update(
        &self,
        offer: UpdateOffer,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let target = offer.clone();
        let skipped = offer.latest.clone();
        let upgrading = self.shell_update.upgrading.is_some();
        let busy = self.upgrading_on(UpgradeChannel::Default, cx);
        let running = busy.is_some();
        let title = format!(
            "{tool} {version} {available}",
            tool = "Gentle Shell",
            version = offer.latest,
            available = language::text(cx, "settings.updates.card.available")
        );
        let update_now = language::text(cx, "settings.updates.update_now");
        let wait_note = language::text(cx, "settings.updates.card.wait");
        let release_notes = language::text(cx, "settings.updates.release_notes");
        let skip = language::text(cx, "settings.updates.card.skip");
        update_card(
            "update",
            title,
            language::text(cx, "settings.updates.shell.what_it_does"),
            language::text(cx, "settings.updates.card.you_have"),
            &offer,
            update_now_button("update", busy, update_now)
                .disabled(!running && self.shell_job_running())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.run_upgrade(UpgradeTarget::Default(target.clone()), cx)
                })),
            upgrading,
            cx.listener(move |this, _, _, cx| this.skip_update(skipped.clone(), cx)),
            self.shell_update.skip_error.clone(),
            &release_notes,
            &skip,
        )
        .when(running, |card| card.child(upgrade_wait_note(&wait_note)))
    }

    pub(super) fn render_main_update(&self, commit: &str, cx: &mut Context<Self>) -> Div {
        let target = commit.to_string();
        let busy = self.upgrading_on(UpgradeChannel::Main, cx);
        let running = busy.is_some();
        let update_now = language::text(cx, "settings.updates.update_now");
        let wait_note = language::text(cx, "settings.updates.card.wait");
        update_card_body(
            format!(
                "{} {commit}",
                language::text(cx, "settings.updates.main.title")
            ),
            None,
            language::text(cx, "settings.updates.card.you_have"),
            language::text(cx, "settings.updates.main.what_it_does"),
        )
        .child(
            h_flex().child(
                update_now_button("update-main", busy, update_now)
                    .disabled(!running && self.shell_job_running())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run_upgrade(UpgradeTarget::Main(target.clone()), cx)
                    })),
            ),
        )
        .when(running, |card| card.child(upgrade_wait_note(&wait_note)))
    }

    fn run_pi_update(&mut self, cx: &mut Context<Self>) {
        if self.shell_job_running() {
            return;
        }
        self.shell_update.pi_running = true;
        self.shell_update.pi_result = None;
        self.start_clock(cx);
        let cwd = self.cwd.clone();
        self._job = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::features::setup::run_gentle_shell(&cwd, &["update"]) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let (text, failed) = match result {
                    Ok(text) => (text, false),
                    Err(text) => (text, true),
                };
                let mut lines = last_output_lines(&text);
                if lines.is_empty() {
                    lines.push(if failed {
                        language::text(cx, "settings.updates.pi.failed")
                    } else {
                        language::text(cx, "settings.updates.pi.finished")
                    });
                }
                this.shell_update.pi_running = false;
                this.stop_clock();
                this.shell_update.pi_result = Some((lines, failed));
                this.reload_with(true, cx);
                cx.notify();
            });
        });
        cx.notify();
    }

    pub(super) fn render_pi_update(&self, available: bool, cx: &mut Context<Self>) -> Option<Div> {
        let running = self.shell_update.pi_running;
        let show_button = available || running;
        let output = self.shell_update.pi_result.as_ref();
        if !show_button && output.is_none() {
            return None;
        }
        let label = if running {
            self.busy_label(&language::text(cx, "settings.updates.updating_pi"))
        } else {
            language::text(cx, "settings.updates.update_pi")
        };
        Some(
            v_flex()
                .when(show_button, |d| {
                    d.child(
                        h_flex().pt_2().child(
                            ActionButton::new("update-pi")
                                .xsmall()
                                .secondary()
                                .icon(Icon::new(IconName::ArrowUp))
                                .label(label)
                                .tooltip("gentle-shell update")
                                .loading(running)
                                .disabled(!running && self.shell_job_running())
                                .on_click(cx.listener(|this, _, _, cx| this.run_pi_update(cx))),
                        ),
                    )
                })
                .when(running, |d| {
                    d.child(
                        div()
                            .pt_1()
                            .text_xs()
                            .text_color(ui::muted())
                            .child(language::text(cx, "settings.updates.card.several_minutes")),
                    )
                })
                .children(output.map(|(lines, failed)| upgrade_output(lines.clone(), *failed))),
        )
    }

    /// Update Engram the way it was installed, then check what runs.
    fn run_engram_upgrade(&mut self, cx: &mut Context<Self>) {
        if self.engram.upgrading {
            return;
        }
        self.engram.upgrading = true;
        self.engram.result = None;
        let words = crate::features::setup::Words::read(cx);
        self.engram._job = cx.spawn(async move |this, cx| {
            let (result, lines) = cx
                .background_executor()
                .spawn(async move { super::services::updates::upgrade_engram(&words) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.engram.upgrading = false;
                let mut shown = lines[lines.len().saturating_sub(8)..].to_vec();
                let failed = result.is_err();
                shown.push(match result {
                    Ok(version) => format!(
                        "{tool} {version} {installed} {server}",
                        tool = "Engram",
                        installed = language::text(cx, "settings.updates.engram.installed"),
                        server = language::text(cx, "settings.updates.engram.server_stays")
                    ),
                    Err(error) => error,
                });
                this.engram.result = Some((shown, failed));
                this.reload(cx);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn skip_engram(&mut self, version: String, cx: &mut Context<Self>) {
        if let Err(error) = crate::features::updates::engram::skip(&version) {
            self.engram.skip_error = Some(format!(
                "{} {error}",
                language::text(cx, "settings.updates.skip_error")
            ));
        }
        self.reload(cx);
    }

    /// "Engram X is available", with the result of the last update.
    pub(super) fn render_engram_update(
        &self,
        offer: Option<crate::features::updates::UpdateOffer>,
        cx: &mut Context<Self>,
    ) -> Div {
        let updating = language::text(cx, "settings.updates.updating");
        let update_now = language::text(cx, "settings.updates.update_now");
        let release_notes = language::text(cx, "settings.updates.release_notes");
        let skip = language::text(cx, "settings.updates.card.skip");
        let card = offer.map(|offer| {
            let skipped = offer.latest.clone();
            update_card(
                "engram-update",
                format!(
                    "{tool} {version} {available}",
                    tool = "Engram",
                    version = offer.latest,
                    available = language::text(cx, "settings.updates.card.available")
                ),
                language::text(cx, "settings.updates.engram.what_it_does"),
                language::text(cx, "settings.updates.card.you_have"),
                &offer,
                update_now_button(
                    "engram-update",
                    self.engram.upgrading.then(|| updating.clone()),
                    update_now.clone(),
                )
                .on_click(cx.listener(|this, _, _, cx| this.run_engram_upgrade(cx))),
                self.engram.upgrading,
                cx.listener(move |this, _, _, cx| this.skip_engram(skipped.clone(), cx)),
                self.engram.skip_error.clone(),
                &release_notes,
                &skip,
            )
        });
        div().children(card).children(
            self.engram
                .result
                .clone()
                .map(|(lines, failed)| div().mt_2().child(upgrade_output(lines, failed))),
        )
    }
}

/// Engram's update: running, how it ended, a failed skip.
pub(super) struct EngramUpdate {
    upgrading: bool,
    /// The last lines and whether it failed.
    result: Option<(Vec<String>, bool)>,
    skip_error: Option<String>,
    _job: Task<()>,
}

impl Default for EngramUpdate {
    fn default() -> Self {
        Self {
            upgrading: false,
            result: None,
            skip_error: None,
            _job: Task::ready(()),
        }
    }
}

/// "<tool> X is available": update now, release notes, skip this version.
#[allow(clippy::too_many_arguments)]
fn update_card(
    id: &'static str,
    title: String,
    what_it_does: String,
    you_have: String,
    offer: &crate::features::updates::UpdateOffer,
    update_button: ActionButton,
    busy: bool,
    on_skip: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    error: Option<String>,
    release_notes: &str,
    skip: &str,
) -> Div {
    let notes = offer.notes_url.clone();
    update_card_body(title, Some(&offer.current), you_have, what_it_does)
        .child(
            h_flex()
                .gap_2()
                .child(update_button)
                .child(
                    ActionButton::new((id, 1usize))
                        .secondary()
                        .small()
                        .icon(Icon::new(IconName::ExternalLink))
                        .label(release_notes.to_string())
                        .on_click(move |_, _, cx| cx.open_url(&notes)),
                )
                .child(
                    ActionButton::new((id, 2usize))
                        .secondary()
                        .small()
                        .label(skip.to_string())
                        .disabled(busy)
                        .on_click(on_skip),
                ),
        )
        .children(error.map(|error| upgrade_output(vec![error], true)))
}

/// "Update now", or `busy` with a spinner while the update runs. A loading
/// button is already inert, so it stays enabled: disabled would dim the
/// spinner.
fn update_now_button(id: &'static str, busy: Option<String>, label: String) -> ActionButton {
    let loading = busy.is_some();
    ActionButton::new((id, 0usize))
        .primary()
        .small()
        // `loading` draws its spinner in the icon slot.
        .when(loading, |button| button.icon(Icon::new(IconName::ArrowUp)))
        .label(busy.unwrap_or(label))
        .loading(loading)
}

/// Shown while Gentle Shell upgrades: it prints nothing until it ends.
fn upgrade_wait_note(note: &str) -> Div {
    div()
        .text_xs()
        .text_color(ui::muted())
        .child(note.to_string())
}

fn update_card_body(
    title: String,
    current: Option<&str>,
    you_have: String,
    what_it_does: String,
) -> Div {
    v_flex()
        .mt_2()
        .p_3()
        .gap_2()
        .rounded_lg()
        .bg(ui::accent().opacity(0.10))
        .child(
            h_flex()
                .gap_2()
                .child(
                    Icon::new(IconName::ArrowUp)
                        .small()
                        .text_color(ui::accent()),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(ui::fg())
                        .child(title),
                )
                .children(current.map(|version| {
                    div()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(format!("{you_have} {version}"))
                })),
        )
        .child(div().text_xs().text_color(ui::muted()).child(what_it_does))
}

/// The upgrade's result: what happened and what's left to do, then
/// Gentle Shell's own last lines.
pub(super) fn upgrade_result(result: &UpgradeResult, cx: &App) -> Div {
    let (icon, color, title, line) = match &result.outcome {
        UpgradeOutcome::Installed(version) => (
            IconName::CircleCheck,
            ui::success(),
            format!(
                "{tool} {version} {installed}",
                tool = "Gentle Shell",
                installed = language::text(cx, "settings.updates.result.installed")
            ),
            language::text(cx, "settings.updates.result.installed_note"),
        ),
        UpgradeOutcome::Stale { running, launcher } => (
            IconName::TriangleAlert,
            ui::warning(),
            format!(
                "{tool} {target} {installed}, {still_runs} {running}",
                tool = "Gentle Shell",
                target = result.target,
                installed = language::text(cx, "settings.updates.result.installed_word"),
                still_runs = language::text(cx, "settings.updates.result.still_runs")
            ),
            format!(
                "{launcher} {comes_first} {rest}",
                comes_first = language::text(cx, "settings.updates.result.launcher_first"),
                rest = language::text(cx, "settings.updates.result.remove_old")
            ),
        ),
        UpgradeOutcome::Incomplete(version) => (
            IconName::TriangleAlert,
            ui::warning(),
            format!(
                "{tool} {version} {installed}, {not_finished}",
                tool = "Gentle Shell",
                installed = language::text(cx, "settings.updates.result.installed"),
                not_finished = language::text(cx, "settings.updates.result.not_finished")
            ),
            language::text(cx, "settings.updates.result.incomplete_note"),
        ),
        UpgradeOutcome::Failed => (
            IconName::CircleX,
            ui::danger(),
            language::text(cx, "settings.updates.result.failed"),
            language::text(cx, "settings.updates.result.failed_note"),
        ),
    };
    let failed = matches!(
        result.outcome,
        UpgradeOutcome::Failed | UpgradeOutcome::Incomplete(_)
    );
    v_flex()
        .mt_2()
        .p_3()
        .gap_1()
        .rounded_lg()
        .bg(color.opacity(0.10))
        .child(
            h_flex()
                .gap_2()
                .child(Icon::new(icon).small().text_color(color))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(ui::fg())
                        .child(title),
                ),
        )
        .child(div().text_xs().text_color(ui::muted()).child(line))
        .when(!result.lines.is_empty(), |d| {
            d.child(upgrade_output(result.lines.clone(), failed))
        })
}

fn last_output_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<_> = text
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(8)
        .map(str::to_string)
        .collect();
    lines.reverse();
    lines
}

/// The update command's last lines, tinted by outcome.
fn upgrade_output(lines: Vec<String>, failed: bool) -> Div {
    v_flex()
        .mt_1()
        .p_2()
        .rounded_md()
        .bg(ui::well())
        .font_family(ui::mono())
        .text_size(ui::code_rems(12.))
        .text_color(if failed { ui::danger() } else { ui::muted() })
        .children(lines.into_iter().map(|line| div().child(line)))
}

#[cfg(test)]
mod tests {
    use gentle_core::backend::Backend;
    use pi_rpc::desktop_rpc::{DesktopRecord, SCHEMA, UpdateStatus, decode_payload};

    use super::{
        InFlight, ShellUpdateUiState, ShellUpdates, UpgradeChannel, UpgradeOutcome, UpgradeTarget,
        check_control, in_flight, tab_speaks_for, upgrade_outcome,
    };
    use gentle_core::version::offer_for;

    /// The active tab's `get_update_status` answer: the Windows install's
    /// channel, versions and last check.
    fn status() -> UpdateStatus {
        let line = serde_json::json!({
            "schema": SCHEMA, "kind": "response", "requestId": "desktop-71", "ok": true,
            "data": {
                "refreshed": true,
                "offline": false,
                "gentleShell": { "current": "5.1.0", "latest": "5.3.0", "channel": "release", "state": "update_available", "command": "gentle-shell upgrade", "checkedAt": "2026-11-17T12:00:00.000Z" },
                "pi": { "current": "1.9.0", "latest": null, "state": "unknown", "command": "gentle-shell update", "checkedAt": null },
                "packages": { "available": false, "items": [], "truncated": false, "command": "gentle-shell update --extensions", "checkedAt": null }
            },
        })
        .to_string();
        match decode_payload(&line).expect("a desktop response") {
            DesktopRecord::Response(response) => {
                response.update_status().expect("an update status")
            }
            other => panic!("expected a response, got {other:?}"),
        }
    }

    #[test]
    fn update_card_ignores_the_tabs_status_when_it_runs_in_another_environment() {
        let ubuntu = Backend::Wsl {
            distro: "Ubuntu".into(),
        };
        let mut updates = ShellUpdates {
            status: Some(status()),
            ..ShellUpdates::default()
        };
        assert!(updates.tab_reports());
        // The tab's agent runs on this computer, where it started, while Where
        // agents run points at WSL: its channel, versions and last check name
        // the other install, so the card drops them and the selected
        // environment's npm answer is what it shows.
        assert!(
            !updates.follow(Some(&Backend::Local), &ubuntu).retry,
            "nothing to ask again"
        );
        assert!(
            updates.status.is_none(),
            "the other environment's rows are gone"
        );
        assert!(
            !updates.tab_reports(),
            "nothing is asked of a tab that runs elsewhere"
        );
        assert_eq!(
            updates.elsewhere().map(Backend::label),
            Some("WSL · Ubuntu".to_string()),
            "the card names the environment it has no tab for"
        );
        // Its own environment selected again: its full status applies, so it
        // is asked afresh instead of staying on the npm answer.
        assert!(updates.follow(Some(&Backend::Local), &Backend::Local).retry);
        assert!(updates.tab_reports());
        assert_eq!(updates.elsewhere(), None);
    }

    #[test]
    fn update_card_follows_a_runs_on_change_without_a_restart() {
        let ubuntu = Backend::Wsl {
            distro: "Ubuntu".into(),
        };
        let mut updates = ShellUpdates {
            status: Some(status()),
            ..ShellUpdates::default()
        };
        // Switching Where agents run applies at once, with no status of the
        // other environment left over.
        let switched = updates.follow(Some(&Backend::Local), &ubuntu);
        assert!(!switched.retry);
        assert!(
            switched.changed,
            "the rows, the notice and the button change"
        );
        assert!(updates.status.is_none(), "the status goes at once");
        assert!(updates.elsewhere().is_some());
        // A reload that finds the same mismatch asks nothing, changes nothing
        // (so the card is not repainted on every event the tab streams), and
        // asks again only once the tab's own environment is selected again.
        let same = updates.follow(Some(&Backend::Local), &ubuntu);
        assert!(!same.retry);
        assert!(!same.changed, "nothing to repaint");
        assert!(!same.dropped, "and nothing to start again");
        let back = updates.follow(Some(&Backend::Local), &Backend::Local);
        assert!(back.retry);
        assert!(back.changed, "the notice goes");
        let settled = updates.follow(Some(&Backend::Local), &Backend::Local);
        assert!(!settled.retry);
        assert!(!settled.changed);
    }

    #[test]
    fn update_card_ignores_a_status_asked_of_a_tab_that_started_elsewhere() {
        let ubuntu = Backend::Wsl {
            distro: "Ubuntu".into(),
        };
        // Asked while the tab was starting: its environment was not known yet.
        let mut updates = ShellUpdates {
            pending: Some((11, true)),
            awaiting: Some(true),
            ..ShellUpdates::default()
        };
        // It is now ready in WSL while Where agents run selects this computer:
        // neither the read in flight nor the one awaited is shown, and the npm
        // check the reload skipped because it asked the tab starts now.
        let followed = updates.follow(Some(&ubuntu), &Backend::Local);
        assert!(!followed.retry);
        assert!(followed.dropped, "the ask it owed goes with it");
        assert!(updates.pending.is_none(), "its answer won't be shown");
        assert!(updates.awaiting.is_none(), "nothing waits for it");
        assert!(!updates.tab_reports());
    }

    #[test]
    fn a_tabs_environment_is_compared_with_the_selected_one() {
        let ubuntu = Backend::Wsl {
            distro: "Ubuntu".into(),
        };
        // No tab at all: there is nothing to disagree with the selection.
        assert!(tab_speaks_for(None, &ubuntu));
        assert!(tab_speaks_for(None, &Backend::Local));
        assert!(tab_speaks_for(Some(&ubuntu), &ubuntu));
        assert!(tab_speaks_for(Some(&Backend::Local), &Backend::Local));
        // The tab runs where it started, not where the choice points now.
        assert!(!tab_speaks_for(Some(&Backend::Local), &ubuntu));
        assert!(!tab_speaks_for(Some(&ubuntu), &Backend::Local));
    }

    #[test]
    fn a_failed_tab_is_asked_once_more_when_its_environment_returns() {
        let ubuntu = Backend::Wsl {
            distro: "Ubuntu".into(),
        };
        // Its last answer was a failure: nothing is left to drop, but the
        // failure must not outlive the environment it belonged to.
        let mut updates = ShellUpdates {
            failed: true,
            ..ShellUpdates::default()
        };
        assert!(!updates.follow(Some(&Backend::Local), &ubuntu).retry);
        assert!(updates.elsewhere().is_some());
        // Back to the tab's environment: asked once more (refresh), instead of
        // the npm answer until Configuration reopens.
        assert!(updates.follow(Some(&Backend::Local), &Backend::Local).retry);
        assert!(!updates.failed, "the failure no longer blocks the retry");
        assert!(!updates.follow(Some(&Backend::Local), &Backend::Local).retry);
    }

    #[test]
    fn a_refresh_in_flight_is_kept_only_while_its_tab_can_answer() {
        use crate::features::session::ReadSupport;

        // A tab whose Shell answers: the plain ask must not replace it.
        assert_eq!(in_flight(Some(ReadSupport::Rpc), true), InFlight::Keep);
        // Nothing in flight: the request is made.
        assert_eq!(in_flight(Some(ReadSupport::Rpc), false), InFlight::Ask);
        // No tab, one still starting, or one without the method: the refresh it
        // owed goes, so the ask takes its own path (npm, or the wait).
        for session in [None, Some(ReadSupport::NotReady), Some(ReadSupport::Legacy)] {
            assert_eq!(in_flight(session, true), InFlight::Drop);
            assert_eq!(in_flight(session, false), InFlight::Ask);
        }
    }

    #[test]
    fn a_tab_that_goes_away_forgets_the_refresh_it_owed() {
        let mut updates = ShellUpdates {
            pending: Some((9, true)),
            awaiting: Some(true),
            ..ShellUpdates::default()
        };
        assert!(updates.refresh_pending());
        // No session answers it: nothing may stay awaited, or later asks report
        // the Shell path as handled and the card keeps checking.
        updates.forget_pending();
        assert!(!updates.refresh_pending());
        assert!(updates.pending.is_none());
        assert!(updates.awaiting.is_none());
    }

    #[test]
    fn a_failure_followed_by_a_mismatch_keeps_one_retry_only() {
        let ubuntu = Backend::Wsl {
            distro: "Ubuntu".into(),
        };
        let mut updates = ShellUpdates {
            failed: true,
            ..ShellUpdates::default()
        };
        assert!(!updates.follow(Some(&Backend::Local), &ubuntu).retry);
        assert!(!updates.follow(Some(&Backend::Local), &ubuntu).retry);
        assert!(updates.follow(Some(&Backend::Local), &Backend::Local).retry);
        assert!(!updates.follow(Some(&Backend::Local), &Backend::Local).retry);
    }

    #[test]
    fn a_plain_ask_does_not_replace_the_refresh_in_flight() {
        // The reload after a Where agents run switch asks plainly while the
        // refresh its own switch started is still out: keeping the refresh
        // means the newer answer is the one shown.
        let mut updates = ShellUpdates {
            pending: Some((7, true)),
            ..ShellUpdates::default()
        };
        assert!(updates.refresh_pending());
        updates.pending = Some((8, false));
        assert!(!updates.refresh_pending(), "a plain read is asked again");
        updates.pending = None;
        assert!(!updates.refresh_pending());
    }

    #[test]
    fn the_check_button_shows_for_the_selected_environment() {
        // The tab speaks for the selection: its own state decides, and a Shell
        // that reports nothing keeps the button away, as before.
        assert_eq!(check_control(Some(false), true, true), Some(false));
        assert_eq!(check_control(Some(true), true, false), Some(true));
        assert_eq!(check_control(None, true, true), None);
        // It runs elsewhere: the selected environment's own check is the one
        // the button asks for, and it spins while that check runs.
        assert_eq!(check_control(None, false, true), Some(true));
        assert_eq!(check_control(None, false, false), Some(false));
    }

    #[test]
    fn default_upgrade_blocks_packages_while_it_owns_the_job_slot() {
        let started = offer_for("4.6.0", "4.7.0", None).expect("test update offer");
        let mut state = ShellUpdateUiState {
            upgrading: Some(UpgradeTarget::Default(started)),
            ..ShellUpdateUiState::default()
        };
        assert!(
            state.blocks_packages(),
            "a package job would replace the upgrade"
        );

        state.upgrading = None;
        assert!(
            !state.blocks_packages(),
            "the upgrade released the job slot"
        );
    }

    #[test]
    fn running_default_card_keeps_its_offer_until_completion() {
        let started = offer_for("4.6.0", "4.7.0", None).expect("test update offer");
        let newer = || offer_for("4.6.0", "4.7.1", None);
        let mut state = ShellUpdateUiState {
            upgrading: Some(UpgradeTarget::Default(started.clone())),
            ..ShellUpdateUiState::default()
        };
        assert_eq!(state.release_offer(|| None), Some(started.clone()));
        assert_eq!(state.release_offer(newer), Some(started));

        state.upgrading = None;
        assert_eq!(state.release_offer(|| None), None);
        assert_eq!(state.release_offer(newer), newer());
    }

    #[test]
    fn running_main_card_keeps_its_commit_until_completion() {
        let started = "05f20b064770";
        let newer = "2792ce0f011c";
        let mut state = ShellUpdateUiState {
            upgrading: Some(UpgradeTarget::Main(started.into())),
            ..ShellUpdateUiState::default()
        };
        assert_eq!(state.main_commit(None), Some(started));
        assert_eq!(state.main_commit(Some(newer)), Some(started));

        state.upgrading = None;
        assert_eq!(state.main_commit(None), None);
        assert_eq!(state.main_commit(Some(newer)), Some(newer));
    }

    #[test]
    fn update_action_main_upgrade_result_follows_the_main_build_that_runs_afterwards() {
        // Offered 05f20b064770 from the last check; main moved on before the
        // upgrade ran, so it installed a later commit.
        let before = "4.9.0-main.25ed7a9f4927";
        let target = "05f20b064770";
        assert_eq!(UpgradeChannel::Main.args(), &["--channel", "main"]);
        let outcome = |ok, running| {
            upgrade_outcome(
                ok,
                target,
                UpgradeChannel::Main,
                Some(before),
                running,
                None,
            )
        };
        for running in [target, "4.9.0-main.05f20b064770", "4.9.0-main.2792ce0f011c"] {
            assert_eq!(
                outcome(true, Some(running)),
                UpgradeOutcome::Installed(running.into())
            );
        }
        // Nothing changed, or what runs is not a main build.
        for running in [
            before,
            "4.9.0",
            "4.9.0-beta.2792ce0f011c",
            "4.9.0-main.2792ce0f011c.1",
        ] {
            assert_eq!(
                outcome(true, Some(running)),
                UpgradeOutcome::Stale {
                    running: running.into(),
                    launcher: "gentle-shell".into(),
                }
            );
        }
        // Gentle Shell moved, but the upgrade exited with an error after it.
        assert_eq!(
            outcome(false, Some("4.9.0-main.6d47decde29c")),
            UpgradeOutcome::Incomplete("4.9.0-main.6d47decde29c".into())
        );
        assert_eq!(outcome(false, Some(before)), UpgradeOutcome::Failed);
        assert_eq!(outcome(false, Some("4.9.0")), UpgradeOutcome::Failed);
        assert_eq!(outcome(true, None), UpgradeOutcome::Failed);
        assert_eq!(outcome(false, None), UpgradeOutcome::Failed);
        // The version before the upgrade could not be read: any main build counts.
        assert_eq!(
            upgrade_outcome(
                true,
                target,
                UpgradeChannel::Main,
                None,
                Some("4.9.0-main.2792ce0f011c"),
                None
            ),
            UpgradeOutcome::Installed("4.9.0-main.2792ce0f011c".into())
        );
    }

    #[test]
    fn update_action_release_upgrade_result_follows_what_the_app_runs_afterwards() {
        use std::path::Path;
        let old = Path::new("/fnm/bin/gentle-shell");
        assert_eq!(UpgradeChannel::Default.args(), &[] as &[&str]);
        let outcome = |ok, running| {
            upgrade_outcome(
                ok,
                "4.7.0",
                UpgradeChannel::Default,
                Some("4.6.0"),
                running,
                Some(old),
            )
        };
        assert_eq!(
            outcome(true, Some("4.7.0")),
            UpgradeOutcome::Installed("4.7.0".into())
        );
        for running in ["4.6.0", "4.9.0-main.4.7.0"] {
            assert_eq!(
                outcome(true, Some(running)),
                UpgradeOutcome::Stale {
                    running: running.into(),
                    launcher: "/fnm/bin/gentle-shell".into(),
                }
            );
        }
        // A release upgrade that exits with an error stays failed, whatever runs.
        for running in ["4.7.0", "4.9.0-main.2792ce0f011c"] {
            assert_eq!(outcome(false, Some(running)), UpgradeOutcome::Failed);
        }
        assert_eq!(outcome(true, None), UpgradeOutcome::Failed);
    }
}
