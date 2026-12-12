use super::*;
use std::path::PathBuf;

struct DataHome(PathBuf);

impl DataHome {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "gentle-entry-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        }
    }

    fn exe(&self, name: &str) -> PathBuf {
        // Synthetic executable path: the launcher does not launch it during these tests.
        self.0.join(name)
    }
}

impl Drop for DataHome {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn install_relocate_and_remove_without_using_fixed_staging_paths() {
    let root = DataHome::new();
    let exe = root.exe("Gentle Shell");
    let moved = root.exe("Gentle Shell moved");
    let entry = root.0.join(ENTRY);
    let icon = root.0.join(ICON);
    for path in [&entry, &icon] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path.with_extension("gentle-install"), "unrelated file").unwrap();
    }
    change(&root.0, Some(&exe), true).unwrap();
    assert_eq!(
        fs::read_to_string(&entry).unwrap(),
        launcher(TEMPLATE, &exe).unwrap()
    );
    assert!(icon.is_file());
    change(&root.0, Some(&moved), true).unwrap();
    assert_eq!(
        fs::read_to_string(&entry).unwrap(),
        launcher(TEMPLATE, &moved).unwrap()
    );
    change(&root.0, None, false).unwrap();
    assert!(!entry.exists() && !icon.exists());
    for path in [&entry, &icon] {
        assert_eq!(
            fs::read(path.with_extension("gentle-install")).unwrap(),
            b"unrelated file"
        );
    }
}

#[test]
fn escapes_percent_in_executable_but_not_the_file_argument() {
    let root = DataHome::new();
    let exe = root.exe("Gentle %f Shell");
    change(&root.0, Some(&exe), true).unwrap();
    let content = fs::read_to_string(root.0.join(ENTRY)).unwrap();
    let exec = content
        .lines()
        .find(|line| line.starts_with("Exec="))
        .unwrap();
    assert!(exec.starts_with("Exec=/usr/bin/env -- \""), "{exec}");
    assert!(exec.ends_with("Gentle %%f Shell\" %f"), "{exec}");
}

#[test]
fn preserves_unmarked_legacy_launcher_and_identical_preexisting_icon() {
    let root = DataHome::new();
    let exe = root.exe("Gentle = Shell");
    let entry = root.0.join(ENTRY);
    let icon = root.0.join(ICON);
    let generated = render_launcher(TEMPLATE, exe.to_str().unwrap(), false);
    let (_, legacy) = generated.split_once('\n').unwrap();
    fs::create_dir_all(entry.parent().unwrap()).unwrap();
    fs::create_dir_all(icon.parent().unwrap()).unwrap();
    fs::write(&entry, legacy).unwrap();
    fs::write(&icon, ICON_BYTES).unwrap();
    for install in [true, false] {
        assert!(matches!(
            change(&root.0, Some(&exe), install).unwrap(),
            Change::PreservedUnmarked
        ));
    }
    assert!(change(&root.0, Some(&root.exe("moved")), true).is_err());
    assert_eq!(fs::read_to_string(&entry).unwrap(), legacy);
    assert_eq!(fs::read(&icon).unwrap(), ICON_BYTES);
}

#[test]
fn edited_launcher_refuses_install_and_remove_without_touching_icon() {
    let root = DataHome::new();
    let exe = root.exe("Gentle Shell");
    let entry = root.0.join(ENTRY);
    let icon = root.0.join(ICON);
    change(&root.0, Some(&exe), true).unwrap();
    let original_icon = fs::read(&icon).unwrap();
    let edited = launcher(TEMPLATE, &exe)
        .unwrap()
        .replace("Name=Gentle Shell", "Name=Custom Shell");
    fs::write(&entry, &edited).unwrap();
    for install in [true, false] {
        assert!(change(&root.0, Some(&exe), install).is_err());
        assert_eq!(fs::read_to_string(&entry).unwrap(), edited);
        assert_eq!(fs::read(&icon).unwrap(), original_icon);
    }
}

#[test]
fn broken_applications_parent_leaves_icon_untouched() {
    let root = DataHome::new();
    let exe = root.exe("Gentle Shell");
    let parent = root.0.join("applications");
    fs::write(&parent, "not a directory").unwrap();
    for install in [true, false] {
        assert!(change(&root.0, Some(&exe), install).is_err());
        assert_eq!(fs::read(&parent).unwrap(), b"not a directory");
        assert!(!root.0.join("icons").exists());
    }
}

#[cfg(unix)]
#[test]
fn dangling_applications_parent_leaves_icon_untouched() {
    let root = DataHome::new();
    let exe = root.exe("Gentle Shell");
    let parent = root.0.join("applications");
    let missing = root.0.join("missing");
    std::os::unix::fs::symlink(&missing, &parent).unwrap();
    for install in [true, false] {
        assert!(change(&root.0, Some(&exe), install).is_err());
        assert_eq!(fs::read_link(&parent).unwrap(), missing);
        assert!(!root.0.join("icons").exists());
    }
}

#[test]
fn owned_launcher_removal_preserves_packaged_icon_that_preceded_install() {
    let root = DataHome::new();
    let exe = root.exe("Gentle Shell");
    let icon = root.0.join(ICON);
    fs::create_dir_all(icon.parent().unwrap()).unwrap();
    fs::write(&icon, ICON_BYTES).unwrap();
    change(&root.0, Some(&exe), true).unwrap();
    change(&root.0, None, false).unwrap();
    assert!(!root.0.join(ENTRY).exists());
    assert_eq!(fs::read(&icon).unwrap(), ICON_BYTES);
}

#[cfg(target_os = "linux")]
#[test]
fn refresh_skips_a_missing_applications_directory() {
    let root = DataHome::new();
    let applications = root.0.join("applications");
    assert_eq!(refresh_database(&applications), Ok(()));
    assert!(!applications.exists());
}

#[test]
fn a_new_template_can_update_or_remove_the_original_launcher() {
    let root = DataHome::new();
    let exe = root.exe("Gentle Shell");
    let entry = root.0.join(ENTRY);
    let icon = root.0.join(ICON);
    let original = include_str!("launcher-v1.desktop");
    let next = original.replace("Name=Gentle Shell", "Name=Gentle Shell Desktop");
    assert_ne!(next, original);
    change_with_assets(&root.0, Some(&exe), true, original, ICON_BYTES).unwrap();
    let installed = fs::read_to_string(&entry).unwrap();
    let installed_icon = fs::read(&icon).unwrap();
    let edited = format!("{installed}Keywords=custom;\n");
    fs::write(&entry, &edited).unwrap();
    for install in [true, false] {
        assert!(change_with_assets(&root.0, Some(&exe), install, &next, ICON_BYTES).is_err());
        assert_eq!(fs::read_to_string(&entry).unwrap(), edited);
        assert_eq!(fs::read(&icon).unwrap(), installed_icon);
    }
    fs::write(&entry, &installed).unwrap();
    change_with_assets(&root.0, Some(&exe), true, &next, ICON_BYTES).unwrap();
    assert_eq!(
        fs::read_to_string(&entry).unwrap(),
        installed.replace("Name=Gentle Shell", "Name=Gentle Shell Desktop")
    );
    assert_eq!(fs::read(&icon).unwrap(), installed_icon);
    fs::write(&entry, installed).unwrap();
    change_with_assets(&root.0, None, false, &next, ICON_BYTES).unwrap();
    assert!(!entry.exists() && !icon.exists());
}

const ORIGINAL_ICON: &[u8] = include_bytes!("icon-v1.png");
const NEXT_ICON: &[u8] = include_bytes!("../../../../../packaging/icons/icon-1024.png");

#[test]
fn a_new_bundle_can_update_or_remove_the_original_icon() {
    for install in [true, false] {
        let root = DataHome::new();
        let exe = root.exe("Gentle Shell");
        let moved = root.exe("Gentle Shell moved");
        let icon = root.0.join(ICON);
        let entry = root.0.join(ENTRY);
        change_with_assets(&root.0, Some(&exe), true, TEMPLATE, ORIGINAL_ICON).unwrap();
        let installed = fs::read(&icon).unwrap();
        assert_ne!(installed, marked_icon(NEXT_ICON));
        assert!(matches!(
            change_with_assets(&root.0, Some(&moved), install, TEMPLATE, NEXT_ICON).unwrap(),
            Change::Applied
        ));
        if install {
            assert_eq!(fs::read(&icon).unwrap(), marked_icon(NEXT_ICON));
            assert_eq!(
                fs::read_to_string(&entry).unwrap(),
                launcher(TEMPLATE, &moved).unwrap()
            );
        } else {
            assert!(!icon.exists() && !entry.exists());
        }
    }
}

#[test]
fn a_new_bundle_does_not_take_ownership_of_unmarked_or_customized_icons() {
    let root = DataHome::new();
    let exe = root.exe("Gentle Shell");
    let moved = root.exe("Gentle Shell moved");
    let icon = root.0.join(ICON);
    let entry = root.0.join(ENTRY);
    change_with_assets(&root.0, Some(&exe), true, TEMPLATE, ORIGINAL_ICON).unwrap();
    let mut customized = fs::read(&icon).unwrap();
    customized[20] ^= 1;
    fs::write(&icon, &customized).unwrap();
    let installed_entry = fs::read(&entry).unwrap();
    for install in [true, false] {
        let Err(error) = change_with_assets(&root.0, Some(&moved), install, TEMPLATE, NEXT_ICON)
        else {
            panic!("customized icon must block the change");
        };
        assert_eq!(error.to_string(), conflict(&icon).to_string());
        assert_eq!(fs::read(&icon).unwrap(), customized);
        assert_eq!(fs::read(&entry).unwrap(), installed_entry);
    }
    fs::write(&icon, ORIGINAL_ICON).unwrap();
    for install in [true, false] {
        change_with_assets(&root.0, Some(&moved), install, TEMPLATE, NEXT_ICON).unwrap();
        assert_eq!(fs::read(&icon).unwrap(), ORIGINAL_ICON);
        if install {
            assert_eq!(
                fs::read_to_string(&entry).unwrap(),
                launcher(TEMPLATE, &moved).unwrap()
            );
        } else {
            assert!(!entry.exists());
        }
    }
}

#[test]
fn quotes_reserved_exec_characters() {
    let entry = render_launcher(TEMPLATE, r#"/opt/"\$`"#, true);
    assert!(
        entry
            .lines()
            .any(|line| line == r#"Exec="/opt/\\"\\\\\\$\\`" %f"#)
    );
}

#[test]
fn a_second_install_reports_nothing_changed() {
    let root = DataHome::new();
    let exe = root.exe("Gentle Shell");
    assert!(matches!(
        change(&root.0, Some(&exe), true).unwrap(),
        Change::Applied
    ));
    let entry = root.0.join(ENTRY);
    let icon = root.0.join(ICON);
    let before = [&entry, &icon].map(|p| fs::read(p).unwrap());
    assert!(matches!(
        change(&root.0, Some(&exe), true).unwrap(),
        Change::Unchanged
    ));
    assert_eq!(before, [&entry, &icon].map(|p| fs::read(p).unwrap()));
}

#[test]
fn removing_when_nothing_is_installed_reports_nothing_changed() {
    let root = DataHome::new();
    assert!(matches!(
        change(&root.0, None, false).unwrap(),
        Change::Unchanged
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn notices_say_what_happened() {
    let key = |change, install| finish(change, install, Ok(())).key;
    assert_eq!(
        key(Change::Applied, true),
        "palette.desktop_entry.installed"
    );
    assert_eq!(key(Change::Applied, false), "palette.desktop_entry.removed");
    assert_eq!(
        key(Change::Unchanged, true),
        "palette.desktop_entry.already_installed"
    );
    assert_eq!(
        key(Change::Unchanged, false),
        "palette.desktop_entry.already_removed"
    );
    assert_eq!(
        key(Change::PreservedUnmarked, true),
        "palette.desktop_entry.unmarked_kept"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_failed_cache_refresh_travels_beside_the_notice() {
    let outcome = finish(Change::Applied, true, Err("exit status: 1".into()));
    assert_eq!(outcome.key, "palette.desktop_entry.installed");
    assert_eq!(outcome.refresh_error.as_deref(), Some("exit status: 1"));
    assert!(
        finish(Change::Applied, true, Ok(()))
            .refresh_error
            .is_none()
    );
}
