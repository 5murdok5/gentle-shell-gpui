//! Local report draft and links to the appropriate issue tracker.
//! No session data, credentials or diagnostic files are uploaded.

use crate::shared::button::ActionButton;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{Icon, v_flex};
use gpui_kit::*;

use super::services::changelog::Project;
use super::{
    SettingsView,
    layout::{Tone, actions, note, section_described, setting, stacked},
    navigation::SettingsPage,
};
use crate::shared::{language, ui};

pub(super) struct BugReport {
    target: Project,
    description: Entity<TextareaState>,
    _subscription: Subscription,
    copied: bool,
}

impl BugReport {
    /// Read the prompt again after a language change (the field keeps the one
    /// it was made with).
    pub(super) fn refresh_placeholder(&self, window: &mut Window, cx: &mut Context<SettingsView>) {
        let prompt = language::text(cx, "settings.general.bug_report.placeholder");
        self.description
            .update(cx, |state, cx| state.set_placeholder(prompt, window, cx));
    }

    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .placeholder(language::text(
                    cx,
                    "settings.general.bug_report.placeholder",
                ))
        });
        let subscription = cx.subscribe(&description, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.bug_report.copied = false;
                cx.notify();
            }
        });
        Self {
            target: Project::Desktop,
            description,
            _subscription: subscription,
            copied: false,
        }
    }
}

fn report(target: Project, description: &str, desktop_version: &str) -> String {
    format!(
        "## Component\n{}\n\n## Description\n{}\n\n## Environment\n- Desktop: {}\n- OS: {} ({})\n",
        target.name(),
        description.trim(),
        desktop_version,
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

impl SettingsView {
    pub(crate) fn show_bug_report(
        &mut self,
        hint: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate_to(SettingsPage::GeneralFeedback, cx);
        self.bug_report.description.update(cx, |state, cx| {
            state.set_value(hint, window, cx);
            state.focus(window, cx);
        });
    }

    pub(super) fn bug_report_section(&self, cx: &mut Context<Self>) -> Div {
        let target = self.bug_report.target;
        let description = self.bug_report.description.read(cx).value().to_string();
        let version = super::app::version(cx);
        let draft = report(target, &description, &version);
        let issues = target.issues_url();
        let projects: Vec<&str> = Project::REPORTS.iter().map(|p| p.name()).collect();
        section_described(
            IconName::Info,
            language::text(cx, "settings.general.bug_report.section"),
            language::text(cx, "settings.general.bug_report.description"),
        )
        .child(setting(
            language::text(cx, "settings.general.bug_report.project"),
            None,
            ui::segmented(
                "bug-project",
                language::text(cx, "settings.general.bug_report.project"),
                &projects,
                Project::REPORTS.iter().position(|p| *p == target),
                cx.listener(|this, index: &usize, _, cx| {
                    this.bug_report.target = Project::REPORTS[*index];
                    this.bug_report.copied = false;
                    cx.notify();
                }),
            ),
        ))
        .child(stacked(
            language::text(cx, "settings.general.bug_report.target_label"),
            None,
            div()
                .w_full()
                .min_w_0()
                .px_3()
                .py_2()
                .rounded_lg()
                .bg(ui::well())
                .border_1()
                .border_color(ui::input())
                .child(
                    Textarea::new(&self.bug_report.description)
                        .appearance(false)
                        .h(rems(112. / 16.)),
                ),
        ))
        .child(stacked(
            language::text(cx, "settings.general.bug_report.environment"),
            None,
            v_flex()
                .gap_0p5()
                .px_3()
                .py_2()
                .rounded_lg()
                .bg(ui::well())
                .font_family(ui::mono())
                .text_size(ui::code_rems(12.))
                .child(
                    div()
                        .text_color(ui::fg())
                        .child(format!("Desktop {version}")),
                )
                .child(div().text_color(ui::muted()).child(format!(
                    "{} ({})",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ))),
        ))
        .child(note(
            Tone::Info,
            language::text(cx, "settings.general.bug_report.only_copied"),
        ))
        .child(
            actions()
                .mt_3()
                .child(
                    ActionButton::new("bug-copy")
                        .secondary()
                        .small()
                        .icon(Icon::new(IconName::Copy))
                        .label(if self.bug_report.copied {
                            language::text(cx, "settings.general.bug_report.copied")
                        } else {
                            language::text(cx, "settings.general.bug_report.copy")
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(draft.clone()));
                            this.bug_report.copied = true;
                            cx.notify();
                        })),
                )
                .child(
                    ActionButton::new("bug-open")
                        .primary()
                        .small()
                        .icon(Icon::new(IconName::ExternalLink))
                        .label(language::text(
                            cx,
                            "settings.general.bug_report.open_tracker",
                        ))
                        .on_click(move |_, _, cx| cx.open_url(&issues)),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Project, report};

    #[test]
    fn draft_contains_only_explicit_description_and_environment() {
        let draft = report(Project::Pi, "  Reproduction steps  ", "0.1.28");
        assert!(draft.contains("## Component\nPi"));
        assert!(draft.contains("## Description\nReproduction steps\n"));
        assert!(draft.contains("Desktop: 0.1.28"));
        assert!(!draft.contains("sessionFile"));
    }
}
