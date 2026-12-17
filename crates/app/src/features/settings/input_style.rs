//! Input style and conversation width for Configuration → Appearance: how
//! every agent tab's composer looks and how wide the conversation gets. The
//! choices live in `session::input_style` and `session::chat_width`; each
//! is drawn as a miniature while the page is wide enough (`previews.rs`).

use gentle_core::appearance_preview::Grid;
use gentle_core::chat_width::ChatWidth;
use gentle_core::input_style::InputStyle;
use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::SettingsView;
use super::layout::{section, setting, stacked};
use super::miniatures;
use super::previews::{Choice, Group, widen_note, with_summary};
use crate::features::session::{chat_width, input_style};
use crate::shared::{language, ui};

/// What each style is called, as the catalog key of its label.
fn label_key(style: InputStyle) -> &'static str {
    match style {
        InputStyle::Card => "settings.appearance.composer.choice_card",
        InputStyle::Bar => "settings.appearance.composer.choice_bar",
        InputStyle::Prompt => "settings.appearance.composer.choice_prompt",
        InputStyle::Pill => "settings.appearance.composer.choice_pill",
        InputStyle::Soft => "settings.appearance.composer.choice_soft",
    }
}

/// One line under the choice, as the catalog key of its summary.
fn summary_key(style: InputStyle) -> &'static str {
    match style {
        InputStyle::Card => "settings.appearance.composer.summary_card",
        InputStyle::Bar => "settings.appearance.composer.summary_bar",
        InputStyle::Prompt => "settings.appearance.composer.summary_prompt",
        InputStyle::Pill => "settings.appearance.composer.summary_pill",
        InputStyle::Soft => "settings.appearance.composer.summary_soft",
    }
}

impl SettingsView {
    pub(super) fn input_style_section(&self, cx: &mut Context<Self>) -> Div {
        let current = input_style::style(cx);
        let selected = InputStyle::ALL
            .iter()
            .position(|s| *s == current)
            .unwrap_or_default();
        let labels: Vec<String> = InputStyle::ALL
            .iter()
            .map(|style| language::text(cx, label_key(*style)))
            .collect();
        let title = language::text(cx, "settings.appearance.composer.input_style");
        let columns = Grid::INPUT.columns(self.preview_fit());
        let row = match columns {
            Some(columns) => {
                let choices = InputStyle::ALL
                    .iter()
                    .zip(labels)
                    .map(|(style, label)| Choice {
                        label: label.into(),
                        thumb: miniatures::input(*style).into_any_element(),
                        trailing: None,
                    })
                    .collect();
                stacked(
                    title.clone(),
                    None,
                    with_summary(
                        self.choice_grid(
                            Group::Input,
                            columns,
                            choices,
                            Some(selected),
                            |index, _, cx| input_style::set_style(InputStyle::ALL[index], cx),
                            cx,
                        ),
                        self.choice_summary(
                            Group::Input,
                            selected,
                            |index| summary_key(InputStyle::ALL[index]),
                            cx,
                        ),
                    ),
                )
            }
            None => setting(
                title.clone(),
                Some(language::text(cx, summary_key(current)).into()),
                ui::segmented(
                    "input-style",
                    title,
                    &labels,
                    Some(selected),
                    cx.listener(|_, index: &usize, _, cx| {
                        input_style::set_style(InputStyle::ALL[*index], cx);
                        cx.notify();
                    }),
                ),
            ),
        };
        section(
            IconName::MessageSquare,
            language::text(cx, "settings.appearance.composer.section"),
        )
        // Every row of a settings card has the card's width: this one
        // measures it for the page's miniatures.
        .child(row.relative().child(self.measure_previews(cx)))
        .when(columns.is_none(), |d| d.child(widen_note(cx)))
        .child(self.chat_width_row(cx))
    }

    /// Conversation width: the centered reading column, or the pane's.
    fn chat_width_row(&self, cx: &mut Context<Self>) -> Div {
        let current = chat_width::width(cx);
        let selected = ChatWidth::ALL
            .iter()
            .position(|w| *w == current)
            .unwrap_or_default();
        let labels = [
            language::text(cx, "settings.appearance.composer.width_reading"),
            language::text(cx, "settings.appearance.composer.width_full"),
        ];
        let summary_key = |width: ChatWidth| match width {
            ChatWidth::Reading => "settings.appearance.composer.width_summary_reading",
            ChatWidth::Full => "settings.appearance.composer.width_summary_full",
        };
        let title = language::text(cx, "settings.appearance.composer.width");
        match Grid::PAIR.columns(self.preview_fit()) {
            Some(columns) => {
                let input = input_style::style(cx);
                let choices = ChatWidth::ALL
                    .iter()
                    .zip(labels)
                    .map(|(width, label)| Choice {
                        label: label.into(),
                        thumb: miniatures::width(input, *width == ChatWidth::Reading)
                            .into_any_element(),
                        trailing: None,
                    })
                    .collect();
                stacked(
                    title.clone(),
                    None,
                    with_summary(
                        self.choice_grid(
                            Group::Width,
                            columns,
                            choices,
                            Some(selected),
                            |index, _, cx| chat_width::set_width(ChatWidth::ALL[index], cx),
                            cx,
                        ),
                        self.choice_summary(
                            Group::Width,
                            selected,
                            |index| summary_key(ChatWidth::ALL[index]),
                            cx,
                        ),
                    ),
                )
            }
            None => setting(
                title.clone(),
                Some(language::text(cx, summary_key(current)).into()),
                ui::segmented(
                    "chat-width",
                    title,
                    &labels,
                    Some(selected),
                    cx.listener(|_, index: &usize, _, cx| {
                        chat_width::set_width(ChatWidth::ALL[*index], cx);
                        cx.notify();
                    }),
                ),
            ),
        }
    }
}
