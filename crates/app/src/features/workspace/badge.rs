//! A workspace's badge: its initials or a chosen icon, on a theme color (one
//! its name picks, or one chosen), as the sidebar and the title bar's
//! workspace chip show it. The workspace menu's "Badge…" item opens the
//! picker for both icon and color.

use super::*;
use crate::features::workspaces::{BadgeColor, BadgeIcon, ProjectGroupStyle};
use crate::shared::button::ActionButton;
use crate::shared::language;

/// The picker's width, in px at 100 %: eight 30 px cells and their gaps.
const PICKER_WIDTH: f32 = 300.;
const CELL: f32 = 30.;

/// What a workspace's badge shows and in which color.
#[derive(Clone)]
pub(super) struct Mark {
    name: SharedString,
    badge: Badge,
    /// A project group's image logo, shown in place of the glyph.
    logo: Option<PathBuf>,
}

/// What the badge picker edits: a workspace, by index, or a project group,
/// by name.
#[derive(Clone, PartialEq)]
pub(super) enum BadgeTarget {
    Workspace(usize),
    Group(String),
}

/// Where a project group's copied logos live: `<app data>/group-logos/`.
/// Resolved once: every header with a logo asks for it on each render.
pub(super) fn group_logo_dir() -> Option<PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| crate::shared::data_dir::app().map(|dir| dir.join("group-logos")))
        .clone()
}

/// A saved logo's path. Only plain file names the app wrote are accepted.
pub(super) fn group_logo_path(file: &str) -> Option<PathBuf> {
    let plain = !file.is_empty()
        && file.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
        && !file.starts_with('.');
    plain
        .then(|| group_logo_dir().map(|dir| dir.join(file)))
        .flatten()
}

/// Copy the image at `path` into [`group_logo_dir`] under a name taken from
/// its contents; the file name to save. Not an image, or too large: an error,
/// and nothing is written.
pub(super) fn save_group_logo(path: &Path) -> anyhow::Result<String> {
    use sha2::{Digest as _, Sha256};
    let size = std::fs::metadata(path)?.len();
    anyhow::ensure!(
        size <= gentle_core::workspaces::LOGO_MAX_BYTES as u64,
        "the image is too large"
    );
    let bytes = std::fs::read(path)?;
    let extension = gentle_core::workspaces::logo_extension(&bytes)
        .ok_or_else(|| anyhow::anyhow!("not a PNG, JPEG, GIF, WebP, ICO or SVG image"))?;
    let hash: String = Sha256::digest(&bytes)[..12]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let file = format!("{hash}.{extension}");
    let dir = group_logo_dir().ok_or_else(|| anyhow::anyhow!("no app data folder"))?;
    std::fs::create_dir_all(&dir)?;
    let target = dir.join(&file);
    if !target.exists() {
        std::fs::write(&target, &bytes)?;
    }
    Ok(file)
}

impl Mark {
    pub fn of(space: &Space) -> Self {
        Self {
            name: space.name.clone().into(),
            badge: space.badge,
            logo: None,
        }
    }

    /// A project group's mark: its own badge or logo, else its initials. A
    /// logo that fails to load (say, its file was removed) shows the badge.
    pub fn group(name: &str, style: Option<&ProjectGroupStyle>) -> Self {
        Self {
            name: name.to_string().into(),
            badge: style.map(|style| style.badge).unwrap_or_default(),
            logo: style
                .and_then(|style| style.logo.as_deref())
                .and_then(group_logo_path),
        }
    }

    /// The chosen color, else the one the name picks; both follow the theme.
    pub fn hue(&self) -> Hsla {
        badge_hue(
            self.badge
                .color
                .unwrap_or_else(|| BadgeColor::for_name(&self.name)),
        )
    }

    /// The chosen icon, or the first `letters` initials, about `size` px
    /// tall, in `color`.
    pub fn glyph(&self, size: f32, letters: usize, color: Hsla) -> AnyElement {
        let Some(logo) = &self.logo else {
            return self.badge_glyph(size, letters, color);
        };
        let badge = Self {
            name: self.name.clone(),
            badge: self.badge,
            logo: None,
        };
        img(logo.clone())
            .size(rems(size * 1.5 / 16.))
            .rounded(rems(3. / 16.))
            .with_fallback(move || badge.badge_glyph(size, letters, color))
            .into_any_element()
    }

    fn badge_glyph(&self, size: f32, letters: usize, color: Hsla) -> AnyElement {
        match self.badge.icon {
            Some(icon) => Icon::new(icon.icon())
                .size(rems(size * 1.15 / 16.))
                .text_color(color)
                .into_any_element(),
            None => div()
                .text_size(rems(size / 16.))
                .font_weight(FontWeight::BOLD)
                .line_height(relative(1.))
                .text_color(color)
                .child(initials(&self.name, letters))
                .into_any_element(),
        }
    }
}

pub(super) fn badge_hue(color: BadgeColor) -> Hsla {
    match color {
        BadgeColor::Accent => ui::accent(),
        BadgeColor::Info => ui::info(),
        BadgeColor::Teal => ui::teal(),
        BadgeColor::Success => ui::success(),
        BadgeColor::Champagne => ui::champagne(),
        BadgeColor::Warning => ui::warning(),
        BadgeColor::Danger => ui::danger(),
        BadgeColor::Purple => ui::purple(),
    }
}

/// The first letters of a workspace's first `words` words, uppercase.
pub(super) fn initials(name: &str, words: usize) -> String {
    let mut out: String = name
        .split(|c: char| !c.is_alphanumeric())
        .filter_map(|word| word.chars().next())
        .take(words)
        .flat_map(char::to_uppercase)
        .collect();
    if out.is_empty() {
        out.push('·');
    } else if out.chars().count() < words {
        // One word: its second letter, lowercase, as in "Se" or "Fe".
        if let Some(second) = name.chars().filter(|c| c.is_alphanumeric()).nth(1) {
            out.extend(second.to_lowercase());
        }
    }
    out
}

/// The small square badge of the title bar's workspace chip and the tree
/// navigators.
pub(super) fn workspace_avatar(mark: &Mark) -> Div {
    let color = mark.hue();
    div()
        .size(rems(18. / 16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(rems(5. / 16.))
        .bg(color.opacity(0.18))
        .child(mark.glyph(10.5, 1, color))
}

impl Workspace {
    /// Open the badge picker for workspace `index` at `position`.
    pub(super) fn open_badge_picker(
        &mut self,
        target: BadgeTarget,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_menu(window, cx);
        self.badge_picker = Some((target, position));
        crate::features::browser::popover_open("workspace-badge", true, window, cx);
        cx.notify();
    }

    pub(super) fn close_badge_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.badge_picker.take().is_some() {
            crate::features::browser::popover_open("workspace-badge", false, window, cx);
            cx.notify();
        }
    }

    fn set_space_badge(&mut self, index: usize, badge: Badge, cx: &mut Context<Self>) {
        let Some(space) = self.spaces.get_mut(index) else {
            return;
        };
        if space.badge != badge {
            space.badge = badge;
            self.schedule_save(cx);
            cx.notify();
        }
    }

    /// Back to initials and the name's color; a group also drops its logo.
    fn reset_target_badge(&mut self, target: &BadgeTarget, cx: &mut Context<Self>) {
        match target {
            BadgeTarget::Workspace(index) => self.set_space_badge(*index, Badge::default(), cx),
            BadgeTarget::Group(name) => {
                self.project_group_styles
                    .retain(|style| &style.name != name);
                self.schedule_save(cx);
                cx.notify();
            }
        }
    }

    /// An icon, or the initials with `None`: it replaces a group's logo; the
    /// color stays.
    fn choose_target_glyph(
        &mut self,
        target: &BadgeTarget,
        icon: Option<BadgeIcon>,
        cx: &mut Context<Self>,
    ) {
        match target {
            BadgeTarget::Workspace(index) => {
                if let Some(badge) = self.spaces.get(*index).map(|s| s.badge) {
                    self.set_space_badge(*index, Badge { icon, ..badge }, cx)
                }
            }
            BadgeTarget::Group(name) => {
                self.project_group_style_mut(name).choose_glyph(icon);
                self.schedule_save(cx);
                cx.notify();
            }
        }
    }

    fn set_target_badge(&mut self, target: &BadgeTarget, badge: Badge, cx: &mut Context<Self>) {
        match target {
            BadgeTarget::Workspace(index) => self.set_space_badge(*index, badge, cx),
            BadgeTarget::Group(name) => {
                self.project_group_style_mut(name).badge = badge;
                self.schedule_save(cx);
                cx.notify();
            }
        }
    }

    /// A project group's style entry, created when it has none yet.
    pub(super) fn project_group_style_mut(&mut self, name: &str) -> &mut ProjectGroupStyle {
        let at = match self
            .project_group_styles
            .iter()
            .position(|s| s.name == name)
        {
            Some(at) => at,
            None => {
                self.project_group_styles.push(ProjectGroupStyle {
                    name: name.to_string(),
                    ..Default::default()
                });
                self.project_group_styles.len() - 1
            }
        };
        &mut self.project_group_styles[at]
    }

    pub(super) fn project_group_style(&self, name: &str) -> Option<&ProjectGroupStyle> {
        self.project_group_styles.iter().find(|s| s.name == name)
    }

    /// Pick an image for project group `name`'s logo. A file that is not a
    /// supported image (or is too large) leaves the group as it was and says so.
    fn choose_group_logo(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(language::text(cx, "workspace.group.choose_logo").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.pop() else { return };
            // Reading, hashing and copying the image stays off the UI thread.
            let saved = cx
                .background_executor()
                .spawn(async move { save_group_logo(&path) })
                .await;
            let Ok(file) = saved else {
                let _ = cx.update(|window, cx| {
                    let text = language::text(cx, "workspace.group.logo_rejected");
                    window.push_notification(Notification::error(text), cx);
                });
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.project_group_style_mut(&name).logo = Some(file);
                this.schedule_save(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The picker: the badge's preview, an icon grid (initials first) and the
    /// theme's colors (the name's own first). Changes apply at once.
    pub(super) fn render_badge_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (target, position) = self.badge_picker.clone()?;
        let (mark, badge, has_logo) = match &target {
            BadgeTarget::Workspace(index) => {
                let Some(space) = self.spaces.get(*index) else {
                    self.close_badge_picker(window, cx);
                    return None;
                };
                (Mark::of(space), space.badge, false)
            }
            BadgeTarget::Group(name) => {
                if !self.project_group_exists(name) {
                    self.close_badge_picker(window, cx);
                    return None;
                }
                let style = self.project_group_style(name);
                (
                    Mark::group(name, style),
                    style.map(|s| s.badge).unwrap_or_default(),
                    style.is_some_and(|s| s.logo.is_some()),
                )
            }
        };
        let group = match &target {
            BadgeTarget::Group(name) => Some(name.clone()),
            BadgeTarget::Workspace(_) => None,
        };
        let hue = mark.hue();
        let cell = |id: ElementId, selected: bool, tip: SharedString| {
            div()
                .id(id)
                .size(rems(CELL / 16.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_lg()
                .border_1()
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .map(|d| {
                    if selected {
                        d.bg(hue.opacity(0.2)).border_color(hue.opacity(0.55))
                    } else {
                        d.border_color(gpui_kit::transparent_black())
                            .hover(|s| s.bg(ui::surface_hover()))
                    }
                })
        };
        let mut icons = h_flex().flex_wrap().gap_1().child(
            cell(
                "badge-initials".into(),
                badge.icon.is_none(),
                language::text(cx, "workspace.badge.initials").into(),
            )
            .on_click(cx.listener({
                let target = target.clone();
                move |this, _, _, cx| this.choose_target_glyph(&target, None, cx)
            }))
            .child(
                div()
                    .text_size(rems(11. / 16.))
                    .font_weight(FontWeight::BOLD)
                    .line_height(relative(1.))
                    .text_color(if badge.icon.is_none() {
                        hue
                    } else {
                        ui::muted()
                    })
                    .child(initials(&mark.name, 2)),
            ),
        );
        for (i, icon) in BadgeIcon::ALL.into_iter().enumerate() {
            let selected = badge.icon == Some(icon);
            icons = icons.child(
                cell(
                    ("badge-icon", i).into(),
                    selected,
                    format!("{icon:?}").into(),
                )
                .on_click(cx.listener({
                    let target = target.clone();
                    move |this, _, _, cx| this.choose_target_glyph(&target, Some(icon), cx)
                }))
                .child(Icon::new(icon.icon()).small().text_color(if selected {
                    hue
                } else {
                    ui::muted()
                })),
            );
        }
        let swatch = |id: ElementId, color: Hsla, selected: bool, tip: SharedString| {
            div()
                .id(id)
                .p(px(2.))
                .rounded_full()
                .border_2()
                .border_color(if selected {
                    ui::fg()
                } else {
                    gpui_kit::transparent_black()
                })
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(
                    div()
                        .size(rems(18. / 16.))
                        .rounded_full()
                        .bg(color)
                        .hover(|s| s.opacity(0.8)),
                )
        };
        let auto = badge_hue(BadgeColor::for_name(&mark.name));
        let mut colors = h_flex().flex_wrap().gap_0p5().child(
            swatch(
                "badge-color-auto".into(),
                auto,
                badge.color.is_none(),
                language::text(cx, "workspace.badge.from_name").into(),
            )
            .on_click(cx.listener({
                let target = target.clone();
                move |this, _, _, cx| {
                    this.set_target_badge(
                        &target,
                        Badge {
                            color: None,
                            ..badge
                        },
                        cx,
                    )
                }
            })),
        );
        for (i, color) in BadgeColor::ALL.into_iter().enumerate() {
            colors = colors.child(
                swatch(
                    ("badge-color", i).into(),
                    badge_hue(color),
                    badge.color == Some(color),
                    color.label(cx).into(),
                )
                .on_click(cx.listener({
                    let target = target.clone();
                    move |this, _, _, cx| {
                        let badge = Badge {
                            color: Some(color),
                            ..badge
                        };
                        this.set_target_badge(&target, badge, cx)
                    }
                })),
            );
        }
        let island = ui::island(cx)
            .occlude()
            .w(rems(PICKER_WIDTH / 16.))
            .p_3()
            .gap_2()
            .on_mouse_down_out(
                cx.listener(|this, _, window, cx| this.close_badge_picker(window, cx)),
            )
            .child(
                h_flex()
                    .gap_2p5()
                    .pb_1()
                    .child(
                        div()
                            .size(rems(36. / 16.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_lg()
                            .bg(hue.opacity(0.18))
                            .child(mark.glyph(15., 2, hue)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(ui::fg())
                                    .child(mark.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(ui::faint())
                                    .child(language::text(cx, "workspace.badge.theme")),
                            ),
                    )
                    .when(!badge.is_default() || has_logo, |d| {
                        d.child(
                            ActionButton::new("badge-reset")
                                .xsmall()
                                .label(language::text(cx, "workspace.badge.reset"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.reset_target_badge(&target, cx)
                                })),
                        )
                    }),
            )
            .child(ui::section_label(language::text(
                cx,
                "workspace.badge.icon",
            )))
            .child(icons)
            .child(div().pt_1().child(ui::section_label(language::text(
                cx,
                "workspace.badge.color",
            ))))
            .child(colors)
            .when_some(group, |d, name| {
                d.child(div().pt_1().child(ui::section_label(language::text(
                    cx,
                    "workspace.group.logo_label",
                ))))
                .child(
                    h_flex().child(
                        ActionButton::new("group-logo-choose")
                            .xsmall()
                            .icon(Icon::new(IconName::Image))
                            .label(language::text(cx, "workspace.group.choose_logo"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.choose_group_logo(name.clone(), window, cx)
                            })),
                    ),
                )
            });
        Some(
            deferred(
                anchored()
                    .position(position)
                    .snap_to_window_with_margin(px(8.))
                    .child(ui::popover_in("workspace-badge-in", island)),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}
