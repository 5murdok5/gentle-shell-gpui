//! The profile list: one row per profile with its default and pin marks and
//! the Claude account Gentle Shell binds it to, the name entry and the New,
//! Duplicate, Rename and Delete buttons.

use crate::shared::button::ActionButton;
use gentle_core::profiles::PinRead;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::features::profiles::{Leave, NameMode, ProfilesView};
use crate::shared::language;
use crate::shared::ui;
use crate::shared::ui::ScrollArea as _;

impl ProfilesView {
    pub(super) fn render_profile_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pin_winner = self.pin_winner();
        let declared = match self.pin.as_ref().map(|p| &p.repo) {
            Some(PinRead::Valid(name)) => Some(name.clone()),
            _ => None,
        };
        let has_selection = self.selected.is_some();
        let count = self.file.profiles.len();
        v_flex()
            .w(rems(210. / 16.))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(ui::border())
            .child(
                h_flex()
                    .pl_4()
                    .pr_2()
                    .pt_3()
                    .pb_1()
                    .gap_2()
                    .child(ui::section_label(language::text(cx, "profiles.list.title")))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(ui::faint())
                            .child(count.to_string()),
                    )
                    .child(
                        ActionButton::new("profile-import")
                            .xsmall()
                            .ghost()
                            .icon(Icon::new(IconName::Download))
                            .tooltip(language::text(cx, "profiles.list.import"))
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.import_profile(cx))),
                    )
                    .child(
                        ActionButton::new("profile-export")
                            .xsmall()
                            .ghost()
                            .icon(Icon::new(IconName::Upload))
                            .tooltip(language::text(cx, "profiles.list.export"))
                            .disabled(self.busy || !has_selection)
                            .on_click(cx.listener(|this, _, _, cx| this.export_profile(cx))),
                    ),
            )
            .child(
                div()
                    .id("profiles-list")
                    .flex_1()
                    .min_h_0()
                    .scroll_y()
                    .px_2()
                    .pb_2()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .children(self.file.profiles.iter().enumerate().map(
                                |(ix, (name, config))| {
                                    let selected = self.selected.as_deref() == Some(name.as_str());
                                    let active = self.file.active.as_deref() == Some(name.as_str());
                                    let in_session =
                                        self.in_session.as_deref() == Some(name.as_str());
                                    let pinned = pin_winner.as_deref() == Some(name.as_str());
                                    let is_declared = declared.as_deref() == Some(name.as_str());
                                    let roles = config.roles().count();
                                    let account = self.claude_accounts.as_ref().and_then(|a| {
                                        a.account_for(name).map(|account| {
                                            (
                                                language::text(cx, "profiles.list.claude_account")
                                                    .replace("{}", account),
                                                a.is_configured(account),
                                            )
                                        })
                                    });
                                    let target = name.clone();
                                    let row = v_flex()
                                        .id(("profile", ix))
                                        .role(Role::Tab)
                                        .aria_label(SharedString::from(name.clone()))
                                        .aria_selected(selected)
                                        .px_2()
                                        .py_1p5()
                                        .gap_1()
                                        .rounded_lg()
                                        .cursor_pointer()
                                        .when(selected, |d| d.bg(ui::raised()))
                                        .when(!selected, |d| d.hover(|s| s.bg(ui::surface_hover())))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if this.selected.as_deref() != Some(target.as_str()) {
                                                this.leave(
                                                    Leave::Switch(target.clone()),
                                                    window,
                                                    cx,
                                                );
                                            }
                                        }))
                                        .child(
                                            h_flex()
                                                .gap_1p5()
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_sm()
                                                        .text_color(if selected {
                                                            ui::fg()
                                                        } else {
                                                            ui::muted()
                                                        })
                                                        .child(name.clone()),
                                                )
                                                .when(active, |d| {
                                                    d.child(
                                                        Icon::new(IconName::Star)
                                                            .xsmall()
                                                            .text_color(ui::accent()),
                                                    )
                                                })
                                                .when(pinned, |d| {
                                                    d.child(
                                                        Icon::new(IconName::GitBranch)
                                                            .xsmall()
                                                            .text_color(ui::warning()),
                                                    )
                                                }),
                                        )
                                        .child(
                                            h_flex()
                                                .flex_wrap()
                                                .gap_1()
                                                .child(
                                                    div().text_xs().text_color(ui::faint()).child(
                                                        format!(
                                                            "{roles} {}",
                                                            if roles == 1 {
                                                                language::text(
                                                                    cx,
                                                                    "profiles.list.role",
                                                                )
                                                            } else {
                                                                language::text(
                                                                    cx,
                                                                    "profiles.list.roles",
                                                                )
                                                            }
                                                        ),
                                                    ),
                                                )
                                                .when(in_session, |d| {
                                                    d.child(ui::chip(
                                                        language::text(
                                                            cx,
                                                            "profiles.chip.this_session",
                                                        ),
                                                        ui::success(),
                                                    ))
                                                })
                                                .when(active, |d| {
                                                    d.child(ui::chip(
                                                        language::text(cx, "profiles.chip.default"),
                                                        ui::accent(),
                                                    ))
                                                })
                                                .when(pinned, |d| {
                                                    d.child(ui::chip(
                                                        language::text(
                                                            cx,
                                                            "profiles.chip.this_repo",
                                                        ),
                                                        ui::warning(),
                                                    ))
                                                })
                                                .when(is_declared && !pinned, |d| {
                                                    d.child(ui::chip(
                                                        language::text(
                                                            cx,
                                                            "profiles.chip.declared",
                                                        ),
                                                        ui::info(),
                                                    ))
                                                }),
                                        )
                                        .when_some(account, |d, (label, configured)| {
                                            d.child(
                                                h_flex()
                                                    .min_w_0()
                                                    .gap_1()
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_xs()
                                                            .text_color(ui::muted())
                                                            .child(label),
                                                    )
                                                    .when(!configured, |d| {
                                                        d.child(
                                                            ui::chip(
                                                                language::text(
                                                                    cx,
                                                                    "profiles.chip.account_missing",
                                                                ),
                                                                ui::warning(),
                                                            )
                                                            .flex_none(),
                                                        )
                                                    }),
                                            )
                                        })
                                        .test_support();
                                    ui::appear(("profile-in", ix), div().child(row))
                                },
                            )),
                    ),
            )
            .child(
                v_flex()
                    .p_2()
                    .gap_2()
                    .border_t_1()
                    .border_color(ui::border())
                    .when_some(self.name_mode, |d, mode| {
                        let title = match mode {
                            NameMode::New => language::text(cx, "profiles.name.new"),
                            NameMode::Duplicate => format!(
                                "{}{}{}",
                                language::text(cx, "profiles.name.duplicate_prefix"),
                                self.selected.as_deref().unwrap_or_default(),
                                language::text(cx, "profiles.name.duplicate_suffix")
                            ),
                            NameMode::Rename => format!(
                                "{}{}{}",
                                language::text(cx, "profiles.name.rename_prefix"),
                                self.selected.as_deref().unwrap_or_default(),
                                language::text(cx, "profiles.name.rename_suffix")
                            ),
                        };
                        d.child(
                            v_flex()
                                .gap_1p5()
                                .child(div().text_xs().text_color(ui::muted()).child(title))
                                .child(
                                    ui::field().child(
                                        Input::new(&self.name_input).appearance(false).small(),
                                    ),
                                )
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .child(
                                            ActionButton::new("name-ok")
                                                .small()
                                                .outline()
                                                .icon(Icon::new(IconName::Check))
                                                .label(language::text(cx, "profiles.name.ok"))
                                                .disabled(self.busy)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.submit_name(window, cx)
                                                })),
                                        )
                                        .child(
                                            ActionButton::new("name-cancel")
                                                .small()
                                                .label(language::text(cx, "profiles.cancel"))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.name_mode = None;
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                    })
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_wrap()
                            .child(
                                ActionButton::new("profile-new")
                                    .small()
                                    .icon(Icon::new(IconName::Plus))
                                    .label(language::text(cx, "profiles.list.new"))
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.leave(Leave::New, window, cx)
                                    })),
                            )
                            .child(div().flex_1())
                            .child(
                                ActionButton::new("profile-duplicate")
                                    .small()
                                    .ghost()
                                    .icon(Icon::new(IconName::Copy))
                                    .tooltip(language::text(cx, "profiles.list.duplicate"))
                                    .disabled(self.busy || !has_selection)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.leave(Leave::Duplicate, window, cx)
                                    })),
                            )
                            .child(
                                ActionButton::new("profile-rename")
                                    .small()
                                    .ghost()
                                    .icon(Icon::new(IconName::Replace))
                                    .tooltip(language::text(cx, "profiles.list.rename"))
                                    .disabled(self.busy || !has_selection)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_name(NameMode::Rename, window, cx)
                                    })),
                            )
                            .child(
                                ActionButton::new("profile-delete")
                                    .small()
                                    .ghost()
                                    .icon(Icon::new(IconName::Trash))
                                    .tooltip(language::text(cx, "profiles.list.delete"))
                                    .disabled(self.busy || !has_selection)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.request_delete(cx)),
                                    ),
                            ),
                    ),
            )
    }
}
