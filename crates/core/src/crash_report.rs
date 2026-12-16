//! A crash report to publish as a GitHub issue: the panics the crash log
//! (`diagnostics::crash_entry`) holds for the run that died, and what the
//! system's own crash report (macOS `.ips`, Windows Error Reporting) says,
//! turned into a prefilled "new issue" link. Nothing here sends anything:
//! the person reads the issue in their browser before submitting it.

use serde_json::Value;

/// The repository crashes are reported to.
pub const ISSUES: &str = "https://github.com/Gentleman-Programming/gentle-shell-gpui/issues/new";
/// The issue form whose fields the link fills (`.github/ISSUE_TEMPLATE`).
pub const TEMPLATE: &str = "crash_report.yml";
/// The longest link handed to the browser: GitHub answers longer ones
/// with an error, so the report in it is trimmed to fit.
pub const URL_MAX: usize = 7_500;
/// Frames kept from a thread of the system's report.
const FRAMES: usize = 40;
const TITLE_MAX: usize = 80;
const TRIMMED: &str = "… (trimmed to fit the link: the app's \"Copy full report\" has the rest)";

/// The crash log's entries, oldest first: each starts at a `=== ` line.
pub fn entries(log: &str) -> Vec<&str> {
    let mut starts: Vec<usize> = log
        .match_indices("=== ")
        .map(|(at, _)| at)
        .filter(|&at| at == 0 || log.as_bytes()[at - 1] == b'\n')
        .collect();
    starts.push(log.len());
    starts
        .windows(2)
        .map(|pair| log[pair[0]..pair[1]].trim_end())
        .filter(|entry| !entry.is_empty())
        .collect()
}

/// The entries one run of the app wrote: process `pid`, at or after
/// `since` (a `diagnostics::utc_stamp`). Its agents' commands run the same
/// executable and write to the same log, under their own pids.
pub fn run_entries<'a>(log: &'a str, since: &str, pid: u32) -> Vec<&'a str> {
    entries(log)
        .into_iter()
        .filter(|entry| {
            entry
                .strip_prefix("=== ")
                .and_then(|rest| rest.split(' ').next())
                .is_some_and(|stamp| stamp >= since)
                && entry_pid(entry) == Some(pid)
                && by_app(entry)
        })
        .collect()
}

/// The process an entry records (`… pid <n>` ending its first line, then
/// `command` for one of the agents' commands); `None` for entries written
/// before the log recorded it.
pub fn entry_pid(entry: &str) -> Option<u32> {
    process(entry)?.split(' ').next()?.parse().ok()
}

/// Whether the app itself wrote `entry`, not one of its agents' commands.
/// Entries from before the log said are nobody's.
pub fn by_app(entry: &str) -> bool {
    process(entry).is_some_and(|process| !process.ends_with(" command"))
}

/// What follows ` pid ` in an entry's first line.
fn process(entry: &str) -> Option<&str> {
    Some(entry.lines().next()?.rsplit_once(" pid ")?.1)
}

/// The newest entry the app itself wrote.
pub fn latest_by_app(log: &str) -> Option<&str> {
    entries(log).into_iter().rev().find(|entry| by_app(entry))
}

/// The process a Windows Error Reporting file (`Report.wer`, decoded) is
/// about: the first part of its `AppSessionGuid` is the pid in hex.
pub fn wer_pid(text: &str) -> Option<u32> {
    let guid = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("AppSessionGuid="))?;
    u32::from_str_radix(guid.split('-').next()?, 16).ok()
}

/// The process a macOS crash report (`.ips`) is about.
pub fn ips_pid(text: &str) -> Option<u32> {
    let (_, body) = text.split_once('\n')?;
    let body: Value = serde_json::from_str(body).ok()?;
    body["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok())
}

/// The app's version an entry records (`=== <time> gentle-shell-gpui <version> …`).
pub fn entry_version(entry: &str) -> Option<&str> {
    entry.strip_prefix("=== ")?.split(' ').nth(2)
}

/// A panic entry's message, first line only.
fn panic_message(entry: &str) -> Option<&str> {
    let mut lines = entry.lines();
    lines.find(|line| line.starts_with("thread '") && line.contains("' panicked at "))?;
    lines.next().map(str::trim).filter(|line| !line.is_empty())
}

/// What a macOS crash report (`.ips`, macOS 12 and later: a JSON header
/// line, then the JSON report) says: the exception, why the process was
/// ended, abort messages and the crashed thread's frames.
pub fn summarize_ips(text: &str) -> Option<String> {
    let (header, body) = text.split_once('\n')?;
    let header: Value = serde_json::from_str(header).unwrap_or(Value::Null);
    let body: Value = serde_json::from_str(body).ok()?;
    let mut out = String::new();
    for (label, key) in [("app", "app_version"), ("os", "os_version")] {
        if let Some(value) = header[key].as_str() {
            out.push_str(&format!("{label}: {value}\n"));
        }
    }
    let exception = &body["exception"];
    if let Some(kind) = exception["type"].as_str() {
        out.push_str(&format!("exception: {kind}"));
        if let Some(signal) = exception["signal"].as_str() {
            out.push_str(&format!(" ({signal})"));
        }
        if let Some(subtype) = exception["subtype"].as_str() {
            out.push_str(&format!(" {subtype}"));
        }
        out.push('\n');
    }
    let termination = &body["termination"];
    if let Some(indicator) = termination["indicator"].as_str() {
        out.push_str(&format!("termination: {indicator}\n"));
    }
    if let Some(reasons) = termination["reasons"].as_array() {
        for reason in reasons.iter().filter_map(Value::as_str) {
            out.push_str(&format!("reason: {reason}\n"));
        }
    }
    if let Some(asi) = body["asi"].as_object() {
        for (image, messages) in asi {
            for message in messages.as_array().into_iter().flatten() {
                if let Some(message) = message.as_str() {
                    out.push_str(&format!("message ({image}): {message}\n"));
                }
            }
        }
    }
    let images = body["usedImages"].as_array();
    let frame = |frame: &Value| {
        let image = frame["imageIndex"]
            .as_u64()
            .and_then(|index| images?.get(index as usize))
            .and_then(|image| image["name"].as_str())
            .unwrap_or("???");
        let offset = frame["imageOffset"].as_u64().unwrap_or(0);
        match frame["symbol"].as_str() {
            Some(symbol) => format!(
                "{image} {symbol} + {}",
                frame["symbolLocation"].as_u64().unwrap_or(0)
            ),
            None => format!("{image} + {offset:#x}"),
        }
    };
    let frames = |out: &mut String, frames: &[Value]| {
        for (n, f) in frames.iter().take(FRAMES).enumerate() {
            out.push_str(&format!("{n:3} {}\n", frame(f)));
        }
        if frames.len() > FRAMES {
            out.push_str(&format!("    … {} more\n", frames.len() - FRAMES));
        }
    };
    if let Some(last) = body["lastExceptionBacktrace"].as_array() {
        out.push_str("last exception backtrace:\n");
        frames(&mut out, last);
    }
    let threads = body["threads"].as_array();
    let crashed = body["faultingThread"]
        .as_u64()
        .and_then(|index| threads?.get(index as usize))
        .or_else(|| {
            threads?
                .iter()
                .find(|t| t["triggered"].as_bool() == Some(true))
        });
    if let Some(thread) = crashed {
        let name = thread["name"]
            .as_str()
            .or_else(|| thread["queue"].as_str())
            .unwrap_or("unnamed");
        out.push_str(&format!("crashed thread ({name}):\n"));
        frames(
            &mut out,
            thread["frames"].as_array().map_or(&[], Vec::as_slice),
        );
    }
    if let Some(main) = images.and_then(|images| images.first()) {
        out.push_str(&format!(
            "binary: {} base {:#x} uuid {}\n",
            main["name"].as_str().unwrap_or("???"),
            main["base"].as_u64().unwrap_or(0),
            main["uuid"].as_str().unwrap_or("?"),
        ));
    }
    (!out.is_empty()).then_some(out)
}

/// What a Windows Error Reporting file (`Report.wer`, decoded) says: the
/// event and its signature (`Sig[n].Name` = `Sig[n].Value`: module,
/// exception code, offset).
pub fn summarize_wer(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut names = std::collections::BTreeMap::new();
    let mut values = std::collections::BTreeMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };
        if key == "EventType" || key == "FriendlyEventName" {
            out.push_str(&format!("{key}: {value}\n"));
        } else if let Some(sig) = key.strip_prefix("Sig[") {
            let Some((index, field)) = sig.split_once("].") else {
                continue;
            };
            let Ok(index) = index.parse::<u32>() else {
                continue;
            };
            match field {
                "Name" => names.insert(index, value),
                "Value" => values.insert(index, value),
                _ => None,
            };
        }
    }
    for (index, value) in &values {
        let name = names.get(index).copied().unwrap_or("?");
        out.push_str(&format!("{name}: {value}\n"));
    }
    (!values.is_empty()).then_some(out)
}

/// `text` with the person's home folder written as `~`, so a report
/// doesn't carry their user name.
pub fn redact_home(text: &str, home: &str) -> String {
    let home = home.trim_end_matches(['/', '\\']);
    if home.len() < 2 {
        return text.to_string();
    }
    text.replace(home, "~")
}

/// A crash log entry, read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Panic<'a> {
    /// When it happened (`diagnostics::utc_stamp`).
    pub stamp: &'a str,
    pub thread: &'a str,
    /// `file:line:column` in the app's source.
    pub location: &'a str,
    pub message: String,
    pub image_base: Option<&'a str>,
    pub backtrace: Vec<&'a str>,
}

/// Read a crash log entry back into its parts.
pub fn parse_entry(entry: &str) -> Option<Panic<'_>> {
    let mut lines = entry.lines();
    let stamp = lines.next()?.strip_prefix("=== ")?.split(' ').next()?;
    let (thread, location) = lines
        .next()?
        .strip_prefix("thread '")?
        .split_once("' panicked at ")?;
    let location = location.strip_suffix(':').unwrap_or(location);
    let mut message = Vec::new();
    let mut image_base = None;
    for line in lines.by_ref() {
        if line == "backtrace:" {
            break;
        }
        match line.strip_prefix("image base: ") {
            Some(base) => image_base = Some(base),
            None => message.push(line),
        }
    }
    Some(Panic {
        stamp,
        thread,
        location,
        message: message.join("\n"),
        image_base,
        backtrace: lines.collect(),
    })
}

/// A `diagnostics::utc_stamp` back in milliseconds since 1970.
pub fn parse_stamp(stamp: &str) -> Option<u64> {
    let number = |range: std::ops::Range<usize>| stamp.get(range)?.parse::<i64>().ok();
    let days = crate::usage::time::days_from_civil(number(0..4)?, number(5..7)?, number(8..10)?);
    let seconds = days * crate::usage::time::DAY
        + number(11..13)? * 3600
        + number(14..16)? * 60
        + number(17..19)?;
    let ms = number(20..23).unwrap_or(0);
    u64::try_from(seconds * 1000 + ms).ok()
}

/// `ms` as `1h 02m 03s`.
fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s:02}s"),
        (h, m, s) => format!("{h}h {m:02}m {s:02}s"),
    }
}

/// A run that ended in a crash, as reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashReport {
    /// The app's version in the run that crashed.
    pub version: String,
    /// The system: name, version and architecture.
    pub os: String,
    /// When the run that crashed started, when known.
    pub started_ms: Option<u64>,
    /// The crash log's entries of that run, oldest first.
    pub panics: Vec<String>,
    /// The system's crash report, summarized.
    pub system: Option<String>,
}

impl CrashReport {
    /// The issue's title: the panic's message, or the system's exception.
    pub fn title(&self) -> String {
        let cause = self
            .panics
            .last()
            .and_then(|entry| panic_message(entry))
            .or_else(|| {
                self.system.as_deref().and_then(|system| {
                    system
                        .lines()
                        .find_map(|line| line.strip_prefix("exception: "))
                        .or_else(|| {
                            system
                                .lines()
                                .find_map(|line| line.strip_prefix("Exception Code: "))
                        })
                })
            })
            .unwrap_or("the app closed unexpectedly");
        let cause = if cause.chars().count() > TITLE_MAX {
            let cut: String = cause.chars().take(TITLE_MAX).collect();
            format!("{cut}…")
        } else {
            cause.to_string()
        };
        format!("bug(crash): {cause}")
    }

    /// The whole report, as the issue's Markdown (what the clipboard gets).
    pub fn text(&self) -> String {
        self.body(None, None)
    }

    /// The issue's Markdown, each backtrace and the system's report cut to
    /// `frames` lines and each panic message to `message` characters
    /// (`None`: whole).
    fn body(&self, frames: Option<usize>, message: Option<usize>) -> String {
        let panics: Vec<Panic> = self.panics.iter().filter_map(|e| parse_entry(e)).collect();
        let crashed = panics.last();
        let mut out = String::from(
            "The app closed unexpectedly. This report was filled in by the app from its crash \
             log and the system's crash report; review it before submitting.\n\n\
             ### What I was doing\n\n\
             <!-- What you did right before it closed, and whether it happens again. -->\n\n\
             ### Environment\n\n| | |\n|---|---|\n",
        );
        out.push_str(&format!("| App version | `{}` |\n", self.version));
        out.push_str(&format!("| System | {} |\n", self.os));
        if let Some(started) = self.started_ms {
            out.push_str(&format!(
                "| Run started | {} |\n",
                crate::diagnostics::utc_stamp(started)
            ));
        }
        if let Some(panic) = crashed {
            let uptime = self
                .started_ms
                .zip(parse_stamp(panic.stamp))
                .filter(|(started, at)| at >= started)
                .map(|(started, at)| format!(" (after {})", duration(at - started)))
                .unwrap_or_default();
            out.push_str(&format!("| Crashed at | {}{uptime} |\n", panic.stamp));
        }
        out.push_str(&format!("| Panics in the run | {} |\n", panics.len()));
        out.push_str(&format!(
            "| System crash report | {} |\n",
            if self.system.is_some() {
                "yes"
            } else {
                "none found"
            }
        ));
        let cut = |lines: &[&str]| -> String {
            let keep = frames.unwrap_or(usize::MAX).min(lines.len());
            let mut text = lines[..keep].join("\n");
            if keep < lines.len() {
                text.push_str(&format!(
                    "\n… {} more lines (in the full report)",
                    lines.len() - keep
                ));
            }
            text
        };
        for (n, panic) in panics.iter().enumerate().rev() {
            let heading = if n + 1 == panics.len() {
                "### Panic".to_string()
            } else {
                format!("### Earlier panic in the same run ({})", n + 1)
            };
            let length = panic.message.chars().count();
            let text = match message.filter(|&keep| keep < length) {
                Some(keep) => format!(
                    "{}\n… {} more characters (in the full report)",
                    panic.message.chars().take(keep).collect::<String>(),
                    length - keep
                ),
                None => panic.message.clone(),
            };
            out.push_str(&format!(
                "\n{heading}\n\n- **Message:**\n\n```text\n{text}\n```\n\n\
                 - **Location:** `{}`\n- **Thread:** `{}`\n- **When:** {}\n",
                panic.location, panic.thread, panic.stamp
            ));
            if let Some(base) = panic.image_base {
                out.push_str(&format!("- **Image base:** `{base}`\n"));
            }
            out.push_str(&format!(
                "\n<details><summary>Backtrace ({} frames)</summary>\n\n```text\n{}\n```\n\n</details>\n",
                panic.backtrace.len(),
                cut(&panic.backtrace)
            ));
        }
        // An entry the crash log wrote in another shape goes as it is.
        for entry in self.panics.iter().filter(|e| parse_entry(e).is_none()) {
            let lines: Vec<&str> = entry.lines().collect();
            out.push_str(&format!(
                "\n### Crash log entry\n\n```text\n{}\n```\n",
                cut(&lines)
            ));
        }
        if let Some(system) = &self.system {
            let lines: Vec<&str> = system.lines().collect();
            let facts: Vec<&str> = lines
                .iter()
                .copied()
                .take_while(|line| !line.ends_with(':'))
                .collect();
            out.push_str("\n### System crash report\n\n");
            for fact in &facts {
                match fact.split_once(": ") {
                    Some((key, value)) => out.push_str(&format!("- **{key}:** {value}\n")),
                    None => out.push_str(&format!("- {fact}\n")),
                }
            }
            if facts.len() < lines.len() {
                out.push_str(&format!("\n```text\n{}\n```\n", cut(&lines[facts.len()..])));
            }
        }
        out.push_str(
            "\n### Reading the addresses\n\nRelease builds have no symbols: a frame's address \
             minus the image base is its offset in the binary. On macOS, \
             `atos -o gentle-shell-gpui -l <image base> <address>` with the binary of that \
             release; on Windows, compare it with the event log's *Fault offset*.\n",
        );
        out
    }

    /// The body to review before it goes in the "new issue" link with
    /// `title`: what the link will carry, unchanged, unless the person edits
    /// it. The whole report when it fits in `max` bytes; else backtraces and
    /// the system's report are cut, then panic messages, then the end, until
    /// it does. *Copy full report* keeps the rest.
    pub fn issue_body(&self, title: &str, max: usize) -> String {
        let fixed = issue_prefix(title).len();
        let fits = |body: &str| fixed + encode(body).len() <= max;
        let whole = self.body(None, None);
        if fits(&whole) {
            return whole;
        }
        let trimmed = |frames, message| {
            let mut body = self.body(Some(frames), message);
            body.push_str(&format!("\n{TRIMMED}\n"));
            body
        };
        let tries = [60, 40, 25, 15, 8, 4, 0]
            .map(|frames| (frames, None))
            .into_iter()
            .chain([1000, 300, 100].map(|keep| (0, Some(keep))));
        let mut body = String::new();
        for (frames, message) in tries {
            body = trimmed(frames, message);
            if fits(&body) {
                return body;
            }
        }
        // Long lines even so: keep its beginning.
        let notice = format!("\n{TRIMMED}\n");
        let budget = max.saturating_sub(fixed + encode(&notice).len());
        fit(&body, budget).to_string() + &notice
    }
}

/// The longest GitHub accepts for an issue's title, in characters.
pub const TITLE_LIMIT: usize = 256;

/// The start of a "new issue" link with `title`, up to its body.
fn issue_prefix(title: &str) -> String {
    format!("{ISSUES}?title={}&body=", encode(title))
}

/// The longest beginning of `text`, on whole characters, whose encoding
/// takes at most `budget` bytes.
fn fit(text: &str, budget: usize) -> &str {
    let mut used = 0;
    let mut buffer = [0; 4];
    for (at, character) in text.char_indices() {
        used += encode(character.encode_utf8(&mut buffer)).len();
        if used > budget {
            return &text[..at];
        }
    }
    text
}

/// The "new issue" link with `title` and `body`: exactly what the person
/// reviewed. A body edited past `max` bytes is cut, on whole characters,
/// and says so. `None` when the title is longer than GitHub takes
/// ([`TITLE_LIMIT`]), for the person to shorten it.
pub fn issue_link(title: &str, body: &str, max: usize) -> Option<String> {
    if title.chars().count() > TITLE_LIMIT {
        return None;
    }
    let fixed = issue_prefix(title);
    let whole = encode(body);
    if fixed.len() + whole.len() <= max {
        return Some(fixed + &whole);
    }
    let notice = format!("\n{TRIMMED}\n");
    let budget = max.saturating_sub(fixed.len() + encode(&notice).len());
    Some(fixed + &encode(fit(body, budget)) + &encode(&notice))
}

/// `text` percent-encoded for a URL's query.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "=== 2026-12-01T10:00:00.000Z gentle-shell-gpui 0.1.30 (macos aarch64)\n\
thread 'main' panicked at src/a.rs:1:1:\nold failure\nbacktrace:\n   0: 0x1\n\n\
=== 2026-12-02T09:49:33.042Z gentle-shell-gpui 0.1.30 (macos aarch64)\n\
thread 'main' panicked at src/b.rs:2:2:\nindex out of bounds\nsecond line\nbacktrace:\n   0: 0x2\n\n";

    /// A percent-encoded query back to text; `None` when its bytes are not
    /// UTF-8 (a character cut in half).
    fn decode(url: &str) -> Option<String> {
        let mut bytes = Vec::new();
        let mut rest = url.as_bytes();
        while let Some((&byte, tail)) = rest.split_first() {
            if byte == b'%' {
                bytes.push(u8::from_str_radix(std::str::from_utf8(&tail[..2]).ok()?, 16).ok()?);
                rest = &tail[2..];
            } else {
                bytes.push(byte);
                rest = tail;
            }
        }
        String::from_utf8(bytes).ok()
    }

    fn report(panics: Vec<String>, system: Option<&str>) -> CrashReport {
        CrashReport {
            version: "0.1.30".into(),
            os: "macOS 15.1 (aarch64)".into(),
            started_ms: parse_stamp("2026-12-02T09:00:00.000Z"),
            panics,
            system: system.map(Into::into),
        }
    }

    #[test]
    fn the_log_splits_into_its_entries() {
        let all = entries(LOG);
        assert_eq!(all.len(), 2);
        assert!(all[1].starts_with("=== 2026-12-02T09:49:33.042Z"));
        assert!(all[1].ends_with("   0: 0x2"));
        assert!(entries("").is_empty());
        assert_eq!(entry_version(all[1]), Some("0.1.30"));
    }

    #[test]
    fn the_title_names_the_panic_or_the_systems_exception() {
        let panics = entries(LOG).into_iter().map(String::from).collect();
        assert_eq!(
            report(panics, None).title(),
            "bug(crash): index out of bounds"
        );
        let system = "exception: EXC_BAD_ACCESS (SIGSEGV) KERN_INVALID_ADDRESS\n";
        assert_eq!(
            report(vec![], Some(system)).title(),
            "bug(crash): EXC_BAD_ACCESS (SIGSEGV) KERN_INVALID_ADDRESS"
        );
        assert_eq!(
            report(vec![], Some("Exception Code: c0000409\n")).title(),
            "bug(crash): c0000409"
        );
        assert_eq!(
            report(vec![], None).title(),
            "bug(crash): the app closed unexpectedly"
        );
    }

    #[test]
    fn a_macos_report_names_the_exception_and_the_crashed_frames() {
        let ips = r#"{"app_name":"gentle-shell-gpui","app_version":"0.1.30","os_version":"macOS 15.1 (24B83)","bug_type":"309"}
{"exception":{"type":"EXC_CRASH","signal":"SIGABRT"},"termination":{"indicator":"Abort trap: 6"},
"asi":{"libsystem_c.dylib":["abort() called"]},"faultingThread":1,
"threads":[{"frames":[]},{"name":"worker","frames":[{"imageIndex":1,"imageOffset":100,"symbol":"__pthread_kill","symbolLocation":8},{"imageIndex":0,"imageOffset":4096}]}],
"usedImages":[{"name":"gentle-shell-gpui","base":4294967296,"uuid":"ABC"},{"name":"libsystem_kernel.dylib"}]}"#;
        let summary = summarize_ips(ips).unwrap();
        assert_eq!(
            summary,
            "app: 0.1.30\nos: macOS 15.1 (24B83)\nexception: EXC_CRASH (SIGABRT)\n\
             termination: Abort trap: 6\nmessage (libsystem_c.dylib): abort() called\n\
             crashed thread (worker):\n  0 libsystem_kernel.dylib __pthread_kill + 8\n\
             \x20 1 gentle-shell-gpui + 0x1000\nbinary: gentle-shell-gpui base 0x100000000 uuid ABC\n"
        );
        assert_eq!(summarize_ips("not a report"), None);
    }

    #[test]
    fn a_windows_report_lists_its_signature() {
        let wer = "Version=1\r\nEventType=APPCRASH\r\nSig[0].Name=Application Name\r\n\
                   Sig[0].Value=gentle-shell-gpui.exe\r\nSig[6].Name=Exception Code\r\n\
                   Sig[6].Value=c0000409\r\nSig[7].Name=Exception Offset\r\nSig[7].Value=00000000001a2b3c\r\n";
        assert_eq!(
            summarize_wer(wer).unwrap(),
            "EventType: APPCRASH\nApplication Name: gentle-shell-gpui.exe\n\
             Exception Code: c0000409\nException Offset: 00000000001a2b3c\n"
        );
        assert_eq!(summarize_wer("Version=1\n"), None);
    }

    #[test]
    fn the_home_folder_becomes_a_tilde() {
        assert_eq!(
            redact_home("at /Users/ana/app and /Users/ana/x", "/Users/ana/"),
            "at ~/app and ~/x"
        );
        assert_eq!(redact_home("/a", "/"), "/a");
    }

    #[test]
    fn an_entry_reads_back_into_its_parts() {
        let entry = "=== 2026-12-02T09:49:33.042Z gentle-shell-gpui 0.1.30 (macos aarch64)\n\
thread 'main' panicked at src/b.rs:2:2:\nfirst\nsecond\nimage base: 0x100000000\nbacktrace:\n   0: 0x2\n   1: 0x3";
        let panic = parse_entry(entry).unwrap();
        assert_eq!(panic.stamp, "2026-12-02T09:49:33.042Z");
        assert_eq!(panic.thread, "main");
        assert_eq!(panic.location, "src/b.rs:2:2");
        assert_eq!(panic.message, "first\nsecond");
        assert_eq!(panic.image_base, Some("0x100000000"));
        assert_eq!(panic.backtrace, vec!["   0: 0x2", "   1: 0x3"]);
        assert_eq!(parse_entry("not an entry"), None);
        let ms =
            (crate::usage::time::days_from_civil(2026, 12, 2) * 86_400 + 35_373) as u64 * 1000 + 42;
        assert_eq!(
            crate::diagnostics::utc_stamp(ms),
            "2026-12-02T09:49:33.042Z"
        );
        assert_eq!(parse_stamp("2026-12-02T09:49:33.042Z"), Some(ms));
    }

    #[test]
    fn the_body_says_where_when_and_how_long_it_ran() {
        let panics = entries(LOG).into_iter().map(String::from).collect();
        let body = report(panics, Some("exception: EXC_CRASH (SIGABRT)\ncrashed thread (main):\n  0 libsystem_kernel.dylib __pthread_kill + 8\n")).text();
        assert!(body.contains("| App version | `0.1.30` |\n"), "{body}");
        assert!(
            body.contains("| Crashed at | 2026-12-02T09:49:33.042Z (after 49m 33s) |\n"),
            "{body}"
        );
        assert!(body.contains("| Panics in the run | 2 |\n"), "{body}");
        assert!(body.contains("### Panic\n\n- **Message:**\n\n```text\nindex out of bounds\nsecond line\n```\n\n- **Location:** `src/b.rs:2:2`\n"), "{body}");
        assert!(
            body.contains("### Earlier panic in the same run (1)"),
            "{body}"
        );
        assert!(body.contains("Backtrace (1 frames)"), "{body}");
        assert!(
            body.contains("- **exception:** EXC_CRASH (SIGABRT)\n"),
            "{body}"
        );
        assert!(body.contains("```text\ncrashed thread (main):\n  0 libsystem_kernel.dylib __pthread_kill + 8\n```"), "{body}");
        // The newest panic comes first.
        assert!(body.find("### Panic").unwrap() < body.find("### Earlier").unwrap());
    }

    #[test]
    fn only_the_crashed_process_entries_count() {
        let log = "=== 2026-12-02T09:00:00.000Z gentle-shell-gpui 0.1.30 (macos aarch64) pid 10\n\
thread 'main' panicked at a.rs:1:1:\napp\nbacktrace:\n\n\
=== 2026-12-02T09:10:00.000Z gentle-shell-gpui 0.1.30 (macos aarch64) pid 22 command\n\
thread 'main' panicked at src/features/devices/cli.rs:1:1:\nhelper\nbacktrace:\n\n\
=== 2026-12-02T09:20:00.000Z gentle-shell-gpui 0.1.29 (macos aarch64)\n\
thread 'main' panicked at a.rs:1:1:\nwithout a pid\nbacktrace:\n\n";
        let run = run_entries(log, "2026-12-02T08:00:00.000Z", 10);
        assert_eq!(run.len(), 1);
        assert_eq!(panic_message(run[0]), Some("app"));
        assert_eq!(entry_pid(entries(log)[1]), Some(22));
        assert_eq!(entry_pid(entries(log)[2]), None);
        // Settings reports the newest crash of the app, whatever its pid:
        // not a command's, nor an entry that doesn't say.
        let commands = format!(
            "{log}=== 2026-12-02T09:30:00.000Z gentle-shell-gpui 0.1.30 (macos aarch64) pid 33 command\n\
thread 'main' panicked at src/features/devices/cli.rs:1:1:\nnewest, a command\nbacktrace:\n\n"
        );
        assert_eq!(entry_pid(entries(&commands)[3]), Some(33));
        assert!(!by_app(entries(&commands)[3]));
        assert_eq!(
            latest_by_app(&commands).and_then(panic_message),
            Some("app")
        );
        assert!(run_entries(&commands, "2026-12-02T08:00:00.000Z", 33).is_empty());
        assert!(run_entries(log, "2026-12-02T09:05:00.000Z", 10).is_empty());
        assert_eq!(ips_pid("{}\n{\"pid\":10,\"exception\":{}}"), Some(10));
        assert_eq!(ips_pid("{}\n{}"), None);
        assert_eq!(
            wer_pid(
                "EventType=APPCRASH\r\nAppSessionGuid=00003a2c-0001-0019-6f7a-1b2c3d4e5f60\r\n"
            ),
            Some(0x3a2c)
        );
        assert_eq!(wer_pid("EventType=APPCRASH\r\n"), None);
    }

    #[test]
    fn a_long_report_is_cut_to_fit_and_keeps_its_facts() {
        let backtrace: String = (0..2000).map(|n| format!("  {n}: 0x{n:x}\n")).collect();
        let panic = format!(
            "=== 2026-12-02T09:49:33.042Z gentle-shell-gpui 0.1.30 (macos aarch64)\nthread 'main' panicked at a.rs:1:1:\nboom\nbacktrace:\n{backtrace}"
        );
        let crash = report(vec![panic], Some("exception: EXC_BAD_ACCESS (SIGSEGV)\n"));
        let title = crash.title();
        let body = crash.issue_body(&title, URL_MAX);
        assert!(body.contains("EXC_BAD_ACCESS"));
        assert!(body.contains("- **Location:** `a.rs:1:1`"));
        assert!(body.contains("  0: 0x0\n"));
        assert!(body.contains("more lines (in the full report)"));
        assert!(body.ends_with(&format!("\n{TRIMMED}\n")));
        // The reviewed body goes as it is: it fits.
        let url = issue_link(&title, &body, URL_MAX).unwrap();
        assert!(url.len() <= URL_MAX, "{}", url.len());
        assert_eq!(
            url,
            format!(
                "{ISSUES}?title=bug%28crash%29%3A%20boom&body={}",
                encode(&body)
            )
        );
        // The full report keeps every frame.
        assert!(crash.text().contains("  1999: 0x7cf\n"));
        // A short one goes whole.
        let short = report(vec![], Some("exception: X\n"));
        assert_eq!(short.issue_body("t", URL_MAX), short.text());
    }

    #[test]
    fn a_huge_message_is_cut_before_review_so_the_link_carries_what_was_shown() {
        // The longest message the crash log keeps: 4 KB of two-byte
        // characters, 12 KB encoded.
        let panic = format!(
            "=== 2026-12-02T09:49:33.042Z gentle-shell-gpui 0.1.30 (linux x86_64) pid 1\n\
thread 'main' panicked at a.rs:1:1:\n{}\nbacktrace:\n   0: 0x1\n",
            "é".repeat(2000)
        );
        for crash in [
            report(vec![panic.clone()], None),
            report(
                vec![panic.clone(), panic.clone(), panic],
                Some("exception: X\n"),
            ),
        ] {
            let title = crash.title();
            let body = crash.issue_body(&title, URL_MAX);
            let url = issue_link(&title, &body, URL_MAX).unwrap();
            assert!(url.len() <= URL_MAX, "{}", url.len());
            // Unedited, the link carries the body shown, whole.
            assert!(url.ends_with(&encode(&body)));
            assert!(body.contains("- **Location:** `a.rs:1:1`"), "{body}");
            assert!(body.contains("more characters (in the full report)"));
        }
    }

    #[test]
    fn a_title_longer_than_github_takes_is_refused() {
        assert!(issue_link(&"x".repeat(TITLE_LIMIT), "body", URL_MAX).is_some());
        assert!(issue_link(&"x".repeat(8000), "body", URL_MAX).is_none());
        // Characters, not bytes.
        assert!(issue_link(&"é".repeat(TITLE_LIMIT), "body", URL_MAX).is_some());
    }

    #[test]
    fn an_edited_body_too_long_is_cut_on_whole_characters() {
        let body = "é".repeat(9000);
        // Every budget, so the cut falls at each offset of a `%C3%A9`.
        for max in URL_MAX - 6..=URL_MAX {
            let url = issue_link("bug(crash): x", &body, max).unwrap();
            assert!(url.len() <= max);
            let decoded =
                decode(&url).unwrap_or_else(|| panic!("a character cut in half at {max}"));
            assert!(decoded.ends_with(&format!("\n{TRIMMED}\n")));
        }
    }
}
