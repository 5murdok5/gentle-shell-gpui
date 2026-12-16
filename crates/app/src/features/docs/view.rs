//! Render, after Setup & requirements: groups under a section label, each an
//! island of rows (icon, title and line, action on the right). Asking the
//! agent is a list of rows; the two that need a name open in place.

use crate::shared::button::ActionButton;
use gentle_core::docs::Standing;
use gpui_kit::assets::IconName;
use gpui_kit::base::A11yDisabledExt as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Ask, Doc, DocsEvent, DocsView, SkillState};
use crate::features::files::{DiagramRenderer, diagram_renderer, install_diagram_renderer};
use crate::shared::language;
use crate::shared::ui;
use crate::shared::ui::ScrollArea as _;

/// A section label over `body`.
fn labelled(label: impl Into<SharedString>, body: impl IntoElement) -> Div {
    v_flex()
        .gap_2()
        .child(div().px_1().child(ui::section_label(label)))
        .child(body)
}

/// A section label over an island of rows.
fn group(label: impl Into<SharedString>, rows: impl IntoElement, cx: &App) -> Div {
    labelled(label, ui::island(cx).p(rems(6. / 16.)).child(rows))
}

/// One row: a 20 px icon slot, title and line, and what goes on the right.
fn row(icon: AnyElement, title: impl Into<SharedString>, line: impl Into<SharedString>) -> Div {
    let title: SharedString = title.into();
    let line: SharedString = line.into();
    h_flex()
        .gap_3()
        .px_3()
        .py_2p5()
        .rounded(rems(ui::ISLAND_ROW / 16.))
        .child(
            div()
                .flex_none()
                .size_5()
                .flex()
                .items_center()
                .justify_center()
                .child(icon),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(ui::fg())
                        .child(title),
                )
                .child(div().text_xs().text_color(ui::muted()).child(line)),
        )
}

fn tone_icon(name: IconName, color: Hsla) -> AnyElement {
    Icon::new(name).small().text_color(color).into_any_element()
}

fn standing_chip(standing: Standing, cx: &App) -> Div {
    let color = match standing {
        Standing::Current => ui::success(),
        Standing::Stale => ui::warning(),
        Standing::Unverified => ui::muted(),
        Standing::Issues => ui::danger(),
    };
    ui::chip(language::text(cx, standing.label_key()), color)
}

impl Ask {
    fn icon(self) -> IconName {
        match self {
            Ask::Project => IconName::BookOpen,
            Ask::Feature => IconName::Layers,
            Ask::Decision => IconName::NotebookPen,
            Ask::Update => IconName::RefreshCw,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Ask::Project => "docs.ask.project_title",
            Ask::Feature => "docs.ask.feature_title",
            Ask::Decision => "docs.ask.decision_title",
            Ask::Update => "docs.ask.update_title",
        }
    }

    fn line(self) -> &'static str {
        match self {
            Ask::Project => "docs.ask.project_line",
            Ask::Feature => "docs.ask.feature_line",
            Ask::Decision => "docs.ask.decision_line",
            Ask::Update => "docs.ask.update_line",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Ask::Project => "docs-ask-project",
            Ask::Feature => "docs-ask-feature",
            Ask::Decision => "docs-ask-decision",
            Ask::Update => "docs-ask-update",
        }
    }
}

impl DocsView {
    fn render_setup(&self, cx: &mut Context<Self>) -> Div {
        // The docs skill, in Gentle Shell.
        let skill_ok = self.skill_ready();
        let skill_repo = super::SKILL_SOURCE.trim_start_matches("git:");
        let skill_line = match &self.skill {
            SkillState::Missing => format!(
                "{} {skill_repo} {}",
                language::text(cx, "docs.skill.line_missing_prefix"),
                language::text(cx, "docs.skill.line_missing_suffix"),
            ),
            SkillState::Installing => language::text(cx, "docs.skill.installing"),
            SkillState::JustInstalled => language::text(cx, "docs.skill.installed"),
            SkillState::Ready(_) => format!(
                "{} {skill_repo}.",
                language::text(cx, "docs.skill.ready_prefix")
            ),
            SkillState::Failed(error) => {
                format!("{} {error}", language::text(cx, "docs.failed_prefix"))
            }
        };
        let skill_icon = match &self.skill {
            SkillState::Failed(_) => tone_icon(IconName::CircleX, ui::danger()),
            _ if skill_ok => tone_icon(IconName::CircleCheck, ui::success()),
            _ => tone_icon(IconName::BookOpen, ui::muted()),
        };
        let installing_skill = matches!(self.skill, SkillState::Installing);
        let skill = row(
            skill_icon,
            language::text(cx, "docs.skill.title"),
            skill_line,
        )
        .when(skill_ok, |d| d.bg(ui::success().opacity(0.08)))
        .when(!skill_ok, |d| {
            d.child(
                ActionButton::new("docs-install-skill")
                    .small()
                    .primary()
                    .icon(Icon::new(if matches!(self.skill, SkillState::Failed(_)) {
                        IconName::RefreshCw
                    } else {
                        IconName::ArrowDown
                    }))
                    .label(language::text(
                        cx,
                        if installing_skill {
                            "docs.action.installing"
                        } else if matches!(self.skill, SkillState::Failed(_)) {
                            "docs.action.retry"
                        } else {
                            "docs.action.install"
                        },
                    ))
                    .loading(installing_skill)
                    .disabled(installing_skill)
                    .on_click(cx.listener(|this, _, _, cx| this.install_skill(cx))),
            )
        });
        // The diagram renderer, in the app.
        let renderer = diagram_renderer(cx).clone();
        let renderer_ok = matches!(renderer, DiagramRenderer::Ready(_));
        let installing = matches!(renderer, DiagramRenderer::Installing(_));
        let renderer_source = crate::features::setup::diagram_renderer_source();
        let renderer_line = match &renderer {
            DiagramRenderer::Missing => format!(
                "{} ({renderer_source}), {}",
                language::text(cx, "docs.renderer.line_missing_prefix"),
                language::text(cx, "docs.renderer.line_missing_suffix"),
            ),
            DiagramRenderer::Installing(progress) => progress.clone(),
            DiagramRenderer::Ready(_) => format!(
                "{} {renderer_source}.",
                language::text(cx, "docs.renderer.ready_prefix")
            ),
            DiagramRenderer::Failed(error) => {
                format!("{} {error}", language::text(cx, "docs.failed_prefix"))
            }
        };
        let renderer_icon = match &renderer {
            DiagramRenderer::Ready(_) => tone_icon(IconName::CircleCheck, ui::success()),
            DiagramRenderer::Failed(_) => tone_icon(IconName::CircleX, ui::danger()),
            _ => tone_icon(IconName::Workflow, ui::muted()),
        };
        let diagrams = row(
            renderer_icon,
            language::text(cx, "docs.renderer.title"),
            renderer_line,
        )
        .when(renderer_ok, |d| d.bg(ui::success().opacity(0.08)))
        .when(!renderer_ok, |d| {
            d.child(
                ActionButton::new("docs-install-renderer")
                    .small()
                    .icon(Icon::new(
                        if matches!(renderer, DiagramRenderer::Failed(_)) {
                            IconName::RefreshCw
                        } else {
                            IconName::ArrowDown
                        },
                    ))
                    .label(language::text(
                        cx,
                        if installing {
                            "docs.action.installing"
                        } else if matches!(renderer, DiagramRenderer::Failed(_)) {
                            "docs.action.retry"
                        } else {
                            "docs.action.install"
                        },
                    ))
                    .loading(installing)
                    .disabled(installing)
                    .on_click(|_, _, cx| install_diagram_renderer(cx)),
            )
        });
        group(
            language::text(cx, "docs.setup.section"),
            v_flex().gap_1().child(skill).child(diagrams),
            cx,
        )
    }

    fn render_ask(&self, ask: Ask, cx: &mut Context<Self>) -> AnyElement {
        let ready = self.skill_ready();
        let open = self.asking == Some(ask);
        let icon = tone_icon(ask.icon(), if ready { ui::accent() } else { ui::faint() });
        let line = row(
            icon,
            language::text(cx, ask.title()),
            language::text(cx, ask.line()),
        )
        .when(!open, |d| {
            d.child(
                Icon::new(IconName::ChevronRight)
                    .xsmall()
                    .text_color(ui::faint()),
            )
        });
        if !open {
            return line
                .id(ask.id())
                .role(Role::Button)
                .aria_label(language::text(cx, ask.title()))
                .aria_expanded(false)
                .when(ready, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(ui::surface_hover()))
                        .on_click(cx.listener(move |this, _, window, cx| this.ask(ask, window, cx)))
                })
                .when(!ready, |d| d.opacity(0.6))
                .test_support()
                .a11y_disabled(!ready)
                .into_any_element();
        }
        let typed = !self.name.read(cx).value().trim().is_empty();
        v_flex()
            .rounded(rems(ui::ISLAND_ROW / 16.))
            .bg(ui::surface_hover())
            .pb_2p5()
            .child(line)
            .child(
                h_flex()
                    .pl(rems(44. / 16.))
                    .pr_3()
                    .gap_2()
                    .child(
                        ui::field()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.name).appearance(false).small()),
                    )
                    .child(
                        ActionButton::new("docs-ask-cancel")
                            .small()
                            .label(language::text(cx, "docs.ask.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_ask(cx))),
                    )
                    .child(
                        ActionButton::new("docs-ask-run")
                            .small()
                            .outline()
                            .icon(Icon::new(IconName::ArrowRight))
                            .label(language::text(cx, "docs.ask.run"))
                            .disabled(!typed)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_asks(&self, cx: &mut Context<Self>) -> Div {
        let rows: Vec<AnyElement> = Ask::ALL
            .into_iter()
            .map(|ask| self.render_ask(ask, cx))
            .collect();
        group(
            language::text(cx, "docs.ask.section"),
            v_flex().gap_1().children(rows),
            cx,
        )
        .when(!self.skill_ready(), |d| {
            d.child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(ui::faint())
                    .child(language::text(cx, "docs.ask.install_hint")),
            )
        })
        .when(self.skill_ready(), |d| {
            d.child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(ui::faint())
                    .child(language::text(cx, "docs.ask.each_hint")),
            )
        })
    }

    fn render_docs(&self, cx: &mut Context<Self>) -> Div {
        let section = language::text(cx, "docs.documents.section");
        let Some(docs) = &self.docs else {
            return labelled(
                section,
                h_flex()
                    .px_1()
                    .gap_2()
                    .text_sm()
                    .text_color(ui::muted())
                    .child(Spinner::new().small().color(ui::accent()))
                    .child(language::text(cx, "docs.documents.reading")),
            );
        };
        if docs.is_empty() {
            return labelled(
                section,
                v_flex()
                    .items_center()
                    .py_8()
                    .gap_2()
                    .child(Icon::new(IconName::BookOpen).text_color(ui::faint()))
                    .child(div().text_sm().text_color(ui::muted()).child(format!(
                        "{} “{}” {}",
                        language::text(cx, "docs.documents.empty_prefix"),
                        language::text(cx, Ask::Project.title()),
                        language::text(cx, "docs.documents.empty_suffix"),
                    ))),
            );
        }
        let attention = docs
            .iter()
            .filter(|d| d.standing.is_some_and(|s| s != Standing::Current))
            .count();
        let summary = match (&self.check_note, attention) {
            (Some(note), _) => note.clone(),
            (None, 0) => format!(
                "{} {}{}.",
                docs.len(),
                language::text(cx, "docs.documents.all_current"),
                self.head
                    .as_ref()
                    .map(|h| format!(" {} {h}", language::text(cx, "docs.documents.at")))
                    .unwrap_or_default()
            ),
            (None, n) => format!(
                "{} {} {n} {} “{}” {}",
                docs.len(),
                language::text(cx, "docs.documents.attention_prefix"),
                language::text(cx, "docs.documents.need_attention"),
                language::text(cx, Ask::Update.title()),
                language::text(cx, "docs.documents.attention_suffix"),
            ),
        };
        let rows: Vec<AnyElement> = docs
            .iter()
            .enumerate()
            .map(|(ix, doc)| {
                self.render_doc(ix, doc, cx)
                    .test_support()
                    .into_any_element()
            })
            .collect();
        group(section, v_flex().gap_1().children(rows), cx).child(
            div()
                .px_1()
                .text_xs()
                .text_color(ui::faint())
                .child(summary),
        )
    }

    fn render_doc(&self, ix: usize, doc: &Doc, cx: &mut Context<Self>) -> Stateful<Div> {
        let path = doc.path.clone();
        let icon = match doc.standing {
            Some(Standing::Current) => tone_icon(IconName::FileText, ui::success()),
            Some(Standing::Stale) => tone_icon(IconName::FileText, ui::warning()),
            Some(Standing::Issues) => tone_icon(IconName::FileText, ui::danger()),
            _ => tone_icon(IconName::FileText, ui::muted()),
        };
        let line = match doc.notes.first() {
            Some(note) => format!("{} · {note}", doc.relative),
            None => doc.relative.clone(),
        };
        h_flex()
            .id(("docs-doc", ix))
            .role(Role::Button)
            .aria_label(doc.title.clone())
            .gap_3()
            .px_3()
            .py_2()
            .rounded(rems(ui::ISLAND_ROW / 16.))
            .cursor_pointer()
            .hover(|s| s.bg(ui::surface_hover()))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(DocsEvent::Open(path.clone()))))
            .child(
                div()
                    .flex_none()
                    .size_5()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .text_color(ui::fg())
                            .child(doc.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(ui::code_rems(12.))
                            .font_family(ui::mono())
                            .text_color(ui::faint())
                            .child(line),
                    ),
            )
            .children(doc.standing.map(|standing| standing_chip(standing, cx)))
    }
}

impl Render for DocsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let folder = self
            .root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.root.display().to_string());
        let loading = self.docs.is_none();
        let (backdrop, panel) = ui::workspace_screen(Some(760.));
        backdrop.occlude().child(ui::pop_in(
            "docs-screen",
            panel
                .w_full()
                .max_w(rems(760. / 16.))
                .child(
                    ui::screen_header()
                        .child(
                            Icon::new(IconName::BookOpen)
                                .small()
                                .text_color(ui::muted()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ui::fg())
                                .child(language::text(cx, "docs.header.title")),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(format!(
                                    "{folder}/docs{}",
                                    language::text(cx, "docs.header.subtitle_suffix")
                                )),
                        )
                        .child(
                            ActionButton::new("docs-refresh")
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::RefreshCw))
                                .tooltip(language::text(cx, "docs.header.refresh_tooltip"))
                                .loading(loading)
                                .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                        )
                        .child(
                            ActionButton::new("docs-close")
                                .aria_label(language::text(cx, "ui.close"))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::X))
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(DocsEvent::Close))),
                        ),
                )
                .child(
                    div().id("docs-body").flex_1().min_h_0().scroll_y().child(
                        v_flex()
                            .gap_5()
                            .px_6()
                            .py_5()
                            .child(self.render_setup(cx))
                            .child(self.render_asks(cx))
                            .child(self.render_docs(cx)),
                    ),
                ),
        ))
    }
}
