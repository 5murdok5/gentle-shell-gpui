//! The Git pane: the header, the toolbar with the scope picker, the filter
//! and the actions, the inline prompt, the banner of a command git stopped
//! in, the graph list with its context menus, the selected commit's details,
//! the hover card of a commit, and the footer.

use crate::shared::button::ActionButton;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gentle_core::git::log::{Commit, RefLabel, initials};
use gentle_core::git::ops::{CommitFile, PullMode, ResetMode};
use gentle_core::sessions::relative_time;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::graph::{self, RowGraph};
use super::ops::Ask;
use super::{GitSection, GraphMode, HistoryView, Line, OpenFullHistory, Outcome};
use crate::features::git::{Scope, ops::Lfs};
use crate::platform::ides;
use crate::shared::language;
use crate::shared::ui;

const ROW_HEIGHT: f32 = 30.;
const SIDEBAR_ROW_HEIGHT: f32 = 28.;
const SIDEBAR_TIME_WIDTH: f32 = 36.;
const AUTHOR_WIDTH: f32 = 150.;
const TIME_WIDTH: f32 = 40.;
const SHA_WIDTH: f32 = 60.;
/// The share of the list's height the selected commit's panel may take;
/// its body scrolls past that.
const DETAIL_SHARE: f32 = 0.45;
/// Below these pane widths the row drops the author's name and the SHA,
/// then the ref chips; the avatar stays visible. The toolbar drops its labels.
/// Medium must fit inside the resizable sidebar (maximum 480 at 100%).
const WIDE: f32 = 640.;
const MEDIUM: f32 = 360.;

/// The activity strip's day cells (px): the gap between them, their size
/// range (they grow with the pane up to the max, and a narrower pane shows
/// fewer weeks below the min), and the weekday labels' column.
const ACTIVITY_GAP: f32 = 3.;
const ACTIVITY_MIN: f32 = 7.;
const ACTIVITY_MAX: f32 = 13.;
const ACTIVITY_LABELS: f32 = 26.;

/// What a context menu row does to the view.
type MenuAction = Rc<dyn Fn(&mut HistoryView, &mut Window, &mut Context<HistoryView>)>;

/// Which columns fit the pane.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    Narrow,
    Medium,
    Wide,
}

/// At most `max` characters, with an ellipsis when cut.
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{cut}…")
}

/// `2d ago` → `2d`, `hace 2 d` → `2 d`, `just now` → `now`: the row's time
/// column. The count is composed once and then the language's word for the
/// past is taken off the end it sits on, so both placements stay short.
fn short_time(now_ms: i64, secs: i64, cx: &App) -> String {
    let read = |key: &'static str| language::text(cx, key);
    let text = relative_time(now_ms, secs * 1000, &read);
    if text == read("date.relative.just_now") {
        return read("date.relative.now");
    }
    let word = read("date.relative.ago");
    let short = if read("date.relative.order") == "ago-count" {
        text.strip_prefix(word.as_str())
    } else {
        text.strip_suffix(word.as_str())
    };
    short.unwrap_or(&text).to_string()
}

/// The author's picture in a circle, else their initials; a petal dot marks
/// a commit written with a co-author.
fn avatar(name: &str, picture: Option<Arc<Path>>, coauthored: bool, size: f32) -> Div {
    let circle = div()
        .size(rems(size / 16.))
        .flex_none()
        .rounded_full()
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .bg(ui::raised())
        .border_1()
        .border_color(ui::border())
        .text_size(rems(size * 0.4 / 16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ui::muted())
        .map(|d| match picture {
            Some(path) => d.child(img(path).size_full().rounded_full()),
            None => d.child(initials(name)),
        });
    div()
        .relative()
        .flex_none()
        .child(circle)
        .when(coauthored, |d| {
            d.child(
                div()
                    .absolute()
                    .right(px(-1.))
                    .bottom(px(-1.))
                    .size(rems(size * 0.32 / 16.))
                    .rounded_full()
                    .bg(ui::petal())
                    .border_1()
                    .border_color(ui::screen_bg()),
            )
        })
}

/// A ref beside a commit's subject: `chip`'s look with optional icons
/// (✓ for HEAD's branch, a globe when the remote has it there too). Its name
/// gives way with `…` when the row has no room for every ref, so a chip
/// never runs under the author column.
fn ref_chip(text: String, color: Hsla, lead: Option<IconName>, trail: Option<IconName>) -> Div {
    h_flex()
        .flex_shrink(1.)
        .min_w(rems(2.5))
        .gap_1()
        .px_1p5()
        .py(px(1.))
        .rounded_md()
        .text_size(rems(ui::SIDEBAR_METADATA_SIZE / 16.))
        .whitespace_nowrap()
        .text_color(color)
        .bg(color.opacity(0.12))
        .border_1()
        .border_color(color.opacity(0.22))
        .when_some(lead, |d, icon| {
            d.child(Icon::new(icon).xsmall().flex_none())
        })
        .child(div().min_w_0().truncate().child(text))
        .when_some(trail, |d, icon| {
            d.child(
                Icon::new(icon)
                    .xsmall()
                    .flex_none()
                    .text_color(color.opacity(0.75)),
            )
        })
}

/// A changed file's status letter, in its tone.
fn status_color(status: char) -> Hsla {
    match status {
        'A' => ui::success(),
        'D' => ui::danger(),
        'R' | 'C' => ui::info(),
        _ => ui::warning(),
    }
}

impl HistoryView {
    fn fit(&self, window: &Window) -> Fit {
        let rem = |n: f32| f32::from(rems(n / 16.).to_pixels(window.rem_size()));
        match self.width.get() {
            // Not measured yet: the first frame lays out wide.
            w if w == 0. || w >= rem(WIDE) => Fit::Wide,
            w if w >= rem(MEDIUM) => Fit::Medium,
            _ => Fit::Narrow,
        }
    }

    fn render_header(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let fit = self.fit(window);
        let history = self.read();
        let folder = self
            .toplevel
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if self.integrated_git {
            return self.render_integrated_header(folder, cx);
        }
        // The pane header, as the file viewer's: no line under it.
        h_flex()
            .flex_none()
            .h(rems(38. / 16.))
            .px_4()
            .gap_2()
            .child(
                Icon::new(IconName::GitGraph)
                    .small()
                    .text_color(ui::muted()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(rems(13. / 16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ui::fg())
                    .child("Git"),
            )
            .when(fit > Fit::Narrow, |d| {
                d.when_some(history.map(|h| h.total), |d, total| {
                    d.child(ui::chip(total.to_string(), ui::muted()).flex_shrink_0())
                })
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(12.5 / 16.))
                    .text_color(ui::faint())
                    .when(fit > Fit::Narrow, |d| d.child(folder)),
            )
            .when(self.loading && history.is_some(), |d| {
                d.child(Spinner::new().xsmall().color(ui::muted()))
            })
            .child(self.refresh_button(cx))
            // A Git tab has no other way to close by mouse: no header, and
            // the compact navigator shows no close button.
            .when(!self.docked, |d| {
                let view = cx.entity_id();
                d.child(
                    ActionButton::new("git-close")
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::X))
                        .tooltip(language::text(cx, "history.close_pane"))
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(
                                Box::new(crate::shared::pane::CloseViewer { pane: view }),
                                cx,
                            )
                        }),
                )
            })
    }

    /// Inside the Git dock the header is the one Changes and Branches show
    /// (the folder, which picks another when clicked), so switching sections
    /// keeps it in place; History adds its refresh.
    fn render_integrated_header(&self, folder: String, cx: &mut Context<Self>) -> Div {
        h_flex()
            .h(rems(40. / 16.))
            .pl_3()
            .pr_1p5()
            .gap_0p5()
            .flex_none()
            .child(
                h_flex()
                    .id("git-history-change-folder")
                    .role(Role::Button)
                    .aria_label(language::text(cx, "history.change_folder"))
                    .flex_1()
                    .min_w_0()
                    .h(rems(26. / 16.))
                    .ml_neg_1()
                    .px_1()
                    .gap_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(ui::surface_hover().opacity(0.6)))
                    .child(Icon::new(IconName::Folder).small().text_color(ui::muted()))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(rems(13.5 / 16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ui::fg())
                            .child(folder),
                    )
                    .tooltip(|window, cx| {
                        ui::tooltip(language::text(cx, "history.change_folder")).build(window, cx)
                    })
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(super::ChooseGitFolder)))
                    .test_support(),
            )
            .child(self.refresh_button(cx))
    }

    fn refresh_button(&self, cx: &mut Context<Self>) -> ActionButton {
        ActionButton::new("git-refresh")
            .ghost()
            .xsmall()
            .icon(Icon::new(IconName::RefreshCw))
            .loading(self.loading)
            .tooltip(language::text(cx, "history.refresh"))
            .on_click(cx.listener(|this, _, _, cx| this.reload(cx)))
    }

    fn render_git_sections(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        h_flex()
            .id("history-git-sections")
            .role(Role::TabList)
            .aria_label(language::text(cx, "history.git_sections"))
            .flex_none()
            .px_2()
            .pb_1p5()
            .gap_1()
            .child(
                ui::sidebar_section_tab(
                    IconName::Diff,
                    language::text(cx, "files.tree.tab.changes"),
                    0,
                    false,
                )
                .role(Role::Tab)
                .aria_label(language::text(cx, "files.tree.tab.changes"))
                .aria_selected(false)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(GitSection::Changes)))
                .test_support(),
            )
            .child(
                ui::sidebar_section_tab(
                    IconName::GitBranch,
                    language::text(cx, "files.tree.tab.branches"),
                    0,
                    false,
                )
                .role(Role::Tab)
                .aria_label(language::text(cx, "files.tree.tab.branches"))
                .aria_selected(false)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(GitSection::Branches)))
                .test_support(),
            )
            .child(
                ui::sidebar_section_tab(
                    IconName::GitGraph,
                    language::text(cx, "files.tree.tab.history"),
                    0,
                    true,
                )
                .role(Role::Tab)
                .aria_label(language::text(cx, "files.tree.tab.history"))
                .aria_selected(true)
                .test_support(),
            )
    }

    fn render_graph_modes(&self, cx: &mut Context<Self>) -> Div {
        let mode = self.mode;
        let weak = cx.entity().downgrade();
        h_flex()
            .flex_none()
            .px_3()
            .pb_1()
            .gap_1()
            .child(
                ActionButton::new("git-graph-mode")
                    .ghost()
                    .xsmall()
                    .label(language::text(cx, mode.label_key()))
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, _, cx| {
                        GraphMode::ALL.into_iter().fold(menu, |menu, target| {
                            let weak = weak.clone();
                            menu.item(
                                PopupMenuItem::new(language::text(cx, target.label_key()))
                                    .checked(mode == target)
                                    .on_click(move |_, _, cx| {
                                        let _ =
                                            weak.update(cx, |this, cx| this.set_mode(target, cx));
                                    }),
                            )
                        })
                    }),
            )
            .child(div().flex_1())
            // The full pane reads this computer's folders only.
            .when(self.docked && !self.toplevel.is_remote(), |d| {
                d.child(
                    ActionButton::new("git-open-full")
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::Maximize2))
                        .tooltip(language::text(cx, "history.open_full"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.emit(OpenFullHistory(
                                this.toplevel.to_path_buf(),
                                this.scope.clone(),
                            ));
                        })),
                )
            })
    }

    /// The scope picker, the filter and the actions. Only in a repository.
    fn render_toolbar(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let history = self.read()?;
        let fit = self.fit(window);
        let wide = fit == Fit::Wide;
        let busy = self.busy.is_some();
        let weak = cx.entity().downgrade();
        let current = history.current.clone();
        let scope = history.scope.clone();
        let label = match &scope {
            Scope::All => language::text(cx, "history.scope.all_branches"),
            _ => history
                .branch()
                .map(str::to_string)
                .unwrap_or_else(|| language::text(cx, "history.scope.detached")),
        };
        let branches = history.branches.clone();
        let picker = {
            let weak = weak.clone();
            let (current, scope) = (current.clone(), scope.clone());
            ActionButton::new("git-scope")
                .ghost()
                .xsmall()
                .icon(Icon::new(IconName::GitBranch))
                .when(fit == Fit::Narrow, |b| b.tooltip(label.clone()))
                .when(fit > Fit::Narrow, |b| {
                    b.label(clip(&label, if wide { 28 } else { 16 }))
                })
                .dropdown_caret(true)
                .dropdown_menu(move |menu, window, cx| {
                    let show = |label: String, target: Scope, checked: bool| {
                        let weak = weak.clone();
                        PopupMenuItem::new(label)
                            .checked(checked)
                            .on_click(move |_, _, cx| {
                                let target = target.clone();
                                let _ = weak.update(cx, |this, cx| this.show(target, cx));
                            })
                    };
                    let head = match &current {
                        Some(branch) => format!("HEAD · {branch}"),
                        None => language::text(cx, "history.scope.head_detached"),
                    };
                    let mut menu = menu
                        .max_h(rems(380. / 16.).to_pixels(window.rem_size()))
                        .scrollable(true)
                        .item(show(head, Scope::Head, scope == Scope::Head))
                        .item(show(
                            language::text(cx, "history.scope.all_branches"),
                            Scope::All,
                            scope == Scope::All,
                        ));
                    let others: Vec<&String> = branches
                        .iter()
                        .filter(|b| Some(*b) != current.as_ref())
                        .collect();
                    if !others.is_empty() {
                        menu = menu
                            .separator()
                            .label(language::text(cx, "history.scope.show_branch"));
                        for branch in others {
                            menu = menu.item(show(
                                branch.clone(),
                                Scope::Branch(branch.clone()),
                                scope == Scope::Branch(branch.clone()),
                            ));
                        }
                    }
                    menu
                })
        };
        let filter = ui::field()
            .flex_1()
            .min_w(rems(90. / 16.))
            .max_w(rems(240. / 16.))
            .h(rems(26. / 16.))
            .px_2()
            .gap_1p5()
            .child(Icon::new(IconName::Search).xsmall().text_color(ui::faint()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.filter).appearance(false).xsmall()),
            );

        let (ahead, behind) = history
            .upstream
            .as_ref()
            .map_or((0, 0), |(_, ahead, behind)| (*ahead, *behind));
        let has_remote = !history.remotes.is_empty();
        let tool = |id: &'static str, icon: IconName, label: String, tip: String| {
            ActionButton::new(id)
                .ghost()
                .xsmall()
                .icon(Icon::new(icon))
                .disabled(busy)
                .when(wide && !label.is_empty(), |b| b.label(label))
                .tooltip(tip)
        };
        let count = |n: u32, arrow: &str| {
            if n > 0 {
                format!(" {arrow}{n}")
            } else {
                String::new()
            }
        };
        let fetch = tool(
            "git-fetch",
            IconName::CloudDownload,
            language::text(cx, "history.tool.fetch"),
            language::text(cx, "history.tool.fetch_tip"),
        )
        .disabled(busy || !has_remote)
        .on_click(cx.listener(|this, _, _, cx| this.fetch(cx)));
        let pull_label = format!(
            "{}{}",
            language::text(cx, "history.tool.pull"),
            count(behind, "↓")
        );
        let pull = tool(
            "git-pull",
            IconName::ArrowDownToLine,
            pull_label,
            format!(
                "{} {}",
                language::text(cx, "history.tool.pull_tip_prefix"),
                language::text(cx, self.pull_mode.label_key())
            ),
        )
        .disabled(busy || history.upstream.is_none())
        .on_click(cx.listener(|this, _, _, cx| this.pull(cx)));
        let pull_modes = {
            let weak = weak.clone();
            let chosen = self.pull_mode;
            ActionButton::new("git-pull-mode")
                .ghost()
                .xsmall()
                .icon(Icon::new(IconName::ChevronDown))
                .tooltip(language::text(cx, "history.tool.pull_options"))
                .disabled(busy)
                .dropdown_menu(move |menu, _, cx| {
                    let mut menu = menu.label(language::text(cx, "history.tool.pull_integration"));
                    for mode in PullMode::ALL {
                        let weak = weak.clone();
                        menu = menu.item(
                            PopupMenuItem::new(language::text(cx, mode.label_key()))
                                .checked(mode == chosen)
                                .on_click(move |_, _, cx| {
                                    let _ =
                                        weak.update(cx, |this, cx| this.set_pull_mode(mode, cx));
                                }),
                        );
                    }
                    let weak = weak.clone();
                    menu.separator().item(
                        PopupMenuItem::new(language::text(cx, "history.tool.fetch_tip"))
                            .icon(Icon::new(IconName::CloudDownload))
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |this, cx| this.fetch(cx));
                            }),
                    )
                })
        };
        let push = tool(
            "git-push",
            IconName::ArrowUpFromLine,
            format!(
                "{}{}",
                language::text(cx, "history.tool.push"),
                count(ahead, "↑")
            ),
            match &history.upstream {
                Some((upstream, ..)) => format!(
                    "{} {upstream}",
                    language::text(cx, "history.tool.push_tip_prefix")
                ),
                None => language::text(cx, "history.tool.push_publish"),
            },
        )
        .disabled(busy || !has_remote)
        .on_click(cx.listener(|this, _, _, cx| this.push(cx)));
        let head_label = current.clone().unwrap_or_else(|| "HEAD".into());
        let new_branch = {
            let label = head_label.clone();
            tool(
                "git-new-branch",
                IconName::GitBranchPlus,
                String::new(),
                language::text(cx, "history.tool.new_branch"),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                let ask = Ask::Branch {
                    at: "HEAD".into(),
                    label: label.clone(),
                };
                this.ask(ask, String::new(), window, cx)
            }))
        };
        let stash = tool(
            "git-stash",
            IconName::Archive,
            String::new(),
            language::text(cx, "history.tool.stash_tip"),
        )
        .disabled(busy || !history.dirty)
        .on_click(
            cx.listener(|this, _, window, cx| this.ask(Ask::Stash, String::new(), window, cx)),
        );
        let jump = tool(
            "git-jump-head",
            IconName::LocateFixed,
            String::new(),
            language::text(cx, "history.tool.jump_head"),
        )
        .disabled(false)
        .on_click(cx.listener(|this, _, _, cx| this.jump_to_head(cx)));
        let more = {
            let weak = weak.clone();
            let lfs = self.lfs;
            let ides = self.ides.clone();
            let root = self.toplevel.to_path_buf();
            // Known now, so a click never opens another machine's path here,
            // even once the view is gone.
            let remote = self.toplevel.is_remote();
            ActionButton::new("git-more")
                .ghost()
                .xsmall()
                .icon(Icon::new(IconName::Ellipsis))
                .tooltip(language::text(cx, "history.tool.more"))
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                    let item = |label: &'static str,
                                icon: IconName,
                                enabled: bool,
                                run: fn(
                        &mut HistoryView,
                        &mut Window,
                        &mut Context<HistoryView>,
                    )| {
                        let weak = weak.clone();
                        PopupMenuItem::new(language::text(cx, label))
                            .icon(Icon::new(icon))
                            .disabled(!enabled)
                            .on_click(move |_, window, cx| {
                                let _ = weak.update(cx, |this, cx| run(this, window, cx));
                            })
                    };
                    let mut menu = menu
                        .item(item(
                            "history.tool.fetch_tip",
                            IconName::CloudDownload,
                            !busy && has_remote,
                            |this, _, cx| this.fetch(cx),
                        ))
                        .item(item(
                            "history.menu.add_remote",
                            IconName::Globe,
                            !busy,
                            |this, window, cx| this.ask(Ask::Remote, String::new(), window, cx),
                        ));
                    if lfs {
                        menu = menu.separator();
                        for op in Lfs::ALL {
                            let weak = weak.clone();
                            menu = menu.item(
                                PopupMenuItem::new(language::text(cx, op.label_key()))
                                    .icon(Icon::new(IconName::Database))
                                    .disabled(busy || (op == Lfs::Push && !has_remote))
                                    .on_click(move |_, _, cx| {
                                        let _ = weak.update(cx, |this, cx| this.lfs(op, cx));
                                    }),
                            );
                        }
                    }
                    menu = menu.separator().item(item(
                        "history.menu.open_terminal",
                        IconName::SquareTerminal,
                        true,
                        |this, window, cx| this.open_terminal(window, cx),
                    ));
                    for ide in ides.iter() {
                        let (ide, root, weak) = (ide.clone(), root.clone(), weak.clone());
                        menu = menu.item(
                            PopupMenuItem::new(format!(
                                "{} {}",
                                language::text(cx, "history.menu.open_in_prefix"),
                                ide.name
                            ))
                            .icon(Icon::new(IconName::CodeXml))
                            .on_click(move |_, window, cx| {
                                // An editor here can't open another machine's folder.
                                if remote {
                                    let _ = weak
                                        .update(cx, |this, cx| this.say_why_not_here(window, cx));
                                    return;
                                }
                                if let Err(err) = ides::open(&ide, &root) {
                                    window.push_notification(
                                        Notification::error(format!(
                                            "{} {}: {err}",
                                            language::text(cx, "history.menu.open_failed_prefix"),
                                            ide.name
                                        )),
                                        cx,
                                    );
                                }
                            }),
                        );
                    }
                    menu
                })
        };

        Some(
            h_flex()
                .flex_none()
                .h(rems(34. / 16.))
                .px_3()
                .gap_1()
                .child(picker)
                .child(filter)
                .child(div().flex_1())
                .child(fetch)
                .child(h_flex().child(pull).child(pull_modes))
                .child(push)
                .child(div().w(rems(6. / 16.)))
                .child(new_branch)
                .child(stash)
                .child(jump)
                .child(more),
        )
    }

    /// The inline prompt for a name or a message, under the toolbar.
    fn render_prompt(&self, cx: &mut Context<Self>) -> Option<Div> {
        let prompt = self.prompt.as_ref()?;
        let field = |input| {
            ui::field()
                .flex_1()
                .min_w(rems(120. / 16.))
                .h(rems(28. / 16.))
                .child(
                    div()
                        .flex_1()
                        .child(Input::new(input).appearance(false).small()),
                )
        };
        Some(
            h_flex()
                .flex_none()
                .mx_3()
                .mb_2()
                .px_3()
                .py_2()
                .gap_2()
                .rounded_lg()
                .bg(ui::surface())
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        this.cancel_prompt(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(prompt.ask.title(cx)),
                )
                .child(field(&prompt.first))
                .when_some(prompt.second.as_ref(), |d, second| d.child(field(second)))
                .child(
                    ActionButton::new("git-prompt-ok")
                        .outline()
                        .xsmall()
                        .label(language::text(cx, prompt.ask.confirm_key()))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.submit_prompt(window, cx)),
                        ),
                )
                .child(
                    ActionButton::new("git-prompt-cancel")
                        .xsmall()
                        .label(language::text(cx, "history.prompt.cancel"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.cancel_prompt(window, cx)),
                        ),
                ),
        )
    }

    /// A merge, rebase, cherry-pick or revert git stopped in: what to do next.
    fn render_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let op = self.read()?.in_progress?;
        let busy = self.busy.is_some();
        Some(
            ui::card()
                .flex_none()
                .mx_3()
                .mb_2()
                .px_3()
                .py_2()
                .border_color(ui::warning().opacity(0.35))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .xsmall()
                                .text_color(ui::warning()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(ui::fg())
                                .child(format!(
                                    "{} {}",
                                    language::text(cx, op.label_key()),
                                    language::text(cx, "history.banner.in_progress_suffix")
                                )),
                        )
                        .child(
                            ActionButton::new("git-continue")
                                .outline()
                                .xsmall()
                                .label(language::text(cx, "history.banner.continue"))
                                .disabled(busy)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.finish(op, false, cx)),
                                ),
                        )
                        .child(
                            ActionButton::new("git-abort")
                                .xsmall()
                                .label(language::text(cx, "history.banner.abort"))
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.confirm_abort(op, window, cx)
                                })),
                        ),
                ),
        )
    }

    fn lane_layout(&self) -> graph::LaneLayout {
        graph::LaneLayout::new(self.visible_lanes.get(), self.width.get())
    }

    fn sidebar_graph_geometry(&self) -> (graph::LaneLayout, f32, f32) {
        let width = self.width.get();
        let layout = graph::LaneLayout::sidebar(self.dock_lanes.len(), width);
        let viewport = layout.sidebar_viewport(width);
        let pan = self.graph_pan.clamp(0., layout.max_pan(viewport));
        (layout, viewport, pan)
    }

    fn pan_graph(&mut self, direction: f32, cx: &mut Context<Self>) {
        let (layout, viewport, pan) = self.sidebar_graph_geometry();
        self.graph_pan =
            (pan + direction * layout.pan_step(viewport)).clamp(0., layout.max_pan(viewport));
        cx.notify();
    }

    /// One horizontal navigator for the graph in every virtualized row.
    /// The subject, refs, avatar and time never move with these controls.
    fn render_graph_navigation(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.docked {
            return None;
        }
        let (layout, viewport, pan) = self.sidebar_graph_geometry();
        let max_pan = layout.max_pan(viewport);
        if max_pan <= 0.01 {
            return None;
        }
        let count = self.dock_lanes.len();
        let (first, last) = layout.visible_range(pan, viewport, count);
        Some(
            h_flex()
                .flex_none()
                .px_3()
                .gap_1()
                .h(rems(24. / 16.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(rems(ui::SIDEBAR_METADATA_SIZE / 16.))
                        .text_color(ui::muted())
                        .child(format!(
                            "{} {first}–{last} / {count}",
                            language::text(cx, "history.graph.lanes_prefix")
                        )),
                )
                .child(
                    ActionButton::new("history-graph-left")
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::ChevronLeft))
                        .disabled(pan <= 0.01)
                        .tooltip(language::text(cx, "history.graph.left"))
                        .on_click(cx.listener(|this, _, _, cx| this.pan_graph(-1., cx))),
                )
                .child(
                    ActionButton::new("history-graph-right")
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::ChevronRight))
                        .disabled(pan >= max_pan - 0.01)
                        .tooltip(language::text(cx, "history.graph.right"))
                        .on_click(cx.listener(|this, _, _, cx| this.pan_graph(1., cx))),
                ),
        )
    }

    fn graph_cell(&self, graph: RowGraph, lanes: &[usize]) -> Div {
        if self.docked {
            let (layout, viewport, pan) = self.sidebar_graph_geometry();
            return div()
                .relative()
                .flex_none()
                .w(px(viewport))
                .h_full()
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .left(px(-pan))
                        .top_0()
                        .w(px(layout.width))
                        .h_full()
                        .child(graph.compact(lanes).element(layout)),
                );
        }
        let layout = graph::LaneLayout::new(lanes.len(), self.width.get());
        div()
            .relative()
            .flex_none()
            .w(px(layout.width))
            .h_full()
            .overflow_hidden()
            .child(graph.compact(lanes).element(layout))
    }

    fn render_line(
        &self,
        ix: usize,
        line: Line,
        lanes: &[usize],
        first: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let measured = self.visible_lanes.clone();
        let count = lanes.len();
        let view = cx.entity_id();
        div()
            .relative()
            .w_full()
            .px_2()
            .child(self.render_row(ix, line, lanes, window, cx))
            // UniformList also calls its processor to measure a single row.
            // Publish the actual visible batch only when its first row paints.
            .when(first, |d| {
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, _, cx| {
                            if measured.replace(count) != count {
                                cx.notify(view);
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .into_any_element()
    }

    fn render_row(
        &self,
        ix: usize,
        line: Line,
        lanes: &[usize],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = h_flex()
            .id(("history-row", ix))
            .w_full()
            .h(rems(if self.docked {
                SIDEBAR_ROW_HEIGHT / 16.
            } else if self.fit(window) == Fit::Wide {
                ROW_HEIGHT / 16.
            } else {
                42. / 16.
            }))
            .pr_2()
            .gap_1()
            .rounded_lg();
        match line {
            Line::Uncommitted => {
                let weak = cx.entity().downgrade();
                row.child(self.graph_cell(RowGraph::uncommitted(), lanes))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .when(self.docked, |d| {
                                d.text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
                            })
                            .text_color(ui::faint())
                            .child(language::text(cx, "history.row.uncommitted")),
                    )
                    .context_menu(move |menu, _, cx| {
                        let weak = weak.clone();
                        menu.item(
                            PopupMenuItem::new(language::text(cx, "history.row.stash_changes"))
                                .icon(Icon::new(IconName::Archive))
                                .on_click(move |_, window, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        this.ask(Ask::Stash, String::new(), window, cx)
                                    });
                                }),
                        )
                    })
                    .into_any_element()
            }
            Line::Earlier(count) => row
                .role(Role::Button)
                .aria_label(language::text(cx, "history.row.earlier"))
                .cursor_pointer()
                .hover(|s| s.bg(ui::surface_hover()))
                .on_click(cx.listener(|this, _, _, cx| this.load_earlier(cx)))
                .child(
                    self.graph_cell(RowGraph::earlier(), lanes)
                        .when(!self.docked, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .w(px(graph::PAD * 2.))
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        div()
                                            .h(rems(18. / 16.))
                                            .min_w(rems(18. / 16.))
                                            .px_1()
                                            .rounded_full()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .bg(ui::info().opacity(0.16))
                                            .font_family(ui::mono())
                                            .text_size(ui::code_rems(10.))
                                            .text_color(ui::info())
                                            .child(count.to_string()),
                                    ),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .when(self.docked, |d| {
                            d.text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
                        })
                        .text_color(ui::faint())
                        .child(if self.docked {
                            format!("{} ({count})", language::text(cx, "history.row.earlier"))
                        } else {
                            language::text(cx, "history.row.earlier")
                        }),
                )
                .when(self.loading, |d| {
                    d.child(Spinner::new().xsmall().color(ui::muted()))
                })
                .test_support()
                .into_any_element(),
            Line::Commit(i, graph_index) => {
                self.render_commit(row, i, graph_index, lanes, window, cx)
            }
        }
    }

    /// The refs pointing at `commit` as chips: local branches (✓ on HEAD's,
    /// a globe when a remote branch of the same name is there too), remote
    /// branches no local one mirrors, then tags. `lane` names the branch the
    /// graph says this commit starts (from a merge's subject) when no ref
    /// does any more.
    fn ref_chips(
        &self,
        commit: &Commit,
        lane: Option<&str>,
        lane_color: Hsla,
        max: usize,
    ) -> Vec<AnyElement> {
        let current = self.read().and_then(|h| h.current.clone());
        let mut chips = Vec::new();
        let local: Vec<&String> = commit
            .refs
            .iter()
            .filter_map(|r| match r {
                RefLabel::Branch(name) => Some(name),
                _ => None,
            })
            .collect();
        for name in &local {
            let mirrored = commit.refs.iter().any(|r| {
                matches!(r, RefLabel::Remote(remote)
                    if remote.split_once('/').is_some_and(|(_, b)| b == name.as_str()))
            });
            let is_head = commit.head && current.as_deref() == Some(name.as_str());
            let color = if is_head { ui::accent() } else { lane_color };
            chips.push(
                ref_chip(
                    clip(name, max),
                    color,
                    is_head.then_some(IconName::Check),
                    // The dock's one chip keeps its room for the name.
                    (mirrored && !self.docked).then_some(IconName::Globe),
                )
                .into_any_element(),
            );
        }
        for label in &commit.refs {
            match label {
                RefLabel::Remote(remote)
                    if !remote
                        .split_once('/')
                        .is_some_and(|(_, b)| local.iter().any(|l| l.as_str() == b)) =>
                {
                    chips.push(
                        ref_chip(clip(remote, max), ui::muted(), Some(IconName::Globe), None)
                            .into_any_element(),
                    )
                }
                RefLabel::Tag(tag) => chips.push(
                    ref_chip(clip(tag, max), ui::info(), Some(IconName::Tag), None)
                        .into_any_element(),
                ),
                _ => {}
            }
        }
        if let Some(name) = lane
            && !commit.refs.iter().any(|r| match r {
                RefLabel::Branch(b) => b == name,
                RefLabel::Remote(r) => r.split_once('/').is_some_and(|(_, b)| b == name),
                RefLabel::Tag(_) => false,
            })
        {
            chips.push(ref_chip(clip(name, max), lane_color, None, None).into_any_element());
        }
        chips
    }

    fn render_commit(
        &self,
        row: Stateful<Div>,
        i: usize,
        graph_index: usize,
        lanes: &[usize],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let commit = &self.commits[i];
        let Some(graph_row) = self.graph.rows.get(graph_index) else {
            return row.into_any_element();
        };
        let filtering = self.filtering();
        let dirty_above =
            !filtering && i == 0 && matches!(self.lines.first(), Some(Line::Uncommitted));
        let selected = self.selected.as_ref() == Some(&commit.hash);
        let lane_color = graph::lane_color(graph_row.color);
        let fit = self.fit(window);

        let lane = graph_row
            .lane_tip
            .then_some(graph_row.branch.as_deref())
            .flatten();
        let mut chips = self.ref_chips(commit, lane, lane_color, usize::MAX);
        // The dock has room for one ref: the rest are counted, so two short
        // names never squeeze each other down to `…`.
        let hidden = if self.docked && chips.len() > 1 {
            chips.split_off(1).len()
        } else {
            0
        };
        let folded_count = self.folded_counts.get(&commit.hash).copied();
        let expanded = self.expanded_merges.contains(&commit.hash);
        let merge_hash = commit.hash.clone();
        // Filtered rows aren't neighbors in the graph: only their node.
        let graph = if filtering {
            RowGraph::node_only(graph_row, commit.head)
        } else {
            RowGraph::commit(graph_row, commit.head, dirty_above)
        };

        let card = CommitCard {
            commits: self.commits.clone(),
            index: i,
            branch: graph_row
                .branch
                .clone()
                .or_else(|| self.read().and_then(|h| h.branch().map(str::to_string))),
            now_ms: self.now_ms,
            docked: self.docked,
        };
        let hash = commit.hash.clone();
        let menu = self.commit_menu(i, cx);
        let subject = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_sm()
            .when(self.docked, |d| {
                d.text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
            })
            .text_color(if graph_row.mainline || filtering {
                ui::fg()
            } else {
                ui::muted()
            })
            .child(commit.subject.clone());
        let refs = h_flex()
            .id(("history-refs", i))
            .min_w_0()
            .overflow_hidden()
            .gap_1()
            .children(chips)
            .when(hidden > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(rems(ui::SIDEBAR_METADATA_SIZE / 16.))
                        .text_color(ui::faint())
                        .child(format!("+{hidden}")),
                )
            });
        let content = if self.docked {
            // Keep the subject and refs in one line; refs that don't fit
            // shorten with `…` (the commit card names the branch in full).
            h_flex()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .gap_1()
                .child(subject)
                .child(refs.max_w(relative(0.55)).flex_shrink_0())
                .into_any_element()
        } else if fit == Fit::Wide {
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(subject)
                .child(refs.max_w(relative(0.40)))
                .into_any_element()
        } else {
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(subject)
                .child(refs)
                .into_any_element()
        };
        row.role(Role::ListBoxOption)
            .aria_label(commit.subject.clone())
            .aria_selected(selected)
            .cursor_pointer()
            .when(selected, |d| d.bg(ui::raised()))
            .when(!selected, |d| d.hover(|s| s.bg(ui::surface_hover())))
            .on_click(cx.listener(move |this, _, _, cx| this.select(hash.clone(), cx)))
            .tooltip(move |_, cx| cx.new(|_| card.clone()).into())
            .context_menu(menu)
            .child(self.graph_cell(graph, lanes))
            .when_some(folded_count, |d, count| {
                d.child(
                    ActionButton::new(("git-fold-merge", i))
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(if expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        }))
                        .tooltip(format!(
                            "{} {count} {}",
                            if expanded {
                                language::text(cx, "history.row.merges_hide")
                            } else {
                                language::text(cx, "history.row.merges_show")
                            },
                            language::text(cx, "history.row.merges_suffix")
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_merge(merge_hash.clone(), cx);
                        })),
                )
            })
            .child(content)
            .child(
                h_flex()
                    .flex_none()
                    .when(fit == Fit::Wide, |d| d.w(rems(AUTHOR_WIDTH / 16.)))
                    .gap_1()
                    .child(avatar(
                        &commit.author,
                        super::avatars::picture(&commit.email, cx),
                        !commit.coauthors.is_empty(),
                        18.,
                    ))
                    .when(fit == Fit::Wide, |d| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(commit.author.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .w(rems(if self.docked {
                        SIDEBAR_TIME_WIDTH / 16.
                    } else {
                        TIME_WIDTH / 16.
                    }))
                    .whitespace_nowrap()
                    .text_left()
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(if self.docked {
                        ui::SIDEBAR_METADATA_SIZE
                    } else {
                        12.
                    }))
                    .text_color(ui::faint())
                    .child(short_time(self.now_ms, commit.time, cx)),
            )
            .when(fit == Fit::Wide, |d| {
                d.child(
                    div()
                        .flex_none()
                        .w(rems(SHA_WIDTH / 16.))
                        .whitespace_nowrap()
                        .text_right()
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(11.5))
                        .text_color(ui::faint())
                        .child(commit.short().to_string()),
                )
            })
            .into_any_element()
    }

    /// The right-click menu of a commit row. Rendering a row only captures
    /// the shared commit list and its index; the menu reads the rest when it
    /// opens.
    fn commit_menu(
        &self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> impl Fn(
        gpui_kit::component::menu::PopupMenu,
        &mut Window,
        &mut Context<gpui_kit::component::menu::PopupMenu>,
    ) -> gpui_kit::component::menu::PopupMenu
    + 'static {
        let weak = cx.entity().downgrade();
        let busy = self.busy.is_some();
        let history = self.read();
        let current = history.and_then(|h| h.current.clone());
        let has_remote = history.is_some_and(|h| !h.remotes.is_empty());
        let commits = self.commits.clone();
        move |menu, _, cx| {
            let commit = &commits[index];
            let hash = commit.hash.clone();
            let short = commit.short().to_string();
            let subject = commit.subject.clone();
            let head = commit.head;
            let merge = commit.is_merge();
            let branches: Vec<String> = commit
                .refs
                .iter()
                .filter_map(|r| match r {
                    RefLabel::Branch(name) if Some(name) != current.as_ref() => Some(name.clone()),
                    _ => None,
                })
                .collect();
            let tags: Vec<String> = commit
                .refs
                .iter()
                .filter_map(|r| match r {
                    RefLabel::Tag(tag) => Some(tag.clone()),
                    _ => None,
                })
                .collect();
            let target = current.clone().unwrap_or_else(|| "HEAD".into());
            // One menu row that runs `run` on the view.
            let row = |label: String, icon: IconName, enabled: bool, run: MenuAction| {
                let weak = weak.clone();
                PopupMenuItem::new(label)
                    .icon(Icon::new(icon))
                    .disabled(!enabled)
                    .on_click(move |_, window, cx| {
                        let run = run.clone();
                        let _ = weak.update(cx, |this, cx| run(this, window, cx));
                    })
            };
            let h = hash.clone();
            let mut menu = menu.item(row(
                language::text(cx, "history.menu.copy_sha"),
                IconName::Copy,
                true,
                Rc::new(move |this, _, cx| this.copy_hash(&h, cx)),
            ));
            let h = hash.clone();
            menu = menu.item(row(
                language::text(cx, "history.menu.copy_message"),
                IconName::Copy,
                true,
                Rc::new(move |this, _, cx| this.copy_message(h.clone(), cx)),
            ));
            menu = menu.separator();
            for branch in &branches {
                let b = branch.clone();
                menu = menu.item(row(
                    format!(
                        "{} {branch}",
                        language::text(cx, "history.menu.switch_prefix")
                    ),
                    IconName::GitBranch,
                    !busy,
                    Rc::new(move |this, _, cx| this.switch(b.clone(), cx)),
                ));
            }
            let h = hash.clone();
            menu = menu.item(row(
                language::text(cx, "history.menu.checkout"),
                IconName::GitCommitHorizontal,
                !busy,
                Rc::new(move |this, _, cx| this.checkout_detached(h.clone(), cx)),
            ));
            let (h, s) = (hash.clone(), short.clone());
            menu = menu.item(row(
                language::text(cx, "history.menu.new_branch_here"),
                IconName::GitBranchPlus,
                !busy,
                Rc::new(move |this, window, cx| {
                    let ask = Ask::Branch {
                        at: h.clone(),
                        label: s.clone(),
                    };
                    this.ask(ask, String::new(), window, cx)
                }),
            ));
            let (h, s) = (hash.clone(), short.clone());
            menu = menu.item(row(
                language::text(cx, "history.menu.new_tag_here"),
                IconName::Tag,
                !busy,
                Rc::new(move |this, window, cx| {
                    let ask = Ask::Tag {
                        at: h.clone(),
                        label: s.clone(),
                    };
                    this.ask(ask, String::new(), window, cx)
                }),
            ));
            menu = menu.separator();
            let h = hash.clone();
            menu = menu.item(row(
                language::text(cx, "history.menu.cherry_pick"),
                IconName::Cherry,
                !busy && !head,
                Rc::new(move |this, _, cx| this.cherry_pick(h.clone(), merge, cx)),
            ));
            let h = hash.clone();
            menu = menu.item(row(
                language::text(cx, "history.menu.revert"),
                IconName::Undo2,
                !busy,
                Rc::new(move |this, _, cx| this.revert(h.clone(), merge, cx)),
            ));
            let h = hash.clone();
            menu = menu.item(row(
                format!(
                    "{} {target} {}",
                    language::text(cx, "history.menu.reset_keep_prefix"),
                    language::text(cx, "history.menu.reset_keep_suffix")
                ),
                IconName::RefreshCw,
                !busy && !head,
                Rc::new(move |this, _, cx| this.reset(h.clone(), ResetMode::KeepChanges, cx)),
            ));
            let h = hash.clone();
            menu = menu.item(row(
                format!(
                    "{} {target} {}",
                    language::text(cx, "history.menu.reset_discard_prefix"),
                    language::text(cx, "history.menu.reset_discard_suffix")
                ),
                IconName::TriangleAlert,
                !busy,
                Rc::new(move |this, window, cx| this.confirm_reset_discard(h.clone(), window, cx)),
            ));
            if head {
                menu = menu.item(row(
                    language::text(cx, "history.menu.edit_message"),
                    IconName::Pencil,
                    !busy,
                    Rc::new(|this, window, cx| this.reword(window, cx)),
                ));
            }
            if !tags.is_empty() {
                menu = menu.separator();
                for tag in &tags {
                    let t = tag.clone();
                    menu = menu.item(row(
                        format!(
                            "{} {tag}",
                            language::text(cx, "history.menu.push_tag_prefix")
                        ),
                        IconName::ArrowUpFromLine,
                        !busy && has_remote,
                        Rc::new(move |this, _, cx| this.push_tag(t.clone(), cx)),
                    ));
                    let t = tag.clone();
                    menu = menu.item(row(
                        format!(
                            "{} {tag}…",
                            language::text(cx, "history.menu.delete_tag_prefix")
                        ),
                        IconName::Trash,
                        !busy,
                        Rc::new(move |this, window, cx| this.delete_tag(t.clone(), window, cx)),
                    ));
                }
            }
            let (s, subj) = (short.clone(), subject.clone());
            menu.separator().item(row(
                language::text(cx, "history.menu.explain"),
                IconName::Sparkles,
                true,
                Rc::new(move |this, window, cx| this.explain(&s, &subj, window, cx)),
            ))
        }
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.filtering() && self.lines.is_empty() {
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .py_8()
                .gap_2()
                .child(Icon::new(IconName::Search).text_color(ui::faint()))
                .child(
                    div()
                        .text_sm()
                        .text_color(ui::muted())
                        .child(language::text(cx, "history.list.no_match")),
                )
                .into_any_element();
        }
        let graph_width = self.lane_layout().width;
        let viewport = self.width.get().max(200.);
        // The full pane retains its horizontal list. In the sidebar, only
        // the graph and each row's ref strip may move horizontally.
        let row_width = viewport.max(graph_width + if viewport >= 640. { 440. } else { 180. });
        let list = div()
            .relative()
            .when(self.docked, |d| d.w_full())
            .when(!self.docked, |d| d.w(px(row_width)))
            .h_full()
            .flex_none()
            .child(
                uniform_list(
                    "history-list",
                    self.lines.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                        let lines = this.lines.clone();
                        let lanes = if this.docked {
                            this.dock_lanes.clone()
                        } else if this.filtering() {
                            vec![0]
                        } else {
                            graph::visible_lanes(range.clone().filter_map(|ix| match lines[ix] {
                                Line::Commit(_, graph_index) => this.graph.rows.get(graph_index),
                                _ => None,
                            }))
                        };
                        let first = range.start;
                        range
                            .map(|ix| {
                                this.render_line(ix, lines[ix], &lanes, ix == first, window, cx)
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .py_2()
                .track_scroll(&self.scroll),
            )
            .vertical_scrollbar(&self.scroll);
        div()
            .id("history-horizontal-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .when(!self.docked, |d| d.overflow_x_scroll())
            .child(list)
            .into_any_element()
    }

    fn render_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let state = |icon: IconName, text: String| {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .py_8()
                .gap_2()
                .child(Icon::new(icon).text_color(ui::faint()))
                .child(div().text_sm().text_color(ui::muted()).child(text))
                .into_any_element()
        };
        match &self.history {
            None => h_flex()
                .flex_1()
                .justify_center()
                .py_8()
                .gap_2()
                .text_sm()
                .text_color(ui::muted())
                .child(Spinner::new().small().color(ui::muted()))
                .child(language::text(cx, "history.body.reading"))
                .into_any_element(),
            Some(None) => state(
                IconName::FolderGit,
                language::text(cx, "history.body.not_a_repo"),
            ),
            Some(Some(_)) if self.commits.is_empty() => state(
                IconName::GitCommitHorizontal,
                language::text(cx, "history.body.no_commits"),
            ),
            Some(Some(_)) => v_flex()
                .flex_1()
                .min_h_0()
                .child(self.render_list(cx))
                .children(self.render_detail(window, cx))
                .children(self.render_activity(cx))
                .into_any_element(),
        }
    }

    /// The selected commit: who and when, its whole message and the files it
    /// changed; a file opens what the commit did to it.
    fn render_detail(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let commit = self.selected_commit()?;
        let detail = self.detail.as_ref().filter(|d| d.hash == commit.hash)?;
        let fit = self.fit(window);
        let body = detail.message.as_deref().and_then(|m| {
            m.split_once('\n')
                .map(|(_, rest)| rest.trim().to_string())
                .filter(|rest| !rest.is_empty())
        });
        let hash = commit.hash.clone();
        let header = h_flex()
            .gap_2()
            .child(avatar(
                &commit.author,
                super::avatars::picture(&commit.email, cx),
                !commit.coauthors.is_empty(),
                18.,
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(ui::fg())
                    .child(commit.author.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(ui::faint())
                    .child(relative_time(self.now_ms, commit.time * 1000, &|key| {
                        language::text(cx, key)
                    })),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(12.))
                    .text_color(ui::muted())
                    .child(commit.short().to_string()),
            )
            .child(
                ActionButton::new("git-detail-copy")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::Copy))
                    .tooltip(language::text(cx, "history.menu.copy_sha"))
                    .on_click(cx.listener(move |this, _, _, cx| this.copy_hash(&hash, cx))),
            )
            .child(
                ActionButton::new("git-detail-close")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::Close))
                    .tooltip(language::text(cx, "history.detail.close"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected = None;
                        this.detail = None;
                        cx.notify();
                    })),
            );
        let files: AnyElement = match &detail.files {
            None => h_flex()
                .gap_2()
                .text_xs()
                .text_color(ui::muted())
                .child(Spinner::new().xsmall().color(ui::muted()))
                .child(language::text(cx, "history.detail.reading_changes"))
                .into_any_element(),
            Some(files) if files.is_empty() => div()
                .text_xs()
                .text_color(ui::faint())
                .child(if commit.is_merge() {
                    language::text(cx, "history.detail.no_changes_first_parent")
                } else {
                    language::text(cx, "history.detail.no_file_changes")
                })
                .into_any_element(),
            Some(files) => v_flex()
                .gap_0p5()
                .child(ui::section_label(format!(
                    "{} {}",
                    files.len(),
                    if files.len() == 1 {
                        language::text(cx, "history.detail.file_changed")
                    } else {
                        language::text(cx, "history.detail.files_changed")
                    }
                )))
                .children(
                    files
                        .iter()
                        .enumerate()
                        .map(|(ix, file)| self.file_row(ix, file, fit, cx)),
                )
                .into_any_element(),
        };
        Some(
            v_flex()
                .relative()
                .flex_none()
                .max_h(relative(DETAIL_SHARE))
                .mx_2()
                .mb_1()
                .rounded_lg()
                .bg(ui::surface())
                .overflow_hidden()
                .child(
                    v_flex()
                        .id("git-detail")
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.detail_scroll)
                        .px_3()
                        .py_2()
                        .gap_2()
                        .child(header)
                        .child(
                            div()
                                .text_sm()
                                .when(self.docked, |d| {
                                    d.text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
                                })
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(ui::fg())
                                .child(commit.subject.clone()),
                        )
                        .when_some(body, |d, body| {
                            d.child(
                                div()
                                    .text_xs()
                                    .whitespace_normal()
                                    .text_color(ui::muted())
                                    .child(body),
                            )
                        })
                        .child(files),
                )
                .vertical_scrollbar(&self.detail_scroll)
                .into_any_element(),
        )
    }

    fn file_row(
        &self,
        ix: usize,
        file: &CommitFile,
        fit: Fit,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (dir, name) = match file.path.rsplit_once('/') {
            Some((dir, name)) => (format!("{dir}/"), name.to_string()),
            None => (String::new(), file.path.clone()),
        };
        let path = file.path.clone();
        let color = status_color(file.status);
        h_flex()
            .id(("git-file", ix))
            .role(Role::Button)
            .aria_label(file.path.clone())
            .h(rems(24. / 16.))
            .px_1p5()
            .gap_2()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(ui::surface_hover()))
            .on_click(
                cx.listener(move |this, _, window, cx| {
                    this.open_file_diff(path.clone(), window, cx)
                }),
            )
            .when_some(file.old_path.clone(), |d, old| {
                d.tooltip(move |window, cx| {
                    ui::tooltip(format!(
                        "{} {old}",
                        language::text(cx, "history.file.renamed_from_prefix")
                    ))
                    .build(window, cx)
                })
            })
            .child(
                div()
                    .flex_none()
                    .w(rems(14. / 16.))
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(11.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color)
                    .child(file.status.to_string()),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_xs()
                    .when(fit > Fit::Narrow, |d| {
                        d.child(
                            div()
                                .flex_shrink(100.)
                                .min_w_0()
                                .truncate()
                                .text_color(ui::faint())
                                .child(dir),
                        )
                    })
                    .child(
                        div()
                            .flex_none()
                            .truncate()
                            .text_color(ui::fg())
                            .child(name),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1p5()
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(11.))
                    .map(|d| match (file.added, file.removed) {
                        (Some(added), Some(removed)) => d
                            .child(div().text_color(ui::success()).child(format!("+{added}")))
                            .child(
                                div()
                                    .text_color(ui::danger())
                                    .child(format!("\u{2212}{removed}")),
                            ),
                        _ => d.child(
                            div()
                                .text_color(ui::faint())
                                .child(language::text(cx, "history.file.binary")),
                        ),
                    }),
            )
            .test_support()
            .into_any_element()
    }

    /// A year of activity as a grid of days under the list, like GitHub's
    /// contribution graph: this repository's commits, or the user's GitHub
    /// contributions. A narrow pane shows the most recent weeks that fit.
    fn render_activity(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use super::Source;
        use gentle_core::git::activity::{self, Unit, WEEKS};
        let source = self.activity_source;
        // Nothing until this repository's commits are read.
        self.repo_days.as_ref()?;
        let unit = match source {
            Source::Repository => Unit::Commits,
            Source::GitHub => Unit::Contributions,
        };
        // The card's margins and padding, and the weekday labels beside it.
        let available = (self.width.get() - 16. - 24. - ACTIVITY_LABELS - 6.).max(0.);
        let weeks =
            (((available + ACTIVITY_GAP) / (ACTIVITY_MIN + ACTIVITY_GAP)) as usize).clamp(1, WEEKS);
        let cell = ((available - (weeks - 1) as f32 * ACTIVITY_GAP) / weeks as f32)
            .clamp(ACTIVITY_MIN, ACTIVITY_MAX);
        let step = cell + ACTIVITY_GAP;
        let shown = self.activity.as_ref().map(|grid| grid.last(weeks));
        let shade = |level: u8| match level {
            0 => ui::well(),
            1 => ui::accent().opacity(0.3),
            2 => ui::accent().opacity(0.5),
            3 => ui::accent().opacity(0.75),
            _ => ui::accent(),
        };
        let swatch = |level: u8| {
            div()
                .flex_none()
                .size(px(cell))
                .rounded(px(2.))
                .bg(shade(level))
        };
        // While the GitHub calendar loads, or when it can't, the grid's room
        // holds a line saying so: the card keeps its height.
        let grid: AnyElement = match shown {
            Some(shown) => {
                let months = div().relative().h(px(14.)).children(
                    activity::month_labels(shown, &|key| language::text(cx, key))
                        .into_iter()
                        .map(|(column, name)| {
                            div()
                                .absolute()
                                .left(px(column as f32 * step))
                                .text_size(px(10.))
                                .text_color(ui::faint())
                                .child(name)
                        }),
                );
                let columns = h_flex().items_start().gap(px(ACTIVITY_GAP)).children(
                    shown.iter().enumerate().map(|(w, week)| {
                        v_flex()
                            .gap(px(ACTIVITY_GAP))
                            .children(week.iter().enumerate().map(|(d, day)| {
                                if day.future {
                                    return div().size(px(cell)).into_any_element();
                                }
                                let summary = activity::day_summary(day, unit, &|key| {
                                    language::text(cx, key)
                                });
                                swatch(day.level)
                                    .id(("git-activity-day", w * 7 + d))
                                    .hover(|s| s.border_1().border_color(ui::fg().opacity(0.6)))
                                    .tooltip(move |window, cx| {
                                        ui::tooltip(summary.clone()).build(window, cx)
                                    })
                                    .into_any_element()
                            }))
                    }),
                );
                v_flex().child(months).child(columns).into_any_element()
            }
            None => {
                let (busy, text) = match &self.github {
                    Some(Err(why)) if !self.github_loading => (false, why.clone()),
                    _ => (true, language::text(cx, "history.activity.reading_github")),
                };
                h_flex()
                    .h(px(14. + 7. * cell + 6. * ACTIVITY_GAP))
                    .gap_2()
                    .text_xs()
                    .text_color(ui::muted())
                    .when(busy, |d| {
                        d.child(Spinner::new().xsmall().color(ui::muted()))
                    })
                    .when(!busy, |d| {
                        d.child(
                            Icon::new(IconName::CircleAlert)
                                .xsmall()
                                .text_color(ui::warning()),
                        )
                    })
                    .child(div().min_w_0().whitespace_normal().child(text))
                    .into_any_element()
            }
        };
        // Mon, Wed and Fri beside their rows, as GitHub labels them.
        let weekdays = v_flex()
            .flex_none()
            .w(px(ACTIVITY_LABELS))
            .pt(px(14.))
            .gap(px(ACTIVITY_GAP))
            .children(
                [
                    "",
                    "history.activity.mon",
                    "",
                    "history.activity.wed",
                    "",
                    "history.activity.fri",
                    "",
                ]
                .into_iter()
                .map(|label| {
                    let label = if label.is_empty() {
                        String::new()
                    } else {
                        language::text(cx, label)
                    };
                    div()
                        .h(px(cell))
                        .flex()
                        .items_center()
                        .text_size(px(10.))
                        .text_color(ui::faint())
                        .child(label)
                }),
            );
        let view = cx.entity().downgrade();
        let login = match (&self.github, source) {
            (Some(Ok(calendar)), Source::GitHub) => Some(format!(
                "@{} {}",
                calendar.login,
                language::text(cx, "history.activity.on_github")
            )),
            _ => None,
        };
        let heading = match shown {
            Some(shown) => activity::heading(activity::total(shown), shown.len(), unit),
            None => language::text(cx, "history.activity.your_contributions"),
        };
        // The source switcher: the catalog's words for the repo and for GitHub.
        let switcher = vec![
            language::text(cx, "history.activity.source_repo"),
            language::text(cx, "history.activity.source_github"),
        ];
        let header = h_flex()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ui::fg())
                    .child(heading),
            )
            .child(ui::segmented(
                "git-activity-source",
                language::text(cx, "history.activity.source"),
                &switcher,
                Some(usize::from(source == Source::GitHub)),
                move |choice, _, cx| {
                    let source = if *choice == 1 {
                        Source::GitHub
                    } else {
                        Source::Repository
                    };
                    let _ = view.update(cx, |this, cx| this.set_activity_source(source, cx));
                },
            ));
        let legend = h_flex()
            .gap(px(ACTIVITY_GAP))
            .text_size(px(10.))
            .text_color(ui::faint())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when_some(login, |d, login| d.child(login)),
            )
            .child(
                div()
                    .mr_1()
                    .child(language::text(cx, "history.activity.less")),
            )
            .children((0..=4).map(swatch))
            .child(
                div()
                    .ml_1()
                    .child(language::text(cx, "history.activity.more")),
            );
        Some(
            v_flex()
                .flex_none()
                .mx_2()
                .mb_1()
                .px_3()
                .py_2()
                .gap_2()
                .rounded_lg()
                .bg(ui::surface())
                .child(header)
                .child(
                    h_flex()
                        .items_start()
                        .gap(px(6.))
                        .child(weekdays)
                        .child(grid),
                )
                .child(legend)
                .into_any_element(),
        )
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> Div {
        let line = |icon: Option<(IconName, Hsla)>, text: String, color: Hsla| {
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1p5()
                .text_xs()
                .when_some(icon, |d, (icon, tone)| {
                    d.child(Icon::new(icon).xsmall().text_color(tone))
                })
                .child(div().min_w_0().truncate().text_color(color).child(text))
        };
        let status = match (&self.busy, &self.outcome, self.read()) {
            (Some(doing), _, _) => h_flex()
                .flex_1()
                .gap_1p5()
                .text_xs()
                .text_color(ui::muted())
                .child(Spinner::new().xsmall().color(ui::muted()))
                .child(language::text(cx, doing)),
            (None, Some(Outcome::Done(text)), _) => line(
                Some((IconName::CircleCheck, ui::success())),
                text.clone(),
                ui::muted(),
            ),
            (None, Some(Outcome::Failed(text)), _) => line(
                Some((IconName::CircleAlert, ui::danger())),
                text.lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or(text)
                    .to_string(),
                ui::danger(),
            ),
            (None, None, Some(history)) if !self.commits.is_empty() => {
                let shown = self.matched;
                let of = language::text(cx, "history.footer.of");
                let text = if self.filtering() {
                    format!(
                        "{shown} {of} {} {}",
                        self.commits.len(),
                        language::text(cx, "history.footer.matching")
                    )
                } else if self.mode == GraphMode::Smart {
                    format!(
                        "{shown} {} · {} {} · {} {of} {} {}",
                        language::text(cx, "history.footer.visible"),
                        self.commits.len().saturating_sub(shown),
                        language::text(cx, "history.footer.folded"),
                        self.commits.len(),
                        history.total,
                        language::text(cx, "history.footer.loaded")
                    )
                } else {
                    format!(
                        "{} {} {of} {} commits",
                        language::text(cx, "history.footer.showing"),
                        self.commits.len(),
                        history.total
                    )
                };
                line(None, text, ui::muted())
            }
            _ => div().flex_1(),
        };
        // Inside a pane: separated by space, no line (the chrome has none).
        h_flex()
            .flex_none()
            .h(rems(32. / 16.))
            .px_4()
            .gap_2()
            .child(status)
    }
}

impl Render for HistoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(reason) = self.unavailable.clone() {
            return v_flex()
                .track_focus(&self.focus)
                .size_full()
                .min_h_0()
                .p_4()
                .gap_2()
                .text_xs()
                .text_color(ui::muted())
                .child(Icon::new(IconName::Monitor).small())
                .child(reason);
        }
        let width = self.width.clone();
        let view = cx.entity_id();
        v_flex()
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .min_h_0()
            // Measures the pane, so the next frame lays the rows out for it.
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let w = f32::from(bounds.size.width);
                        if (w - width.get()).abs() > 1. {
                            width.set(w);
                            cx.notify(view);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(self.render_header(window, cx))
            .when(self.integrated_git, |d| {
                d.child(self.render_git_sections(cx))
            })
            .children(self.render_toolbar(window, cx))
            .child(self.render_graph_modes(cx))
            .children(self.render_graph_navigation(cx))
            .children(self.render_prompt(cx))
            .children(self.render_banner(cx))
            .child(self.render_body(window, cx))
            .child(self.render_footer(cx))
    }
}

/// The card a commit row shows on hover: author and co-authors, the full
/// subject, then hash, changes, time and branch.
#[derive(Clone)]
struct CommitCard {
    commits: Rc<Vec<Commit>>,
    index: usize,
    branch: Option<String>,
    now_ms: i64,
    docked: bool,
}

impl Render for CommitCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let commit = &self.commits[self.index];
        let detail = |label: String, value: AnyElement| {
            h_flex()
                .gap_4()
                .justify_between()
                .text_xs()
                .child(div().flex_none().text_color(ui::muted()).child(label))
                .child(value)
        };
        let text = |value: String| {
            div()
                .min_w_0()
                .truncate()
                .text_color(ui::fg())
                .child(value)
                .into_any_element()
        };
        let changed = match commit.stat {
            Some(stat) => h_flex()
                .gap_1p5()
                .child(div().text_color(ui::fg()).child(format!(
                    "{} {}",
                    stat.files,
                    if stat.files == 1 {
                        language::text(cx, "history.card.file")
                    } else {
                        language::text(cx, "history.card.files")
                    }
                )))
                .child(
                    div()
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(12.))
                        .text_color(ui::success())
                        .child(format!("+{}", stat.insertions)),
                )
                .child(
                    div()
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(12.))
                        .text_color(ui::danger())
                        .child(format!("\u{2212}{}", stat.deletions)),
                )
                .into_any_element(),
            None if commit.is_merge() => text(format!(
                "{} {} {}",
                language::text(cx, "history.card.merge_of_prefix"),
                commit.parents.len(),
                if commit.parents.len() == 1 {
                    language::text(cx, "history.card.parent")
                } else {
                    language::text(cx, "history.card.parents")
                }
            )),
            None => text(language::text(cx, "history.card.nothing")),
        };
        let coauthors = (!commit.coauthors.is_empty()).then(|| {
            format!(
                "{} {}",
                language::text(cx, "history.card.coauthored_prefix"),
                commit.coauthors.join(", ")
            )
        });
        ui::island(cx).w(rems(320. / 16.)).child(
            v_flex()
                .p_3()
                .gap_3()
                .child(
                    h_flex()
                        .gap_3()
                        .child(avatar(
                            &commit.author,
                            super::avatars::picture(&commit.email, cx),
                            coauthors.is_some(),
                            30.,
                        ))
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(ui::fg())
                                        .child(commit.author.clone()),
                                )
                                .when_some(coauthors, |d, line| {
                                    d.child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(ui::muted())
                                            .child(line),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .text_size(rems(13. / 16.))
                        .text_color(ui::fg())
                        .child(commit.subject.clone()),
                )
                .when(self.docked && !commit.refs.is_empty(), |d| {
                    d.child(
                        v_flex()
                            .gap_1()
                            .child(ui::section_label(language::text(
                                cx,
                                "history.card.references",
                            )))
                            .children(commit.refs.iter().map(|label| {
                                let (name, color, icon) = match label {
                                    RefLabel::Branch(name) => (name, ui::fg(), IconName::GitBranch),
                                    RefLabel::Remote(name) => (name, ui::muted(), IconName::Globe),
                                    RefLabel::Tag(name) => (name, ui::info(), IconName::Tag),
                                };
                                h_flex()
                                    .items_start()
                                    .gap_1()
                                    .child(Icon::new(icon).xsmall().text_color(color))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .whitespace_normal()
                                            .text_size(rems(ui::SIDEBAR_METADATA_SIZE / 16.))
                                            .text_color(color)
                                            .child(name.clone()),
                                    )
                            })),
                    )
                })
                .child(
                    v_flex()
                        .gap_1p5()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(ui::well())
                        .child(detail(
                            language::text(cx, "history.card.commit"),
                            div()
                                .font_family(ui::mono())
                                .text_size(ui::code_rems(12.))
                                .text_color(ui::fg())
                                .child(commit.short().to_string())
                                .into_any_element(),
                        ))
                        .child(detail(language::text(cx, "history.card.changed"), changed))
                        .child(detail(
                            language::text(cx, "history.card.committed"),
                            text(relative_time(self.now_ms, commit.time * 1000, &|key| {
                                language::text(cx, key)
                            })),
                        ))
                        .when_some(self.branch.clone(), |d, branch| {
                            d.child(detail(
                                language::text(cx, "history.card.branch"),
                                text(branch),
                            ))
                        }),
                ),
        )
    }
}
