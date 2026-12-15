//! Folders compared as text, so the same rules (and tests) hold on every
//! operating system: a Windows path (a drive letter or `\\`) with either
//! separator and with or without the `\\?\` prefix canonical paths take.
//! `ignore_case` is for file systems that do not tell `Repo` from `repo`
//! apart (ASCII letters only).

use std::borrow::Cow;

/// `path` as it is typed at a shell's prompt for the shell to read it as
/// one word: as it is while it holds nothing a shell reads (letters,
/// digits and `/ . _ - + :`, plus `, @` for a POSIX shell and `\` on
/// Windows), else quoted: `'…'` for a POSIX shell, each `'` inside closed,
/// escaped and reopened (`'\''`); `"…"` for cmd and PowerShell. `windows`
/// says which shell reads it, not which system runs it: a WSL pane's bash
/// reads POSIX quotes on Windows.
pub fn shell_path(path: &str, windows: bool) -> Cow<'_, str> {
    if path.chars().all(|c| plain(c, windows)) {
        return path.into();
    }
    let quote = if windows { '"' } else { '\'' };
    let mut word = String::with_capacity(path.len() + 2);
    word.push(quote);
    for c in path.chars() {
        match c {
            '\'' if !windows => word.push_str("'\\''"),
            _ => word.push(c),
        }
    }
    word.push(quote);
    word.into()
}

/// Whether both shells read `c` as part of a word: letters, digits and
/// `/ . _ - + :`, plus `,` and `@` for a POSIX shell and `\` on Windows.
fn plain(c: char, windows: bool) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '/' | '.' | '_' | '-' | '+' | ':')
        || (windows && c == '\\')
        || (!windows && matches!(c, ',' | '@'))
}

/// `path` is `folder` or lies inside it, whole names only (`C:\installer` is
/// not inside `C:\install`).
pub fn within(path: &str, folder: &str, ignore_case: bool) -> bool {
    let (path, folder) = (normalize(path), normalize(folder));
    same(&path, &folder, ignore_case) || strip_dir(&path, &folder, ignore_case).is_some()
}

/// Forward slashes, no `\\?\` prefix, no trailing slash (`/` becomes empty).
pub(crate) fn normalize(path: &str) -> String {
    // A backslash separates folders only in a Windows path (a drive letter or
    // `\\`); on Unix it is part of a name.
    let windows = path.starts_with("\\\\")
        || matches!(path.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic());
    let path = if windows {
        path.replace('\\', "/")
    } else {
        path.to_string()
    };
    let path = match path.strip_prefix("//?/UNC/") {
        Some(share) => format!("//{share}"),
        None => path.strip_prefix("//?/").unwrap_or(&path).to_string(),
    };
    path.trim_end_matches('/').to_string()
}

pub(crate) fn same(a: &str, b: &str, ignore_case: bool) -> bool {
    if ignore_case {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// What follows `dir/` in `path`, when `path` is strictly inside `dir`.
pub(crate) fn strip_dir<'a>(path: &'a str, dir: &str, ignore_case: bool) -> Option<&'a str> {
    let head = path.get(..dir.len())?;
    let rest = path[dir.len()..].strip_prefix('/')?;
    (same(head, dir, ignore_case) && !rest.is_empty()).then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::{shell_path, within};

    /// A path a shell reads as one word is typed as it is, by either shell.
    #[test]
    fn a_plain_path_is_typed_as_it_is() {
        assert_eq!(
            shell_path("/tmp/install/home-x_1.2+:@,a", false),
            "/tmp/install/home-x_1.2+:@,a"
        );
        assert_eq!(
            shell_path(r"C:\Users\devel\x-1_2.3+a.txt", true),
            r"C:\Users\devel\x-1_2.3+a.txt"
        );
        // A backslash is part of a name on Unix, and `\x` reads as `x` there.
        assert_eq!(shell_path(r"/tmp/install\x", false), r"'/tmp/install\x'");
    }

    /// A path with a space, or anything else the shell would read, comes
    /// quoted: single quotes for a POSIX shell, double quotes for cmd and
    /// PowerShell (which splits on a comma).
    #[test]
    fn a_path_the_shell_would_read_is_quoted() {
        assert_eq!(
            shell_path("/tmp/My Project/notes.txt", false),
            "'/tmp/My Project/notes.txt'"
        );
        assert_eq!(
            shell_path("/tmp/$HOME#a~b.txt", false),
            "'/tmp/$HOME#a~b.txt'"
        );
        assert_eq!(
            shell_path(r"C:\My Project\notes.txt", true),
            r#""C:\My Project\notes.txt""#
        );
        assert_eq!(shell_path(r"C:\a,b.txt", true), r#""C:\a,b.txt""#);
    }

    /// A quote inside is closed, escaped and reopened, so the word stays one.
    #[test]
    fn a_quote_inside_a_posix_path_is_escaped() {
        assert_eq!(shell_path("/tmp/it's.md", false), r"'/tmp/it'\''s.md'");
    }

    const INSTALL: &str = r"C:\Users\devel\AppData\Local\gentle-shell\install";

    /// The folder builds before #199 saved, against gentle-ai's managed
    /// install as its command binding names it: the case, the separators, a
    /// trailing separator or a canonical `\\?\` form don't hide it.
    #[test]
    fn a_folder_inside_the_managed_install_is_found_however_windows_spells_it() {
        for path in [
            r"C:\Users\devel\AppData\Local\gentle-shell\install\home\AppData\Local\Programs\Gentle Shell",
            r"c:\users\DEVEL\appdata\local\Gentle-Shell\INSTALL\home",
            r"C:/Users/devel/AppData/Local/gentle-shell/install/home",
            r"\\?\C:\Users\devel\AppData\Local\gentle-shell\install\home",
            r"C:\Users\devel\AppData\Local\gentle-shell\install\",
        ] {
            assert!(within(path, INSTALL, true), "{path}");
        }
        let canonical = r"\\?\C:\Users\devel\AppData\Local\gentle-shell\install\";
        assert!(within(
            r"C:\Users\devel\AppData\Local\gentle-shell\install\home",
            canonical,
            true
        ));
        let share = r"\\server\share\install";
        assert!(within(r"\\?\UNC\server\share\install\home", share, true));
    }

    #[test]
    fn a_folder_outside_the_install_or_only_sharing_its_name_is_not_inside() {
        for path in [
            r"C:\Users\devel\AppData\Local\gentle-shell\installer\home",
            r"C:\Users\devel\AppData\Local\gentle-shell",
            r"C:\Users\devel\AppData\Local\Programs\Gentle Shell",
            r"D:\Users\devel\AppData\Local\gentle-shell\install\home",
        ] {
            assert!(!within(path, INSTALL, true), "{path}");
        }
        assert!(!within(
            r"C:\Users\devel\AppData\Local\gentle-shell\INSTALL\home",
            INSTALL,
            false
        ));
    }

    /// A Unix path compares as given: a backslash is part of a name.
    #[test]
    fn a_unix_folder_compares_as_given() {
        assert!(within("/tmp/install/home/x", "/tmp/install", false));
        assert!(within("/tmp/install/", "/tmp/install", false));
        assert!(within("/tmp/install", "/", false));
        assert!(!within("/tmp/installer", "/tmp/install", false));
        assert!(!within("/tmp/Install/home", "/tmp/install", false));
        assert!(!within(r"/tmp/install\home", "/tmp/install/home", false));
    }
}
