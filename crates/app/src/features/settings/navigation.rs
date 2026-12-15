//! Category navigation for Configuration. Existing settings retain their own
//! state and persistence; this module owns only navigation and search metadata.
//!
//! The rail is a tree, as an editor's settings are: each category unfolds
//! into its pages (General into Gentle Shell, Where agents run, …), and the
//! search finds a page by its title, its category or the names of the
//! settings on it. A category with one page is a page itself.

use crate::shared::button::ActionButton;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::SettingsView;
use crate::shared::ui::ScrollArea as _;
use crate::shared::{language, ui};

/// A row of the rail's first level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Category {
    General,
    Appearance,
    Keyboard,
    Agents,
    Models,
    Devices,
    Integrations,
    RemoteAccess,
    Notifications,
    Extensions,
    Updates,
    About,
}

impl Category {
    pub const ALL: [Self; 12] = [
        Self::General,
        Self::Appearance,
        Self::Keyboard,
        Self::Agents,
        Self::Models,
        Self::Devices,
        Self::Integrations,
        Self::RemoteAccess,
        Self::Notifications,
        Self::Extensions,
        Self::Updates,
        Self::About,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::General => "settings-nav-general",
            Self::Appearance => "settings-nav-appearance",
            Self::Keyboard => "settings-nav-keyboard",
            Self::Agents => "settings-nav-agents",
            Self::Models => "settings-nav-models",
            Self::Devices => "settings-nav-devices",
            Self::Integrations => "settings-nav-integrations",
            Self::RemoteAccess => "settings-nav-remote-access",
            Self::Notifications => "settings-nav-notifications",
            Self::Extensions => "settings-nav-extensions",
            Self::Updates => "settings-nav-updates",
            Self::About => "settings-nav-about",
        }
    }

    /// The catalog key of the category's title.
    pub fn label(self) -> &'static str {
        match self {
            Self::General => "settings.nav.general",
            Self::Appearance => "settings.nav.appearance",
            Self::Keyboard => "settings.nav.keyboard",
            Self::Agents => "settings.nav.agents",
            Self::Models => "settings.nav.models",
            Self::Devices => "settings.nav.devices",
            Self::Integrations => "settings.nav.integrations",
            Self::RemoteAccess => "settings.nav.remote_access",
            Self::Notifications => "settings.nav.notifications",
            Self::Extensions => "settings.nav.extensions",
            Self::Updates => "settings.nav.updates",
            Self::About => "settings.nav.about",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings,
            Self::Appearance => IconName::Sparkles,
            Self::Keyboard => IconName::Keyboard,
            Self::Agents => IconName::ShieldCheck,
            Self::Models => IconName::Cpu,
            Self::Devices => IconName::Smartphone,
            Self::Integrations => IconName::Bot,
            Self::RemoteAccess => IconName::Globe,
            Self::Notifications => IconName::Bell,
            Self::Extensions => IconName::Layers,
            Self::Updates => IconName::RefreshCw,
            Self::About => IconName::Info,
        }
    }

    /// The category's pages, in the rail's order.
    pub fn pages(self) -> impl Iterator<Item = SettingsPage> {
        SettingsPage::ALL
            .into_iter()
            .filter(move |page| page.category() == self)
    }

    /// Whether it unfolds into more than one page.
    pub fn unfolds(self) -> bool {
        self.pages().nth(1).is_some()
    }
}

/// One page of Configuration: what the body shows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum SettingsPage {
    #[default]
    GeneralShell,
    GeneralBackend,
    GeneralWorkspaces,
    GeneralDiagnostics,
    GeneralFeedback,
    AppearanceWorkspace,
    AppearanceTools,
    AppearanceTypography,
    AppearanceThemes,
    AppearanceEffects,
    AppearanceTerminal,
    KeyboardKeymap,
    KeyboardShortcuts,
    AgentsGentleAi,
    AgentsAgentUi,
    ModelsDefaults,
    ModelsProviders,
    DevicesDevices,
    DevicesBrowser,
    IntegrationsMcp,
    IntegrationsMaestro,
    IntegrationsMusic,
    IntegrationsTower,
    RemoteAccess,
    NotificationsAlerts,
    NotificationsWater,
    Extensions,
    UpdatesNews,
    UpdatesApp,
    UpdatesTools,
    AboutApp,
    AboutCredits,
    AboutThirdParty,
}

/// A page's id, the catalog keys of its title and description, and the
/// names people search it by.
struct PageInfo {
    category: Category,
    id: &'static str,
    label: &'static str,
    description: &'static str,
    keywords: &'static str,
}

impl SettingsPage {
    /// Every page, in the rail's order.
    pub const ALL: [Self; 33] = [
        Self::GeneralShell,
        Self::GeneralBackend,
        Self::GeneralWorkspaces,
        Self::GeneralDiagnostics,
        Self::GeneralFeedback,
        Self::AppearanceWorkspace,
        Self::AppearanceTools,
        Self::AppearanceTypography,
        Self::AppearanceThemes,
        Self::AppearanceEffects,
        Self::AppearanceTerminal,
        Self::KeyboardKeymap,
        Self::KeyboardShortcuts,
        Self::AgentsGentleAi,
        Self::AgentsAgentUi,
        Self::ModelsDefaults,
        Self::ModelsProviders,
        Self::DevicesDevices,
        Self::DevicesBrowser,
        Self::IntegrationsMcp,
        Self::IntegrationsMaestro,
        Self::IntegrationsMusic,
        Self::IntegrationsTower,
        Self::RemoteAccess,
        Self::NotificationsAlerts,
        Self::NotificationsWater,
        Self::Extensions,
        Self::UpdatesNews,
        Self::UpdatesApp,
        Self::UpdatesTools,
        Self::AboutApp,
        Self::AboutCredits,
        Self::AboutThirdParty,
    ];

    fn info(self) -> PageInfo {
        use Category as C;
        let (category, id, label, description, keywords) = match self {
            Self::GeneralShell => (
                C::General,
                "settings-nav-general-shell",
                "settings.nav.general.shell",
                "settings.nav.general.shell.description",
                "gentle shell home setup requirements agent directory configuration launcher path environment initial status doctor dev binary assets routing",
            ),
            Self::GeneralBackend => (
                C::General,
                "settings-nav-general-backend",
                "settings.nav.general.backend",
                "settings.nav.general.backend.description",
                "backend wsl linux distro remote vm orbstack lima docker container where agents run",
            ),
            Self::GeneralWorkspaces => (
                C::General,
                "settings-nav-general-workspaces",
                "settings.nav.general.workspaces",
                "settings.nav.general.workspaces.description",
                "workspace workspaces close closing last tab keep ask",
            ),
            Self::GeneralDiagnostics => (
                C::General,
                "settings-nav-general-diagnostics",
                "settings.nav.general.diagnostics",
                "settings.nav.general.diagnostics.description",
                "diagnostics performance cpu memory slow record recording telemetry usage anonymous",
            ),
            Self::GeneralFeedback => (
                C::General,
                "settings-nav-general-feedback",
                "settings.nav.general.feedback",
                "settings.nav.general.feedback.description",
                "report bug feedback issue",
            ),
            Self::AppearanceWorkspace => (
                C::Appearance,
                "settings-nav-appearance-workspace",
                "settings.nav.appearance.workspace",
                "settings.nav.appearance.workspace.description",
                "window layout presets minimal expanded custom reset tabs vertical horizontal sidebar panels navigator icon rail expand compact right panel title bar utilities original controls composer input style card bar prompt pill soft conversation width full reading task tasks todo todos list checklist plan island chip line panel corner drawer board progress ring tab notices toasts language idioma",
            ),
            Self::AppearanceTools => (
                C::Appearance,
                "settings-nav-appearance-tools",
                "settings.nav.appearance.tools",
                "settings.nav.appearance.tools.description",
                "tool tools placement place reorder drag rail left right title bar commands hidden show hide visibility shortcuts files agents engram git history devices tower docs usage stats profiles sessions providers",
            ),
            Self::AppearanceTypography => (
                C::Appearance,
                "settings-nav-appearance-typography",
                "settings.nav.appearance.typography",
                "settings.nav.appearance.typography.description",
                "font fonts family typeface nerd monospace code terminal interface zoom size scale text reading desk",
            ),
            Self::AppearanceThemes => (
                C::Appearance,
                "settings-nav-appearance-themes",
                "settings.nav.appearance.themes",
                "settings.nav.appearance.themes.description",
                "theme themes color colors dark light import share link library animated background backgrounds picture image photo wallpaper video movie custom fit cover contain tile position dim parallax drop gentle pi popular fondo fondos imagen paralaje",
            ),
            Self::AppearanceEffects => (
                C::Appearance,
                "settings-nav-appearance-effects",
                "settings.nav.appearance.effects",
                "settings.nav.appearance.effects.description",
                "transparency window opacity blur glass contrast readable readability accessibility scene motion decorations typing kisses hearts particles panel borders border outline edge lines oled",
            ),
            Self::AppearanceTerminal => (
                C::Appearance,
                "settings-nav-appearance-terminal",
                "settings.nav.appearance.terminal",
                "settings.nav.appearance.terminal.description",
                "terminal theme banner rose text shell",
            ),
            Self::KeyboardKeymap => (
                C::Keyboard,
                "settings-nav-keyboard-keymap",
                "settings.nav.keyboard.keymap",
                "settings.nav.keyboard.keymap.description",
                "keyboard keymap keybindings key bindings leader ctrl space reload vim keys navigation lists file command key super windows win meta",
            ),
            Self::KeyboardShortcuts => (
                C::Keyboard,
                "settings-nav-keyboard-shortcuts",
                "settings.nav.keyboard.shortcuts",
                "settings.nav.keyboard.shortcuts.description",
                "keyboard shortcuts shortcut keys hotkeys commands changes change rebind unbind reset actions reference defaults",
            ),
            Self::AgentsGentleAi => (
                C::Agents,
                "settings-nav-agents-gentle-ai",
                "settings.nav.agents.gentle_ai",
                "settings.nav.agents.gentle_ai.description",
                "background subagents gentle ai persona permissions helpers",
            ),
            Self::AgentsAgentUi => (
                C::Agents,
                "settings-nav-agents-agent-ui",
                "settings.nav.agents.agent_ui",
                "settings.nav.agents.agent_ui.description",
                "agent ui generative proactive when asked surfaces",
            ),
            Self::ModelsDefaults => (
                C::Models,
                "settings-nav-models-defaults",
                "settings.nav.models.defaults",
                "settings.nav.models.defaults.description",
                "model models thinking effort default scoped",
            ),
            Self::ModelsProviders => (
                C::Models,
                "settings-nav-models-providers",
                "settings.nav.models.providers",
                "settings.nav.models.providers.description",
                "provider providers profile profiles routing sign-ins authentication claude bridge pro max code manage",
            ),
            Self::DevicesDevices => (
                C::Devices,
                "settings-nav-devices-devices",
                "settings.nav.devices.devices",
                "settings.nav.devices.devices.description",
                "devices device discovery phone android emulator ios simulator switches node ffmpeg sdk agent access",
            ),
            Self::DevicesBrowser => (
                C::Devices,
                "settings-nav-devices-browser",
                "settings.nav.devices.browser",
                "settings.nav.devices.browser.description",
                "browser browsers web page pages link links url open external default system safari chrome chromium canary arc dia firefox zen librewolf brave edge opera vivaldi orion inside app",
            ),
            Self::IntegrationsMcp => (
                C::Integrations,
                "settings-nav-integrations-mcp",
                "settings.nav.integrations.mcp",
                "settings.nav.integrations.mcp.description",
                "mcp servers external tools",
            ),
            Self::IntegrationsMaestro => (
                C::Integrations,
                "settings-nav-integrations-maestro",
                "settings.nav.integrations.maestro",
                "settings.nav.integrations.maestro.description",
                "maestro ui testing flows",
            ),
            Self::IntegrationsMusic => (
                C::Integrations,
                "settings-nav-integrations-music",
                "settings.nav.integrations.music",
                "settings.nav.integrations.music.description",
                "music gentle stream player instruments soundfont",
            ),
            Self::IntegrationsTower => (
                C::Integrations,
                "settings-nav-integrations-tower",
                "settings.nav.integrations.tower",
                "settings.nav.integrations.tower.description",
                "tower gentle tower sessions building floors",
            ),
            Self::RemoteAccess => (
                C::RemoteAccess,
                "settings-nav-remote-access-page",
                "settings.nav.remote_access",
                "settings.nav.remote_access.description",
                "remote access host hosting listen listening address port reach reachable pair pairing code qr link phone paired devices revoke connections network lan vpn tailscale",
            ),
            Self::NotificationsAlerts => (
                C::Notifications,
                "settings-nav-notifications-alerts",
                "settings.nav.notifications.alerts",
                "settings.nav.notifications.alerts.description",
                "notification notifications sounds alert alerts toggle status turn ended needs you context threshold preview",
            ),
            Self::NotificationsWater => (
                C::Notifications,
                "settings-nav-notifications-water",
                "settings.nav.notifications.water",
                "settings.nav.notifications.water.description",
                "water hydration reminder frequency",
            ),
            Self::Extensions => (
                C::Extensions,
                "settings-nav-extensions-packages",
                "settings.nav.extensions",
                "settings.nav.extensions.description",
                "package packages extension extensions install remove npm git local updates version management advanced",
            ),
            Self::UpdatesNews => (
                C::Updates,
                "settings-nav-updates-news",
                "settings.nav.updates.news",
                "settings.nav.updates.news.description",
                "release notes changelog history what's new",
            ),
            Self::UpdatesApp => (
                C::Updates,
                "settings-nav-updates-app",
                "settings.nav.updates.app",
                "settings.nav.updates.app.description",
                "update upgrade app version install check github restart",
            ),
            Self::UpdatesTools => (
                C::Updates,
                "settings-nav-updates-tools",
                "settings.nav.updates.tools",
                "settings.nav.updates.tools.description",
                "update upgrade versions gentle shell engram pi release install desktop rpc",
            ),
            Self::AboutApp => (
                C::About,
                "settings-nav-about-app",
                "settings.nav.about.app",
                "settings.nav.about.app.description",
                "about version license licenses mit repository repo github issues bug feedback",
            ),
            Self::AboutCredits => (
                C::About,
                "settings-nav-about-credits",
                "settings.nav.about.credits",
                "settings.nav.about.credits.description",
                "credits authors contributors thanks people",
            ),
            Self::AboutThirdParty => (
                C::About,
                "settings-nav-about-third-party",
                "settings.nav.about.third_party",
                "settings.nav.about.third_party.description",
                "third-party third party open source licenses dependencies",
            ),
        };
        PageInfo {
            category,
            id,
            label,
            description,
            keywords,
        }
    }

    pub fn category(self) -> Category {
        self.info().category
    }

    pub fn id(self) -> &'static str {
        self.info().id
    }

    /// The catalog key of the page's title.
    pub fn label(self) -> &'static str {
        self.info().label
    }

    /// The catalog key of the page's one-line description.
    pub fn description(self) -> &'static str {
        self.info().description
    }

    /// The category above the page's title (the header's breadcrumb), as
    /// the catalog key of its title. `None` for a category of one page.
    pub fn parent_label(self) -> Option<&'static str> {
        let category = self.category();
        category.unfolds().then_some(category.label())
    }

    /// Search covers the page's title and description, its category's title
    /// and commonly used setting names. It only locates a page; it never
    /// changes a setting or its storage. `text` is the interface language's
    /// text for a key, so a page is found in the language it is drawn in.
    pub fn matches_query(self, query: &str, text: &dyn Fn(&'static str) -> String) -> bool {
        let info = self.info();
        let searchable = format!(
            "{} {} {} {}",
            text(info.category.label()),
            text(info.label),
            text(info.description),
            info.keywords
        )
        .to_lowercase();

        query
            .split_whitespace()
            .all(|word| searchable.contains(&word.to_lowercase()))
    }
}

fn search_field(filter: &Entity<InputState>, query: &str, cx: &mut Context<SettingsView>) -> Div {
    ui::field()
        .w_full()
        .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(filter).appearance(false).small()),
        )
        .when(!query.is_empty(), |field| {
            field.child(
                ActionButton::new("settings-search-clear")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::X))
                    .tooltip(language::text(cx, "settings.nav.search_clear"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.settings_search.update(cx, |state, cx| {
                            state.set_value("", window, cx);
                        });
                        cx.notify();
                    })),
            )
        })
}

/// One row of the rail: a category (`icon`), or one of its pages under it.
/// `chevron` marks a category that unfolds, open or not.
fn nav_row(
    id: &'static str,
    icon: Option<IconName>,
    label: String,
    active: bool,
    chevron: Option<bool>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let nested = icon.is_none();
    div()
        .id(id)
        .role(Role::Tab)
        .aria_label(label.clone())
        .aria_selected(active)
        .when_some(chevron, |row, open| row.aria_expanded(open))
        .debug_selector(move || id.to_string())
        .w_full()
        .rounded_md()
        .cursor_pointer()
        .hover(|row| row.bg(ui::surface_hover()))
        .when(active, |row| row.bg(ui::accent().opacity(0.12)))
        .on_click(on_click)
        .child(
            h_flex()
                .items_center()
                .gap_2()
                .px_2()
                .py(if nested {
                    rems(6. / 16.)
                } else {
                    rems(8. / 16.)
                })
                .when(nested, |row| row.pl(rems(34. / 16.)))
                .when(!nested, |row| {
                    row.child(
                        div()
                            .w(rems(3. / 16.))
                            .h(rems(20. / 16.))
                            .rounded_full()
                            .bg(if active {
                                ui::accent()
                            } else {
                                gpui_kit::transparent_black()
                            }),
                    )
                })
                .children(icon.map(|icon| {
                    Icon::new(icon).small().text_color(if active {
                        ui::accent()
                    } else {
                        ui::muted()
                    })
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .text_color(if active { ui::fg() } else { ui::muted() })
                        .when(active, |title| title.font_weight(FontWeight::SEMIBOLD))
                        .child(label),
                )
                .children(chevron.map(|open| {
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .xsmall()
                    .text_color(ui::faint())
                })),
        )
        .test_support()
}

fn navigation_items(selected: SettingsPage, query: &str, cx: &mut Context<SettingsView>) -> Div {
    let text = |key: &'static str| language::text(cx, key);
    let matches: Vec<_> = SettingsPage::ALL
        .into_iter()
        .filter(|page| page.matches_query(query, &text))
        .collect();
    let searching = !query.trim().is_empty();

    let mut list = v_flex().gap_0p5().when(matches.is_empty(), |list| {
        list.child(
            div()
                .p_3()
                .text_xs()
                .text_color(ui::muted())
                .child(language::text(cx, "settings.nav.no_match")),
        )
    });
    for category in Category::ALL {
        let pages: Vec<_> = matches
            .iter()
            .copied()
            .filter(|page| page.category() == category)
            .collect();
        let Some(&first) = pages.first() else {
            continue;
        };
        let current = selected.category() == category;
        let unfolds = category.unfolds();
        // Unfolded while one of its pages is shown, or while searching (then
        // only the pages that match).
        let open = unfolds && (current || searching);
        // Its own page when it has one; otherwise stay on the page shown, or
        // go to its first.
        let target = if current { selected } else { first };
        list = list.child(nav_row(
            category.id(),
            Some(category.icon()),
            language::text(cx, category.label()),
            current && !open,
            unfolds.then_some(open),
            cx.listener(move |this, _, _, cx| this.navigate_to(target, cx)),
        ));
        if open {
            for page in pages {
                list = list.child(nav_row(
                    page.id(),
                    None,
                    language::text(cx, page.label()),
                    page == selected,
                    None,
                    cx.listener(move |this, _, _, cx| this.navigate_to(page, cx)),
                ));
            }
        }
    }
    list
}

/// Persistent desktop navigation with inline search.
pub(super) fn sidebar(
    selected: SettingsPage,
    filter: &Entity<InputState>,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
    let query = filter.read(cx).value().to_string();

    v_flex()
        .id("settings-navigation")
        .w(rems(220. / 16.))
        .h_full()
        .flex_shrink_0()
        .min_h_0()
        .bg(ui::surface())
        .child(
            v_flex()
                .px_3()
                .pt_4()
                .pb_3()
                .gap_2()
                .child(ui::section_label(language::text(
                    cx,
                    "settings.nav.categories",
                )))
                .child(search_field(filter, &query, cx)),
        )
        .child(
            v_flex()
                .id("settings-navigation-scroll")
                .role(Role::TabList)
                .aria_label(language::text(cx, "settings.nav.categories"))
                .flex_1()
                .min_h_0()
                .scroll_y()
                .px_2()
                .pb_2()
                .child(navigation_items(selected, &query, cx)),
        )
}

/// When the window is narrow, replace the left rail with an inline selector.
/// The same search field and navigation actions are reused in both layouts.
pub(super) fn compact(
    selected: SettingsPage,
    filter: &Entity<InputState>,
    expanded: bool,
    cx: &mut Context<SettingsView>,
) -> Div {
    let query = filter.read(cx).value().to_string();
    let title = match selected.parent_label() {
        Some(parent) => format!(
            "{} / {}",
            language::text(cx, parent),
            language::text(cx, selected.label())
        ),
        None => language::text(cx, selected.label()),
    };

    v_flex()
        .gap_2()
        .px_3()
        .pt_3()
        .pb_2()
        .child(
            ActionButton::new("settings-compact-picker")
                .ghost()
                .small()
                .icon(Icon::new(IconName::ChevronDown))
                .label(format!(
                    "{}: {title}",
                    language::text(cx, "settings.nav.category"),
                ))
                .tooltip(language::text(cx, "settings.nav.choose_category"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.compact_categories_open = !this.compact_categories_open;
                    cx.notify();
                })),
        )
        .when(expanded, |panel| {
            panel.child(search_field(filter, &query, cx)).child(
                div()
                    .id("settings-compact-scroll")
                    .max_h(rems(260. / 16.))
                    .scroll_y()
                    .child(navigation_items(selected, &query, cx)),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::{Category, SettingsPage};

    /// The text every page is drawn with in English: what the search sees
    /// when the interface language is the default one.
    fn english() -> impl Fn(&'static str) -> String {
        let catalog = gentle_core::locale::Catalog::builtin();
        move |key| catalog.text("en", key).to_string()
    }

    /// The first page the search lands on (Enter's), as the rail orders them.
    fn first(query: &str) -> Option<SettingsPage> {
        SettingsPage::ALL
            .into_iter()
            .find(|page| page.matches_query(query, &english()))
    }

    #[test]
    fn pages_have_unique_ids_and_a_title_and_description_in_every_language() {
        let mut ids = std::collections::HashSet::new();
        let catalog = gentle_core::locale::Catalog::builtin();
        for category in Category::ALL {
            assert!(ids.insert(category.id()), "duplicate category id");
        }
        for page in SettingsPage::ALL {
            assert!(ids.insert(page.id()), "duplicate settings page id");
            for key in [page.label(), page.description(), page.category().label()] {
                for language in ["en", "es"] {
                    assert_ne!(
                        catalog.text(language, key),
                        key,
                        "`{key}` has no `{language}` text"
                    );
                }
            }
        }
        // Every category has a page; the rail keeps their order.
        let mut order = Vec::new();
        for page in SettingsPage::ALL {
            if order.last() != Some(&page.category()) {
                order.push(page.category());
            }
        }
        assert_eq!(order, Category::ALL, "a category's pages sit together");
        // Remote access and Extensions are each their own page; the others
        // unfold.
        let leaves: Vec<_> = Category::ALL.into_iter().filter(|c| !c.unfolds()).collect();
        assert_eq!(leaves, [Category::RemoteAccess, Category::Extensions]);
        assert_eq!(SettingsPage::Extensions.parent_label(), None);
        assert_eq!(SettingsPage::RemoteAccess.parent_label(), None);
        assert_eq!(
            SettingsPage::AppearanceThemes.parent_label(),
            Some("settings.nav.appearance")
        );
    }

    #[test]
    fn searching_a_category_finds_every_one_of_its_pages() {
        for category in Category::ALL {
            let label = english()(category.label());
            for page in category.pages() {
                assert!(page.matches_query(&label, &english()), "{label} → {page:?}");
            }
        }
        assert_eq!(first("appearance"), Some(SettingsPage::AppearanceWorkspace));
    }

    #[test]
    fn searching_for_credits_or_licenses_lands_on_about() {
        assert_eq!(first("credits"), Some(SettingsPage::AboutCredits));
        assert_eq!(first("contributors"), Some(SettingsPage::AboutCredits));
        assert_eq!(first("third-party"), Some(SettingsPage::AboutThirdParty));
        assert_eq!(first("license"), Some(SettingsPage::AboutApp));
        assert_eq!(first("about"), Some(SettingsPage::AboutApp));
    }

    #[test]
    fn every_page_can_be_found_by_its_display_name() {
        for page in SettingsPage::ALL {
            let label = english()(page.label());
            assert!(
                page.matches_query(&label, &english()),
                "{label} must remain discoverable"
            );
            assert!(
                page.matches_query(&label.to_ascii_uppercase(), &english()),
                "{label} must match case-insensitively"
            );
        }
    }

    #[test]
    fn search_requires_all_terms_and_ignores_whitespace_and_case() {
        let text = english();
        let effects = SettingsPage::AppearanceEffects;
        assert!(effects.matches_query("  WiNdOw   TRANSPARENCY  ", &text));
        assert!(SettingsPage::NotificationsWater.matches_query("HYDRATION water", &text));
        assert!(SettingsPage::ModelsDefaults.matches_query("thinking effort", &text));
        assert!(!effects.matches_query("blur no-such-option", &text));
        assert!(!SettingsPage::Extensions.matches_query("theme", &text));
        for page in Category::Appearance.pages() {
            assert!(!page.matches_query("vim keys", &text));
            assert!(!page.matches_query("keymap", &text));
        }
        assert_eq!(first("this-setting-does-not-exist"), None);

        // Empty search returns every page, so clearing it restores the rail.
        for page in SettingsPage::ALL {
            assert!(page.matches_query("", &text));
            assert!(page.matches_query("  \t ", &text));
        }
    }

    #[test]
    fn settings_are_found_on_the_page_that_shows_them() {
        let locations = [
            ("water reminder", SettingsPage::NotificationsWater),
            ("hydration", SettingsPage::NotificationsWater),
            ("sounds", SettingsPage::NotificationsAlerts),
            ("claude bridge", SettingsPage::ModelsProviders),
            ("sign-ins", SettingsPage::ModelsProviders),
            ("mcp servers", SettingsPage::IntegrationsMcp),
            ("maestro", SettingsPage::IntegrationsMaestro),
            ("soundfont", SettingsPage::IntegrationsMusic),
            ("tower", SettingsPage::IntegrationsTower),
            ("terminal theme", SettingsPage::AppearanceTerminal),
            ("banner", SettingsPage::AppearanceTerminal),
            ("scene motion", SettingsPage::AppearanceEffects),
            ("blur", SettingsPage::AppearanceEffects),
            ("theme library", SettingsPage::AppearanceThemes),
            ("import theme", SettingsPage::AppearanceThemes),
            ("font", SettingsPage::AppearanceTypography),
            ("reading desk", SettingsPage::AppearanceTypography),
            ("placement", SettingsPage::AppearanceTools),
            ("vertical tabs", SettingsPage::AppearanceWorkspace),
            ("composer", SettingsPage::AppearanceWorkspace),
            ("ffmpeg", SettingsPage::DevicesDevices),
            ("firefox", SettingsPage::DevicesBrowser),
            ("persona", SettingsPage::AgentsGentleAi),
            ("agent ui", SettingsPage::AgentsAgentUi),
            ("packages npm", SettingsPage::Extensions),
            ("engram", SettingsPage::UpdatesTools),
            ("changelog", SettingsPage::UpdatesNews),
            ("vim keys", SettingsPage::KeyboardKeymap),
            ("leader", SettingsPage::KeyboardKeymap),
            ("rebind", SettingsPage::KeyboardShortcuts),
            ("wsl", SettingsPage::GeneralBackend),
            ("telemetry", SettingsPage::GeneralDiagnostics),
            ("report bug", SettingsPage::GeneralFeedback),
            ("setup", SettingsPage::GeneralShell),
        ];
        for (query, owner) in locations {
            assert!(
                owner.matches_query(query, &english()),
                "{query:?} must find {owner:?}"
            );
        }
        // Enter lands on the page that owns the setting, not on one that
        // only names it (Tool placement names every tool).
        for (query, owner) in [
            ("blur", SettingsPage::AppearanceEffects),
            ("font", SettingsPage::AppearanceTypography),
            ("hydration", SettingsPage::NotificationsWater),
            ("vim keys", SettingsPage::KeyboardKeymap),
            ("wsl", SettingsPage::GeneralBackend),
            ("engram version", SettingsPage::UpdatesTools),
        ] {
            assert_eq!(first(query), Some(owner), "{query:?}");
        }
    }

    #[test]
    fn searching_for_remote_access_lands_on_its_page() {
        for query in [
            "remote access",
            "host",
            "pairing",
            "qr code",
            "paired devices",
            "revoke",
            "listen port",
        ] {
            assert_eq!(first(query), Some(SettingsPage::RemoteAccess), "{query:?}");
        }
    }

    #[test]
    fn where_agents_run_and_devices_keep_their_first_matches() {
        for (query, owner) in [
            ("remote vm", SettingsPage::GeneralBackend),
            ("wsl", SettingsPage::GeneralBackend),
            ("where agents run", SettingsPage::GeneralBackend),
            ("phone", SettingsPage::DevicesDevices),
            ("mcp servers", SettingsPage::IntegrationsMcp),
            ("notifications", SettingsPage::NotificationsAlerts),
        ] {
            assert_eq!(first(query), Some(owner), "{query:?}");
        }
        // "devices" (Remote access's "paired devices") lands where it did
        // without Remote access: Tool placement, which names the Devices tool.
        let without_remote = SettingsPage::ALL
            .into_iter()
            .filter(|page| *page != SettingsPage::RemoteAccess)
            .find(|page| page.matches_query("devices", &english()));
        assert_eq!(first("devices"), without_remote);
    }

    #[test]
    fn the_browser_choice_is_found_under_devices_first() {
        for query in ["browser", "open pages", "firefox", "inside app", "safari"] {
            assert_eq!(
                first(query),
                Some(SettingsPage::DevicesBrowser),
                "{query:?}"
            );
        }
    }
}
