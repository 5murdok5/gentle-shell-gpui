//! Updates' Gentle Shell and Engram page: Gentle Shell, Pi and Engram's
//! update controls. What's new and the app's own update are sections of
//! their own.

use crate::shared::button::ActionButton;
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::features::updates::status::{
    Words, main_update_target, pi_update_available, status_rows,
};
use crate::shared::{language, ui};

use super::super::{
    SettingsView,
    layout::{actions, pending_row, row, section},
    snapshot::Snapshot,
    upgrade,
};

pub(super) fn backend_updates_section(
    view: &SettingsView,
    snapshot: &Snapshot,
    cx: &mut Context<SettingsView>,
) -> Div {
    // Until the launcher's probe answers, the versions and whether
    // gentle-ai manages the install (which every row below reads) aren't
    // known.
    if !view.load.probed() {
        return section(
            IconName::RefreshCw,
            language::text(cx, "settings.updates.backend.section"),
        )
        .child(pending_row(
            language::text(cx, "settings.updates.backend.versions"),
            language::text(cx, "settings.updates.backend.checking"),
        ));
    }
    let status = view.shell_updates.status.as_ref();
    let main = view.shell_update.main_commit(
        status.and_then(|status| main_update_target(&status.gentle_shell, snapshot.managed)),
    );
    let pi = status.is_some_and(|status| pi_update_available(status, snapshot.managed));
    let check = view.update_check();
    let check_label = if view.waiting_for_tab() {
        language::text(cx, "settings.updates.waiting_for_tab")
    } else if check == Some(true) {
        language::text(cx, "settings.updates.checking")
    } else {
        language::text(cx, "settings.updates.check")
    };
    let words = Words::read(cx);
    section(
        IconName::RefreshCw,
        language::text(cx, "settings.updates.backend.section"),
    )
    .child(row(
        language::text(cx, "settings.updates.backend.versions"),
        snapshot.versions.join(" · "),
    ))
    // The rows below come from the active tab's Shell; one that runs in
    // another environment has none that speak for this one.
    .when_some(view.status_elsewhere(cx), |card, note| {
        card.child(div().pt_2().text_xs().text_color(ui::muted()).child(note))
    })
    .children(
        status
            .into_iter()
            .flat_map(|status| status_rows(status, snapshot.managed, &words))
            .map(|(label, text)| row(label, text)),
    )
    .when_some(check, |card, checking| {
        card.child(
            actions().mt_2().child(
                ActionButton::new("shell-update-check")
                    .small()
                    .secondary()
                    .icon(Icon::new(IconName::RefreshCw))
                    .label(check_label)
                    .loading(checking)
                    .disabled(checking)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            ),
        )
    })
    .when_some(view.update_offer(snapshot), |card, offer| {
        card.child(view.render_update(offer, cx))
    })
    .when_some(main, |card, commit| {
        card.child(view.render_main_update(commit, cx))
    })
    .children(
        view.shell_update
            .result
            .as_ref()
            .map(|result| upgrade::upgrade_result(result, cx)),
    )
    .children(view.render_pi_update(pi, cx))
    .when(!view.load.updates_checked(), |card| {
        card.child(pending_row(
            language::text(cx, "settings.updates.backend.updates"),
            language::text(cx, "settings.updates.backend.checking_updates"),
        ))
    })
    .child(view.render_engram_update(snapshot.engram_update.clone(), cx))
}
