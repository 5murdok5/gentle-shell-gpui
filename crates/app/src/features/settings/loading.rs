//! Configuration's snapshot, loaded in phases so the dialog never waits on
//! processes or the network: the files first (shown at once), then the
//! launcher probe, then the checks only the page that shows them needs
//! (Claude Code's sign-in for Models, the Gentle Shell and Engram update
//! checks for Updates).
//!
//! Every reload bumps a generation and replaces the phase tasks. Dropping a
//! task only discards its result: blocking work already running on a
//! background thread runs to the end. A result from an older generation is
//! ignored as well, so a newer reload always wins over one still running.

use gpui_kit::*;

use gentle_core::backend::Backend;

use super::{
    SettingsView,
    navigation::{Category, SettingsPage},
    services,
};

/// Which phases ran for which reload: the bookkeeping behind
/// [`SnapshotLoad`], free of tasks so it can be tested on its own.
#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct Phases {
    /// Bumped by every reload.
    generation: u64,
    /// The generation each phase last finished for; 0 for never. A nonzero
    /// value means the snapshot holds that phase's answer (a reload keeps
    /// the last one until its own arrives).
    files_in: u64,
    probed_in: u64,
    claude_in: u64,
    updates_in: u64,
    /// Models / Updates (or a refresh asking for updates) was opened in
    /// this dialog: its checks run, and run again on each reload.
    claude_wanted: bool,
    updates_wanted: bool,
}

/// A per-page check to start now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Check {
    Claude,
    Updates,
}

impl Phases {
    /// A reload starts; `refresh_updates` asks for the update checks even if
    /// Updates was not opened. Returns the new generation.
    pub(super) fn begin_reload(&mut self, refresh_updates: bool) -> u64 {
        self.generation += 1;
        self.updates_wanted |= refresh_updates;
        self.generation
    }

    /// The files of `generation` were read. `None`: a newer reload started,
    /// drop them. Otherwise the probe starts, and Claude Code's check too
    /// when the value is `true`.
    pub(super) fn files_arrived(&mut self, generation: u64) -> Option<bool> {
        (generation == self.generation).then(|| {
            self.files_in = generation;
            self.claude_wanted
        })
    }

    /// The launcher probe of `generation` answered. `None`: drop it.
    /// `Some(true)`: start the update checks.
    pub(super) fn probe_arrived(&mut self, generation: u64) -> Option<bool> {
        (generation == self.generation).then(|| {
            self.probed_in = generation;
            self.updates_wanted
        })
    }

    /// Claude Code's check of `generation` answered; `false`: drop it.
    pub(super) fn claude_arrived(&mut self, generation: u64) -> bool {
        let current = generation == self.generation;
        if current {
            self.claude_in = generation;
        }
        current
    }

    /// The update checks of `generation` answered; `false`: drop them.
    pub(super) fn updates_arrived(&mut self, generation: u64) -> bool {
        let current = generation == self.generation;
        if current {
            self.updates_in = generation;
        }
        current
    }

    /// `page` was shown: its checks are wanted from now on. Returns the
    /// check to start at once when the phase it needs already answered for
    /// this reload; otherwise that phase starts it when it arrives.
    pub(super) fn open(&mut self, page: SettingsPage) -> Option<Check> {
        let loading = self.generation != 0;
        match page.category() {
            Category::Models if !self.claude_wanted => {
                self.claude_wanted = true;
                (loading && self.files_in == self.generation).then_some(Check::Claude)
            }
            Category::Updates if !self.updates_wanted => {
                self.updates_wanted = true;
                (loading && self.probed_in == self.generation).then_some(Check::Updates)
            }
            _ => None,
        }
    }

    /// The launcher probe answered (for this or an earlier reload).
    pub(super) fn probed(&self) -> bool {
        self.probed_in != 0
    }

    /// Claude Code's sign-in was checked.
    pub(super) fn claude_checked(&self) -> bool {
        self.claude_in != 0
    }

    /// The Gentle Shell and Engram update checks answered.
    pub(super) fn updates_checked(&self) -> bool {
        self.updates_in != 0
    }

    /// The update check this reload asks for has not answered yet: it runs, or
    /// waits for the launcher probe that starts it.
    pub(super) fn updates_checking(&self) -> bool {
        self.updates_wanted && self.updates_in != self.generation
    }
}

/// The phases and their tasks.
pub(super) struct SnapshotLoad {
    phases: Phases,
    /// The update check may use the npm path: the active tab's Shell does
    /// not report its update status.
    npm_updates: bool,
    /// The environment the launcher probe last answered for.
    install_environment: Option<Backend>,
    /// The environment Where agents run selects for the reload in progress.
    selected_environment: Option<Backend>,
    _files: Task<()>,
    _probe: Task<()>,
    _claude: Task<()>,
    _updates: Task<()>,
}

impl Default for SnapshotLoad {
    fn default() -> Self {
        Self {
            phases: Phases::default(),
            npm_updates: false,
            install_environment: None,
            selected_environment: None,
            _files: Task::ready(()),
            _probe: Task::ready(()),
            _claude: Task::ready(()),
            _updates: Task::ready(()),
        }
    }
}

impl SnapshotLoad {
    /// The launcher probe answered (for this or an earlier reload).
    pub(super) fn probed(&self) -> bool {
        self.phases.probed() && self.install_environment == self.selected_environment
    }

    /// A reload of `environment` starts: the generation it runs as, and
    /// whether the install the card shows (versions, whether gentle-ai manages
    /// it, its offer) belongs to it and may stay while the probe reads again.
    fn reload_of(&mut self, environment: Backend, refresh: bool) -> (u64, bool) {
        self.selected_environment = Some(environment);
        let keeps = self.install_environment == self.selected_environment;
        (self.phases.begin_reload(refresh), keeps)
    }

    /// The launcher probe answered for `environment`.
    fn probed_for(&mut self, environment: Backend) {
        self.install_environment = Some(environment);
    }

    /// The kept install was dropped (another environment's): nothing stands as
    /// this one's answer until its probe answers.
    fn install_dropped(&mut self) {
        self.install_environment = None;
    }

    /// Claude Code's sign-in was checked.
    pub(super) fn claude_checked(&self) -> bool {
        self.phases.claude_checked()
    }

    /// The Gentle Shell and Engram update checks answered.
    pub(super) fn updates_checked(&self) -> bool {
        self.phases.updates_checked()
    }

    /// The update check this reload asks for has not answered yet.
    pub(super) fn updates_checking(&self) -> bool {
        self.phases.updates_checking()
    }
}

impl SettingsView {
    /// Read the files again, then run the phases after them. `npm_updates`:
    /// the update check may use the npm path; `refresh_updates`: run the
    /// update checks even if Updates was not opened.
    pub(super) fn start_load(
        &mut self,
        npm_updates: bool,
        refresh_updates: bool,
        cx: &mut Context<Self>,
    ) {
        let load = &mut self.load;
        let environment = crate::features::backend::for_tab(&self.cwd);
        let (generation, keeps) = load.reload_of(environment, refresh_updates);
        load.npm_updates = npm_updates;
        load._probe = Task::ready(());
        load._claude = Task::ready(());
        load._updates = Task::ready(());
        let cwd = self.cwd.clone();
        load._files = cx.spawn(async move |this, cx| {
            let snapshot = cx
                .background_executor()
                .spawn(async move { services::snapshot::read_files(&cwd) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(claude) = this.load.phases.files_arrived(generation) else {
                    return;
                };
                let mut snapshot = snapshot;
                if let Some(previous) = &this.snapshot {
                    snapshot.keep_checks_of(previous, this.load.npm_updates);
                }
                if !keeps {
                    // The versions, whether gentle-ai manages the install and
                    // the offer they yield come from another environment's
                    // probe: the card checks again instead of showing them.
                    snapshot.versions.clear();
                    snapshot.managed = false;
                    snapshot.update = None;
                    this.load.install_dropped();
                }
                this.snapshot = Some(snapshot);
                this.adopt_shell(cx);
                this.start_probe(generation, cx);
                if claude {
                    this.start_claude(generation, cx);
                }
            });
        });
    }

    /// Opening `page` runs the checks only it shows, once per dialog (a
    /// reload runs them again). The page the dialog opens on counts too.
    pub(super) fn page_opened(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        let generation = self.load.phases.generation;
        match self.load.phases.open(page) {
            Some(Check::Claude) => self.start_claude(generation, cx),
            Some(Check::Updates) => self.start_updates(generation, cx),
            None => {}
        }
    }

    fn start_probe(&mut self, generation: u64, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        self.load._probe = cx.spawn(async move |this, cx| {
            let (environment, probed) = cx
                .background_executor()
                .spawn(async move { services::snapshot::probe_launcher(&cwd) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(updates) = this.load.phases.probe_arrived(generation) else {
                    return;
                };
                this.load.probed_for(environment);
                if let Some(snapshot) = this.snapshot.as_mut() {
                    snapshot.adopt_probe(probed);
                }
                if updates {
                    this.start_updates(generation, cx);
                }
                cx.notify();
            });
        });
    }

    fn start_claude(&mut self, generation: u64, cx: &mut Context<Self>) {
        let has_bridge = self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.has_package("npm:pi-claude-bridge"));
        self.load._claude = cx.spawn(async move |this, cx| {
            let claude_code = cx
                .background_executor()
                .spawn(async move { services::snapshot::claude_code(has_bridge) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.load.phases.claude_arrived(generation) {
                    return;
                }
                if let Some(snapshot) = this.snapshot.as_mut() {
                    snapshot.claude_code = claude_code;
                }
                cx.notify();
            });
        });
    }

    fn start_updates(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let versions = snapshot.versions.clone();
        let managed = snapshot.managed;
        let npm_updates = self.load.npm_updates;
        self.load._updates = cx.spawn(async move |this, cx| {
            let (update, engram_update) =
                cx.background_executor()
                    .spawn(async move {
                        services::snapshot::check_updates(&versions, managed, npm_updates)
                    })
                    .await;
            let _ = this.update(cx, |this, cx| {
                if !this.load.phases.updates_arrived(generation) {
                    return;
                }
                if let Some(snapshot) = this.snapshot.as_mut() {
                    snapshot.engram_update = engram_update;
                    snapshot.update = update;
                }
                cx.notify();
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Check, Phases, SnapshotLoad};
    use crate::features::settings::navigation::SettingsPage;
    use gentle_core::backend::Backend;

    #[test]
    fn an_older_reloads_results_are_discarded() {
        let mut phases = Phases::default();
        let first = phases.begin_reload(false);
        let second = phases.begin_reload(false);
        assert_eq!(phases.files_arrived(first), None);
        assert_eq!(phases.probe_arrived(first), None);
        assert!(!phases.claude_arrived(first));
        assert!(!phases.updates_arrived(first));
        assert!(!phases.probed());
        assert!(!phases.claude_checked());
        assert!(!phases.updates_checked());
        assert_eq!(phases.files_arrived(second), Some(false));
        assert_eq!(phases.probe_arrived(second), Some(false));
        assert!(phases.probed());
    }

    #[test]
    fn models_opened_before_the_files_checks_when_they_arrive() {
        let mut phases = Phases::default();
        let generation = phases.begin_reload(false);
        assert_eq!(phases.open(SettingsPage::ModelsProviders), None);
        assert_eq!(phases.files_arrived(generation), Some(true));
        assert!(phases.claude_arrived(generation));
        assert!(phases.claude_checked());
    }

    #[test]
    fn updates_opened_before_the_probe_checks_when_it_arrives() {
        let mut phases = Phases::default();
        let generation = phases.begin_reload(false);
        assert_eq!(phases.open(SettingsPage::UpdatesTools), None);
        assert_eq!(phases.files_arrived(generation), Some(false));
        assert_eq!(phases.probe_arrived(generation), Some(true));
        assert!(phases.updates_arrived(generation));
        assert!(phases.updates_checked());
    }

    #[test]
    fn a_page_opened_after_its_phase_checks_at_once_and_only_once() {
        let mut phases = Phases::default();
        let generation = phases.begin_reload(false);
        phases.files_arrived(generation);
        assert_eq!(
            phases.open(SettingsPage::ModelsProviders),
            Some(Check::Claude)
        );
        assert_eq!(phases.open(SettingsPage::ModelsDefaults), None);
        assert_eq!(phases.open(SettingsPage::UpdatesTools), None);
        phases.probe_arrived(generation);
        assert_eq!(
            phases.open(SettingsPage::UpdatesNews),
            None,
            "the probe started it"
        );
        assert_eq!(phases.open(SettingsPage::GeneralShell), None);
    }

    #[test]
    fn opening_a_page_before_any_load_starts_nothing() {
        let mut phases = Phases::default();
        assert_eq!(phases.open(SettingsPage::ModelsProviders), None);
        assert_eq!(phases.open(SettingsPage::UpdatesTools), None);
        let generation = phases.begin_reload(false);
        assert_eq!(phases.files_arrived(generation), Some(true));
        assert_eq!(phases.probe_arrived(generation), Some(true));
    }

    #[test]
    fn a_reload_reruns_the_checks_already_wanted_and_keeps_the_last_answers() {
        let mut phases = Phases::default();
        let first = phases.begin_reload(false);
        phases.files_arrived(first);
        phases.probe_arrived(first);
        assert_eq!(
            phases.open(SettingsPage::ModelsDefaults),
            Some(Check::Claude)
        );
        assert_eq!(phases.open(SettingsPage::UpdatesApp), Some(Check::Updates));
        assert!(phases.claude_arrived(first));
        assert!(phases.updates_arrived(first));

        let second = phases.begin_reload(false);
        assert!(phases.probed() && phases.claude_checked() && phases.updates_checked());
        assert_eq!(phases.files_arrived(second), Some(true));
        assert_eq!(phases.probe_arrived(second), Some(true));
    }

    #[test]
    fn a_refresh_asks_for_the_update_checks_without_opening_updates() {
        let mut phases = Phases::default();
        let generation = phases.begin_reload(true);
        phases.files_arrived(generation);
        assert_eq!(phases.probe_arrived(generation), Some(true));
        assert_eq!(phases.open(SettingsPage::UpdatesTools), None);
    }

    #[test]
    fn a_wanted_update_check_is_checking_until_it_answers() {
        let mut phases = Phases::default();
        assert!(!phases.updates_checking(), "nothing was asked for");
        let generation = phases.begin_reload(false);
        assert!(!phases.updates_checking(), "Updates was not opened");
        assert_eq!(phases.open(SettingsPage::UpdatesTools), None);
        assert!(
            phases.updates_checking(),
            "asked, waiting for the launcher probe"
        );
        assert_eq!(phases.files_arrived(generation), Some(false));
        assert_eq!(phases.probe_arrived(generation), Some(true));
        assert!(phases.updates_checking(), "the check runs after the probe");
        assert!(phases.updates_arrived(generation));
        assert!(!phases.updates_checking(), "it answered");
        // A reload asks again, and is checking until its own answer.
        let next = phases.begin_reload(true);
        assert!(phases.updates_checking());
        phases.files_arrived(next);
        phases.probe_arrived(next);
        assert!(phases.updates_checking());
        assert!(phases.updates_arrived(next));
        assert!(!phases.updates_checking());
    }

    #[test]
    fn an_install_of_another_environment_is_not_shown_while_it_is_read_again() {
        let ubuntu = Backend::Wsl {
            distro: "Ubuntu".into(),
        };
        let mut load = SnapshotLoad::default();
        let (first, keeps) = load.reload_of(Backend::Local, false);
        assert!(!keeps, "nothing was probed yet");
        assert!(!load.probed());
        load.phases.files_arrived(first);
        load.phases.probe_arrived(first);
        load.probed_for(Backend::Local);
        assert!(load.probed());
        // A reload that reads this computer again keeps its last answers, as
        // before.
        let (_, keeps) = load.reload_of(Backend::Local, true);
        assert!(keeps);
        assert!(load.probed());
        // Where agents run now points at WSL: this computer's versions are not
        // shown, and the card checks again instead of reading them.
        let (second, keeps) = load.reload_of(ubuntu.clone(), true);
        assert!(!keeps, "another environment's install is not kept");
        assert!(!load.probed());
        load.phases.files_arrived(second);
        load.phases.probe_arrived(second);
        assert!(
            !load.probed(),
            "the phases answered for WSL only once its probe did"
        );
        load.probed_for(ubuntu.clone());
        assert!(load.probed());
        // Switching away and back before that probe answers: the install was
        // dropped with its values, so it cannot count as WSL's answer (the card
        // keeps checking instead of showing empty versions).
        let (_, keeps) = load.reload_of(Backend::Local, true);
        assert!(!keeps, "WSL's install is another environment's");
        load.install_dropped();
        let (_, keeps) = load.reload_of(ubuntu, true);
        assert!(!keeps, "what was dropped is not kept for WSL");
        assert!(!load.probed(), "and nothing counts as answered yet");
    }
}
