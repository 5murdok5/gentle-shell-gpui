//! The Diagnostics section: record what the app uses while a problem
//! happens, then show the file to attach to an issue; and the crash log,
//! once the app has left one.

use crate::shared::button::ActionButton;
use gpui_kit::assets::IconName;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Icon, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::SettingsView;
use super::layout::{actions, section_described};
use crate::{
    features::diagnostics,
    shared::{language, ui},
};

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl SettingsView {
    pub(super) fn diagnostics_section(&self, cx: &mut Context<Self>) -> Div {
        let running = diagnostics::recording(cx).map(file_name);
        let latest = diagnostics::latest();
        let crash_log = diagnostics::crash::path().filter(|path| path.is_file());
        let status = match (&running, &latest) {
            (Some(name), _) => h_flex()
                .gap_2()
                .text_color(ui::warning())
                .child(ui::pulse(div().size_2().rounded_full().bg(ui::warning())))
                .child(format!(
                    "{} {name}",
                    language::text(cx, "settings.general.diagnostics.recording_to")
                )),
            (None, Some(path)) => h_flex().text_color(ui::muted()).child(format!(
                "{} {}",
                language::text(cx, "settings.general.diagnostics.last_recording"),
                file_name(path)
            )),
            (None, None) => h_flex()
                .text_color(ui::faint())
                .child(language::text(cx, "settings.general.diagnostics.none")),
        };
        let primary = if running.is_some() {
            ActionButton::new("diagnostics-stop")
                .primary()
                .small()
                .icon(Icon::new(IconName::Square))
                .label(language::text(cx, "settings.general.diagnostics.stop"))
                .on_click(cx.listener(|_, _, _, cx| {
                    diagnostics::stop_recording(cx);
                    if let Some(path) = diagnostics::latest() {
                        cx.reveal_path(&path);
                    }
                    cx.notify();
                }))
        } else {
            ActionButton::new("diagnostics-start")
                .secondary()
                .small()
                .icon(Icon::new(IconName::Play))
                .label(language::text(cx, "settings.general.diagnostics.start"))
                .on_click(cx.listener(|_, _, window, cx| {
                    if let Err(error) = diagnostics::start_recording(cx) {
                        window.push_notification(Notification::warning(error), cx);
                    }
                    cx.notify();
                }))
        };
        section_described(
            IconName::Activity,
            language::text(cx, "settings.general.diagnostics.section"),
            language::text(cx, "settings.general.diagnostics.description"),
        )
        .child(
            div()
                .px_3()
                .py_2()
                .rounded_lg()
                .bg(ui::well())
                .text_xs()
                .child(status),
        )
        .child(
            actions()
                .mt_3()
                .when_some(latest.filter(|_| running.is_none()), |row, path| {
                    row.child(
                        ActionButton::new("diagnostics-show")
                            .secondary()
                            .small()
                            .icon(Icon::new(IconName::FolderOpen))
                            .label(language::text(cx, "settings.general.diagnostics.show_last"))
                            .on_click(move |_, _, cx| cx.reveal_path(&path)),
                    )
                })
                .child(primary),
        )
        .when_some(crash_log, |column, path| {
            column.child(
                v_flex()
                    .mt_3()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(ui::warning().opacity(0.08))
                    .text_xs()
                    .child(div().text_color(ui::muted()).child(language::text(
                        cx,
                        "settings.general.diagnostics.crash_hint",
                    )))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                ActionButton::new("diagnostics-crash-log")
                                    .secondary()
                                    .small()
                                    .icon(Icon::new(IconName::FileText))
                                    .label(language::text(
                                        cx,
                                        "settings.general.diagnostics.show_crash_log",
                                    ))
                                    .on_click(move |_, _, cx| cx.reveal_path(&path)),
                            )
                            .child(
                                ActionButton::new("diagnostics-crash-report")
                                    .secondary()
                                    .small()
                                    .icon(Icon::new(IconName::ExternalLink))
                                    .label(language::text(
                                        cx,
                                        "settings.general.diagnostics.report_crash",
                                    ))
                                    .on_click(|_, window, cx| {
                                        match diagnostics::report::latest() {
                                            Some(report) => {
                                                diagnostics::report::review(&report, window, cx)
                                            }
                                            None => window.push_notification(
                                                Notification::info(language::text(
                                                    cx,
                                                    "diagnostics.crash_report.none",
                                                )),
                                                cx,
                                            ),
                                        }
                                    }),
                            ),
                    ),
            )
        })
    }
}
