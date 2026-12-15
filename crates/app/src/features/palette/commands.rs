//! The command rows: the app's screens and pane commands, and the rows of
//! the backend's slash commands.

use gpui_kit::assets::IconName;
use gpui_kit::{Action, App};

use gentle_core::commands::{self, SlashCommand};

use crate::features::{session, workspace as ws};
use crate::shared::{language, ui};

use super::{BrowserCard, CardCommand, PaletteAction, Row, TabLayout};

/// The app's own rows; a row whose command has a shortcut names the keys
/// bound to it right now (see `ui::action_keys`).
pub(super) fn screen_rows(tab_layout: TabLayout, cx: &App) -> Vec<Row> {
    let t = |key: &'static str| language::text(cx, key);
    let keyed = |detail: String, action: &dyn Action, context: Option<&str>| -> String {
        ui::with_action_keys(&detail, action, context, cx).into()
    };
    let row = |icon, title: String, detail: String, action| Row {
        icon,
        title,
        meta: String::new(),
        detail,
        // The app's own name, the same in every language.
        group: "Gentle Shell".into(),
        action,
        pending: false,
        workspace: None,
        current: false,
    };
    let mut rows = vec![
        row(
            IconName::Users,
            t("palette.commands.agents"),
            keyed(
                t("palette.commands.agents_why"),
                &session::ToggleAgents,
                Some(session::CONTEXT),
            ),
            PaletteAction::Agents,
        ),
        row(
            IconName::Route,
            t("palette.commands.profiles"),
            t("palette.commands.profiles_why"),
            PaletteAction::Profiles,
        ),
        row(
            IconName::RotateCcwClock,
            t("palette.commands.sessions"),
            keyed(t("palette.commands.sessions_why"), &ws::OpenSessions, None),
            PaletteAction::Sessions,
        ),
        row(
            IconName::RotateCcwClock,
            t("palette.commands.continue_last_session"),
            keyed(
                t("palette.commands.continue_last_session_why"),
                &ws::ContinueLastSession,
                None,
            ),
            PaletteAction::ContinueLastSession,
        ),
        row(
            IconName::Brain,
            t("palette.commands.memory"),
            t("palette.commands.memory_why"),
            PaletteAction::Memory,
        ),
        row(
            IconName::BookOpen,
            t("palette.commands.docs"),
            t("palette.commands.docs_why"),
            PaletteAction::Docs,
        ),
        row(
            IconName::GitGraph,
            t("palette.commands.git"),
            t("palette.commands.git_why"),
            PaletteAction::History,
        ),
        row(
            IconName::Smartphone,
            t("palette.commands.devices"),
            t("palette.commands.devices_why"),
            PaletteAction::Devices,
        ),
        row(
            IconName::Gauge,
            t("palette.commands.usage"),
            t("palette.commands.usage_why"),
            PaletteAction::Usage,
        ),
        row(
            IconName::KeyRound,
            t("palette.commands.providers"),
            t("palette.commands.providers_why"),
            PaletteAction::Providers,
        ),
        row(
            IconName::Settings,
            t("palette.commands.settings"),
            keyed(t("palette.commands.settings_why"), &ws::OpenSettings, None),
            PaletteAction::Settings,
        ),
        row(
            IconName::Server,
            t("workspace.machines.add"),
            t("palette.commands.add_machine_why"),
            PaletteAction::AddMachine,
        ),
        row(
            IconName::Settings,
            t("palette.commands.open_keymap"),
            t("palette.commands.open_keymap_why"),
            PaletteAction::OpenKeymap,
        ),
        row(
            IconName::RotateCcwClock,
            t("palette.commands.reload_keymap"),
            t("palette.commands.reload_keymap_why"),
            PaletteAction::ReloadKeymap,
        ),
        row(
            IconName::CircleCheck,
            t("palette.commands.setup"),
            t("palette.commands.setup_why"),
            PaletteAction::Setup,
        ),
        row(
            IconName::Sparkles,
            t("palette.commands.welcome"),
            t("palette.commands.welcome_why"),
            PaletteAction::Welcome,
        ),
        row(
            IconName::Folder,
            t("palette.commands.browse"),
            keyed(t("palette.commands.browse_why"), &ws::OpenExplorer, None),
            PaletteAction::OpenExplorer,
        ),
        row(
            IconName::Terminal,
            t("palette.commands.install_gsd"),
            t("palette.commands.install_gsd_why"),
            PaletteAction::InstallGsd,
        ),
        #[cfg(target_os = "linux")]
        row(
            IconName::Terminal,
            t("palette.commands.desktop_entry_install"),
            t("palette.commands.desktop_entry_install_why"),
            PaletteAction::DesktopEntry { install: true },
        ),
        #[cfg(target_os = "linux")]
        row(
            IconName::Terminal,
            t("palette.commands.desktop_entry_remove"),
            t("palette.commands.desktop_entry_remove_why"),
            PaletteAction::DesktopEntry { install: false },
        ),
        row(
            IconName::Plus,
            t("palette.commands.new_session"),
            keyed(
                t("palette.commands.new_session_why"),
                &ws::NewTab,
                Some(session::CONTEXT),
            ),
            PaletteAction::NewTab,
        ),
        row(
            IconName::Bot,
            t("palette.commands.new_agent_tab"),
            keyed(t("palette.commands.new_agent_tab_why"), &ws::NewTab, None),
            PaletteAction::NewTab,
        ),
        row(
            IconName::SquareTerminal,
            t("palette.commands.new_terminal_tab"),
            keyed(
                t("palette.commands.new_terminal_tab_why"),
                &ws::NewTerminalTab,
                None,
            ),
            PaletteAction::NewTerminalTab,
        ),
        row(
            IconName::PenTool,
            t("palette.commands.new_canvas_tab"),
            keyed(
                t("palette.commands.new_canvas_tab_why"),
                &ws::NewCanvasTab,
                None,
            ),
            PaletteAction::NewCanvasTab,
        ),
        row(
            IconName::Building2,
            t("palette.commands.tower"),
            t("palette.commands.tower_why"),
            PaletteAction::Screen(gentle_core::commands::Screen::Tower),
        ),
        row(
            IconName::LayoutDashboard,
            t("palette.commands.tile"),
            keyed(t("palette.commands.tile_why"), &ws::TilePane, None),
            PaletteAction::TilePane,
        ),
        row(
            IconName::Columns2,
            t("palette.commands.split_right"),
            keyed(t("palette.commands.split_right_why"), &ws::SplitRight, None),
            PaletteAction::SplitRight,
        ),
        row(
            IconName::Columns2,
            t("palette.commands.split_left"),
            keyed(t("palette.commands.split_left_why"), &ws::SplitLeft, None),
            PaletteAction::SplitLeft,
        ),
        row(
            IconName::Rows2,
            t("palette.commands.split_down"),
            keyed(t("palette.commands.split_down_why"), &ws::SplitDown, None),
            PaletteAction::SplitDown,
        ),
        row(
            IconName::Rows2,
            t("palette.commands.split_up"),
            keyed(t("palette.commands.split_up_why"), &ws::SplitUp, None),
            PaletteAction::SplitUp,
        ),
        row(
            IconName::ArrowLeft,
            t("palette.commands.focus_left"),
            keyed(
                t("palette.commands.focus_left_why"),
                &ws::FocusPaneLeft,
                None,
            ),
            PaletteAction::FocusPaneLeft,
        ),
        row(
            IconName::ArrowRight,
            t("palette.commands.focus_right"),
            keyed(
                t("palette.commands.focus_right_why"),
                &ws::FocusPaneRight,
                None,
            ),
            PaletteAction::FocusPaneRight,
        ),
        row(
            IconName::ArrowUp,
            t("palette.commands.focus_up"),
            keyed(t("palette.commands.focus_up_why"), &ws::FocusPaneUp, None),
            PaletteAction::FocusPaneUp,
        ),
        row(
            IconName::ArrowDown,
            t("palette.commands.focus_down"),
            keyed(
                t("palette.commands.focus_down_why"),
                &ws::FocusPaneDown,
                None,
            ),
            PaletteAction::FocusPaneDown,
        ),
        row(
            IconName::ArrowLeftRight,
            t("palette.commands.resize_left"),
            keyed(
                t("palette.commands.resize_left_why"),
                &ws::ResizePaneLeft,
                None,
            ),
            PaletteAction::ResizePaneLeft,
        ),
        row(
            IconName::ArrowLeftRight,
            t("palette.commands.resize_right"),
            keyed(
                t("palette.commands.resize_right_why"),
                &ws::ResizePaneRight,
                None,
            ),
            PaletteAction::ResizePaneRight,
        ),
        row(
            IconName::ArrowUpDown,
            t("palette.commands.resize_up"),
            keyed(t("palette.commands.resize_up_why"), &ws::ResizePaneUp, None),
            PaletteAction::ResizePaneUp,
        ),
        row(
            IconName::ArrowUpDown,
            t("palette.commands.resize_down"),
            keyed(
                t("palette.commands.resize_down_why"),
                &ws::ResizePaneDown,
                None,
            ),
            PaletteAction::ResizePaneDown,
        ),
        row(
            IconName::LayoutDashboard,
            t("palette.commands.pane_mode"),
            keyed(
                t("palette.commands.pane_mode_why"),
                &ws::TogglePaneMode,
                None,
            ),
            PaletteAction::TogglePaneMode,
        ),
        row(
            IconName::Bot,
            t("palette.commands.new_agent_pane"),
            keyed(
                t("palette.commands.new_agent_pane_why"),
                &ws::NewAgentPane,
                None,
            ),
            PaletteAction::NewAgentPane,
        ),
        row(
            IconName::SquareTerminal,
            t("palette.commands.new_terminal_pane"),
            keyed(
                t("palette.commands.new_terminal_pane_why"),
                &ws::NewTerminalPane,
                None,
            ),
            PaletteAction::NewTerminalPane,
        ),
        row(
            IconName::ExternalLink,
            t("palette.commands.move_to_new_tab"),
            t("palette.commands.move_to_new_tab_why"),
            PaletteAction::MoveToNewTab,
        ),
        row(
            IconName::Ungroup,
            t("palette.commands.unsplit_tab"),
            t("palette.commands.unsplit_tab_why"),
            PaletteAction::UnsplitTab,
        ),
        row(
            IconName::X,
            t("palette.commands.close_pane"),
            keyed(t("palette.commands.close_pane_why"), &ws::ClosePane, None),
            PaletteAction::ClosePane,
        ),
        row(
            IconName::RotateCcwClock,
            t("palette.commands.reopen_closed"),
            keyed(
                t("palette.commands.reopen_closed_why"),
                &ws::ReopenClosed,
                None,
            ),
            PaletteAction::ReopenClosed,
        ),
        match tab_layout {
            TabLayout::Horizontal => row(
                IconName::PanelLeft,
                t("palette.commands.tabs_vertical"),
                t("palette.commands.tabs_vertical_why"),
                PaletteAction::SetTabLayout(TabLayout::Vertical),
            ),
            TabLayout::Vertical => row(
                IconName::List,
                t("palette.commands.tabs_horizontal"),
                t("palette.commands.tabs_horizontal_why"),
                PaletteAction::SetTabLayout(TabLayout::Horizontal),
            ),
        },
        row(
            IconName::PanelRight,
            t("palette.commands.layout_minimal"),
            t("palette.commands.layout_minimal_why"),
            PaletteAction::SetLayoutPreset(crate::features::workspaces::LayoutPreset::Minimal),
        ),
        row(
            IconName::LayoutDashboard,
            t("palette.commands.layout_expanded"),
            t("palette.commands.layout_expanded_why"),
            PaletteAction::SetLayoutPreset(crate::features::workspaces::LayoutPreset::Expanded),
        ),
        row(
            IconName::Files,
            t("palette.commands.files"),
            t("palette.commands.files_why"),
            PaletteAction::OpenFiles,
        ),
        row(
            IconName::GitBranch,
            t("palette.commands.git_changes"),
            t("palette.commands.git_changes_why"),
            PaletteAction::OpenGit,
        ),
        row(
            IconName::PanelRight,
            t("palette.commands.toggle_sidebar"),
            keyed(
                t("palette.commands.toggle_sidebar_why"),
                &ws::ToggleSidebar,
                None,
            ),
            PaletteAction::ToggleSidebar,
        ),
        row(
            IconName::MessageSquare,
            t("palette.commands.focus_composer"),
            keyed(
                t("palette.commands.focus_composer_why"),
                &ws::FocusComposer,
                None,
            ),
            PaletteAction::FocusComposer,
        ),
        row(
            IconName::Files,
            t("palette.commands.focus_files"),
            keyed(t("palette.commands.focus_files_why"), &ws::FocusFiles, None),
            PaletteAction::FocusFiles,
        ),
        row(
            IconName::Diff,
            t("palette.commands.focus_changes"),
            keyed(
                t("palette.commands.focus_changes_why"),
                &ws::FocusChanges,
                None,
            ),
            PaletteAction::FocusChanges,
        ),
        row(
            IconName::ArrowRight,
            t("palette.commands.next_tab"),
            keyed(t("palette.commands.next_tab_why"), &ws::NextTab, None),
            PaletteAction::NextTab,
        ),
        row(
            IconName::ArrowLeft,
            t("palette.commands.prev_tab"),
            keyed(t("palette.commands.prev_tab_why"), &ws::PrevTab, None),
            PaletteAction::PrevTab,
        ),
        row(
            IconName::ArrowRight,
            t("palette.commands.next_workspace"),
            keyed(
                t("palette.commands.next_workspace_why"),
                &ws::NextWorkspace,
                None,
            ),
            PaletteAction::NextWorkspace,
        ),
        row(
            IconName::ArrowLeft,
            t("palette.commands.prev_workspace"),
            keyed(
                t("palette.commands.prev_workspace_why"),
                &ws::PrevWorkspace,
                None,
            ),
            PaletteAction::PrevWorkspace,
        ),
        row(
            IconName::Bot,
            t("palette.commands.next_agent"),
            keyed(t("palette.commands.next_agent_why"), &ws::NextAgent, None),
            PaletteAction::NextAgent,
        ),
        row(
            IconName::Bot,
            t("palette.commands.prev_agent"),
            keyed(t("palette.commands.prev_agent_why"), &ws::PrevAgent, None),
            PaletteAction::PrevAgent,
        ),
        row(
            IconName::ArrowDown,
            t("palette.commands.focus_next_pane"),
            keyed(
                t("palette.commands.focus_next_pane_why"),
                &ws::FocusNextPane,
                None,
            ),
            PaletteAction::FocusNextPane,
        ),
        row(
            IconName::ArrowUp,
            t("palette.commands.focus_prev_pane"),
            keyed(
                t("palette.commands.focus_prev_pane_why"),
                &ws::FocusPrevPane,
                None,
            ),
            PaletteAction::FocusPrevPane,
        ),
    ];
    let tabs: [&dyn Action; 9] = [
        &ws::ActivateTab1,
        &ws::ActivateTab2,
        &ws::ActivateTab3,
        &ws::ActivateTab4,
        &ws::ActivateTab5,
        &ws::ActivateTab6,
        &ws::ActivateTab7,
        &ws::ActivateTab8,
        &ws::ActivateTab9,
    ];
    for (n, action) in (1..=9).zip(tabs) {
        rows.push(row(
            IconName::Hash,
            format!("{} {n}", t("palette.commands.go_to_tab")),
            keyed(t("palette.commands.go_to_tab_why"), action, None),
            PaletteAction::ActivateTab(n),
        ));
    }
    rows.push(row(
        IconName::PanelLeft,
        t("palette.commands.browse_tabs"),
        keyed(t("palette.commands.browse_tabs_why"), &ws::BrowseTabs, None),
        PaletteAction::BrowseTabs,
    ));
    if tab_layout == TabLayout::Vertical {
        rows.push(row(
            IconName::PanelLeft,
            t("palette.commands.compact_sidebar"),
            keyed(
                t("palette.commands.compact_sidebar_why"),
                &ws::ToggleCompactSidebar,
                None,
            ),
            PaletteAction::ToggleCompactSidebar,
        ));
    }
    rows
}

/// The rows of the browser card that had the keyboard: what it can do now.
/// A maximized card restores, a floating one maximizes (a docked one stays
/// in its column); any hides or closes.
pub(super) fn card_rows(card: BrowserCard, cx: &App) -> Vec<Row> {
    let BrowserCard {
        stage,
        title,
        maximized,
        docked,
    } = card;
    let row = |icon, name: String, detail: String, command| Row {
        icon,
        title: name,
        meta: String::new(),
        detail,
        group: language::text(cx, "palette.group.browser_card"),
        action: PaletteAction::BrowserCard { stage, command },
        pending: false,
        workspace: None,
        current: false,
    };
    let mut rows = Vec::new();
    if maximized {
        rows.push(row(
            IconName::Minimize2,
            language::text(cx, "palette.card.restore"),
            format!("{title} {}", language::text(cx, "palette.card.restore_why")),
            CardCommand::Restore,
        ));
    } else if !docked {
        rows.push(row(
            IconName::Maximize2,
            language::text(cx, "palette.card.maximize"),
            format!(
                "{title} {}",
                language::text(cx, "palette.card.maximize_why")
            ),
            CardCommand::Maximize,
        ));
    }
    rows.push(row(
        IconName::Minus,
        language::text(cx, "palette.card.hide"),
        format!("{title} {}", language::text(cx, "palette.card.hide_why")),
        CardCommand::Hide,
    ));
    rows.push(row(
        IconName::X,
        language::text(cx, "palette.card.close"),
        format!("{title} {}", language::text(cx, "palette.card.close_why")),
        CardCommand::Close,
    ));
    rows
}

/// The row of a slash command: `None` for commands that do nothing over RPC;
/// terminal-only Gentle Shell ones open their native screen if available;
/// unsupported commands stay visible as disabled SOON rows.
pub(super) fn command_row(command: SlashCommand, cx: &App) -> Option<Row> {
    let pending = command.is_soon();
    let SlashCommand {
        name,
        description: detail,
        source,
        ..
    } = command;
    if commands::hidden(&name) {
        return None;
    }
    // The app's own built-ins carry a text key here; a backend command brings
    // its own sentence.
    let detail = match session::builtins::description_key(&name) {
        Some(key) => language::text(cx, key),
        None => detail,
    };
    let (group, icon) = if name.starts_with("skill:") {
        (language::text(cx, "palette.group.skills"), IconName::Zap)
    } else if name.starts_with("gentle:") {
        (
            language::text(cx, "palette.group.gentle_commands"),
            IconName::Command,
        )
    } else {
        (
            language::text(cx, "palette.group.commands"),
            IconName::Command,
        )
    };
    let action = match commands::route(&name) {
        Some(screen) => PaletteAction::Screen(screen),
        None => PaletteAction::Command(name.clone()),
    };
    Some(Row {
        icon,
        title: format!("/{name}"),
        // A skill says where it comes from in place of SOON (skills are never
        // pending).
        meta: if pending {
            language::text(cx, "palette.soon")
        } else if let Some(source) = &source {
            session::skill_source_text(source, cx)
        } else {
            String::new()
        },
        detail,
        group,
        action,
        pending,
        workspace: None,
        current: false,
    })
}

#[cfg(test)]
mod tests {
    use gentle_core::commands::{Screen, SlashCommand};
    use gpui_kit::{App, KeyBinding, TestAppContext};

    use super::super::{BrowserCard, CardCommand, PaletteAction, TabLayout};
    use super::{card_rows, command_row, screen_rows};
    use crate::features::session;
    use crate::features::workspace::{
        ContinueLastSession, NewTab, NextAgent, NextWorkspace, ToggleCompactSidebar, ToggleSidebar,
    };

    /// A row's detail and action, from the rows for `layout` right now.
    fn row(
        cx: &mut TestAppContext,
        layout: TabLayout,
        title: &str,
    ) -> Option<(String, PaletteAction)> {
        cx.update(|cx| {
            screen_rows(layout, cx)
                .into_iter()
                .find(|row| row.title == title)
                .map(|row| (row.detail, row.action))
        })
    }

    fn command(name: &str, detail: &str, terminal: bool) -> SlashCommand {
        SlashCommand {
            name: name.into(),
            description: detail.into(),
            terminal,
            pending: false,
            source: None,
        }
    }

    fn action(name: &str, cx: &App) -> Option<PaletteAction> {
        command_row(command(name, "detail", false), cx).map(|row| row.action)
    }

    #[gpui::test]
    fn tab_placement_command_matches_current_layout(cx: &mut TestAppContext) {
        for (current, expected_title, target, absent) in [
            (
                TabLayout::Horizontal,
                "View: Show tabs vertically",
                TabLayout::Vertical,
                "View: Show tabs horizontally",
            ),
            (
                TabLayout::Vertical,
                "View: Show tabs horizontally",
                TabLayout::Horizontal,
                "View: Show tabs vertically",
            ),
        ] {
            let rows = cx.update(|cx| screen_rows(current, cx));
            assert!(rows.iter().any(|row| {
                row.title == expected_title && row.action == PaletteAction::SetTabLayout(target)
            }));
            assert!(!rows.iter().any(|row| row.title == absent));
        }
    }

    /// The workspace and agent commands show the keys bound to them now
    /// (read from the live keymap), and none when unbound.
    #[gpui::test]
    fn workspace_and_agent_commands_show_their_live_keys(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.bind_keys([
                KeyBinding::new("ctrl-alt-]", NextWorkspace, None),
                KeyBinding::new("ctrl-space ]", NextAgent, None),
            ])
        });
        let (chord, sequence) = if cfg!(target_os = "macos") {
            ("⌃⌥]", "⌃Space ]")
        } else {
            ("Ctrl+Alt+]", "Ctrl+Space ]")
        };
        let layout = TabLayout::Horizontal;
        assert_eq!(
            row(cx, layout, "Next workspace"),
            Some((
                format!("Switch to the next workspace in the sidebar ({chord})"),
                PaletteAction::NextWorkspace
            ))
        );
        assert_eq!(
            row(cx, layout, "Previous workspace"),
            Some((
                "Switch to the previous workspace in the sidebar".to_string(),
                PaletteAction::PrevWorkspace
            ))
        );
        assert_eq!(
            row(cx, layout, "Next agent"),
            Some((
                format!("Switch to the next agent tab in this workspace ({sequence})"),
                PaletteAction::NextAgent
            ))
        );
        assert_eq!(
            row(cx, layout, "Previous agent"),
            Some((
                "Switch to the previous agent tab in this workspace".to_string(),
                PaletteAction::PrevAgent
            ))
        );
    }

    /// Continue last session names the keys bound to it right now, and its
    /// description alone while the action is unbound.
    #[gpui::test]
    fn continue_last_session_command_shows_its_live_keys(cx: &mut TestAppContext) {
        let layout = TabLayout::Horizontal;
        let description = "Resume the newest session of this workspace not already open";
        assert_eq!(
            row(cx, layout, "Continue last session"),
            Some((description.to_string(), PaletteAction::ContinueLastSession))
        );
        cx.update(|cx| cx.bind_keys([KeyBinding::new("ctrl-alt-c", ContinueLastSession, None)]));
        let expected = cx.update(|cx| {
            crate::shared::ui::with_action_keys(description, &ContinueLastSession, None, cx)
                .to_string()
        });
        assert_ne!(expected, description);
        assert_eq!(
            row(cx, layout, "Continue last session"),
            Some((expected, PaletteAction::ContinueLastSession))
        );
    }

    #[gpui::test]
    fn backend_commands_skip_dead_ones_and_open_native_screens(cx: &mut TestAppContext) {
        cx.update(|cx| {
            assert_eq!(action("gentle:desktop", cx), None);
            assert_eq!(action("gentle-ui:event", cx), None);
            assert_eq!(action("gentle:guide", cx), None);
            assert_eq!(action("gentle:panel", cx), None);
            assert_eq!(
                command_row(command("tree", "Pending", false), cx)
                    .unwrap()
                    .meta,
                "SOON"
            );
            let mut future = command("gentle:future-terminal", "Future", false);
            future.pending = gentle_core::commands::extension_pending(&future.name, Some(false));
            assert_eq!(command_row(future, cx).unwrap().meta, "SOON");
            let mut external = command("custom:command", "Third-party command", false);
            external.pending =
                gentle_core::commands::extension_pending(&external.name, Some(false));
            let row = command_row(external, cx).unwrap();
            assert!(row.meta.is_empty());
            assert_eq!(row.action, PaletteAction::Command("custom:command".into()));
            assert_eq!(
                action("gentle:usage", cx),
                Some(PaletteAction::Screen(Screen::Usage))
            );
            assert_eq!(
                action("gentle:profiles", cx),
                Some(PaletteAction::Screen(Screen::Profiles))
            );
            assert_eq!(
                action("gentle:doctor", cx),
                Some(PaletteAction::Command("gentle:doctor".into()))
            );
            let row = command_row(command("gentle:stats", "Local stats", false), cx).unwrap();
            assert_eq!(
                (row.title.as_str(), row.detail.as_str(), row.meta.as_str()),
                ("/gentle:stats", "Local stats", "")
            );
        });
    }

    #[gpui::test]
    fn a_skill_row_says_where_the_skill_comes_from(cx: &mut TestAppContext) {
        use gentle_core::skill_source::{SkillScope, SkillSource};
        cx.update(|cx| {
            let meta = |source| {
                let mut skill = command("skill:docs", "Writes docs", false);
                skill.source = Some(source);
                command_row(skill, cx).unwrap().meta
            };
            assert_eq!(
                meta(SkillSource::Package {
                    spec: "npm:pi-btw".into(),
                    scope: Some(SkillScope::Project),
                }),
                "npm:pi-btw · project"
            );
            assert_eq!(
                meta(SkillSource::Launch {
                    from: "gentle-pi".into()
                }),
                "gentle-pi · loaded at launch"
            );
            assert_eq!(meta(SkillSource::Unknown), "unknown source");
        });
    }

    #[gpui::test]
    fn browser_card_offers_what_it_can_do_now(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let actions = |maximized, docked| {
                card_rows(
                    BrowserCard {
                        stage: 3,
                        title: "localhost:5173".into(),
                        maximized,
                        docked,
                    },
                    cx,
                )
                .into_iter()
                .map(|row| row.action)
                .collect::<Vec<_>>()
            };
            let card = |command| PaletteAction::BrowserCard { stage: 3, command };
            let (hide, close) = (card(CardCommand::Hide), card(CardCommand::Close));
            assert_eq!(
                actions(false, false),
                [card(CardCommand::Maximize), hide.clone(), close.clone()]
            );
            assert_eq!(
                actions(true, false),
                [card(CardCommand::Restore), hide.clone(), close.clone()]
            );
            assert_eq!(actions(false, true), [hide, close]);
        });
    }

    /// "New session" opens it in a new agent tab (⌘N in an agent), never in
    /// place of the conversation shown.
    #[gpui::test]
    fn new_session_opens_a_new_agent_tab(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.bind_keys([
                KeyBinding::new("ctrl-alt-t", NewTab, None),
                KeyBinding::new("ctrl-alt-n", NewTab, Some(session::CONTEXT)),
            ])
        });
        let keys = if cfg!(target_os = "macos") {
            "⌃⌥N"
        } else {
            "Ctrl+Alt+N"
        };
        assert_eq!(
            row(cx, TabLayout::Horizontal, "New session"),
            Some((
                format!("A fresh conversation in a new agent tab ({keys})"),
                PaletteAction::NewTab
            ))
        );
    }

    /// A row names the keys bound to its command right now: none while
    /// nothing runs it, the bound keys once something does. Compacting the
    /// tab sidebar is offered only with vertical tabs.
    #[gpui::test]
    fn rows_name_their_commands_live_keys(cx: &mut TestAppContext) {
        let files = "Show or hide Files / Changes / Branches on the right";
        let compact = "Switch the tab sidebar between its icon rail and the full panel";
        assert_eq!(
            row(cx, TabLayout::Horizontal, "Toggle Files sidebar"),
            Some((files.to_string(), PaletteAction::ToggleSidebar))
        );
        assert_eq!(
            row(cx, TabLayout::Vertical, "Compact or expand the tab sidebar"),
            Some((compact.to_string(), PaletteAction::ToggleCompactSidebar))
        );
        assert_eq!(
            row(
                cx,
                TabLayout::Horizontal,
                "Compact or expand the tab sidebar"
            ),
            None
        );
        cx.update(|cx| {
            cx.bind_keys([
                KeyBinding::new("ctrl-alt-7", ToggleSidebar, None),
                KeyBinding::new("ctrl-space shift-b", ToggleCompactSidebar, None),
            ])
        });
        let (seven, leader) = if cfg!(target_os = "macos") {
            ("⌃⌥7", "⌃Space ⇧B")
        } else {
            ("Ctrl+Alt+7", "Ctrl+Space Shift+B")
        };
        assert_eq!(
            row(cx, TabLayout::Vertical, "Toggle Files sidebar"),
            Some((format!("{files} ({seven})"), PaletteAction::ToggleSidebar))
        );
        assert_eq!(
            row(cx, TabLayout::Vertical, "Compact or expand the tab sidebar"),
            Some((
                format!("{compact} ({leader})"),
                PaletteAction::ToggleCompactSidebar
            ))
        );
    }

    #[gpui::test]
    fn built_in_rows_draw_the_description_of_the_interface_language(cx: &mut TestAppContext) {
        cx.update(|cx| {
            // Whatever sentence the row was built with, a built-in draws the
            // catalog's text for its key.
            let row =
                command_row(command("compact", "session.builtins.compact", false), cx).unwrap();
            assert_eq!(
                row.detail,
                "Compact the conversation context (optional: what to keep)"
            );
            // A backend command keeps the sentence it came with.
            let row =
                command_row(command("custom:command", "Third-party command", false), cx).unwrap();
            assert_eq!(row.detail, "Third-party command");
        });
    }

    #[gpui::test]
    fn terminal_only_pi_built_ins_are_marked(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let row = command_row(command("tree", "Navigate session tree", true), cx).unwrap();
            assert_eq!(row.meta, "SOON");
            assert_eq!(row.action, PaletteAction::Command("tree".into()));
            assert_eq!(
                command_row(command("tree", "Tree", false), cx)
                    .unwrap()
                    .meta,
                "SOON"
            );
        });
    }

    #[gpui::test]
    fn native_pi_screens_are_not_marked_terminal(cx: &mut TestAppContext) {
        cx.update(|cx| {
            for (name, screen) in [
                ("model", Screen::Model),
                ("thinking", Screen::Thinking),
                ("settings", Screen::Settings),
                ("resume", Screen::Resume),
                ("login", Screen::Login),
                ("logout", Screen::Logout),
                ("session", Screen::SessionInfo),
                ("fork", Screen::Fork),
                ("hotkeys", Screen::Hotkeys),
                ("changelog", Screen::Changelog),
                ("bug", Screen::Bug),
                ("gentle:music", Screen::Music),
                ("gentle:customize", Screen::Settings),
                ("history", Screen::PromptHistory),
                ("gentle:persona", Screen::Persona),
                ("gentle:status", Screen::Status),
                ("gentle:mode", Screen::Permission),
                ("gentle:yolo", Screen::Permission),
                ("gentle:review-mode", Screen::ReviewMode),
            ] {
                let row = command_row(command(name, "Picker", true), cx).unwrap();
                assert!(row.meta.is_empty());
                assert_eq!(row.action, PaletteAction::Screen(screen));
            }
        });
    }
}
