//! Command line: `gentle-shell-gpui [FOLDER] [--cwd] [-p|--prompt TEXT]
//! [--open-url URL] [--diagnostics] [-V|--version] [-h|--help] [-- FOLDER]`.

use std::path::{Path, PathBuf};

/// What `--help` prints.
pub const USAGE: &str = "Usage: gentle-shell-gpui [FOLDER] [OPTIONS]

  FOLDER                      Open this folder as a workspace (default: the last one)
  --cwd                       Open the folder the app was launched in
  -p, --prompt TEXT           Start a new agent tab with this first message
  --open-url, --url URL       Show a page in the running app's browser
  --diagnostics               Record diagnostics from launch
  -V, --version               Print the version and exit
  -h, --help                  Print this help and exit
  --                          What follows is the folder, even if it starts with -

  workspace <command>         Manage the running app's workspaces (workspace --help)
  --tab t|a                   Open a terminal (t) or agent (a) tab here in the running app
  --diagnostics-report [FILE] Rank a diagnostics recording and exit";

/// `gentle-shell-gpui [FOLDER] [--cwd] [-p|--prompt TEXT]`
pub struct Cli {
    pub folder: Option<PathBuf>,
    /// `--cwd`: without `FOLDER`, open the folder the app was launched in
    /// (what `gsd` passes). A plain launch doesn't: the Start menu or Finder
    /// start in some unrelated folder, and the last workspace is restored.
    pub here: bool,
    pub prompt: Option<String>,
    /// `--open-url URL`: show a page in the running app's browser.
    pub url: Option<String>,
    /// `-V`/`--version`: print the version and exit.
    pub version: bool,
    /// `-h`/`--help`: print the usage and exit.
    pub help: bool,
    /// Options this version doesn't know, ignored instead of opened as the
    /// folder.
    pub ignored: Vec<String>,
}

pub fn parse_cli() -> Cli {
    parse_args(std::env::args_os().skip(1))
}

fn parse_args(args: impl IntoIterator<Item = std::ffi::OsString>) -> Cli {
    let mut cli = Cli {
        folder: None,
        here: false,
        prompt: None,
        url: None,
        version: false,
        help: false,
        ignored: Vec::new(),
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            // The end of the options: a folder may start with `-`.
            if cli.folder.is_none() {
                cli.folder = args.next().map(PathBuf::from);
            }
            break;
        } else if arg == "-p" || arg == "--prompt" {
            cli.prompt = args.next().map(|p| p.to_string_lossy().into_owned());
        } else if arg == "--cwd" {
            cli.here = true;
        } else if arg == "--open-url" || arg == "--url" {
            cli.url = Some(
                args.next()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            );
        } else if arg == crate::shared::diagnostics::FLAG {
            // Read by `diagnostics::enabled`.
        } else if arg == "-V" || arg == "--version" {
            cli.version = true;
        } else if arg == "-h" || arg == "--help" {
            cli.help = true;
        } else if arg.len() > 1 && arg.to_string_lossy().starts_with('-') {
            cli.ignored.push(arg.to_string_lossy().into_owned());
        } else if cli.folder.is_none() {
            cli.folder = Some(PathBuf::from(arg));
        }
    }
    cli
}

/// The folder the first tab opens: the CLI argument, else the folder the app
/// was launched in, else home (GUI launches start in `/`).
pub fn default_cwd() -> PathBuf {
    requested_folder(&parse_cli())
        .or_else(|| launch_folder(launch_dir(), pi_rpc::managed_install_root().as_deref()))
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The workspace folder this launch asks for: the folder argument, else with
/// `--cwd` the folder the app was launched in; `None` restores the last
/// workspace.
pub fn requested_folder(cli: &Cli) -> Option<PathBuf> {
    resolve_folder(cli.folder.clone(), cli.here, launch_dir())
}

/// `folder`, else with `here` the launch folder `launch`, as an existing
/// canonical folder (see [`cli_folder`]).
fn resolve_folder(folder: Option<PathBuf>, here: bool, launch: Option<PathBuf>) -> Option<PathBuf> {
    let folder = folder.or_else(|| (here && launch.is_some()).then(|| PathBuf::from(".")));
    cli_folder(folder, launch)
}

/// The CLI folder argument as an existing folder. A relative argument (`.`,
/// `myproject`) names a folder under `launch`, the folder the app was launched
/// in, not under the app's current folder, which startup moves (`main`, on
/// Windows).
fn cli_folder(arg: Option<PathBuf>, launch: Option<PathBuf>) -> Option<PathBuf> {
    arg.map(|p| match &launch {
        Some(launch) if p.is_relative() => launch.join(p),
        _ => p,
    })
    .filter(|p| p.is_dir())
    .and_then(|p| dunce::canonicalize(p).ok())
}

static LAUNCH_DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// Remember the folder the app was launched in, before startup moves the
/// app out of it (`main`, on Windows).
pub fn remember_launch_dir() {
    LAUNCH_DIR.get_or_init(|| std::env::current_dir().ok());
}

/// The folder the app was launched in: the one [`remember_launch_dir`] saw,
/// else the current one.
fn launch_dir() -> Option<PathBuf> {
    match LAUNCH_DIR.get() {
        Some(dir) => dir.clone(),
        None => std::env::current_dir().ok(),
    }
}

/// `launch` as the first tab's folder: not the root (where GUI launches
/// start) nor a folder inside gentle-ai's managed install (`managed_root`),
/// where a shortcut may start the app and where a tab would hold the
/// install open.
fn launch_folder(launch: Option<PathBuf>, managed_root: Option<&Path>) -> Option<PathBuf> {
    launch.filter(|p| {
        p.parent().is_some()
            && !managed_root.is_some_and(|root| {
                gentle_core::paths::within(
                    &p.to_string_lossy(),
                    &root.to_string_lossy(),
                    cfg!(windows),
                )
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Cli {
        parse_args(args.iter().map(std::ffi::OsString::from))
    }

    #[test]
    fn version_and_help_flags_are_not_taken_as_the_folder() {
        for flag in ["--version", "-V"] {
            let cli = parse(&[flag]);
            assert!(cli.version, "{flag}");
            assert!(!cli.help, "{flag}");
            assert_eq!(cli.folder, None, "{flag}");
        }
        for flag in ["--help", "-h"] {
            let cli = parse(&[flag]);
            assert!(cli.help, "{flag}");
            assert!(!cli.version, "{flag}");
            assert_eq!(cli.folder, None, "{flag}");
        }
    }

    /// After `--`, a folder whose name starts with `-` is the folder.
    #[test]
    fn a_double_dash_ends_the_options() {
        let cli = parse(&["--cwd", "--", "-odd folder", "extra"]);
        assert_eq!(cli.folder, Some(PathBuf::from("-odd folder")));
        assert!(cli.here);
        assert!(cli.ignored.is_empty());
        // A folder given before it keeps its place.
        let cli = parse(&["project", "--", "-other"]);
        assert_eq!(cli.folder, Some(PathBuf::from("project")));
    }

    /// An option this version doesn't know (a newer one, or one a launcher
    /// adds) is reported and skipped; the folder after it still opens.
    #[test]
    fn an_unknown_option_is_ignored_not_opened_as_the_folder() {
        let cli = parse(&["--bogus", "project"]);
        assert_eq!(cli.ignored, ["--bogus"]);
        assert_eq!(cli.folder, Some(PathBuf::from("project")));
        assert!(!cli.version && !cli.help);
    }

    /// The existing options keep working, and a value that looks like an
    /// option stays the value.
    #[test]
    fn existing_options_and_their_values_parse_as_before() {
        let cli = parse(&[
            "project",
            "--cwd",
            "-p",
            "--version",
            "--open-url",
            "https://example.com",
        ]);
        assert_eq!(cli.folder, Some(PathBuf::from("project")));
        assert!(cli.here);
        assert_eq!(cli.prompt.as_deref(), Some("--version"));
        assert_eq!(cli.url.as_deref(), Some("https://example.com"));
        assert!(!cli.version && !cli.help);
        assert!(cli.ignored.is_empty());
        // `--diagnostics` is read elsewhere and isn't unknown here.
        assert!(parse(&["--diagnostics"]).ignored.is_empty());
    }

    #[test]
    fn here_flag_uses_the_launch_folder_only_without_a_folder() {
        let base = std::env::temp_dir().join(format!("gsd-cli-test-{}", std::process::id()));
        let (here, there) = (base.join("here"), base.join("there"));
        std::fs::create_dir_all(&here).unwrap();
        std::fs::create_dir_all(&there).unwrap();
        let canon = |p: &Path| dunce::canonicalize(p).unwrap();

        // `gsd` in a folder: that folder.
        assert_eq!(
            resolve_folder(None, true, Some(here.clone())),
            Some(canon(&here))
        );
        // `gsd <folder>`: the folder wins over the launch folder.
        assert_eq!(
            resolve_folder(Some(there.clone()), true, Some(here.clone())),
            Some(canon(&there))
        );
        // A plain launch (Start menu, Finder) keeps restoring the last workspace.
        assert_eq!(resolve_folder(None, false, Some(here.clone())), None);
        // A folder that doesn't exist never falls back to the launch folder.
        assert_eq!(
            resolve_folder(Some(base.join("missing")), true, Some(here)),
            None
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A terminal launch without a folder argument opens the terminal's
    /// folder, as before the app moved off its launch folder at startup.
    #[test]
    fn a_terminal_launch_opens_the_terminals_folder() {
        let terminal = std::env::temp_dir().join("project");
        assert_eq!(
            launch_folder(Some(terminal.clone()), None),
            Some(terminal.clone())
        );
        let root = std::env::temp_dir().join("gentle-shell").join("install");
        assert_eq!(
            launch_folder(Some(terminal.clone()), Some(&root)),
            Some(terminal)
        );
    }

    #[test]
    fn a_gui_launch_at_the_root_opens_home() {
        let root = std::env::temp_dir()
            .ancestors()
            .last()
            .unwrap()
            .to_path_buf();
        assert_eq!(launch_folder(Some(root), None), None);
    }

    /// A shortcut that starts the app inside gentle-ai's managed install
    /// doesn't make that install the first tab's folder.
    #[test]
    fn a_launch_inside_the_managed_install_opens_home() {
        let root = std::env::temp_dir().join("gentle-shell").join("install");
        let programs = root
            .join("home")
            .join("AppData")
            .join("Local")
            .join("Programs")
            .join("Gentle Shell");
        assert_eq!(launch_folder(Some(programs), Some(&root)), None);
        assert_eq!(launch_folder(Some(root.clone()), Some(&root)), None);
    }

    /// A relative folder argument names a folder under the launch folder,
    /// even after startup moved the app's current folder elsewhere.
    #[test]
    fn a_relative_folder_argument_resolves_against_the_launch_folder() {
        let launch = std::env::temp_dir().join(format!("gentle-cli-launch-{}", std::process::id()));
        let project = launch.join("myproject");
        std::fs::create_dir_all(&project).unwrap();
        let expected = dunce::canonicalize(&project).unwrap();
        let resolved = cli_folder(Some(PathBuf::from("myproject")), Some(launch.clone()));
        let dot = cli_folder(Some(PathBuf::from(".")), Some(project.clone()));
        std::fs::remove_dir_all(&launch).unwrap();
        assert_eq!(resolved, Some(expected.clone()));
        assert_eq!(dot, Some(expected));
    }

    /// An absolute folder argument opens as given, as before.
    #[test]
    fn an_absolute_folder_argument_opens_as_given() {
        let folder = dunce::canonicalize(std::env::temp_dir()).unwrap();
        let elsewhere = Some(PathBuf::from("Z:\nowhere"));
        assert_eq!(cli_folder(Some(folder.clone()), elsewhere), Some(folder));
        assert_eq!(cli_folder(None, Some(std::env::temp_dir())), None);
    }
}
