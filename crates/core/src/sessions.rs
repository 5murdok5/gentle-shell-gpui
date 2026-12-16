//! Session browser model: the summary shown for one Pi session file (title,
//! search match, ordering), Pi's per-cwd session directory name, and the
//! timestamp parsing/formatting the summaries use. [`branch`] rebuilds the
//! conversation a session file resumes to; [`manage`] renames and guards
//! deleting one the way Pi's `/resume` does.

use std::path::{Path, PathBuf};

pub mod branch;
pub mod fork;
pub mod manage;

/// What the browser shows for one session file.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionSummary {
    pub path: PathBuf,
    pub id: String,
    /// The header's `cwd`; empty when the header has none.
    pub cwd: PathBuf,
    /// Latest `session_info` name (`/name`, `set_session_name`); a later empty
    /// name clears it, as in Pi.
    pub name: Option<String>,
    /// Text of the first user message.
    pub first_message: Option<String>,
    /// Last user/assistant activity, else header time, else file mtime (ms).
    pub modified_ms: i64,
    /// Number of `message` entries (Pi counts every role).
    pub message_count: usize,
    /// The scan stopped at [`MAX_SCAN_BYTES`]; counts are a lower bound.
    pub truncated: bool,
    /// Model of the last assistant reply or `model_change`, whichever is later.
    pub model: Option<String>,
}

impl SessionSummary {
    /// The title: the session's name, or what the first prompt said, without
    /// the `Attached files:` block it carried (a prompt of files only is
    /// titled by their names).
    pub fn title(&self) -> String {
        let text = match (self.name.as_deref(), self.first_message.as_deref()) {
            (Some(name), _) => name.to_string(),
            (None, Some(first)) => crate::attachments::summary(first),
            (None, None) => "(no messages)".to_string(),
        };
        crate::text::first_line(text.trim(), 120)
    }

    pub fn matches(&self, query_lower: &str) -> bool {
        query_lower.is_empty()
            || [self.name.as_deref(), self.first_message.as_deref()]
                .into_iter()
                .flatten()
                .any(|t| t.to_lowercase().contains(query_lower))
            || self
                .cwd
                .to_string_lossy()
                .to_lowercase()
                .contains(query_lower)
            || self
                .path
                .to_string_lossy()
                .to_lowercase()
                .contains(query_lower)
    }
}

/// Stop reading a session after this many bytes; huge transcripts (inline
/// images, long tool output) would otherwise stall the list.
pub const MAX_SCAN_BYTES: u64 = 16 * 1024 * 1024;

/// Pi's per-cwd directory name: drop the leading separator, map `/ \ :` to `-`.
pub fn session_dir_name(cwd: &Path) -> String {
    let s = cwd.to_string_lossy();
    let trimmed = s.strip_prefix(['/', '\\']).unwrap_or(&s);
    let safe: String = trimmed
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':') {
                '-'
            } else {
                c
            }
        })
        .collect();
    format!("--{safe}--")
}

/// The folder of a project as this computer and as the backend its agents
/// run on spell it. Pi names the project's session directory and writes the
/// header's `cwd` from the path it runs in: in a WSL distro opened through
/// `\\wsl.localhost`, the Linux path, not this computer's. Elsewhere both are
/// the same and nothing changes.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectCwds {
    host: PathBuf,
    /// The backend's spelling, when it differs from `host`.
    backend: Option<PathBuf>,
}

impl ProjectCwds {
    pub fn new(host: &Path, backend: &crate::backend::Backend) -> Self {
        let there = backend
            .path(&host.to_string_lossy())
            .map(PathBuf::from)
            .filter(|there| there != host);
        Self {
            host: host.to_path_buf(),
            backend: there,
        }
    }

    /// The session directories (under `<agent>/sessions`) the project's
    /// sessions may be in: this computer's spelling's first.
    pub fn dir_names(&self) -> Vec<String> {
        let mut names = vec![session_dir_name(&self.host)];
        if let Some(there) = &self.backend {
            let name = session_dir_name(there);
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }

    /// Whether a session header's `cwd` is this project's.
    pub fn holds(&self, cwd: &Path) -> bool {
        cwd == self.host || self.backend.as_deref() == Some(cwd)
    }

    /// `cwd` as this computer opens it: the project's backend spelling
    /// becomes its host folder; any other path is kept as recorded.
    pub fn on_host(&self, cwd: PathBuf) -> PathBuf {
        if self.backend.as_deref() == Some(cwd.as_path()) {
            self.host.clone()
        } else {
            cwd
        }
    }
}

pub fn sort_newest_first(sessions: &mut [SessionSummary]) {
    sessions.sort_by(|a, b| {
        b.modified_ms
            .cmp(&a.modified_ms)
            .then_with(|| b.path.cmp(&a.path))
    });
}

/// `path` as session files compare: Windows separators and `\\?\` prefixes
/// unified, `.` and `..` resolved lexically, repeated and trailing separators
/// dropped. Never touches the disk; callers that can resolve links do so
/// before choosing.
fn session_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let normalized = crate::paths::normalize(&raw);
    let (prefix, rest) = if let Some(rest) = normalized.strip_prefix("//") {
        let mut parts = rest.splitn(3, '/');
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        (
            format!("//{server}/{share}"),
            parts.next().unwrap_or("").to_string(),
        )
    } else {
        let bytes = normalized.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            let drive = format!("{}:", (bytes[0] as char).to_ascii_uppercase());
            (drive, normalized[2..].trim_start_matches('/').to_string())
        } else if let Some(rest) = normalized.strip_prefix('/') {
            ("/".to_string(), rest.to_string())
        } else {
            (String::new(), normalized)
        }
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|part| *part != "..") {
                    parts.pop();
                } else if prefix.is_empty() {
                    parts.push("..");
                }
            }
            part => parts.push(part),
        }
    }
    let body = parts.join("/");
    match (prefix.as_str(), body.is_empty()) {
        ("", _) => body,
        ("/", true) => "/".to_string(),
        ("/", false) => format!("/{body}"),
        (prefix, true) => prefix.to_string(),
        (prefix, false) => format!("{prefix}/{body}"),
    }
}

/// The newest session in `sessions` (already newest first) whose file is not
/// among `open`, the session files the window's tabs show.
pub fn newest_not_open<'a>(
    sessions: &'a [SessionSummary],
    open: &[PathBuf],
) -> Option<&'a SessionSummary> {
    let open: Vec<String> = open.iter().map(|path| session_path_key(path)).collect();
    sessions
        .iter()
        .find(|session| !open.contains(&session_path_key(&session.path)))
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `YYYY-MM-DDTHH:MM:SS[.fff][Z|±HH:MM]` to Unix milliseconds.
pub fn parse_iso_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<i64> { s.get(r)?.parse().ok() };
    if b.len() < 19
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let (y, mo, d, h, mi, sec) = (
        num(0..4)?,
        num(5..7)?,
        num(8..10)?,
        num(11..13)?,
        num(14..16)?,
        num(17..19)?,
    );
    let mut i = 19;
    let mut ms = 0;
    if b.get(i) == Some(&b'.') {
        let start = i + 1;
        i = start;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        let frac = s.get(start..i)?;
        let padded: String = frac.chars().chain("000".chars()).take(3).collect();
        ms = padded.parse::<i64>().ok()?;
    }
    let offset_min = match b.get(i) {
        None | Some(b'Z' | b'z') => 0,
        Some(sign @ (b'+' | b'-')) => {
            let oh = num(i + 1..i + 3)?;
            let om = match b.get(i + 3) {
                Some(b':') => num(i + 4..i + 6)?,
                _ => num(i + 3..i + 5).unwrap_or(0),
            };
            let total = oh * 60 + om;
            if *sign == b'+' { total } else { -total }
        }
        _ => return None,
    };
    let days = days_from_civil(y, mo, d);
    Some(((days * 86_400 + h * 3600 + mi * 60 + sec - offset_min * 60) * 1000) + ms)
}

/// "2d ago", "just now": how long ago `then_ms` was, for the lists' rows.
/// The units and the word for the past are the catalog's
/// (`date.relative.*`), which also says where that word goes: English after
/// the count ("5m ago"), Spanish before it ("hace 5 min").
pub fn relative_time(now_ms: i64, then_ms: i64, text: &dyn Fn(&'static str) -> String) -> String {
    let ago = |n: i64, unit: String| {
        let count = format!("{n}{unit}");
        let word = text("date.relative.ago");
        if text("date.relative.order") == "ago-count" {
            format!("{word}{count}")
        } else {
            format!("{count}{word}")
        }
    };
    // The long units are named in full in a language that writes them out, so
    // they are spelled for one and for the rest.
    let unit =
        |n: i64, one: &'static str, other: &'static str| text(if n == 1 { one } else { other });
    let secs = (now_ms - then_ms).max(0) / 1000;
    match secs {
        0..60 => text("date.relative.just_now"),
        60..3600 => ago(secs / 60, text("date.relative.minutes")),
        3600..86_400 => ago(secs / 3600, text("date.relative.hours")),
        86_400..604_800 => ago(secs / 86_400, text("date.relative.days")),
        604_800..2_592_000 => ago(secs / 604_800, text("date.relative.weeks")),
        2_592_000..31_536_000 => {
            let months = secs / 2_592_000;
            ago(
                months,
                unit(
                    months,
                    "date.relative.months.one",
                    "date.relative.months.other",
                ),
            )
        }
        _ => {
            let years = secs / 31_536_000;
            ago(
                years,
                unit(
                    years,
                    "date.relative.years.one",
                    "date.relative.years.other",
                ),
            )
        }
    }
}

/// The title of a session from Pi's own listing (Gentle Shell's
/// `list_sessions`): its name, else its first message, on one line and
/// without the `Attached files:` block the prompt carried.
pub fn listed_title(name: Option<&str>, first_message: &str) -> String {
    let text = name.map_or_else(
        || crate::attachments::summary(first_message),
        str::to_string,
    );
    crate::text::first_line(text.trim(), 120)
}

/// Whether a session from Pi's own listing matches a lowercase query: by
/// name, first message or project name (the listing carries no path).
pub fn listed_matches(
    query_lower: &str,
    name: Option<&str>,
    first_message: &str,
    project: &str,
) -> bool {
    query_lower.is_empty()
        || [name, Some(first_message), Some(project)]
            .into_iter()
            .flatten()
            .any(|t| t.to_lowercase().contains(query_lower))
}

/// How Pi's listing names `cwd`'s project: its last segment, or `unknown`.
pub fn project_name(cwd: &Path) -> String {
    cwd.file_name().map_or_else(
        || "unknown".to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// The session id in a Pi session file name (`<timestamp>_<id>.jsonl`).
pub fn file_session_id(path: &Path) -> Option<&str> {
    let stem = path.file_stem()?.to_str()?;
    let (_, id) = stem.rsplit_once('_')?;
    (!id.is_empty()).then_some(id)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{
        ProjectCwds, SessionSummary, file_session_id, listed_matches, listed_title,
        newest_not_open, parse_iso_ms, project_name, relative_time, session_dir_name,
    };
    use crate::backend::Backend;

    /// A session whose only content is its first message.
    fn session(first_message: Option<&str>) -> SessionSummary {
        SessionSummary {
            path: PathBuf::from("/s/--w--/a.jsonl"),
            id: "a".to_string(),
            cwd: PathBuf::from("/w"),
            name: None,
            first_message: first_message.map(str::to_string),
            modified_ms: 0,
            message_count: 1,
            truncated: false,
            model: None,
        }
    }

    fn summary_at(path: &str, id: &str) -> SessionSummary {
        SessionSummary {
            path: PathBuf::from(path),
            id: id.to_string(),
            cwd: PathBuf::from("/w"),
            name: None,
            first_message: Some(id.to_string()),
            modified_ms: 0,
            message_count: 1,
            truncated: false,
            model: None,
        }
    }

    /// The "Continue last session" choice: newest listed session whose file
    /// is not open in a tab; none when there is none left.
    #[test]
    fn continue_last_session_picks_the_newest_not_open() {
        let sessions = vec![
            summary_at("/s/--w--/new.jsonl", "new"),
            summary_at("/s/--w--/mid.jsonl", "mid"),
            summary_at("/s/--w--/old.jsonl", "old"),
        ];
        fn id(found: Option<&SessionSummary>) -> Option<&str> {
            found.map(|s| s.id.as_str())
        }
        assert_eq!(id(newest_not_open(&sessions, &[])), Some("new"));
        assert_eq!(
            id(newest_not_open(
                &sessions,
                &[PathBuf::from("/s/--w--/new.jsonl")]
            )),
            Some("mid")
        );
        assert_eq!(
            id(newest_not_open(
                &sessions,
                &[
                    PathBuf::from("/s/--w--/new.jsonl"),
                    PathBuf::from("/s/--w--/mid.jsonl"),
                ]
            )),
            Some("old")
        );
        assert_eq!(
            newest_not_open(
                &sessions,
                &[
                    PathBuf::from("/s/--w--/new.jsonl"),
                    PathBuf::from("/s/--w--/mid.jsonl"),
                    PathBuf::from("/s/--w--/old.jsonl"),
                ]
            ),
            None
        );
        assert_eq!(newest_not_open(&[], &[]), None);
    }

    /// The same session file counts as open however its path is spelled with
    /// `.` or `..`; a different file with a similar name stays available.
    #[test]
    fn continue_last_session_compares_spellings_of_the_same_file() {
        let sessions = vec![
            summary_at("/s/--w--/sub/../new.jsonl", "new"),
            summary_at("/s/--w--/old.jsonl", "old"),
        ];
        for open in [
            "/s/--w--/new.jsonl",
            "/s/--w--/./new.jsonl",
            "/s/--w--/sub/../new.jsonl",
        ] {
            assert_eq!(
                newest_not_open(&sessions, &[PathBuf::from(open)]).map(|s| s.id.as_str()),
                Some("old"),
                "{open}"
            );
        }
        assert_eq!(
            newest_not_open(&sessions, &[PathBuf::from("/s/--w--/new.jsonl.bak")])
                .map(|s| s.id.as_str()),
            Some("new")
        );
        // Windows spellings of one file compare equal too, on every system.
        let windows = vec![summary_at(r"C:\w\sub\..\new.jsonl", "new")];
        assert_eq!(
            newest_not_open(&windows, &[PathBuf::from("c:/w/new.jsonl")]),
            None
        );
    }

    /// A folder on this computer whose agents run here (or through a
    /// command, which sees the same path) has one project directory, the one
    /// Pi names from that path: listing stays exactly as it was.
    #[test]
    fn a_native_project_keeps_its_one_directory() {
        let host = Path::new("/work/proj");
        for backend in [
            Backend::Local,
            Backend::Command {
                prefix: vec!["orb".into()],
            },
        ] {
            let project = ProjectCwds::new(host, &backend);
            assert_eq!(project.dir_names(), [session_dir_name(host)]);
            assert!(project.holds(host));
            assert!(!project.holds(Path::new("/work/other")));
            assert_eq!(project.on_host(host.to_path_buf()), host);
        }
    }

    /// A WSL folder opened through `\\wsl.localhost`: Pi runs in the distro,
    /// so it names the project and writes the header from the Linux path.
    /// Both spellings are listed and matched, and a session recorded with the
    /// Linux path reads back as the host folder the app opens tabs in.
    #[test]
    fn a_wsl_project_is_found_under_the_path_pi_sees_there() {
        let host = Path::new(r"\\wsl.localhost\Ubuntu\home\me\proj");
        let backend = Backend::Wsl {
            distro: "Ubuntu".into(),
        };
        let project = ProjectCwds::new(host, &backend);
        assert_eq!(
            project.dir_names(),
            [session_dir_name(host), "--home-me-proj--".to_string()]
        );
        assert!(project.holds(host));
        assert!(project.holds(Path::new("/home/me/proj")));
        assert!(!project.holds(Path::new("/home/me/other")));
        assert_eq!(project.on_host(PathBuf::from("/home/me/proj")), host);
        // A session of another folder keeps the cwd it was recorded with.
        assert_eq!(
            project.on_host(PathBuf::from("/home/me/other")),
            Path::new("/home/me/other")
        );
    }

    /// S9: a session's title is what the person typed, never the
    /// `Attached files:` block its prompt carried; a prompt that was only
    /// files is titled by their names (Pi's own listing too).
    #[test]
    fn session_titles_hide_the_attached_files_block() {
        let block = "\n\nAttached files:\n- src/main.rs\n- /work/report.pdf";
        assert_eq!(
            session(Some(&format!("Fix the build{block}"))).title(),
            "Fix the build"
        );
        assert_eq!(
            session(Some("Attached files:\n- report.pdf\n- /work/notes.txt")).title(),
            "report.pdf, notes.txt"
        );
        assert_eq!(session(None).title(), "(no messages)");
        assert_eq!(
            listed_title(None, &format!("Fix the build{block}")),
            "Fix the build"
        );
        assert_eq!(
            listed_title(None, "Attached files:\n- report.pdf"),
            "report.pdf"
        );
        assert_eq!(
            listed_title(Some("Release prep"), "Attached files:\n- a.pdf"),
            "Release prep"
        );
    }

    #[test]
    fn listed_sessions_title_and_match_without_paths() {
        assert_eq!(
            listed_title(Some("Release prep"), "Prepare"),
            "Release prep"
        );
        assert_eq!(listed_title(None, "  Why\nmore"), "Why …");
        let matches = |q: &str| listed_matches(q, Some("Release prep"), "Notes", "gentle-shell");
        assert!(matches(""));
        assert!(matches("release"));
        assert!(matches("notes"));
        assert!(matches("gentle-sh"));
        assert!(!matches("windows"));
        assert!(listed_matches("why", None, "Why does it fail", "x"));
    }

    #[test]
    fn project_names_follow_pi() {
        assert_eq!(project_name(Path::new("/w/gentle-shell")), "gentle-shell");
        assert_eq!(project_name(Path::new("/")), "unknown");
    }

    #[test]
    fn file_names_carry_the_session_id() {
        let path = Path::new("/s/--w--/2026-11-17T10-00-00-000Z_5e21f0aa-3b7c.jsonl");
        assert_eq!(file_session_id(path), Some("5e21f0aa-3b7c"));
        assert_eq!(file_session_id(Path::new("/s/plain.jsonl")), None);
    }

    #[test]
    fn encodes_cwd_like_pi() {
        assert_eq!(
            session_dir_name(Path::new(
                "/Users/ismaelosuna/Documents/Git/personal/gentle-shell-gpui"
            )),
            "--Users-ismaelosuna-Documents-Git-personal-gentle-shell-gpui--"
        );
        assert_eq!(session_dir_name(Path::new("C:\\work\\x")), "--C--work-x--");
    }

    #[test]
    fn parses_iso_timestamps() {
        assert_eq!(
            parse_iso_ms("2024-12-03T14:00:00.000Z"),
            Some(1_733_234_400_000)
        );
        assert_eq!(
            parse_iso_ms("2024-12-03T14:00:00Z"),
            Some(1_733_234_400_000)
        );
        assert_eq!(
            parse_iso_ms("2024-12-03T14:00:00.5Z"),
            Some(1_733_234_400_500)
        );
        assert_eq!(
            parse_iso_ms("2024-12-03T16:00:00+02:00"),
            Some(1_733_234_400_000)
        );
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso_ms("yesterday"), None);
    }

    #[test]
    fn formats_relative_time() {
        /// The words each key is drawn with in one language.
        fn read(language: &'static str) -> impl Fn(&'static str) -> String {
            let catalog = crate::locale::Catalog::builtin();
            move |key| catalog.text(language, key).to_string()
        }

        let now = 1_000_000_000_000;
        let english = read("en");
        assert_eq!(relative_time(now, now + 5_000, &english), "just now");
        assert_eq!(relative_time(now, now - 30_000, &english), "just now");
        assert_eq!(relative_time(now, now - 5 * 60_000, &english), "5m ago");
        assert_eq!(relative_time(now, now - 3 * 3_600_000, &english), "3h ago");
        assert_eq!(relative_time(now, now - 2 * 86_400_000, &english), "2d ago");
        assert_eq!(
            relative_time(now, now - 14 * 86_400_000, &english),
            "2w ago"
        );
        assert_eq!(
            relative_time(now, now - 40 * 86_400_000, &english),
            "1mo ago"
        );
        assert_eq!(
            relative_time(now, now - 400 * 86_400_000, &english),
            "1y ago"
        );
        let spanish = read("es");
        assert_eq!(relative_time(now, now - 30_000, &spanish), "ahora mismo");
        assert_eq!(relative_time(now, now - 5 * 60_000, &spanish), "hace 5 min");
        assert_eq!(
            relative_time(now, now - 2 * 86_400_000, &spanish),
            "hace 2 d"
        );
        assert_eq!(
            relative_time(now, now - 35 * 86_400_000, &spanish),
            "hace 1 mes"
        );
        assert_eq!(
            relative_time(now, now - 400 * 86_400_000, &spanish),
            "hace 1 año"
        );
        assert_eq!(
            relative_time(now, now - 800 * 86_400_000, &spanish),
            "hace 2 años"
        );
    }
}
