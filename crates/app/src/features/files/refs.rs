//! The sidebar's Branches tab, after Tern: a filter over the repository's
//! branches, remotes, tags, stashes, other worktrees and submodules, with
//! HEAD's branch, upstream and ahead/behind counts pinned at the bottom.

use crate::shared::button::ActionButton;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::features::git::{self, Folder, RefEntry, RefsSnapshot, StashAction, Worktree};
use crate::features::workspace::Workspace;
use crate::shared::{language, ui};

const POLL: Duration = Duration::from_secs(5);
const ROW_HEIGHT: f32 = 26.;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefsEvent {
    /// HEAD or the refs changed (checkout, stash pop, …).
    Changed,
    /// Open an agent tab in this worktree's folder (on another machine, a
    /// session there).
    OpenAgent(Folder),
    /// Show this repository's Git pane.
    OpenHistory(Folder),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Section {
    Branches,
    Remotes,
    Tags,
    Stashes,
    Worktrees,
    Submodules,
}

impl Section {
    fn label(self, cx: &App) -> String {
        language::text(
            cx,
            match self {
                Self::Branches => "files.refs.section.branches",
                Self::Remotes => "files.refs.section.remotes",
                Self::Tags => "files.refs.section.tags",
                Self::Stashes => "files.refs.section.stashes",
                Self::Worktrees => "files.refs.section.worktrees",
                Self::Submodules => "files.refs.section.submodules",
            },
        )
    }
}

#[derive(Clone, PartialEq)]
struct Repo {
    toplevel: Folder,
    refs: RefsSnapshot,
}

/// One row of the virtualized list, [`ROW_HEIGHT`] tall: a section header,
/// a ref by its index in the snapshot's list for that section, or the offer
/// to start a worktree on the branch the filter names.
#[derive(Clone, Copy)]
enum Line {
    Header {
        section: Section,
        count: usize,
        collapsed: bool,
    },
    Ref(Section, usize),
    NewWorktree,
}

/// Indices of the `items` that pass `hit`.
fn matching<T>(items: &[T], hit: impl Fn(&T) -> bool) -> Vec<usize> {
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| hit(item))
        .map(|(i, _)| i)
        .collect()
}

pub struct RefsView {
    root: PathBuf,
    /// `None` until the first read, `Some(None)` outside a git work tree.
    repo: Option<Option<Repo>>,
    /// The work tree shown once the sidebar picked it from the focused tab
    /// ([`Self::show_worktree`]); until then the root's, found by the first
    /// read. Another machine's for a tab following one of its sessions.
    worktree: Option<Folder>,
    filter: Entity<InputState>,
    collapsed: HashSet<Section>,
    /// The list's rows, rebuilt when the refs, filter or collapsed sections change.
    lines: Rc<Vec<Line>>,
    /// [`Self::show_stashes`] asked: scroll to the Stashes header once listed.
    reveal_stashes: bool,
    scroll: UniformListScrollHandle,
    busy: bool,
    error: Option<String>,
    visible: bool,
    /// The window's workspace, for the tabs working in a worktree about to
    /// be removed ([`Self::set_workspace`]).
    workspace: Option<WeakEntity<Workspace>>,
    _poll: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<RefsEvent> for RefsView {}
impl EventEmitter<super::GitRan> for RefsView {}

impl RefsView {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(language::text(cx, "files.refs.filter_placeholder"))
        });
        let subscriptions = vec![
            cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.relayout(cx);
                    cx.notify();
                }
            }),
            // A language chosen later: the filter keeps the prompt it was made
            // with until it is given the new one.
            cx.observe_global_in::<language::InterfaceLanguage>(window, |this, window, cx| {
                this.refresh_placeholder(window, cx)
            }),
        ];
        let mut this = Self {
            root,
            repo: None,
            worktree: None,
            filter,
            collapsed: HashSet::new(),
            lines: Rc::new(Vec::new()),
            reveal_stashes: false,
            scroll: UniformListScrollHandle::new(),
            busy: false,
            error: None,
            visible: true,
            workspace: None,
            _poll: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this._poll = cx.spawn_in(window, async move |this, cx| {
            loop {
                let Ok(due) = this.update_in(cx, |this, window, _| {
                    (this.visible && window.is_window_active()).then(|| this.refs_job())
                }) else {
                    break;
                };
                if let Some(job) = due {
                    let repo = cx.background_executor().spawn(job).await;
                    if this.update(cx, |this, cx| this.observe(repo, cx)).is_err() {
                        break;
                    }
                }
                cx.background_executor().timer(POLL).await;
                crate::shared::diagnostics::tick();
            }
        });
        this
    }

    /// A language chosen later: the filter keeps the prompt it was made with
    /// until it is given the new one.
    fn refresh_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = language::text(cx, "files.refs.filter_placeholder");
        self.filter.update(cx, |state, cx| {
            state.set_placeholder(placeholder, window, cx)
        });
        cx.notify();
    }

    /// Pause polling while hidden; showing the tab re-reads the refs.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let shown = visible && !self.visible;
        self.visible = visible;
        if shown {
            self.refresh(cx);
        }
    }

    fn snapshot(&self) -> Option<&Repo> {
        self.repo.as_ref()?.as_ref()
    }

    /// Show the work tree at `toplevel`: the root's, or another worktree of
    /// its repository the focused tab works in, or the one on another
    /// machine a tab following one of its sessions works in.
    pub fn show_worktree(&mut self, toplevel: Folder, cx: &mut Context<Self>) {
        if self.worktree.as_ref() == Some(&toplevel) {
            return;
        }
        let moved = self.snapshot().is_none_or(|repo| repo.toplevel != toplevel);
        self.worktree = Some(toplevel);
        if moved && self.visible {
            self.refresh(cx);
        }
    }

    /// The work tree shown, once one was ([`Self::show_worktree`]).
    #[cfg(all(test, unix))]
    pub fn shown_worktree(&self) -> Option<&Folder> {
        self.worktree.as_ref()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let job = self.refs_job();
        cx.spawn(async move |this, cx| {
            let repo = cx.background_executor().spawn(job).await;
            let _ = this.update(cx, |this, cx| this.observe(repo, cx));
        })
        .detach();
    }

    fn refs_job(&self) -> impl Future<Output = Option<Repo>> + Send + 'static + use<> {
        let root = self.root.clone();
        let known = self
            .worktree
            .clone()
            .or_else(|| self.snapshot().map(|repo| repo.toplevel.clone()));
        async move {
            let toplevel = known.or_else(|| git::toplevel(&Folder::here(&root)))?;
            let refs = git::refs_snapshot(&toplevel)?;
            Some(Repo { toplevel, refs })
        }
    }

    /// Refs re-read outside an operation (the poll, showing the tab): when
    /// they moved, the last operation's error describes a state that is gone.
    /// Unchanged refs keep it, so a real failure does not vanish on its own.
    fn observe(&mut self, repo: Option<Repo>, cx: &mut Context<Self>) {
        if self.apply(repo, cx) {
            self.error = None;
        }
    }

    /// Adopt a snapshot; whether it differed from the one shown. A read of
    /// a work tree no longer shown ([`Self::show_worktree`]) is dropped.
    fn apply(&mut self, repo: Option<Repo>, cx: &mut Context<Self>) -> bool {
        if self.repo.as_ref() == Some(&repo)
            || repo.as_ref().is_some_and(|repo| {
                self.worktree
                    .as_ref()
                    .is_some_and(|shown| *shown != repo.toplevel)
            })
        {
            return false;
        }
        let first = self.repo.is_none();
        self.repo = Some(repo);
        self.relayout(cx);
        if !first {
            cx.emit(RefsEvent::Changed);
        }
        cx.notify();
        true
    }

    /// Rebuild the flat row model: each section with a match gets a header
    /// (with its match count) and, unless collapsed, its matching refs;
    /// Stashes keeps its header with no stashes and no filter. A filter that
    /// could be a new branch's name first offers a worktree on it.
    fn relayout(&mut self, cx: &App) {
        let mut lines = Vec::new();
        if let Some(repo) = self.snapshot() {
            let typed = self.filter.read(cx).value();
            let typed = typed.trim();
            let query = typed.to_lowercase();
            let hit = |text: &str| query.is_empty() || text.to_lowercase().contains(&query);
            let refs = &repo.refs;
            if could_be_branch(typed) && !refs.branches.iter().any(|b| b.name == typed) {
                lines.push(Line::NewWorktree);
            }
            let sections = [
                (
                    Section::Branches,
                    matching(&refs.branches, |b| hit(&b.name)),
                ),
                (Section::Remotes, matching(&refs.remotes, |r| hit(&r.name))),
                (Section::Tags, matching(&refs.tags, |t| hit(&t.name))),
                (
                    Section::Stashes,
                    matching(&refs.stashes, |s| hit(&s.message) || hit(&s.name)),
                ),
                (
                    Section::Worktrees,
                    matching(&refs.worktrees, |w| {
                        hit(&w.path.to_string_lossy()) || w.branch.as_deref().is_some_and(hit)
                    }),
                ),
                (
                    Section::Submodules,
                    matching(&refs.submodules, |s| hit(&s.path)),
                ),
            ];
            for (section, items) in sections {
                // Stashes stays with its zero while nothing is filtered, so
                // it doesn't vanish after the last pop or drop.
                let keep_empty = section == Section::Stashes && query.is_empty();
                if items.is_empty() && !keep_empty {
                    continue;
                }
                let collapsed = self.collapsed.contains(&section);
                lines.push(Line::Header {
                    section,
                    count: items.len(),
                    collapsed,
                });
                if !collapsed {
                    lines.extend(items.into_iter().map(|ix| Line::Ref(section, ix)));
                }
            }
        }
        if self.reveal_stashes && self.snapshot().is_some() {
            self.reveal_stashes = false;
            let header = lines.iter().position(|line| {
                matches!(
                    line,
                    Line::Header {
                        section: Section::Stashes,
                        ..
                    }
                )
            });
            if let Some(ix) = header {
                self.scroll.scroll_to_item(ix, ScrollStrategy::Top);
            }
        }
        self.lines = Rc::new(lines);
    }

    /// Show every stash: clear a filter that would hide some, unfold the
    /// Stashes section and scroll to it (once the refs are read).
    pub fn show_stashes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.filter.read(cx).value().trim().is_empty() {
            self.filter
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        self.collapsed.remove(&Section::Stashes);
        self.reveal_stashes = true;
        self.relayout(cx);
        cx.notify();
    }

    /// Run a git operation in the background, then re-read the refs.
    fn git_op(
        &mut self,
        job: impl FnOnce(&Folder) -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.git_op_then_open(move |top| job(top).map(|()| None), cx);
    }

    /// [`Self::git_op`] for an operation that may yield a folder (a new
    /// worktree) to open an agent tab in once it succeeds.
    fn git_op_then_open(
        &mut self,
        job: impl FnOnce(&Folder) -> Result<Option<Folder>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(toplevel) = self.snapshot().map(|repo| repo.toplevel.clone()) else {
            return;
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let ran = toplevel.clone();
        cx.spawn(async move |this, cx| {
            let (result, repo) = cx
                .background_executor()
                .spawn(async move {
                    let result = job(&toplevel);
                    let repo = git::refs_snapshot(&toplevel).map(|refs| Repo { toplevel, refs });
                    (result, repo)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(open) => {
                        if let Some(folder) = open {
                            cx.emit(RefsEvent::OpenAgent(folder));
                        }
                    }
                    Err(error) => this.error = Some(error),
                }
                this.apply(repo, cx);
                cx.emit(super::GitRan(ran));
                cx.notify();
            });
        })
        .detach();
    }

    /// A worktree for `branch`, then an agent tab in it; `new` creates the
    /// branch from HEAD. Clears the filter that named a new branch.
    fn new_worktree(
        &mut self,
        branch: String,
        new: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if new {
            self.filter
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        self.git_op_then_open(
            move |top| git::add_worktree(top, &branch, new).map(|folder| Some(top.at(folder))),
            cx,
        );
    }

    /// An agent tab in a worktree's folder; a folder that is gone opens
    /// nothing and says so instead.
    fn open_worktree(&mut self, tree: &Worktree, cx: &mut Context<Self>) {
        if !tree.missing {
            if let Some(repo) = self.snapshot() {
                cx.emit(RefsEvent::OpenAgent(repo.toplevel.at(&tree.path)));
            }
            return;
        }
        let next = language::text(
            cx,
            if tree.locked.is_some() {
                "files.refs.missing_next_locked"
            } else {
                "files.refs.missing_next"
            },
        );
        self.error = Some(format!(
            "{} {} {} {next}",
            language::text(cx, "files.refs.no_agent_tab_prefix"),
            tree.path.display(),
            language::text(cx, "files.refs.is_missing"),
        ));
        cx.notify();
    }

    /// Say `why` something asked from the list didn't happen.
    pub fn show_error(&mut self, why: String, cx: &mut Context<Self>) {
        self.error = Some(why);
        cx.notify();
    }

    /// The workspace whose tabs a removed worktree's folder takes along.
    pub fn set_workspace(&mut self, workspace: WeakEntity<Workspace>) {
        self.workspace = Some(workspace);
    }

    /// Ask before removing the worktree at `path`, saying what its folder
    /// holds (what makes git refuse, the ignored files that go with it) and
    /// which open tabs work in it. On Remove those tabs close first, asking
    /// as any close does about agents at work; cancelling that keeps the
    /// worktree.
    fn confirm_remove_worktree(
        &mut self,
        path: PathBuf,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.snapshot().map(|repo| repo.toplevel.at(&path)) else {
            return;
        };
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let remote = folder.is_remote();
            let contents = cx
                .background_executor()
                .spawn(async move { git::folder_contents(&folder) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                cx.notify();
                let note = contents.map_or_else(
                    || language::text(cx, "files.refs.remove_note"),
                    |contents| contents.removal_note(),
                );
                // This computer's tabs never work in another machine's
                // folder, whatever its path.
                let workspace = this.workspace.clone().filter(|_| !remote);
                let tabs = workspace
                    .as_ref()
                    .and_then(WeakEntity::upgrade)
                    .map(|workspace| workspace.read(cx).tab_titles_in_folder(&path, cx))
                    .unwrap_or_default();
                let names = tabs
                    .iter()
                    .map(|t| format!("\u{201c}{t}\u{201d}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let tabs_note = match tabs.len() {
                    0 => String::new(),
                    1 => format!(
                        " {} {names}{}",
                        language::text(cx, "files.refs.remove_tabs_one_prefix"),
                        language::text(cx, "files.refs.remove_tabs_one_suffix")
                    ),
                    n => format!(
                        " {} {n} {} {names}.",
                        language::text(cx, "files.refs.remove_tabs_other_prefix"),
                        language::text(cx, "files.refs.remove_tabs_other_suffix")
                    ),
                };
                let description = format!(
                    "{} {} {} {note}{tabs_note}",
                    language::text(cx, "files.refs.remove_why_prefix"),
                    path.display(),
                    language::text(cx, "files.refs.remove_why_middle")
                );
                let this = cx.entity().downgrade();
                let title = format!(
                    "{} \u{201c}{title}\u{201d} {}",
                    language::text(cx, "files.refs.remove_title_prefix"),
                    language::text(cx, "files.refs.remove_title_suffix")
                );
                let ok = language::text(cx, "files.refs.remove_ok");
                window.open_alert_dialog(cx, move |alert, _, _| {
                    let (this, path, workspace) = (this.clone(), path.clone(), workspace.clone());
                    alert
                        .title(title.clone())
                        .description(description.clone())
                        .ok_text(ok.clone())
                        .ok_variant(ButtonVariant::Danger)
                        .show_cancel(true)
                        .on_ok(move |_, window, cx| {
                            let remove = {
                                let (this, path) = (this.clone(), path.clone());
                                move |_: &mut Window, cx: &mut App| {
                                    let _ = this.update(cx, |this, cx| {
                                        this.git_op(move |top| git::remove_worktree(top, &path), cx)
                                    });
                                }
                            };
                            match workspace.as_ref().and_then(WeakEntity::upgrade) {
                                // After this dialog closes: closing a busy
                                // agent asks in a dialog of its own.
                                Some(workspace) => {
                                    let path = path.clone();
                                    window.defer(cx, move |window, cx| {
                                        workspace.update(cx, |workspace, cx| {
                                            workspace.close_tabs_in_folder_then(
                                                &path, remove, window, cx,
                                            )
                                        });
                                    });
                                }
                                None => remove(window, cx),
                            }
                            true
                        })
                });
            });
        })
        .detach();
    }

    fn checkout(&mut self, branch: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.snapshot() else {
            return;
        };
        if repo.refs.head.branch.as_deref() == Some(branch.as_str()) {
            return;
        }
        if !repo.refs.head.dirty {
            self.git_op(move |top| switch_branch(top, &branch), cx);
            return;
        }
        let title = format!(
            "{} \u{201c}{branch}\u{201d}?",
            language::text(cx, "files.refs.switch_title")
        );
        let why = language::text(cx, "files.refs.switch_why");
        let ok = language::text(cx, "files.refs.switch_ok");
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, branch) = (this.clone(), branch.clone());
            alert
                .title(title.clone())
                .description(why.clone())
                .ok_text(ok.clone())
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let branch = branch.clone();
                    let _ = this.update(cx, |this, cx| {
                        this.git_op(move |top| switch_branch(top, &branch), cx)
                    });
                    true
                })
        });
    }

    /// Switch to `branch`, as its row's click does.
    #[cfg(test)]
    pub(crate) fn switch_to(&mut self, branch: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.checkout(branch.to_string(), window, cx);
    }

    fn confirm_drop(
        &mut self,
        name: String,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = language::text(cx, "files.refs.drop_title");
        let why = language::text(cx, "files.refs.drop_why");
        let ok = language::text(cx, "files.refs.drop_ok");
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, name) = (this.clone(), name.clone());
            alert
                .title(format!("{title} {name}?"))
                .description(format!("\u{201c}{message}\u{201d} {why}"))
                .ok_text(ok.clone())
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let name = name.clone();
                    let _ = this.update(cx, |this, cx| {
                        this.git_op(move |top| git::stash(top, StashAction::Drop, &name), cx)
                    });
                    true
                })
        });
    }

    // ── Rendering ───────────────────────────────────────────────────────────

    fn render_section_header(
        &self,
        section: Section,
        count: usize,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = section.label(cx);
        h_flex()
            .id(SharedString::from(format!("refs-section-{section:?}")))
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_expanded(!collapsed)
            .h(rems(ROW_HEIGHT / 16.))
            .w_full()
            .px_1p5()
            .gap_1p5()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(ui::surface_hover()))
            .child(
                Icon::new(if collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .xsmall()
                .text_color(ui::faint()),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(rems(12.5 / 16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ui::muted())
                    .child(label),
            )
            .child(
                div()
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(10.5))
                    .text_color(ui::faint())
                    .child(count.to_string()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.collapsed.remove(&section) {
                    this.collapsed.insert(section);
                }
                this.relayout(cx);
                cx.notify();
            }))
            .test_support()
            .into_any_element()
    }

    /// A list item is laid out as its own root, so a row only gets the
    /// list's width (and its text only gives way) when it asks for it: the
    /// wrapper takes the full width, the row fills it inside the inset.
    fn render_line(&self, line: Line, cx: &mut Context<Self>) -> AnyElement {
        div()
            .w_full()
            .px_1p5()
            .child(self.render_item(line, cx))
            .into_any_element()
    }

    fn render_item(&self, line: Line, cx: &mut Context<Self>) -> AnyElement {
        let (section, ix) = match line {
            Line::Header {
                section,
                count,
                collapsed,
            } => return self.render_section_header(section, count, collapsed, cx),
            Line::Ref(section, ix) => (section, ix),
            Line::NewWorktree => return self.render_new_worktree(cx),
        };
        let rendered = self.snapshot().and_then(|repo| {
            let refs = &repo.refs;
            Some(match section {
                Section::Branches => self.render_branch(refs.branches.get(ix)?, cx),
                Section::Remotes => self.render_remote(&refs.remotes.get(ix)?.name, cx),
                Section::Tags => {
                    let t = refs.tags.get(ix)?;
                    row(
                        SharedString::from(format!("refs-tag-{}", t.name)),
                        IconName::Tag,
                        ui::muted(),
                        t.name.clone(),
                        ui::fg(),
                        Some(detail(t.subject.clone())),
                    )
                    .into_any_element()
                }
                Section::Stashes => {
                    let s = refs.stashes.get(ix)?;
                    self.render_stash(&s.name, &s.message, cx)
                }
                Section::Worktrees => self.render_worktree(refs.worktrees.get(ix)?, cx),
                Section::Submodules => {
                    let s = refs.submodules.get(ix)?;
                    let state = match s.state {
                        '-' => Some(ui::chip(
                            language::text(cx, "files.refs.submodule.not_initialized"),
                            ui::muted(),
                        )),
                        '+' => Some(ui::chip(
                            language::text(cx, "files.refs.submodule.moved"),
                            ui::warning(),
                        )),
                        'U' => Some(ui::chip(
                            language::text(cx, "files.refs.submodule.conflict"),
                            ui::danger(),
                        )),
                        _ => None,
                    };
                    row(
                        SharedString::from(format!("refs-submodule-{}", s.path)),
                        IconName::Package,
                        ui::muted(),
                        s.path.clone(),
                        ui::fg(),
                        state.map(IntoElement::into_any_element),
                    )
                    .into_any_element()
                }
            })
        });
        rendered.unwrap_or_else(|| div().h(rems(ROW_HEIGHT / 16.)).into_any_element())
    }

    fn render_remote(&self, remote: &str, cx: &mut Context<Self>) -> AnyElement {
        let name = remote.to_string();
        let weak = cx.entity().downgrade();
        row(
            SharedString::from(format!("refs-remote-{remote}")),
            IconName::Cloud,
            ui::muted(),
            remote.to_string(),
            ui::fg(),
            None,
        )
        .context_menu(move |menu, _, cx| {
            let (weak, name) = (weak.clone(), name.clone());
            menu.item(
                PopupMenuItem::new(language::text(cx, "files.refs.checkout_remote"))
                    .icon(Icon::new(IconName::GitBranch))
                    .on_click(move |_, _, cx| {
                        let name = name.clone();
                        let _ = weak.update(cx, |this, cx| {
                            this.git_op(move |top| git::checkout_remote(top, &name), cx)
                        });
                    }),
            )
        })
        .into_any_element()
    }

    fn render_stash(&self, stash: &str, stash_message: &str, cx: &mut Context<Self>) -> AnyElement {
        let (name, message) = (stash.to_string(), stash_message.to_string());
        let weak = cx.entity().downgrade();
        row(
            SharedString::from(format!("refs-stash-{stash}")),
            IconName::Archive,
            ui::muted(),
            stash_message.to_string(),
            ui::fg(),
            Some(
                div()
                    .flex_none()
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(10.5))
                    .text_color(ui::faint())
                    .child(stash.trim_start_matches("stash").to_string())
                    .into_any_element(),
            ),
        )
        .context_menu(move |menu, _, cx| {
            let action = |label: String, icon: IconName, action: StashAction| {
                let (weak, name) = (weak.clone(), name.clone());
                PopupMenuItem::new(label)
                    .icon(Icon::new(icon))
                    .on_click(move |_, _, cx| {
                        let name = name.clone();
                        let _ = weak.update(cx, |this, cx| {
                            this.git_op(move |top| git::stash(top, action, &name), cx)
                        });
                    })
            };
            let drop = {
                let (weak, name, message) = (weak.clone(), name.clone(), message.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let (name, message) = (name.clone(), message.clone());
                    let _ =
                        weak.update(cx, |this, cx| this.confirm_drop(name, message, window, cx));
                }
            };
            menu.item(action(
                language::text(cx, "files.refs.stash_apply"),
                IconName::Check,
                StashAction::Apply,
            ))
            .item(action(
                language::text(cx, "files.refs.stash_pop"),
                IconName::ArrowUp,
                StashAction::Pop,
            ))
            .separator()
            .item(
                PopupMenuItem::new(language::text(cx, "files.refs.stash_drop"))
                    .icon(Icon::new(IconName::Trash))
                    .on_click(drop),
            )
        })
        .into_any_element()
    }

    /// Another worktree, the main one included: a click opens an agent tab
    /// in it (or says why not, once its folder is gone). Its menu removes
    /// it, or only forgets it when its folder is gone; a locked one shows
    /// why and is unlocked first.
    fn render_worktree(&self, w: &Worktree, cx: &mut Context<Self>) -> AnyElement {
        let title = match (&w.branch, &w.head) {
            (Some(branch), _) => branch.clone(),
            // The commit first: it survives the title's truncation.
            (None, Some(head)) => format!(
                "{} {}",
                &head[..head.len().min(7)],
                language::text(cx, "files.refs.detached")
            ),
            (None, None) => language::text(cx, "files.refs.bare"),
        };
        let mut chips: Vec<AnyElement> = Vec::new();
        if w.main {
            chips.push(
                ui::chip(language::text(cx, "files.refs.main_worktree"), ui::muted())
                    .into_any_element(),
            );
        }
        if w.missing {
            chips.push(
                ui::chip(language::text(cx, "files.refs.chip.missing"), ui::warning())
                    .into_any_element(),
            );
        } else if w.prunable {
            chips.push(
                ui::chip(
                    language::text(cx, "files.refs.chip.prunable"),
                    ui::warning(),
                )
                .into_any_element(),
            );
        }
        if w.locked.is_some() {
            chips.push(
                ui::chip(language::text(cx, "files.refs.chip.locked"), ui::muted())
                    .into_any_element(),
            );
        }
        let mut tip = w.path.display().to_string();
        if w.missing {
            tip.push('\n');
            tip.push_str(&language::text(cx, "files.refs.missing_folder"));
        }
        if let Some(reason) = &w.locked {
            tip.push('\n');
            tip.push_str(&lock_label(reason, cx));
        }
        // What the status chips say, for a screen reader too.
        let mut described = tip.clone();
        if w.main {
            described.push('\n');
            described.push_str(&language::text(cx, "files.refs.main_worktree"));
        }
        if w.prunable && !w.missing {
            described.push('\n');
            described.push_str(&language::text(cx, "files.refs.chip.prunable"));
        }
        let tree = w.clone();
        let weak = cx.entity().downgrade();
        path_row(
            SharedString::from(format!("refs-worktree-{}", w.path.display())),
            IconName::FolderGit,
            title.clone(),
            if w.missing { ui::muted() } else { ui::fg() },
            &w.path,
            chips,
            tip,
        )
        .role(Role::Button)
        .aria_label(title.clone())
        .aria_description(described)
        .cursor_pointer()
        .on_click(cx.listener({
            let tree = tree.clone();
            move |this, _, _, cx| this.open_worktree(&tree, cx)
        }))
        .context_menu(move |menu, _, cx| {
            let open = {
                let (weak, tree) = (weak.clone(), tree.clone());
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    let _ = weak.update(cx, |this, cx| this.open_worktree(&tree, cx));
                }
            };
            let path_op = |op: fn(&Folder, &Path) -> Result<(), String>| {
                let (weak, path) = (weak.clone(), tree.path.clone());
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    let path = path.clone();
                    let _ = weak.update(cx, |this, cx| this.git_op(move |top| op(top, &path), cx));
                }
            };
            let remove = {
                let (weak, path, title) = (weak.clone(), tree.path.clone(), title.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let (path, title) = (path.clone(), title.clone());
                    let _ = weak.update(cx, |this, cx| {
                        this.confirm_remove_worktree(path, title, window, cx)
                    });
                }
            };
            let locked = tree.locked.is_some();
            let menu = match &tree.locked {
                Some(reason) => menu
                    .label(lock_label(reason, cx))
                    .item(
                        PopupMenuItem::new(language::text(cx, "files.refs.unlock"))
                            .icon(Icon::new(IconName::LockOpen))
                            .on_click(path_op(git::unlock_worktree)),
                    )
                    .separator(),
                None => menu,
            };
            // A folder that is gone: git forgets just this worktree.
            if tree.missing {
                return menu.item(
                    PopupMenuItem::new(language::text(cx, "files.refs.forget"))
                        .icon(Icon::new(IconName::Trash))
                        .disabled(locked)
                        .on_click(path_op(git::remove_worktree)),
                );
            }
            let menu = menu.item(
                PopupMenuItem::new(language::text(cx, "files.refs.open_agent"))
                    .icon(Icon::new(IconName::Bot))
                    .on_click(open),
            );
            if tree.main {
                return menu;
            }
            menu.separator().item(
                PopupMenuItem::new(language::text(cx, "files.refs.remove_menu"))
                    .icon(Icon::new(IconName::Trash))
                    .disabled(locked)
                    .on_click(remove),
            )
        })
        .into_any_element()
    }

    /// "New worktree “name” from HEAD", for a filter no branch matches. In a
    /// narrow sidebar "from HEAD" gives way first, then the typed name;
    /// hovering shows it all.
    fn render_new_worktree(&self, cx: &mut Context<Self>) -> AnyElement {
        let name = self.filter.read(cx).value().trim().to_string();
        let branch = name.clone();
        let tip = format!(
            "{} \u{201c}{name}\u{201d}{}",
            language::text(cx, "files.refs.new_worktree_tip_prefix"),
            language::text(cx, "files.refs.new_worktree_tip_suffix")
        );
        let new_worktree = language::text(cx, "files.refs.new_worktree");
        let from_head = language::text(cx, "files.refs.from_head");
        h_flex()
            .id("refs-new-worktree")
            .role(Role::Button)
            .aria_label(tip.clone())
            .w_full()
            .h(rems(ROW_HEIGHT / 16.))
            .pl(rems(24. / 16.))
            .pr_1p5()
            .gap_2()
            .rounded_md()
            .hover(|s| s.bg(ui::surface_hover()))
            .text_size(rems(13. / 16.))
            .text_color(ui::fg())
            .child(Icon::new(IconName::Plus).xsmall().text_color(ui::accent()))
            .child(div().flex_none().child(new_worktree))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(format!("\u{201c}{name}\u{201d}")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(11.5 / 16.))
                    .text_color(ui::faint())
                    .child(from_head),
            )
            .tooltip(move |window, cx| ui::tooltip(tip.clone()).build(window, cx))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.new_worktree(branch.clone(), true, window, cx)
            }))
            .test_support()
            .into_any_element()
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.repo {
            None => return note(language::text(cx, "files.refs.reading")).into_any_element(),
            Some(None) => {
                return note(language::text(cx, "files.not_a_git_repo")).into_any_element();
            }
            Some(Some(_)) => {}
        }
        // Unfiltered, Stashes always has a header: only a filter empties the list.
        if self.lines.is_empty() {
            let value = self.filter.read(cx).value();
            return note(format!(
                "{} \u{201c}{}\u{201d}",
                language::text(cx, "files.refs.no_match_prefix"),
                value.trim()
            ))
            .into_any_element();
        }
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                uniform_list(
                    "refs-list",
                    self.lines.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let lines = this.lines.clone();
                        lines[range]
                            .iter()
                            .map(|line| this.render_line(*line, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .py_1()
                .track_scroll(&self.scroll),
            )
            .vertical_scrollbar(&self.scroll)
            .into_any_element()
    }

    /// A local branch: a click checks it out. One checked out in another
    /// worktree (git keeps a branch in one at a time) names that folder
    /// instead, and a click opens an agent tab there.
    fn render_branch(&self, branch: &RefEntry, cx: &mut Context<Self>) -> AnyElement {
        let trailing = if branch.gone {
            Some(ui::chip(language::text(cx, "files.refs.gone"), ui::warning()).into_any_element())
        } else if branch.ahead > 0 || branch.behind > 0 {
            Some(ahead_behind(branch.ahead, branch.behind).into_any_element())
        } else if branch.current {
            Some(
                Icon::new(IconName::Check)
                    .xsmall()
                    .text_color(ui::accent())
                    .into_any_element(),
            )
        } else {
            None
        };
        let elsewhere = self.snapshot().and_then(|repo| {
            repo.refs
                .worktrees
                .iter()
                .find(|w| w.branch.as_deref() == Some(branch.name.as_str()))
        });
        if let Some(tree) = elsewhere {
            return self.render_branch_in_worktree(branch, tree, trailing, cx);
        }
        let name = branch.name.clone();
        let menu_name = branch.name.clone();
        let current = branch.current;
        let weak = cx.entity().downgrade();
        row(
            SharedString::from(format!("refs-branch-{}", branch.name)),
            IconName::GitBranch,
            if current { ui::accent() } else { ui::muted() },
            branch.name.clone(),
            if current {
                ui::fg()
            } else {
                ui::fg().opacity(0.85)
            },
            trailing,
        )
        .role(Role::Button)
        .aria_label(branch.name.clone())
        .aria_toggled(current.into())
        .when(current, |d| d.font_weight(FontWeight::SEMIBOLD))
        .when(!current, |d| d.cursor_pointer())
        .on_click(cx.listener(move |this, _, window, cx| this.checkout(name.clone(), window, cx)))
        .context_menu(move |menu, _, cx| {
            let checkout = {
                let (weak, name) = (weak.clone(), menu_name.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let name = name.clone();
                    let _ = weak.update(cx, |this, cx| this.checkout(name, window, cx));
                }
            };
            let worktree = {
                let (weak, name) = (weak.clone(), menu_name.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let name = name.clone();
                    let _ = weak.update(cx, |this, cx| this.new_worktree(name, false, window, cx));
                }
            };
            menu.item(
                PopupMenuItem::new(language::text(cx, "files.refs.check_out"))
                    .icon(Icon::new(IconName::GitBranch))
                    .disabled(current)
                    .on_click(checkout),
            )
            .item(
                PopupMenuItem::new(language::text(cx, "files.refs.new_worktree"))
                    .icon(Icon::new(IconName::FolderPlus))
                    .disabled(current)
                    .on_click(worktree),
            )
        })
        .into_any_element()
    }

    fn render_branch_in_worktree(
        &self,
        branch: &RefEntry,
        tree: &Worktree,
        trailing: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut chips: Vec<AnyElement> = Vec::new();
        if tree.missing {
            chips.push(
                ui::chip(language::text(cx, "files.refs.chip.missing"), ui::warning())
                    .into_any_element(),
            );
        }
        chips.extend(trailing);
        let tip = if tree.missing {
            format!(
                "{} {}, {}",
                language::text(cx, "files.refs.in_worktree_prefix"),
                tree.path.display(),
                language::text(cx, "files.refs.in_worktree_missing")
            )
        } else {
            format!(
                "{} {}: {}",
                language::text(cx, "files.refs.in_worktree_prefix"),
                tree.path.display(),
                language::text(cx, "files.refs.in_worktree_open")
            )
        };
        let tree = tree.clone();
        let weak = cx.entity().downgrade();
        path_row(
            SharedString::from(format!("refs-branch-{}", branch.name)),
            IconName::FolderGit,
            branch.name.clone(),
            ui::fg().opacity(0.85),
            &tree.path,
            chips,
            tip,
        )
        .role(Role::Button)
        .aria_label(branch.name.clone())
        .cursor_pointer()
        .on_click(cx.listener({
            let tree = tree.clone();
            move |this, _, _, cx| this.open_worktree(&tree, cx)
        }))
        .context_menu(move |menu, _, cx| {
            let (weak, tree) = (weak.clone(), tree.clone());
            menu.item(
                PopupMenuItem::new(language::text(cx, "files.refs.open_worktree_agent"))
                    .icon(Icon::new(IconName::Bot))
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| this.open_worktree(&tree, cx));
                    }),
            )
            .item(
                PopupMenuItem::new(language::text(cx, "files.refs.new_worktree"))
                    .icon(Icon::new(IconName::FolderPlus))
                    .disabled(true),
            )
        })
        .into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> Option<Div> {
        let repo = self.snapshot()?;
        let head = &repo.refs.head;
        let toplevel = repo.toplevel.clone();
        let title = match (&head.branch, &head.sha) {
            (Some(branch), _) => branch.clone(),
            (None, Some(sha)) => format!("{} {sha}", language::text(cx, "files.refs.detached_at")),
            (None, None) => language::text(cx, "files.refs.no_commits"),
        };
        let upstream = head
            .upstream
            .clone()
            .unwrap_or_else(|| language::text(cx, "files.refs.no_upstream"));
        let commits = format!(
            "{} {}",
            head.commits,
            language::text(
                cx,
                if head.commits == 1 {
                    "files.refs.commit_one"
                } else {
                    "files.refs.commit_other"
                }
            )
        );
        let open_history = language::text(cx, "files.refs.open_history");
        Some(
            v_flex()
                .flex_none()
                .px_3()
                .py_2p5()
                .gap_0p5()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Icon::new(IconName::GitBranch)
                                .small()
                                .text_color(ui::muted()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(rems(13.5 / 16.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(ui::fg())
                                .child(title),
                        )
                        .child(ahead_behind(head.ahead, head.behind))
                        .child(
                            ActionButton::new("refs-history")
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::GitGraph))
                                .tooltip(open_history)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(RefsEvent::OpenHistory(toplevel.clone()))
                                })),
                        ),
                )
                .child(
                    div()
                        .pl(rems(22. / 16.))
                        .truncate()
                        .text_size(rems(12. / 16.))
                        .text_color(ui::muted())
                        .child(format!("{upstream} \u{b7} {commits}")),
                ),
        )
    }
}

impl Render for RefsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .min_h_0()
            .child(
                div().flex_none().mx_2().mt_1().mb_1().child(
                    ui::field()
                        .h(rems(30. / 16.))
                        .child(Icon::new(IconName::Funnel).small().text_color(ui::faint()))
                        .child(Input::new(&self.filter).appearance(false).small())
                        .when(self.busy, |d| {
                            d.child(Spinner::new().xsmall().color(ui::accent()))
                        }),
                ),
            )
            .child(self.render_body(cx))
            .when_some(self.error.clone(), |d, error| {
                d.child(
                    div()
                        .id("refs-error")
                        .flex_none()
                        .max_h(rems(96. / 16.))
                        .overflow_y_scroll()
                        .mx_3()
                        .mb_1()
                        .text_size(rems(11.5 / 16.))
                        .text_color(ui::danger())
                        .child(error),
                )
            })
            .children(self.render_footer(cx))
    }
}

/// One ref: icon, name, and an optional trailing detail. The name gives way
/// first; the row fills the list's width ([`RefsView::render_line`]).
fn row(
    id: SharedString,
    icon: IconName,
    icon_color: Hsla,
    title: String,
    title_color: Hsla,
    trailing: Option<AnyElement>,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .w_full()
        .h(rems(ROW_HEIGHT / 16.))
        .pl(rems(24. / 16.))
        .pr_1p5()
        .gap_2()
        .rounded_md()
        .hover(|s| s.bg(ui::surface_hover()))
        .child(Icon::new(icon).xsmall().text_color(icon_color))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(rems(13. / 16.))
                .text_color(title_color)
                .child(title),
        )
        .children(trailing)
}

/// A row for a folder (a worktree, or a branch checked out in one): the
/// title, at most half the row; the folder's path, shortened from its start
/// so its end, the part that tells worktrees apart, stays; `chips`, always
/// whole. Hovering shows `tip`.
fn path_row(
    id: SharedString,
    icon: IconName,
    title: String,
    title_color: Hsla,
    path: &Path,
    chips: Vec<AnyElement>,
    tip: String,
) -> Stateful<Div> {
    let (prefix, leaf) = ui::split_path(path);
    h_flex()
        .id(id)
        .w_full()
        .h(rems(ROW_HEIGHT / 16.))
        .pl(rems(24. / 16.))
        .pr_1p5()
        .gap_2()
        .rounded_md()
        .hover(|s| s.bg(ui::surface_hover()))
        .child(Icon::new(icon).xsmall().text_color(ui::muted()))
        .child(
            div()
                .min_w_0()
                .max_w(relative(0.5))
                .truncate()
                .text_size(rems(13. / 16.))
                .text_color(title_color)
                .child(title),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis_start()
                .text_size(rems(11.5 / 16.))
                .text_color(ui::faint())
                .child(format!("{prefix}{leaf}")),
        )
        .children(chips.into_iter().map(|chip| div().flex_none().child(chip)))
        .tooltip(move |window, cx| ui::tooltip(tip.clone()).build(window, cx))
}

/// A locked worktree's reason, as its menu and tooltip say it.
fn lock_label(reason: &str, cx: &App) -> String {
    let locked = language::text(cx, "files.refs.locked");
    if reason.is_empty() {
        locked
    } else {
        format!("{locked}: {reason}")
    }
}

fn detail(text: String) -> AnyElement {
    div()
        .min_w_0()
        .max_w(rems(160. / 16.))
        .truncate()
        .text_size(rems(11.5 / 16.))
        .text_color(ui::faint())
        .child(text)
        .into_any_element()
}

/// Switch `top`'s work tree to `branch`: as the palette does on this
/// computer, with the same `git switch` on another machine.
fn switch_branch(top: &Folder, branch: &str) -> Result<(), String> {
    if top.is_remote() {
        git::ops::switch(top, branch)
    } else {
        crate::features::palette::switch_branch(top, branch)
    }
}

/// A filter worth offering as a new branch: one word. git judges the rest
/// (`git check-ref-format`) and its refusal shows like any other error.
fn could_be_branch(text: &str) -> bool {
    !text.is_empty() && !text.contains(char::is_whitespace)
}

/// `↑2 ↓0`, as in the footer and on branches that track an upstream.
fn ahead_behind(ahead: u32, behind: u32) -> Div {
    h_flex()
        .flex_none()
        .gap_1p5()
        .font_family(ui::mono())
        .text_size(ui::code_rems(11.))
        .child(
            div()
                .text_color(if ahead > 0 { ui::fg() } else { ui::muted() })
                .child(format!("\u{2191}{ahead}")),
        )
        .child(
            div()
                .text_color(if behind > 0 { ui::fg() } else { ui::muted() })
                .child(format!("\u{2193}{behind}")),
        )
}

/// Tern's empty and status text: plain, under the filter. Fills the body
/// so the footer stays at the bottom.
fn note(text: impl Into<SharedString>) -> Div {
    div().flex_1().min_h_0().child(
        div()
            .px_4()
            .py_2()
            .text_size(rems(12.5 / 16.))
            .text_color(ui::faint())
            .child(text.into()),
    )
}
