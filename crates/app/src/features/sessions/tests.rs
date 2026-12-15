//! Session file fixtures: summarizing, caching and listing real JSONL files
//! in a temp directory; who lists and opens sessions; renaming and the guard
//! on deleting them; and the screen drawn from Gentle Shell's listing in a
//! headless window.

// Not `super::*`: that re-exports `gpui_kit::*`, whose `test` attribute
// shadows the built-in one and recurses.
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gentle_core::sessions::manage::DeleteBlocker;
use gentle_core::sessions::{SessionSummary, session_dir_name};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, Modifiers, ParentElement as _, Render,
    Styled as _, Subscription, TestAppContext, Window, div,
};
use pi_rpc::desktop_rpc::{DesktopErrorCode, SessionEntry, SessionsScope};
use pi_rpc::file_cache::FileCache;

use super::discovery::{find_session, list_project_sessions, list_sessions};
use super::manage::{DeleteError, RenameError, append_name, delete_blocker, trash_session};
use super::render::first_message_line;
use super::summary::{cached_summary_in, summarize};
use super::view::{Row, choose_source, current_rows, opens_elsewhere, switch_scope};
use super::{Scope, SessionsEvent, SessionsView, Source};
use super::{newest_unopened, project_sessions, resolved_open_paths};
use crate::features::session::{ReadFailure, ReadSupport};

fn read_summary(path: &Path) -> Option<SessionSummary> {
    summarize(std::fs::File::open(path).ok()?, path)
        .ok()
        .flatten()
}

/// T9: a row's subtitle is the message's first line, trimmed as it always
/// was: leading blanks and a leading empty line never reach the row.
#[test]
fn a_row_subtitle_trims_the_message_it_shows() {
    assert_eq!(first_message_line("  leading"), "leading");
    assert_eq!(first_message_line("\nfirst\nsecond"), "first …");
    assert_eq!(first_message_line("plain"), "plain");
    // S9: the sent block never shows; a prompt of files reads as their names.
    assert_eq!(first_message_line("hi\n\nAttached files:\n- a.pdf"), "hi");
    assert_eq!(first_message_line("Attached files:\n- a.pdf"), "a.pdf");
    assert_eq!(first_message_line(""), "");
}

#[test]
fn summaries_are_cached_by_mtime_and_len() {
    use std::time::Duration;
    let tmp = TempDir::new("cache");
    let set_mtime = |path: &Path, secs: u64| {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(secs))
            .unwrap();
    };
    let cache = FileCache::new(8);
    let head = header("abc", "/w", "2024-12-03T14:00:00.000Z");
    let path = write_session(&tmp.0, "a.jsonl", &[head.clone(), user("u1", "aaaa", 1)]);
    set_mtime(&path, 6_000_000);
    let first = cached_summary_in(&cache, &path).unwrap();
    assert_eq!(first.first_message.as_deref(), Some("aaaa"));

    // Same mtime and length: the cached summary, not the new text.
    write_session(&tmp.0, "a.jsonl", &[head.clone(), user("u1", "bbbb", 1)]);
    set_mtime(&path, 6_000_000);
    assert_eq!(cached_summary_in(&cache, &path), Some(first));

    set_mtime(&path, 6_000_001);
    let second = cached_summary_in(&cache, &path).unwrap();
    assert_eq!(second.first_message.as_deref(), Some("bbbb"));
    assert_eq!(Some(second), read_summary(&path));

    // An appended turn changes the length.
    write_session(
        &tmp.0,
        "a.jsonl",
        &[head, user("u1", "bbbb", 1), user("u2", "c", 2)],
    );
    set_mtime(&path, 6_000_001);
    assert_eq!(cached_summary_in(&cache, &path).unwrap().message_count, 2);

    // Non-session files are cached as such.
    let other = write_session(&tmp.0, "b.jsonl", &[user("u1", "hi", 1)]);
    assert_eq!(cached_summary_in(&cache, &other), None);
    assert_eq!(
        cached_summary_in(&cache, &tmp.0.join("missing.jsonl")),
        None
    );
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("gs-sessions-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn header(id: &str, cwd: &str, ts: &str) -> String {
    format!(r#"{{"type":"session","version":3,"id":"{id}","timestamp":"{ts}","cwd":"{cwd}"}}"#)
}

fn user(id: &str, text: &str, ts_ms: i64) -> String {
    format!(
        r#"{{"type":"message","id":"{id}","parentId":null,"timestamp":"2024-12-03T14:00:01.000Z","message":{{"role":"user","content":[{{"type":"text","text":"{text}"}},{{"type":"image","data":"AAAA","mimeType":"image/png"}}],"timestamp":{ts_ms}}}}}"#
    )
}

fn write_session(dir: &Path, file: &str, lines: &[String]) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(file);
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    path
}

#[test]
fn parses_synthetic_session() {
    let tmp = TempDir::new("parse");
    let lines = vec![
        header("abc-123", "/work/proj", "2024-12-03T14:00:00.000Z"),
        r#"{"type":"message","id":"s1","parentId":null,"timestamp":"2024-12-03T14:00:00.500Z","message":{"role":"system","content":"","sections":{"preamble":"x"},"timestamp":1733234400500}}"#.to_string(),
        "not json at all".to_string(),
        String::new(),
        // JSON-escaped newline: the stored text is "Fix the login bug\nplease".
        user("u1", "Fix the login bug\\nplease", 1_733_234_401_000),
        r#"{"type":"message","id":"a1","parentId":"u1","timestamp":"2024-12-03T14:00:02.000Z","message":{"role":"assistant","content":[{"type":"toolCall","id":"c","name":"bash","arguments":{"model":"decoy"}}],"api":"anthropic-messages","provider":"anthropic","model":"claude-sonnet-4-5","stopReason":"stop","timestamp":1733234402000}}"#.to_string(),
        r#"{"type":"message","id":"t1","parentId":"a1","timestamp":"2024-12-03T14:00:03.000Z","message":{"role":"toolResult","toolCallId":"c","toolName":"bash","content":[{"type":"text","text":"ok"}],"isError":false,"timestamp":1733234499000}}"#.to_string(),
        r#"{"type":"session_info","id":"i1","parentId":"t1","timestamp":"2024-12-03T14:01:00.000Z","name":"  Auth fixes  "}"#.to_string(),
        user("u2", "second question", 1_733_234_410_000),
    ];
    let path = write_session(&tmp.0, "2024-12-03T14-00-00-000Z_abc-123.jsonl", &lines);
    let s = read_summary(&path).expect("session parses");
    assert_eq!(s.id, "abc-123");
    assert_eq!(s.cwd, PathBuf::from("/work/proj"));
    assert_eq!(s.name.as_deref(), Some("Auth fixes"));
    assert_eq!(
        s.first_message.as_deref(),
        Some("Fix the login bug\nplease")
    );
    assert_eq!(s.message_count, 5);
    assert_eq!(s.model.as_deref(), Some("claude-sonnet-4-5"));
    // Tool results do not count as activity; the last user message does.
    assert_eq!(s.modified_ms, 1_733_234_410_000);
    assert!(!s.truncated);
    assert_eq!(s.title(), "Auth fixes");
    assert!(s.matches("login"));
    assert!(s.matches("auth"));
    assert!(s.matches("work/proj"));
    assert!(!s.matches("kubernetes"));
}

#[test]
fn later_empty_name_clears_and_model_change_counts() {
    let tmp = TempDir::new("clear");
    let lines = vec![
        header("x", "/p", "2024-12-03T14:00:00.000Z"),
        r#"{"type":"session_info","id":"i1","parentId":null,"timestamp":"2024-12-03T14:01:00.000Z","name":"Old"}"#.to_string(),
        r#"{"type":"session_info","id":"i2","parentId":"i1","timestamp":"2024-12-03T14:02:00.000Z","name":""}"#.to_string(),
        r#"{"type":"model_change","id":"m1","parentId":"i2","timestamp":"2024-12-03T14:05:00.000Z","provider":"openai","modelId":"gpt-4o"}"#.to_string(),
    ];
    let s = read_summary(&write_session(&tmp.0, "a.jsonl", &lines)).unwrap();
    assert_eq!(s.name, None);
    assert_eq!(s.first_message, None);
    assert_eq!(s.model.as_deref(), Some("gpt-4o"));
    assert_eq!(s.message_count, 0);
    // No activity: falls back to the header timestamp.
    assert_eq!(s.modified_ms, 1_733_234_400_000);
    assert_eq!(s.title(), "(no messages)");
}

#[test]
fn rejects_files_without_header() {
    let tmp = TempDir::new("noheader");
    let path = write_session(&tmp.0, "b.jsonl", &[user("u1", "hi", 1)]);
    assert_eq!(read_summary(&path), None);
    let empty = write_session(&tmp.0, "c.jsonl", &[]);
    assert_eq!(read_summary(&empty), None);
}

#[test]
fn lists_project_and_all_sorted_newest_first() {
    let tmp = TempDir::new("list");
    let agent = tmp.0.join("agent");
    let cwd = PathBuf::from("/work/proj");
    let project = agent.join("sessions").join(session_dir_name(&cwd));
    let other = agent.join("sessions").join("--work-other--");
    write_session(
        &project,
        "old.jsonl",
        &[
            header("old", "/work/proj", "2024-01-01T00:00:00Z"),
            user("u", "older", 1_000_000),
        ],
    );
    write_session(
        &project,
        "new.jsonl",
        &[
            header("new", "/work/proj", "2024-01-01T00:00:00Z"),
            user("u", "newer", 3_000_000),
        ],
    );
    write_session(&project, "notes.txt", &["ignored".to_string()]);
    write_session(
        &project,
        "junk.jsonl",
        &["{\"type\":\"message\"}".to_string()],
    );
    write_session(
        &other,
        "x.jsonl",
        &[
            header("other", "/work/other", "2024-01-01T00:00:00Z"),
            user("u", "elsewhere", 2_000_000),
        ],
    );

    let ids = |v: Vec<SessionSummary>| v.into_iter().map(|s| s.id).collect::<Vec<_>>();
    assert_eq!(
        ids(list_sessions(&agent, &cwd, Scope::Project)),
        ["new", "old"]
    );
    assert_eq!(
        ids(list_sessions(&agent, &cwd, Scope::All)),
        ["new", "other", "old"]
    );
    assert!(list_sessions(&agent, Path::new("/nowhere"), Scope::Project).is_empty());
}

#[test]
fn custom_session_dir_filters_by_header_cwd() {
    let tmp = TempDir::new("custom");
    let agent = tmp.0.join("agent");
    let flat = tmp.0.join("flat");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::write(
        agent.join("settings.json"),
        format!(
            "{{\"sessionDir\": {}}}",
            serde_json::to_string(&flat.to_string_lossy()).unwrap()
        ),
    )
    .unwrap();
    write_session(
        &flat,
        "a.jsonl",
        &[header("mine", "/work/proj", "2024-01-01T00:00:00Z")],
    );
    write_session(
        &flat,
        "b.jsonl",
        &[header("theirs", "/work/other", "2024-01-02T00:00:00Z")],
    );
    let cwd = Path::new("/work/proj");
    let ids = |v: Vec<SessionSummary>| v.into_iter().map(|s| s.id).collect::<Vec<_>>();
    assert_eq!(ids(list_sessions(&agent, cwd, Scope::Project)), ["mine"]);
    assert_eq!(
        ids(list_sessions(&agent, cwd, Scope::All)),
        ["theirs", "mine"]
    );
}

/// A workspace under `\\wsl.localhost` lists the sessions its distro's Pi
/// wrote, named and headed with the Linux path (and, with `sessionDir`, kept
/// flat and matched by that header), and reads them back as the host folder
/// the app opens tabs in. Sessions of another folder stay out.
#[test]
fn a_wsl_project_lists_the_sessions_its_distro_wrote() {
    use gentle_core::backend::Backend;
    use gentle_core::sessions::ProjectCwds;

    let tmp = TempDir::new("wsl");
    let agent = tmp.0.join("agent");
    let host = PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\proj");
    let project = ProjectCwds::new(
        &host,
        &Backend::Wsl {
            distro: "Ubuntu".into(),
        },
    );
    let pi = agent.join("sessions").join("--home-me-proj--");
    write_session(
        &pi,
        "a.jsonl",
        &[header("mine", "/home/me/proj", "2024-01-01T00:00:00Z")],
    );
    write_session(
        &agent.join("sessions").join("--home-me-other--"),
        "b.jsonl",
        &[header("theirs", "/home/me/other", "2024-01-02T00:00:00Z")],
    );
    let listed = list_project_sessions(&agent, &project, Scope::Project);
    assert_eq!(
        listed.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["mine"]
    );
    assert_eq!(listed[0].cwd, host);

    // With a flat `sessionDir`, the header's Linux path matches too.
    let flat = tmp.0.join("flat");
    std::fs::write(
        agent.join("settings.json"),
        format!(
            "{{\"sessionDir\": {}}}",
            serde_json::to_string(&flat.to_string_lossy()).unwrap()
        ),
    )
    .unwrap();
    write_session(
        &flat,
        "c.jsonl",
        &[header("flat-mine", "/home/me/proj", "2024-01-03T00:00:00Z")],
    );
    write_session(
        &flat,
        "d.jsonl",
        &[header(
            "flat-theirs",
            "/home/me/other",
            "2024-01-04T00:00:00Z",
        )],
    );
    let listed = list_project_sessions(&agent, &project, Scope::Project);
    assert_eq!(
        listed.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["flat-mine"]
    );
    assert_eq!(listed[0].cwd, host);
}

/// A WSL tab names its open conversation with the Linux path its Pi
/// reports, while the listing names it from this computer: Continue last
/// session still counts it as open, whether the tab was there when the
/// listing began (resolved in the background) or opened since (compared by
/// spelling only, nothing read on the UI thread).
#[test]
fn continue_last_session_sees_a_wsl_tab_through_its_linux_path() {
    use gentle_core::backend::Backend;

    let wsl = Backend::Wsl {
        distro: "Ubuntu".into(),
    };
    let summary = |path: &str, id: &str| SessionSummary {
        path: PathBuf::from(path),
        id: id.into(),
        cwd: PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\proj"),
        name: None,
        first_message: Some(id.into()),
        modified_ms: 0,
        message_count: 1,
        truncated: false,
        model: None,
    };
    let sessions = vec![
        summary(r"\\wsl.localhost\Ubuntu\home\me\s\new.jsonl", "new"),
        summary(r"\\wsl.localhost\Ubuntu\home\me\s\old.jsonl", "old"),
    ];
    let open = vec![PathBuf::from("/home/me/s/new.jsonl")];
    let resolved = resolved_open_paths(&open, &wsl);
    assert_eq!(
        newest_unopened(&sessions, &open, &resolved, &wsl).map(|s| s.id),
        Some("old".to_string())
    );
    assert_eq!(
        newest_unopened(&sessions, &open, &Default::default(), &wsl).map(|s| s.id),
        Some("old".to_string())
    );
    // A tab opened from the listing names its file as this computer does
    // until its Pi reports the Linux path: that spelling counts as open too,
    // with either separator, never mapped again.
    for host in [
        r"\\wsl.localhost\Ubuntu\home\me\s\new.jsonl",
        "//wsl.localhost/Ubuntu/home/me/s/new.jsonl",
    ] {
        let open = vec![PathBuf::from(host)];
        let resolved = resolved_open_paths(&open, &wsl);
        assert_eq!(
            newest_unopened(&sessions, &open, &resolved, &wsl).map(|s| s.id),
            Some("old".to_string()),
            "{host}"
        );
        assert_eq!(
            newest_unopened(&sessions, &open, &Default::default(), &wsl).map(|s| s.id),
            Some("old".to_string()),
            "{host}"
        );
    }
    // On this computer a Linux-looking path is just a path: nothing maps it.
    assert_eq!(
        newest_unopened(&sessions, &open, &Default::default(), &Backend::Local).map(|s| s.id),
        Some("new".to_string())
    );
}

#[test]
fn continue_last_session_skips_sessions_open_by_another_spelling() {
    use gentle_core::backend::Backend;

    let tmp = TempDir::new("continue");
    let agent = tmp.0.join("agent");
    let cwd = tmp.0.join("project");
    let dir = agent.join("sessions").join(session_dir_name(&cwd));
    let old = write_session(
        &dir,
        "2024-01-01T00-00-00-000Z_old.jsonl",
        &[
            header("old", "/work/proj", "2024-01-01T00:00:00Z"),
            user("u", "older", 1_000_000),
        ],
    );
    let new = write_session(
        &dir,
        "2024-01-02T00-00-00-000Z_new.jsonl",
        &[
            header("new", "/work/proj", "2024-01-02T00:00:00Z"),
            user("u", "newer", 2_000_000),
        ],
    );
    let (sessions, _) = project_sessions(&agent, &cwd);
    assert_eq!(
        sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["new", "old"]
    );
    let first = newest_unopened(&sessions, &[], &Default::default(), &Backend::Local).unwrap();
    assert_eq!(first.id, "new");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let spelled = dir.join("sub").join("..").join(new.file_name().unwrap());
    let old_path = dunce::canonicalize(&old).unwrap();
    let snapshot = vec![spelled.clone()];
    let resolved = resolved_open_paths(&snapshot, &Backend::Local);
    assert_eq!(resolved.get(&spelled), Some(&first.path));
    assert_eq!(
        newest_unopened(&sessions, &snapshot, &resolved, &Backend::Local).map(|s| s.path),
        Some(old_path.clone())
    );
    // A tab added after the background snapshot is absent from the map: the
    // pure lexical identity still matches the same file, with no disk call.
    let late = first
        .path
        .parent()
        .unwrap()
        .join("sub")
        .join("..")
        .join(first.path.file_name().unwrap());
    assert_eq!(
        newest_unopened(&sessions, &[late], &resolved, &Backend::Local).map(|s| s.id),
        Some("old".to_string())
    );
    // Re-applying the rule to the same candidates after the first request
    // finishes skips what it opened instead of selecting it again.
    let first_open = std::slice::from_ref(&first.path);
    let first_resolved = resolved_open_paths(first_open, &Backend::Local);
    assert_eq!(
        newest_unopened(&sessions, first_open, &first_resolved, &Backend::Local).map(|s| s.id),
        Some("old".to_string())
    );
    let both = [first.path, old_path];
    let both_resolved = resolved_open_paths(&both, &Backend::Local);
    assert_eq!(
        newest_unopened(&sessions, &both, &both_resolved, &Backend::Local),
        None
    );
}

#[test]
fn a_session_is_found_by_id_in_any_project() {
    let tmp = TempDir::new("find");
    let agent = tmp.0.join("agent");
    let other = Path::new("/elsewhere/proj");
    let dir = agent.join("sessions").join(session_dir_name(other));
    write_session(
        &dir,
        "2024-12-03T14-00-00-000Z_abc-1.jsonl",
        &[header(
            "abc-1",
            "/elsewhere/proj",
            "2024-12-03T14:00:00.000Z",
        )],
    );
    // A file named otherwise is still found by its header.
    write_session(
        &dir,
        "renamed.jsonl",
        &[header(
            "abc-2",
            "/elsewhere/proj",
            "2024-12-03T14:00:00.000Z",
        )],
    );
    let found = find_session(&agent, "abc-1").unwrap();
    assert_eq!(found.cwd, other);
    assert!(found.path.ends_with("2024-12-03T14-00-00-000Z_abc-1.jsonl"));
    assert_eq!(find_session(&agent, "abc-2").unwrap().id, "abc-2");
    assert!(find_session(&agent, "missing").is_none());
}

#[test]
fn the_shell_lists_only_its_own_folder_and_when_it_offers_both_methods() {
    let cwd = Path::new("/w/proj");
    let rpc = [ReadSupport::Rpc, ReadSupport::Rpc];
    assert_eq!(choose_source(Some(cwd), cwd, rpc, false), Source::Shell);
    assert_eq!(
        choose_source(Some(Path::new("/w/other")), cwd, rpc, false),
        Source::Files,
        "another folder's tab would list another project"
    );
    assert_eq!(choose_source(None, cwd, rpc, false), Source::Files);
    assert_eq!(
        choose_source(
            Some(cwd),
            cwd,
            [ReadSupport::Rpc, ReadSupport::Legacy],
            false
        ),
        Source::Files,
        "listing without switching by id is the files' job"
    );
    assert_eq!(
        choose_source(
            Some(cwd),
            cwd,
            [ReadSupport::NotReady, ReadSupport::Rpc],
            false
        ),
        Source::Undecided
    );
}

/// A tab of another machine lists that machine's sessions through its
/// Shell, whose folder there is not the tab's own (this computer's): never
/// this computer's files, also when its Shell can't list or switch.
#[test]
fn a_remote_tab_never_lists_this_computers_files() {
    let here = Path::new("/Users/me/workspace");
    let there = Path::new("/srv/gentle-shell");
    let rpc = [ReadSupport::Rpc, ReadSupport::Rpc];
    assert_eq!(choose_source(Some(here), there, rpc, true), Source::Shell);
    for support in [
        [ReadSupport::Rpc, ReadSupport::Legacy],
        [ReadSupport::Legacy, ReadSupport::Rpc],
        [ReadSupport::Legacy, ReadSupport::Legacy],
    ] {
        assert_eq!(
            choose_source(Some(here), there, support, true),
            Source::Unserved
        );
    }
    assert_eq!(
        choose_source(
            Some(here),
            there,
            [ReadSupport::NotReady, ReadSupport::Rpc],
            true
        ),
        Source::Undecided
    );
}

fn entry(id: &str, project: &str, current: bool) -> SessionEntry {
    SessionEntry {
        id: id.into(),
        name: None,
        modified: 1_793_577_600_000,
        message_count: Some(3),
        first_message: format!("Question in {project}"),
        project: project.into(),
        current,
    }
}

#[test]
fn other_projects_open_in_a_new_tab() {
    let cwd = Path::new("/w/gentle-shell");
    let here = entry("a", "gentle-shell", false);
    let there = entry("b", "other", false);
    assert_eq!(switch_scope(Scope::Project, &here, cwd), Some(None));
    assert_eq!(
        switch_scope(Scope::All, &here, cwd),
        Some(Some(SessionsScope::Project)),
        "a same-named folder is tried here first"
    );
    assert_eq!(switch_scope(Scope::All, &there, cwd), None);

    let not_found = ReadFailure::Refused {
        code: Some(DesktopErrorCode::NotFound),
        message: "No session with that id in the requested scope".into(),
    };
    assert!(opens_elsewhere(&not_found, Some(SessionsScope::Project)));
    assert!(
        !opens_elsewhere(&not_found, None),
        "not found in its own project is gone, not elsewhere"
    );
    assert!(opens_elsewhere(&ReadFailure::Unsupported, None));
    let refused = ReadFailure::Refused {
        code: Some(DesktopErrorCode::SessionsUnavailable),
        message: "x".into(),
    };
    assert!(!opens_elsewhere(&refused, Some(SessionsScope::Project)));
    assert!(!opens_elsewhere(
        &ReadFailure::Timeout,
        Some(SessionsScope::Project)
    ));
}

struct Host {
    view: Entity<SessionsView>,
    closed: usize,
    _subscription: Subscription,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.view.clone())
    }
}

#[gpui::test]
fn a_shell_listing_renders_and_its_current_session_closes(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (host, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut view =
                SessionsView::empty(PathBuf::from("/w/gentle-shell"), None, None, window, cx);
            view.source = Source::Shell;
            view.scope = Scope::All;
            view.entries = vec![entry("a", "gentle-shell", true), entry("b", "other", false)];
            view.next_cursor = Some("next".into());
            view
        });
        let subscription = cx.subscribe(&view, |host: &mut Host, _, event: &SessionsEvent, _| {
            if matches!(event, SessionsEvent::Close) {
                host.closed += 1;
            }
        });
        Host {
            view,
            closed: 0,
            _subscription: subscription,
        }
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("session-row-0").is_some());
    assert!(cx.debug_bounds("session-row-1").is_some());
    assert!(cx.debug_bounds("session-row-2").is_none());
    assert!(
        cx.debug_bounds("sessions-more").is_some(),
        "a cursor offers older sessions"
    );
    let count = cx.update(|_, cx| host.read(cx).view.read(cx).count());
    assert_eq!(count, 2);

    // The current session is already open: clicking it just closes.
    let at = cx.debug_bounds("session-row-0").unwrap().center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| host.read(cx).closed), 1);
}

/// The files view of `current` with `listed` loaded, the way a load leaves it.
fn listed_view<'a>(
    current: &Path,
    listed: Vec<SessionSummary>,
    cx: &'a mut TestAppContext,
) -> (Entity<SessionsView>, &'a mut gpui_kit::VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let current = current.to_path_buf();
    cx.add_window_view(|window, cx| {
        let mut view = SessionsView::empty(PathBuf::from("/w"), Some(current), None, window, cx);
        view.current_rows = current_rows(view.current.as_deref(), &listed);
        view.sessions = listed;
        view
    })
}

/// A summary of `file` listed under the spelling `listed`.
fn listed_as(file: &Path, listed: PathBuf) -> SessionSummary {
    let mut summary = read_summary(file).unwrap();
    summary.path = listed;
    summary
}

/// Which listed rows are drawn as the current session.
fn marked(view: &Entity<SessionsView>, cx: &mut gpui_kit::VisualTestContext) -> Vec<bool> {
    cx.update(|_, cx| {
        let view = view.read(cx);
        view.sessions
            .iter()
            .map(|s| view.is_current(Row::File(s)))
            .collect()
    })
}

#[gpui::test]
fn drawing_a_row_does_not_resolve_its_path_again(cx: &mut TestAppContext) {
    let tmp = TempDir::new("current-resolved");
    std::fs::create_dir_all(tmp.0.join("sub")).unwrap();
    let head = [header("c", "/w", "2024-01-01T00:00:00Z")];
    let current = write_session(&tmp.0, "current.jsonl", &head);
    let other = write_session(&tmp.0, "other.jsonl", &head);
    let listed = vec![
        listed_as(&current, tmp.0.join("sub").join("..").join("current.jsonl")),
        listed_as(&other, other.clone()),
    ];
    let (view, cx) = listed_view(&current, listed, cx);
    // Gone from disk, the files cannot be resolved: a row answers from what
    // was resolved when the list loaded.
    std::fs::remove_dir_all(&tmp.0).unwrap();
    assert_eq!(marked(&view, cx), [true, false]);
}

#[gpui::test]
fn a_row_spelled_differently_is_still_the_current_session(cx: &mut TestAppContext) {
    let tmp = TempDir::new("current-spelling");
    std::fs::create_dir_all(tmp.0.join("real").join("sub")).unwrap();
    let head = [header("c", "/w", "2024-01-01T00:00:00Z")];
    let real = tmp.0.join("real");
    let current = write_session(&real, "current.jsonl", &head);
    let other = write_session(&real, "other.jsonl", &head);
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut listed = vec![
        listed_as(&current, current.clone()),
        listed_as(&current, real.join("sub").join("..").join("current.jsonl")),
        listed_as(&other, real.join("sub").join("..").join("other.jsonl")),
    ];
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut expected = vec![true, true, false];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&real, tmp.0.join("link")).unwrap();
        listed.push(listed_as(
            &current,
            tmp.0.join("link").join("current.jsonl"),
        ));
        listed.push(listed_as(&other, tmp.0.join("link").join("other.jsonl")));
        expected.extend([true, false]);
    }
    let (view, cx) = listed_view(&current, listed, cx);
    assert_eq!(marked(&view, cx), expected);
}

/// A restored tab reads its session file's conversation before the
/// backend is up: the active branch's messages, nothing for a file it
/// can't use, and nothing past the size every session read stops at.
#[test]
fn a_resumed_session_file_reads_as_its_conversation() {
    let tmp = TempDir::new("resume");
    let path = write_session(
        &tmp.0,
        "a.jsonl",
        &[
            header("abc", "/w", "2024-12-03T14:00:00.000Z"),
            user("u1", "hello", 1),
        ],
    );
    let messages = super::resumed_messages(&path).expect("a session");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"][0]["text"], "hello");

    assert_eq!(super::resumed_messages(&tmp.0.join("gone.jsonl")), None);
    let notes = write_session(&tmp.0, "notes.jsonl", &["just text".to_string()]);
    assert_eq!(super::resumed_messages(&notes), None);

    let huge = tmp.0.join("huge.jsonl");
    std::fs::copy(&path, &huge).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&huge)
        .unwrap()
        .set_len(gentle_core::sessions::MAX_SCAN_BYTES + 1)
        .unwrap();
    assert_eq!(super::resumed_messages(&huge), None);
}

fn reply(id: &str, parent: &str) -> String {
    format!(
        r#"{{"type":"message","id":"{id}","parentId":"{parent}","timestamp":"2024-12-03T14:00:02.000Z","message":{{"role":"assistant","content":[{{"type":"text","text":"done"}}],"timestamp":1733234402000}}}}"#
    )
}

fn last_entry(path: &Path) -> serde_json::Value {
    let text = std::fs::read_to_string(path).unwrap();
    serde_json::from_str(text.lines().last().unwrap()).unwrap()
}

/// A rename appends Pi's own `session_info` entry: the listing (here and in
/// the terminal's `/resume`) shows the name, and the conversation the file
/// resumes to is the same one.
#[test]
fn a_rename_names_the_file_and_keeps_its_conversation() {
    let tmp = TempDir::new("rename");
    let path = write_session(
        &tmp.0,
        "a.jsonl",
        &[
            header("abc", "/w", "2024-12-03T14:00:00.000Z"),
            user("u1", "fix the login", 1_733_234_401_000),
            reply("a1", "u1"),
        ],
    );
    let before = super::resumed_messages(&path).unwrap();

    append_name(&path, "Login fixes").unwrap();
    let first = last_entry(&path);
    assert_eq!(first["type"], "session_info");
    assert_eq!(first["parentId"], "a1");
    assert_eq!(first["name"], "Login fixes");
    let id = first["id"].as_str().unwrap();
    assert!(id.len() == 8 && id.chars().all(|c| c.is_ascii_hexdigit()));
    assert!(gentle_core::usage::time::parse_iso_ms(first["timestamp"].as_str().unwrap()).is_some());
    let summary = read_summary(&path).unwrap();
    assert_eq!(summary.name.as_deref(), Some("Login fixes"));
    assert_eq!(summary.message_count, 2);
    assert_eq!(super::resumed_messages(&path).unwrap(), before);

    // A second name goes under the first, and wins.
    append_name(&path, "Auth").unwrap();
    assert_eq!(last_entry(&path)["parentId"], first["id"]);
    assert_eq!(read_summary(&path).unwrap().name.as_deref(), Some("Auth"));
    assert_eq!(super::resumed_messages(&path).unwrap(), before);
}

/// A rename never makes a file up: not for one that is gone, not over one
/// that is not a session, and never glued onto an unterminated last line.
#[test]
fn a_rename_never_creates_or_corrupts_a_file() {
    let tmp = TempDir::new("rename-safe");
    let gone = tmp.0.join("gone.jsonl");
    assert!(matches!(append_name(&gone, "x"), Err(RenameError::Io(_))));
    assert!(!gone.exists());

    let notes = write_session(&tmp.0, "notes.jsonl", &[user("u1", "hi", 1)]);
    let text = std::fs::read_to_string(&notes).unwrap();
    assert!(matches!(
        append_name(&notes, "x"),
        Err(RenameError::NotASession)
    ));
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), text);

    let open = tmp.0.join("open.jsonl");
    std::fs::write(
        &open,
        [
            header("o", "/w", "2024-12-03T14:00:00.000Z"),
            user("u1", "hi", 1),
        ]
        .join("\n"),
    )
    .unwrap();
    append_name(&open, "Named").unwrap();
    let text = std::fs::read_to_string(&open).unwrap();
    assert!(text.ends_with('\n'));
    for line in text.lines() {
        serde_json::from_str::<serde_json::Value>(line).expect("every line is one entry");
    }
    assert_eq!(read_summary(&open).unwrap().name.as_deref(), Some("Named"));
}

/// A process that has exited, for a pid nothing runs.
fn exited_pid() -> u32 {
    let mut child = if cfg!(windows) {
        std::process::Command::new("cmd")
            .args(["/C", "exit"])
            .spawn()
    } else {
        std::process::Command::new("true").spawn()
    }
    .unwrap();
    child.wait().unwrap();
    child.id()
}

/// A session is deleted only once no tab of the window shows it and no
/// Gentle Shell publishes a live desktop snapshot for it.
#[test]
fn a_delete_waits_for_every_tab_and_gentle_shell_running_the_session() {
    let tmp = TempDir::new("delete-guard");
    let agent = tmp.0.join("agent");
    let dir = agent.join("sessions").join("--w--");
    let path = write_session(
        &dir,
        "2024-12-03T14-00-00-000Z_abc.jsonl",
        &[header("abc", "/w", "2024-12-03T14:00:00.000Z")],
    );
    let session = read_summary(&path).unwrap();
    assert_eq!(delete_blocker(&session, &[], &agent, true), None);

    // A tab that shows it, under another spelling of the same file.
    let spelled = dir.join(".").join(path.file_name().unwrap());
    assert_eq!(
        delete_blocker(
            &session,
            &[tmp.0.join("other.jsonl"), spelled],
            &agent,
            true
        ),
        Some(DeleteBlocker::OpenInTab)
    );

    let feeds = agent.join("desktop").join("sessions");
    std::fs::create_dir_all(&feeds).unwrap();
    let snapshot = |id: &str, pid: u32| {
        format!(
            r#"{{"schema":"gentle-shell.desktop-feed/v1","identity":{{"sessionId":"{id}","pid":{pid},"mode":"interactive"}}}}"#
        )
    };
    std::fs::write(
        feeds.join("other.json"),
        snapshot("other", std::process::id()),
    )
    .unwrap();
    assert_eq!(delete_blocker(&session, &[], &agent, true), None);

    // A crashed Gentle Shell's snapshot: gone, provably, only on this computer.
    std::fs::write(feeds.join("abc.json"), snapshot("abc", exited_pid())).unwrap();
    assert_eq!(delete_blocker(&session, &[], &agent, true), None);
    assert_eq!(
        delete_blocker(&session, &[], &agent, false),
        Some(DeleteBlocker::Running)
    );

    // A live one (this test process stands for it) keeps the file.
    std::fs::write(feeds.join("abc.json"), snapshot("abc", std::process::id())).unwrap();
    assert_eq!(
        delete_blocker(&session, &[], &agent, true),
        Some(DeleteBlocker::Running)
    );
    assert!(matches!(
        trash_session(&session, &[], &agent, true),
        Err(DeleteError::Blocked(DeleteBlocker::Running))
    ));
    assert!(path.exists());
}

/// Renaming from the row: the name typed in its field (trimmed, as Pi does)
/// lands in the file and in the row; cancelling saves nothing.
#[gpui::test]
fn a_row_renames_its_session_file(cx: &mut TestAppContext) {
    let tmp = TempDir::new("rename-row");
    let path = write_session(
        &tmp.0,
        "a.jsonl",
        &[
            header("abc", "/w", "2024-12-03T14:00:00.000Z"),
            user("u1", "first prompt", 1),
        ],
    );
    let listed = vec![read_summary(&path).unwrap()];
    let (view, cx) = listed_view(&tmp.0.join("none.jsonl"), listed, cx);
    let type_name =
        |view: &Entity<SessionsView>, text: &str, cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    let target = Row::File(&view.sessions[0]).target();
                    view.start_rename(&target, "first prompt".into(), window, cx);
                    let input = view.renaming.as_ref().unwrap().input.clone();
                    input.update(cx, |state, cx| state.set_value(text, window, cx));
                })
            });
        };

    type_name(&view, "ignored", cx);
    cx.update(|window, cx| view.update(cx, |view, cx| view.finish_rename(false, window, cx)));
    cx.run_until_parked();
    assert_eq!(read_summary(&path).unwrap().name, None);

    type_name(&view, "  Login fixes ", cx);
    cx.update(|window, cx| view.update(cx, |view, cx| view.finish_rename(true, window, cx)));
    cx.run_until_parked();
    assert_eq!(
        read_summary(&path).unwrap().name.as_deref(),
        Some("Login fixes")
    );
    let shown = cx.update(|_, cx| view.read(cx).sessions[0].name.clone());
    assert_eq!(shown.as_deref(), Some("Login fixes"));
    assert!(cx.update(|_, cx| view.read(cx).renaming.is_none()));
}

/// A restored tab without a saved title is named from its session file: its
/// name, else its first prompt; a file with neither gives no title.
#[test]
fn a_session_file_names_a_restored_tab() {
    let tmp = TempDir::new("file-title");
    let head = header("abc", "/w", "2024-12-03T14:00:00.000Z");
    let prompted = write_session(
        &tmp.0,
        "a.jsonl",
        &[head.clone(), user("u1", "Fix the relay titles\\nmore", 1)],
    );
    assert_eq!(
        super::file_title(&prompted).as_deref(),
        Some("Fix the relay titles …")
    );
    let named = write_session(
        &tmp.0,
        "b.jsonl",
        &[
            head.clone(),
            user("u1", "first prompt", 1),
            r#"{"type":"session_info","id":"i1","parentId":"u1","timestamp":"2024-12-03T14:01:00.000Z","name":"Auth fixes"}"#.to_string(),
        ],
    );
    assert_eq!(super::file_title(&named).as_deref(), Some("Auth fixes"));
    let empty = write_session(&tmp.0, "c.jsonl", &[head]);
    assert_eq!(super::file_title(&empty), None);
    assert_eq!(super::file_title(&tmp.0.join("missing.jsonl")), None);
}
