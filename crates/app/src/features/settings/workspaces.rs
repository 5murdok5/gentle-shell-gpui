//! The Workspaces section: how tabs are ordered inside each workspace
//! (`workspace::tab_order`) and what closing a workspace's last tab does
//! (`workspace::last_tab`).

use gentle_core::workspaces::{LastTabClose, TabOrder};
use gpui_kit::assets::IconName;
use gpui_kit::*;

use super::SettingsView;
use super::layout::{section, setting};
use crate::{
    features::workspace::{last_tab, tab_order},
    shared::{language, ui},
};

/// The option's text, as the catalog key of its label.
fn label_key(choice: LastTabClose) -> &'static str {
    match choice {
        LastTabClose::Ask => "settings.general.workspaces.choice_ask",
        LastTabClose::CloseWorkspace => "settings.general.workspaces.choice_close_workspace",
        LastTabClose::KeepOpen => "settings.general.workspaces.choice_keep_open",
    }
}

fn hint_key(choice: LastTabClose) -> &'static str {
    match choice {
        LastTabClose::Ask => "settings.general.workspaces.hint_ask",
        LastTabClose::CloseWorkspace => "settings.general.workspaces.hint_close_workspace",
        LastTabClose::KeepOpen => "settings.general.workspaces.hint_keep_open",
    }
}

fn order_label_key(order: TabOrder) -> &'static str {
    match order {
        TabOrder::Activity => "settings.general.workspaces.choice_order_activity",
        TabOrder::Opened => "settings.general.workspaces.choice_order_opened",
    }
}

fn order_hint_key(order: TabOrder) -> &'static str {
    match order {
        TabOrder::Activity => "settings.general.workspaces.hint_order_activity",
        TabOrder::Opened => "settings.general.workspaces.hint_order_opened",
    }
}

impl SettingsView {
    pub(super) fn workspaces_section(&self, cx: &mut Context<Self>) -> Div {
        let order = tab_order::choice(cx);
        let order_labels: Vec<String> = TabOrder::ALL
            .iter()
            .map(|order| language::text(cx, order_label_key(*order)))
            .collect();
        let choice = last_tab::choice(cx);
        let labels: Vec<String> = LastTabClose::ALL
            .iter()
            .map(|choice| language::text(cx, label_key(*choice)))
            .collect();
        section(
            IconName::LayoutDashboard,
            language::text(cx, "settings.general.workspaces.section"),
        )
        .child(setting(
            language::text(cx, "settings.general.workspaces.tab_order"),
            Some(language::text(cx, order_hint_key(order)).into()),
            ui::segmented(
                "workspaces-tab-order",
                language::text(cx, "settings.general.workspaces.tab_order"),
                &order_labels,
                TabOrder::ALL.iter().position(|o| *o == order),
                cx.listener(|_, index: &usize, _, cx| {
                    tab_order::set_choice(TabOrder::ALL[*index], cx);
                    cx.notify();
                }),
            ),
        ))
        .child(setting(
            language::text(cx, "settings.general.workspaces.last_tab_closes"),
            Some(language::text(cx, hint_key(choice)).into()),
            ui::segmented(
                "workspaces-last-tab",
                language::text(cx, "settings.general.workspaces.last_tab_closes"),
                &labels,
                LastTabClose::ALL.iter().position(|c| *c == choice),
                cx.listener(|_, index: &usize, _, cx| {
                    last_tab::set_choice(LastTabClose::ALL[*index], cx);
                    cx.notify();
                }),
            ),
        ))
    }
}
