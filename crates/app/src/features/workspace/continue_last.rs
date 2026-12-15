//! "Continue last session": resume the newest saved conversation of a
//! workspace's folder that no agent tab of the window already shows.

use super::*;
use crate::features::sessions::last_unopened_session;
use crate::shared::language;

impl Workspace {
    /// Continue the last session of the shown workspace (palette command).
    pub(super) fn continue_last_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.continue_last_session_in(self.current, window, cx);
    }

    /// Continue the last session of workspace `index`: its newest saved
    /// session not already open in a tab of this window, opened in a new agent
    /// tab there. Says so and changes nothing when none is left.
    pub(super) fn continue_last_session_in(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.spaces.get(index).map(|space| space.root.clone()) else {
            self.notice_no_session(window, cx);
            return;
        };
        // Like Sessions, a tab following another machine's session reads that
        // machine's conversations, never this computer's files.
        if let Some(reason) = self
            .space_active_session(index)
            .and_then(|session| self.remote_refusal(Some(&session), cx))
        {
            window.push_notification(Notification::info(reason), cx);
            return;
        }
        let open: Vec<PathBuf> = self
            .open_conversations(cx)
            .into_iter()
            .map(|tab| tab.file)
            .collect();
        let agent = pi_rpc::resolve_homes().agent;
        cx.spawn_in(window, async move |this, cx| {
            let listing_root = root.clone();
            let session = cx
                .background_executor()
                .spawn(async move { last_unopened_session(&agent, &listing_root, &open) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match session {
                Some(session) => this.open_continued_session(index, &root, session, window, cx),
                None => this.notice_no_session(window, cx),
            });
        })
        .detach();
    }

    fn notice_no_session(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.push_notification(
            Notification::info(language::text(cx, "workspace.continue_last_session.none")),
            cx,
        );
    }

    /// The agent the workspace's tabs act on, as `active_session` does for
    /// the shown workspace.
    fn space_active_session(&self, index: usize) -> Option<Entity<SessionView>> {
        let space = self.spaces.get(index)?;
        let session = |id: &PaneId| self.panes.get(id).and_then(|p| p.session.clone());
        let shown = space.tabs.get(space.active)?;
        shown
            .focused()
            .and_then(|id| session(&id))
            .or_else(|| shown.leaves().iter().find_map(session))
            .or_else(|| {
                space
                    .tabs
                    .iter()
                    .flat_map(|tab| tab.leaves())
                    .find_map(|id| session(&id))
            })
    }

    /// The workspace moved or was removed while its sessions were listed:
    /// find it by root, else do nothing.
    fn open_continued_session(
        &mut self,
        index: usize,
        root: &Path,
        session: gentle_core::sessions::SessionSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self
            .spaces
            .get(index)
            .filter(|space| space.root == root)
            .map(|_| index)
            .or_else(|| {
                workspaces::find_root(
                    self.spaces.iter().map(|space| &space.root),
                    &workspaces::root_key(root.to_path_buf()),
                )
            });
        let Some(target) = target else {
            return;
        };
        if target != self.current {
            self.switch_workspace(target, window, cx);
        }
        let Some(space) = self.spaces.get_mut(target) else {
            return;
        };
        space.sidebar_expanded = true;
        let root = space.root.clone();
        let cwd = if session.cwd.as_os_str().is_empty() {
            root
        } else {
            session.cwd
        };
        self.open_tab(PaneKind::Agent, cwd, None, Some(session.path), window, cx);
        self.schedule_save(cx);
        cx.notify();
    }
}
