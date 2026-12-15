//! The crash log (docs/development.md, Crash log): every panic appends when
//! and where it happened, its message, the thread, the app's version and a
//! backtrace to `<data dir>/crash.log` before the usual hook prints it. A
//! release build on Windows has no console, and a panic where Rust can't
//! unwind (a window procedure, a callback from the system) aborts the app,
//! so this file is the only trace such a crash leaves.

use std::backtrace::Backtrace;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use gentle_core::diagnostics::{Crash, crash_entry};

const FILE: &str = "crash.log";
/// The previous log, replaced each time [`FILE`] would pass [`CAP`].
const OLD: &str = "crash.old.log";
/// About twenty entries with full backtraces.
const CAP: u64 = 512 * 1024;

/// The crash log's file.
pub fn path() -> Option<PathBuf> {
    crate::shared::data_dir::app().map(|dir| dir.join(FILE))
}

/// The previous crash log, once [`FILE`] has filled up.
pub fn old_path() -> Option<PathBuf> {
    crate::shared::data_dir::app().map(|dir| dir.join(OLD))
}

/// Write every panic to the crash log, then hand it to the hook that was
/// there (Rust's own, which prints it). Called first thing at launch;
/// `command`: this process runs one of the agents' commands, not the app.
pub fn install(command: bool) {
    let Some(path) = path() else {
        return;
    };
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let location = info.location().map(ToString::to_string).unwrap_or_default();
        // `{:#}` keeps every frame's address: a release build has no
        // symbols, and an address minus the image base is the offset
        // Windows' event log reports.
        let backtrace = format!("{:#}", Backtrace::force_capture());
        let entry = crash_entry(&Crash {
            unix_ms: super::now_ms(),
            version: env!("CARGO_PKG_VERSION"),
            pid: std::process::id(),
            command,
            thread: thread.name().unwrap_or("unnamed"),
            location: &location,
            message: info
                .payload_as_str()
                .unwrap_or("(a value that is not text)"),
            image_base: image_base(),
            backtrace: &backtrace,
        });
        // A log that can't be written changes nothing: the panic goes on.
        let _ = append(&path, &entry, CAP);
        previous(info);
    }));
}

/// Append `entry` to the log at `path`; when that would take it past `cap`
/// bytes, the log moves to [`OLD`] first (replacing the one there).
fn append(path: &Path, entry: &str, cap: u64) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::metadata(path)
        .is_ok_and(|meta| meta.len() > 0 && meta.len() + entry.len() as u64 > cap)
    {
        std::fs::rename(path, path.with_file_name(OLD))?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(entry.as_bytes())
}

#[cfg(windows)]
fn image_base() -> Option<usize> {
    // SAFETY: no name asks for the running executable's own module, which
    // stays loaded for the life of the process.
    unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(None) }
        .ok()
        .map(|module| module.0 as usize)
}

#[cfg(target_os = "macos")]
fn image_base() -> Option<usize> {
    unsafe extern "C" {
        fn _dyld_get_image_header(image_index: u32) -> *const std::ffi::c_void;
    }
    // SAFETY: image 0 is the running executable, loaded for the life of
    // the process; the call only reads dyld's list.
    let header = unsafe { _dyld_get_image_header(0) };
    (!header.is_null()).then_some(header as usize)
}

/// The start of the executable's first mapping (`/proc/self/maps`).
#[cfg(target_os = "linux")]
fn image_base() -> Option<usize> {
    let exe = std::fs::read_link("/proc/self/exe").ok()?;
    let exe = exe.to_str()?;
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    let line = maps.lines().find(|line| line.contains(exe))?;
    usize::from_str_radix(line.split('-').next()?, 16).ok()
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn image_base() -> Option<usize> {
    None
}

#[cfg(test)]
mod tests {
    use super::{OLD, append};
    use std::fs;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gentle-crash-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn entries_accumulate_and_a_full_log_moves_aside() {
        let dir = temp_dir("cap");
        let path = dir.join("crash.log");
        // The folder doesn't exist yet: the first entry creates it.
        append(&path, "first\n", 16).unwrap();
        append(&path, "second\n", 16).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "first\nsecond\n");
        // A third would pass 16 bytes: the log so far becomes the old one.
        append(&path, "third\n", 16).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "third\n");
        assert_eq!(
            fs::read_to_string(dir.join(OLD)).unwrap(),
            "first\nsecond\n"
        );
        // An entry bigger than the cap still goes in, and the next rotation
        // replaces the old log.
        append(&path, "a very long entry\n", 16).unwrap();
        assert_eq!(fs::read_to_string(dir.join(OLD)).unwrap(), "third\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), "a very long entry\n");
        fs::remove_dir_all(&dir).unwrap();
    }
}
