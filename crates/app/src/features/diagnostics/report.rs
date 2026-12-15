//! Crash reports (docs/development.md, Crash reports). While the app runs,
//! `<data dir>/running.json` says since when; quitting removes it. A launch
//! that finds it knows the last run didn't quit: it ended in a crash, or was
//! killed. When that run left evidence (its panics in `crash.log`, or the
//! system's own crash report: macOS' `.ips`, Windows Error Reporting), the
//! window offers to report it as a GitHub issue, prefilled and read by the
//! person in their browser before anything is sent. Nothing leaves the
//! machine on its own.

use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gentle_core::crash_report::{self, CrashReport};
use gentle_core::diagnostics::utc_stamp;
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use crate::shared::{language, ui};

const MARKER: &str = "running.json";
/// The crashed run's panics kept in a report, the last ones.
const PANICS: usize = 3;

/// A run of the app, as its marker records it.
#[derive(Serialize, Deserialize)]
struct Run {
    started_ms: u64,
    version: String,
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
            let _ = window.update(cx, |_, window, cx| ask(report, window, cx));
        });
    })
    .detach();
}

/// The report of the newest panic in the crash log, for Configuration ›
/// Diagnostics.
pub fn latest() -> Option<CrashReport> {
    let log = std::fs::read_to_string(super::crash::path()?).ok()?;
    let entry = crash_report::entries(&log).pop()?;
    let version = crash_report::entry_version(entry).unwrap_or(env!("CARGO_PKG_VERSION"));
    Some(build(version.into(), None, vec![entry.into()], None))
}

/// Copy the whole report and open the prefilled issue in the browser.
pub fn publish(report: &CrashReport, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(report.text()));
    cx.open_url(&report.issue_url(crash_report::URL_MAX));
}

/// What the run that started at `last` left: its panics and the system's
/// report of its crash. `None` when it left nothing.
fn gather(last: &Run) -> Option<CrashReport> {
    let since = utc_stamp(last.started_ms);
    let mut panics: Vec<String> = [super::crash::old_path(), super::crash::path()]
        .into_iter()
        .flatten()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .flat_map(|log| {
            crash_report::entries_since(&log, &since)
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        })
        .collect();
    panics.drain(..panics.len().saturating_sub(PANICS));
    let system = system_report(UNIX_EPOCH + Duration::from_millis(last.started_ms));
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

fn ask(report: CrashReport, window: &mut Window, cx: &mut App) {
    let title = language::text(cx, "diagnostics.crash_report.title");
    let description = language::text(cx, "diagnostics.crash_report.description");
    let summary = format!(
        "{}\nGentle Shell GPUI {} · {}",
        report.title(),
        report.version,
        report.os
    );
    let report = Rc::new(report);
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let report = report.clone();
        alert
            .bg(ui::popover_bg())
            .title(title.clone())
            .description(description.clone())
            .child(
                div()
                    .mt_2()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(ui::well())
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(12.))
                    .text_color(ui::muted())
                    .child(summary.clone()),
            )
            .ok_text(language::text(cx, "diagnostics.crash_report.report"))
            .cancel_text(language::text(cx, "diagnostics.crash_report.not_now"))
            .show_cancel(true)
            .on_ok(move |_, _, cx| {
                publish(&report, cx);
                true
            })
    });
}

/// The system's report of a crash of this app since `since`, summarized.
#[cfg(target_os = "macos")]
fn system_report(since: SystemTime) -> Option<String> {
    let dir = dirs::home_dir()?.join("Library/Logs/DiagnosticReports");
    let path = newest(&[dir.join("Retired"), dir], since, |name| {
        name.starts_with("gentle-shell-gpui") && name.ends_with(".ips")
    })?;
    crash_report::summarize_ips(&std::fs::read_to_string(path).ok()?)
}

/// The system's report of a crash of this app since `since`, summarized.
#[cfg(windows)]
fn system_report(since: SystemTime) -> Option<String> {
    let wer = dirs::data_local_dir()?.join(r"Microsoft\Windows\WER");
    // Windows cuts the executable's name in the folder's.
    let folder = newest(
        &[wer.join("ReportArchive"), wer.join("ReportQueue")],
        since,
        |name| {
            name.to_ascii_lowercase()
                .starts_with("appcrash_gentle-shell-g")
        },
    )?;
    let bytes = std::fs::read(folder.join("Report.wer")).ok()?;
    // Usually UTF-16 with a byte order mark.
    let text = match bytes.strip_prefix(&[0xFF, 0xFE]) {
        Some(wide) => String::from_utf16_lossy(
            &wide
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect::<Vec<_>>(),
        ),
        None => String::from_utf8_lossy(&bytes).into_owned(),
    };
    crash_report::summarize_wer(&text)
}

/// Linux keeps no report the app can read (systemd-coredump needs its own
/// tool): the crash log is the evidence.
#[cfg(not(any(target_os = "macos", windows)))]
fn system_report(_since: SystemTime) -> Option<String> {
    None
}

/// The newest entry of `dirs` whose name passes `matches`, changed at or
/// after `since`.
#[cfg(any(target_os = "macos", windows))]
fn newest(
    dirs: &[std::path::PathBuf],
    since: SystemTime,
    matches: impl Fn(&str) -> bool,
) -> Option<std::path::PathBuf> {
    dirs.iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten()
        .flatten()
        .filter(|entry| matches(&entry.file_name().to_string_lossy()))
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            (modified >= since).then(|| (modified, entry.path()))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
}
