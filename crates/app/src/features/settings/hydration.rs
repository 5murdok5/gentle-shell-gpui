//! The Water reminder section: on or off, how often, and a preview.

use crate::shared::button::ActionButton;
use gentle_core::hydration::{INTERVALS, Reminder};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::*;

use super::SettingsView;
use super::layout::{actions, control, section, setting, switch};
use crate::{
    features::hydration,
    shared::{language, ui},
};

impl SettingsView {
    pub(super) fn hydration_section(&self, cx: &mut Context<Self>) -> Div {
        let reminder = hydration::reminder(cx);
        let every: Vec<String> = INTERVALS
            .iter()
            .map(|minutes| hydration::label(cx, *minutes))
            .collect();
        section(
            IconName::Droplets,
            language::text(cx, "settings.notifications.hydration.section"),
        )
        .child(setting(
            language::text(cx, "settings.notifications.hydration.reminder"),
            Some(language::text(cx, "settings.notifications.hydration.hint").into()),
            switch(
                "hydration-enabled",
                reminder.enabled,
                cx.listener(|_, on: &bool, _, cx| {
                    let reminder = hydration::reminder(cx);
                    hydration::set(
                        Reminder {
                            enabled: *on,
                            ..reminder
                        },
                        cx,
                    );
                    cx.notify();
                }),
            ),
        ))
        .child(control(
            language::text(cx, "settings.notifications.hydration.every"),
            !reminder.enabled,
            ui::segmented(
                "hydration-every",
                language::text(cx, "settings.notifications.hydration.every"),
                &every,
                INTERVALS.iter().position(|m| *m == reminder.every_minutes),
                cx.listener(|_, index: &usize, _, cx| {
                    let reminder = hydration::reminder(cx);
                    hydration::set(
                        Reminder {
                            every_minutes: INTERVALS[*index],
                            ..reminder
                        },
                        cx,
                    );
                    cx.notify();
                }),
            ),
        ))
        .child(
            actions().child(
                ActionButton::new("hydration-preview")
                    .secondary()
                    .small()
                    .icon(Icon::new(IconName::Droplets))
                    .label(language::text(
                        cx,
                        "settings.notifications.hydration.show_now",
                    ))
                    .on_click(|_, _, cx| hydration::show(cx)),
            ),
        )
    }
}
