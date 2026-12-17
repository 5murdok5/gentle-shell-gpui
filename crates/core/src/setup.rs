//! Pure decisions for the Gentle Shell setup check and installer.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallAction {
    Npm { prefix: Option<PathBuf> },
    Upgrade,
}

/// A resolved launcher. `can_upgrade` is `None` when it reported no version.
/// `source_checkout` is `true` when it reported a non-semver version
/// (for example a cloned `main` checkout or `dev` build).
pub struct Launcher<'a> {
    pub path: &'a Path,
    pub can_upgrade: Option<bool>,
    pub protected: bool,
    pub source_checkout: bool,
    /// `true` when the launcher is the copy Setup's `npm install -g` would
    /// replace (its bin folder is in the prefix that install writes to).
    /// `false` when it is not, or when that cannot be told.
    pub npm_global: bool,
    pub stderr: Option<&'a str>,
}

/// Repair a broken managed install with its installer, and never install a
/// second copy behind a broken launcher that is not npm's own global copy.
/// The refusal is in the interface language, read through `text`.
pub fn install_action(
    launcher: Option<Launcher<'_>>,
    npm_prefix: impl FnOnce() -> Option<PathBuf>,
    text: &dyn Fn(&'static str) -> String,
) -> Result<InstallAction, String> {
    match launcher {
        Some(launcher) if launcher.can_upgrade.is_none() && launcher.protected => Err(format!(
            "{}\n{}",
            failed_version(launcher.path, launcher.stderr, text),
            text("setup.install.no_second_copy")
        )),
        Some(launcher) if launcher.source_checkout => Err(format!(
            "{} {}\n{}",
            launcher.path.display(),
            text("setup.shell.source_checkout"),
            text("setup.install.no_second_copy")
        )),
        Some(launcher) if launcher.can_upgrade.is_none() && !launcher.npm_global => Err(format!(
            "{}\n{}",
            failed_version(launcher.path, launcher.stderr, text),
            text("setup.install.no_second_copy")
        )),
        Some(launcher) if launcher.can_upgrade == Some(true) => Ok(InstallAction::Upgrade),
        _ => Ok(InstallAction::Npm {
            prefix: npm_prefix(),
        }),
    }
}

/// The first meaningful stderr line, bounded for the setup status. The
/// launcher's own failure is in the interface language, read through `text`.
pub fn failed_version(
    path: &Path,
    stderr: Option<&str>,
    text: &dyn Fn(&'static str) -> String,
) -> String {
    // The error first: a long path must not push it out of a truncated line.
    match stderr.and_then(meaningful_stderr_line) {
        Some(line) => format!(
            "{} ({})",
            crate::text::first_line(line, 300),
            path.display()
        ),
        None => format!("{} {}", path.display(), text("setup.shell.no_version")),
    }
}

/// The first meaningful line: normally the first non-empty one, but a Node
/// crash starts with its `node:internal/…` location banner and puts the real
/// error (`Error: …`, `<Name>Error: …`) after the `throw err;` snippet.
fn meaningful_stderr_line(raw: &str) -> Option<&str> {
    let mut lines = raw.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = lines.next()?;
    if !first.starts_with("node:") {
        return Some(first);
    }
    lines.find(|line| is_js_error_line(line)).or(Some(first))
}

/// A JavaScript error line such as `Error: …`, `TypeError: …`,
/// `Error [ERR_MODULE_NOT_FOUND]: …` or `TypeError [ERR_INVALID_ARG_TYPE]: …`.
fn is_js_error_line(line: &str) -> bool {
    let Some((head, rest)) = line.split_once(':') else {
        return false;
    };
    let head = match head.split_once(" [") {
        Some((name, code)) => {
            let Some(code) = code.strip_suffix(']') else {
                return false;
            };
            if code.is_empty()
                || !code
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            {
                return false;
            }
            name
        }
        None => head,
    };
    let named = head == "Error"
        || head.strip_suffix("Error").is_some_and(|name| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
    named && (rest.is_empty() || rest.starts_with(' '))
}

/// The provider check from Gentle Shell's own model registry (the Desktop
/// `get_auth_status`): the providers it has usable credentials for, by id,
/// whatever their source (a sign-in, an environment variable, `models.json`,
/// an extension), or why the check fails. The sentence is in the interface
/// language, read through `text`.
pub fn registry_sign_in<'a>(
    configured: impl IntoIterator<Item = &'a str>,
    text: &dyn Fn(&'static str) -> String,
) -> Result<String, String> {
    let configured: Vec<&str> = configured.into_iter().collect();
    if configured.is_empty() {
        Err(text("setup.provider.none"))
    } else {
        Ok(format!(
            "{} {}",
            text("setup.provider.signed_in"),
            configured.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words each key is drawn with in English: the screen's own text when
    /// the interface language is the default one.
    fn english() -> impl Fn(&'static str) -> String {
        let catalog = crate::locale::Catalog::builtin();
        move |key| catalog.text("en", key).to_string()
    }

    #[test]
    fn the_registry_answers_the_provider_check() {
        assert_eq!(
            registry_sign_in(["anthropic", "groq"], &english()),
            Ok("Signed in: anthropic, groq".to_string())
        );
        assert_eq!(
            registry_sign_in([], &english()),
            Err("No provider signed in".to_string())
        );
    }

    /// The sentences the core builds are texts the app ships, so neither
    /// language can draw a raw key.
    #[test]
    fn every_text_the_core_builds_is_in_every_language() {
        let catalog = crate::locale::Catalog::builtin();
        for language in crate::locale::LANGUAGES {
            for key in [
                "setup.provider.signed_in",
                "setup.provider.none",
                "setup.shell.no_version",
                "setup.shell.source_checkout",
                "setup.install.no_second_copy",
            ] {
                assert_ne!(
                    catalog.text(language.code(), key),
                    key,
                    "{key} is in {}",
                    language.code()
                );
            }
        }
    }

    #[test]
    fn protected_launcher_without_a_version_refuses_npm() {
        let path = Path::new(r"C:\Local\gentle-shell\bin\gentle-shell.cmd");
        let stderr =
            "gentle-shell: no active Gentle Shell version; run the Gentle Shell installer again.";
        let found = |stderr| Launcher {
            path,
            can_upgrade: None,
            protected: true,
            source_checkout: false,
            npm_global: false,
            stderr,
        };
        assert_eq!(
            install_action(
                Some(found(Some(stderr))),
                || panic!("npm is not asked when refusing"),
                &english()
            )
            .unwrap_err(),
            format!(
                "{stderr} ({})\nNo second gentle-pi copy was installed.",
                path.display()
            )
        );
        assert_eq!(
            install_action(
                Some(found(None)),
                || panic!("npm is not asked when refusing"),
                &english()
            )
            .unwrap_err(),
            format!(
                "{} didn't report its version (Node.js or Pi may be missing)\nNo second gentle-pi copy was installed.",
                path.display()
            )
        );
    }

    #[test]
    fn failed_version_reports_bounded_meaningful_stderr_or_the_old_guess() {
        let path = Path::new(r"C:\Local\gentle-shell\bin\gentle-shell.cmd");
        let stderr =
            "gentle-shell: no active Gentle Shell version; run the Gentle Shell installer again.";
        assert_eq!(
            failed_version(
                path,
                Some(&format!("\r\n  {stderr}  \r\nextra detail\r\n")),
                &english()
            ),
            format!("{stderr} ({})", path.display())
        );
        for empty in [None, Some(""), Some(" \r\n \t\n")] {
            assert_eq!(
                failed_version(path, empty, &english()),
                format!(
                    "{} didn't report its version (Node.js or Pi may be missing)",
                    path.display()
                )
            );
        }
        let long = "é".repeat(301);
        assert_eq!(
            failed_version(path, Some(&long), &english()),
            format!("{}… ({})", "é".repeat(300), path.display())
        );
    }

    #[test]
    fn node_crash_stderr_shows_its_error_line_not_the_location_banner() {
        let path = Path::new(r"C:\Local\gentle-shell\bin\gentle-shell.cmd");
        let lines = [
            "node:internal/modules/cjs/loader:1503",
            "  throw err;",
            "  ^",
            "",
            "Error: Cannot find module 'C:\\Local\\gentle-shell\\node_modules\\gentle-pi\\bin\\gentle-shell.mjs'",
            "Require stack:",
            "- C:\\Local\\gentle-shell\\bin\\gentle-shell.cmd",
            "    at Module._resolveFilename (node:internal/modules/cjs/loader:1503:15)",
            "",
            "Node.js v22.14.0",
        ];
        let expected = format!("{} ({})", lines[4], path.display());
        for stderr in [lines.join("\n"), lines.join("\r\n")] {
            assert_eq!(failed_version(path, Some(&stderr), &english()), expected);
        }
        let typed = "\nnode:internal/process/execution:78\nthrow err;\n\nTypeError: Cannot read properties of undefined\n";
        assert_eq!(
            failed_version(path, Some(typed), &english()),
            format!(
                "TypeError: Cannot read properties of undefined ({})",
                path.display()
            )
        );
        let esm = [
            "node:internal/modules/esm/resolve:873",
            "  throw new ERR_MODULE_NOT_FOUND(",
            "  ^",
            "",
            "Error [ERR_MODULE_NOT_FOUND]: Cannot find package 'x' imported from C:\\app\\a.mjs",
            "    at x",
        ];
        assert_eq!(
            failed_version(path, Some(&esm.join("\n")), &english()),
            format!("{} ({})", esm[4], path.display())
        );
        let typed_code = "node:internal/process/execution:78\nthrow err;\n\nTypeError [ERR_INVALID_ARG_TYPE]: Cannot read properties of undefined\n";
        assert_eq!(
            failed_version(path, Some(typed_code), &english()),
            format!(
                "TypeError [ERR_INVALID_ARG_TYPE]: Cannot read properties of undefined ({})",
                path.display()
            )
        );
        for not_error in [
            "node:internal/modules/esm/resolve:873\n\nErrors are bad: x\n",
            "node:internal/modules/esm/resolve:873\n\nError [lowercase]: x\n",
        ] {
            assert_eq!(
                failed_version(path, Some(not_error), &english()),
                format!("node:internal/modules/esm/resolve:873 ({})", path.display())
            );
        }
        let long = format!(
            "node:internal/modules/cjs/loader:1503\n\nError: {}",
            "é".repeat(320)
        );
        assert_eq!(
            failed_version(path, Some(&long), &english()),
            format!("Error: {}… ({})", "é".repeat(293), path.display())
        );
        let other = "\r\nwarning: something happened\r\nError: not a Node crash banner\r\n";
        assert_eq!(
            failed_version(path, Some(other), &english()),
            format!("warning: something happened ({})", path.display())
        );
    }

    #[test]
    fn source_checkout_launcher_refuses_npm() {
        let path = Path::new("/local/bin/gentle-shell");
        assert_eq!(
            install_action(
                Some(Launcher {
                    path,
                    can_upgrade: Some(false),
                    protected: false,
                    source_checkout: true,
                    npm_global: false,
                    stderr: None,
                }),
                || panic!("npm is not asked when refusing"),
                &english()
            )
            .unwrap_err(),
            format!(
                "{} is a local checkout with no release version; update it directly instead.\nNo second gentle-pi copy was installed.",
                path.display()
            )
        );
    }

    #[test]
    fn npm_and_upgrade_choices_are_preserved() {
        let path = Path::new("/npm/gentle-shell");
        let prefix = PathBuf::from("/data/npm-global");
        assert_eq!(
            install_action(None, || Some(prefix.clone()), &english()),
            Ok(InstallAction::Npm {
                prefix: Some(prefix.clone())
            })
        );
        assert_eq!(
            install_action(None, || None, &english()),
            Ok(InstallAction::Npm { prefix: None })
        );
        for can_upgrade in [None, Some(false)] {
            assert_eq!(
                install_action(
                    Some(Launcher {
                        path,
                        can_upgrade,
                        protected: false,
                        source_checkout: false,
                        npm_global: true,
                        stderr: Some("node missing"),
                    }),
                    || Some(prefix.clone()),
                    &english()
                ),
                Ok(InstallAction::Npm {
                    prefix: Some(prefix.clone())
                })
            );
        }
        for protected in [false, true] {
            assert_eq!(
                install_action(
                    Some(Launcher {
                        path,
                        can_upgrade: Some(true),
                        protected,
                        source_checkout: false,
                        npm_global: false,
                        stderr: None,
                    }),
                    || panic!("npm is not asked for an upgrade"),
                    &english()
                ),
                Ok(InstallAction::Upgrade)
            );
        }
    }

    #[test]
    fn broken_launcher_outside_npm_refuses_and_npm_own_reinstalls() {
        let pnpm = Path::new(r"C:\Users\ana\AppData\Local\pnpm\bin\gentle-shell.cmd");
        let stderr = "node:internal/modules/cjs/loader:1503\n\nError: Cannot find module 'C:\\pnpm\\gentle-shell.mjs'";
        let found = |path, npm_global, stderr| Launcher {
            path,
            can_upgrade: None,
            protected: false,
            source_checkout: false,
            npm_global,
            stderr,
        };
        assert_eq!(
            install_action(
                Some(found(pnpm, false, Some(stderr))),
                || panic!("npm is not asked when refusing"),
                &english()
            )
            .unwrap_err(),
            format!(
                "Error: Cannot find module 'C:\\pnpm\\gentle-shell.mjs' ({})\nNo second gentle-pi copy was installed.",
                pnpm.display()
            )
        );
        assert_eq!(
            install_action(
                Some(found(pnpm, false, None)),
                || panic!("npm is not asked when refusing"),
                &english()
            )
            .unwrap_err(),
            format!(
                "{} didn't report its version (Node.js or Pi may be missing)\nNo second gentle-pi copy was installed.",
                pnpm.display()
            )
        );
        let npm = Path::new(r"C:\Users\ana\AppData\Roaming\npm\gentle-shell.cmd");
        let prefix = PathBuf::from(r"C:\Users\ana\AppData\Roaming\npm");
        assert_eq!(
            install_action(
                Some(found(npm, true, Some(stderr))),
                || Some(prefix.clone()),
                &english()
            ),
            Ok(InstallAction::Npm {
                prefix: Some(prefix)
            })
        );
    }
}
