//! Pure rules for named workspaces: picking a name nobody else uses,
//! multi-selecting tabs, reordering workspaces, stepping to the next or
//! previous workspace or agent tab, what closing a workspace's last tab
//! does, the folders remembered as recent and which workspaces the title
//! bar's chip lists.

use std::collections::HashSet;
use std::path::PathBuf;

use serde_json::Value;

/// `base`, or `base 2`, `base 3`… when taken.
pub fn unique_name<'a>(taken: impl IntoIterator<Item = &'a str> + Clone, base: &str) -> String {
    let base = base.trim();
    let base = if base.is_empty() { "workspace" } else { base };
    let free = |name: &str| {
        !taken
            .clone()
            .into_iter()
            .any(|t| t.eq_ignore_ascii_case(name))
    };
    if free(base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|name| free(name))
        .expect("an unused name")
}

/// Result of applying a tab click to a multi-selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionUpdate {
    /// Selected tab ids, in no particular order.
    pub selected: Vec<usize>,
    /// The anchor id for the next range selection.
    pub anchor: Option<usize>,
    /// Whether the click should also activate the clicked tab.
    pub activate: bool,
}

/// Apply a tab click to the current selection.
///
/// `tabs` are the tab ids in display order; `selected` are the currently
/// selected ids; `anchor` is the last ordinary or toggle click; `clicked`
/// is the tab that was clicked. `platform_modifier` is Cmd on macOS or
/// Ctrl elsewhere; `shift` is Shift.
///
/// Ordinary click clears the selection and activates the tab. The platform
/// modifier toggles the clicked tab. Shift selects the range from the
/// anchor to the clicked tab. Shift takes precedence over the platform
/// modifier when both are held.
pub fn select_tab(
    tabs: &[usize],
    selected: &[usize],
    anchor: Option<usize>,
    clicked: usize,
    platform_modifier: bool,
    shift: bool,
) -> SelectionUpdate {
    if shift {
        // An anchor that is not among the tabs shown (filtered out, closed)
        // falls back to the clicked tab.
        let anchor = anchor.filter(|a| tabs.contains(a)).unwrap_or(clicked);
        let range = range_between(tabs, anchor, clicked);
        SelectionUpdate {
            selected: range,
            anchor: Some(anchor),
            activate: false,
        }
    } else if platform_modifier {
        let mut new_selected: Vec<usize> = selected.to_vec();
        if new_selected.contains(&clicked) {
            new_selected.retain(|&id| id != clicked);
        } else {
            new_selected.push(clicked);
        }
        SelectionUpdate {
            selected: new_selected,
            anchor: Some(clicked),
            activate: false,
        }
    } else {
        SelectionUpdate {
            selected: Vec::new(),
            anchor: Some(clicked),
            activate: true,
        }
    }
}

fn range_between(tabs: &[usize], from: usize, to: usize) -> Vec<usize> {
    let Some(from_idx) = tabs.iter().position(|&id| id == from) else {
        return Vec::new();
    };
    let Some(to_idx) = tabs.iter().position(|&id| id == to) else {
        return Vec::new();
    };
    let (start, end) = if from_idx <= to_idx {
        (from_idx, to_idx)
    } else {
        (to_idx, from_idx)
    };
    tabs[start..=end].to_vec()
}

/// Decide the new pinned state for a multi-selection.
///
/// If any selected tab is unpinned, every selected tab is pinned; otherwise
/// every selected tab is unpinned. Returns `None` when the selection is empty.
pub fn pin_state_for_selection(
    is_pinned: impl Fn(usize) -> bool,
    selected: &[usize],
) -> Option<bool> {
    if selected.is_empty() {
        return None;
    }
    Some(selected.iter().any(|&id| !is_pinned(id)))
}

/// Where a new tab asked to go at `to` lands among `len` tabs whose first
/// `pinned_count` are pinned: pinned tabs stay ahead of the rest, so it is
/// kept inside its own group, at the nearest end when `to` is outside it.
pub fn slot_in_pin_group(to: usize, pinned: bool, pinned_count: usize, len: usize) -> usize {
    if pinned {
        to.min(pinned_count)
    } else {
        to.clamp(pinned_count, len)
    }
}

/// The active tab index after closing tabs at `removed` indices.
///
/// `len` is the original number of tabs; `active` is the original active
/// index. `removed` must contain distinct indices in any order.
pub fn active_after_removals(len: usize, active: usize, removed: &[usize]) -> usize {
    let removed_set: HashSet<usize> = removed.iter().copied().collect();
    let removed_before = removed_set.iter().filter(|&&idx| idx < active).count();
    let remaining = len.saturating_sub(removed_set.len());
    active
        .saturating_sub(removed_before)
        .min(remaining.saturating_sub(1))
}

/// What a left click on a tab does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabClick {
    /// Show the tab (and keep it as the range anchor).
    Activate,
    /// Start renaming the tab (plain double-click).
    Rename,
    /// Toggle or range-select; never activates.
    Select,
    /// Nothing: the second click of a modified double-click.
    Ignore,
}

/// Decide a tab click from its count and modifiers. Modifiers win over the
/// click count, so a Cmd/Ctrl/Shift double-click never starts a rename.
pub fn tab_click_action(click_count: usize, platform_modifier: bool, shift: bool) -> TabClick {
    match (platform_modifier || shift, click_count) {
        (true, 0 | 1) => TabClick::Select,
        (true, _) => TabClick::Ignore,
        (false, 0 | 1) => TabClick::Activate,
        (false, _) => TabClick::Rename,
    }
}

/// Return the indices of tabs removed in one batch from highest to lowest:
/// removing in this order keeps every remaining index valid, and pushing
/// closes onto the reopen stack in this order makes the lowest index pop
/// (reopen) first.
pub fn close_stack_order(indices: &[usize]) -> Vec<usize> {
    let mut sorted = indices.to_vec();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    sorted
}

/// Adjust a workspace index after another workspace is deleted.
/// Returns `None` when the indexed state referred to the deleted workspace.
pub fn adjust_workspace_index_after_delete(index: usize, deleted: usize) -> Option<usize> {
    if index == deleted {
        None
    } else if index > deleted {
        Some(index - 1)
    } else {
        Some(index)
    }
}

/// Reorder workspaces by moving the workspace at `from` to `to`.
///
/// Returns a vector where position `new_index` holds the old index that now
/// sits there.
pub fn reorder_workspaces(count: usize, from: usize, to: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..count).collect();
    if from != to && from < count && to < count {
        let item = order.remove(from);
        order.insert(to, item);
    }
    order
}

/// The stored order after moving the workspace drawn at `from` to the drawn
/// position `to`, as [`reorder_workspaces`] does for stored positions.
/// `drawn` is [`sidebar_order`]; the result is a stored order (position
/// `new_index` holds the old index that now sits there).
pub fn reorder_drawn(drawn: &[usize], from: usize, to: usize) -> Vec<usize> {
    reorder_workspaces(drawn.len(), from, to)
        .into_iter()
        .map(|at| drawn[at])
        .collect()
}

/// One step from `current` (forward or back, wrapping around) to the nearest
/// other item `marked` holds as `true`: every workspace in sidebar order, or
/// a workspace's agent tabs. `None` when no other item is marked (zero or one
/// workspace, no agent tab besides the shown one).
pub fn step(marked: &[bool], current: usize, forward: bool) -> Option<usize> {
    let len = marked.len();
    if len == 0 {
        return None;
    }
    let current = current.min(len - 1);
    (1..len)
        .map(|k| {
            if forward {
                (current + k) % len
            } else {
                (current + len - k) % len
            }
        })
        .find(|&index| marked[index])
}

/// Map old workspace indices to their new indices from a reordering.
///
/// `order[new_index] == old_index`. The returned vector satisfies
/// `remap[old_index] == new_index`.
pub fn workspace_index_remap(order: &[usize]) -> Vec<usize> {
    let mut remap = vec![0; order.len()];
    for (new_idx, old_idx) in order.iter().enumerate() {
        remap[*old_idx] = new_idx;
    }
    remap
}

/// What closing a workspace's last tab does while other workspaces are
/// open (with only one, it always stays). The user's choice in
/// Configuration, saved in the app's `settings.json` ([`Self::SETTINGS_KEY`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LastTabClose {
    /// Ask each time, with a way to remember the answer.
    #[default]
    Ask,
    /// Close the workspace too and show the previous one.
    CloseWorkspace,
    /// Keep the empty workspace open.
    KeepOpen,
}

impl LastTabClose {
    /// Key of the app's `settings.json`.
    pub const SETTINGS_KEY: &'static str = "lastTabClose";
    pub const ALL: [Self; 3] = [Self::Ask, Self::CloseWorkspace, Self::KeepOpen];

    /// What the settings file calls it.
    pub fn id(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::CloseWorkspace => "close",
            Self::KeepOpen => "keep",
        }
    }

    /// The saved value; anything unreadable asks, so a typo never closes a
    /// workspace on its own.
    pub fn from_json(value: &Value) -> Self {
        value
            .as_str()
            .and_then(|id| Self::ALL.into_iter().find(|choice| choice.id() == id))
            .unwrap_or_default()
    }

    pub fn to_json(self) -> Value {
        Value::from(self.id())
    }
}

/// How the tabs inside each workspace are ordered: pinned tabs first, in
/// the order they were pinned, then the rest newest first. The user's
/// choice in Configuration, saved in the app's `settings.json`
/// ([`Self::SETTINGS_KEY`]). Workspaces themselves are never reordered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TabOrder {
    /// The last message sent or reply finished first.
    #[default]
    Activity,
    /// The most recently opened first; going back to a tab doesn't move it.
    Opened,
}

impl TabOrder {
    /// Key of the app's `settings.json`.
    pub const SETTINGS_KEY: &'static str = "tabOrder";
    pub const ALL: [Self; 2] = [Self::Activity, Self::Opened];

    /// What the settings file calls it.
    pub fn id(self) -> &'static str {
        match self {
            Self::Activity => "activity",
            Self::Opened => "opened",
        }
    }

    /// The saved value; anything unreadable is the default.
    pub fn from_json(value: &Value) -> Self {
        value
            .as_str()
            .and_then(|id| Self::ALL.into_iter().find(|order| order.id() == id))
            .unwrap_or_default()
    }

    pub fn to_json(self) -> Value {
        Value::from(self.id())
    }
}

/// When a tab was opened and when it last had activity (a message sent or
/// a reply finished), as increasing stamps. Zero: unknown (a tab saved
/// before they existed), which keeps its saved place among equals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TabStamps {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub opened: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub active: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl TabStamps {
    pub fn is_unset(&self) -> bool {
        *self == Self::default()
    }

    /// What `order` sorts by: a tab opened after its last activity counts
    /// as active since it opened.
    pub fn key(self, order: TabOrder) -> u64 {
        match order {
            TabOrder::Activity => self.active.max(self.opened),
            TabOrder::Opened => self.opened,
        }
    }
}

/// The next stamp: the current time in milliseconds, but always after
/// `last`, so two events in the same millisecond (or a clock that went
/// back) still order.
pub fn next_stamp(last: u64, now_ms: u64) -> u64 {
    now_ms.max(last + 1)
}

/// The order a workspace's tabs are shown in, as indices into `tabs`
/// (`(pinned, stamps)` in their saved order): pinned ones first in their
/// saved order, then the rest by `order`, newest first. Equal stamps keep
/// their saved order.
pub fn tab_display_order(tabs: &[(bool, TabStamps)], order: TabOrder) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..tabs.len()).collect();
    indices.sort_by(|&a, &b| {
        let ((pinned_a, stamps_a), (pinned_b, stamps_b)) = (tabs[a], tabs[b]);
        pinned_b
            .cmp(&pinned_a)
            .then_with(|| {
                if pinned_a {
                    std::cmp::Ordering::Equal
                } else {
                    stamps_b.key(order).cmp(&stamps_a.key(order))
                }
            })
            .then(a.cmp(&b))
    });
    indices
}

/// How many folders opened or closed as workspaces are remembered.
pub const RECENT_FOLDERS: usize = 10;

/// `recent` (most recent first) once `folder` was opened or closed as a
/// workspace: it goes first, once, and the oldest beyond
/// [`RECENT_FOLDERS`] go. Folders compare as given (the app passes
/// canonical roots).
pub fn remember_folder(recent: &mut Vec<PathBuf>, folder: PathBuf) {
    recent.retain(|known| *known != folder);
    recent.insert(0, folder);
    recent.truncate(RECENT_FOLDERS);
}

/// How many workspaces the title bar's workspace chip lists.
pub const CHIP_WORKSPACES: usize = 8;

/// The workspaces the chip lists, as indices in the window's order: the
/// `cap` used most recently (`last_active`, one per workspace), `current`
/// always among them. Ties go to the earlier workspace.
pub fn chip_workspaces(last_active: &[u64], current: usize, cap: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..last_active.len()).collect();
    order.sort_by_key(|&i| (i != current, std::cmp::Reverse(last_active[i]), i));
    order.truncate(cap);
    order.sort_unstable();
    order
}

/// A sidebar's width (px at 100 % interface size) before anyone drags it.
pub const SIDEBAR_DEFAULT_WIDTH: f32 = 260.;
/// Narrower than this, a sidebar's header no longer fits.
pub const SIDEBAR_MIN_WIDTH: f32 = 200.;
pub const SIDEBAR_MAX_WIDTH: f32 = 480.;
/// The share of the window a sidebar may take at most.
pub const SIDEBAR_MAX_SHARE: f32 = 0.4;

/// A saved width as the app keeps it: between the minimum and the maximum,
/// the default when it isn't a number.
pub fn saved_sidebar_width(width: f32) -> f32 {
    if !width.is_finite() {
        return SIDEBAR_DEFAULT_WIDTH;
    }
    width.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
}

/// The width a sidebar shows at in a `window` this wide: its saved width,
/// held to the window's share (and never below the minimum). The saved width
/// stays, so a wider window gives it back.
pub fn shown_sidebar_width(saved: f32, window: f32) -> f32 {
    let cap = (window * SIDEBAR_MAX_SHARE).clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
    saved_sidebar_width(saved).min(cap)
}

/// What dragging a sidebar's inner edge does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SidebarDrag {
    /// The sidebar takes this width.
    Width(f32),
}

/// Dragging a sidebar's edge to `pointer`, its distance from the sidebar's
/// outer edge, in a `window` this wide. Dragging only ever resizes: both
/// edges clamp, so nothing collapses, compacts, reopens or reorients by
/// itself.
pub fn drag_sidebar_width(pointer: f32, window: f32) -> f32 {
    if !pointer.is_finite() {
        return SIDEBAR_MIN_WIDTH;
    }
    pointer
        .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
        .min(shown_sidebar_width(pointer.max(SIDEBAR_MIN_WIDTH), window))
}

/// State owned by the active drag, not by the sidebar.
#[derive(Clone, Default)]
pub struct SidebarGesture {
    ended: bool,
}

impl SidebarGesture {
    pub fn update(
        &mut self,
        pointer: f32,
        window: f32,
        visible: bool,
        left_held: bool,
    ) -> Option<SidebarDrag> {
        // A later left press must not revive a stale drag payload.
        self.ended |= !left_held;
        if self.ended || !visible || !pointer.is_finite() {
            return None;
        }
        Some(SidebarDrag::Width(drag_sidebar_width(pointer, window)))
    }
}

/// A reversible ease-out-quint visibility transition, independent of layout width.
#[derive(Clone, Copy)]
pub struct SidebarSlide {
    from: f32,
    to: f32,
}

impl SidebarSlide {
    pub const SECONDS: f32 = 0.22;

    pub fn new(from: f32, opening: bool) -> Self {
        Self {
            from,
            to: if opening { 1. } else { 0. },
        }
    }

    pub fn fraction(self, elapsed: f32) -> f32 {
        let t = (elapsed / Self::SECONDS).clamp(0., 1.);
        if t == 0. {
            return self.from;
        }
        if t == 1. {
            return self.to;
        }
        self.to + (self.from - self.to) * (1. - t).powi(5)
    }
}

/// Rename project group `from` to `to` (trimmed) in every membership and
/// in the folded names. A name already in use merges both groups. An empty
/// name or the same one changes nothing. Whether any membership changed.
pub fn rename_project_group<'a>(
    memberships: impl IntoIterator<Item = &'a mut Option<String>>,
    collapsed: &mut Vec<String>,
    from: &str,
    to: &str,
) -> bool {
    let to = to.trim();
    if to.is_empty() || to == from {
        return false;
    }
    let mut changed = false;
    for group in memberships {
        if group.as_deref() == Some(from) {
            *group = Some(to.to_string());
            changed = true;
        }
    }
    if collapsed.iter().any(|name| name == from) {
        collapsed.retain(|name| name != from && name != to);
        collapsed.push(to.to_string());
    }
    changed
}

/// Free every member of project group `name` and forget its fold. The
/// workspaces themselves stay. Whether any membership changed.
pub fn ungroup_project<'a>(
    memberships: impl IntoIterator<Item = &'a mut Option<String>>,
    collapsed: &mut Vec<String>,
    name: &str,
) -> bool {
    let mut changed = false;
    for group in memberships {
        if group.as_deref() == Some(name) {
            *group = None;
            changed = true;
        }
    }
    collapsed.retain(|entry| entry != name);
    changed
}

/// The logo files `before` used that no entry of `now` uses any more, each
/// once, in `before`'s order: copies nothing shows, safe to delete.
pub fn released_logos(before: &[String], now: &[String]) -> Vec<String> {
    let mut released: Vec<String> = Vec::new();
    for logo in before {
        if !now.contains(logo) && !released.contains(logo) {
            released.push(logo.clone());
        }
    }
    released
}

/// The largest image a project group logo may be.
pub const LOGO_MAX_BYTES: usize = 1024 * 1024;

/// The largest side a project group logo may have before it is decoded.
pub const LOGO_MAX_SIDE: u32 = 4096;

/// The largest number of pixels a project group logo may decode across its
/// animated frames (width × height × frames). A static logo may be up to
/// [`LOGO_MAX_SIDE`]²; an animation shares that same budget among its frames.
pub const LOGO_MAX_PIXELS: u64 = LOGO_MAX_SIDE as u64 * LOGO_MAX_SIDE as u64;

/// The extension a project group logo is saved with, read from its bytes:
/// PNG, JPEG, GIF, WebP, ICO or SVG. Anything else, or an image larger than
/// [`LOGO_MAX_BYTES`], is not a logo.
pub fn logo_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.is_empty() || bytes.len() > LOGO_MAX_BYTES {
        return None;
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("jpg");
    }
    if bytes.starts_with(b"GIF8") {
        return Some("gif");
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    if bytes.starts_with(&[0, 0, 1, 0]) {
        return Some("ico");
    }
    // Examine the whole payload (already bounded to [`LOGO_MAX_BYTES`]): an
    // SVG may open with a long comment before its root, so the `<svg` tag can
    // sit beyond the old 1024-byte prefix. The SVG parser still validates it.
    let head = String::from_utf8_lossy(bytes);
    let head = head.trim_start_matches('\u{feff}').trim_start();
    if head.starts_with('<') && head.contains("<svg") {
        return Some("svg");
    }
    None
}

/// The number of image frames a GIF declares, counted from its block
/// structure without decoding any pixel data: an import bounds an
/// animation's total decoded size this way before it is ever rendered.
/// Every frame's rectangle must stay inside the logical canvas, or the
/// decoder would allocate the frame's own (larger) rectangle instead. `None`
/// when the bytes are not such a GIF.
pub fn gif_frames(bytes: &[u8]) -> Option<u32> {
    if !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return None;
    }
    if bytes.len() < 13 {
        return None;
    }
    let canvas_width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let canvas_height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    let mut at = 13usize;
    // The logical screen descriptor's packed byte; a global color table
    // follows the header when its flag is set.
    let packed = bytes[10];
    if packed & 0x80 != 0 {
        at = at.checked_add(3usize << ((packed & 0x07) as usize + 1))?;
    }
    let mut frames = 0u32;
    while at < bytes.len() {
        match bytes[at] {
            // Trailer: the end.
            0x3B => return Some(frames),
            // Extension: its label, then sub-blocks up to a zero length.
            0x21 => at = skip_gif_sub_blocks(bytes, at + 2)?,
            // Image descriptor: another frame, then its optional local color
            // table, the LZW code size and the compressed sub-blocks.
            0x2C => {
                frames = frames.checked_add(1)?;
                if at + 10 > bytes.len() {
                    return None;
                }
                // The frame's rectangle (left, top, width, height) must fit
                // the canvas, or canvas × frames would under-count it.
                let left = u32::from(u16::from_le_bytes([bytes[at + 1], bytes[at + 2]]));
                let top = u32::from(u16::from_le_bytes([bytes[at + 3], bytes[at + 4]]));
                let width = u32::from(u16::from_le_bytes([bytes[at + 5], bytes[at + 6]]));
                let height = u32::from(u16::from_le_bytes([bytes[at + 7], bytes[at + 8]]));
                if left + width > canvas_width || top + height > canvas_height {
                    return None;
                }
                let lct = bytes[at + 9];
                at += 10;
                if lct & 0x80 != 0 {
                    at = at.checked_add(3usize << ((lct & 0x07) as usize + 1))?;
                }
                at = at.checked_add(1)?; // LZW minimum code size
                at = skip_gif_sub_blocks(bytes, at)?;
            }
            _ => return None,
        }
    }
    None
}

/// Skip one run of GIF data sub-blocks — each a length byte then that many
/// bytes, ended by a zero length byte — returning the index just past them.
fn skip_gif_sub_blocks(bytes: &[u8], mut at: usize) -> Option<usize> {
    while at < bytes.len() {
        let len = bytes[at] as usize;
        at = at.checked_add(1)?;
        if len == 0 {
            return Some(at);
        }
        at = at.checked_add(len)?;
        if at > bytes.len() {
            return None;
        }
    }
    None
}

/// The number of frames a WebP declares, counted from its RIFF chunk
/// structure without decoding any pixel data, like
/// [`gif_frames`] for GIF: an import bounds an
/// animation's total decoded size this way before it is ever rendered.
/// `Some(1)` for a static WebP, `Some(n)` for an animated one with `n`
/// frames, and `None` when the bytes are not a well-formed WebP.
pub fn webp_frames(bytes: &[u8]) -> Option<u32> {
    // A WebP opens with `RIFF`, the file size, `WEBP`, then chunks.
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    let (kind, _) = webp_chunk(bytes, 12)?;
    match &kind {
        // VP8 (lossy) and VP8L (lossless) are single-frame; only VP8X can
        // carry an animation.
        b"VP8 " | b"VP8L" => Some(1),
        b"VP8X" => {
            let (_, riff_size) = webp_chunk(bytes, 0)?;
            // The decoder can read trailing frames beyond the declared RIFF size.
            if riff_size as usize != bytes.len() - 8 {
                return None;
            }
            let mut chunks = &bytes[12..];
            let (_, header) = webp_next_chunk(&mut chunks)?;
            let header = header.get(..10)?;
            let animated = header[0] & 0b0000_0010 != 0;
            // The canvas, from the extended header (24-bit little-endian,
            // each stored as size minus one).
            let canvas_width = webp_u24(&header[4..7])?.checked_add(1)?;
            let canvas_height = webp_u24(&header[7..10])?.checked_add(1)?;
            let mut frames = 0u32;
            while !chunks.is_empty() {
                let (kind, frame) = webp_next_chunk(&mut chunks)?;
                if !animated && kind == *b"VP8 " {
                    check_vp8_dimensions(frame, canvas_width, canvas_height)?;
                }
                if animated && kind == *b"ANMF" {
                    frames = frames.checked_add(1)?;
                    // The decoder rejects an ANMF shorter than its frame
                    // header plus one sub-chunk; treat it as malformed too.
                    if frame.len() < 24 {
                        return None;
                    }
                    // A frame's rectangle must stay inside the canvas, or
                    // the decoder rejects it; count only what would decode.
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
                    let mut subchunks = &frame[16..];
                    while !subchunks.is_empty() {
                        let (kind, data) = webp_next_chunk(&mut subchunks)?;
                        let vp8 = match &kind {
                            b"VP8 " => data,
                            b"ALPH" => {
                                let (next, data) = webp_next_chunk(&mut subchunks)?;
                                if next != *b"VP8 " {
                                    return None;
                                }
                                data
                            }
                            _ => continue,
                        };
                        check_vp8_dimensions(vp8, w, h)?;
                    }
                }
            }
            if !animated {
                return Some(1);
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

/// Return only the payload, advancing past its even-byte padding within the parent.
fn webp_next_chunk<'a>(chunks: &mut &'a [u8]) -> Option<([u8; 4], &'a [u8])> {
    let (kind, size) = webp_chunk(chunks, 0)?;
    let end = 8usize.checked_add(size as usize)?;
    let data = chunks.get(8..end)?;
    *chunks = chunks.get(end.checked_add(end & 1)?..)?;
    Some((kind, data))
}

/// The VP8 key frame stores two 14-bit dimensions; the high bits are scale codes.
fn check_vp8_dimensions(data: &[u8], width: u32, height: u32) -> Option<()> {
    let header = data.get(..10)?;
    let w = u16::from_le_bytes([header[6], header[7]]) & 0x3fff;
    let h = u16::from_le_bytes([header[8], header[9]]) & 0x3fff;
    (u32::from(w) == width && u32::from(h) == height).then_some(())
}

/// A 24-bit little-endian integer from three bytes.
fn webp_u24(bytes: &[u8]) -> Option<u32> {
    let bytes = bytes.get(..3)?;
    Some(u32::from(bytes[0]) | (u32::from(bytes[1]) << 8) | (u32::from(bytes[2]) << 16))
}

/// A section of the sidebar in workspace order. A group takes its first
/// member's position, without changing any workspace's stored index.
#[derive(Debug, PartialEq, Eq)]
pub enum ProjectSection<'a> {
    Workspace(usize),
    Group { name: &'a str, members: Vec<usize> },
}

impl ProjectSection<'_> {
    pub fn visible_members(&self, collapsed: &[String], searching: bool) -> &[usize] {
        match self {
            Self::Workspace(index) => std::slice::from_ref(index),
            Self::Group { name, members } => {
                if !searching && collapsed.iter().any(|entry| entry == name) {
                    &[]
                } else {
                    members
                }
            }
        }
    }
}

pub fn project_sections<'a>(
    memberships: impl IntoIterator<Item = Option<&'a str>>,
) -> Vec<ProjectSection<'a>> {
    let mut sections = Vec::new();
    let mut groups = std::collections::HashMap::new();
    for (index, group) in memberships.into_iter().enumerate() {
        let Some(name) = group else {
            sections.push(ProjectSection::Workspace(index));
            continue;
        };
        let next = sections.len();
        let position = *groups.entry(name).or_insert(next);
        if position == next {
            sections.push(ProjectSection::Group {
                name,
                members: vec![index],
            });
        } else if let ProjectSection::Group { members, .. } = &mut sections[position] {
            members.push(index);
        }
    }
    sections
}

/// Workspace indexes in the order the sidebar draws them, folded groups
/// included: the order "next workspace" and the numbered shortcuts follow.
pub fn sidebar_order<'a>(memberships: impl IntoIterator<Item = Option<&'a str>>) -> Vec<usize> {
    project_sections(memberships)
        .iter()
        .flat_map(|section| section.visible_members(&[], true))
        .copied()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn members(names: &[Option<&str>]) -> Vec<Option<String>> {
        names.iter().map(|name| name.map(str::to_string)).collect()
    }

    #[test]
    fn renaming_a_project_group_moves_its_members_and_fold() {
        let mut groups = members(&[Some("Old"), None, Some("Old"), Some("Other")]);
        let mut collapsed = vec!["Old".to_string()];
        assert!(rename_project_group(
            groups.iter_mut(),
            &mut collapsed,
            "Old",
            " New "
        ));
        assert_eq!(
            groups,
            members(&[Some("New"), None, Some("New"), Some("Other")])
        );
        assert_eq!(collapsed, vec!["New".to_string()]);
    }

    #[test]
    fn renaming_onto_an_existing_group_merges_without_duplicates() {
        let mut groups = members(&[Some("A"), Some("B")]);
        let mut collapsed = vec!["A".to_string(), "B".to_string()];
        assert!(rename_project_group(
            groups.iter_mut(),
            &mut collapsed,
            "A",
            "B"
        ));
        assert_eq!(groups, members(&[Some("B"), Some("B")]));
        assert_eq!(collapsed, vec!["B".to_string()]);
    }

    #[test]
    fn an_empty_or_unchanged_group_name_changes_nothing() {
        let mut groups = members(&[Some("A")]);
        let mut collapsed = vec!["A".to_string()];
        assert!(!rename_project_group(
            groups.iter_mut(),
            &mut collapsed,
            "A",
            "  "
        ));
        assert!(!rename_project_group(
            groups.iter_mut(),
            &mut collapsed,
            "A",
            "A"
        ));
        assert_eq!(groups, members(&[Some("A")]));
        assert_eq!(collapsed, vec!["A".to_string()]);
    }

    #[test]
    fn ungrouping_frees_only_that_groups_members() {
        let mut groups = members(&[Some("A"), Some("B"), Some("A")]);
        let mut collapsed = vec!["A".to_string(), "B".to_string()];
        assert!(ungroup_project(groups.iter_mut(), &mut collapsed, "A"));
        assert_eq!(groups, members(&[None, Some("B"), None]));
        assert_eq!(collapsed, vec!["B".to_string()]);
        assert!(!ungroup_project(
            groups.iter_mut(),
            &mut collapsed,
            "Missing"
        ));
    }

    #[test]
    fn a_logo_is_released_once_no_group_uses_it() {
        let names = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Replaced on one group, still shown by another, dropped altogether.
        let before = names(&["old.png", "shared.svg", "gone.gif", "shared.svg"]);
        let now = names(&["new.png", "shared.svg"]);
        assert_eq!(
            released_logos(&before, &now),
            names(&["old.png", "gone.gif"])
        );
        assert!(released_logos(&now, &now).is_empty());
        assert!(released_logos(&[], &now).is_empty());
    }

    #[test]
    fn a_logo_is_recognized_by_its_bytes_not_its_name() {
        assert_eq!(logo_extension(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
        assert_eq!(logo_extension(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(logo_extension(b"GIF89a..."), Some("gif"));
        assert_eq!(logo_extension(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(logo_extension(&[0, 0, 1, 0, 1, 0]), Some("ico"));
        assert_eq!(
            logo_extension(b"\xEF\xBB\xBF<?xml version=\"1.0\"?>\n<svg xmlns=\"x\"></svg>"),
            Some("svg")
        );
        assert_eq!(logo_extension(b"just some text"), None);
        assert_eq!(logo_extension(b""), None);
        let mut big = b"\x89PNG\r\n\x1a\n".to_vec();
        big.resize(LOGO_MAX_BYTES + 1, 0);
        assert_eq!(logo_extension(&big), None);
    }

    #[test]
    fn a_long_leading_comment_does_not_hide_the_svg_root() {
        let mut svg = b"<!--".to_vec();
        svg.extend(vec![b'x'; 4096]);
        svg.extend_from_slice(
            b"--><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>",
        );
        assert_eq!(logo_extension(&svg), Some("svg"));
    }

    /// A structurally valid GIF with `frames` image descriptors, a `width` ×
    /// `height` logical screen and no color tables or pixel data: enough for
    /// [`gif_frames`] to walk its blocks without decoding anything.
    fn synthetic_gif(frames: usize, width: u16, height: u16) -> Vec<u8> {
        let mut gif = Vec::new();
        gif.extend_from_slice(b"GIF89a");
        gif.extend_from_slice(&width.to_le_bytes());
        gif.extend_from_slice(&height.to_le_bytes());
        gif.extend_from_slice(&[0x00, 0x00, 0x00]); // no GCT, background, aspect
        for _ in 0..frames {
            gif.push(0x2C); // image separator
            gif.extend_from_slice(&0u16.to_le_bytes()); // left
            gif.extend_from_slice(&0u16.to_le_bytes()); // top
            gif.extend_from_slice(&1u16.to_le_bytes()); // width
            gif.extend_from_slice(&1u16.to_le_bytes()); // height
            gif.extend_from_slice(&[0x00, 0x02, 0x00]); // no LCT, LZW size, empty sub-blocks
        }
        gif.push(0x3B); // trailer
        gif
    }

    #[test]
    fn gif_frames_counts_blocks_without_decoding_them() {
        assert_eq!(gif_frames(&synthetic_gif(0, 1, 1)), Some(0));
        assert_eq!(gif_frames(&synthetic_gif(1, 1, 1)), Some(1));
        assert_eq!(gif_frames(&synthetic_gif(3, 256, 256)), Some(3));
        assert_eq!(gif_frames(b"not a gif"), None);
        assert_eq!(gif_frames(b"GIF89a"), None);
        // A truncated walk (no trailer) is not a GIF we can bound.
        let mut no_trailer = synthetic_gif(1, 1, 1);
        no_trailer.pop();
        assert_eq!(gif_frames(&no_trailer), None);
    }

    #[test]
    fn gif_frames_walks_a_color_table_and_control_extensions() {
        // The shape the `image` encoder writes: a global color table and a
        // graphic control extension ahead of every frame.
        let mut gif = Vec::new();
        gif.extend_from_slice(b"GIF89a");
        gif.extend_from_slice(&1u16.to_le_bytes());
        gif.extend_from_slice(&1u16.to_le_bytes());
        gif.extend_from_slice(&[0x80, 0x00, 0x00]); // GCT flag (size 0), bg, aspect
        gif.extend_from_slice(&[0, 0, 0, 0, 0, 0]); // 2-entry global color table
        for _ in 0..2 {
            gif.extend_from_slice(&[0x21, 0xF9, 0x04, 0x04, 0x00, 0x00, 0x00, 0x00]);
            gif.push(0x2C);
            gif.extend_from_slice(&0u16.to_le_bytes());
            gif.extend_from_slice(&0u16.to_le_bytes());
            gif.extend_from_slice(&1u16.to_le_bytes());
            gif.extend_from_slice(&1u16.to_le_bytes());
            gif.extend_from_slice(&[0x00, 0x02, 0x00]);
        }
        gif.push(0x3B);
        assert_eq!(gif_frames(&gif), Some(2));
    }

    /// A single-frame GIF with an explicit rectangle on a `canvas` logical
    /// screen (no color tables, no pixel data).
    fn gif_with_frame(
        canvas_width: u16,
        canvas_height: u16,
        left: u16,
        top: u16,
        width: u16,
        height: u16,
    ) -> Vec<u8> {
        let mut gif = Vec::new();
        gif.extend_from_slice(b"GIF89a");
        gif.extend_from_slice(&canvas_width.to_le_bytes());
        gif.extend_from_slice(&canvas_height.to_le_bytes());
        gif.extend_from_slice(&[0x00, 0x00, 0x00]);
        gif.push(0x2C);
        gif.extend_from_slice(&left.to_le_bytes());
        gif.extend_from_slice(&top.to_le_bytes());
        gif.extend_from_slice(&width.to_le_bytes());
        gif.extend_from_slice(&height.to_le_bytes());
        gif.extend_from_slice(&[0x00, 0x02, 0x00]);
        gif.push(0x3B);
        gif
    }

    #[test]
    fn gif_frames_rejects_a_frame_that_sticks_out_of_the_canvas() {
        assert_eq!(gif_frames(&gif_with_frame(1, 1, 0, 0, 1, 1)), Some(1));
        // Wider or taller than the canvas, or offset past its edge, would let
        // the decoder allocate the frame's rectangle rather than the canvas.
        assert_eq!(gif_frames(&gif_with_frame(1, 1, 0, 0, 2, 2)), None);
        assert_eq!(gif_frames(&gif_with_frame(1, 1, 1, 0, 1, 1)), None);
        assert_eq!(gif_frames(&gif_with_frame(1, 1, 0, 1, 1, 1)), None);
    }

    fn extended_webp(animated: bool, alpha: bool, width: u8, height: u8) -> Vec<u8> {
        let mut bytes = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0".to_vec();
        let flags = (u8::from(animated) << 1) | (u8::from(alpha) << 4);
        // Static canvas 3x2, or a 3x2 frame on an 8x8 canvas.
        let (w, h) = if animated { (8, 8) } else { (3, 2) };
        bytes.extend_from_slice(&[flags, 0, 0, 0, w - 1, 0, 0, h - 1, 0, 0]);
        if animated {
            bytes.extend_from_slice(b"ANMF");
            let size = if alpha { 44u32 } else { 34u32 };
            bytes.extend_from_slice(&size.to_le_bytes());
            bytes.extend_from_slice(&[0, 0, 0, 0, 0, 0, 2, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        }
        if alpha {
            bytes.extend_from_slice(b"ALPH\x01\0\0\0\0\0");
        }
        bytes.extend_from_slice(b"VP8 \x0a\0\0\0\x10\0\0\x9d\x01\x2a");
        bytes.extend_from_slice(&[width, 0, height, 0]);
        let size = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        bytes
    }

    #[test]
    fn webp_frames_checks_direct_vp8_against_frame_not_canvas() {
        assert_eq!(webp_frames(&extended_webp(true, false, 3, 2)), Some(1));
        assert_eq!(webp_frames(&extended_webp(true, false, 4, 2)), None);
    }

    #[test]
    fn webp_frames_checks_vp8_after_padded_alpha() {
        assert_eq!(webp_frames(&extended_webp(true, true, 3, 2)), Some(1));
        assert_eq!(webp_frames(&extended_webp(true, true, 3, 1)), None);
    }

    #[test]
    fn webp_frames_rejects_frames_beyond_declared_riff_size() {
        let mut bytes = extended_webp(true, false, 3, 2);
        let frame = bytes.windows(4).position(|w| w == b"ANMF").unwrap();
        bytes.extend_from_within(frame..);
        assert_eq!(webp_frames(&bytes), None);

        let size = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        assert_eq!(webp_frames(&bytes), Some(2));
    }

    #[test]
    fn webp_frames_rejects_unknown_chunk_after_alpha() {
        let mut bytes = extended_webp(true, true, 3, 2);
        let vp8 = bytes.windows(4).position(|w| w == b"VP8 ").unwrap();
        bytes[vp8..vp8 + 4].copy_from_slice(b"TEST");
        assert_eq!(webp_frames(&bytes), None);
    }

    #[test]
    fn webp_frames_requires_vp8_after_alpha_inside_same_frame() {
        let mut bytes = extended_webp(true, true, 3, 2);
        let frame = bytes.windows(4).position(|w| w == b"ANMF").unwrap();
        // End the frame after its 16-byte header and padded 10-byte ALPH chunk.
        bytes[frame + 4..frame + 8].copy_from_slice(&26u32.to_le_bytes());
        assert_eq!(webp_frames(&bytes), None);
    }

    #[test]
    fn webp_frames_checks_static_vp8_against_canvas() {
        assert_eq!(webp_frames(&extended_webp(false, false, 3, 2)), Some(1));
        assert_eq!(webp_frames(&extended_webp(false, false, 3, 3)), None);
    }

    #[test]
    fn webp_frames_skips_odd_length_chunks_and_fails_closed() {
        // Only the RIFF structure matters here. The app tests real image decoding.
        assert_eq!(webp_frames(b"RIFF\x0c\0\0\0WEBPVP8L\0\0\0\0"), Some(1));

        let mut bytes = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0".to_vec();
        bytes.extend_from_slice(&[2, 0, 0, 0, 7, 0, 0, 7, 0, 0]);
        for _ in 0..3 {
            bytes.extend_from_slice(b"ANMF\x18\0\0\0");
            bytes.extend_from_slice(&[0; 24]);
        }
        let size = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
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

    #[test]
    fn sidebar_groups_sibling_workspaces_at_the_first_members_position() {
        let sections =
            project_sections([None, Some("Example"), None, Some("Example"), Some("Other")]);
        assert_eq!(
            sections,
            vec![
                ProjectSection::Workspace(0),
                ProjectSection::Group {
                    name: "Example",
                    members: vec![1, 3]
                },
                ProjectSection::Workspace(2),
                ProjectSection::Group {
                    name: "Other",
                    members: vec![4]
                },
            ]
        );
    }

    #[test]
    fn folded_project_members_are_hidden_unless_searching() {
        let sections = project_sections([Some("Example"), None, Some("Example")]);
        let folded = vec!["Example".to_string()];
        assert!(sections[0].visible_members(&folded, false).is_empty());
        assert_eq!(sections[0].visible_members(&folded, true), &[0, 2]);
        assert_eq!(sections[0].visible_members(&[], false), &[0, 2]);
        assert_eq!(sections[1].visible_members(&folded, false), &[1]);
    }

    #[test]
    fn sidebar_order_lists_each_group_at_its_first_members_place() {
        assert_eq!(
            sidebar_order([Some("A"), None, Some("A"), Some("B"), None, Some("B")]),
            vec![0, 2, 1, 3, 5, 4]
        );
        assert_eq!(sidebar_order([None, None]), vec![0, 1]);
    }

    #[test]
    fn last_tab_close_round_trips_and_unknown_values_ask() {
        for choice in LastTabClose::ALL {
            assert_eq!(LastTabClose::from_json(&choice.to_json()), choice);
        }
        for unknown in [
            Value::from("Close"),
            Value::from("always"),
            Value::from(true),
            Value::Null,
        ] {
            assert_eq!(LastTabClose::from_json(&unknown), LastTabClose::Ask);
        }
    }

    #[test]
    fn sidebar_slide_reverses_from_its_current_width_and_lands_exactly() {
        let closing = SidebarSlide::new(1., false);
        assert_eq!(closing.fraction(0.), 1.);
        let midway = closing.fraction(0.03);
        assert!(midway > 0. && midway < 1.);
        let opening = SidebarSlide::new(midway, true);
        assert_eq!(opening.fraction(0.), midway);
        assert!(opening.fraction(0.06) > midway);
        assert_eq!(opening.fraction(0.22), 1.);
        assert_eq!(closing.fraction(0.22), 0.);
    }

    #[test]
    fn a_drag_ends_with_the_left_button_and_stays_ended() {
        let mut drag = SidebarGesture::default();
        assert_eq!(
            drag.update(139., 1000., true, true),
            Some(SidebarDrag::Width(SIDEBAR_MIN_WIDTH))
        );
        assert_eq!(drag.update(240., 1000., true, false), None);
        assert_eq!(drag.update(240., 1000., true, true), None);
        assert_eq!(drag.update(240., 1000., false, true), None);
    }

    #[test]
    fn a_hidden_panel_never_reopens_from_a_drag() {
        assert_eq!(
            SidebarGesture::default().update(240., 1000., false, true),
            None
        );
        assert_eq!(
            SidebarGesture::default().update(400., 1000., false, true),
            None
        );
    }

    #[test]
    fn a_saved_sidebar_width_stays_between_the_minimum_and_the_maximum() {
        assert_eq!(saved_sidebar_width(320.), 320.);
        assert_eq!(saved_sidebar_width(120.), SIDEBAR_MIN_WIDTH);
        assert_eq!(saved_sidebar_width(900.), SIDEBAR_MAX_WIDTH);
        assert_eq!(saved_sidebar_width(f32::NAN), SIDEBAR_DEFAULT_WIDTH);
        assert_eq!(saved_sidebar_width(f32::INFINITY), SIDEBAR_DEFAULT_WIDTH);
    }

    #[test]
    fn a_sidebar_takes_at_most_40_percent_of_the_window() {
        // Wide window: the saved width shows as is.
        assert_eq!(shown_sidebar_width(400., 1600.), 400.);
        // 1000 px window: 40 % is 400.
        assert_eq!(shown_sidebar_width(480., 1000.), 400.);
        // Never narrower than the minimum, however small the window.
        assert_eq!(shown_sidebar_width(300., 300.), SIDEBAR_MIN_WIDTH);
        assert_eq!(shown_sidebar_width(f32::NAN, 1600.), SIDEBAR_DEFAULT_WIDTH);
    }

    #[test]
    fn dragging_only_resizes_and_clamps_at_both_edges() {
        // Between the edges the pointer's distance is the width.
        assert_eq!(drag_sidebar_width(330., 1600.), 330.);
        // The maximum edge, and the window share, stop the drag there.
        assert_eq!(drag_sidebar_width(700., 1600.), SIDEBAR_MAX_WIDTH);
        assert_eq!(drag_sidebar_width(450., 1000.), 400.);
        // The minimum edge holds at the minimum instead of collapsing.
        assert_eq!(
            drag_sidebar_width(SIDEBAR_MIN_WIDTH - 60., 1600.),
            SIDEBAR_MIN_WIDTH
        );
        assert_eq!(drag_sidebar_width(10., 1600.), SIDEBAR_MIN_WIDTH);
        assert_eq!(drag_sidebar_width(-20., 1600.), SIDEBAR_MIN_WIDTH);
    }

    #[test]
    fn names_stay_unique() {
        let taken = ["Default", "app", "app 2"];
        assert_eq!(unique_name(taken, "new"), "new");
        assert_eq!(unique_name(taken, "App"), "App 3");
        assert_eq!(unique_name(taken, "  "), "workspace");
    }

    #[test]
    fn ordinary_click_clears_selection_and_activates() {
        let update = select_tab(&[1, 2, 3], &[1, 3], Some(1), 2, false, false);
        assert_eq!(update.selected, Vec::<usize>::new());
        assert_eq!(update.anchor, Some(2));
        assert!(update.activate);
    }

    #[test]
    fn platform_modifier_toggles_a_tab() {
        let add = select_tab(&[1, 2, 3], &[1], Some(1), 3, true, false);
        assert_eq!(add.selected, vec![1, 3]);
        assert_eq!(add.anchor, Some(3));
        assert!(!add.activate);

        let remove = select_tab(&[1, 2, 3], &[1, 3], Some(3), 1, true, false);
        assert_eq!(remove.selected, vec![3]);
        assert_eq!(remove.anchor, Some(1));
    }

    #[test]
    fn shift_selects_range_from_anchor() {
        let forward = select_tab(&[10, 20, 30, 40], &[10], Some(10), 30, false, true);
        assert_eq!(forward.selected, vec![10, 20, 30]);
        assert_eq!(forward.anchor, Some(10));
        assert!(!forward.activate);

        let backward = select_tab(&[10, 20, 30, 40], &[40], Some(30), 10, false, true);
        assert_eq!(backward.selected, vec![10, 20, 30]);
        assert_eq!(backward.anchor, Some(30));
    }

    #[test]
    fn shift_without_anchor_selects_clicked_only() {
        let update = select_tab(&[1, 2, 3], &[], None, 2, false, true);
        assert_eq!(update.selected, vec![2]);
        assert_eq!(update.anchor, Some(2));
    }

    #[test]
    fn shift_takes_precedence_over_platform_modifier() {
        let update = select_tab(&[1, 2, 3, 4], &[1], Some(1), 3, true, true);
        assert_eq!(update.selected, vec![1, 2, 3]);
        assert!(!update.activate);
    }

    #[test]
    fn pin_state_pins_when_any_unpinned() {
        assert_eq!(pin_state_for_selection(|_| true, &[1, 2]), Some(false));
        assert_eq!(pin_state_for_selection(|id| id == 1, &[1, 2]), Some(true));
        assert_eq!(pin_state_for_selection(|_| false, &[1]), Some(true));
        assert_eq!(pin_state_for_selection(|_| true, &[]), None);
    }

    #[test]
    fn a_new_tab_lands_inside_its_pin_group() {
        // Two pinned tabs ahead of three others.
        assert_eq!(slot_in_pin_group(1, true, 2, 5), 1);
        assert_eq!(slot_in_pin_group(4, true, 2, 5), 2);
        assert_eq!(slot_in_pin_group(0, false, 2, 5), 2);
        assert_eq!(slot_in_pin_group(3, false, 2, 5), 3);
        assert_eq!(slot_in_pin_group(9, false, 2, 5), 5);
        // No pins: any slot up to the end.
        assert_eq!(slot_in_pin_group(0, false, 0, 3), 0);
    }

    #[test]
    fn active_after_removals_keeps_or_clamps_active() {
        // Active after removed tabs: unchanged.
        assert_eq!(active_after_removals(5, 3, &[0, 1]), 1);
        // Active before removed tabs: unchanged.
        assert_eq!(active_after_removals(5, 0, &[2, 3]), 0);
        // Active removed: selects the previous surviving tab.
        assert_eq!(active_after_removals(4, 3, &[2, 3]), 1);
        // Last tab removed: clamps.
        assert_eq!(active_after_removals(2, 1, &[1]), 0);
    }

    #[test]
    fn close_stack_order_is_descending() {
        assert_eq!(close_stack_order(&[1, 5, 2]), vec![5, 2, 1]);
        assert_eq!(close_stack_order(&[0]), vec![0]);
    }

    #[test]
    fn modifiers_win_over_click_count() {
        use TabClick::*;
        assert_eq!(tab_click_action(1, false, false), Activate);
        assert_eq!(tab_click_action(2, false, false), Rename);
        assert_eq!(tab_click_action(1, true, false), Select);
        assert_eq!(tab_click_action(1, false, true), Select);
        assert_eq!(tab_click_action(2, true, false), Ignore);
        assert_eq!(tab_click_action(2, false, true), Ignore);
        assert_eq!(tab_click_action(3, true, true), Ignore);
    }

    #[test]
    fn shift_with_a_hidden_anchor_falls_back_to_the_clicked_tab() {
        // The anchor (99) is not among the tabs shown (filtered by search).
        let update = select_tab(&[1, 2, 3], &[], Some(99), 2, false, true);
        assert_eq!(update.selected, vec![2]);
        assert_eq!(update.anchor, Some(2));
    }

    #[test]
    fn shift_after_an_ordinary_click_selects_from_that_tab() {
        let tabs = [1, 2, 3, 4];
        let click = select_tab(&tabs, &[], None, 2, false, false);
        assert!(click.activate);
        let range = select_tab(&tabs, &click.selected, click.anchor, 4, false, true);
        assert_eq!(range.selected, vec![2, 3, 4]);
    }

    #[test]
    fn adjust_workspace_index_after_delete_shifts_or_drops() {
        assert_eq!(adjust_workspace_index_after_delete(0, 0), None);
        assert_eq!(adjust_workspace_index_after_delete(1, 0), Some(0));
        assert_eq!(adjust_workspace_index_after_delete(2, 1), Some(1));
        assert_eq!(adjust_workspace_index_after_delete(0, 2), Some(0));
    }

    #[test]
    fn reorder_workspaces_moves_and_keeps_others() {
        assert_eq!(reorder_workspaces(5, 0, 3), vec![1, 2, 3, 0, 4]);
        assert_eq!(reorder_workspaces(5, 3, 0), vec![3, 0, 1, 2, 4]);
        assert_eq!(reorder_workspaces(3, 1, 1), vec![0, 1, 2]);
        assert_eq!(reorder_workspaces(3, 5, 0), vec![0, 1, 2]);
    }

    #[test]
    fn reorder_drawn_moves_within_the_drawn_order() {
        // Stored [w0(P), w1, w2(P), w3] is drawn 0, 2, 1, 3.
        let drawn = [0, 2, 1, 3];
        // w1 (drawn at 2) onto w2 (drawn at 1) takes its place.
        assert_eq!(reorder_drawn(&drawn, 2, 1), vec![0, 1, 2, 3]);
        // These are final positions, after the caller chooses the drop side.
        assert_eq!(reorder_drawn(&drawn, 1, 2), vec![0, 1, 2, 3]);
        assert_eq!(reorder_drawn(&drawn, 3, 1), vec![0, 3, 2, 1]);
        assert_eq!(reorder_drawn(&drawn, 1, 1), vec![0, 2, 1, 3]);
    }

    #[test]
    fn a_remembered_folder_goes_first_once_and_the_oldest_beyond_ten_go() {
        use std::path::PathBuf;
        let folder = |n: usize| PathBuf::from(format!("/f{n}"));
        let mut recent = Vec::new();
        remember_folder(&mut recent, folder(1));
        remember_folder(&mut recent, folder(2));
        assert_eq!(recent, [folder(2), folder(1)]);
        // Again: it moves to the front, never twice in the list.
        remember_folder(&mut recent, folder(1));
        assert_eq!(recent, [folder(1), folder(2)]);
        for n in 3..=12 {
            remember_folder(&mut recent, folder(n));
        }
        assert_eq!(RECENT_FOLDERS, 10);
        assert_eq!(recent, (3..=12).rev().map(folder).collect::<Vec<_>>());
    }

    #[test]
    fn the_chip_lists_every_workspace_while_they_fit() {
        assert_eq!(chip_workspaces(&[5, 1, 9], 1, 8), [0, 1, 2]);
        assert_eq!(chip_workspaces(&[], 0, 8), Vec::<usize>::new());
    }

    #[test]
    fn the_chip_lists_the_most_recently_used_in_the_windows_order() {
        // Ten workspaces: 0 and 1 the least recently used.
        let last_active = [1, 2, 30, 40, 50, 60, 70, 80, 90, 100];
        assert_eq!(CHIP_WORKSPACES, 8);
        assert_eq!(
            chip_workspaces(&last_active, 9, CHIP_WORKSPACES),
            [2, 3, 4, 5, 6, 7, 8, 9]
        );
        // The current one is always there, in its place, even when stale;
        // the least recent of the others gives way.
        assert_eq!(
            chip_workspaces(&last_active, 0, CHIP_WORKSPACES),
            [0, 3, 4, 5, 6, 7, 8, 9]
        );
        // Ties keep the window's order.
        assert_eq!(chip_workspaces(&[7, 7, 7], 2, 2), [0, 2]);
    }

    #[test]
    fn workspace_index_remap_inverts_order() {
        let order = vec![1, 2, 3, 0, 4];
        let remap = workspace_index_remap(&order);
        assert_eq!(remap, vec![3, 0, 1, 2, 4]);
        // Verify round-trip: order[new] should map back through remap.
        for (new, old) in order.iter().enumerate() {
            assert_eq!(remap[*old], new);
        }
    }

    /// Next / previous workspace: every one counts, in sidebar order, and the
    /// ends wrap around; with zero or one there is nowhere to go.
    #[test]
    fn stepping_through_workspaces_wraps_and_needs_two() {
        let three = [true; 3];
        assert_eq!(step(&three, 0, true), Some(1));
        assert_eq!(step(&three, 2, true), Some(0));
        assert_eq!(step(&three, 0, false), Some(2));
        assert_eq!(step(&three, 1, false), Some(0));
        assert_eq!(step(&[true], 0, true), None);
        assert_eq!(step(&[true], 0, false), None);
        assert_eq!(step(&[], 0, true), None);
        assert_eq!(step(&[], 0, false), None);
    }

    /// Next / previous agent: only the marked tabs count, the others are
    /// skipped, the ends wrap, and from an unmarked tab (a terminal) the
    /// nearest agent that way is next.
    #[test]
    fn stepping_through_agent_tabs_skips_the_others() {
        // agent, terminal, agent, canvas
        let agents = [true, false, true, false];
        assert_eq!(step(&agents, 0, true), Some(2));
        assert_eq!(step(&agents, 2, true), Some(0));
        assert_eq!(step(&agents, 0, false), Some(2));
        assert_eq!(step(&agents, 1, true), Some(2));
        assert_eq!(step(&agents, 1, false), Some(0));
        assert_eq!(step(&agents, 3, true), Some(0));
        assert_eq!(step(&agents, 3, false), Some(2));
        // The only agent is the shown tab: nothing to move to.
        assert_eq!(step(&[false, true, false], 1, true), None);
        assert_eq!(step(&[false, true, false], 1, false), None);
        // The only agent is another tab: both ways reach it.
        assert_eq!(step(&[false, true], 0, true), Some(1));
        assert_eq!(step(&[false, true], 0, false), Some(1));
        // No agent at all.
        assert_eq!(step(&[false, false], 0, true), None);
    }
}

#[cfg(test)]
mod tab_order_tests {
    use super::*;

    fn stamps(opened: u64, active: u64) -> TabStamps {
        TabStamps { opened, active }
    }

    /// Pinned tabs stay first in their own order; the rest go newest
    /// activity first, whatever their saved place.
    #[test]
    fn activity_puts_pins_first_then_latest_activity() {
        let tabs = [
            (true, stamps(1, 90)),
            (true, stamps(2, 0)),
            (false, stamps(3, 10)),
            (false, stamps(4, 50)),
            (false, stamps(5, 0)),
        ];
        assert_eq!(
            tab_display_order(&tabs, TabOrder::Activity),
            vec![0, 1, 3, 2, 4]
        );
    }

    /// Open A, then B, then go back to A only to read it: B stays first.
    /// Messages don't change the opening order either.
    #[test]
    fn opened_ignores_visits_and_messages() {
        let a = (false, stamps(1, 99));
        let b = (false, stamps(2, 0));
        assert_eq!(tab_display_order(&[a, b], TabOrder::Opened), vec![1, 0]);
        assert_eq!(tab_display_order(&[a, b], TabOrder::Activity), vec![0, 1]);
    }

    /// Tabs saved before stamps existed keep their saved order, after the
    /// ones with stamps.
    #[test]
    fn unstamped_tabs_keep_saved_order() {
        let tabs = [
            (false, TabStamps::default()),
            (false, TabStamps::default()),
            (false, stamps(7, 0)),
        ];
        for order in TabOrder::ALL {
            assert_eq!(tab_display_order(&tabs, order), vec![2, 0, 1]);
        }
    }

    #[test]
    fn stamps_always_increase() {
        assert_eq!(next_stamp(0, 500), 500);
        assert_eq!(next_stamp(500, 500), 501);
        assert_eq!(next_stamp(900, 100), 901);
    }

    #[test]
    fn order_round_trips_and_defaults_to_activity() {
        for order in TabOrder::ALL {
            assert_eq!(TabOrder::from_json(&order.to_json()), order);
        }
        assert_eq!(
            TabOrder::from_json(&Value::from("nope")),
            TabOrder::Activity
        );
        assert_eq!(TabOrder::from_json(&Value::Null), TabOrder::Activity);
    }

    #[test]
    fn unset_stamps_are_not_written() {
        assert_eq!(
            serde_json::to_value(TabStamps::default()).unwrap(),
            serde_json::json!({})
        );
        let back: TabStamps = serde_json::from_value(serde_json::json!({"opened": 3})).unwrap();
        assert_eq!(back, stamps(3, 0));
    }
}
