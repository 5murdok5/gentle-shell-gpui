//! Rendering: the sessions screen (toolbar, scope toggle, footer) and the
//! capped, filtered list of session rows, from the files or Gentle Shell,
//! each with its rename field or its rename and delete buttons.

use crate::shared::button::ActionButton;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gentle_core::sessions::{listed_title, project_name, relative_time};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Escape, Input};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::shared::ui::ScrollArea as _;
use crate::shared::{language, ui};

use super::view::Row;
use super::{Scope, SessionsEvent, SessionsView};

/// Most rows rendered at once; the search box narrows the rest.
const MAX_ROWS: usize = 200;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// What one row shows, whichever source listed it.
struct RowText {
    title: String,
    /// The title is a real name or message, not Pi's empty-session text.
    titled: bool,
    subtitle: Vec<String>,
    meta: Vec<String>,
    /// Another project's: it opens in a new tab.
    elsewhere: bool,
}

/// What a row's subtitle shows for the message that opened a session: its
/// first line, trimmed and cut, without the `Attached files:` block the
/// prompt carries (the files have no cards there, so a prompt of files reads
/// as their names).
pub(super) fn first_message_line(first: &str) -> String {
    gentle_core::text::first_line(gentle_core::attachments::summary(first).trim(), 90)
}

impl SessionsView {
    fn row_text(&self, row: Row, now: i64, cx: &App) -> RowText {
        match row {
            Row::File(session) => {
                let elsewhere = !session.cwd.as_os_str().is_empty() && session.cwd != self.cwd;
                let mut subtitle = Vec::new();
                if elsewhere || self.scope == Scope::All {
                    let (prefix, leaf) = ui::split_path(&session.cwd);
                    subtitle.push(format!("{prefix}{leaf}"));
                }
                if session.name.is_some()
                    && let Some(first) = &session.first_message
                {
                    subtitle.push(first_message_line(first));
                }
                let mut meta = Vec::new();
                if let Some(model) = &session.model {
                    meta.push(model.clone());
                }
                meta.push(format!(
                    "{}{} {}",
                    session.message_count,
                    if session.truncated { "+" } else { "" },
                    language::text(
                        cx,
                        if session.message_count == 1 {
                            "sessions.row.messages.one"
                        } else {
                            "sessions.row.messages.other"
                        }
                    )
                ));
                meta.push(relative_time(now, session.modified_ms, &|key| {
                    language::text(cx, key)
                }));
                RowText {
                    title: session.title(),
                    titled: session.name.is_some() || session.first_message.is_some(),
                    subtitle,
                    meta,
                    elsewhere,
                }
            }
            Row::Shell(entry) => {
                let elsewhere = entry.project != project_name(&self.cwd);
                let mut subtitle = Vec::new();
                if elsewhere || self.scope == Scope::All {
                    subtitle.push(entry.project.clone());
                }
                if entry.name.is_some() {
                    subtitle.push(first_message_line(&entry.first_message));
                }
                let mut meta = Vec::new();
                if let Some(count) = entry.message_count {
                    meta.push(format!(
                        "{count} {}",
                        language::text(
                            cx,
                            if count == 1 {
                                "sessions.row.messages.one"
                            } else {
                                "sessions.row.messages.other"
                            }
                        )
                    ));
                }
                meta.push(relative_time(now, entry.modified as i64, &|key| {
                    language::text(cx, key)
                }));
                RowText {
                    title: listed_title(entry.name.as_deref(), &entry.first_message),
                    titled: entry.name.is_some() || entry.message_count != Some(0),
                    subtitle,
                    meta,
                    elsewhere,
                }
            }
        }
    }

    /// `tooltips`: the rename and delete buttons' text, read once per list.
    fn render_row(
        &self,
        ix: usize,
        row: Row,
        now: i64,
        tooltips: &[SharedString; 2],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let current = self.is_current(row);
        let opening = matches!(row, Row::Shell(entry) if self.is_opening(entry));
        let current_chip = language::text(cx, "sessions.row.current");
        let new_tab_chip = language::text(cx, "sessions.row.new_tab");
        let text = self.row_text(row, now, cx);
        let title = SharedString::from(text.title);
        let renaming = self.renaming_input(row);
        let renaming_row = renaming.is_some();
        // One owned copy for every handler: they outlive the list.
        let target = Rc::new(row.target());
        let (rename_target, delete_target) = (target.clone(), target.clone());
        let (rename_title, delete_title) = (title.clone(), title.clone());
        let row = h_flex()
            .id(("session-row", ix))
            .role(Role::ListBoxOption)
            .aria_label(title.clone())
            .aria_selected(current)
            .debug_selector(move || format!("session-row-{ix}"))
            .group("session-row")
            .relative()
            .px_3()
            .py_2()
            .gap_3()
            .rounded_lg()
            .cursor_pointer()
            .when(current, |d| d.bg(ui::raised()))
            .when(!current, |d| d.hover(|d| d.bg(ui::surface_hover())))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.renaming.is_none() {
                    this.open_target(&target, cx)
                }
            }))
            .when(current, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(rems(10. / 16.))
                        .bottom(rems(10. / 16.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(ui::accent()),
                )
            })
            .child(
                div()
                    .flex_shrink_0()
                    .size(rems(30. / 16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_lg()
                    .bg(ui::well())
                    .border_1()
                    .border_color(ui::border_strong())
                    .when(opening, |d| {
                        d.child(Spinner::new().small().color(ui::accent()))
                    })
                    .when(!opening, |d| {
                        d.child(
                            Icon::new(if current {
                                IconName::Check
                            } else {
                                IconName::FileText
                            })
                            .small()
                            .text_color(if current {
                                ui::accent()
                            } else {
                                ui::muted()
                            }),
                        )
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .map(|d| match renaming {
                                Some(input) => d.child(
                                    ui::field()
                                        .flex_1()
                                        .min_w_0()
                                        .h(rems(26. / 16.))
                                        .on_action(cx.listener(|this, _: &Escape, window, cx| {
                                            this.finish_rename(false, window, cx)
                                        }))
                                        .child(
                                            div().flex_1().min_w_0().child(
                                                Input::new(&input).appearance(false).small(),
                                            ),
                                        )
                                        .child(
                                            ui::key_button("session-rename-enter", "↵")
                                                .aria_label(language::text(
                                                    cx,
                                                    "sessions.rename.tooltip",
                                                ))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.finish_rename(true, window, cx);
                                                }))
                                                .test_support(),
                                        ),
                                ),
                                None => d.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .text_color(if text.titled {
                                            ui::fg()
                                        } else {
                                            ui::faint()
                                        })
                                        .child(title),
                                ),
                            })
                            .when(current, |d| {
                                d.child(ui::chip(current_chip, ui::accent()).flex_shrink_0())
                            })
                            // Another machine's never open in a new tab here.
                            .when(
                                text.elsewhere
                                    && self.scope == Scope::All
                                    && self.machine.is_none(),
                                |d| d.child(ui::chip(new_tab_chip, ui::warning()).flex_shrink_0()),
                            ),
                    )
                    .when(!text.subtitle.is_empty(), |d| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(text.subtitle.join(" · ")),
                        )
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(rems(240. / 16.))
                    .truncate()
                    .text_xs()
                    .text_color(ui::faint())
                    .child(text.meta.join(" · ")),
            )
            // Shown on hover, in a space kept for them so the row never shifts.
            .child(
                h_flex()
                    .flex_none()
                    .gap_0p5()
                    .invisible()
                    .when(!renaming_row, |d| {
                        d.group_hover("session-row", |s| s.visible())
                    })
                    .child(
                        ActionButton::new(("session-rename", ix))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Pencil))
                            .tooltip(tooltips[0].clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.start_rename(
                                    &rename_target,
                                    rename_title.to_string(),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        ActionButton::new(("session-delete", ix))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Trash))
                            .tooltip(tooltips[1].clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_delete(
                                    &delete_target,
                                    delete_title.to_string(),
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
            .test_support();
        ui::appear(("session-row-in", ix), div().child(row))
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let empty = |text: String| {
            v_flex()
                .py_8()
                .items_center()
                .gap_2()
                .child(Icon::new(IconName::Inbox).text_color(ui::faint()))
                .child(div().text_sm().text_color(ui::muted()).child(text))
                .into_any_element()
        };
        if self.count() == 0 {
            if self.loading {
                return h_flex()
                    .py_8()
                    .justify_center()
                    .gap_2()
                    .text_sm()
                    .text_color(ui::muted())
                    .child(Spinner::new().small().color(ui::accent()))
                    .child(language::text(cx, "sessions.loading"))
                    .into_any_element();
            }
            return empty(match self.scope {
                Scope::Project => language::text(cx, "sessions.empty.project"),
                Scope::All => language::text(cx, "sessions.empty.all"),
            });
        }
        let visible = self.visible(cx);
        let more = self.has_more().then(|| {
            h_flex()
                .px_3()
                .pt_1()
                .debug_selector(|| "sessions-more".into())
                .child(
                    ActionButton::new("sessions-more")
                        .small()
                        .icon(Icon::new(IconName::ChevronDown))
                        .label(language::text(cx, "sessions.more.button"))
                        .loading(self.loading)
                        .on_click(cx.listener(|this, _, _, cx| this.list_page(true, cx))),
                )
        });
        if visible.is_empty() {
            return v_flex()
                .child(empty(if more.is_some() {
                    language::text(cx, "sessions.empty.filtered_more")
                } else {
                    language::text(cx, "sessions.empty.filtered")
                }))
                .children(more)
                .into_any_element();
        }
        let hidden = visible.len().saturating_sub(MAX_ROWS);
        let now = now_ms();
        let tooltips = [
            language::text(cx, "sessions.rename.tooltip"),
            language::text(cx, "sessions.delete.tooltip"),
        ]
        .map(SharedString::from);
        let rows: Vec<AnyElement> = visible
            .into_iter()
            .take(MAX_ROWS)
            .enumerate()
            .map(|(ix, s)| {
                self.render_row(ix, s, now, &tooltips, cx)
                    .into_any_element()
            })
            .collect();
        v_flex()
            .gap_0p5()
            .child(
                div()
                    .px_3()
                    .pb_1()
                    .child(ui::section_label(match self.scope {
                        Scope::Project => language::text(cx, "sessions.scope.project"),
                        Scope::All => language::text(cx, "sessions.section.all"),
                    })),
            )
            .children(rows)
            .when(hidden > 0, |d| {
                d.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_xs()
                        .text_color(ui::faint())
                        .child(format!(
                            "{hidden} {}",
                            language::text(cx, "sessions.more.hidden")
                        )),
                )
            })
            .children(more)
            .into_any_element()
    }
}

impl Render for SessionsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = self.scope == Scope::All;
        let count = self.count();
        let plus = if self.has_more() { "+" } else { "" };
        let reload = language::text(cx, "sessions.reload");
        let title = language::text(cx, "sessions.title");
        let subtitle_all = language::text(cx, "sessions.subtitle.all");
        let open_first = language::text(cx, "sessions.hint.open_first");
        let close_hint = language::text(cx, "sessions.hint.close");
        let new_session = language::text(cx, "sessions.new");
        let scope_labels = [
            (
                Scope::Project,
                IconName::Folder,
                language::text(cx, "sessions.scope.project"),
            ),
            (
                Scope::All,
                IconName::Globe,
                language::text(cx, "sessions.scope.all"),
            ),
        ];
        let toolbar = h_flex()
            .gap_2()
            .child(
                ui::field()
                    .flex_1()
                    .min_w_0()
                    .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
                    .child(Input::new(&self.filter).appearance(false).small()),
            )
            .child(ui::segmented_icons(
                "sessions-scope",
                language::text(cx, "sessions.scope"),
                &scope_labels.map(|(_, icon, label)| (icon, label)),
                Some(if self.scope == Scope::Project { 0 } else { 1 }),
                cx.listener(|this, index: &usize, _, cx| {
                    let scope = if *index == 0 {
                        Scope::Project
                    } else {
                        Scope::All
                    };
                    this.set_scope(scope, cx)
                }),
            ))
            .child(
                ActionButton::new("sessions-refresh")
                    .small()
                    .ghost()
                    .icon(Icon::new(IconName::RefreshCw))
                    .tooltip(reload)
                    .loading(self.loading && count > 0)
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            );
        let (prefix, leaf) = ui::split_path(&self.cwd);
        // Another machine's tab names it beside its folder there.
        let folder = match (&self.machine, self.cwd.as_os_str().is_empty()) {
            (Some(machine), true) => machine.clone(),
            (Some(machine), false) => format!("{prefix}{leaf} · {machine}"),
            (None, _) => format!("{prefix}{leaf}"),
        };
        let hint = |key: AnyElement, label: String| {
            h_flex()
                .gap_1p5()
                .text_xs()
                .text_color(ui::muted())
                .child(key)
                .child(label)
        };
        let (backdrop, panel) = ui::workspace_screen(Some(760.));
        backdrop.occlude().child(ui::pop_in(
            "sessions-screen",
            panel
                .w_full()
                .max_w(rems(760. / 16.))
                .child(
                    ui::screen_header()
                        .child(
                            Icon::new(IconName::FolderOpen)
                                .small()
                                .text_color(ui::muted()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ui::fg())
                                .child(title),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(if all { subtitle_all } else { folder }),
                        )
                        .when(count > 0, |d| {
                            d.child(ui::chip(format!("{count}{plus}"), ui::muted()).flex_shrink_0())
                        })
                        .child(
                            ActionButton::new("sessions-close")
                                .aria_label(language::text(cx, "ui.close"))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::X))
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(SessionsEvent::Close))),
                        ),
                )
                .child(
                    v_flex()
                        .px_4()
                        .pt_4()
                        .pb_3()
                        .gap_2()
                        .child(toolbar)
                        .when_some(self.error.clone(), |d, error| {
                            d.child(
                                h_flex()
                                    .gap_2()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(ui::danger())
                                    .child(
                                        Icon::new(IconName::CircleAlert).xsmall().flex_shrink_0(),
                                    )
                                    .child(div().min_w_0().child(error)),
                            )
                        }),
                )
                .child(
                    div()
                        .id("sessions-body")
                        .flex_1()
                        .min_h_0()
                        .scroll_y()
                        .px_2()
                        .pb_3()
                        .child(self.render_list(cx)),
                )
                .child(
                    h_flex()
                        .px_4()
                        .py_3()
                        .gap_4()
                        .border_t_1()
                        .border_color(ui::border())
                        .child(hint(
                            ui::key_button("sessions-open-first", "↵")
                                .aria_label(open_first.clone())
                                .on_click(cx.listener(|this, _, _, cx| this.open_first(cx)))
                                .test_support()
                                .into_any_element(),
                            open_first,
                        ))
                        .child(hint(
                            ui::key_button("sessions-close-hint", "esc")
                                .aria_label(close_hint.clone())
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(SessionsEvent::Close)))
                                .test_support()
                                .into_any_element(),
                            close_hint,
                        ))
                        .child(div().flex_1())
                        .child(
                            ActionButton::new("sessions-new")
                                .small()
                                .primary()
                                .icon(Icon::new(IconName::Plus))
                                .label(new_session)
                                .on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(SessionsEvent::NewSession)),
                                ),
                        ),
                ),
        ))
    }
}
