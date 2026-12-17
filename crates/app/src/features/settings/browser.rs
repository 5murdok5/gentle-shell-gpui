//! Browser for Configuration → Devices: where the pages agents open go
//! (inside the app or in the user's browser) and which browser that is. The
//! choices live in `browser::external`; the browsers found here come from
//! `platform::browsers`.

use gentle_core::web_browsers::{AgentPages, WebBrowser};
use gpui_kit::assets::IconName;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::*;

use super::SettingsView;
use super::layout::{Tone, note, section_described, setting, stacked};
use crate::features::browser::external;
use crate::platform::browsers;
use crate::shared::{language, ui};

/// The browsers found on this machine, once looked for.
#[derive(Default)]
pub(super) struct Browsers {
    found: Option<Vec<&'static WebBrowser>>,
    _task: Option<Task<()>>,
}

/// What each destination is called, as the catalog key of its label.
fn label_key(pages: AgentPages) -> &'static str {
    match pages {
        AgentPages::InApp => "settings.devices.browser.choice_in_app",
        AgentPages::Browser => "settings.devices.browser.choice_in_browser",
    }
}

impl SettingsView {
    pub(super) fn refresh_browsers(&mut self, cx: &mut Context<Self>) {
        self.browsers._task = Some(cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async { browsers::detect() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.browsers.found = Some(found.into_iter().map(|i| i.browser).collect());
                cx.notify();
            });
        }));
    }

    pub(super) fn browser_section(&self, cx: &mut Context<Self>) -> Div {
        let pages = external::agent_pages(cx);
        let labels: Vec<String> = AgentPages::ALL
            .iter()
            .map(|choice| language::text(cx, label_key(*choice)))
            .collect();
        let section = section_described(
            IconName::Globe,
            language::text(cx, "settings.devices.browser.section"),
            language::text(cx, "settings.devices.browser.description"),
        )
        .child(setting(
            language::text(cx, "settings.devices.browser.open_pages"),
            None,
            ui::segmented(
                "agent-pages",
                language::text(cx, "settings.devices.browser.open_pages"),
                &labels,
                AgentPages::ALL.iter().position(|p| *p == pages),
                cx.listener(|_, index: &usize, _, cx| {
                    external::set_agent_pages(AgentPages::ALL[*index], cx);
                    cx.notify();
                }),
            ),
        ));
        if pages != AgentPages::Browser {
            return section.child(div().pt_2().child(note(
                Tone::Info,
                language::text(cx, "settings.devices.browser.choose_browser"),
            )));
        }
        section.child(stacked(
            language::text(cx, "settings.devices.browser.which"),
            None,
            self.browser_list(cx),
        ))
    }

    /// System default, then every browser found here; the chosen one has
    /// the check.
    fn browser_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(found) = &self.browsers.found else {
            return h_flex()
                .pt_1()
                .gap_2()
                .text_xs()
                .text_color(ui::muted())
                .child(Spinner::new().xsmall().color(ui::accent()))
                .child(language::text(cx, "settings.devices.browser.looking"))
                .into_any_element();
        };
        let chosen = external::browser(cx);
        let mut choices: Vec<Option<&'static WebBrowser>> = vec![None];
        choices.extend(found.iter().copied().map(Some));
        // A saved browser that isn't here any more still shows, so the
        // choice is visible (the system's default opens pages meanwhile).
        if let Some(browser) = chosen
            && !found.iter().any(|b| b.id == browser.id)
        {
            choices.push(Some(browser));
        }
        let missing = |browser: &WebBrowser| !found.iter().any(|b| b.id == browser.id);
        v_flex()
            .pt_1()
            .max_w(rems(420. / 16.))
            .children(choices.into_iter().enumerate().map(|(ix, choice)| {
                let selected = choice.map(|b| b.id) == chosen.map(|b| b.id);
                let label = match choice {
                    None => language::text(cx, "settings.devices.browser.system_default"),
                    Some(browser) if missing(browser) => format!(
                        "{} ({})",
                        browser.name,
                        language::text(cx, "settings.devices.browser.not_found")
                    ),
                    Some(browser) => browser.name.to_string(),
                };
                let aria = label.clone();
                ui::picker_row(
                    ("external-browser", ix),
                    false,
                    selected,
                    Some(if choice.is_none() {
                        IconName::Globe
                    } else {
                        IconName::ArrowUpRight
                    }),
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .text_color(if selected { ui::fg() } else { ui::muted() })
                        .child(label),
                )
                .role(Role::ListBoxOption)
                .aria_label(aria)
                .aria_selected(selected)
                .on_click(cx.listener(move |_, _, _, cx| {
                    external::set_browser(choice, cx);
                    cx.notify();
                }))
                .test_support()
            }))
            .into_any_element()
    }
}
