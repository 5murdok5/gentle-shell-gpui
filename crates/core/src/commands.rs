//! Gentle Shell slash commands whose UI only exists in the terminal: over RPC
//! `ctx.ui.custom()` returns nothing, so they either show nothing or warn
//! "requires TUI mode". The app routes the ones it has a native screen for and
//! marks unavailable user commands SOON in both menus.

use crate::skill_source::SkillSource;

/// A native screen a slash command opens instead of reaching the backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// The originating agent's model picker.
    Model,
    /// The originating agent's reasoning effort picker.
    Thinking,
    /// The native Configuration screen.
    Settings,
    /// The native Sessions selector.
    Resume,
    /// Sign in through the Providers screen.
    Login,
    /// Select a provider to sign out of, with confirmation.
    Logout,
    /// Information and statistics for the originating conversation.
    SessionInfo,
    /// Choose a previous user message to fork the conversation.
    Fork,
    /// Keyboard shortcuts in Configuration.
    Hotkeys,
    /// Release history in Configuration.
    Changelog,
    /// Prepare a local bug report in Configuration.
    Bug,
    /// Usage, Subscription tab.
    Usage,
    /// Usage, Local stats tab.
    Stats,
    /// The session's Agents window, on its Agents tab.
    Agents,
    /// The session's Agents window, on its Jobs tab (background jobs).
    Jobs,
    Profiles,
    Palette,
    /// The review screen, a modal over the window: the selected change's
    /// diff beside the repository's changes.
    Changes,
    /// Gentle Tower, in a tab of its own instead of the system browser.
    Tower,
    /// The existing gentle-stream player.
    Music,
    /// Search the originating agent's prompt history.
    PromptHistory,
    /// Configuration's Agents page.
    Persona,
    /// Configuration's General page and Shell status.
    Status,
    /// The existing permission mode picker.
    Permission,
    /// The existing review-mode picker.
    ReviewMode,
}

/// The native screen for a typed or picked slash command. `text` is what
/// follows the `/` (a leading `/` is tolerated): the name plus any arguments.
/// Pi's native UI commands open without arguments. Profiles subcommands
/// (`export`, `import`, …) work over RPC and so are not routed.
pub fn route(text: &str) -> Option<Screen> {
    let text = text.trim().trim_start_matches('/');
    let (name, args) = match text.split_once(char::is_whitespace) {
        Some((name, args)) => (name, args.trim()),
        None => (text, ""),
    };
    Some(match name {
        "model" if args.is_empty() => Screen::Model,
        "thinking" if args.is_empty() => Screen::Thinking,
        "settings" if args.is_empty() => Screen::Settings,
        "resume" if args.is_empty() => Screen::Resume,
        "login" if args.is_empty() => Screen::Login,
        "logout" if args.is_empty() => Screen::Logout,
        "session" if args.is_empty() => Screen::SessionInfo,
        "fork" if args.is_empty() => Screen::Fork,
        "hotkeys" if args.is_empty() => Screen::Hotkeys,
        "changelog" if args.is_empty() => Screen::Changelog,
        "bug" => Screen::Bug,
        "gentle:usage" => Screen::Usage,
        "gentle:stats" => Screen::Stats,
        "gentle:agents" => Screen::Agents,
        "gentle:jobs" => Screen::Jobs,
        "gentle:profiles" if args.is_empty() => Screen::Profiles,
        "gentle:commands" => Screen::Palette,
        "gentle:changes" => Screen::Changes,
        "gentle:tower" => Screen::Tower,
        "gentle:music" => Screen::Music,
        "gentle:customize" if args.is_empty() => Screen::Settings,
        "history" if args.is_empty() => Screen::PromptHistory,
        "gentle:persona" if args.is_empty() => Screen::Persona,
        "gentle:status" if args.is_empty() => Screen::Status,
        "gentle:mode" | "gentle:yolo" if args.is_empty() => Screen::Permission,
        "gentle:review-mode" if args.is_empty() => Screen::ReviewMode,
        _ => return None,
    })
}

/// Internal transport commands and terminal surfaces intentionally omitted from Desktop.
pub fn hidden(name: &str) -> bool {
    let name = name.trim().trim_start_matches('/');
    let name = name.split_whitespace().next().unwrap_or_default();
    matches!(
        name,
        "gentle:desktop" | "gentle-ui:event" | "gentle:guide" | "gentle:panel"
    )
}

/// Known commands without a Desktop implementation, also on older peers, and
/// the key their description is drawn from (`crates/core/locales`): both menus
/// show the row as SOON and word it in the interface language, like the
/// built-ins the app runs.
const SOON: &[(&str, &str)] = &[
    ("tree", "session.soon.tree"),
    ("scoped-models", "session.soon.scoped_models"),
    ("import", "session.soon.import"),
    ("share", "session.soon.share"),
    ("trust", "session.soon.trust"),
    ("gentle:voice", "session.soon.voice"),
    ("gentle:images", "session.soon.images"),
];

pub fn soon(name: &str) -> bool {
    SOON.iter().any(|(pending, _)| *pending == name)
}

/// The key `name`'s description is drawn from, when it is one of the known
/// commands still without a Desktop implementation.
pub fn soon_key(name: &str) -> Option<&'static str> {
    SOON.iter()
        .find(|(pending, _)| *pending == name)
        .map(|(_, key)| *key)
}

/// Some older or incomplete declarations omit working handlers. Keep the
/// notification-only doctor and interactive RPC permission commands usable.
pub fn extension_pending(name: &str, rpc: Option<bool>) -> bool {
    if soon(name) {
        return true;
    }
    if route(name).is_some() || matches!(name, "gentle:doctor" | "gentle:mode" | "gentle:yolo") {
        return false;
    }
    // The Shell's RPC allowlist only describes its own commands. Third-party
    // extensions (and legacy peers without a declaration) keep get_commands behavior.
    name.starts_with("gentle:") && rpc == Some(false)
}

/// One row of the composer's slash menu and command palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlashCommand {
    pub name: String,
    /// The sentence the row is drawn with, or the key of its text when the app
    /// owns it (both menus read it through `builtins::description_key`).
    pub description: String,
    /// Raw terminal flag for Pi built-ins.
    pub terminal: bool,
    /// The backend or native catalog identifies this command as unavailable.
    pub pending: bool,
    /// Where a skill comes from (`skill:` rows); `None` for anything else.
    pub source: Option<SkillSource>,
}

impl SlashCommand {
    pub fn is_soon(&self) -> bool {
        soon(&self.name) || (self.pending && route(&self.name).is_none())
    }
}

/// Merge native built-ins, feed built-ins and extension capabilities with
/// the backend registry. Native screens take precedence, and names are unique.
/// On older peers the feed lists are empty or omit the RPC declaration.
pub fn menu(
    app: &[(&str, &str)],
    pi: &[SlashCommand],
    extensions: &[SlashCommand],
    backend: &[(String, String)],
) -> Vec<SlashCommand> {
    let mut seen = std::collections::HashSet::new();
    let mut rows = Vec::new();
    let mut push = |command: SlashCommand| {
        if !hidden(&command.name) && seen.insert(command.name.clone()) {
            rows.push(command);
        }
    };
    for (name, description) in app {
        push(SlashCommand {
            name: (*name).into(),
            description: (*description).into(),
            terminal: false,
            pending: false,
            source: None,
        });
    }
    for command in pi {
        let mut command = command.clone();
        if route(&command.name).is_some() {
            command.pending = false;
        } else if matches!(pi_builtin(&command), PiBuiltin::Elsewhere { .. }) {
            command.pending = true;
        }
        push(command);
    }
    for (name, key) in SOON {
        push(SlashCommand {
            name: (*name).into(),
            description: (*key).into(),
            terminal: true,
            pending: true,
            source: None,
        });
    }
    for (name, description) in backend {
        let mut command = extensions
            .iter()
            .find(|command| command.name == *name)
            .cloned()
            .unwrap_or_else(|| SlashCommand {
                name: name.clone(),
                description: description.clone(),
                terminal: false,
                pending: false,
                source: None,
            });
        if !description.is_empty() {
            command.description = description.clone();
        }
        push(command);
    }
    for command in extensions {
        push(command.clone());
    }
    rows
}

/// What submitting a Pi built-in the feed lists does in the app, once the
/// app's own built-ins had their turn. Pi runs none of them over RPC: a
/// `prompt` would hand the text to the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PiBuiltin {
    /// `/new`: the app's new session (RPC `new_session`).
    NewSession,
    /// `/clone`: RPC `clone`, a copy of the session at its current position.
    Clone,
    /// Anything else: shown as unavailable here instead of being sent.
    Elsewhere { terminal: bool },
}

pub fn pi_builtin(command: &SlashCommand) -> PiBuiltin {
    match (command.name.as_str(), command.terminal) {
        ("new", false) => PiBuiltin::NewSession,
        ("clone", false) => PiBuiltin::Clone,
        (_, terminal) => PiBuiltin::Elsewhere { terminal },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pi(name: &str, terminal: bool) -> SlashCommand {
        SlashCommand {
            name: name.into(),
            description: format!("{name} (Pi)"),
            terminal,
            pending: false,
            source: None,
        }
    }

    #[test]
    fn the_menu_puts_the_apps_built_ins_first_and_wins_by_name() {
        let app = [("compact", "app compact"), ("copy", "app copy")];
        let feed = [pi("new", false), pi("compact", true), pi("model", true)];
        let backend = vec![
            ("gentle:doctor".to_string(), "Doctor".to_string()),
            ("tree".to_string(), "pending".to_string()),
        ];
        let menu = menu(&app, &feed, &[], &backend);
        let rows: Vec<(&str, &str, bool)> = menu
            .iter()
            .filter(|command| !soon(&command.name))
            .map(|c| (c.name.as_str(), c.description.as_str(), c.terminal))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("compact", "app compact", false),
                ("copy", "app copy", false),
                ("new", "new (Pi)", false),
                ("model", "model (Pi)", true),
                ("gentle:doctor", "Doctor", false),
            ]
        );
    }

    #[test]
    fn without_the_feed_the_menu_is_the_apps_then_the_backends() {
        let backend = vec![("skill:x".to_string(), "X".to_string())];
        let names: Vec<String> = menu(&[("copy", "c")], &[], &[], &backend)
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names.first().map(String::as_str), Some("copy"));
        assert_eq!(names.last().map(String::as_str), Some("skill:x"));
        assert_eq!(names.iter().filter(|name| soon(name)).count(), SOON.len());
    }

    #[test]
    fn pending_commands_are_visible_once_and_do_not_overlap_native_routes() {
        let rows = menu(
            &[],
            &[pi("tree", true)],
            &[],
            &[("tree".into(), "duplicate".into())],
        );
        assert_eq!(rows.iter().filter(|row| row.name == "tree").count(), 1);
        for (name, _) in SOON {
            assert!(soon(name));
            assert_eq!(route(name), None);
        }
        for name in [
            "model", "thinking", "settings", "resume", "login", "logout", "session", "fork", "new",
            "clone", "compact", "hotkeys",
        ] {
            assert!(!soon(name));
        }
    }

    /// A pending command's sentence is the app's own text, so every key names
    /// one in every language instead of being drawn as a key.
    #[test]
    fn every_pending_command_is_worded_in_every_language() {
        let catalog = crate::locale::Catalog::builtin();
        for language in crate::locale::LANGUAGES {
            for (name, key) in SOON {
                assert_eq!(soon_key(name), Some(*key));
                assert_ne!(
                    catalog.text(language.code(), key),
                    *key,
                    "{name} is described in {}",
                    language.code()
                );
            }
        }
    }

    #[test]
    fn rpc_capabilities_and_native_routes_determine_availability() {
        let extensions = [
            ("future:terminal", Some(false)),
            ("gentle:future-terminal", Some(false)),
            ("gentle:future-rpc", Some(true)),
            ("gentle:review-session-permission", Some(true)),
            ("gentle:legacy", None),
            ("custom-command", Some(false)),
            ("future:rpc", Some(true)),
            ("legacy:extension", None),
            ("gentle:doctor", Some(false)),
            ("gentle:mode", Some(false)),
            ("gentle:yolo", Some(false)),
            ("gentle:usage", Some(false)),
            ("gentle:desktop", Some(false)),
        ]
        .map(|(name, rpc)| SlashCommand {
            name: name.into(),
            description: String::new(),
            terminal: false,
            pending: extension_pending(name, rpc),
            source: None,
        });
        let backend = vec![("future:terminal".into(), "Registered".into())];
        let rows = menu(&[], &[pi("future-builtin", false)], &extensions, &backend);
        let pending = |name: &str| rows.iter().find(|row| row.name == name).unwrap().is_soon();
        assert!(pending("gentle:future-terminal"));
        assert!(pending("future-builtin"));
        for name in [
            "future:terminal",
            "future:rpc",
            "gentle:future-rpc",
            "gentle:review-session-permission",
            "gentle:legacy",
            "custom-command",
            "legacy:extension",
            "gentle:doctor",
            "gentle:mode",
            "gentle:yolo",
            "gentle:usage",
        ] {
            assert!(!pending(name), "{name}");
        }
        assert_eq!(
            rows.iter()
                .filter(|row| row.name == "future:terminal")
                .count(),
            1
        );
        assert!(!rows.iter().any(|row| row.name == "gentle:desktop"));
        let excluded = [
            ("gentle:guide".into(), "Guide".into()),
            ("gentle:panel".into(), "Panel".into()),
        ];
        assert!(
            menu(&[], &[], &[], &excluded)
                .iter()
                .all(|row| !hidden(&row.name))
        );
        for (name, _) in SOON {
            assert!(pending(name));
            assert!(!hidden(name));
        }
    }

    #[test]
    fn only_new_and_clone_run_from_the_app() {
        assert_eq!(pi_builtin(&pi("new", false)), PiBuiltin::NewSession);
        assert_eq!(pi_builtin(&pi("clone", false)), PiBuiltin::Clone);
        assert_eq!(
            pi_builtin(&pi("model", true)),
            PiBuiltin::Elsewhere { terminal: true }
        );
        // A terminal `new` (should the feed ever say so) is not run here.
        assert_eq!(
            pi_builtin(&pi("new", true)),
            PiBuiltin::Elsewhere { terminal: true }
        );
        assert_eq!(
            pi_builtin(&pi("future", false)),
            PiBuiltin::Elsewhere { terminal: false }
        );
    }

    #[test]
    fn model_and_thinking_route_only_without_arguments() {
        assert_eq!(route("/model"), Some(Screen::Model));
        assert_eq!(route(" /thinking  "), Some(Screen::Thinking));
        assert_eq!(route("model custom"), None);
        assert_eq!(route("thinking high"), None);
        assert_eq!(route("models"), None);
    }

    #[test]
    fn settings_and_resume_route_only_without_arguments() {
        assert_eq!(route("/settings"), Some(Screen::Settings));
        assert_eq!(route(" /resume  "), Some(Screen::Resume));
        assert_eq!(route("settings extra"), None);
        assert_eq!(route("resume extra"), None);
    }

    #[test]
    fn login_and_logout_route_only_without_arguments() {
        assert_eq!(route("/login"), Some(Screen::Login));
        assert_eq!(route(" /logout  "), Some(Screen::Logout));
        assert_eq!(route("login extra"), None);
        assert_eq!(route("logout extra"), None);
    }

    #[test]
    fn session_info_routes_only_without_arguments() {
        assert_eq!(route("/session"), Some(Screen::SessionInfo));
        assert_eq!(route("session extra"), None);
    }

    #[test]
    fn changelog_and_bug_route_to_configuration() {
        assert_eq!(route("/changelog"), Some(Screen::Changelog));
        assert_eq!(route("changelog extra"), None);
        assert_eq!(route("/bug"), Some(Screen::Bug));
        assert_eq!(route("/bug a description"), Some(Screen::Bug));
        assert!(!soon("changelog"));
        assert!(!soon("bug"));
    }

    #[test]
    fn hotkeys_routes_only_without_arguments() {
        assert_eq!(route("/hotkeys"), Some(Screen::Hotkeys));
        assert_eq!(route("hotkeys extra"), None);
        assert!(!soon("hotkeys"));
    }

    #[test]
    fn fork_routes_only_without_arguments() {
        assert_eq!(route("/fork"), Some(Screen::Fork));
        assert_eq!(route("fork extra"), None);
    }

    #[test]
    fn routes_terminal_only_commands_to_native_screens() {
        assert_eq!(route("gentle:usage"), Some(Screen::Usage));
        assert_eq!(route("gentle:stats"), Some(Screen::Stats));
        assert_eq!(route("gentle:agents"), Some(Screen::Agents));
        assert_eq!(route("gentle:jobs"), Some(Screen::Jobs));
        assert_eq!(route("gentle:profiles"), Some(Screen::Profiles));
        assert_eq!(route("gentle:commands"), Some(Screen::Palette));
        assert_eq!(route("gentle:changes"), Some(Screen::Changes));
        assert_eq!(route("gentle:tower"), Some(Screen::Tower));
        assert_eq!(route("gentle:music"), Some(Screen::Music));
        assert_eq!(route("/gentle:music pause"), Some(Screen::Music));
        assert!(!extension_pending("gentle:music", Some(false)));
        assert!(!soon("gentle:music"));
        for (name, screen) in [
            ("gentle:customize", Screen::Settings),
            ("history", Screen::PromptHistory),
            ("gentle:persona", Screen::Persona),
            ("gentle:status", Screen::Status),
            ("gentle:mode", Screen::Permission),
            ("gentle:yolo", Screen::Permission),
            ("gentle:review-mode", Screen::ReviewMode),
        ] {
            assert_eq!(route(name), Some(screen));
            assert!(!soon(name));
            assert_eq!(route(&format!("{name} status")), None);
        }
    }

    #[test]
    fn tolerates_leading_slash_and_whitespace() {
        assert_eq!(route("/gentle:usage"), Some(Screen::Usage));
        assert_eq!(route("  /gentle:changes  "), Some(Screen::Changes));
        assert_eq!(route("/gentle:profiles   "), Some(Screen::Profiles));
        assert!(hidden("/gentle:desktop"));
        assert!(!hidden(" history "));
    }

    #[test]
    fn profiles_with_arguments_reach_the_backend() {
        assert_eq!(route("gentle:profiles export work"), None);
        assert_eq!(route("/gentle:profiles clear"), None);
        assert_eq!(route("gentle:profiles\texport"), None);
    }

    #[test]
    fn other_routes_ignore_arguments() {
        assert_eq!(route("gentle:usage now"), Some(Screen::Usage));
        assert_eq!(route("gentle:jobs list"), Some(Screen::Jobs));
    }

    #[test]
    fn everything_else_is_not_routed() {
        for text in [
            "",
            "/",
            "gentle:doctor",
            "gentle:usages",
            "usage",
            "compact",
            "skill:x",
        ] {
            assert_eq!(route(text), None, "{text}");
        }
    }

    #[test]
    fn hides_internal_and_excluded_terminal_commands() {
        for name in [
            "gentle:desktop",
            "/gentle:desktop request",
            "gentle:guide",
            "gentle:panel",
            "gentle-ui:event",
            "/gentle-ui:event {\"id\":\"ui-1\"}",
        ] {
            assert!(hidden(name), "{name}");
        }
        for name in [
            "gentle:usage",
            "gentle:doctor",
            "gentle:history",
            "historyx",
            "gentle-ui",
            "",
        ] {
            assert!(!hidden(name), "{name}");
        }
    }

    #[test]
    fn routed_and_hidden_never_overlap() {
        for name in [
            "gentle:usage",
            "gentle:stats",
            "gentle:agents",
            "gentle:jobs",
            "gentle:profiles",
            "gentle:commands",
            "gentle:changes",
        ] {
            assert!(!hidden(name), "{name}");
        }
        for name in ["gentle:guide", "gentle:voice", "gentle:panel"] {
            assert_eq!(route(name), None, "{name}");
        }
    }
}
