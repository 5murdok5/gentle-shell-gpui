//! Clipboard paste classification, PNG conversion and sizing, temporary
//! pasted-image files, and crash-leftover sweeping.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui_kit::{ClipboardEntry, ClipboardItem};

use super::images::{DecodedImage, render_image, within_image_cap};
use gentle_core::paths::ShellKind;
/// What a paste of the clipboard carries: its text, or else its images.
#[derive(Debug, PartialEq)]
pub(super) enum ClipboardPaste {
    Text(String),
    Images(Vec<Vec<u8>>),
    Nothing,
}

pub(super) fn clipboard_paste(item: &ClipboardItem) -> ClipboardPaste {
    if let Some(text) = item.text().filter(|text| !text.is_empty()) {
        return ClipboardPaste::Text(text);
    }
    let images: Vec<Vec<u8>> = item
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(image.bytes.clone()),
            _ => None,
        })
        .collect();
    if images.is_empty() {
        ClipboardPaste::Nothing
    } else {
        ClipboardPaste::Images(images)
    }
}

/// Whether an image-only paste goes to the program inside as its own Ctrl+V:
/// on macOS, while a full-screen program runs (the alternate screen) and it
/// didn’t ask to take pastes itself, so the ⌘V pi and Gentle Shell expect
/// reaches them. Text pastes always go through `paste_text`; a program that
/// asked for bracketed paste, and a plain prompt, get the pane’s own image
/// paste.
pub(super) fn paste_sends_ctrl_v(full_screen: bool, bracketed_paste: bool) -> bool {
    cfg!(target_os = "macos") && full_screen && !bracketed_paste
}

/// A pasted image saved for the shell: where, as the native path the write
/// returned, and its picture for the card, converted here since this runs
/// off the UI thread.
pub(super) struct SavedImage {
    pub(super) path: TempPng,
    pub(super) image: DecodedImage,
}

/// What a save of pasted images came to: the PNGs it wrote, and how many
/// images it couldn't save (not an image, over the cap, or the file couldn't
/// be written).
#[derive(Default)]
pub(super) struct SavedImages {
    pub(super) saved: Vec<SavedImage>,
    pub(super) failed: usize,
}

/// The pasted pictures the pane keeps for their cards: of a longer list,
/// the first go (their PNGs stay, for the shell that may still open them);
/// over the pane's image budget, the first go as well.
pub(super) const MAX_PASTED_IMAGES: usize = 20;

/// An image pasted in this pane: the file its picture was saved as, and
/// the picture for the card while the pointer rests on the path.
pub(super) struct PastedImage {
    pub(super) path: String,
    pub(super) image: DecodedImage,
}

const TEMP_IMAGE_PREFIX: &str = "gentle-shell-image-";
const TEMP_IMAGE_SUFFIX: &str = ".png";
const MAX_WRITE_IMAGE_ATTEMPTS: u64 = 64;
const LEGACY_TEMP_IMAGE_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
static NEXT_TEMP_IMAGE_SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Saves each pasted image as a PNG in `dir`, for the shell to open. A PNG
/// is written as it is; anything else is decoded and encoded as PNG. Each
/// PNG is the save's until the pane takes it, so one it never takes (the
/// pane went away meanwhile) goes with the save.
pub(super) fn save_images(images: Vec<Vec<u8>>, dir: &Path) -> SavedImages {
    let pid = std::process::id();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos() as u64);
    let mut result = SavedImages::default();
    for bytes in images {
        let (png, decoded) = match as_png(&bytes) {
            Some(converted) => converted,
            None => {
                result.failed += 1;
                continue;
            }
        };
        let seq = NEXT_TEMP_IMAGE_SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        match write_image(dir, &png, pid, stamp.wrapping_add(seq)) {
            Some(path) => result.saved.push(SavedImage {
                path,
                image: decoded,
            }),
            None => result.failed += 1,
        }
    }
    result
}

/// Reads the image's dimensions from its header without decoding pixels,
/// returning `None` when the header is invalid or exceeds `MAX_IMAGE_SIDE`.
fn image_dimensions_within_cap(bytes: &[u8]) -> Option<(usize, usize)> {
    let (width, height) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    let (width, height) = (width as usize, height as usize);
    within_image_cap(width, height).then_some((width, height))
}

/// `bytes` as the PNG file to save and as the picture for its card; `None`
/// when they aren't an image, or are over the cap.
pub(super) fn as_png(bytes: &[u8]) -> Option<(Vec<u8>, DecodedImage)> {
    as_png_with_decoder(bytes, image::load_from_memory)
}

fn as_png_with_decoder(
    bytes: &[u8],
    decode: impl FnOnce(&[u8]) -> image::ImageResult<image::DynamicImage>,
) -> Option<(Vec<u8>, DecodedImage)> {
    const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    // Reject oversized dimensions from the header before allocating pixel buffers.
    image_dimensions_within_cap(bytes)?;
    let picture = decode(bytes).ok()?;
    let rgba = picture.to_rgba8();
    let (width, height) = (rgba.width() as usize, rgba.height() as usize);
    if !within_image_cap(width, height) {
        return None;
    }
    let pixels = rgba.into_raw();
    let decoded = render_image(width, height, &pixels)?;
    let decoded = DecodedImage {
        image: decoded,
        width,
        height,
    };
    if bytes.starts_with(&PNG_SIGNATURE) {
        return Some((bytes.to_vec(), decoded));
    }
    let mut png = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some((png.into_inner(), decoded))
}

/// Writes `bytes` to a new `gentle-shell-image-<pid>-<serial>.png` in `dir`
/// that only its owner may read, retrying on name collisions; `None` when it
/// can't be written.
fn write_image(dir: &Path, bytes: &[u8], pid: u32, serial: u64) -> Option<TempPng> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    for attempt in 0..MAX_WRITE_IMAGE_ATTEMPTS {
        let candidate = serial.wrapping_add(attempt);
        let path = dir.join(format!(
            "{TEMP_IMAGE_PREFIX}{pid}-{candidate}{TEMP_IMAGE_SUFFIX}"
        ));
        match options.open(&path) {
            Ok(mut file) => {
                if file.write_all(bytes).is_err() {
                    let _ = std::fs::remove_file(&path);
                    return None;
                }
                return Some(TempPng(path));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        }
    }
    None
}

/// Removes leftover `gentle-shell-image-*.png` files left in the temp folder
/// by crashed or force-quit launches, without touching active instances.
pub(super) fn sweep_stale_temp_images() {
    sweep_stale_temp_images_in(
        &std::env::temp_dir(),
        std::process::id(),
        crate::features::screen::process_alive,
        std::time::SystemTime::now(),
    );
}

fn sweep_stale_temp_images_in(
    dir: &Path,
    current_pid: u32,
    is_alive: impl Fn(u32) -> bool,
    now: std::time::SystemTime,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut alive_cache: HashMap<u32, bool> = HashMap::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let Some(stem) = name
            .strip_prefix(TEMP_IMAGE_PREFIX)
            .and_then(|rest| rest.strip_suffix(TEMP_IMAGE_SUFFIX))
        else {
            continue;
        };
        let stale = if let Some((pid_str, serial_str)) = stem.split_once('-') {
            if serial_str.is_empty() || !serial_str.bytes().all(|b| b.is_ascii_digit()) {
                false
            } else if let Ok(pid) = pid_str.parse::<u32>() {
                pid != current_pid && !*alive_cache.entry(pid).or_insert_with(|| is_alive(pid))
            } else {
                false
            }
        } else if !stem.is_empty() && stem.bytes().all(|b| b.is_ascii_digit()) {
            entry
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|modified| now.duration_since(modified).ok())
                .is_some_and(|age| age >= LEGACY_TEMP_IMAGE_MAX_AGE)
        } else {
            false
        };
        if stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The paths of the images a paste saved, typed as one word each and
/// separated by single spaces: quoted as the shell that reads them needs,
/// like a dropped file's path, since the temp folder may have a space. A
/// control character in a path is typed so none reaches the shell as a key.
pub(super) fn pasted_paths_text(paths: &[String], shell: ShellKind) -> String {
    paths
        .iter()
        .map(|path| gentle_core::paths::shell_path(path, shell))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A PNG a paste wrote to the temp folder, as the native path the write
/// returned. Its owner holds it: whoever lets it go last (the save before
/// the pane takes it, the pane after) removes the file.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct TempPng(pub(super) PathBuf);

impl AsRef<Path> for TempPng {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempPng {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The PNGs a paste wrote to the temp folder. They live as long as the pane
/// that wrote them, so the shell may still open one, and go with it.
#[derive(Default)]
pub(super) struct TempImages(pub(super) Vec<TempPng>);

impl TempImages {
    /// `png` goes with the pane.
    pub(super) fn keep(&mut self, png: TempPng) {
        self.0.push(png);
    }
}

impl Drop for TempImages {
    fn drop(&mut self) {
        for path in self.0.drain(..) {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_image_is_saved_as_a_png_file() {
        let dir = std::env::temp_dir().join(format!(
            "gs-pasted-image-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut bmp = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_raw(2, 2, vec![7; 16])
            .unwrap()
            .write_to(&mut bmp, image::ImageFormat::Bmp)
            .unwrap();
        let png = super::super::tests::png_bytes(2);
        let saved = save_images(vec![bmp.into_inner(), png.clone()], &dir);
        assert_eq!((saved.saved.len(), saved.failed), (2, 0));
        let saved: Vec<&Path> = saved
            .saved
            .iter()
            .map(|image| image.path.0.as_path())
            .collect();
        assert_eq!(saved.len(), 2);
        for path in &saved {
            assert!(path.starts_with(&dir));
            assert!(path.extension().is_some_and(|ext| ext == "png"));
            assert_eq!(
                &std::fs::read(path).unwrap()[..8],
                &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]
            );
        }
        // A PNG is kept byte for byte; a screenshot in another format
        // becomes one.
        assert_eq!(std::fs::read(saved[1]).unwrap(), png);
        assert_ne!(saved[0], saved[1]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A PNG that cannot be saved (its folder is gone) is counted as a
    /// failure for the user, and leaves nothing behind: no file, no entry.
    #[test]
    fn a_png_that_cannot_be_saved_is_reported_and_leaves_nothing() {
        let root = std::env::temp_dir().join(format!(
            "gs-terminal-unsaved-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let dir = root.join("temp images");
        // A folder nothing created.
        let saved = save_images(vec![super::super::tests::png_bytes(2)], &dir);
        assert_eq!(saved.saved.len(), 0);
        assert_eq!(saved.failed, 1, "the failed save is reported");
        assert!(
            std::fs::read_dir(&root).unwrap().next().is_none(),
            "a failed save leaves no partial file"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The path a save keeps is the one the write returned, native bytes
    /// and all: a folder that isn't UTF-8 isn't mangled on the way. (APFS
    /// refuses a name that isn't UTF-8, so only Linux runs this.)
    #[cfg(target_os = "linux")]
    #[test]
    fn a_saved_png_keeps_its_native_path() {
        use std::os::unix::ffi::OsStrExt as _;

        let dir = std::env::temp_dir().join(std::ffi::OsStr::from_bytes(
            format!("gs-terminal-native-{}-", std::process::id()).as_bytes(),
        ));
        let dir = dir.join(std::ffi::OsStr::from_bytes(&[0xff]));
        std::fs::create_dir_all(&dir).unwrap();
        let saved = save_images(vec![super::super::tests::png_bytes(2)], &dir);
        assert_eq!(saved.failed, 0);
        let path = saved.saved[0].path.0.clone();
        assert!(
            path.as_os_str().as_bytes().contains(&0xff),
            "the path was converted to text on the way: {:?}",
            path
        );
        assert!(path.is_file(), "the PNG is where the path says");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A PNG the pane never took (it was dropped before `images_saved`)
    /// goes with the save that still holds it; one the pane took stays.
    #[test]
    fn a_png_no_pane_took_goes_with_the_save() {
        let dir = std::env::temp_dir().join(format!(
            "gs-terminal-untaken-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut saved = save_images(vec![super::super::tests::png_bytes(2)], &dir);
        let taken = saved.saved.pop().expect("the image was saved");
        let untaken = save_images(vec![super::super::tests::png_bytes(2)], &dir);
        let mut images = TempImages::default();
        images.keep(taken.path);
        drop(saved);
        drop(untaken);
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(
            left,
            images.0.iter().map(|png| png.0.clone()).collect::<Vec<_>>()
        );
        assert_eq!(left.len(), 1, "only the PNG the pane took stays");
        drop(images);
        assert!(
            std::fs::read_dir(&dir).unwrap().next().is_none(),
            "the pane's PNG goes with the pane"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clipboard_text_wins_over_its_images() {
        let image = || {
            ClipboardEntry::Image(gpui_kit::Image::from_bytes(
                gpui_kit::ImageFormat::Png,
                vec![1, 2, 3],
            ))
        };
        assert_eq!(
            clipboard_paste(&ClipboardItem {
                entries: vec![image()]
            }),
            ClipboardPaste::Images(vec![vec![1, 2, 3]])
        );
        assert_eq!(
            clipboard_paste(&ClipboardItem {
                entries: vec![ClipboardEntry::String("ls".to_string().into()), image()]
            }),
            ClipboardPaste::Text("ls".into())
        );
        assert_eq!(
            clipboard_paste(&ClipboardItem {
                entries: vec![ClipboardEntry::String(String::new().into())]
            }),
            ClipboardPaste::Nothing
        );
    }

    /// A pasted image's path is typed as one word, quoted as the shell that
    /// reads it needs (the temp folder may have a space in its name), and
    /// several are separated by single spaces: as a dropped file's path is.
    /// PowerShell reads single quotes, so a `$VAR` stays literal; cmd double
    /// quotes.
    #[test]
    fn pasted_paths_are_quoted_as_a_dropped_path_is() {
        let plain = ["/tmp/gentle-shell-image-1.png".to_string()];
        assert_eq!(
            pasted_paths_text(&plain, ShellKind::Posix),
            "/tmp/gentle-shell-image-1.png"
        );
        let spaced = [
            "/tmp/with space/gentle-shell-image-1.png".to_string(),
            "/tmp/with space/gentle-shell-image-2.png".to_string(),
        ];
        assert_eq!(
            pasted_paths_text(&spaced, ShellKind::Posix),
            "'/tmp/with space/gentle-shell-image-1.png' '/tmp/with space/gentle-shell-image-2.png'"
        );
        let windows = [r"C:\Temp gs827\gentle-shell-image-1.png".to_string()];
        assert_eq!(
            pasted_paths_text(&windows, ShellKind::PowerShell),
            r"'C:\Temp gs827\gentle-shell-image-1.png'"
        );
        assert_eq!(
            pasted_paths_text(&windows, ShellKind::Cmd),
            r#""C:\Temp gs827\gentle-shell-image-1.png""#
        );
    }

    /// A control character in a pasted path (a line end, a tab, ESC, DEL)
    /// is encoded, so none reaches the shell as Return, Tab or an escape.
    #[test]
    fn a_control_character_in_a_pasted_path_is_encoded() {
        let dirty = ["/tmp/a\nb\tc\x1bd\x7f.png".to_string()];
        let encoded = "/tmp/a\\x0ab\\x09c\\x1bd\\x7f.png";
        // To a POSIX shell the name reads back as it was; `\` is plain to
        // PowerShell and cmd, so there the path needs no quotes.
        assert_eq!(
            pasted_paths_text(&dirty, ShellKind::Posix),
            r"$'/tmp/a\nb\tc\x1bd\x7f.png'"
        );
        for shell in [ShellKind::PowerShell, ShellKind::Cmd] {
            let typed = pasted_paths_text(&dirty, shell);
            assert_eq!(typed, encoded, "{shell:?}");
            assert!(!typed.chars().any(char::is_control), "{typed:?}");
        }
        // A C1 control is two bytes in UTF-8, each written, so the POSIX
        // shell reads the name back (crates/core reads it in its tests).
        assert_eq!(
            pasted_paths_text(&["/tmp/a\u{85}b.png".to_string()], ShellKind::Posix),
            r"$'/tmp/a\xc2\x85b.png'"
        );
    }

    /// PowerShell reads U+2018, U+2019, U+201A and U+201B as single quotes
    /// too: each inside a pasted path is doubled, as in a dropped one.
    #[test]
    fn powershell_doubles_its_other_single_quotes() {
        let path = ["C:\\tmp\\a\u{2019};whoami;\u{2018}b.png".to_string()];
        assert_eq!(
            pasted_paths_text(&path, ShellKind::PowerShell),
            "'C:\\tmp\\a\u{2019}\u{2019};whoami;\u{2018}\u{2018}b.png'"
        );
    }

    /// A control character in a path pasted into a POSIX shell is typed
    /// as the ANSI-C quoting of a dropped path, which bash, zsh and ksh
    /// read back as the same name.
    #[test]
    fn a_control_character_in_a_posix_pasted_path_is_ansi_c_quoted() {
        let paths = [
            "/tmp/a\u{85}b\nc\td\x1be\x7f.png".to_string(),
            "/tmp/plain.png".to_string(),
        ];
        assert_eq!(
            pasted_paths_text(&paths, ShellKind::Posix),
            r"$'/tmp/a\xc2\x85b\nc\td\x1be\x7f.png' /tmp/plain.png"
        );
    }

    /// The PNGs a paste wrote go away with the pane that wrote them, and
    /// nothing else does; a file gone already, or never written, is no
    /// complaint.
    #[test]
    fn the_pngs_a_paste_wrote_go_away_with_the_pane() {
        let dir = std::env::temp_dir().join(format!(
            "gs-terminal-temp-images-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let kept = dir.join("gentle-shell-image-1.png");
        let other = dir.join("not-the-panes.png");
        std::fs::write(&kept, b"png").unwrap();
        std::fs::write(&other, b"png").unwrap();
        let mut images = TempImages::default();
        images.keep(TempPng(kept.clone()));
        assert!(kept.exists(), "the file stays while the pane lives");
        drop(images);
        assert!(!kept.exists(), "the pane's PNG goes with it");
        assert!(other.exists(), "nothing else is touched");
        drop(TempPng(dir.join("never-written.png")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_image_retries_on_name_collision_instead_of_dropping() {
        let dir = std::env::temp_dir().join(format!(
            "gs-terminal-write-collision-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pid = std::process::id();
        let first = super::write_image(&dir, b"first", pid, 7).expect("first write succeeds");
        let second = super::write_image(&dir, b"second", pid, 7)
            .expect("second write must retry on AlreadyExists instead of dropping");
        assert_ne!(first, second);
        assert_eq!(std::fs::read(&first).unwrap(), b"first");
        assert_eq!(std::fs::read(&second).unwrap(), b"second");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sweep_stale_temp_images_removes_dead_pid_and_old_legacy_only() {
        let dir = std::env::temp_dir().join(format!(
            "gs-terminal-sweep-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let dead = dir.join("gentle-shell-image-11111-1.png");
        let live = dir.join("gentle-shell-image-22222-1.png");
        let current = dir.join("gentle-shell-image-33333-1.png");
        let legacy = dir.join("gentle-shell-image-999999.png");
        let unrelated = dir.join("other.png");
        let bogus = dir.join("gentle-shell-image-notes.png");
        let subdir = dir.join("gentle-shell-image-11111-2.png");
        for path in [&dead, &live, &current, &legacy, &unrelated, &bogus] {
            std::fs::write(path, b"png").unwrap();
        }
        std::fs::create_dir_all(&subdir).unwrap();
        #[cfg(unix)]
        let symlink = {
            let link = dir.join("gentle-shell-image-11111-3.png");
            std::os::unix::fs::symlink(&unrelated, &link).unwrap();
            link
        };

        let now = std::time::SystemTime::now();
        // First pass with `now`: legacy file is fresh and stays.
        super::sweep_stale_temp_images_in(&dir, 33333, |pid| pid == 22222, now);
        assert!(!dead.exists(), "dead PID temp PNG should be swept");
        assert!(live.exists(), "live PID temp PNG must be kept");
        assert!(current.exists(), "current PID temp PNG must be kept");
        assert!(legacy.exists(), "fresh legacy temp PNG must be kept");
        assert!(unrelated.exists(), "unrelated file must not be touched");
        assert!(bogus.exists(), "non-numeric suffix must not be touched");
        assert!(subdir.is_dir(), "directory must not be touched");
        #[cfg(unix)]
        assert!(
            symlink.symlink_metadata().is_ok(),
            "symlink must not be touched"
        );

        // Second pass past 24h: old legacy temp PNG is swept too.
        let later = now + super::LEGACY_TEMP_IMAGE_MAX_AGE + std::time::Duration::from_secs(60);
        super::sweep_stale_temp_images_in(&dir, 33333, |pid| pid == 22222, later);
        assert!(!legacy.exists(), "old legacy temp PNG should be swept");
        assert!(live.exists());
        assert!(current.exists());
        assert!(unrelated.exists());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn sweep_stale_temp_images_keeps_other_users_live_pid_on_macos() {
        let dir = std::env::temp_dir().join(format!(
            "gs-terminal-sweep-pid1-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pid1_file = dir.join("gentle-shell-image-1-1.png");
        std::fs::write(&pid1_file, b"png").unwrap();

        super::sweep_stale_temp_images_in(
            &dir,
            std::process::id(),
            crate::features::screen::process_alive,
            std::time::SystemTime::now(),
        );
        let survived = pid1_file.exists();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(
            survived,
            "PID 1 (EPERM on macOS) must be treated as alive and not swept"
        );
    }

    #[test]
    fn as_png_rejects_oversized_header_before_decoding() {
        fn crc32(bytes: &[u8]) -> u32 {
            let mut crc = 0xffff_ffffu32;
            for &byte in bytes {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xedb8_8320 & mask);
                }
            }
            !crc
        }

        fn ihdr_only_png(width: u32, height: u32) -> Vec<u8> {
            let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
            let mut ihdr = Vec::with_capacity(17);
            ihdr.extend_from_slice(b"IHDR");
            ihdr.extend_from_slice(&width.to_be_bytes());
            ihdr.extend_from_slice(&height.to_be_bytes());
            ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
            png.extend_from_slice(&13u32.to_be_bytes());
            png.extend_from_slice(&ihdr);
            png.extend_from_slice(&crc32(&ihdr).to_be_bytes());
            // Minimal IDAT chunk marker so the PNG header reader stops at IDAT
            // without decoding any pixel data.
            let idat = b"IDAT\x00";
            png.extend_from_slice(&1u32.to_be_bytes());
            png.extend_from_slice(idat);
            png.extend_from_slice(&crc32(idat).to_be_bytes());
            png
        }

        assert_eq!(
            super::image_dimensions_within_cap(&ihdr_only_png(64, 64)),
            Some((64, 64))
        );
        assert_eq!(
            super::image_dimensions_within_cap(&ihdr_only_png(
                super::super::images::MAX_IMAGE_SIDE as u32,
                super::super::images::MAX_IMAGE_SIDE as u32
            )),
            Some((
                super::super::images::MAX_IMAGE_SIDE,
                super::super::images::MAX_IMAGE_SIDE
            ))
        );
        assert_eq!(
            super::image_dimensions_within_cap(&ihdr_only_png(
                super::super::images::MAX_IMAGE_SIDE as u32 + 1,
                1
            )),
            None
        );
        let huge = ihdr_only_png(50_000, 50_000);
        assert_eq!(super::image_dimensions_within_cap(&huge), None);
        assert!(
            super::as_png_with_decoder(&huge, |_| {
                panic!("decoder must not run for an oversized header")
            })
            .is_none()
        );

        let over_cap = super::super::images::MAX_IMAGE_SIDE + 1;
        let mut valid_wide = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_raw(over_cap as u32, 1, vec![0; 4 * over_cap])
            .unwrap()
            .write_to(&mut valid_wide, image::ImageFormat::Png)
            .unwrap();
        assert!(
            super::as_png_with_decoder(valid_wide.get_ref(), |_| {
                panic!("decoder must not run for a valid oversized PNG")
            })
            .is_none()
        );
        assert!(super::as_png(valid_wide.get_ref()).is_none());

        let small = super::super::tests::png_bytes(2);
        let mut decoded = false;
        let converted = super::as_png_with_decoder(&small, |bytes| {
            decoded = true;
            image::load_from_memory(bytes)
        });
        assert!(decoded, "in-cap PNG must proceed to the decoder");
        assert!(converted.is_some());
    }
}
