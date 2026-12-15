//! Where agents run: this computer, a WSL distro (Windows) or an environment
//! a command reaches (a Linux VM through OrbStack or Lima, a container). The
//! choice is `features::backend`'s; new agent tabs start there, open tabs
//! stay where they started.

use gentle_core::backend::{Backend, Distro};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use gentle_core::engram_port::{DEFAULT_PORT, Source};

use super::SettingsView;
use super::layout::{Tone, note, section, setting, stacked};
use crate::features::backend;
use crate::features::backend::engram::State as EngramState;
use crate::shared::button::ActionButton;
use crate::shared::{language, ui};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Local,
    Wsl,
    Command,
}

impl Kind {
    /// The options this computer offers: WSL only on Windows.
    fn all() -> &'static [Kind] {
        if cfg!(windows) {
            &[Kind::Local, Kind::Wsl, Kind::Command]
        } else {
            &[Kind::Local, Kind::Command]
        }
    }

    /// The option's text, as the catalog key of its label.
    fn label_key(self) -> &'static str {
        match self {
            Kind::Local => "settings.general.runs_on.choice_this_computer",
            Kind::Wsl => "settings.general.runs_on.choice_wsl",
            Kind::Command => "settings.general.runs_on.command",
        }
    }

    fn of(choice: &Backend) -> Kind {
        match choice {
            Backend::Local => Kind::Local,
            Backend::Wsl { .. } => Kind::Wsl,
            Backend::Command { .. } => Kind::Command,
        }
    }
}

pub(super) struct RunsOn {
    /// What new agent tabs use, as saved.
    choice: Backend,
    /// The option shown: Command shows its field before a command is saved.
    kind: Kind,
    /// WSL's distros and whether each has `gentle-shell`; `None` while
    /// looking.
    distros: Option<Vec<(Distro, bool)>>,
    command: Entity<InputState>,
    _command: Subscription,
    /// Whether the saved backend has `gentle-shell`, once checked.
    found: Option<bool>,
    checking: bool,
    task: Task<()>,
    check: Task<()>,
    /// Pointing Configuration at the new backend's Gentle Shell home.
    homes: Task<()>,
    /// What the saved WSL distro's Engram uses, once checked.
    engram: Option<EngramState>,
    /// Looking for a free port for it (Change).
    engram_changing: bool,
    /// What the last Change did.
    engram_note: Option<(Tone, String)>,
    engram_task: Task<()>,
}

impl RunsOn {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let choice = backend::saved();
        let text = match &choice {
            Backend::Command { prefix } => prefix.join(" "),
            _ => String::new(),
        };
        let command = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("orb -m dev --");
            state.set_value(text, window, cx);
            state
        });
        let subscription = cx.subscribe(&command, |this, input, event: &InputEvent, cx| {
            if let InputEvent::PressEnter { .. } = event {
                let prefix = pi_rpc::split_args(&input.read(cx).value());
                if !prefix.is_empty() {
                    this.choose_runs_on(Backend::Command { prefix }, cx);
                }
            }
        });
        Self {
            kind: Kind::of(&choice),
            choice,
            distros: None,
            command,
            _command: subscription,
            found: None,
            checking: false,
            task: Task::ready(()),
            check: Task::ready(()),
            homes: Task::ready(()),
            engram: None,
            engram_changing: false,
            engram_note: None,
            engram_task: Task::ready(()),
        }
    }
}

impl SettingsView {
    /// Look for WSL's distros (Windows) and check the saved backend.
    pub(super) fn refresh_runs_on(&mut self, cx: &mut Context<Self>) {
        if cfg!(windows) {
            self.runs_on.task = cx.spawn(async move |this, cx| {
                let distros = cx
                    .background_executor()
                    .spawn(async {
                        backend::wsl_distros()
                            .into_iter()
                            .map(|distro| {
                                let found = backend::has_gentle_shell(&Backend::Wsl {
                                    distro: distro.name.clone(),
                                });
                                (distro, found)
                            })
                            .collect::<Vec<_>>()
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.runs_on.distros = Some(distros);
                    cx.notify();
                });
            });
        }
        self.check_runs_on(cx);
    }

    /// Whether the saved backend has `gentle-shell`.
    fn check_runs_on(&mut self, cx: &mut Context<Self>) {
        self.check_engram(cx);
        let choice = self.runs_on.choice.clone();
        if choice == Backend::Local {
            self.runs_on.found = None;
            self.runs_on.checking = false;
            return;
        }
        self.runs_on.checking = true;
        self.runs_on.check = cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn({
                    let choice = choice.clone();
                    async move { backend::has_gentle_shell(&choice) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.runs_on.choice == choice {
                    this.runs_on.found = Some(found);
                    this.runs_on.checking = false;
                    cx.notify();
                }
            });
        });
    }

    /// Open on Where agents run (a tab's Engram port notice).
    pub(crate) fn show_runs_on(&mut self, cx: &mut Context<Self>) {
        self.navigate_to(super::navigation::SettingsPage::GeneralBackend, cx);
    }

    /// Which port the saved WSL distro's Engram uses: asked as its first
    /// agent asks ([`backend::engram`]), so a conflict found here is the
    /// one an agent would meet.
    fn check_engram(&mut self, cx: &mut Context<Self>) {
        let choice = self.runs_on.choice.clone();
        self.runs_on.engram = None;
        self.runs_on.engram_note = None;
        if !matches!(choice, Backend::Wsl { .. }) {
            self.runs_on.engram_task = Task::ready(());
            return;
        }
        self.runs_on.engram_task = cx.spawn(async move |this, cx| {
            let state = cx
                .background_executor()
                .spawn({
                    let choice = choice.clone();
                    async move { backend::engram::state(&choice) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.runs_on.choice == choice {
                    this.runs_on.engram = state;
                    cx.notify();
                }
            });
        });
    }

    /// Change: a free port for the distro's Engram, kept as the person's.
    fn change_engram_port(&mut self, cx: &mut Context<Self>) {
        let choice = self.runs_on.choice.clone();
        self.runs_on.engram_changing = true;
        self.runs_on.engram_note = None;
        self.runs_on.engram_task = cx.spawn(async move |this, cx| {
            let (port, state) = cx
                .background_executor()
                .spawn({
                    let choice = choice.clone();
                    async move {
                        let port = backend::engram::change(&choice);
                        (port, backend::engram::state(&choice))
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.runs_on.choice != choice {
                    return;
                }
                this.runs_on.engram_changing = false;
                this.runs_on.engram = state;
                this.runs_on.engram_note = Some(match port {
                    Some(port) => (
                        Tone::Success,
                        language::text(cx, "settings.general.runs_on.engram_changed")
                            .replace("{port}", &port.to_string()),
                    ),
                    None => (
                        Tone::Warning,
                        language::text(cx, "settings.general.runs_on.engram_no_free"),
                    ),
                });
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Save where new agent tabs run, check it has `gentle-shell`, and read
    /// Configuration from its Gentle Shell home.
    fn choose_runs_on(&mut self, choice: Backend, cx: &mut Context<Self>) {
        self.runs_on.kind = Kind::of(&choice);
        if self.runs_on.choice == choice {
            cx.notify();
            return;
        }
        if let Err(err) = backend::save(&choice) {
            eprintln!("gentle-shell-gpui: could not save where agents run: {err}");
        }
        self.runs_on.choice = choice;
        self.runs_on.found = None;
        self.check_runs_on(cx);
        // The update card follows the new environment at once, without a
        // restart: an open tab keeps the one its agent started in
        // (`follow_runs_on`), and the rest is read again from the new homes
        // below.
        self.reload(cx);
        self.runs_on.homes = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .spawn(async { backend::sync_homes() })
                .await;
            let _ = this.update(cx, |this, cx| this.reload(cx));
        });
        cx.notify();
    }

    /// Picking WSL takes the distro to suggest: the default one with
    /// `gentle-shell`, else any with it, else the default.
    fn suggested_distro(&self) -> Option<String> {
        let distros = self.runs_on.distros.as_ref()?;
        distros
            .iter()
            .find(|(d, found)| d.default && *found)
            .or_else(|| distros.iter().find(|(_, found)| *found))
            .or_else(|| distros.iter().find(|(d, _)| d.default))
            .map(|(d, _)| d.name.clone())
    }

    fn pick_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        match kind {
            Kind::Local => self.choose_runs_on(Backend::Local, cx),
            Kind::Wsl => match self.suggested_distro() {
                Some(distro) => self.choose_runs_on(Backend::Wsl { distro }, cx),
                None => {
                    self.runs_on.kind = kind;
                    cx.notify();
                }
            },
            Kind::Command => {
                self.runs_on.kind = kind;
                cx.notify();
            }
        }
    }

    pub(super) fn runs_on_section(&self, cx: &mut Context<Self>) -> Div {
        let kinds = Kind::all();
        let labels: Vec<String> = kinds
            .iter()
            .map(|kind| language::text(cx, kind.label_key()))
            .collect();
        let selected = kinds.iter().position(|k| *k == self.runs_on.kind);
        let pick = cx.listener(move |this, index: &usize, _, cx| {
            if let Some(kind) = Kind::all().get(*index) {
                this.pick_kind(*kind, cx);
            }
        });
        let detail: AnyElement = match self.runs_on.kind {
            Kind::Local => div().into_any_element(),
            Kind::Wsl => v_flex()
                .w_full()
                .child(self.render_distros(cx))
                .child(self.render_engram_port(cx))
                .into_any_element(),
            Kind::Command => stacked(
                language::text(cx, "settings.general.runs_on.command"),
                None,
                ui::field()
                    .w_full()
                    .min_w_0()
                    .h(rems(30. / 16.))
                    .child(
                        Icon::new(IconName::SquareTerminal)
                            .small()
                            .text_color(ui::faint()),
                    )
                    .child(Input::new(&self.runs_on.command).appearance(false).small()),
            )
            .into_any_element(),
        };
        section(
            IconName::Server,
            language::text(cx, "settings.general.runs_on.section"),
        )
        .child(setting(
            language::text(cx, "settings.general.runs_on.control"),
            Some(
                match self.runs_on.kind {
                    Kind::Command => language::text(cx, "settings.general.runs_on.command_hint"),
                    _ => language::text(cx, "settings.general.runs_on.hint"),
                }
                .into(),
            ),
            ui::segmented(
                "runs-on",
                language::text(cx, "settings.general.runs_on.control"),
                &labels,
                selected,
                pick,
            ),
        ))
        .child(detail)
        .child(self.render_runs_on_status(cx))
    }

    fn render_distros(&self, cx: &mut Context<Self>) -> Div {
        let Some(distros) = &self.runs_on.distros else {
            return setting(
                language::text(cx, "settings.general.runs_on.distro"),
                None,
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(Spinner::new().xsmall().color(ui::muted()))
                    .child(language::text(cx, "settings.general.runs_on.looking")),
            );
        };
        if distros.is_empty() {
            return setting(
                language::text(cx, "settings.general.runs_on.distro"),
                None,
                div()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(cx, "settings.general.runs_on.no_distros")),
            );
        }
        let current = match &self.runs_on.choice {
            Backend::Wsl { distro } => Some(distro.as_str()),
            _ => None,
        };
        let rows = distros.iter().enumerate().map(|(ix, (distro, found))| {
            let selected = current.is_some_and(|c| c.eq_ignore_ascii_case(&distro.name));
            let name = distro.name.clone();
            let note = match (found, distro.default) {
                (true, true) => language::text(cx, "settings.general.runs_on.note_default_found"),
                (true, false) => language::text(cx, "settings.general.runs_on.note_found"),
                (false, true) => {
                    language::text(cx, "settings.general.runs_on.note_default_missing")
                }
                (false, false) => language::text(cx, "settings.general.runs_on.note_missing"),
            };
            h_flex()
                .id(("runs-on-distro", ix))
                .role(Role::ListBoxOption)
                .aria_label(distro.name.clone())
                .aria_selected(selected)
                .h(rems(26. / 16.))
                .px_2()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .when(selected, |d| d.bg(ui::raised()))
                .when(!selected, |d| d.hover(|s| s.bg(ui::surface_hover())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose_runs_on(
                        Backend::Wsl {
                            distro: name.clone(),
                        },
                        cx,
                    )
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(if selected { ui::fg() } else { ui::muted() })
                        .child(distro.name.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(if *found { ui::faint() } else { ui::warning() })
                        .child(note),
                )
                .test_support()
        });
        stacked(
            language::text(cx, "settings.general.runs_on.distro"),
            None,
            v_flex().w_full().min_w_0().gap_px().children(rows),
        )
    }

    /// The port the saved WSL distro's Engram uses, who chose it, and
    /// Change (not for a bundled Gentle Shell, which picks its own).
    fn render_engram_port(&self, cx: &mut Context<Self>) -> Div {
        if !matches!(self.runs_on.choice, Backend::Wsl { .. }) {
            return div();
        }
        let state = self.runs_on.engram;
        let hint = match state.and_then(|state| state.taken) {
            Some(taken) => language::text(cx, "settings.general.runs_on.engram_taken")
                .replace("{port}", &taken.to_string()),
            None => language::text(cx, "settings.general.runs_on.engram_hint"),
        };
        let control = match state {
            Some(state) if !self.runs_on.engram_changing => {
                let (key, port) = match (state.source, state.port) {
                    (Source::Url, _) => ("settings.general.runs_on.engram_env_url", None),
                    (Source::Port, port) => ("settings.general.runs_on.engram_env_port", port),
                    (Source::Chosen, port) => ("settings.general.runs_on.engram_by_you", port),
                    (Source::Bundled, port) => ("settings.general.runs_on.engram_bundled", port),
                    (Source::Managed, Some(DEFAULT_PORT)) => (
                        "settings.general.runs_on.engram_default",
                        Some(DEFAULT_PORT),
                    ),
                    (Source::Managed, port) => ("settings.general.runs_on.engram_by_app", port),
                };
                let value = language::text(cx, key).replace(
                    "{port}",
                    &port.map(|port| port.to_string()).unwrap_or_default(),
                );
                h_flex()
                    .gap_2()
                    .child(div().text_xs().text_color(ui::muted()).child(value))
                    .when(state.source != Source::Bundled, |row| {
                        row.child(
                            ActionButton::new("runs-on-engram-change")
                                .secondary()
                                .small()
                                .label(language::text(cx, "settings.general.runs_on.engram_change"))
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.change_engram_port(cx)),
                                ),
                        )
                    })
            }
            _ => h_flex()
                .gap_2()
                .text_xs()
                .text_color(ui::muted())
                .child(Spinner::new().xsmall().color(ui::muted()))
                .child(format!(
                    "{}…",
                    language::text(cx, "settings.general.runs_on.checking")
                )),
        };
        v_flex()
            .w_full()
            .child(setting(
                language::text(cx, "settings.general.runs_on.engram"),
                Some(hint.into()),
                control,
            ))
            .when_some(self.runs_on.engram_note.clone(), |column, (tone, text)| {
                column.child(div().pt_2().child(note(tone, text)))
            })
    }

    /// Whether the saved backend has `gentle-shell`, under the controls.
    fn render_runs_on_status(&self, cx: &App) -> Div {
        let line = |tone: Tone, text: String| div().pt_2().child(note(tone, text));
        let label = self
            .runs_on
            .choice
            .label_text(&|key| language::text(cx, key));
        match (
            &self.runs_on.choice,
            self.runs_on.checking,
            self.runs_on.found,
        ) {
            (Backend::Local, _, _) => div(),
            (_, true, _) => h_flex()
                .pt_3()
                .gap_2()
                .text_xs()
                .text_color(ui::muted())
                .child(Spinner::new().xsmall().color(ui::muted()))
                .child(format!(
                    "{} {label}…",
                    language::text(cx, "settings.general.runs_on.checking")
                )),
            (_, false, Some(true)) => line(
                Tone::Success,
                format!(
                    "{} {label}.",
                    language::text(cx, "settings.general.runs_on.runs_there")
                ),
            ),
            (_, false, Some(false)) => line(
                Tone::Warning,
                format!(
                    "{} {label}. {}",
                    language::text(cx, "settings.general.runs_on.missing_prefix"),
                    language::text(cx, "settings.general.runs_on.missing_suffix")
                ),
            ),
            (_, false, None) => div(),
        }
    }
}
