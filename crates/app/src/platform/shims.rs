//! The small commands agents (and the user's terminal) get on PATH to reach
//! the running app: `gentle-open <url>` shows a page in the in-app browser,
//! `gentle-browser …` drives pages there, `gentle-device …` opens and lists
//! simulators and emulators in the device panel, `gentle-screen …` launches
//! desktop apps and looks at and uses their windows.
//!
//! They are generated shims next to the app, not more binaries: each runs
//! `gentle-shell-gpui` with a flag (`--open-url`, `--browser`, `--device`,
//! `--screen`); all but `gentle-screen` hand the request to the running app
//! through the single-instance server.

use std::path::{Path, PathBuf};

/// A fallback only for local PTYs, never part of the agents' toolchain.
pub(crate) fn terminal_bin() -> Option<PathBuf> {
    crate::shared::data_dir::app().map(|dir| dir.join("terminal").join("bin"))
}

pub fn install() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if let Some(bin) = terminal_bin() {
        let name = if cfg!(windows) { "gsd.cmd" } else { "gsd" };
        let _ = super::gsd::write_terminal_shim(&bin.join(name), &exe);
    }

    // The following commands, unlike gsd, are on every agent child's PATH.
    let Some(dir) = shim_dir() else { return };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    #[cfg(windows)]
    install_wsl(&dir.join("wsl"));
    for (name, flag) in [
        ("gentle-open", "--open-url"),
        ("gentle-browser", "--browser"),
        ("gentle-device", "--device"),
        ("gentle-screen", "--screen"),
    ] {
        let (file, body) = shim(&exe, name, flag);
        let path = dir.join(file);
        if std::fs::read_to_string(&path).ok().as_deref() == Some(body.as_str()) {
            continue;
        }
        if std::fs::write(&path, &body).is_ok() {
            make_executable(&path);
        }
    }
}

// A .cmd file is not a command in a Linux shell. Keep these out of the
// native PATH; only the WSL agent gets the matching executable and directory.
#[cfg(any(windows, test))]
fn install_wsl(bin: &Path) {
    if std::fs::create_dir_all(bin).is_err() {
        return;
    }
    for (name, flag) in [
        ("gentle-open", "--open-url"),
        ("gentle-browser", "--browser"),
    ] {
        let path = bin.join(name);
        let script = format!("#!/bin/sh\nexec \"$GENTLE_WSL_APP\" {flag} \"$@\"\n");
        if crate::features::genui::write_if_changed(&path, &script).is_some() {
            make_executable(&path);
        }
    }
}

/// Keep the login PATH (or WSL's inherited one) and WSLENV. The Windows
/// child, not Linux, reads the instance record, so don't translate it.
pub(crate) fn wsl_commands(
    launch: &mut Vec<String>,
    bin: &Path,
    exe: &Path,
    record: &Path,
    login: Option<&str>,
) {
    let script = r#"
        PATH=${4:-$PATH}
        export GENTLE_SHELL_GPUI_INSTANCE="$3"
        export WSLENV="${WSLENV:+$WSLENV:}GENTLE_SHELL_GPUI_INSTANCE/w"
        if bin=$(/usr/bin/wslpath -u "$1") && app=$(/usr/bin/wslpath -u "$2"); then
            # DrvFS can mask the execute bit on files written by Windows.
            for shim in "$bin/gentle-open" "$bin/gentle-browser"; do
                if [ -f "$shim" ] && [ ! -L "$shim" ] && [ ! -x "$shim" ]; then
                    /bin/chmod u+x "$shim" 2>/dev/null
                fi
            done
            export PATH="$bin:$PATH" GENTLE_WSL_APP="$app"
        fi
        shift 4
        exec "$@"
    "#;
    let bin = bin.to_string_lossy();
    let exe = exe.to_string_lossy();
    launch.extend(
        [
            "/bin/sh",
            "-c",
            script,
            "sh",
            bin.trim_start_matches(r"\\?\"),
            exe.trim_start_matches(r"\\?\"),
            &record.to_string_lossy(),
            login.unwrap_or_default(),
        ]
        .map(str::to_owned),
    );
}

#[cfg(unix)]
fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
}

/// Windows runs the `.cmd` shim as is.
#[cfg(not(unix))]
fn make_executable(_: &Path) {}

pub(crate) fn shim_dir() -> Option<PathBuf> {
    crate::shared::data_dir::app().map(|dir| dir.join("toolchain").join("bin"))
}

#[cfg(unix)]
fn shim(exe: &Path, name: &str, flag: &str) -> (String, String) {
    let exe = exe.to_string_lossy().replace('\'', "'\\''");
    (
        name.to_string(),
        format!("#!/bin/sh\nexec '{exe}' {flag} \"$@\"\n"),
    )
}

#[cfg(windows)]
fn shim(exe: &Path, name: &str, flag: &str) -> (String, String) {
    // `%` would be expanded by cmd.exe; the exe path is the only place it can
    // appear here.
    let exe = exe.to_string_lossy().replace('%', "%%");
    (
        format!("{name}.cmd"),
        format!("@echo off\r\n\"{exe}\" {flag} %*\r\n"),
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn wsl_keeps_the_instance_when_shim_conversion_fails() {
        let mut launch = vec![];
        let record = Path::new(r"C:\Isolated\instance.json");
        wsl_commands(
            &mut launch,
            Path::new("missing"),
            Path::new("app"),
            record,
            None,
        );
        launch[2] = launch[2].replace("/usr/bin/wslpath -u", "false");
        let output = pi_rpc::command(&launch[0])
            .args(&launch[1..])
            .args([
                "/bin/sh",
                "-c",
                r#"printf '%s\n' "$WSLENV" "$GENTLE_SHELL_GPUI_INSTANCE" "$PATH""#,
            ])
            .env_remove("WSLENV")
            .env_remove("GENTLE_SHELL_GPUI_INSTANCE")
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!(
                "GENTLE_SHELL_GPUI_INSTANCE/w\n{}\n/usr/bin:/bin\n",
                record.display()
            )
        );
    }

    #[test]
    fn wsl_agent_reaches_both_browser_commands_and_the_starting_instance() {
        let dir = std::env::temp_dir().join(format!("gpui wsl-{}", std::process::id()));
        let bin = dir.join("bin");
        install_wsl(&bin);
        use std::os::unix::fs::PermissionsExt as _;
        for name in ["gentle-open", "gentle-browser"] {
            std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o644))
                .unwrap();
        }
        let exe = dir.join("Desktop's app.exe");
        std::fs::write(&exe, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
        make_executable(&exe);
        let record = Path::new(r"C:\App Data\instance.json");
        let mut launch = vec![];
        wsl_commands(&mut launch, &bin, &exe, record, Some("/usr/bin:/bin"));
        // The temporary paths are already POSIX paths on the test host.
        launch[2] = launch[2].replace("/usr/bin/wslpath -u", "printf '%s'");
        // A read-only mount must not add diagnostics to unrelated commands.
        let mut denied = launch.clone();
        denied[2] = denied[2].replace("/bin/chmod", "sh -c 'echo denied >&2; exit 1'");
        let probe = pi_rpc::command(&denied[0])
            .args(&denied[1..])
            .args(["/bin/sh", "-c", "echo ok; echo original >&2"])
            .output()
            .unwrap();
        assert_eq!(probe.status.code(), Some(0));
        assert_eq!(probe.stdout, b"ok\n");
        assert_eq!(probe.stderr, b"original\n");
        launch.extend(
            [
                "sh",
                "-c",
                r#"
            printf '%s\n' "$WSLENV" "$GENTLE_SHELL_GPUI_INSTANCE" "$PATH"
            gentle-open 'https://localhost/?a=1&b=$HOME'
            gentle-browser --json '{"op":"tabs"}'
        "#,
            ]
            .map(str::to_string),
        );
        let output = pi_rpc::command(&launch[0])
            .args(&launch[1..])
            .env("WSLENV", "KEEP/u")
            .output()
            .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        assert!(output.stderr.is_empty());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!(
                "KEEP/u:GENTLE_SHELL_GPUI_INSTANCE/w\n{}\n{}:/usr/bin:/bin\n--open-url\nhttps://localhost/?a=1&b=$HOME\n--browser\n--json\n{{\"op\":\"tabs\"}}\n",
                record.display(),
                bin.display()
            )
        );
    }
}
