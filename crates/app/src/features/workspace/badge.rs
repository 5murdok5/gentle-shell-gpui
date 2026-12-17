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

/// The saved logos plus any imports made since the last successful save.
/// A new import waits for older deletions; while it copies and publishes its
/// reference, saves cannot enqueue a deletion underneath it.
#[derive(Default)]
pub(super) struct GroupLogos {
    files: Vec<String>,
    // Superseded imports still count until their copies are accounted for.
    importing: usize,
    next_import: u64,
    pub(super) current: HashMap<String, u64>,
    cleanup: Option<async_channel::Receiver<()>>,
}

impl GroupLogos {
    pub(super) fn restored(styles: &[ProjectGroupStyle]) -> Self {
        Self {
            files: workspaces::group_logos(styles),
            ..Self::default()
        }
    }

    pub(super) fn saved(&mut self, styles: &[ProjectGroupStyle], cx: &App) {
        if self.importing != 0 {
            return;
        }
        let now = workspaces::group_logos(styles);
        let released = gentle_core::workspaces::released_logos(&self.files, &now);
        self.files = now;
        if released.is_empty() {
            return;
        }
        // Closing the channel wakes every waiter, including simultaneous imports.
        let (finished, cleanup) = async_channel::bounded(1);
        let previous = self.cleanup.replace(cleanup);
        cx.background_spawn(async move {
            if let Some(previous) = previous {
                let _ = previous.recv().await;
            }
            for file in released {
                if let Some(path) = group_logo_path(&file) {
                    let _ = std::fs::remove_file(path);
                }
            }
            drop(finished);
        })
        .detach();
    }
}

/// Copy the image at `path` into [`group_logo_dir`] under a name taken from
/// its contents; the file name to save. Not an image, or too large: an error,
/// and nothing is written.
pub(super) fn save_group_logo(path: &Path) -> anyhow::Result<String> {
    use sha2::{Digest as _, Sha256};
    use std::io::{Read as _, Write as _};

    let source = std::fs::File::open(path)?;
    anyhow::ensure!(source.metadata()?.is_file(), "not a regular file");
    let mut bytes = Vec::new();
    source
        .take(gentle_core::workspaces::LOGO_MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let extension = gentle_core::workspaces::logo_extension(&bytes)
        .ok_or_else(|| anyhow::anyhow!("not a supported logo"))?;
    // A signature identifies the format, not a decodable replacement.
    if extension == "svg" {
        use resvg::usvg::{self, fontdb};

        // Resolve text to outlines during import. On Linux fontdb's generic
        // families can point to uninstalled fonts (Arial and Times New Roman).
        let mut options = usvg::Options::default();
        let db = options.fontdb_mut();
        db.load_system_fonts();
        use fontdb::Family::{SansSerif, Serif};
        for (family, suffix) in [(SansSerif, " Sans"), (Serif, " Serif")] {
            let query = fontdb::Query {
                families: &[family],
                ..Default::default()
            };
            if db.query(&query).is_some() {
                continue;
            }
            let fallback = db
                .faces()
                .filter_map(|face| face.families.first())
                .min_by_key(|(name, _)| !name.ends_with(suffix))
                .map(|(name, _)| name.clone());
            if let Some(name) = fallback {
                if family == SansSerif {
                    db.set_sans_serif_family(name);
                } else {
                    db.set_serif_family(name);
                }
            }
        }
        // Apply the same no-external-images rule to the root and embedded SVGs.
        // Save the resulting tree so rendering cannot resolve discarded references.
        let tree = usvg::Tree::from_data_nested(&bytes, &options)?;
        bytes = tree.to_string(&Default::default()).into_bytes();
        anyhow::ensure!(
            bytes.len() <= gentle_core::workspaces::LOGO_MAX_BYTES,
            "normalized SVG is too large"
        );
    } else {
        use image::{AnimationDecoder as _, ImageDecoder as _};

        let input = std::io::Cursor::new(&bytes);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(gentle_core::workspaces::LOGO_MAX_SIDE);
        limits.max_image_height = Some(gentle_core::workspaces::LOGO_MAX_SIDE);
        match extension {
            "gif" => {
                let mut decoder = image::codecs::gif::GifDecoder::new(input)?;
                decoder.set_limits(limits)?;
                // Decode exactly one frame and probe only for a second, never the rest.
                let mut frames = decoder.into_frames();
                anyhow::ensure!(frames.next().transpose()?.is_some(), "empty GIF");
                anyhow::ensure!(frames.next().is_none(), "animated GIF");
            }
            "webp" => {
                let mut decoder = image::codecs::webp::WebPDecoder::new(input)?;
                decoder.set_limits(limits)?;
                anyhow::ensure!(!decoder.has_animation(), "animated WebP");
                image::DynamicImage::from_decoder(decoder)?;
            }
            "png" => {
                let decoder = image::codecs::png::PngDecoder::with_limits(input, limits)?;
                anyhow::ensure!(!decoder.is_apng()?, "animated PNG");
                image::DynamicImage::from_decoder(decoder)?;
            }
            _ => {
                let mut reader = image::ImageReader::new(input).with_guessed_format()?;
                reader.limits(limits);
                reader.decode()?;
            }
        }
    }
    let hash: String = Sha256::digest(&bytes)[..12]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let file = format!("{hash}.{extension}");
    let dir = group_logo_dir().ok_or_else(|| anyhow::anyhow!("no app data folder"))?;
    std::fs::create_dir_all(&dir)?;
    let target = dir.join(&file);
    // Write to a unique temporary in the same directory, then publish with an
    // atomic rename. create_new refuses to truncate a name that already
    // exists, so the only file this removes on failure is the temporary it
    // just created. A re-import rewrites (repairs) a copy an earlier failure
    // left truncated.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = dir.join(format!(
        ".{file}.{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    if let Err(err) = created.write_all(&bytes) {
        drop(created);
        let _ = std::fs::remove_file(&tmp);
        return Err(err.into());
    }
    drop(created);
    if let Err(err) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.into());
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

/// An icon's name in the picker, from the catalogs.
fn icon_label(icon: BadgeIcon, cx: &App) -> String {
    let key = match icon {
        BadgeIcon::Folder => "workspace.badge.icon.folder",
        BadgeIcon::Code => "workspace.badge.icon.code",
        BadgeIcon::Terminal => "workspace.badge.icon.terminal",
        BadgeIcon::Globe => "workspace.badge.icon.globe",
        BadgeIcon::Bot => "workspace.badge.icon.bot",
        BadgeIcon::Brain => "workspace.badge.icon.brain",
        BadgeIcon::Rocket => "workspace.badge.icon.rocket",
        BadgeIcon::Zap => "workspace.badge.icon.zap",
        BadgeIcon::Flame => "workspace.badge.icon.flame",
        BadgeIcon::Leaf => "workspace.badge.icon.leaf",
        BadgeIcon::Database => "workspace.badge.icon.database",
        BadgeIcon::Server => "workspace.badge.icon.server",
        BadgeIcon::Cloud => "workspace.badge.icon.cloud",
        BadgeIcon::Smartphone => "workspace.badge.icon.smartphone",
        BadgeIcon::Palette => "workspace.badge.icon.palette",
        BadgeIcon::Pen => "workspace.badge.icon.pen",
        BadgeIcon::Book => "workspace.badge.icon.book",
        BadgeIcon::Music => "workspace.badge.icon.music",
        BadgeIcon::Package => "workspace.badge.icon.package",
        BadgeIcon::Shield => "workspace.badge.icon.shield",
        BadgeIcon::Sparkles => "workspace.badge.icon.sparkles",
        BadgeIcon::Star => "workspace.badge.icon.star",
        BadgeIcon::Heart => "workspace.badge.icon.heart",
        BadgeIcon::Gem => "workspace.badge.icon.gem",
        BadgeIcon::Crown => "workspace.badge.icon.crown",
        BadgeIcon::Coffee => "workspace.badge.icon.coffee",
        BadgeIcon::Gamepad => "workspace.badge.icon.gamepad",
        BadgeIcon::Flask => "workspace.badge.icon.flask",
        BadgeIcon::Atom => "workspace.badge.icon.atom",
        BadgeIcon::Bug => "workspace.badge.icon.bug",
        BadgeIcon::Puzzle => "workspace.badge.icon.puzzle",
        BadgeIcon::Cat => "workspace.badge.icon.cat",
    };
    language::text(cx, key)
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
                self.group_logos.current.remove(name);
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
                self.group_logos.current.remove(name);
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
            let Ok((id, cleanup)) = this.update(cx, |this, _| {
                let logos = &mut this.group_logos;
                logos.importing += 1;
                logos.next_import += 1;
                logos.current.insert(name.clone(), logos.next_import);
                (logos.next_import, logos.cleanup.clone())
            }) else {
                return;
            };
            if let Some(cleanup) = cleanup {
                let _ = cleanup.recv().await;
            }
            let saved = cx
                .background_executor()
                .spawn(async move { save_group_logo(&path) })
                .await;
            let rejected = this.update(cx, |this, cx| {
                let logos = &mut this.group_logos;
                logos.importing -= 1;
                let current = logos.current.get(&name) == Some(&id);
                if current {
                    logos.current.remove(&name);
                }
                let Ok(file) = saved else {
                    // A save during the import deferred cleanup until the last copy finished.
                    if logos.importing == 0 && !logos.files.is_empty() {
                        this.schedule_save(cx);
                    }
                    return current;
                };
                // Even a stale copy needs cleanup after a successful save.
                if !logos.files.contains(&file) {
                    logos.files.push(file.clone());
                }
                if current && this.project_group_exists(&name) {
                    this.project_group_style_mut(&name).logo = Some(file);
                    cx.notify();
                }
                this.schedule_save(cx);
                false
            });
            if matches!(rejected, Ok(true)) {
                let _ = cx.update(|window, cx| {
                    let text = language::text(cx, "workspace.group.logo_rejected");
                    window.push_notification(Notification::error(text), cx);
                });
            }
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
                .role(Role::ListBoxOption)
                .aria_label(tip.clone())
                .aria_selected(selected)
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
        let initials_selected = !has_logo && badge.icon.is_none();
        let mut icons = h_flex().flex_wrap().gap_1().child(
            cell(
                "badge-initials".into(),
                initials_selected,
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
                    .text_color(if initials_selected { hue } else { ui::muted() })
                    .child(initials(&mark.name, 2)),
            )
            .test_support(),
        );
        for (i, icon) in BadgeIcon::ALL.into_iter().enumerate() {
            let selected = !has_logo && badge.icon == Some(icon);
            icons = icons.child(
                cell(
                    ("badge-icon", i).into(),
                    selected,
                    icon_label(icon, cx).into(),
                )
                .on_click(cx.listener({
                    let target = target.clone();
                    move |this, _, _, cx| this.choose_target_glyph(&target, Some(icon), cx)
                }))
                .child(Icon::new(icon.icon()).small().text_color(if selected {
                    hue
                } else {
                    ui::muted()
                }))
                .test_support(),
            );
        }
        let swatch = |id: ElementId, color: Hsla, selected: bool, tip: SharedString| {
            div()
                .id(id)
                .role(Role::ListBoxOption)
                .aria_label(tip.clone())
                .aria_selected(selected)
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
            }))
            .test_support(),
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
                }))
                .test_support(),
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

#[cfg(test)]
mod tests {
    use super::super::view::tests::{isolated, workspace_window};
    use super::{
        Badge, BadgeColor, BadgeIcon, BadgeTarget, group_logo_dir, group_logo_path,
        save_group_logo, workspaces,
    };
    use gpui_kit::TestAppContext;
    use std::fs;

    #[test]
    fn group_logo_formats_and_size_limit() {
        if isolated("features::workspace::badge::tests::group_logo_formats_and_size_limit") {
            return;
        }
        let source = std::env::temp_dir().join("logo");
        use image::ImageFormat::{Gif, Ico, Jpeg, Png, WebP};
        for format in [Png, Jpeg, Gif, WebP, Ico] {
            let mut data = std::io::Cursor::new(Vec::new());
            // The PNG embedded in an ICO must be 32-bit RGBA.
            let pixel = if format == Ico {
                image::DynamicImage::new_rgba8(1, 1)
            } else {
                image::DynamicImage::new_rgb8(1, 1)
            };
            pixel.write_to(&mut data, format).unwrap();
            fs::write(&source, data.into_inner()).unwrap();
            let file = save_group_logo(&source).unwrap();
            assert!(group_logo_path(&file).unwrap().is_file());
        }
        let mut svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#.to_vec();
        svg.resize(gentle_core::workspaces::LOGO_MAX_BYTES, b' ');
        fs::write(&source, &svg).unwrap();
        assert!(save_group_logo(&source).unwrap().ends_with(".svg"));
        svg.push(b' ');
        fs::write(&source, &svg).unwrap();
        assert!(save_group_logo(&source).is_err());
        for truncated in [b"<svg".as_slice(), b"\x89PNG\r\n\x1a\n"] {
            fs::write(&source, truncated).unwrap();
            assert!(save_group_logo(&source).is_err());
        }
        assert_eq!(fs::read_dir(group_logo_dir().unwrap()).unwrap().count(), 6);
    }

    #[test]
    fn svg_logo_text_is_saved_as_visible_outlines() {
        if isolated("features::workspace::badge::tests::svg_logo_text_is_saved_as_visible_outlines")
        {
            return;
        }
        let source = fixture_dir().join("logo.svg");
        for family in ["sans-serif", "serif"] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="24">
                    <text x="0" y="20" font-family="{family}">ACME</text>
                </svg>"#
            );
            fs::write(&source, svg).unwrap();
            let file = save_group_logo(&source).unwrap();
            let saved = fs::read_to_string(group_logo_path(&file).unwrap()).unwrap();
            assert!(saved.contains("<path"), "{family}: {saved}");

            // Render the saved copy without loading any fonts.
            let tree = resvg::usvg::Tree::from_str(&saved, &Default::default()).unwrap();
            let mut pixels = resvg::tiny_skia::Pixmap::new(80, 24).unwrap();
            resvg::render(&tree, Default::default(), &mut pixels.as_mut());
            assert!(pixels.pixels().iter().any(|p| p.alpha() > 0), "{family}");
        }
    }

    #[test]
    fn svg_logos_keep_internal_references_only() {
        if isolated("features::workspace::badge::tests::svg_logos_keep_internal_references_only") {
            return;
        }
        use base64::{Engine as _, engine::general_purpose::STANDARD};

        let source = fixture_dir().join("logo.svg");
        let nested = STANDARD.encode(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
                <circle cx="4" cy="4" r="2"/><image href="nested-placeholder.png"/>
            </svg>"#,
        );
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
                <linearGradient id="paint"><stop stop-color="red"/>
                    <stop offset="1" stop-color="blue"/></linearGradient>
                <rect width="8" height="8" fill="url(#paint)"/>
                <image href="placeholder.png"/>
                <image href="data:image/svg+xml;base64,{nested}"/>
            </svg>"#
        );
        fs::write(&source, &svg).unwrap();
        let file = save_group_logo(&source).unwrap();
        let copy = group_logo_path(&file).unwrap();
        let saved = fs::read_to_string(&copy).unwrap();
        assert!(!saved.contains("placeholder.png"));
        assert!(saved.contains("<path") && saved.contains("url(#paint)"));
        assert!(saved.contains(r#"<linearGradient id="paint""#));
        let (_, data) = saved.split_once("data:image/svg+xml;base64,").unwrap();
        let (data, _) = data.split_once('"').unwrap();
        let inner = String::from_utf8(STANDARD.decode(data.trim()).unwrap()).unwrap();
        assert!(!inner.contains("nested-placeholder.png"));
        assert!(inner.contains("<path"));

        // Different discarded references must not change the content address.
        fs::write(&source, svg.replace("placeholder.png", "other.png")).unwrap();
        fs::write(&copy, b"<svg").unwrap();
        assert_eq!(save_group_logo(&source).unwrap(), file);
        assert_eq!(fs::read_to_string(copy).unwrap(), saved);
    }

    #[test]
    fn svg_logos_must_fit_after_normalization() {
        if isolated("features::workspace::badge::tests::svg_logos_must_fit_after_normalization") {
            return;
        }
        let source = fixture_dir().join("logo.svg");
        // Each compact circle expands to a path when serialized.
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">{}</svg>"#,
            r#"<circle r="3"/>"#.repeat(12_000)
        );
        assert!(svg.len() < gentle_core::workspaces::LOGO_MAX_BYTES);
        fs::write(&source, svg).unwrap();
        assert!(save_group_logo(&source).is_err());
        assert!(!group_logo_dir().unwrap().exists());
    }

    // Hold the real import at its cleanup wait until the caller drops the sender.
    fn pending_import(
        ws: &gpui_kit::Entity<super::Workspace>,
        cx: &mut gpui_kit::VisualTestContext,
        width: u32,
    ) -> async_channel::Sender<()> {
        let source = fixture_dir().join(format!("{width}.svg"));
        fs::write(
            &source,
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="1"/>"#),
        )
        .unwrap();
        let (release, wait) = async_channel::bounded(1);
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                ws.group_logos.cleanup = Some(wait);
                ws.choose_group_logo("P".into(), window, cx);
            });
        });
        cx.simulate_path_prompt_response(|_| Some(vec![source]));
        cx.run_until_parked();
        release
    }

    #[gpui::test]
    fn later_badge_choices_win_over_pending_imports(cx: &mut TestAppContext) {
        if isolated(
            "features::workspace::badge::tests::later_badge_choices_win_over_pending_imports",
        ) {
            return;
        }
        let (ws, mut cx) = workspace_window(cx);
        let target = BadgeTarget::Group("P".into());
        ws.update(&mut cx, |ws, cx| {
            ws.assign_workspace_to_group(0, "P", cx);
            ws.assign_workspace_to_group(1, "Q", cx);
        });
        // Initials are already selected. Re-selecting them is still a choice.
        for choice in [
            "initials", "icon", "reset", "ungroup", "reassign", "rename", "color",
        ] {
            let release = pending_import(&ws, &mut cx, 1);
            ws.update(&mut cx, |ws, cx| {
                assert_eq!(ws.group_logos.importing, 1);
                match choice {
                    "initials" => ws.choose_target_glyph(&target, None, cx),
                    "icon" => ws.choose_target_glyph(&target, Some(BadgeIcon::Code), cx),
                    "reset" => ws.reset_target_badge(&target, cx),
                    "ungroup" => {
                        ws.ungroup_project("P", cx);
                        ws.assign_workspace_to_group(0, "P", cx);
                    }
                    "reassign" => {
                        ws.assign_workspace_to_group(0, "Q", cx);
                        ws.assign_workspace_to_group(0, "P", cx);
                    }
                    "rename" => {
                        assert!(gentle_core::workspaces::rename_project_group(
                            ws.spaces.iter_mut().map(|space| &mut space.project_group),
                            &mut ws.collapsed_project_groups,
                            "P",
                            "R",
                        ));
                        ws.schedule_save(cx);
                        ws.assign_workspace_to_group(0, "P", cx);
                    }
                    "color" => {
                        ws.set_target_badge(
                            &target,
                            Badge {
                                color: Some(BadgeColor::Teal),
                                icon: None,
                            },
                            cx,
                        );
                        ws.reset_target_badge(&BadgeTarget::Group("Q".into()), cx);
                    }
                    _ => unreachable!(),
                }
                ws.save_now(cx);
            });
            let before = workspaces::load().project_groups;
            drop(release);
            cx.run_until_parked();
            ws.update(&mut cx, |ws, cx| ws.save_now(cx));
            cx.run_until_parked();
            let saved = workspaces::load().project_groups;
            if choice == "color" {
                assert_eq!(saved[0].badge.color, Some(BadgeColor::Teal));
                assert!(
                    group_logo_path(saved[0].logo.as_ref().unwrap())
                        .unwrap()
                        .is_file()
                );
            } else {
                assert_eq!(saved, before, "{choice}");
                assert_eq!(fs::read_dir(group_logo_dir().unwrap()).unwrap().count(), 0);
            }
        }
    }

    #[gpui::test]
    fn older_import_cannot_replace_a_newer_logo(cx: &mut TestAppContext) {
        if isolated("features::workspace::badge::tests::older_import_cannot_replace_a_newer_logo") {
            return;
        }
        let (ws, mut cx) = workspace_window(cx);
        ws.update(&mut cx, |ws, cx| ws.assign_workspace_to_group(0, "P", cx));
        let first = pending_import(&ws, &mut cx, 1);
        let second = pending_import(&ws, &mut cx, 2);
        drop(second);
        cx.run_until_parked();
        ws.update(&mut cx, |ws, cx| ws.save_now(cx));
        let newer = workspaces::load().project_groups;
        let copy = group_logo_path(newer[0].logo.as_ref().unwrap()).unwrap();
        drop(first);
        cx.run_until_parked();
        ws.update(&mut cx, |ws, cx| ws.save_now(cx));
        cx.run_until_parked();
        assert_eq!(workspaces::load().project_groups, newer);
        assert!(copy.is_file());
        assert_eq!(fs::read_dir(group_logo_dir().unwrap()).unwrap().count(), 1);
    }

    #[gpui::test]
    fn group_logo_survives_failed_save_and_reuse(cx: &mut TestAppContext) {
        if isolated("features::workspace::badge::tests::group_logo_survives_failed_save_and_reuse")
        {
            return;
        }
        let (ws, mut cx) = workspace_window(cx);
        let source = std::env::temp_dir().join("logo.svg");
        let image = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#;
        fs::write(&source, image).unwrap();
        let file = save_group_logo(&source).unwrap();
        let copy = group_logo_path(&file).unwrap();
        let normalized = fs::read(&copy).unwrap();
        assert_ne!(normalized, image);
        let tmp = crate::shared::data_dir::app()
            .unwrap()
            .join("workspaces.json.tmp");
        ws.update(&mut cx, |ws, cx| {
            ws.assign_workspace_to_group(0, "P", cx);
            ws.project_group_style_mut("P").logo = Some(file.clone());
            ws.schedule_save(cx);
            ws.save_now(cx);
            fs::create_dir(&tmp).unwrap();
            ws.reset_target_badge(&BadgeTarget::Group("P".into()), cx);
            ws.save_now(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            workspaces::load().project_groups[0].logo.as_ref(),
            Some(&file)
        );
        assert_eq!(fs::read(&copy).unwrap(), normalized);
        fs::remove_dir(tmp).unwrap();

        // Re-select the same file while the previous removal is queued.
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                ws.save_now(cx);
                ws.choose_group_logo("P".into(), window, cx);
            });
        });
        cx.simulate_path_prompt_response(|_| Some(vec![source]));
        cx.run_until_parked();
        ws.update(&mut cx, |ws, cx| ws.save_now(cx));
        cx.run_until_parked();
        assert_eq!(
            workspaces::load().project_groups[0].logo.as_ref(),
            Some(&file)
        );
        assert_eq!(fs::read(&copy).unwrap(), normalized);

        // A plausible signature alone must not replace the working copy.
        let broken = std::env::temp_dir().join("broken.png");
        fs::write(&broken, b"\x89PNG\r\n\x1a\n").unwrap();
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| ws.choose_group_logo("P".into(), window, cx));
        });
        cx.simulate_path_prompt_response(|_| Some(vec![broken]));
        cx.run_until_parked();
        ws.update(&mut cx, |ws, cx| ws.save_now(cx));
        cx.run_until_parked();
        assert_eq!(
            workspaces::load().project_groups[0].logo.as_ref(),
            Some(&file)
        );
        assert_eq!(fs::read(&copy).unwrap(), normalized);

        ws.update(&mut cx, |ws, cx| {
            ws.reset_target_badge(&BadgeTarget::Group("P".into()), cx);
            ws.save_now(cx);
        });
        cx.run_until_parked();
        assert!(workspaces::load().project_groups.is_empty());
        assert!(!copy.exists());
    }

    /// The isolated app data folder the fixtures below write to (never the
    /// OS temp directory).
    fn fixture_dir() -> std::path::PathBuf {
        let dir = crate::shared::data_dir::app().expect("isolated app data dir");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn animated_logos_are_rejected() {
        if isolated("features::workspace::badge::tests::animated_logos_are_rejected") {
            return;
        }
        use base64::Engine as _;
        use image::AnimationDecoder as _;
        use std::io::Cursor;

        let mut gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            for red in [0, 255] {
                let pixel = image::RgbaImage::from_pixel(1, 1, image::Rgba([red, 0, 0, 255]));
                encoder.encode_frame(image::Frame::new(pixel)).unwrap();
            }
        }
        // Two 1×1 frames each. The image crate only encodes static WebP and PNG.
        let decode = |data| {
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .unwrap()
        };
        let webp = decode(
            "UklGRngAAABXRUJQVlA4WAoAAAACAAAAAAAAAAAAQU5JTQYAAAAAAAAAAABBTk1GIgAAAAAAAAAA\
             AAAAAAAAAGQAAABWUDhMCQAAAC8AAAAAiIj+BwBBTk1GIgAAAAAAAAAAAAAAAAAAAGQAAABWUDhM\
             CgAAAC8AAAAAiP5H/wM=",
        );
        let png = decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACGFjVEwAAAACAAAAAPONk3AAAAAa\
             ZmNUTAAAAAAAAAABAAAAAQAAAAAAAAAAAAEACgAAWn8w0AAAAA1JREFUeAEBAgD9/wAAAAIAAX4F\
             DdIAAAAaZmNUTAAAAAEAAAABAAAAAQAAAAAAAAAAAAEACgAAwQzaBAAAABFmZEFUAAAAAngBAQIA\
             /f8A/wEBAQBzi7zMAAAAAElFTkSuQmCC",
        );
        let webp_decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(&webp)).unwrap();
        let png_decoder = image::codecs::png::PngDecoder::new(Cursor::new(&png)).unwrap();
        for frames in [
            webp_decoder.into_frames(),
            png_decoder.apng().unwrap().into_frames(),
        ] {
            assert_eq!(frames.collect_frames().unwrap().len(), 2);
        }

        let source = fixture_dir().join("logo");
        let accepted = [gif, webp, png].map(|bytes| {
            fs::write(&source, bytes).unwrap();
            save_group_logo(&source).is_ok()
        });
        assert_eq!(accepted, [false; 3], "GIF, WebP, APNG");
        assert!(!group_logo_dir().unwrap().exists());
    }

    #[test]
    fn a_truncated_logo_copy_is_repaired_on_reimport() {
        if isolated(
            "features::workspace::badge::tests::a_truncated_logo_copy_is_repaired_on_reimport",
        ) {
            return;
        }
        let source = fixture_dir().join("logo.png");
        let mut data = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut data, image::ImageFormat::Png)
            .unwrap();
        let bytes = data.into_inner();
        fs::write(&source, &bytes).unwrap();

        let file = save_group_logo(&source).unwrap();
        let copy = group_logo_path(&file).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), bytes);

        // A partial copy — what a failed write used to leave behind — is
        // repaired by a re-import instead of being treated as already saved.
        fs::write(&copy, &bytes[..bytes.len() / 2]).unwrap();
        assert_eq!(save_group_logo(&source).unwrap(), file);
        assert_eq!(fs::read(&copy).unwrap(), bytes);
    }

    #[test]
    fn a_failed_publish_cleans_up_its_own_temporary() {
        if isolated(
            "features::workspace::badge::tests::a_failed_publish_cleans_up_its_own_temporary",
        ) {
            return;
        }
        let source = fixture_dir().join("logo.png");
        let mut data = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut data, image::ImageFormat::Png)
            .unwrap();
        fs::write(&source, data.into_inner()).unwrap();

        let file = save_group_logo(&source).unwrap();
        let target = group_logo_path(&file).unwrap();
        // Make the rename fail by putting a directory where the copy goes.
        fs::remove_file(&target).unwrap();
        fs::create_dir(&target).unwrap();

        assert!(save_group_logo(&source).is_err());
        // The temporary it created is gone, and the directory it could not
        // replace is untouched.
        let temps: Vec<_> = fs::read_dir(group_logo_dir().unwrap())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(temps.is_empty(), "temporary files left: {temps:?}");
        assert!(target.is_dir());
        fs::remove_dir(&target).unwrap();
    }

    #[test]
    fn logos_are_bounded_before_decoding() {
        if isolated("features::workspace::badge::tests::logos_are_bounded_before_decoding") {
            return;
        }
        let source = fixture_dir().join("logo");

        // A side beyond the cap is rejected before its pixels are decoded.
        let mut data = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(1, gentle_core::workspaces::LOGO_MAX_SIDE + 1)
            .write_to(&mut data, image::ImageFormat::Png)
            .unwrap();
        fs::write(&source, data.into_inner()).unwrap();
        assert!(save_group_logo(&source).is_err());

        // A truncated static WebP must still fail to decode.
        let mut data = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(8, 8)
            .write_to(&mut data, image::ImageFormat::WebP)
            .unwrap();
        let whole = data.into_inner();
        fs::write(&source, &whole[..whole.len() - 4]).unwrap();
        assert!(save_group_logo(&source).is_err());
    }
}
