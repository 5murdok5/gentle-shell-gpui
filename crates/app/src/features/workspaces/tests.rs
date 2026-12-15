use std::path::PathBuf;

use super::store::{load_from, save_to};
use super::{
    Badge, BadgeColor, BadgeIcon, ProjectGroupStyle, SavedPane, SavedState, SavedTab,
    SavedWorkspace, TabLayout, TabStamps, VERSION,
};
use crate::shared::pane::{PaneKind, PaneTree, SplitAxis};

fn sample() -> SavedState {
    let agent = SavedPane {
        kind: PaneKind::Agent,
        cwd: PathBuf::from("/tmp/project"),
        path: None,
        session: Some(PathBuf::from("/tmp/sessions/a.jsonl")),
        title: None,
        served: None,
    };
    let terminal = SavedPane {
        kind: PaneKind::Terminal,
        cwd: PathBuf::from("/tmp/project"),
        path: None,
        session: None,
        title: None,
        served: None,
    };
    let file = SavedPane {
        kind: PaneKind::File,
        cwd: PathBuf::from("/tmp/project"),
        path: Some(PathBuf::from("/tmp/project/README.md")),
        session: None,
        title: None,
        served: None,
    };
    SavedState {
        version: VERSION,
        current: 1,
        workspaces: vec![
            SavedWorkspace {
                name: "Default".into(),
                root: PathBuf::from("/tmp"),
                tabs: vec![SavedTab {
                    stamps: Default::default(),
                    layout: PaneTree::Leaf(agent.clone()),
                    pinned: true,
                    focused: 0,
                }],
                active_tab: 0,
                last_active: 10,
                badge: Badge::default(),
                sidebar_expanded: true,
                project_group: None,
            },
            SavedWorkspace {
                name: "project".into(),
                root: PathBuf::from("/tmp/project"),
                tabs: vec![SavedTab {
                    stamps: Default::default(),
                    pinned: false,
                    layout: PaneTree::Split {
                        axis: SplitAxis::Horizontal,
                        ratio: 0.4,
                        first: Box::new(PaneTree::Leaf(agent)),
                        second: Box::new(PaneTree::Split {
                            axis: SplitAxis::Vertical,
                            ratio: 0.5,
                            first: Box::new(PaneTree::Leaf(terminal)),
                            second: Box::new(PaneTree::Leaf(file)),
                        }),
                    },
                    focused: 2,
                }],
                active_tab: 0,
                last_active: 20,
                sidebar_expanded: false,
                project_group: None,
                badge: Badge {
                    icon: Some(BadgeIcon::Rocket),
                    color: Some(BadgeColor::Teal),
                },
            },
        ],
        sidebar: false,
        tab_layout: TabLayout::Vertical,
        presentation: None,
        tabs_sidebar_width: 300.,
        files_sidebar_width: 350.,
        sidebar_compact: true,
        tabs_sidebar_hidden: true,
        recent_folders: vec![PathBuf::from("/tmp/deleted"), PathBuf::from("/tmp/project")],
        collapsed_project_groups: Vec::new(),
        project_groups: Vec::new(),
    }
}

/// Recent folders round-trip in order; a file from before them loads with
/// none, and an empty list stays out of the file.
#[test]
fn recent_folders_are_optional() {
    let state = sample();
    let json = serde_json::to_value(&state).unwrap();
    assert_eq!(
        json["recent_folders"],
        serde_json::json!(["/tmp/deleted", "/tmp/project"])
    );
    let back: SavedState = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(back.recent_folders, state.recent_folders);
    let mut legacy = json;
    legacy.as_object_mut().unwrap().remove("recent_folders");
    let old: SavedState = serde_json::from_value(legacy).unwrap();
    assert!(old.recent_folders.is_empty());
    assert_eq!(old.workspaces, state.workspaces);
    let empty = serde_json::to_value(SavedState::default()).unwrap();
    assert!(empty.get("recent_folders").is_none());
}

/// An icon or color saved by a newer build reads as unset, keeping the rest
/// of the badge and the workspace.
#[test]
fn unknown_badge_values_read_as_unset() {
    let mut json = serde_json::to_value(sample()).unwrap();
    json["workspaces"][1]["badge"]["icon"] = "unicorn".into();
    let state: SavedState = serde_json::from_value(json).unwrap();
    assert_eq!(
        state.workspaces[1].badge,
        Badge {
            icon: None,
            color: Some(BadgeColor::Teal),
        }
    );
    // A workspace without a chosen badge doesn't write one.
    let plain = serde_json::to_value(&state.workspaces[0]).unwrap();
    assert!(plain.get("badge").is_none());
}

#[test]
fn restores_legacy_compact_rail_and_width() {
    let state: SavedState = serde_json::from_value(serde_json::json!({
        "workspaces": [], "tab_layout": "vertical",
        "sidebar_compact": true, "sidebar_width": 340.
    }))
    .unwrap();
    assert!(state.sidebar_compact);
    assert_eq!(state.tabs_sidebar_width, 340.);
    assert_eq!(state.files_sidebar_width, 260.);
    // A legacy file never had an explicit hidden flag: the panel shows.
    assert!(!state.tabs_sidebar_hidden);
    let stored = serde_json::to_value(state).unwrap();
    assert_eq!(stored["sidebar_width"], 340.);
    assert!(stored.get("tabs_sidebar_width").is_none());
}

#[test]
fn mixed_sidebar_width_keys_keep_workspaces_and_prefer_modern_width() {
    let mut json = serde_json::to_value(sample()).unwrap();
    json["sidebar_width"] = 371.0.into();
    json["tabs_sidebar_width"] = 333.0.into();
    json["files_sidebar_width"] = 302.0.into();
    let state: SavedState = serde_json::from_value(json).unwrap();
    assert_eq!(state.workspaces, sample().workspaces);
    assert_eq!(state.tabs_sidebar_width, 333.);
    assert_eq!(state.files_sidebar_width, 302.);
    assert_eq!(serde_json::to_value(&state).unwrap()["sidebar_width"], 333.);
}

#[test]
fn json_round_trip() {
    let state = sample();
    let json = serde_json::to_string(&state).unwrap();
    let back: SavedState = serde_json::from_str(&json).unwrap();
    assert_eq!(back, state);
    // Optional fields stay out of the file and default back in.
    assert!(!json.contains("\"path\":null"));
    let minimal: SavedState =
        serde_json::from_str(r#"{"workspaces":[{"name":"x","root":"/x"}]}"#).unwrap();
    assert_eq!(minimal.workspaces[0].tabs.len(), 0);
    assert_eq!(minimal.current, 0);
    // A file from before the sidebar was saved keeps it showing.
    assert!(minimal.sidebar);
    assert!(minimal.workspaces[0].sidebar_expanded);
    assert!(minimal.workspaces[0].project_group.is_none());
    assert!(minimal.collapsed_project_groups.is_empty());
    assert!(!json.contains("project_group"));
    assert_eq!(minimal.tab_layout, TabLayout::Horizontal);
    assert!(!minimal.sidebar_compact);
    assert!(back.sidebar_compact);
    assert!(!minimal.tabs_sidebar_hidden);
    assert!(back.tabs_sidebar_hidden);
    assert!(minimal.workspaces[0].tabs.is_empty());
    assert!(back.workspaces[0].tabs[0].pinned);
    // Both sidebar widths round-trip and legacy files default to 260.
    assert_eq!(back.tabs_sidebar_width, 300.);
    assert_eq!(back.files_sidebar_width, 350.);
    assert_eq!(
        minimal.tabs_sidebar_width,
        gentle_core::workspaces::SIDEBAR_DEFAULT_WIDTH
    );
    assert_eq!(
        minimal.files_sidebar_width,
        gentle_core::workspaces::SIDEBAR_DEFAULT_WIDTH
    );

    // Data saved before this feature must still load without layout or pin fields.
    let mut legacy = serde_json::to_value(&state).unwrap();
    legacy.as_object_mut().unwrap().remove("tab_layout");
    legacy.as_object_mut().unwrap().remove("sidebar_width");
    legacy
        .as_object_mut()
        .unwrap()
        .remove("files_sidebar_width");
    legacy["workspaces"][0]["tabs"][0]
        .as_object_mut()
        .unwrap()
        .remove("pinned");
    let old: SavedState = serde_json::from_value(legacy).unwrap();
    assert_eq!(old.tab_layout, TabLayout::Horizontal);
    assert!(!old.workspaces[0].tabs[0].pinned);
    assert_eq!(old.tabs_sidebar_width, 260.);
    assert_eq!(old.files_sidebar_width, 260.);
    assert_eq!(SavedState::default().sidebar, minimal.sidebar);
}

#[test]
fn project_groups_round_trip() {
    let state: SavedState = serde_json::from_value(serde_json::json!({
        "workspaces": [
            { "name": "General", "root": "/general", "project_group": "Example" },
            { "name": "Portal", "root": "/portal", "project_group": "Example" },
            { "name": "Other", "root": "/other" }
        ],
        "collapsed_project_groups": ["Example"]
    }))
    .unwrap();
    let saved = serde_json::to_value(state).unwrap();
    assert_eq!(saved["workspaces"][0]["project_group"], "Example");
    assert_eq!(saved["workspaces"][1]["project_group"], "Example");
    assert!(saved["workspaces"][2].get("project_group").is_none());
    assert_eq!(
        saved["collapsed_project_groups"],
        serde_json::json!(["Example"])
    );
}

#[test]
fn project_group_styles_round_trip_and_default_to_none() {
    let state: SavedState = serde_json::from_value(serde_json::json!({
        "workspaces": [{ "name": "General", "root": "/general", "project_group": "Example" }],
        "project_groups": [
            { "name": "Example", "badge": { "icon": "rocket", "color": "teal" } },
            { "name": "Logo", "logo": "abc.png" }
        ]
    }))
    .unwrap();
    assert_eq!(state.project_groups.len(), 2);
    assert_eq!(state.project_groups[1].logo.as_deref(), Some("abc.png"));
    let saved = serde_json::to_value(&state).unwrap();
    assert_eq!(saved["project_groups"][0]["badge"]["icon"], "rocket");
    assert!(saved["project_groups"][0].get("logo").is_none());
    assert!(saved["project_groups"][1].get("badge").is_none());
    let legacy: SavedState =
        serde_json::from_str(r#"{"workspaces":[{"name":"x","root":"/x"}]}"#).unwrap();
    assert!(legacy.project_groups.is_empty());
    assert!(
        serde_json::to_value(&legacy)
            .unwrap()
            .get("project_groups")
            .is_none()
    );
}

#[test]
fn choosing_a_glyph_replaces_a_group_logo_and_keeps_its_color() {
    let mut style = ProjectGroupStyle {
        name: "Example".into(),
        badge: Badge {
            icon: None,
            color: Some(BadgeColor::Teal),
        },
        logo: Some("abc.png".into()),
    };
    style.choose_glyph(Some(BadgeIcon::Rocket));
    assert_eq!(style.logo, None);
    assert_eq!(style.badge.icon, Some(BadgeIcon::Rocket));
    assert_eq!(style.badge.color, Some(BadgeColor::Teal));
    style.logo = Some("abc.png".into());
    style.choose_glyph(None);
    assert_eq!(style.logo, None);
    assert_eq!(style.badge.icon, None);
    assert_eq!(style.badge.color, Some(BadgeColor::Teal));
}

#[test]
fn file_round_trip() {
    let dir = std::env::temp_dir().join(format!("gentle-ws-test-{}", std::process::id()));
    let path = dir.join("nested").join("workspaces.json");
    let state = sample();
    save_to(&path, &state).unwrap();
    assert_eq!(load_from(&path), Some(state));
    std::fs::write(&path, "not json").unwrap();
    assert_eq!(load_from(&path), None);
    let _ = std::fs::remove_dir_all(dir);
}

/// A newer build saved a pane kind this one doesn't know (as the History
/// pane was for older builds): the file still loads with every workspace,
/// and only that pane goes.
#[test]
fn unknown_pane_kinds_drop_only_those_panes() {
    let dir = std::env::temp_dir().join(format!("gentle-ws-unknown-{}", std::process::id()));
    let path = dir.join("workspaces.json");
    std::fs::create_dir_all(&dir).unwrap();
    let mut json = serde_json::to_value(sample()).unwrap();
    // Workspace 1: the file pane (second of the inner split) becomes unknown.
    json["workspaces"][1]["tabs"][0]["layout"]["split"]["second"]["split"]["second"]["leaf"]["kind"] =
        "from_a_newer_build".into();
    // Workspace 0: its only tab is unknown and goes; a second tab stays.
    json["workspaces"][0]["tabs"][0]["layout"]["leaf"]["kind"] = "from_a_newer_build".into();
    let kept = serde_json::to_value(&sample().workspaces[0].tabs[0]).unwrap();
    json["workspaces"][0]["tabs"]
        .as_array_mut()
        .unwrap()
        .push(kept);
    json["workspaces"][0]["active_tab"] = 1.into();
    std::fs::write(&path, json.to_string()).unwrap();

    let state = load_from(&path).expect("loads despite the unknown panes");
    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.workspaces[0].tabs.len(), 1);
    assert_eq!(state.workspaces[0].active_tab, 0);
    let tab = &state.workspaces[1].tabs[0];
    let kinds: Vec<PaneKind> = tab.layout.leaves().iter().map(|p| p.kind).collect();
    assert_eq!(kinds, [PaneKind::Agent, PaneKind::Terminal]);
    // The focused pane was the dropped one: focus falls back to the first.
    assert_eq!(tab.focused, 0);
    assert!(!dir.join("workspaces.json.unreadable").exists());
    let _ = std::fs::remove_dir_all(dir);
}

/// A file that doesn't read at all is kept aside before the next save
/// replaces it.
#[test]
fn an_unreadable_file_is_copied_aside() {
    let dir = std::env::temp_dir().join(format!("gentle-ws-unreadable-{}", std::process::id()));
    let path = dir.join("workspaces.json");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(&path, "{ not json").unwrap();
    assert_eq!(load_from(&path), None);
    assert_eq!(
        std::fs::read_to_string(dir.join("workspaces.json.unreadable")).unwrap(),
        "{ not json"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_folder_reached_another_way_keys_the_same_workspace() {
    let base = std::env::temp_dir().join(format!("ws-key-test-{}", std::process::id()));
    std::fs::create_dir_all(base.join("a")).unwrap();
    let canonical = dunce::canonicalize(base.join("a")).unwrap();
    // The explorer builds `dir.join(name)`; `gsd` passes a canonical path.
    assert_eq!(
        super::root_key(base.join("a").join("..").join("a")),
        canonical
    );
    assert_eq!(super::root_key(canonical.clone()), canonical);
    // A folder that can't be resolved keeps its path.
    let missing = base.join("missing");
    assert_eq!(super::root_key(missing.clone()), missing);
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn a_workspace_saved_with_a_non_canonical_root_is_still_found() {
    let base = std::env::temp_dir().join(format!("ws-find-test-{}", std::process::id()));
    std::fs::create_dir_all(base.join("a")).unwrap();
    std::fs::create_dir_all(base.join("b")).unwrap();
    // Saved before roots were canonical: `a/../a`.
    let roots = [base.join("b"), base.join("a").join("..").join("a")];
    let canonical = dunce::canonicalize(base.join("a")).unwrap();
    assert_eq!(super::find_root(roots.iter(), &canonical), Some(1));
    assert_eq!(super::find_root(roots.iter(), &base.join("missing")), None);
    std::fs::remove_dir_all(&base).unwrap();
}

/// A workspace a build before #199 saved inside gentle-ai's managed install
/// comes back at the profile, with its panes; a folder that is merely missing
/// elsewhere stays, to say so. Windows paths, compared as Windows does.
#[test]
fn folders_saved_inside_the_managed_install_come_back_at_the_profile() {
    let install = PathBuf::from(r"C:\Users\devel\AppData\Local\gentle-shell\install");
    let profile = PathBuf::from(r"C:\Users\devel");
    let housed = PathBuf::from(
        r"C:\Users\devel\AppData\Local\gentle-shell\install\home\AppData\Local\Programs\Gentle Shell",
    );
    let gone = PathBuf::from(r"C:\Users\devel\projects\gone");
    let installer = PathBuf::from(r"C:\Users\devel\AppData\Local\gentle-shell\installer");
    let mut state = sample();
    state.workspaces[0].root = housed.clone();
    state.workspaces[1].root = gone.clone();
    let mut folders = [housed.clone(), gone.clone(), installer.clone()].into_iter();
    for tab in &mut state.workspaces[1].tabs {
        tab.layout
            .for_each_leaf_mut(&mut |pane| pane.cwd = folders.next().unwrap());
    }
    state.recent_folders = vec![
        PathBuf::from(r"c:\users\devel\appdata\local\gentle-shell\install\home"),
        gone.clone(),
    ];

    super::heal_installed_roots(&mut state, &install, &profile, true);

    assert_eq!(state.workspaces[0].root, profile);
    assert_eq!(state.workspaces[1].root, gone);
    let cwds: Vec<PathBuf> = state.workspaces[1].tabs[0]
        .layout
        .leaves()
        .into_iter()
        .map(|pane| pane.cwd)
        .collect();
    assert_eq!(cwds, [profile, gone.clone(), installer]);
    assert_eq!(state.recent_folders, [gone]);
}

/// A tab's stamps round-trip; a tab without them (an older file, or never
/// stamped) writes none and loads unset.
#[test]
fn tab_stamps_round_trip_and_are_optional() {
    let mut state = sample();
    state.workspaces[0].tabs[0].stamps = TabStamps {
        opened: 5,
        active: 9,
    };
    let json = serde_json::to_value(&state).unwrap();
    assert_eq!(
        json["workspaces"][0]["tabs"][0]["stamps"],
        serde_json::json!({"opened": 5, "active": 9})
    );
    assert!(json["workspaces"][1]["tabs"][0].get("stamps").is_none());
    let back: SavedState = serde_json::from_value(json).unwrap();
    assert_eq!(back.workspaces, state.workspaces);
    assert!(back.workspaces[1].tabs[0].stamps.is_unset());
}
