//! Engram's HTTP API: the reads the browser makes, of this computer's
//! Engram (where it listens, blocking GETs) or, for a folder on another
//! machine, of that machine's, through its server (`engram`,
//! [`crate::features::remote::Runner::engram`]). Runs on the background
//! executor.

use std::time::Duration;

use gentle_core::engram::{
    Observation, ProjectSummary, parse_observations, parse_projects, recent_page,
};
use pi_rpc::remote::relay::EngramRead;
use serde_json::Value;

use crate::features::backend::Folder;

/// The text an error the screen shows is made of. These requests run on the
/// background executor, where there is no `&App` to read the interface
/// language from, so the screen builds them before handing the job over.
pub(super) struct Words {
    pub(super) not_running: String,
    pub(super) no_answer: String,
    pub(super) answered: String,
    pub(super) without_json: String,
}

/// `ENGRAM_URL`, else `ENGRAM_PORT` on loopback, else Engram's default port.
fn base_url() -> String {
    if let Ok(url) = std::env::var("ENGRAM_URL")
        && !url.trim().is_empty()
    {
        return url.trim().trim_end_matches('/').to_string();
    }
    let port = std::env::var("ENGRAM_PORT")
        .ok()
        .filter(|p| p.parse::<u16>().is_ok())
        .unwrap_or_else(|| "7437".into());
    format!("http://127.0.0.1:{port}")
}

/// What `folder`'s Engram answers `read`: its JSON, or why not. Another
/// machine's says which machine it was.
fn get(folder: &Folder, read: &EngramRead, words: &Words) -> Result<Value, String> {
    let Some(machine) = folder.machine() else {
        let (status, body) = here(read, words)?;
        return answer(status, body, words);
    };
    let answered = machine.engram(read)?;
    answer(answered.status, answered.body, words)
        .map_err(|error| format!("{}: {error}", machine.name()))
}

/// Whether `error` is nothing listening at all (Engram is stopped), as
/// opposed to something there that didn't answer: a timeout, a proxy, a
/// reply that isn't HTTP.
fn stopped(error: &ureq::Error) -> bool {
    matches!(error, ureq::Error::Io(io)
        if io.kind() == std::io::ErrorKind::ConnectionRefused)
}

/// This computer's Engram's status and JSON body for `read` (`None` when
/// the body isn't JSON): straight there, never through a proxy the
/// environment names, which would get the token.
fn here(read: &EngramRead, words: &Words) -> Result<(u16, Option<Value>), String> {
    let agent: ureq::Agent = crate::shared::http::config()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(8)))
        .build()
        .into();
    let mut request = agent.get(format!("{}{}", base_url(), read.path()));
    if let Ok(token) = std::env::var("ENGRAM_HTTP_TOKEN")
        && !token.is_empty()
    {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let mut response = request.call().map_err(|error| {
        // A stopped Engram is one thing; a request that never got an answer
        // is another, and says what went wrong instead of blaming the server.
        if stopped(&error) {
            words.not_running.clone()
        } else {
            format!("{}: {error}", words.no_answer)
        }
    })?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    Ok((status, serde_json::from_str(&body).ok()))
}

/// Engram's answer as the screen takes it: the JSON of a success, else its
/// `error`, or why there is none.
fn answer(status: u16, body: Option<Value>, words: &Words) -> Result<Value, String> {
    let json = body.ok_or_else(|| format!("{} {status} {}", words.answered, words.without_json))?;
    if !(200..300).contains(&status) {
        return Err(json["error"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("{} {status}", words.answered)));
    }
    Ok(json)
}

/// The project Engram assigns to `folder` (`GET /project/current`); `None`
/// when it assigns none, and why not when it couldn't be asked.
pub(super) fn current_project(folder: &Folder, words: &Words) -> Result<Option<String>, String> {
    let cwd = folder.to_string_lossy().into_owned();
    let json = get(folder, &EngramRead::Project { cwd }, words)?;
    Ok(json["project"]
        .as_str()
        .filter(|p| !p.is_empty())
        .map(str::to_string))
}

/// The `shown` newest observations for an empty search, else `/search`'s best
/// matches, and whether Engram holds more to browse. Neither route takes an
/// offset; `/search` also stops at Engram's result cap, so only the empty
/// search browses further (by asking again for more).
pub(super) fn load(
    folder: &Folder,
    project: Option<&str>,
    query: &str,
    shown: usize,
    words: &Words,
) -> Result<(Vec<Observation>, bool), String> {
    let recent = query.trim().is_empty();
    let project_owned = project.map(str::to_string);
    let read = if recent {
        EngramRead::Recent {
            project: project_owned,
            limit: shown + 1,
        }
    } else {
        EngramRead::Search {
            query: query.trim().to_string(),
            project: project_owned,
            limit: 40,
        }
    };
    match get(folder, &read, words) {
        Ok(value) if recent => Ok(recent_page(parse_observations(value), shown)),
        Ok(value) => Ok((parse_observations(value), false)),
        // A project Engram has never seen simply has no memories yet; a
        // request that never got an answer is a failure to show.
        Err(error)
            if project.is_some()
                && !error.starts_with(&words.no_answer)
                && error.contains("not found") =>
        {
            Ok((Vec::new(), false))
        }
        Err(error) => Err(error),
    }
}

/// Every project Engram holds memories of (`GET /projects`), most memories
/// first, for the project picker.
pub(super) fn projects(folder: &Folder, words: &Words) -> Result<Vec<ProjectSummary>, String> {
    get(folder, &EngramRead::Projects, words).map(parse_projects)
}

/// One observation (`GET /observations/{id}`), for a memory the session
/// status points at that the loaded page doesn't hold.
pub(super) fn observation(folder: &Folder, id: i64, words: &Words) -> Option<Observation> {
    serde_json::from_value(get(folder, &EngramRead::Observation { id }, words).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::sync::mpsc;

    use crate::features::backend::Folder;

    /// Set in the copy of the test binary a test reads Engram in, with the
    /// environment it gives it.
    const CHILD: &str = "GENTLE_TEST_ENGRAM_CHILD";

    fn words() -> super::Words {
        super::Words {
            not_running: "not running".into(),
            no_answer: "didn't answer".into(),
            answered: "answered".into(),
            without_json: "without JSON".into(),
        }
    }

    /// A loopback listener recording each request's first line and
    /// `Authorization` header, answering `{"project":"shop"}`. Its port, and
    /// what it heard.
    fn listening() -> (u16, mpsc::Receiver<(String, Option<String>)>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (heard, hearing) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let Some(Ok(first)) = lines.next() else {
                    continue;
                };
                let mut auth = None;
                for line in lines.map_while(Result::ok).take_while(|l| !l.is_empty()) {
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("authorization")
                    {
                        auth = Some(value.trim().to_string());
                    }
                }
                let _ = heard.send((first, auth));
                let body = r#"{"project":"shop"}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (port, hearing)
    }

    /// A loopback listener that answers every request with something that is
    /// not HTTP: a port something listens on, but not Engram. Its port.
    fn not_engram() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let Some(Ok(_first)) = lines.next() else {
                    continue;
                };
                for _ in lines.map_while(Result::ok).take_while(|l| !l.is_empty()) {}
                let _ = stream.write_all(b"banana\r\n\r\n");
            }
        });
        port
    }

    /// A port nothing listens on: a loopback listener's, closed again.
    fn nothing_listening() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        port
    }

    /// Runs `test` again in a copy of this test binary, the only one that sets
    /// `ENGRAM_URL` (the environment is shared by every test in a process).
    fn run_apart(test: &str, url: &str) {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([test, "--exact", "--nocapture"])
            .env(CHILD, "1")
            .env("ENGRAM_URL", url)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && said.contains("1 passed"),
            "{said}{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A server that is there but doesn't answer Engram's request is not a
    /// stopped Engram: the panel says what went wrong, and why.
    #[test]
    fn a_transport_failure_that_is_not_a_stopped_engram_keeps_its_cause() {
        const TEST: &str = "features::memory::client::tests::a_transport_failure_that_is_not_a_stopped_engram_keeps_its_cause";
        if std::env::var_os(CHILD).is_some() {
            let folder = Folder::here(std::env::temp_dir());
            let error = super::current_project(&folder, &words()).unwrap_err();
            assert!(!error.contains("not running"), "{error}");
            assert!(error.starts_with("didn't answer: "), "{error}");
            assert!(error.len() > "didn't answer: ".len(), "no cause: {error}");
            return;
        }
        run_apart(TEST, &format!("http://127.0.0.1:{}", not_engram()));
    }

    /// An Engram that isn't there at all is still reported as not running.
    #[test]
    fn a_stopped_engram_is_still_reported_as_not_running() {
        const TEST: &str =
            "features::memory::client::tests::a_stopped_engram_is_still_reported_as_not_running";
        if std::env::var_os(CHILD).is_some() {
            let folder = Folder::here(std::env::temp_dir());
            assert_eq!(
                super::current_project(&folder, &words()),
                Err("not running".to_string())
            );
            return;
        }
        run_apart(TEST, &format!("http://127.0.0.1:{}", nothing_listening()));
    }

    /// This computer's Engram is asked at `ENGRAM_URL` (trimmed as the
    /// server trims it), with its token, and never through a proxy the
    /// environment names, which would get the token.
    #[test]
    fn local_reads_go_to_engram_url_past_proxy_variables() {
        if std::env::var_os(CHILD).is_some() {
            let folder = Folder::here(std::env::temp_dir());
            assert_eq!(
                super::current_project(&folder, &words()),
                Ok(Some("shop".to_string()))
            );
            return;
        }
        let (engram, heard) = listening();
        let (proxy, proxied) = listening();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "features::memory::client::tests::local_reads_go_to_engram_url_past_proxy_variables",
                "--exact",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("ENGRAM_URL", format!(" http://127.0.0.1:{engram}/ "))
            .env("ENGRAM_HTTP_TOKEN", "secret");
        for key in [
            "ALL_PROXY",
            "all_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
        ] {
            child.env(key, format!("http://127.0.0.1:{proxy}"));
        }
        for key in ["NO_PROXY", "no_proxy"] {
            child.env_remove(key);
        }
        let output = child.output().unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && said.contains("1 passed"),
            "{said}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let (first, auth) = heard
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(first.starts_with("GET /project/current?cwd="), "{first}");
        assert_eq!(auth.as_deref(), Some("Bearer secret"));
        assert!(
            proxied
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err(),
            "the proxy was asked"
        );
    }
}
