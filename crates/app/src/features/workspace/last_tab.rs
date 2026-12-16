//! Closing a workspace's last tab while other workspaces are open: the
//! workspace closes too or stays, as Configuration says ([`LastTabClose`],
//! `lastTabClose` in the app's `settings.json`). By default the user is
//! asked, with a way to remember the answer. The only workspace always stays.

use std::cell::Cell;

use gentle_core::workspaces::LastTabClose;
use gpui_kit::component::checkbox::Checkbox;

use super::*;
use crate::shared::language;
use crate::shared::themes;

/// The choice in force.
pub(super) struct Choice(pub(super) LastTabClose);

impl Global for Choice {}

/// Read the saved choice.
pub fn init(cx: &mut App) {
    let saved = themes::store_path()
        .and_then(|path| themes::read_key(&path, LastTabClose::SETTINGS_KEY))
        .map(|value| LastTabClose::from_json(&value))
        .unwrap_or_default();
    cx.set_global(Choice(saved));
}

pub fn choice(cx: &App) -> LastTabClose {
    cx.try_global::<Choice>()
        .map_or_else(LastTabClose::default, |choice| choice.0)
}

/// Choose and save. Written at once (a click, a small file): background
/// writes could land out of order and keep an older choice.
pub fn set_choice(choice: LastTabClose, cx: &mut App) {
    cx.set_global(Choice(choice));
    let Some(path) = themes::store_path() else {
        return;
    };
    if let Err(err) = themes::write_key(&path, LastTabClose::SETTINGS_KEY, choice.to_json()) {
        eprintln!("gentle-shell-gpui: could not save what closing the last tab does: {err}");
    }
}

/// What runs when the workspace stays, given its index by then.
type Keep = Rc<dyn Fn(&mut Workspace, usize, &mut Window, &mut Context<Workspace>)>;

impl Workspace {
    /// Workspace `space` just lost its last tab. With other workspaces open
    /// it closes too or stays, as chosen (asking by default); `keep` runs
    /// when it stays.
    pub(super) fn after_last_tab(
        &mut self,
        space: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
        keep: impl Fn(&mut Self, usize, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.spaces.len() < 2 {
            keep(self, space, window, cx);
            return;
        }
        match choice(cx) {
            LastTabClose::KeepOpen => keep(self, space, window, cx),
            LastTabClose::CloseWorkspace => self.close_emptied_workspace(space, window, cx),
            LastTabClose::Ask => self.ask_close_workspace(space, Rc::new(keep), window, cx),
        }
    }

    fn close_emptied_workspace(
        &mut self,
        space: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The tab's "click to reopen" notice would now bring back an older
        // close: the workspace's own closes go with it.
        window.remove_notification::<closed::Closed>(cx);
        self.delete_workspace(space, window, cx);
    }

    /// "Close the workspace too?": Close workspace, or Keep it open (also
    /// Esc), and Don't ask again to remember the answer.
    fn ask_close_workspace(
        &mut self,
        space: usize,
        keep: Keep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self.spaces[space].name.clone();
        let title = format!(
            "{} \u{201c}{name}\u{201d}{}",
            language::text(cx, "workspace.last_tab.title.prefix"),
            language::text(cx, "workspace.last_tab.title.suffix")
        );
        let shows = self
            .previous_workspace(space)
            .filter(|_| space == self.current)
            .map(|previous| {
                format!(
                    " {} \u{201c}{}\u{201d}.",
                    language::text(cx, "workspace.last_tab.shows.prefix"),
                    self.spaces[previous].name
                )
            })
            .unwrap_or_default();
        let description = format!(
            "{}{shows} {}",
            language::text(cx, "workspace.last_tab.that_was"),
            language::text(cx, "workspace.last_tab.on_disk")
        );
        let remember = Rc::new(Cell::new(false));
        let this = cx.entity().downgrade();
        // The dialog gives the keyboard back to what held it when it opened,
        // here the emptied workspace's root, which an answer may leave
        // untracked (another workspace shown) and so out of every shortcut
        // (#830). Both answers focus what they show instead, so it opens
        // with nothing to restore.
        window.blur(cx);
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let (close, kept, keep) = (this.clone(), this.clone(), keep.clone());
            let (close_name, kept_name) = (name.clone(), name.clone());
            let (tick, close_remember, kept_remember) =
                (remember.clone(), remember.clone(), remember.clone());
            alert
                .title(title.clone())
                .description(description.clone())
                .child(
                    div().pt_2().child(
                        Checkbox::new("close-workspace-remember")
                            .small()
                            .checked(remember.get())
                            .label(language::text(cx, "workspace.last_tab.remember"))
                            .on_click(move |checked: &bool, window, _| {
                                tick.set(*checked);
                                window.refresh();
                            }),
                    ),
                )
                .ok_text(language::text(
                    cx,
                    "settings.general.workspaces.choice_close_workspace",
                ))
                .cancel_text(language::text(
                    cx,
                    "settings.general.workspaces.choice_keep_open",
                ))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    if close_remember.get() {
                        set_choice(LastTabClose::CloseWorkspace, cx);
                    }
                    let _ = close.update(cx, |this, cx| {
                        // Only while it is still there, still empty and not
                        // the last one: the dialog may have stayed open.
                        if let Some(space) = this.workspace_named(&close_name)
                            && this.spaces[space].tabs.is_empty()
                            && this.spaces.len() > 1
                        {
                            this.close_emptied_workspace(space, window, cx);
                        }
                        this.focus_active(window, cx);
                    });
                    true
                })
                .on_cancel(move |_, window, cx| {
                    if kept_remember.get() {
                        set_choice(LastTabClose::KeepOpen, cx);
                    }
                    let keep = keep.clone();
                    let _ = kept.update(cx, |this, cx| {
                        if let Some(space) = this.workspace_named(&kept_name) {
                            keep(this, space, window, cx);
                        }
                        this.focus_active(window, cx);
                    });
                    true
                })
        });
    }

    /// Workspace names are unique: they find one again after its index moved.
    fn workspace_named(&self, name: &str) -> Option<usize> {
        self.spaces.iter().position(|space| space.name == name)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::rc::Rc;
    use std::time::Duration;

    use gentle_core::keymap::DEFAULT_LEADER;
    use gentle_core::workspaces::LastTabClose;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::{
        AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
        KeyBinding, Render, Styled as _, TestAppContext, VisualTestContext, Window, div,
    };

    use super::super::{
        PaneFactories, PaneItem, PaneKind, Space, Workspace, leader,
        render::tests::drawn_workspaces, tab_panel::tests::space_with,
    };
    use super::Choice;

    /// A tab's pane whose element tracks its focus handle, as a real pane's
    /// view does (the harness's inert one renders no focusable element).
    struct Pane(FocusHandle);

    impl Render for Pane {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().track_focus(&self.0)
        }
    }

    pub(in crate::features::workspace) fn tracked_panes(cx: &mut VisualTestContext) {
        cx.update(|_, cx| {
            cx.set_global(PaneFactories {
                terminal: Some(Rc::new(|_, _, cx| {
                    let focus = cx.focus_handle();
                    PaneItem {
                        kind: PaneKind::Terminal,
                        view: cx.new(|_| Pane(focus.clone())).into(),
                        focus,
                        title: Rc::new(|_| "Terminal".into()),
                        unsaved: None,
                    }
                })),
                ..Default::default()
            });
        });
    }

    /// The leader keys bound the way the app binds them (`leader_bindings`,
    /// with no context, so they start from whatever has the keyboard) and the
    /// workspace's keystroke interceptor, which a real window installs.
    fn bind_leader(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            let bindings: Vec<KeyBinding> = crate::app::leader_bindings(DEFAULT_LEADER)
                .into_iter()
                .map(|(keys, action)| {
                    KeyBinding::load(&keys, action.boxed_clone(), None, false, None, cx).unwrap()
                })
                .collect();
            cx.bind_keys(bindings);
            workspace.update(cx, |_, cx| {
                leader::watch_leader_keys(cx.weak_entity(), cx).detach();
            });
            window.activate_window();
        });
        cx.run_until_parked();
    }

    fn custom_leader_workspace(cx: &mut TestAppContext) -> (Entity<Workspace>, VisualTestContext) {
        let (workspace, mut cx) = drawn_workspaces(
            cx,
            vec![space_with("A", &[]), space_with("B", &[])],
            0,
            1000.,
            1.,
        );
        tracked_panes(&mut cx);
        cx.update(|window, cx| {
            cx.set_global(crate::features::session::InertTestBackend(Default::default()));
            crate::shared::vim_keys::set_for_test(true, cx);
            let keys = gentle_core::keymap::parse(
                r#"{"leader":"ctrl-a","bindings":[{"keys":"ctrl-a","action":null,"context":"Input"}]}"#,
            );
            crate::app::bind_keys_from(keys, cx);
            workspace.update(cx, |ws, cx| {
                leader::watch_leader_keys(cx.weak_entity(), cx).detach();
                ws.focus_active(window, cx);
            });
            window.activate_window();
        });
        cx.run_until_parked();
        (workspace, cx)
    }

    fn choose_tab(
        workspace: &Entity<Workspace>,
        cx: &mut VisualTestContext,
        key: &str,
        expected: PaneKind,
    ) {
        assert_eq!(tabs_shown(workspace, cx), 0);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_keystrokes("ctrl-a");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            assert!(workspace.read(cx).which_key_hint(cx).is_some());
        });
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let ws = workspace.read(cx);
            assert!(ws.leader.is_none());
            assert_eq!(ws.space().unwrap().tabs.len(), 1, "ctrl-a {key}");
            assert_eq!(ws.panes[&ws.focused_pane().unwrap()].item.kind, expected);
        });
    }

    #[gpui_kit::test]
    fn custom_leader_opens_tabs_in_an_empty_workspace(cx: &mut TestAppContext) {
        let (workspace, mut cx) = custom_leader_workspace(cx);
        choose_tab(&workspace, &mut cx, "t", PaneKind::Terminal);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| ws.switch_workspace(1, window, cx));
        });
        choose_tab(&workspace, &mut cx, "c", PaneKind::Agent);
    }

    fn focus_name_field(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
        use super::super::menu::WorkspaceMenuSource;

        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.start_workspace_rename(0, WorkspaceMenuSource::Chip, window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            assert!(window.context_stack().iter().any(|c| c.contains("Input")));
        });
    }

    #[gpui_kit::test]
    fn custom_leader_from_an_empty_workspace_name_field(cx: &mut TestAppContext) {
        let (workspace, mut cx) = custom_leader_workspace(cx);
        focus_name_field(&workspace, &mut cx);
        choose_tab(&workspace, &mut cx, "t", PaneKind::Terminal);
    }

    #[gpui_kit::test]
    fn custom_leader_from_an_empty_workspace_name_after_last_close(cx: &mut TestAppContext) {
        let (workspace, mut cx) = custom_leader_workspace(cx);
        choose_tab(&workspace, &mut cx, "t", PaneKind::Terminal);
        cx.update(|window, cx| {
            cx.set_global(Choice(LastTabClose::KeepOpen));
            workspace.update(cx, |ws, cx| {
                ws.close_tab_by_id(ws.tab().unwrap().id, window, cx);
            });
        });
        focus_name_field(&workspace, &mut cx);
        choose_tab(&workspace, &mut cx, "c", PaneKind::Agent);
    }

    fn tabs_shown(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> usize {
        workspace.read_with(cx, |ws: &Workspace, _: &gpui_kit::App| {
            ws.space().map_or(0, |space| space.tabs.len())
        })
    }

    /// The leader and its key (`t`, a new terminal tab) open one more tab in
    /// the shown workspace.
    fn leader_opens_a_tab(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
        let before = tabs_shown(workspace, cx);
        cx.simulate_keystrokes(&format!("{DEFAULT_LEADER} t"));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert_eq!(
            tabs_shown(workspace, cx),
            before + 1,
            "the leader's choice must open its tab in the shown workspace"
        );
    }

    /// The handle that should hold the keyboard: the shown tab's focused
    /// pane, or the workspace's root when the shown workspace is empty.
    fn expected_focus(ws: &Workspace) -> gpui_kit::FocusHandle {
        ws.focused_pane()
            .and_then(|id| ws.panes.get(&id))
            .map_or_else(|| ws.focus.clone(), |pane| pane.item.focus.clone())
    }

    /// Closes tab 1, the only one of the shown workspace (the first of
    /// `spaces`), answers "Close the workspace too?" with `key`, and waits
    /// out the dialog's exit.
    fn answer_last_tab_dialog(
        cx: &mut TestAppContext,
        spaces: Vec<Space>,
        key: &str,
    ) -> (Entity<Workspace>, VisualTestContext) {
        let (workspace, mut cx) = drawn_workspaces(cx, spaces, 0, 1000., 1.);
        tracked_panes(&mut cx);
        bind_leader(&workspace, &mut cx);
        cx.update(|window, cx| {
            cx.set_global(Choice(LastTabClose::Ask));
            workspace.update(cx, |ws, cx| {
                ws.activate(0, window, cx);
                ws.focus_active(window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            workspace.update(cx, |ws, cx| ws.close_tab_by_id(1, window, cx));
            assert!(window.has_active_dialog(cx));
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            assert!(!window.has_active_dialog(cx));
        });
        (workspace, cx)
    }

    /// A is emptied with A=[1] shown and B=[2] next.
    fn two_workspaces() -> Vec<Space> {
        vec![space_with("A", &[1]), space_with("B", &[2])]
    }

    /// #830: keeping the emptied workspace leaves the keyboard on its root,
    /// so the workspace's shortcuts still answer without a click.
    #[gpui_kit::test]
    fn keeping_the_workspace_returns_the_keyboard_to_it(cx: &mut TestAppContext) {
        let (workspace, mut cx) = answer_last_tab_dialog(cx, two_workspaces(), "escape");
        cx.update(|window, cx| {
            let ws = workspace.read(cx);
            assert_eq!(ws.spaces.len(), 2, "Keep open keeps the workspace");
            assert!(ws.spaces[0].tabs.is_empty());
            assert_eq!(window.focused(cx), Some(expected_focus(ws)));
        });
    }

    /// #830: closing the workspace hands the keyboard to the one shown next.
    #[gpui_kit::test]
    fn closing_the_workspace_gives_the_keyboard_to_the_next_one(cx: &mut TestAppContext) {
        let (workspace, mut cx) = answer_last_tab_dialog(cx, two_workspaces(), "enter");
        cx.update(|window, cx| {
            let ws = workspace.read(cx);
            assert_eq!(ws.spaces.len(), 1, "Close workspace closes it");
            assert_eq!(ws.space().unwrap().name, "B");
            assert_eq!(window.focused(cx), Some(expected_focus(ws)));
        });
    }

    /// #830: the emptied workspace kept open answers the leader.
    #[gpui_kit::test]
    fn the_leader_works_in_the_workspace_kept_open(cx: &mut TestAppContext) {
        let (workspace, mut cx) = answer_last_tab_dialog(cx, two_workspaces(), "escape");
        cx.update(|_, cx| assert!(workspace.read(cx).spaces[0].tabs.is_empty()));
        leader_opens_a_tab(&workspace, &mut cx);
    }

    /// #830: the workspace shown after closing the emptied one answers it too.
    #[gpui_kit::test]
    fn the_leader_works_in_the_workspace_shown_after_closing_it(cx: &mut TestAppContext) {
        let (workspace, mut cx) = answer_last_tab_dialog(cx, two_workspaces(), "enter");
        cx.update(|_, cx| assert_eq!(workspace.read(cx).space().unwrap().name, "B"));
        leader_opens_a_tab(&workspace, &mut cx);
    }

    /// #830: "Close workspace" may land on one with no tabs of its own, which
    /// must answer the leader just the same.
    #[gpui_kit::test]
    fn the_leader_works_in_an_empty_workspace_shown_after_closing_it(cx: &mut TestAppContext) {
        let (workspace, mut cx) = answer_last_tab_dialog(
            cx,
            vec![space_with("A", &[1]), space_with("B", &[])],
            "enter",
        );
        cx.update(|_, cx| {
            let ws = workspace.read(cx);
            assert_eq!(ws.spaces.len(), 1, "Close workspace closes it");
            assert_eq!(ws.space().unwrap().name, "B");
            assert!(ws.space().unwrap().tabs.is_empty(), "B has no tabs");
        });
        leader_opens_a_tab(&workspace, &mut cx);
    }

    /// #830: in an empty workspace the guide still parks the keyboard, shows
    /// its keys, and Esc gives the keyboard back to the workspace's root.
    #[gpui_kit::test]
    fn the_leader_guide_parks_and_cancels_in_an_empty_workspace(cx: &mut TestAppContext) {
        let (workspace, mut cx) = drawn_workspaces(cx, vec![space_with("A", &[])], 0, 1000., 1.);
        bind_leader(&workspace, &mut cx);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| ws.focus_active(window, cx));
            let _ = window.draw(cx);
        });
        cx.simulate_keystrokes(DEFAULT_LEADER);
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let ws = workspace.read(cx);
            assert!(ws.leader.is_some(), "the guide is on");
            assert!(ws.pane_mode_focus.is_focused(window), "keyboard parked");
            assert!(ws.which_key_hint(cx).is_some(), "the guide shows its keys");
        });
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let ws = workspace.read(cx);
            assert!(ws.leader.is_none(), "Esc ends the guide");
            assert!(
                ws.focus.is_focused(window),
                "the root has the keyboard back"
            );
        });
        leader_opens_a_tab(&workspace, &mut cx);
    }

    /// #830: an emptied workspace with no dialog at all (the only one) still
    /// answers the leader: nothing took the keyboard away from it.
    #[gpui_kit::test]
    fn the_leader_works_in_a_workspace_emptied_without_a_dialog(cx: &mut TestAppContext) {
        let (workspace, mut cx) = drawn_workspaces(cx, vec![space_with("A", &[1])], 0, 1000., 1.);
        tracked_panes(&mut cx);
        bind_leader(&workspace, &mut cx);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.activate(0, window, cx);
                ws.focus_active(window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            workspace.update(cx, |ws, cx| ws.close_tab_by_id(1, window, cx));
            assert!(
                workspace.read(cx).space().unwrap().tabs.is_empty(),
                "the only tab is gone"
            );
            assert!(!window.has_active_dialog(cx), "the only workspace stays");
        });
        cx.run_until_parked();
        leader_opens_a_tab(&workspace, &mut cx);
    }
}
