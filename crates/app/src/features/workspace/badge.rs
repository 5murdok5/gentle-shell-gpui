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
    importing: usize,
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
        let mut options = resvg::usvg::Options::default();
        options.image_href_resolver.resolve_string = Box::new(|_, _| None);
        resvg::usvg::Tree::from_data(&bytes, &options)?;
    } else {
        // Bound the dimensions before decoding any pixel data: the header
        // alone gives the size, so an oversized image is rejected without an
        // allocation of its own.
        let (width, height) = image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()?
            .into_dimensions()?;
        anyhow::ensure!(
            width <= gentle_core::workspaces::LOGO_MAX_SIDE
                && height <= gentle_core::workspaces::LOGO_MAX_SIDE,
            "logo is too large"
        );
        // An animated GIF or WebP renders one decoded frame per frame, so
        // its total decoded size is width × height × frames. Count the
        // frames from the block structure (no frame is decoded here) and
        // reject an animation that would exceed the budget; static images
        // stay.
        let frames = match extension {
            "gif" => gentle_core::workspaces::gif_frames(&bytes)
                .ok_or_else(|| anyhow::anyhow!("not a valid gif"))?,
            "webp" => webp_frames(&bytes).ok_or_else(|| anyhow::anyhow!("not a valid webp"))?,
            _ => 1,
        };
        anyhow::ensure!(
            u64::from(width) * u64::from(height) * u64::from(frames)
                <= gentle_core::workspaces::LOGO_MAX_PIXELS,
            "animated logo is too large"
        );
        image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()?
            .decode()?;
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

/// The number of frames a WebP declares, counted from its RIFF chunk
/// structure without decoding any pixel data, like
/// [`gentle_core::workspaces::gif_frames`] for GIF: an import bounds an
/// animation's total decoded size this way before it is ever rendered.
/// `Some(1)` for a static WebP, `Some(n)` for an animated one with `n`
/// frames, and `None` when the bytes are not a well-formed WebP.
fn webp_frames(bytes: &[u8]) -> Option<u32> {
    // A WebP opens with `RIFF`, the file size, `WEBP`, then chunks.
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    let (kind, size) = webp_chunk(bytes, 12)?;
    match &kind {
        // VP8 (lossy) and VP8L (lossless) are single-frame; only VP8X can
        // carry an animation.
        b"VP8 " | b"VP8L" => Some(1),
        b"VP8X" => {
            if size < 10 {
                return None;
            }
            let header = bytes.get(20..30)?;
            if header[0] & 0b0000_0010 == 0 {
                return Some(1); // extended, but not animated
            }
            // The canvas, from the extended header (24-bit little-endian,
            // each stored as size minus one).
            let canvas_width = webp_u24(&header[4..7])?.checked_add(1)?;
            let canvas_height = webp_u24(&header[7..10])?.checked_add(1)?;
            let mut frames = 0u32;
            let mut at = 20 + webp_padded(size);
            while at < bytes.len() {
                let (kind, size) = webp_chunk(bytes, at)?;
                let data = at + 8;
                let next = data.checked_add(webp_padded(size))?;
                if next > bytes.len() {
                    return None;
                }
                if kind == *b"ANMF" {
                    frames = frames.checked_add(1)?;
                    // The decoder rejects an ANMF shorter than its frame
                    // header plus one sub-chunk; treat it as malformed too.
                    if size < 24 {
                        return None;
                    }
                    // A frame's rectangle must stay inside the canvas, or
                    // the decoder rejects it; count only what would decode.
                    let frame = bytes.get(data..data + 24)?;
                    let x = webp_u24(&frame[0..3])? * 2;
                    let y = webp_u24(&frame[3..6])? * 2;
                    let w = webp_u24(&frame[6..9])?.checked_add(1)?;
                    let h = webp_u24(&frame[9..12])?.checked_add(1)?;
                    if x > canvas_width
                        || w > canvas_width - x
                        || y > canvas_height
                        || h > canvas_height - y
                    {
                        return None;
                    }
                }
                at = next;
            }
            // An animation flagged but with no frames is not decodable.
            (frames > 0).then_some(frames)
        }
        _ => None,
    }
}

/// The kind and data length of the RIFF chunk whose header starts at `at`,
/// or `None` when the 8-byte header would run past the bytes.
fn webp_chunk(bytes: &[u8], at: usize) -> Option<([u8; 4], u32)> {
    let header = bytes.get(at..at.checked_add(8)?)?;
    Some((
        [header[0], header[1], header[2], header[3]],
        u32::from_le_bytes([header[4], header[5], header[6], header[7]]),
    ))
}

/// A chunk's data length rounded up to the RIFF even boundary.
fn webp_padded(size: u32) -> usize {
    size as usize + (size as usize & 1)
}

/// A 24-bit little-endian integer from three bytes.
fn webp_u24(bytes: &[u8]) -> Option<u32> {
    let bytes = bytes.get(..3)?;
    Some(u32::from(bytes[0]) | (u32::from(bytes[1]) << 8) | (u32::from(bytes[2]) << 16))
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
            let Ok(cleanup) = this.update(cx, |this, _| {
                this.group_logos.importing += 1;
                this.group_logos.cleanup.clone()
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
            let rejected = saved.is_err();
            let _ = this.update(cx, |this, cx| {
                this.group_logos.importing -= 1;
                if let Ok(file) = saved {
                    // Also collect copies replaced again before the debounce.
                    if !this.group_logos.files.contains(&file) {
                        this.group_logos.files.push(file.clone());
                    }
                    if this.project_group_exists(&name) {
                        this.project_group_style_mut(&name).logo = Some(file);
                    }
                    this.schedule_save(cx);
                    cx.notify();
                }
            });
            if rejected {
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

#[cfg(test)]
mod tests {
    use super::super::view::tests::{isolated, workspace_window};
    use super::{
        BadgeTarget, group_logo_dir, group_logo_path, save_group_logo, webp_frames, workspaces,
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
        assert_eq!(fs::read(&copy).unwrap(), image);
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
        assert_eq!(fs::read(&copy).unwrap(), image);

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
        assert_eq!(fs::read(&copy).unwrap(), image);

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

    /// A decodable animated GIF: `frames` full-canvas frames of `width` ×
    /// `height` (the logical screen), each with real pixel data.
    fn animated_gif(frames: usize, width: u32, height: u32) -> Vec<u8> {
        let mut data = std::io::Cursor::new(Vec::new());
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut data);
            for _ in 0..frames {
                let buffer =
                    image::RgbaImage::from_pixel(width, height, image::Rgba([1, 2, 3, 255]));
                encoder.encode_frame(image::Frame::new(buffer)).unwrap();
            }
        }
        data.into_inner()
    }

    /// A decodable animated WebP: `frames` full-canvas frames of `width` ×
    /// `height` (the canvas), each carrying the same lossless VP8L bitstream.
    /// The image crate's encoder only writes static lossless WebP, so the
    /// animation container is assembled around one encoded frame.
    fn animated_webp(frames: usize, width: u32, height: u32) -> Vec<u8> {
        let vp8l = {
            let mut data = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(width, height)
                .write_to(&mut data, image::ImageFormat::WebP)
                .unwrap();
            // "RIFF"(4) size(4) "WEBP"(4), then the whole VP8L chunk.
            data.into_inner()[12..].to_vec()
        };
        let mut body = Vec::new();
        body.extend_from_slice(b"WEBP");
        // VP8X: the animation flag, then the canvas size minus one (24-bit LE).
        body.extend_from_slice(b"VP8X");
        body.extend_from_slice(&10u32.to_le_bytes());
        body.push(0b0000_0010);
        body.extend_from_slice(&[0, 0, 0]);
        body.extend_from_slice(&(width - 1).to_le_bytes()[..3]);
        body.extend_from_slice(&(height - 1).to_le_bytes()[..3]);
        // ANIM: background color, then loop count.
        body.extend_from_slice(b"ANIM");
        body.extend_from_slice(&6u32.to_le_bytes());
        body.extend_from_slice(&[0, 0, 0, 0, 1, 0]);
        for _ in 0..frames {
            let mut frame = Vec::new();
            frame.extend_from_slice(&[0, 0, 0]); // x
            frame.extend_from_slice(&[0, 0, 0]); // y
            frame.extend_from_slice(&(width - 1).to_le_bytes()[..3]);
            frame.extend_from_slice(&(height - 1).to_le_bytes()[..3]);
            frame.extend_from_slice(&[100, 0, 0]); // duration
            frame.push(0); // frame flags
            frame.extend_from_slice(&vp8l);
            body.extend_from_slice(b"ANMF");
            body.extend_from_slice(&(frame.len() as u32).to_le_bytes());
            body.extend_from_slice(&frame);
        }
        let mut out = Vec::with_capacity(body.len() + 8);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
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

        // A static (single-frame) GIF still imports.
        fs::write(&source, animated_gif(1, 8, 8)).unwrap();
        assert!(save_group_logo(&source).is_ok());

        // An animated GIF within the decoded-pixel budget still imports.
        fs::write(&source, animated_gif(2, 64, 64)).unwrap();
        assert!(save_group_logo(&source).is_ok());

        // A side beyond the cap is rejected before its pixels are decoded.
        let mut data = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(1, gentle_core::workspaces::LOGO_MAX_SIDE + 1)
            .write_to(&mut data, image::ImageFormat::Png)
            .unwrap();
        fs::write(&source, data.into_inner()).unwrap();
        assert!(save_group_logo(&source).is_err());

        // An animation whose total decoded pixels exceed the budget is
        // rejected with the budget error, not a decode failure.
        fs::write(&source, animated_gif(257, 256, 256)).unwrap();
        assert_eq!(
            save_group_logo(&source).unwrap_err().to_string(),
            "animated logo is too large"
        );
    }

    #[test]
    fn animated_webp_fixture_is_a_real_animation() {
        if isolated("features::workspace::badge::tests::animated_webp_fixture_is_a_real_animation")
        {
            return;
        }
        use image::AnimationDecoder as _;
        let bytes = animated_webp(3, 8, 8);
        let decoder = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&bytes)).unwrap();
        assert!(decoder.has_animation());
        let frames = decoder
            .into_frames()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(frames.len(), 3);
    }

    #[test]
    fn animated_webp_is_bounded_before_decoding() {
        if isolated("features::workspace::badge::tests::animated_webp_is_bounded_before_decoding") {
            return;
        }
        let source = fixture_dir().join("logo.webp");

        // A static (single-frame) WebP still imports.
        let mut data = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(8, 8)
            .write_to(&mut data, image::ImageFormat::WebP)
            .unwrap();
        fs::write(&source, data.into_inner()).unwrap();
        assert!(save_group_logo(&source).is_ok());

        // An animated WebP within the decoded-pixel budget still imports.
        fs::write(&source, animated_webp(2, 64, 64)).unwrap();
        assert!(save_group_logo(&source).is_ok());

        // At the exact budget the animation still imports.
        fs::write(&source, animated_webp(256, 256, 256)).unwrap();
        assert!(save_group_logo(&source).is_ok());

        // An animation whose total decoded pixels exceed the budget is
        // rejected with the budget error, not a decode failure.
        fs::write(&source, animated_webp(257, 256, 256)).unwrap();
        assert_eq!(
            save_group_logo(&source).unwrap_err().to_string(),
            "animated logo is too large"
        );

        // Malformed or truncated WebP bytes fail closed.
        let whole = animated_webp(2, 64, 64);
        fs::write(&source, &whole[..whole.len() - 4]).unwrap();
        assert!(save_group_logo(&source).is_err());
    }

    #[test]
    fn webp_frames_skips_odd_length_chunks_and_fails_closed() {
        if isolated(
            "features::workspace::badge::tests::webp_frames_skips_odd_length_chunks_and_fails_closed",
        ) {
            return;
        }
        // A static WebP is a single frame.
        let mut data = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(1, 1)
            .write_to(&mut data, image::ImageFormat::WebP)
            .unwrap();
        assert_eq!(webp_frames(&data.into_inner()), Some(1));

        let bytes = animated_webp(3, 8, 8);
        assert_eq!(webp_frames(&bytes), Some(3));

        // An odd-length chunk (3 bytes of data, 1 pad byte) before the
        // frames is skipped with its padding; the frame count is unchanged.
        let anmf = bytes.windows(4).position(|w| w == b"ANMF").unwrap();
        let mut patched = Vec::with_capacity(bytes.len() + 12);
        patched.extend_from_slice(&bytes[..anmf]);
        patched.extend_from_slice(b"TEST");
        patched.extend_from_slice(&3u32.to_le_bytes());
        patched.extend_from_slice(&[1, 2, 3, 0]);
        patched.extend_from_slice(&bytes[anmf..]);
        let size = (patched.len() - 8) as u32;
        patched[4..8].copy_from_slice(&size.to_le_bytes());
        assert_eq!(webp_frames(&patched), Some(3));

        // A truncation inside any chunk fails closed.
        assert_eq!(webp_frames(&bytes[..bytes.len() - 4]), None);
    }
}
