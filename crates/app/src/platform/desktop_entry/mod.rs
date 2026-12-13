//! Install the per-user Linux launcher without replacing unrelated files.
use std::{fs, io, path::Path};

mod transaction;
use transaction::Update;

const ENTRY: &str = "applications/gentle-shell-gpui.desktop";
const ICON: &str = "icons/hicolor/512x512/apps/gentle-shell-gpui.png";
const TEMPLATE: &str = include_str!("../../../../../packaging/linux/gentle-shell-gpui.desktop");
const ICON_BYTES: &[u8] = include_bytes!("../../../../../packaging/icons/icon-512.png");
// Keep the original bundle frozen, just like launcher-v1.desktop. Ownership
// requires an exact match to a marked release, not merely a PNG with the marker.
const ICON_V1: &[u8] = include_bytes!("icon-v1.png");
const MARKER: &str = "# Gentle Shell launcher: ";

fn launcher(template: &str, exe: &Path) -> io::Result<String> {
    let path = exe
        .to_str()
        .filter(|p| exe.is_absolute() && !p.contains(['\n', '\r']));
    let path =
        path.ok_or_else(|| io::Error::other("Unsupported executable path for a desktop entry"))?;
    Ok(render_launcher(template, path, true))
}

fn render_launcher(template: &str, path: &str, wrap: bool) -> String {
    // GIO checks the executable token before expanding %% escapes. Put a literal
    // program first and let GIO expand the app path as an argument instead.
    let prefix = if wrap && path.contains(['%', '=']) {
        if path.contains('=') {
            // env would interpret even an absolute path containing '=' as an assignment.
            "/usr/bin/nice -n 0 -- "
        } else {
            "/usr/bin/env -- "
        }
    } else {
        ""
    };
    // Quote one Exec argument, then escape backslashes for the desktop-file string layer.
    let mut quoted = String::new();
    for c in path.chars() {
        if matches!(c, '"' | '\\' | '$' | '\x60') {
            quoted.push('\\');
        } else if c == '%' {
            quoted.push('%');
        }
        quoted.push(c);
    }
    format!("{MARKER}{path}\n")
        + &template.replace(
            "Exec=gentle-shell-gpui %f",
            &format!("Exec={prefix}\"{}\" %f", quoted.replace('\\', "\\\\")),
        )
}

fn marked_icon(bundle: &[u8]) -> Vec<u8> {
    // Insert a PNG tEXt ownership marker (length, type/data, CRC) before the final IEND.
    // The plain packaged image, even when identical in appearance, is not ours to remove.
    const CHUNK: &[u8] =
        b"\0\0\x001tEXtSoftware\0Gentle Shell GPUI per-user launcher icon\xd3\x81\x7b\x30";
    let (image, end) = bundle.split_at(bundle.len() - 12);
    [image, CHUNK, end].concat()
}

fn conflict(path: &Path) -> io::Error {
    io::Error::other(format!("Not changing an existing file: {}", path.display()))
}

fn existing(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => fs::read(path).map(Some),
        Ok(_) => Err(conflict(path)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // A dangling parent symlink is not an absent destination. Check the first
            // existing ancestor before making changes to either file.
            for parent in path.ancestors().skip(1) {
                match fs::symlink_metadata(parent) {
                    Ok(_) if fs::metadata(parent)?.is_dir() => break,
                    Ok(_) => return Err(conflict(parent)),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(e),
                }
            }
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

enum Change {
    Applied,
    /// Everything was already in the requested state; nothing was written.
    Unchanged,
    PreservedUnmarked,
}

fn change(data: &Path, exe: Option<&Path>, install: bool) -> io::Result<Change> {
    change_with_assets(data, exe, install, TEMPLATE, ICON_BYTES)
}

fn change_with_assets(
    data: &Path,
    exe: Option<&Path>,
    install: bool,
    template: &str,
    bundle: &[u8],
) -> io::Result<Change> {
    let generated = if install {
        Some(launcher(
            template,
            exe.ok_or_else(|| io::Error::other("Missing executable path"))?,
        )?)
    } else {
        None
    };
    let entry_path = data.join(ENTRY);
    let icon_path = data.join(ICON);
    let icon = marked_icon(bundle);
    let previous_entry = existing(&entry_path)?;
    let previous_icon = existing(&icon_path)?;

    let mut outcome = Change::Applied;
    if let Some(previous) = previous_entry
        .as_deref()
        .filter(|p| !managed_entry(template, p))
    {
        // Match the historical unmarked output for this executable only. It
        // may belong to the user: leave it unchanged on both install and remove.
        let matches_unmarked = exe
            .filter(|p| p.is_absolute())
            .and_then(Path::to_str)
            .filter(|p| !p.contains(['%', '\n', '\r']))
            .map(|p| render_launcher(template, p, false))
            .is_some_and(|entry| entry.split_once('\n').unwrap().1.as_bytes() == previous);
        if !matches_unmarked {
            return Err(conflict(&entry_path));
        }
        outcome = Change::PreservedUnmarked;
    }
    let previous_icon = previous_icon.as_deref();
    let owned_icon = match previous_icon {
        None => false,
        Some(bytes) if bytes == bundle || bytes == ICON_V1 => false,
        Some(bytes) if bytes == icon || bytes == marked_icon(ICON_V1) => true,
        Some(_) => return Err(conflict(&icon_path)),
    };

    let previous_entry = previous_entry.as_deref();
    let owned_destination = matches!(outcome, Change::Applied);
    let mut updates = Vec::new();
    if let Some(generated) = generated.as_deref() {
        if previous_icon.is_none() || (owned_icon && previous_icon != Some(icon.as_slice())) {
            updates.push(Update::prepare(&icon_path, previous_icon, Some(&icon))?);
        }
        if owned_destination && previous_entry != Some(generated.as_bytes()) {
            updates.push(Update::prepare(
                &entry_path,
                previous_entry,
                Some(generated.as_bytes()),
            )?);
        }
    } else {
        if let Some(previous) = previous_entry.filter(|_| owned_destination) {
            updates.push(Update::prepare(&entry_path, Some(previous), None)?);
        }
        if owned_icon {
            updates.push(Update::prepare(&icon_path, previous_icon, None)?);
        }
    }
    if updates.is_empty() && matches!(outcome, Change::Applied) {
        outcome = Change::Unchanged;
    }
    transaction::apply(updates)?;
    Ok(outcome)
}

/// What a finished change tells the user. The UI renders it in the interface
/// language; a failed launcher-cache refresh does not undo the change, so it
/// travels beside the notice and is shown as a warning.
#[cfg(target_os = "linux")]
pub struct Outcome {
    /// Locale key of the notice text.
    pub key: &'static str,
    /// Why refreshing the launcher cache failed, if it did.
    pub refresh_error: Option<String>,
}

#[cfg(target_os = "linux")]
fn finish(change: Change, install: bool, refresh: Result<(), String>) -> Outcome {
    let key = match change {
        Change::PreservedUnmarked => "palette.desktop_entry.unmarked_kept",
        Change::Unchanged if install => "palette.desktop_entry.already_installed",
        Change::Unchanged => "palette.desktop_entry.already_removed",
        Change::Applied if install => "palette.desktop_entry.installed",
        Change::Applied => "palette.desktop_entry.removed",
    };
    Outcome {
        key,
        refresh_error: refresh.err(),
    }
}

fn managed_entry(template: &str, bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|content| content.lines().next())
        .and_then(|line| line.strip_prefix(MARKER))
        .is_some_and(|p| {
            [template, include_str!("launcher-v1.desktop")]
                .into_iter()
                .any(|known| {
                    launcher(known, Path::new(p)).is_ok_and(|entry| {
                        entry.as_bytes() == bytes
                            || render_launcher(known, p, false).as_bytes() == bytes
                    })
                })
        })
}

#[cfg(target_os = "linux")]
fn is_executable(path: &Path) -> bool {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    unsafe extern "C" {
        fn faccessat(dirfd: i32, path: *const std::ffi::c_char, mode: i32, flags: i32) -> i32;
    }
    const AT_FDCWD: i32 = -100;
    const X_OK: i32 = 1;
    const AT_EACCESS: i32 = 0x200;
    fs::metadata(path).is_ok_and(|meta| meta.is_file())
        && CString::new(path.as_os_str().as_bytes()).is_ok_and(|path| {
            // SAFETY: path is a live, NUL-terminated C string.
            unsafe { faccessat(AT_FDCWD, path.as_ptr(), X_OK, AT_EACCESS) == 0 }
        })
}

#[cfg(target_os = "linux")]
fn lock_data(metadata: &fs::Metadata) -> io::Result<std::os::unix::net::UnixListener> {
    use std::{
        os::{
            linux::net::SocketAddrExt,
            unix::{
                fs::MetadataExt,
                net::{SocketAddr, UnixListener},
            },
        },
        thread,
        time::{Duration, Instant},
    };
    // Alias paths and different users of the same directory must contend for the
    // same name. Binding needs no directory read access and leaves no lock file.
    let name = format!(
        "gentle-shell-gpui-launcher:{}:{}",
        metadata.dev(),
        metadata.ino()
    );
    let addr = SocketAddr::from_abstract_name(name.as_bytes())?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match UnixListener::bind_addr(&addr) {
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "Desktop entry changes are busy; try again",
                    ));
                }
                thread::sleep(Duration::from_millis(25));
            }
            result => return result,
        }
    }
}

#[cfg(target_os = "linux")]
pub fn run(install: bool) -> Result<Outcome, String> {
    let data = dirs::data_dir().ok_or("Cannot locate your user data directory")?;
    let exe = std::env::current_exe().ok();
    if install {
        if !exe.as_deref().is_some_and(is_executable) {
            return Err("The running executable is no longer available or executable. Restart Gentle Shell from its current installation and try again.".into());
        }
        fs::create_dir_all(&data).map_err(|e| e.to_string())?;
    }
    let metadata = match fs::metadata(&data) {
        Err(e) if !install && e.kind() == io::ErrorKind::NotFound => {
            return Ok(finish(Change::Unchanged, false, Ok(())));
        }
        result => result.map_err(|e| e.to_string())?,
    };
    if !metadata.is_dir() {
        return Err(format!("Not a directory: {}", data.display()));
    }
    // Hold the binding across inspection, planning, publication and rollback.
    let _data_lock = lock_data(&metadata).map_err(|e| e.to_string())?;
    let change = change(&data, exe.as_deref(), install).map_err(|e| e.to_string())?;
    Ok(finish(
        change,
        install,
        refresh_database(&data.join("applications")),
    ))
}

/// Refresh the launcher cache when `update-desktop-database` is installed.
#[cfg(target_os = "linux")]
fn refresh_database(applications: &Path) -> Result<(), String> {
    // Nothing to index, and the tool fails on a missing directory.
    if !applications.is_dir() {
        return Ok(());
    }
    match std::process::Command::new("update-desktop-database")
        .arg(applications)
        .status()
    {
        Ok(s) if !s.success() => Err(s.to_string()),
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
