//! First-run onboarding engine: checks every dependency Gentle Shell needs on
//! this OS and installs what's missing without sudo. Anything that needs a
//! password or an interactive login is handed to the user as a terminal
//! command (`Fix::Terminal`).
//!
//! Toolchains it installs live in `<data dir>/gentle-shell-gpui/toolchain/`
//! (`node/`, `npm-global/`, `bin/`); `apply_toolchain_path` puts them first
//! on pi-rpc's search PATH, so sessions find them on every launch.

pub mod devices;
mod extras;
mod fetch;
mod gentle;
pub mod maestro;
pub mod music;
mod probe;
mod remote;
pub mod tower;

use std::path::{Path, PathBuf};

use gpui_kit::App;
use serde_json::json;

use crate::features::app_update::Extraction;
use crate::shared::language;

pub use fetch::diagram_renderer_source;
pub use probe::platform_label;
use probe::{DEADLINE, Version, capture, parse_version};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CheckId {
    Node,
    Go,
    GentleShell,
    Setup,
    Provider,
    Git,
    Engram,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Required,
    Recommended,
}

/// The text says what was found, or why not.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Ok(String),
    Missing(String),
    Outdated(String),
    Failed(String),
}

/// `Auto`: `install` does it unattended. `Terminal`: needs the user (sudo or
/// an interactive login); run the command in a terminal. `SignIn`: Providers.
#[derive(Clone, Debug, PartialEq)]
pub enum Fix {
    None,
    Auto,
    Terminal(String),
    SignIn,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub id: CheckId,
    /// These two are the keys of the row's texts, not the texts: the screen
    /// draws them with `language::text`.
    pub title: &'static str,
    pub summary: &'static str,
    pub need: Need,
    pub status: Status,
    pub fix: Fix,
}

/// Progress and tool output, one line at a time.
type Log<'a> = dyn Fn(String) + Send + Sync + 'a;

/// The app's own words in a check's result and in an install's log: both are
/// built on the background executor, where there is no `&App` to read the
/// interface language from, so the screen resolves them before handing the
/// job over. Package names and versions, command syntax, paths and the
/// checked tools' own output are not here: they are not the app's to say.
pub struct Words {
    // The managed install, and the two checks that are only a hand-off.
    managed_node: String,
    managed_go: String,
    go_windows_only: String,
    sign_in: String,
    install_no_second_copy: String,
    install_cant_replace: String,
    install_cant_move: String,
    // Wording shared by several results.
    not_installed: String,
    installed: String,
    installed_in: String,
    no_run: String,
    didnt_answer: String,
    found_but: String,
    found_but_no_npm: String,
    needs: String,
    or_newer: String,
    for_desktop: String,
    has_no: String,
    no_data_dir: String,
    // Failures.
    error_create: String,
    error_reach: String,
    error_read: String,
    error_install: String,
    error_unpack: String,
    /// What the archive itself refuses, in `app_update`'s words: these
    /// downloads are unpacked by its code.
    extraction: Extraction,
    error_start: String,
    error_didnt_finish: String,
    error_failed_exit: String,
    error_was_stopped: String,
    error_close_and_retry: String,
    error_rate_limit: String,
    error_answered_http: String,
    error_http_for: String,
    error_checksum: String,
    error_pinned_checksum: String,
    error_no_checksum_prefix: String,
    error_no_checksum_suffix: String,
    error_layout: String,
    // Downloads and archives.
    download_downloading: String,
    download_verified: String,
    download_no_checksums: String,
    download_create_file: String,
    download_restart: String,
    download_write: String,
    download_of: String,
    download_into: String,
    download_dropped_at: String,
    download_resuming: String,
    download_closed_early: String,
    download_interrupted: String,
    // Node.js.
    node_missing: String,
    node_unexpected_version: String,
    node_npm_no_answer: String,
    node_checking: String,
    node_installed_but: String,
    node_looking_up: String,
    node_index_unreadable: String,
    node_no_release: String,
    node_no_build: String,
    node_already_installed: String,
    node_cant_replace: String,
    node_cant_move: String,
    // Go and Git.
    go_missing: String,
    go_installed_but: String,
    git_missing: String,
    git_needs_password: String,
    git_package_manager: String,
    git_installed_but: String,
    winget_missing: String,
    winget_installing_prefix: String,
    winget_installing_suffix: String,
    // Engram.
    engram_bad_bin_prefix: String,
    engram_bad_bin_suffix: String,
    engram_brew_installing: String,
    engram_downloading_release: String,
    engram_other_runs: String,
    engram_installed_but_no_run: String,
    engram_looking_up: String,
    engram_github_unreadable: String,
    engram_no_build: String,
    engram_not_installed: String,
    engram_brew_updating: String,
    engram_updated_but_no_run: String,
    // The provider sign-in.
    provider_signed_in: String,
    provider_key_set: String,
    provider_claude_sign_in: String,
    provider_none: String,
    // Gentle Shell and its setup.
    shell_missing: String,
    shell_no_pi: String,
    shell_no_version: String,
    shell_source_checkout: String,
    shell_no_npm: String,
    shell_needs_go_prefix: String,
    shell_needs_go_suffix: String,
    shell_admin_prefix: String,
    shell_admin_suffix: String,
    shell_npm_installing: String,
    shell_installed_off_path: String,
    shell_at: String,
    shell_upgrading_prefix: String,
    shell_upgrading_suffix: String,
    shell_now_running: String,
    shell_upgrade_failed: String,
    setup_needs_shell: String,
    setup_linked: String,
    setup_isnt_set_up: String,
    setup_set_up_at: String,
    setup_companion: String,
    setup_not_yet: String,
    setup_stale_pin: String,
    setup_stale_gentle_pi: String,
    setup_now_pins: String,
    setup_is_installed: String,
    setup_older_version: String,
    setup_running: String,
    setup_not_recorded: String,
    // The same checks in a backend agents run in.
    remote_no_arch_prefix: String,
    remote_no_arch_suffix: String,
    remote_no_folder: String,
    remote_copying: String,
    remote_to: String,
    remote_in: String,
    remote_engram_no_run_prefix: String,
    remote_engram_no_run_suffix: String,
    remote_engram_says: String,
    remote_windows_shell: String,
    remote_shell_missing: String,
    remote_provider_none: String,
    remote_git_missing: String,
    remote_engram_missing: String,
    remote_go_not_needed: String,
    remote_node_missing: String,
    remote_set_up: String,
    // The installs of the features that call the engine: the music player,
    // the device packages, Maestro and Tower.
    installing: String,
    error_delete: String,
    error_write_into: String,
    devices_no_node: String,
    devices_no_npm: String,
    devices_this_one_is: String,
    devices_npm_finished: String,
    devices_not_in_place: String,
    music_installing_python: String,
    music_and_stream: String,
    music_slow_suffix: String,
    music_samples_need_fluidsynth: String,
    music_no_player_remote: String,
    music_no_player_local: String,
    music_done: String,
    music_unsupported: String,
    music_install_first: String,
    music_downloading_soundfont: String,
    music_samples_in_place: String,
    music_stopping: String,
    music_deleting: String,
    maestro_disconnecting: String,
    maestro_install_shell_first: String,
    maestro_shell_didnt_start: String,
    maestro_no_server: String,
    maestro_deleting_the: String,
    maestro_using_java: String,
    maestro_java_no_run: String,
    maestro_using_cli: String,
    maestro_cli_not_found: String,
    maestro_developer_dir: String,
    maestro_connecting: String,
    maestro_done: String,
    maestro_added_not_in_home: String,
    maestro_added_not_in_prefix: String,
    maestro_copying_the: String,
    maestro_deleting_both: String,
    maestro_cant_delete_both: String,
    maestro_looking_up: String,
    maestro_unreadable: String,
    maestro_no_checksums: String,
    maestro_downloading: String,
    maestro_size_suffix: String,
    tower_no_package: String,
    tower_no_package_in: String,
    tower_already_there: String,
    tower_no_version: String,
    tower_no_version_in: String,
    tower_downloading_source: String,
    tower_from_github: String,
    tower_building: String,
    tower_ready: String,
    tower_build_job: String,
    tower_cant_unpack_source: String,
    tower_source_of_shell: String,
    tower_has_no_web_tower: String,
    tower_dependencies: String,
    tower_no_index: String,
    tower_no_npx: String,
    tower_unpinned_prefix: String,
    tower_unpinned_suffix: String,
    // What fetch installs for them: the diagram renderer, Java, Maestro's
    // release and uv.
    merman_downloading: String,
    merman_no_build: String,
    merman_installed: String,
    java_looking_up_prefix: String,
    java_looking_up_suffix: String,
    java_no_build: String,
    java_unreadable: String,
    java_installed: String,
    java_runtime: String,
    uv_no_build: String,
    uv_no_target: String,
    uv_no_executable: String,
    /// Read where `chmod` exists: the message only has a caller on Unix.
    #[cfg_attr(not(unix), allow(dead_code))]
    uv_cant_chmod: String,
}

impl Words {
    /// The words for the screen in hand.
    pub fn read(cx: &App) -> Self {
        Self::of(|key| language::text(cx, key))
    }

    /// The English words, for the Engram update's latest-release lookup
    /// (asked from the background executor, with no `&App` to read the
    /// language from) and for the tests.
    fn english() -> Self {
        let catalog = gentle_core::locale::Catalog::builtin();
        Self::of(|key| catalog.text(gentle_core::locale::DEFAULT, key).to_string())
    }

    /// One field per text, each read by its key.
    fn of(text: impl Fn(&'static str) -> String) -> Self {
        Self {
            managed_node: text("setup.managed.node"),
            managed_go: text("setup.managed.go"),
            go_windows_only: text("setup.install.go_windows_only"),
            sign_in: text("setup.install.sign_in"),
            install_no_second_copy: text("setup.install.no_second_copy"),
            install_cant_replace: text("setup.install.cant_replace"),
            install_cant_move: text("setup.install.cant_move"),
            not_installed: text("setup.not_installed"),
            installed: text("setup.installed"),
            installed_in: text("setup.installed_in"),
            no_run: text("setup.no_run"),
            didnt_answer: text("setup.didnt_answer"),
            found_but: text("setup.found_but"),
            found_but_no_npm: text("setup.found_but_no_npm"),
            needs: text("setup.needs"),
            or_newer: text("setup.or_newer"),
            for_desktop: text("setup.for_desktop"),
            has_no: text("setup.has_no"),
            no_data_dir: text("setup.no_data_dir"),
            error_create: text("setup.error.create"),
            error_reach: text("setup.error.reach"),
            error_read: text("setup.error.read"),
            error_install: text("setup.error.install"),
            error_unpack: text("setup.error.unpack"),
            extraction: Extraction::of(&text),
            error_start: text("setup.error.start"),
            error_didnt_finish: text("setup.error.didnt_finish"),
            error_failed_exit: text("setup.error.failed_exit"),
            error_was_stopped: text("setup.error.was_stopped"),
            error_close_and_retry: text("setup.error.close_and_retry"),
            error_rate_limit: text("setup.error.rate_limit"),
            error_answered_http: text("setup.error.answered_http"),
            error_http_for: text("setup.error.http_for"),
            error_checksum: text("setup.error.checksum"),
            error_pinned_checksum: text("setup.error.pinned_checksum"),
            error_no_checksum_prefix: text("setup.error.no_checksum_prefix"),
            error_no_checksum_suffix: text("setup.error.no_checksum_suffix"),
            error_layout: text("setup.error.layout"),
            download_downloading: text("setup.download.downloading"),
            download_verified: text("setup.download.verified"),
            download_no_checksums: text("setup.download.no_checksums"),
            download_create_file: text("setup.download.create_file"),
            download_restart: text("setup.download.restart"),
            download_write: text("setup.download.write"),
            download_of: text("setup.download.of"),
            download_into: text("setup.download.into"),
            download_dropped_at: text("setup.download.dropped_at"),
            download_resuming: text("setup.download.resuming"),
            download_closed_early: text("setup.download.closed_early"),
            download_interrupted: text("setup.download.interrupted"),
            node_missing: text("setup.node.missing"),
            node_unexpected_version: text("setup.node.unexpected_version"),
            node_npm_no_answer: text("setup.node.npm_no_answer"),
            node_checking: text("setup.node.checking"),
            node_installed_but: text("setup.node.installed_but"),
            node_looking_up: text("setup.node.looking_up"),
            node_index_unreadable: text("setup.node.index_unreadable"),
            node_no_release: text("setup.node.no_release"),
            node_no_build: text("setup.node.no_build"),
            node_already_installed: text("setup.node.already_installed"),
            node_cant_replace: text("setup.node.cant_replace"),
            node_cant_move: text("setup.node.cant_move"),
            go_missing: text("setup.go.missing"),
            go_installed_but: text("setup.go.installed_but"),
            git_missing: text("setup.git.missing"),
            git_needs_password: text("setup.git.needs_password"),
            git_package_manager: text("setup.git.package_manager"),
            git_installed_but: text("setup.git.installed_but"),
            winget_missing: text("setup.winget.missing"),
            winget_installing_prefix: text("setup.winget.installing_prefix"),
            winget_installing_suffix: text("setup.winget.installing_suffix"),
            engram_bad_bin_prefix: text("setup.engram.bad_bin_prefix"),
            engram_bad_bin_suffix: text("setup.engram.bad_bin_suffix"),
            engram_brew_installing: text("setup.engram.brew_installing"),
            engram_downloading_release: text("setup.engram.downloading_release"),
            engram_other_runs: text("setup.engram.other_runs"),
            engram_installed_but_no_run: text("setup.engram.installed_but_no_run"),
            engram_looking_up: text("setup.engram.looking_up"),
            engram_github_unreadable: text("setup.engram.github_unreadable"),
            engram_no_build: text("setup.engram.no_build"),
            engram_not_installed: text("setup.engram.not_installed"),
            engram_brew_updating: text("setup.engram.brew_updating"),
            engram_updated_but_no_run: text("setup.engram.updated_but_no_run"),
            provider_signed_in: text("setup.provider.signed_in"),
            provider_key_set: text("setup.provider.key_set"),
            provider_claude_sign_in: text("setup.provider.claude_sign_in"),
            provider_none: text("setup.provider.none"),
            shell_missing: text("setup.shell.missing"),
            shell_no_pi: text("setup.shell.no_pi"),
            shell_no_version: text("setup.shell.no_version"),
            shell_source_checkout: text("setup.shell.source_checkout"),
            shell_no_npm: text("setup.shell.no_npm"),
            shell_needs_go_prefix: text("setup.shell.needs_go_prefix"),
            shell_needs_go_suffix: text("setup.shell.needs_go_suffix"),
            shell_admin_prefix: text("setup.shell.admin_prefix"),
            shell_admin_suffix: text("setup.shell.admin_suffix"),
            shell_npm_installing: text("setup.shell.npm_installing"),
            shell_installed_off_path: text("setup.shell.installed_off_path"),
            shell_at: text("setup.shell.at"),
            shell_upgrading_prefix: text("setup.shell.upgrading_prefix"),
            shell_upgrading_suffix: text("setup.shell.upgrading_suffix"),
            shell_now_running: text("setup.shell.now_running"),
            shell_upgrade_failed: text("setup.shell.upgrade_failed"),
            setup_needs_shell: text("setup.setup.needs_shell"),
            setup_linked: text("setup.setup.linked"),
            setup_isnt_set_up: text("setup.setup.isnt_set_up"),
            setup_set_up_at: text("setup.setup.set_up_at"),
            setup_companion: text("setup.setup.companion"),
            setup_not_yet: text("setup.setup.not_yet"),
            setup_stale_pin: text("setup.setup.stale_pin"),
            setup_stale_gentle_pi: text("setup.setup.stale_gentle_pi"),
            setup_now_pins: text("setup.setup.now_pins"),
            setup_is_installed: text("setup.setup.is_installed"),
            setup_older_version: text("setup.setup.older_version"),
            setup_running: text("setup.setup.running"),
            setup_not_recorded: text("setup.setup.not_recorded"),
            remote_no_arch_prefix: text("setup.remote.no_arch_prefix"),
            remote_no_arch_suffix: text("setup.remote.no_arch_suffix"),
            remote_no_folder: text("setup.remote.no_folder"),
            remote_copying: text("setup.remote.copying"),
            remote_to: text("setup.remote.to"),
            remote_in: text("setup.remote.in"),
            remote_engram_no_run_prefix: text("setup.remote.engram_no_run_prefix"),
            remote_engram_no_run_suffix: text("setup.remote.engram_no_run_suffix"),
            remote_engram_says: text("setup.remote.engram_says"),
            remote_windows_shell: text("setup.remote.windows_shell"),
            remote_shell_missing: text("setup.remote.shell_missing"),
            remote_provider_none: text("setup.remote.provider_none"),
            remote_git_missing: text("setup.remote.git_missing"),
            remote_engram_missing: text("setup.remote.engram_missing"),
            remote_go_not_needed: text("setup.remote.go_not_needed"),
            remote_node_missing: text("setup.remote.node_missing"),
            remote_set_up: text("setup.remote.set_up"),
            installing: text("setup.installing"),
            error_delete: text("setup.error.delete"),
            error_write_into: text("setup.error.write_into"),
            devices_no_node: text("setup.devices.no_node"),
            devices_no_npm: text("setup.devices.no_npm"),
            devices_this_one_is: text("setup.devices.this_one_is"),
            devices_npm_finished: text("setup.devices.npm_finished"),
            devices_not_in_place: text("setup.devices.not_in_place"),
            music_installing_python: text("setup.music.installing_python"),
            music_and_stream: text("setup.music.and_stream"),
            music_slow_suffix: text("setup.music.slow_suffix"),
            music_samples_need_fluidsynth: text("setup.music.samples_need_fluidsynth"),
            music_no_player_remote: text("setup.music.no_player_remote"),
            music_no_player_local: text("setup.music.no_player_local"),
            music_done: text("setup.music.done"),
            music_unsupported: text("setup.music.unsupported"),
            music_install_first: text("setup.music.install_first"),
            music_downloading_soundfont: text("setup.music.downloading_soundfont"),
            music_samples_in_place: text("setup.music.samples_in_place"),
            music_stopping: text("setup.music.stopping"),
            music_deleting: text("setup.music.deleting"),
            maestro_disconnecting: text("setup.maestro.disconnecting"),
            maestro_install_shell_first: text("setup.maestro.install_shell_first"),
            maestro_shell_didnt_start: text("setup.maestro.shell_didnt_start"),
            maestro_no_server: text("setup.maestro.no_server"),
            maestro_deleting_the: text("setup.maestro.deleting_the"),
            maestro_using_java: text("setup.maestro.using_java"),
            maestro_java_no_run: text("setup.maestro.java_no_run"),
            maestro_using_cli: text("setup.maestro.using_cli"),
            maestro_cli_not_found: text("setup.maestro.cli_not_found"),
            maestro_developer_dir: text("setup.maestro.developer_dir"),
            maestro_connecting: text("setup.maestro.connecting"),
            maestro_done: text("setup.maestro.done"),
            maestro_added_not_in_home: text("setup.maestro.added_not_in_home"),
            maestro_added_not_in_prefix: text("setup.maestro.added_not_in_prefix"),
            maestro_copying_the: text("setup.maestro.copying_the"),
            maestro_deleting_both: text("setup.maestro.deleting_both"),
            maestro_cant_delete_both: text("setup.maestro.cant_delete_both"),
            maestro_looking_up: text("setup.maestro.looking_up"),
            maestro_unreadable: text("setup.maestro.unreadable"),
            maestro_no_checksums: text("setup.maestro.no_checksums"),
            maestro_downloading: text("setup.maestro.downloading"),
            maestro_size_suffix: text("setup.maestro.size_suffix"),
            tower_no_package: text("setup.tower.no_package"),
            tower_no_package_in: text("setup.tower.no_package_in"),
            tower_already_there: text("setup.tower.already_there"),
            tower_no_version: text("setup.tower.no_version"),
            tower_no_version_in: text("setup.tower.no_version_in"),
            tower_downloading_source: text("setup.tower.downloading_source"),
            tower_from_github: text("setup.tower.from_github"),
            tower_building: text("setup.tower.building"),
            tower_ready: text("setup.tower.ready"),
            tower_build_job: text("setup.tower.build_job"),
            tower_cant_unpack_source: text("setup.tower.cant_unpack_source"),
            tower_source_of_shell: text("setup.tower.source_of_shell"),
            tower_has_no_web_tower: text("setup.tower.has_no_web_tower"),
            tower_dependencies: text("setup.tower.dependencies"),
            tower_no_index: text("setup.tower.no_index"),
            tower_no_npx: text("setup.tower.no_npx"),
            tower_unpinned_prefix: text("setup.tower.unpinned_prefix"),
            tower_unpinned_suffix: text("setup.tower.unpinned_suffix"),
            merman_downloading: text("setup.merman.downloading"),
            merman_no_build: text("setup.merman.no_build"),
            merman_installed: text("setup.merman.installed"),
            java_looking_up_prefix: text("setup.java.looking_up_prefix"),
            java_looking_up_suffix: text("setup.java.looking_up_suffix"),
            java_no_build: text("setup.java.no_build"),
            java_unreadable: text("setup.java.unreadable"),
            java_installed: text("setup.java.installed"),
            java_runtime: text("setup.java.runtime"),
            uv_no_build: text("setup.uv.no_build"),
            uv_no_target: text("setup.uv.no_target"),
            uv_no_executable: text("setup.uv.no_executable"),
            uv_cant_chmod: text("setup.uv.cant_chmod"),
        }
    }

    /// The words for the sentences `gentle_core` builds itself
    /// (`failed_version`, `install_action`): those name a key instead of a
    /// field, so the check result and this screen can't word them apart.
    fn text(&self, key: &'static str) -> String {
        match key {
            "setup.shell.no_version" => self.shell_no_version.clone(),
            "setup.shell.source_checkout" => self.shell_source_checkout.clone(),
            "setup.install.no_second_copy" => self.install_no_second_copy.clone(),
            other => unreachable!("`{other}` is not a word the setup results build"),
        }
    }
}

/// gentle-pi `engines.node`.
const MIN_NODE: Version = (22, 19, 0);
/// gentle-pi's Windows postinstall builds Gentle AI with this Go.
const MIN_GO: Version = (1, 25, 10);
/// The launcher refuses an older Pi.
const MIN_PI: Version = (1, 2, 0);
/// The first gentle-pi with Gentle Desktop (the `gentle:desktop` command,
/// gentle-shell#3240): an older Shell chats, but every tab warns and the
/// app's Desktop features (Profiles over RPC, helpers, usage) stay off.
const MIN_GENTLE_SHELL: Version = (4, 8, 0);
/// gentle-engram accepts a stable Engram core from 3.0.0; with an older
/// server it can't verify the server's identity and memory stays offline.
const MIN_ENGRAM: Version = (3, 0, 0);

// ── Toolchain folders and PATH ─────────────────────────────────────────────

fn user_home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(std::env::temp_dir)
}

/// `<app data dir>/toolchain` (`shared::data_dir`).
fn toolchain_dir() -> Option<PathBuf> {
    crate::shared::data_dir::app().map(|dir| dir.join("toolchain"))
}

/// Where an npm prefix (or a Node install) keeps its executables.
fn prefix_bin(prefix: &Path, windows: bool) -> PathBuf {
    if windows {
        prefix.to_path_buf()
    } else {
        prefix.join("bin")
    }
}

/// The app-owned toolchain folders that exist: managed Node, the user npm
/// prefix, loose binaries (Engram), the Maestro CLI and its Java, the
/// music player, and the Android SDK's emulator and adb when installed.
fn managed_dirs() -> Vec<PathBuf> {
    let Some(toolchain) = toolchain_dir() else {
        return Vec::new();
    };
    let windows = cfg!(windows);
    [
        prefix_bin(&toolchain.join("node"), windows),
        prefix_bin(&toolchain.join("npm-global"), windows),
        toolchain.join("bin"),
        maestro::toolchain_bin(&toolchain),
        maestro::toolchain_java_bin(&toolchain),
        // gentle-stream, so `/gentle:music` in a terminal tab finds it too.
        toolchain.join("music").join("bin"),
    ]
    .into_iter()
    // The Android SDK's tools, so agents can start emulators and use adb.
    .chain(crate::features::devices::android_tool_dirs())
    // agent-device, once "Agents can use devices" installed it.
    .chain(devices::agent_bin_dir())
    .filter(|dir| dir.is_dir())
    .collect()
}

/// Put the app's toolchain folders first on pi-rpc's search PATH (and, on
/// Windows, the install folders of tools winget added since this app
/// started, when they aren't found otherwise). Cheap: called at startup and
/// before every check run.
pub fn apply_toolchain_path() {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut dirs = managed_dirs();
    #[cfg(windows)]
    {
        // The managed folders first, so fallbacks only fill real gaps.
        pi_rpc::set_extra_path(dirs.clone());
        for (program, dir) in extras::windows_fallback_dirs() {
            if dir.is_dir() && !dirs.contains(&dir) && pi_rpc::find_program(program).is_none() {
                dirs.push(dir);
            }
        }
    }
    pi_rpc::set_extra_path(dirs);
}

/// After an install: new folders on the PATH, and pi-rpc's cached login
/// PATH and `--version` answers dropped.
fn refresh_paths() {
    pi_rpc::forget_cached();
    extras::forget_engram_version();
    apply_toolchain_path();
}

// ── Checks ─────────────────────────────────────────────────────────────────

/// The key of a check's title and of its summary, and what it takes to pass
/// it (see `language::text`).
fn meta(id: CheckId) -> (&'static str, &'static str, Need) {
    match id {
        CheckId::Node => (
            "setup.check.node.title",
            "setup.check.node.summary",
            Need::Required,
        ),
        CheckId::Go => (
            "setup.check.go.title",
            "setup.check.go.summary",
            Need::Required,
        ),
        CheckId::GentleShell => (
            "setup.check.gentle_shell.title",
            "setup.check.gentle_shell.summary",
            Need::Required,
        ),
        CheckId::Setup => (
            "setup.check.setup.title",
            "setup.check.setup.summary",
            Need::Required,
        ),
        CheckId::Provider => (
            "setup.check.provider.title",
            "setup.check.provider.summary",
            Need::Required,
        ),
        CheckId::Git => (
            "setup.check.git.title",
            "setup.check.git.summary",
            Need::Recommended,
        ),
        CheckId::Engram => (
            "setup.check.engram.title",
            "setup.check.engram.summary",
            Need::Recommended,
        ),
    }
}

/// The checks shown on `os` (`std::env::consts::OS`), in display order.
fn check_order(os: &str) -> Vec<CheckId> {
    use CheckId::*;
    let mut ids = vec![Node];
    if os == "windows" {
        ids.push(Go);
    }
    ids.extend([GentleShell, Setup, Provider, Git, Engram]);
    ids
}

/// Blocking: probes every dependency relevant to this OS.
pub fn run_checks(words: &Words) -> Vec<Check> {
    apply_toolchain_path();
    let choice = crate::features::backend::saved();
    if choice != gentle_core::backend::Backend::Local {
        return remote::run_checks(&choice, words);
    }
    let launcher = gentle::launcher();
    let managed = launcher
        .as_ref()
        .is_ok_and(|launcher| launcher.spec.managed_by_gentle_ai());
    let agent = pi_rpc::resolve_homes().agent;
    let claude = pi_rpc::find_program("claude");
    let signed_in = claude.as_deref().and_then(gentle::claude_signed_in);
    check_order(std::env::consts::OS)
        .into_iter()
        .map(|id| {
            let (status, fix) = match id {
                CheckId::Node => extras::check_node(DEADLINE, words),
                CheckId::Go => extras::check_go(words),
                CheckId::GentleShell => gentle::check_gentle_shell(&launcher, words),
                CheckId::Setup => gentle::check_setup(&launcher, words),
                CheckId::Provider => extras::check_provider(&agent, signed_in, words),
                CheckId::Git => extras::check_git(words),
                CheckId::Engram => extras::check_engram(words),
            };
            let (status, fix) = if managed {
                for_managed_install(id, status, fix, words)
            } else {
                (status, fix)
            };
            let (title, summary, need) = meta(id);
            Check {
                id,
                title,
                summary,
                need,
                status,
                fix,
            }
        })
        .collect()
}

/// gentle-ai's managed install brings its own Node.js and Gentle AI, and
/// gentle-ai is what repairs and updates it (its TUI, in a terminal), never
/// the launcher's `upgrade` or `setup`: they would change files it verifies.
fn for_managed_install(id: CheckId, status: Status, fix: Fix, words: &Words) -> (Status, Fix) {
    let ok = matches!(status, Status::Ok(_));
    match id {
        CheckId::Node if !ok => (Status::Ok(words.managed_node.clone()), Fix::None),
        CheckId::Go if !ok => (Status::Ok(words.managed_go.clone()), Fix::None),
        CheckId::GentleShell | CheckId::Setup if fix == Fix::Auto => {
            (status, Fix::Terminal("gentle-ai".into()))
        }
        _ => (status, fix),
    }
}

/// Blocking: run `gentle-shell <args>` (e.g. `install <source>`) for the
/// folder `cwd`, with the launcher's home options; its output either way.
pub fn run_gentle_shell(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let spec = crate::features::backend::shell_spec(cwd).map_err(|e| format!("{e:#}"))?;
    let out = spec
        .launcher_command(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() {
        Ok(text)
    } else {
        Err(text)
    }
}

/// The agent dir `gentle-shell --version` names where agents run (as that
/// backend writes it). Blocking.
pub fn launcher_home() -> Option<String> {
    let version = gentle::launcher().ok()?.version?;
    Some(version.home_dir?.to_string_lossy().into_owned())
}

/// The diagram renderer (merman's CLI) the Markdown preview draws Mermaid
/// with, once installed. Not part of the app: downloaded on demand.
pub fn diagram_renderer() -> Option<PathBuf> {
    fetch::merman_bin()
}

/// Blocking: download and install the diagram renderer; its path.
pub fn install_diagram_renderer(
    log: &(dyn Fn(String) + Send + Sync),
    words: &Words,
) -> Result<PathBuf, String> {
    fetch::install_merman(log, words)
}

/// The Engram the app runs, as `X.Y.Z`, when it reports one.
/// Cached per backend; [`forget_engram_version`] asks again.
pub fn engram_version() -> Option<String> {
    extras::engram_version()
}

/// Ask Engram's version again next time (Configuration opened or refreshed).
pub fn forget_engram_version() {
    extras::forget_engram_version();
}

/// Blocking: the latest Engram release's version, from GitHub.
pub fn engram_latest() -> Result<String, String> {
    fetch::engram_latest()
}

/// Blocking: update Engram the way it was installed (Homebrew, or the
/// release binary in the app's toolchain); the version it runs afterwards.
pub fn upgrade_engram(
    log: &(dyn Fn(String) + Send + Sync),
    words: &Words,
) -> Result<String, String> {
    let result = extras::upgrade_engram(log, words);
    // A backend's upgrade doesn't refresh this computer's paths.
    extras::forget_engram_version();
    result
}

/// Blocking: installs `id` unattended, streaming progress lines to `log`.
pub fn install(
    id: CheckId,
    log: &(dyn Fn(String) + Send + Sync),
    words: &Words,
) -> Result<(), String> {
    let result = match id {
        CheckId::Node => {
            fetch::install_node(log, words).and_then(|()| extras::verify_node(log, words))
        }
        CheckId::Go if cfg!(windows) => extras::install_go(log, words),
        CheckId::Go => Err(words.go_windows_only.clone()),
        CheckId::GentleShell => gentle::install_gentle_shell(log, words),
        CheckId::Setup => gentle::run_setup(log, words),
        CheckId::Provider => Err(words.sign_in.clone()),
        CheckId::Git => extras::install_git(log, words),
        CheckId::Engram => extras::install_engram(log, words),
    };
    refresh_paths();
    crate::features::settings::forget_claude_auth();
    result
}

// ── Completion marker ──────────────────────────────────────────────────────

/// Onboarding was never completed on this machine.
pub fn first_run() -> bool {
    let Some(path) = crate::shared::themes::store_path() else {
        return true;
    };
    let done = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .is_some_and(|settings| settings["onboarding"]["done"] == true);
    !done
}

/// Persist completion in the app's `settings.json` (`onboarding` key).
pub fn mark_done() {
    let Some(path) = crate::shared::themes::store_path() else {
        return;
    };
    let value = json!({ "done": true, "version": env!("CARGO_PKG_VERSION") });
    if let Err(err) = crate::shared::themes::write_key(&path, "onboarding", value) {
        eprintln!("gentle-shell-gpui: could not save onboarding state: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CheckId::*;

    #[test]
    fn checks_per_os_in_display_order() {
        let unix = vec![Node, GentleShell, Setup, Provider, Git, Engram];
        assert_eq!(check_order("macos"), unix);
        assert_eq!(check_order("linux"), unix);
        let windows = check_order("windows");
        assert_eq!(&windows[..3], &[Node, Go, GentleShell]);
        assert_eq!(windows.len(), unix.len() + 1);
    }

    #[test]
    fn needs_per_check() {
        assert_eq!(meta(Node).2, Need::Required);
        assert_eq!(meta(Provider).2, Need::Required);
        assert_eq!(meta(Git).2, Need::Recommended);
        assert_eq!(meta(Engram).2, Need::Recommended);
    }

    #[test]
    fn npm_prefix_bin_per_os() {
        let prefix = Path::new("/data/toolchain/npm-global");
        assert_eq!(prefix_bin(prefix, false), prefix.join("bin"));
        assert_eq!(prefix_bin(prefix, true), prefix.to_path_buf());
    }

    /// A Windows machine with only gentle-ai's managed install: no Node or
    /// Go of its own, and gentle-ai, not the launcher, repairs the Shell.
    #[test]
    fn managed_install_needs_no_runtime_and_is_fixed_by_gentle_ai() {
        let words = Words::english();
        let missing = || Status::Missing("not here".into());
        for id in [Node, Go] {
            let (status, fix) = for_managed_install(id, missing(), Fix::Auto, &words);
            assert!(matches!(status, Status::Ok(_)), "{id:?}");
            assert_eq!(fix, Fix::None);
        }
        // A system Node still reports its own version.
        let found = Status::Ok("Node 24.1.0 · npm 11.0.0".into());
        assert_eq!(
            for_managed_install(Node, found.clone(), Fix::None, &words),
            (found, Fix::None)
        );
        for id in [GentleShell, Setup] {
            assert_eq!(
                for_managed_install(id, missing(), Fix::Auto, &words),
                (missing(), Fix::Terminal("gentle-ai".into()))
            );
        }
        assert_eq!(
            for_managed_install(Git, missing(), Fix::Auto, &words),
            (missing(), Fix::Auto)
        );
    }
}
