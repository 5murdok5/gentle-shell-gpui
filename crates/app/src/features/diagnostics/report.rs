//! Crash reports (docs/development.md, Crash reports). While the app runs,
//! `<data dir>/running.json` says since when; quitting removes it. A launch
//! that finds it knows the last run didn't quit: it ended in a crash, or was
//! killed. When that run left evidence (its panics in `crash.log`, or the
//! system's own crash report: macOS' `.ips`, Windows Error Reporting), the
//! window shows the report to review and edit. Nothing leaves the machine
//! until the person chooses to open it on GitHub, and then only the title
//! and text they reviewed, as a draft issue for them to submit.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gentle_core::crash_report::{self, CrashReport};
use gentle_core::diagnostics::utc_stamp;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Icon, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use crate::shared::button::ActionButton;
use crate::shared::{language, ui};

const MARKER: &str = "running.json";
/// The crashed run's panics kept in a report, the last ones.
const PANICS: usize = 3;

/// A run of the app, as its marker records it.
#[derive(Serialize, Deserialize)]
struct Run {
    started_ms: u64,
    version: String,
    /// The app's process: the crash log and the system's reports also hold
    /// its agents' commands, which run the same executable. Absent in a
    /// marker from before it was recorded.
    #[serde(default)]
    pid: Option<u32>,
}

/// The last run, when it didn't quit; taken by [`offer`].
struct Unfinished(Option<Run>);

impl Global for Unfinished {}

/// Read what the last run left, mark this one as running, and unmark it
/// when the app quits. Called once, as the window's app starts.
pub fn init(cx: &mut App) {
    let Some(dir) = crate::shared::data_dir::app() else {
        return;
    };
    let marker = dir.join(MARKER);
    let last = std::fs::read_to_string(&marker)
        .ok()
        .and_then(|text| serde_json::from_str::<Run>(&text).ok());
    let run = Run {
        started_ms: super::now_ms(),
        version: env!("CARGO_PKG_VERSION").into(),
        pid: Some(std::process::id()),
    };
    // Without the marker a crash goes unnoticed, and nothing else breaks.
    let _ = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&marker, serde_json::to_string(&run).unwrap_or_default()));
    cx.set_global(Unfinished(last));
    cx.on_app_quit(move |_| {
        let _ = std::fs::remove_file(&marker);
        async {}
    })
    .detach();
}

/// When the last run crashed and left evidence, ask in `window` whether to
/// report it.
pub fn offer(window: AnyWindowHandle, cx: &mut App) {
    let Some(last) = cx
        .try_global::<Unfinished>()
        .is_some()
        .then(|| cx.global_mut::<Unfinished>().0.take())
        .flatten()
    else {
        return;
    };
    cx.spawn(async move |cx| {
        let Some(report) = cx
            .background_executor()
            .spawn(async move { gather(&last) })
            .await
        else {
            return;
        };
        cx.update(|cx| {
            let _ = window.update(cx, |_, window, cx| review(&report, window, cx));
        });
    })
    .detach();
}

/// The report of the app's newest panic in the crash log (not its agents'
/// commands'), for Configuration › Diagnostics.
pub fn latest() -> Option<CrashReport> {
    [super::crash::path(), super::crash::old_path()]
        .into_iter()
        .flatten()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .find_map(|log| {
            let entry = crash_report::latest_by_app(&log)?;
            let version = crash_report::entry_version(entry).unwrap_or(env!("CARGO_PKG_VERSION"));
            Some(build(version.into(), None, vec![entry.into()], None))
        })
}

/// What the run that started at `last` left: its panics and the system's
/// report of its crash. `None` when it left nothing.
fn gather(last: &Run) -> Option<CrashReport> {
    let pid = last.pid?;
    let since = utc_stamp(last.started_ms);
    let mut panics: Vec<String> = [super::crash::old_path(), super::crash::path()]
        .into_iter()
        .flatten()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .flat_map(|log| {
            crash_report::run_entries(&log, &since, pid)
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        })
        .collect();
    panics.drain(..panics.len().saturating_sub(PANICS));
    let system = system_report(UNIX_EPOCH + Duration::from_millis(last.started_ms), pid);
    if panics.is_empty() && system.is_none() {
        return None;
    }
    Some(build(
        last.version.clone(),
        Some(last.started_ms),
        panics,
        system,
    ))
}

/// A report with this system's description, the home folder hidden.
fn build(
    version: String,
    started_ms: Option<u64>,
    panics: Vec<String>,
    system: Option<String>,
) -> CrashReport {
    let home = dirs::home_dir()
        .map(|home| home.to_string_lossy().into_owned())
        .unwrap_or_default();
    let os = format!(
        "{} ({})",
        sysinfo::System::long_os_version().unwrap_or_else(|| std::env::consts::OS.into()),
        std::env::consts::ARCH
    );
    CrashReport {
        version,
        os,
        started_ms,
        panics: panics
            .iter()
            .map(|entry| crash_report::redact_home(entry, &home))
            .collect(),
        system: system.map(|system| crash_report::redact_home(&system, &home)),
    }
}

/// Show `report` to review and edit. Only the title and text as the person
/// leaves them go to GitHub, and only when they choose to open the issue.
pub fn review(report: &CrashReport, window: &mut Window, cx: &mut App) {
    let heading = language::text(cx, "diagnostics.crash_report.title");
    let description = language::text(cx, "diagnostics.crash_report.description");
    let title = report.title();
    let body = report.issue_body(&title, crash_report::URL_MAX);
    let full = SharedString::from(report.text());
    let title_input = cx.new(|cx| InputState::new(window, cx).default_value(title));
    let body_input = cx.new(|cx| TextareaState::new(window, cx));
    body_input.update(cx, |state, cx| state.set_value(body, window, cx));
    let field = || {
        div()
            .w_full()
            .min_w_0()
            .px_3()
            .py_2()
            .rounded_lg()
            .bg(ui::well())
            .border_1()
            .border_color(ui::input())
    };
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let (title_input, body_input) = (title_input.clone(), body_input.clone());
        let full = full.clone();
        alert
            .bg(ui::popover_bg())
            .width(px(720.))
            .title(heading.clone())
            .description(description.clone())
            .child(
                v_flex()
                    .mt_2()
                    .gap_2()
                    .child(field().child(Input::new(&title_input).appearance(false)))
                    .child(
                        field()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(12.))
                            .child(Textarea::new(&body_input).appearance(false).h(px(300.))),
                    )
                    .child(
                        h_flex().child(
                            ActionButton::new("crash-report-copy")
                                .secondary()
                                .small()
                                .icon(Icon::new(IconName::Copy))
                                .label(language::text(cx, "diagnostics.crash_report.copy_full"))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        full.to_string(),
                                    ))
                                }),
                        ),
                    ),
            )
            .ok_text(language::text(cx, "diagnostics.crash_report.report"))
            .cancel_text(language::text(cx, "diagnostics.crash_report.not_now"))
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                let title = title_input.read(cx).value().to_string();
                let body = body_input.read(cx).value().to_string();
                match crash_report::issue_link(&title, &body, crash_report::URL_MAX) {
                    Some(link) => {
                        cx.open_url(&link);
                        true
                    }
                    // Stays open to shorten it.
                    None => {
                        let warning = language::text(cx, "diagnostics.crash_report.title_too_long");
                        window.push_notification(Notification::warning(warning), cx);
                        false
                    }
                }
            })
    });
}

/// The system's report of a crash of this app since `since`, summarized.
/// Reports of the app's agents' commands (the same executable, another
/// pid) are skipped.
#[cfg(target_os = "macos")]
fn system_report(since: SystemTime, pid: u32) -> Option<String> {
    let dir = dirs::home_dir()?.join("Library/Logs/DiagnosticReports");
    recent(&[dir.join("Retired"), dir], since, |name| {
        name.starts_with("gentle-shell-gpui") && name.ends_with(".ips")
    })
    .into_iter()
    .filter_map(|path| std::fs::read_to_string(path).ok())
    .find(|text| crash_report::ips_pid(text) == Some(pid))
    .and_then(|text| crash_report::summarize_ips(&text))
}

/// The system's report of a crash of this app since `since`, summarized.
#[cfg(windows)]
fn system_report(since: SystemTime, pid: u32) -> Option<String> {
    let wer = dirs::data_local_dir()?.join(r"Microsoft\Windows\WER");
    // Windows cuts the executable's name in the folder's.
    recent(
        &[wer.join("ReportArchive"), wer.join("ReportQueue")],
        since,
        |name| {
            name.to_ascii_lowercase()
                .starts_with("appcrash_gentle-shell-g")
        },
    )
    .into_iter()
    .filter_map(|folder| std::fs::read(folder.join("Report.wer")).ok())
    .map(|bytes| match bytes.strip_prefix(&[0xFF, 0xFE]) {
        // Usually UTF-16 with a byte order mark.
        Some(wide) => String::from_utf16_lossy(
            &wide
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect::<Vec<_>>(),
        ),
        None => String::from_utf8_lossy(&bytes).into_owned(),
    })
    // A report that doesn't say its process could be a command's: skipped.
    .find(|text| crash_report::wer_pid(text) == Some(pid))
    .and_then(|text| crash_report::summarize_wer(&text))
}

/// Linux keeps no report the app can read (systemd-coredump needs its own
/// tool): the crash log is the evidence.
#[cfg(not(any(target_os = "macos", windows)))]
fn system_report(_since: SystemTime, _pid: u32) -> Option<String> {
    None
}

/// The entries of `dirs` whose name passes `matches`, changed at or after
/// `since`, newest first.
#[cfg(any(target_os = "macos", windows))]
fn recent(
    dirs: &[std::path::PathBuf],
    since: SystemTime,
    matches: impl Fn(&str) -> bool,
) -> Vec<std::path::PathBuf> {
    let mut found: Vec<(SystemTime, std::path::PathBuf)> = dirs
        .iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten()
        .flatten()
        .filter(|entry| matches(&entry.file_name().to_string_lossy()))
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            (modified >= since).then(|| (modified, entry.path()))
        })
        .collect();
    found.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    found.into_iter().map(|(_, path)| path).collect()
}
