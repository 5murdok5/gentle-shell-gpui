//! Pure decisions for the Gentle Shell setup check and installer.

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallAction {
    Npm,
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
    pub stderr: Option<&'a str>,
}

/// Repair a broken managed install with its installer, not a second npm copy.
/// The refusal is in the interface language, read through `text`.
pub fn install_action(
    launcher: Option<Launcher<'_>>,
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
        Some(launcher) if launcher.can_upgrade == Some(true) => Ok(InstallAction::Upgrade),
        _ => Ok(InstallAction::Npm),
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
    match stderr.and_then(|raw| raw.lines().map(str::trim).find(|line| !line.is_empty())) {
        Some(line) => format!(
            "{} ({})",
            crate::text::first_line(line, 300),
            path.display()
        ),
        None => format!("{} {}", path.display(), text("setup.shell.no_version")),
    }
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
            stderr,
        };
        assert_eq!(
            install_action(Some(found(Some(stderr))), &english()).unwrap_err(),
            format!(
                "{stderr} ({})\nNo second gentle-pi copy was installed.",
                path.display()
            )
        );
        assert_eq!(
            install_action(Some(found(None)), &english()).unwrap_err(),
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
    fn source_checkout_launcher_refuses_npm() {
        let path = Path::new("/local/bin/gentle-shell");
        assert_eq!(
            install_action(
                Some(Launcher {
                    path,
                    can_upgrade: Some(false),
                    protected: false,
                    source_checkout: true,
                    stderr: None,
                }),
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
        assert_eq!(install_action(None, &english()), Ok(InstallAction::Npm));
        for can_upgrade in [None, Some(false)] {
            assert_eq!(
                install_action(
                    Some(Launcher {
                        path,
                        can_upgrade,
                        protected: false,
                        source_checkout: false,
                        stderr: Some("node missing"),
                    }),
                    &english()
                ),
                Ok(InstallAction::Npm)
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
                        stderr: None,
                    }),
                    &english()
                ),
                Ok(InstallAction::Upgrade)
            );
        }
    }
}
