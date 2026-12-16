//! Folders compared as text, so the same rules (and tests) hold on every
//! operating system: a Windows path (a drive letter or `\\`) with either
//! separator and with or without the `\\?\` prefix canonical paths take.
//! `ignore_case` is for file systems that do not tell `Repo` from `repo`
//! apart (ASCII letters only).

use std::borrow::Cow;

/// The shell that reads a path typed at its prompt. It is the shell, not
/// the system: a WSL pane's bash on Windows is `Posix`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    /// sh, bash, zsh: `'…'` keeps everything literal, each `'` inside
    /// closed, escaped and reopened (`'\''`); a control character, as
    /// ANSI-C `$'…'` ([`ansi_c_quoted`]).
    Posix,
    /// `'…'` keeps everything literal, `$VAR` included; each `'` inside,
    /// U+2018 to U+201B included, is doubled.
    PowerShell,
    /// Only `"…"`, each `"` inside doubled. It still expands `%VAR%`.
    Cmd,
}

impl ShellKind {
    /// The Windows shell a `program` starts as: cmd when its name is
    /// `cmd` (`COMSPEC`'s usual value), a POSIX shell when it is `bash`,
    /// `sh`, `zsh`, `ksh` or `ash` (Git Bash or MSYS2 set so), PowerShell for
    /// any other.
    pub fn windows_program(program: &str) -> Self {
        let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
        let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        let posix = ["bash", "sh", "zsh", "ksh", "ash"];
        if stem.eq_ignore_ascii_case("cmd") {
            Self::Cmd
        } else if posix.iter().any(|shell| stem.eq_ignore_ascii_case(shell)) {
            Self::Posix
        } else {
            Self::PowerShell
        }
    }
}

/// `path` as it is typed at a shell's prompt for the shell to read it as
/// the same file name, as one word: as it is while it holds nothing a
/// shell reads (letters, digits and `/ . _ - + :`, plus `, @` for a POSIX
/// shell and `\` for PowerShell and cmd), else quoted as [`ShellKind`]
/// says. A control character reads back as itself: ANSI-C quoted for a
/// POSIX shell, as `\xHH` for PowerShell and cmd, which have no form that
/// decodes.
pub fn shell_path(path: &str, shell: ShellKind) -> Cow<'_, str> {
    if path.chars().any(char::is_control) {
        if shell == ShellKind::Posix {
            return ansi_c_quoted(path).into();
        }
        // What it reads as is the shell's to say; none reaches it as a key.
        return shell_path(&encode_control_characters(path), shell)
            .into_owned()
            .into();
    }
    if path.chars().all(|c| plain(c, shell)) {
        return path.into();
    }
    quoted(path, shell)
}

/// `path` between the quotes [`ShellKind`] reads literally.
fn quoted(path: &str, shell: ShellKind) -> Cow<'_, str> {
    let quote = match shell {
        ShellKind::Posix | ShellKind::PowerShell => '\'',
        ShellKind::Cmd => '"',
    };
    let mut word = String::with_capacity(path.len() + 2);
    word.push(quote);
    for c in path.chars() {
        match (shell, c) {
            (ShellKind::Posix, '\'') => word.push_str("'\\''"),
            (ShellKind::PowerShell, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') => {
                word.push(c);
                word.push(c);
            }
            (ShellKind::Cmd, '"') => word.push_str("\"\""),
            _ => word.push(c),
        }
    }
    word.push(quote);
    word.into()
}

/// Whether the shell reads `c` as part of a word: letters, digits and
/// `/ . _ - + :`, plus `,` and `@` for a POSIX shell and `\` for PowerShell
/// and cmd.
fn plain(c: char, shell: ShellKind) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '/' | '.' | '_' | '-' | '+' | ':')
        || (shell != ShellKind::Posix && c == '\\')
        || (shell == ShellKind::Posix && matches!(c, ',' | '@'))
}

/// `path` with each control character (C0, DEL, C1) written as `\x` and two
/// hex digits, for a path typed into PowerShell or cmd: a raw line end
/// would reach the shell as Return and run the rest of the name as a
/// command. Neither shell has a quoting form that decodes it, so the name
/// typed is not the name read.
fn encode_control_characters(path: &str) -> Cow<'_, str> {
    let mut encoded = String::with_capacity(path.len());
    for c in path.chars() {
        if c.is_control() {
            encoded.push_str(&format!("\\x{:02x}", c as u32));
        } else {
            encoded.push(c);
        }
    }
    encoded.into()
}

/// `path` as the ANSI-C word `$'…'`, which bash, zsh and ksh read back as
/// the same name, control characters included: each as its short escape
/// where it has one (line end, Return, tab), a backslash and a quote
/// escaped, any other as `\xHH` for each of its UTF-8 bytes. A raw line end
/// would otherwise reach the
/// shell as Return and run the rest of the name as a command.
pub fn ansi_c_quoted(path: &str) -> String {
    let mut quoted = String::with_capacity(path.len() + 3);
    quoted.push_str("$'");
    for ch in path.chars() {
        match ch {
            '\\' => quoted.push_str(r"\\"),
            '\'' => quoted.push_str(r"\'"),
            '\n' => quoted.push_str(r"\n"),
            '\r' => quoted.push_str(r"\r"),
            '\t' => quoted.push_str(r"\t"),
            // A C1 control is two bytes in UTF-8, and a POSIX shell reads
            // \xHH as one byte: each byte is written, not the code point.
            ch if ch.is_control() => {
                let mut utf8 = [0; 4];
                for byte in ch.encode_utf8(&mut utf8).bytes() {
                    quoted.push_str(&format!(r"\x{byte:02x}"));
                }
            }
            ch => quoted.push(ch),
        }
    }
    quoted.push('\'');
    quoted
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

/// What bash, zsh and ksh read back from an ANSI-C word: each escape as
/// its character, \xHH as a byte, so the bytes of a C1 control come
/// back as that character.
#[cfg(test)]
pub(crate) fn read_ansi_c(word: &str) -> String {
    let body = word.strip_prefix("$'").unwrap().strip_suffix('\'').unwrap();
    let mut bytes = Vec::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next().unwrap() {
                'n' => bytes.push(b'\n'),
                'r' => bytes.push(b'\r'),
                't' => bytes.push(b'\t'),
                '\'' => bytes.push(b'\''),
                '\\' => bytes.push(b'\\'),
                'x' => {
                    let hex: String = chars.by_ref().take(2).collect();
                    bytes.push(u8::from_str_radix(&hex, 16).unwrap());
                }
                other => panic!("escape {other:?}"),
            },
            other => bytes.extend_from_slice(other.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    String::from_utf8(bytes).unwrap()
}
#[cfg(test)]
mod tests {
    use super::{ShellKind, encode_control_characters, read_ansi_c, shell_path, within};
    use ShellKind::{Cmd, Posix, PowerShell};

    /// A path a shell reads as one word is typed as it is, by either shell.
    #[test]
    fn a_plain_path_is_typed_as_it_is() {
        for shell in [Posix, PowerShell, Cmd] {
            assert_eq!(
                shell_path(r"C:/Users/devel/x-1_2.3+a.txt", shell),
                "C:/Users/devel/x-1_2.3+a.txt",
                "{shell:?}"
            );
        }
        assert_eq!(
            shell_path("/tmp/install/home-x_1.2+:@,a", Posix),
            "/tmp/install/home-x_1.2+:@,a"
        );
        for shell in [PowerShell, Cmd] {
            assert_eq!(
                shell_path(r"C:\Users\devel\x-1_2.3+a.txt", shell),
                r"C:\Users\devel\x-1_2.3+a.txt",
                "{shell:?}"
            );
        }
        // A backslash is part of a name on Unix, and `\x` reads as `x` there.
        assert_eq!(shell_path(r"/tmp/install\x", Posix), r"'/tmp/install\x'");
    }

    /// A path with a space, or anything else the shell would read, comes
    /// quoted: single quotes for a POSIX shell, double quotes for cmd.
    #[test]
    fn a_path_the_shell_would_read_is_quoted() {
        assert_eq!(
            shell_path("/tmp/My Project/notes.txt", Posix),
            "'/tmp/My Project/notes.txt'"
        );
        assert_eq!(
            shell_path("/tmp/$HOME#a~b.txt", Posix),
            "'/tmp/$HOME#a~b.txt'"
        );
        assert_eq!(
            shell_path(r"C:\My Project\notes.txt", Cmd),
            r#""C:\My Project\notes.txt""#
        );
        assert_eq!(shell_path(r"C:\a,b.txt", Cmd), r#""C:\a,b.txt""#);
    }

    /// A quote inside is closed, escaped and reopened, so the word stays one.
    #[test]
    fn a_quote_inside_a_posix_path_is_escaped() {
        assert_eq!(shell_path("/tmp/it's.md", Posix), r"'/tmp/it'\''s.md'");
    }

    /// PowerShell reads single quotes as literal, so `$VAR` and a backtick
    /// stay as written; each `'` inside is doubled.
    #[test]
    fn powershell_single_quotes_keep_a_variable_literal_and_double_a_quote() {
        assert_eq!(
            shell_path(r"C:\My Project\$HOME`x.txt", PowerShell),
            r"'C:\My Project\$HOME`x.txt'"
        );
        assert_eq!(shell_path("/tmp/it's.md", PowerShell), "'/tmp/it''s.md'");
    }

    /// cmd has no single quotes: the path goes between double quotes, each
    /// `"` inside doubled (`%VAR%` inside is still expanded).
    #[test]
    fn cmd_double_quotes_a_path_and_doubles_a_quote_inside() {
        assert_eq!(
            shell_path(r"C:\My Project\notes.txt", Cmd),
            r#""C:\My Project\notes.txt""#
        );
        assert_eq!(shell_path("/tmp/it\"s.md", Cmd), r#""/tmp/it""s.md""#);
    }

    /// A control character in a path for PowerShell or cmd is written as
    /// `\x` and two hex digits, so none reaches the shell as a key (Return,
    /// Tab, ESC).
    #[test]
    fn control_characters_are_encoded() {
        assert_eq!(
            encode_control_characters("/tmp/a\nb\tc\x1bd\x7fe"),
            r"/tmp/a\x0ab\x09c\x1bd\x7fe"
        );
        assert_eq!(
            encode_control_characters("/tmp/\u{85}\u{9f}.txt"),
            r"/tmp/\x85\x9f.txt"
        );
        let plain = "/tmp/plain.txt";
        assert!(encode_control_characters(plain) == plain);
        assert!(
            !encode_control_characters("/tmp/a\nb")
                .chars()
                .any(char::is_control)
        );
    }

    /// The Windows shell a program starts as: cmd by its name, PowerShell
    /// for any other, however either is spelled.
    #[test]
    fn a_windows_shell_kind_comes_from_its_program_name() {
        for program in ["cmd.exe", "cmd", r"C:\Windows\System32\cmd.EXE"] {
            assert_eq!(ShellKind::windows_program(program), Cmd, "{program}");
        }
        for program in [
            "powershell.exe",
            "pwsh.exe",
            "pwsh",
            r"C:\Program Files\PowerShell\7\pwsh.exe",
            "nu.exe",
        ] {
            assert_eq!(ShellKind::windows_program(program), PowerShell, "{program}");
        }
    }

    /// A POSIX shell set as COMSPEC (Git Bash, MSYS2) reads paths as one:
    /// a dropped name gets the POSIX escaping, not PowerShell's.
    #[test]
    fn a_posix_shell_on_windows_is_a_posix_shell() {
        for program in [
            "bash.exe",
            "bash",
            "sh.exe",
            "zsh",
            "ksh.exe",
            "ash",
            r"C:\Program Files\Git\bin\BASH.exe",
        ] {
            assert_eq!(ShellKind::windows_program(program), Posix, "{program}");
        }
        assert_eq!(
            shell_path(
                "/tmp/My Project/it's.md",
                ShellKind::windows_program("bash.exe")
            ),
            "'/tmp/My Project/it'\\''s.md'"
        );
    }

    /// PowerShell reads U+2018, U+2019, U+201A and U+201B as single quotes
    /// too, so each inside a name is doubled as ' is: else one closes the
    /// word and what follows it runs as a command.
    #[test]
    fn powershell_doubles_its_other_single_quotes() {
        assert_eq!(
            shell_path("C:\\tmp\\a\u{2019};whoami;\u{2018}b.txt", PowerShell),
            "'C:\\tmp\\a\u{2019}\u{2019};whoami;\u{2018}\u{2018}b.txt'"
        );
        for quote in ['\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}'] {
            let path = format!("C:\\tmp\\a{quote};whoami;b.txt");
            assert_eq!(
                shell_path(&path, PowerShell),
                format!("'C:\\tmp\\a{quote}{quote};whoami;b.txt'"),
                "U+{:04X}",
                quote as u32
            );
            // To bash and zsh they are plain letters.
            assert_eq!(shell_path(&path, Posix), format!("'{path}'"));
        }
    }

    /// A control character in a name typed at a POSIX shell is ANSI-C
    /// quoted, which bash, zsh and ksh read back as the same name: a bare
    /// \x85 in single quotes would be read as those four characters.
    #[test]
    fn a_posix_path_with_control_characters_is_ansi_c_quoted() {
        assert_eq!(
            shell_path("/tmp/a\u{85}b\nc\td\x1be\x7f.png", Posix),
            r"$'/tmp/a\xc2\x85b\nc\td\x1be\x7f.png'"
        );
        for shell in [PowerShell, Cmd] {
            assert_eq!(
                shell_path("/tmp/a\u{85}b.png", shell),
                r"/tmp/a\x85b.png",
                "{shell:?}"
            );
        }
    }

    /// A C1 control is two bytes in UTF-8, and a POSIX shell reads \xHH as
    /// one byte: so its bytes are written, and the name reads back as it was.
    #[test]
    fn a_c1_control_reads_back_as_its_character() {
        for control in ['\u{80}', '\u{85}', '\u{9f}'] {
            let path = format!("/tmp/a{control}b.txt");
            assert_eq!(
                read_ansi_c(&shell_path(&path, Posix)),
                path,
                "U+{:04X}",
                control as u32
            );
        }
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
