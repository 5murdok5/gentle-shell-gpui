//! "Continue last session": resume the newest saved conversation of a
//! workspace's folder that no agent tab of the window already shows.

use super::*;
use crate::features::sessions::{newest_unopened, project_sessions, resolved_open_paths};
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
        let Some((id, root)) = self
            .spaces
            .get(index)
            .map(|space| (space.id, space.root.clone()))
        else {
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
        let open_snapshot: Vec<PathBuf> = self
            .open_conversations(cx)
            .into_iter()
            .map(|tab| tab.file)
            .collect();
        let agent = pi_rpc::resolve_homes().agent;
        cx.spawn_in(window, async move |this, cx| {
            let (sessions, resolved, backend) = cx
                .background_executor()
                .spawn(async move {
                    let (sessions, backend) = project_sessions(&agent, &root);
                    let resolved = resolved_open_paths(&open_snapshot, &backend);
                    (sessions, resolved, backend)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                // The workspace may have moved, been renamed or removed since
                // the lookup began: resolve it by its runtime identity.
                let Some(index) = this.spaces.iter().position(|space| space.id == id) else {
                    return;
                };
                // Another continuation may have opened the candidate meanwhile:
                // choose again against the tabs open now, right before opening.
                // No filesystem call here: tabs in `resolved` use their
                // resolved file, tabs added since their pure lexical identity.
                // Accepted trade-off: a tab opened during the listing under a
                // symlinked spelling of a session file isn't matched to it,
                // rather than resolving that path on the UI thread.
                let open: Vec<PathBuf> = this
                    .open_conversations(cx)
                    .into_iter()
                    .map(|tab| tab.file)
                    .collect();
                match newest_unopened(&sessions, &open, &resolved, &backend) {
                    Some(session) => this.open_continued_session(index, session, window, cx),
                    None => this.notice_no_session(window, cx),
                }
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

    /// Open `session` as a new agent tab of workspace `index`.
    fn open_continued_session(
        &mut self,
        index: usize,
        session: gentle_core::sessions::SessionSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if index != self.current {
            self.switch_workspace(index, window, cx);
        }
        let Some(space) = self.spaces.get_mut(index) else {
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
