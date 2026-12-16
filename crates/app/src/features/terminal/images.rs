//! Terminal graphics decoded by rio-vt (Kitty, sixel, iTerm2) and painted
//! into GPUI layers.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use gpui_kit::{Bounds, Corners, Pixels, RenderImage, Window, point, px, size};
use rio_vt::ansi::graphics::{
    KITTY_PLACEHOLDER, KittyOverlayGeometry, OverlayViewport, UpdateQueues, atlas_overlay_geometry,
    kitty_overlay_geometry,
};
use rio_vt::ansi::kitty_virtual::{
    IncompletePlacement, PlaceholderRun, compute_run_geometry, resolve_virtual_placement,
};
use rio_vt::crosswords::Crosswords;
use rio_vt::crosswords::grid::row::Row;
use rio_vt::crosswords::square::Square;
use rio_vt::crosswords::style::Style;

use super::Listener;
/// The most an image may be on a side, in pixels, for the pane to convert
/// it: the engine takes images of up to 10000 x 10000.
pub(super) const MAX_IMAGE_SIDE: usize = 4096;

/// The pixels of all the images a pane keeps at once, as GPUI uploads them
/// (the engine's and the pasted pictures together): over it, the ones that
/// arrived first go. The engine keeps up to 320 MB of its own; this is the
/// pane's copy.
pub(super) const PANE_IMAGE_BUDGET_BYTES: usize = 128 * 1024 * 1024;

/// Whether the pane converts an image this big.
pub(super) fn within_image_cap(width: usize, height: usize) -> bool {
    width <= MAX_IMAGE_SIDE && height <= MAX_IMAGE_SIDE
}

/// What the pane keeps, in the order it arrived: the first is the first to
/// go over the budget, whatever kind it is.
#[derive(Clone, Copy)]
enum Arrival {
    Engine(u64),
    Pasted(usize),
}

/// The images the engine decoded, by the keys it addresses them with (a
/// Kitty image id, or a sixel/iTerm2 graphic id above `1 << 32`), and the
/// ones it dropped since the last repaint: their textures are freed then.
/// Their pixels are converted off the UI thread: `update` hands the ones to
/// convert over, `converted` takes the results back.
pub(super) struct ImageStore {
    pub(super) images: HashMap<u64, DecodedImage>,
    pub(super) dropped: Vec<Arc<RenderImage>>,
    /// What the pane keeps by when it arrived: the first is the first to go
    /// over the budget.
    arrival_order: VecDeque<Arrival>,
    /// The pixels the kept images hold.
    bytes: usize,
    /// The pixels of the pasted pictures the pane keeps for their cards:
    /// they share the budget with the engine's images.
    pasted_bytes: usize,
    /// The pasted pictures the budget let go, an engine image's arrival
    /// costing the oldest: the pane drains as many of its oldest, which frees
    /// their textures; their PNGs stay.
    pub(super) pasted_evicted: usize,
    budget: usize,
    /// The conversion asked last for each key: the result of an older one is
    /// stale, since the key was uploaded again meanwhile.
    conversions: HashMap<u64, u64>,
    next_conversion: u64,
}

pub(super) struct DecodedImage {
    pub(super) image: Arc<RenderImage>,
    pub(super) width: usize,
    pub(super) height: usize,
}

/// An image the engine decoded, on its way to its conversion off the UI
/// thread; `conversion` tells its result apart from an older one of its key.
pub(super) struct RawImage {
    key: u64,
    conversion: u64,
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

/// What the conversion of a `RawImage` came to: `None` when its pixels
/// don't make an image.
pub(super) struct ConvertedImage {
    key: u64,
    conversion: u64,
    image: Option<DecodedImage>,
}

impl Default for ImageStore {
    fn default() -> Self {
        Self {
            images: HashMap::new(),
            dropped: Vec::new(),
            arrival_order: VecDeque::new(),
            bytes: 0,
            pasted_bytes: 0,
            pasted_evicted: 0,
            budget: PANE_IMAGE_BUDGET_BYTES,
            conversions: HashMap::new(),
            next_conversion: 0,
        }
    }
}

impl ImageStore {
    /// Forgets what an update from the engine removed, and hands over its
    /// images for their conversion off the UI thread; their results come
    /// back through `converted`.
    pub(super) fn update(&mut self, queues: UpdateQueues) -> Vec<RawImage> {
        let mut raw = Vec::new();
        for key in queues.remove_queue {
            self.forget(key);
        }
        for (image_id, data) in queues.pending_images {
            raw.extend(self.enqueue(u64::from(image_id), data.width, data.height, data.pixels));
        }
        for data in queues.pending {
            raw.extend(self.enqueue(
                (1 << 32) + data.id.get(),
                data.width,
                data.height,
                data.pixels,
            ));
        }
        raw
    }

    /// `pixels` are the next pixels of `key`. One the pane can't show takes
    /// the old image with it, rather than leaving it to keep painting.
    fn enqueue(
        &mut self,
        key: u64,
        width: usize,
        height: usize,
        pixels: Vec<u8>,
    ) -> Option<RawImage> {
        self.next_conversion += 1;
        self.conversions.insert(key, self.next_conversion);
        if !within_image_cap(width, height) {
            self.forget(key);
            return None;
        }
        Some(RawImage {
            key,
            conversion: self.next_conversion,
            width,
            height,
            pixels,
        })
    }

    /// Takes the conversions as they come back. A key uploaded again since
    /// its conversion was asked keeps its newest pixels: the older result is
    /// passed over. A replacement that didn't convert takes the old image
    /// with it.
    pub(super) fn converted(&mut self, images: Vec<ConvertedImage>) {
        for image in images {
            if self.conversions.get(&image.key) != Some(&image.conversion) {
                continue;
            }
            // The conversion is settled: its key holds no in-flight count.
            self.conversions.remove(&image.key);
            self.remove(image.key);
            if let Some(decoded) = image.image {
                self.keep(image.key, decoded);
            }
        }
    }

    fn keep(&mut self, key: u64, decoded: DecodedImage) {
        self.bytes += decoded.width * decoded.height * 4;
        self.arrival_order.push_back(Arrival::Engine(key));
        self.images.insert(key, decoded);
        self.evict_over_budget();
    }

    /// The pane keeps the pasted pictures it just saved, `sizes` their
    /// bytes: they count in the budget. Returns how many of its oldest
    /// pasted pictures it lets go, to drain from its list; those an engine
    /// image's arrival let go since count here too.
    pub(super) fn pasted_kept(&mut self, sizes: &[usize]) -> usize {
        for bytes in sizes {
            self.pasted_bytes += bytes;
            self.arrival_order.push_back(Arrival::Pasted(*bytes));
        }
        self.evict_over_budget();
        std::mem::take(&mut self.pasted_evicted)
    }

    /// The pane lets go of its `count` oldest pasted pictures, `bytes`
    /// altogether, past the count it keeps: they leave the order too.
    pub(super) fn pasted_removed(&mut self, count: usize, bytes: usize) {
        let mut gone = 0;
        let mut order = VecDeque::with_capacity(self.arrival_order.len());
        while let Some(arrival) = self.arrival_order.pop_front() {
            match arrival {
                Arrival::Pasted(_) if gone < count => gone += 1,
                other => order.push_back(other),
            }
        }
        self.arrival_order = order;
        self.pasted_bytes -= bytes;
    }

    /// Over the budget, the oldest arrival goes, an engine image or a pasted
    /// picture, until what is kept fits it.
    fn evict_over_budget(&mut self) {
        while self.bytes + self.pasted_bytes > self.budget {
            match self.arrival_order.pop_front() {
                Some(Arrival::Engine(key)) => self.remove(key),
                Some(Arrival::Pasted(bytes)) => {
                    self.pasted_bytes -= bytes;
                    self.pasted_evicted += 1;
                }
                None => break,
            }
        }
    }

    /// The image of `key` goes for good, decoded or not: a conversion of
    /// its pixels still in flight is passed over when it lands.
    fn forget(&mut self, key: u64) {
        self.conversions.remove(&key);
        self.remove(key);
    }

    /// The image of `key` goes, its texture to be freed at the next repaint.
    fn remove(&mut self, key: u64) {
        let Some(old) = self.images.remove(&key) else {
            return;
        };
        self.arrival_order
            .retain(|kept| !matches!(kept, Arrival::Engine(kept) if *kept == key));
        self.bytes -= old.width * old.height * 4;
        self.dropped.push(old.image);
    }
}

/// `images` as GPUI paints them: a run for the background executor, since
/// a big one takes a moment.
pub(super) fn convert(images: Vec<RawImage>) -> Vec<ConvertedImage> {
    images
        .into_iter()
        .map(|raw| {
            let RawImage {
                key,
                conversion,
                width,
                height,
                pixels,
            } = raw;
            let image = render_image(width, height, &pixels).map(|image| DecodedImage {
                image,
                width,
                height,
            });
            ConvertedImage {
                key,
                conversion,
                image,
            }
        })
        .collect()
}

/// The engine's pixels (RGBA8, or RGB8; the top row first) as GPUI paints
/// them: its `RenderImage` reads BGRA.
pub(super) fn render_image(width: usize, height: usize, pixels: &[u8]) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(
        width as u32,
        height as u32,
        bgra_pixels(width, height, pixels)?,
    )?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

/// `pixels` with red and blue exchanged and, for RGB, an opaque alpha
/// added; `None` when its length fits neither layout.
fn bgra_pixels(width: usize, height: usize, pixels: &[u8]) -> Option<Vec<u8>> {
    let count = width.checked_mul(height).filter(|count| *count > 0)?;
    let bytes = pixels.len() / count;
    if !matches!(bytes, 3 | 4) || !pixels.len().is_multiple_of(count) {
        return None;
    }
    let mut out = Vec::with_capacity(count * 4);
    for pixel in pixels.chunks_exact(bytes) {
        let alpha = if bytes == 4 { pixel[3] } else { 255 };
        out.extend_from_slice(&[pixel[2], pixel[1], pixel[0], alpha]);
    }
    Some(out)
}

/// The layer of a frame an image paints in, by the engine's reading of
/// the Kitty z-index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ImageLayer {
    Background,
    BelowText,
    AboveText,
}

impl ImageLayer {
    fn from_z(z_index: i32) -> Self {
        if z_index < i32::MIN / 2 {
            Self::Background
        } else if z_index < 0 {
            Self::BelowText
        } else {
            Self::AboveText
        }
    }
}

/// An image the frame paints: the whole image is placed so that the
/// placement's part of it, `visible`, lands where the engine put it.
pub(super) struct ImagePaint {
    pub(super) image: Arc<RenderImage>,
    pub(super) whole: Bounds<Pixels>,
    pub(super) visible: Bounds<Pixels>,
    pub(super) layer: ImageLayer,
}

impl ImagePaint {
    fn new(
        image: Arc<RenderImage>,
        geometry: KittyOverlayGeometry,
        layer: ImageLayer,
    ) -> Option<Self> {
        let [u0, v0, u1, v1] = geometry.source_rect;
        let (du, dv) = (u1 - u0, v1 - v0);
        if geometry.width <= 0. || geometry.height <= 0. || du <= 0. || dv <= 0. {
            return None;
        }
        Some(Self {
            image,
            whole: Bounds::new(
                point(
                    px(geometry.x - u0 * geometry.width / du),
                    px(geometry.y - v0 * geometry.height / dv),
                ),
                size(px(geometry.width / du), px(geometry.height / dv)),
            ),
            visible: Bounds::new(
                point(px(geometry.x), px(geometry.y)),
                size(px(geometry.width), px(geometry.height)),
            ),
            layer,
        })
    }
}

/// The images the engine placed, each once its pixels arrived: the sixel
/// and iTerm2 ones and the Unicode placeholders under the text, then
/// Kitty's by z-index.
pub(super) fn image_paints(
    term: &Crosswords<Listener>,
    images: &ImageStore,
    rows: &[Row<Square>],
    styles: &[Vec<Style>],
    combining: impl Fn(&Square) -> Vec<char>,
    viewport: &OverlayViewport,
) -> Vec<ImagePaint> {
    let mut paints = Vec::new();
    let graphics = &term.graphics;
    for placement in &graphics.atlas_placements {
        let geometry = |_: &DecodedImage| atlas_overlay_geometry(placement, viewport);
        if let Some(paint) =
            placement_paint(images, placement.image_key, geometry, ImageLayer::BelowText)
        {
            paints.push(paint);
        }
    }
    paints.extend(placeholder_paints(
        term, images, rows, styles, combining, viewport,
    ));
    let mut kitty: Vec<_> = graphics.kitty_placements.values().collect();
    kitty.sort_by_key(|placement| {
        (
            placement.z_index,
            placement.image_id,
            placement.placement_id,
        )
    });
    for placement in kitty {
        let geometry = |image: &DecodedImage| {
            kitty_overlay_geometry(placement, image.width, image.height, viewport)
        };
        let layer = ImageLayer::from_z(placement.z_index);
        if let Some(paint) = placement_paint(images, u64::from(placement.image_id), geometry, layer)
        {
            paints.push(paint);
        }
    }
    paints
}

/// An image the engine placed, when its pixels arrived and some of it lies
/// in the viewport.
fn placement_paint(
    images: &ImageStore,
    key: u64,
    geometry: impl FnOnce(&DecodedImage) -> Option<KittyOverlayGeometry>,
    layer: ImageLayer,
) -> Option<ImagePaint> {
    let decoded = images.images.get(&key)?;
    ImagePaint::new(decoded.image.clone(), geometry(decoded)?, layer)
}

/// The Kitty Unicode-placeholder images in the visible rows: each run of
/// placeholder cells that shows one row of an image, as the engine decodes
/// it from the cells' colors and combining marks. They paint under the text.
fn placeholder_paints(
    term: &Crosswords<Listener>,
    images: &ImageStore,
    rows: &[Row<Square>],
    styles: &[Vec<Style>],
    combining: impl Fn(&Square) -> Vec<char>,
    viewport: &OverlayViewport,
) -> Vec<ImagePaint> {
    let mut paints = Vec::new();
    for (screen_line, cells) in rows.iter().enumerate() {
        if !cells.kitty_virtual_placeholder {
            continue;
        }
        let mut run: Option<(IncompletePlacement, usize)> = None;
        for (col, square) in cells.inner.iter().enumerate() {
            let cell = (square.c() == KITTY_PLACEHOLDER).then(|| {
                let style = styles[screen_line][col];
                IncompletePlacement::from_cell(style.fg, style.underline_color, &combining(square))
            });
            // A run ends at a cell that doesn't extend it.
            let ends = run
                .as_ref()
                .is_some_and(|(open, _)| cell.as_ref().is_none_or(|next| !open.can_append(next)));
            if ends && let Some((done, start)) = run.take() {
                paints.extend(run_paints(
                    term,
                    images,
                    done.complete(),
                    screen_line,
                    start,
                    viewport,
                ));
            }
            match (run.as_mut(), cell) {
                (Some((open, _)), Some(_)) => open.append(),
                (None, Some(cell)) => run = Some((cell, col)),
                _ => {}
            }
        }
        if let Some((done, start)) = run.take() {
            paints.extend(run_paints(
                term,
                images,
                done.complete(),
                screen_line,
                start,
                viewport,
            ));
        }
    }
    paints
}

/// The image a run of placeholder cells shows, when its pixels arrived and
/// some of it lies in the viewport.
fn run_paints(
    term: &Crosswords<Listener>,
    images: &ImageStore,
    run: PlaceholderRun,
    screen_line: usize,
    start_col: usize,
    viewport: &OverlayViewport,
) -> Option<ImagePaint> {
    let placement = resolve_virtual_placement(
        &term.graphics.kitty_virtual_placements,
        run.image_id,
        run.placement_id,
    )?;
    let decoded = images.images.get(&u64::from(run.image_id))?;
    let geometry = compute_run_geometry(
        &run,
        placement.columns,
        placement.rows,
        decoded.width as u32,
        decoded.height as u32,
        (placement.x, placement.y, placement.width, placement.height),
        viewport.cell_width,
        viewport.cell_height,
        viewport.origin_x,
        viewport.origin_y,
        screen_line,
        start_col,
    )?;
    ImagePaint::new(
        decoded.image.clone(),
        KittyOverlayGeometry {
            x: geometry.x,
            y: geometry.y,
            width: geometry.width,
            height: geometry.height,
            source_rect: geometry.source_rect,
        },
        ImageLayer::BelowText,
    )
}

/// One layer of the frame's images; GPUI clips each to its visible part.
pub(super) fn paint_images(images: &[ImagePaint], layer: ImageLayer, window: &mut Window) {
    for image in images.iter().filter(|image| image.layer == layer) {
        let _ = window.paint_image(
            image.visible,
            image.whole,
            Corners::default(),
            image.image.clone(),
            0,
            false,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_pixels_become_bgra_images() {
        let rgba = [10, 20, 30, 40, 50, 60, 70, 80];
        assert_eq!(
            bgra_pixels(2, 1, &rgba),
            Some(vec![30, 20, 10, 40, 70, 60, 50, 80])
        );
        assert_eq!(
            bgra_pixels(1, 2, &[10, 20, 30, 40, 50, 60]),
            Some(vec![30, 20, 10, 255, 60, 50, 40, 255])
        );
        assert_eq!(bgra_pixels(2, 1, &[1, 2, 3]), None);
        assert_eq!(bgra_pixels(0, 1, &[]), None);
    }

    /// Hands the store the conversion of what `enqueue` handed over, as the
    /// background executor's result comes back.
    fn converted(images: &mut ImageStore, raw: Option<RawImage>) {
        if let Some(raw) = raw {
            images.converted(convert(vec![raw]));
        }
    }

    /// A replacement the pane can't show takes the old one with it: uploaded
    /// again over the cap, or with pixels that don't make an image, the key
    /// has no image and the old texture is freed.
    #[test]
    fn a_rejected_replacement_removes_the_old_image() {
        let mut images = ImageStore::default();
        let raw = images.enqueue(7, 2, 2, vec![0; 16]);
        converted(&mut images, raw);
        assert_eq!(images.images.len(), 1);
        assert!(
            images
                .enqueue(7, MAX_IMAGE_SIDE + 1, 1, Vec::new())
                .is_none()
        );
        assert!(
            images.images.is_empty(),
            "the over-the-cap replacement left the old image"
        );
        assert_eq!(images.dropped.len(), 1, "the old texture is freed");

        let raw = images.enqueue(7, 2, 2, vec![0; 16]);
        converted(&mut images, raw);
        // Pixels that fit neither RGBA nor RGB.
        let raw = images.enqueue(7, 2, 2, vec![0; 15]);
        converted(&mut images, raw);
        assert!(
            images.images.is_empty(),
            "the replacement that didn't convert left the old image"
        );
        assert_eq!(images.dropped.len(), 2, "the old texture is freed");
    }

    /// A key uploaded again while its first conversion was running keeps
    /// its newest pixels: the older result, back later, is passed over.
    #[test]
    fn a_key_uploaded_again_keeps_its_newest_pixels() {
        let mut images = ImageStore::default();
        let older = images.enqueue(7, 2, 2, vec![0; 16]);
        let newer = images.enqueue(7, 2, 2, vec![255; 16]);
        converted(&mut images, newer);
        converted(&mut images, older);
        assert_eq!(
            images.images[&7].image.as_bytes(0),
            Some(&[255u8; 16][..]),
            "the newest pixels stay"
        );
        assert!(
            images.dropped.is_empty(),
            "the older result is passed over, not kept then freed"
        );
    }

    /// Over the pane's budget the images that arrived first go: the newest
    /// stay, and the oldest's texture is freed.
    #[test]
    fn the_panes_image_budget_evicts_the_oldest_images() {
        // Room for two 2 x 2 images, 16 bytes each.
        let mut images = ImageStore {
            budget: 32,
            ..ImageStore::default()
        };
        for (key, shade) in [(1, 10), (2, 20), (3, 30)] {
            let raw = images.enqueue(key, 2, 2, vec![shade; 16]);
            converted(&mut images, raw);
        }
        let mut kept: Vec<u64> = images.images.keys().copied().collect();
        kept.sort_unstable();
        assert_eq!(kept, [2, 3], "the newest stay");
        assert_eq!(images.dropped.len(), 1);
        assert_eq!(
            images.dropped[0].as_bytes(0).unwrap()[0],
            10,
            "the image that arrived first is the one that went"
        );
    }

    /// A key the engine removes while its pixels were converting is gone
    /// for good: the conversion, back later, doesn't bring the image back.
    #[test]
    fn a_key_removed_by_the_engine_stays_removed_when_its_conversion_lands() {
        let mut images = ImageStore::default();
        let raw = images.enqueue(7, 2, 2, vec![0; 16]);
        images.update(UpdateQueues {
            pending: Vec::new(),
            pending_images: Vec::new(),
            remove_queue: vec![7],
        });
        assert!(images.images.is_empty());
        converted(&mut images, raw);
        assert!(
            images.images.is_empty(),
            "the removed image came back with its conversion"
        );
        assert!(images.dropped.is_empty(), "nothing was kept to free");
    }

    /// The same for a replacement the pane can't show: it settles the
    /// conversion of the pixels it replaces, which lands after it.
    #[test]
    fn a_rejected_replacement_settles_the_conversion_it_replaces() {
        let mut images = ImageStore::default();
        let raw = images.enqueue(7, 2, 2, vec![0; 16]);
        assert!(
            images
                .enqueue(7, MAX_IMAGE_SIDE + 1, 1, Vec::new())
                .is_none()
        );
        converted(&mut images, raw);
        assert!(
            images.images.is_empty(),
            "the pixels the rejected upload replaced came back"
        );
        assert!(images.dropped.is_empty(), "nothing was kept to free");
    }

    /// An upload the pane can't show holds no conversion afterwards:
    /// nothing will come back to settle it.
    #[test]
    fn a_rejected_upload_leaves_no_pending_conversion() {
        let mut images = ImageStore::default();
        assert!(
            images
                .enqueue(7, MAX_IMAGE_SIDE + 1, 1, Vec::new())
                .is_none()
        );
        assert!(images.conversions.is_empty(), "nothing is in flight");
        assert!(images.images.is_empty());
        assert!(images.dropped.is_empty(), "nothing was kept to free");
    }

    /// The budget evicting a key's old image is no removal: a replacement
    /// of that key, still converting, lands as it would have.
    #[test]
    fn a_budget_eviction_keeps_the_conversion_of_the_key() {
        // Room for one 2 x 2 image, 16 bytes.
        let mut images = ImageStore {
            budget: 16,
            ..ImageStore::default()
        };
        let raw = images.enqueue(1, 2, 2, vec![10; 16]);
        converted(&mut images, raw);
        let replacement = images.enqueue(1, 2, 2, vec![20; 16]);
        let raw = images.enqueue(2, 2, 2, vec![30; 16]);
        converted(&mut images, raw);
        assert!(!images.images.contains_key(&1), "the oldest went");
        assert_eq!(images.dropped.len(), 1);
        converted(&mut images, replacement);
        assert_eq!(
            images.images[&1].image.as_bytes(0),
            Some(&[20u8; 16][..]),
            "the replacement of the evicted key lands"
        );
    }

    /// One budget and one order of arrival cover the engine's images and the
    /// pasted pictures: whichever came first goes, whatever kind it is. Each
    /// paste counts its own pictures only.
    #[test]
    fn the_oldest_arrival_goes_whatever_kind_it_is() {
        // Room for two 2 x 2 images, 16 bytes each.
        let store = || ImageStore {
            budget: 32,
            ..ImageStore::default()
        };
        // An engine image older than the pasted pictures goes for them.
        let mut images = store();
        let raw = images.enqueue(1, 2, 2, vec![10; 16]);
        converted(&mut images, raw);
        assert_eq!(images.pasted_kept(&[16]), 0, "16 + 16 bytes fit");
        assert_eq!(images.pasted_kept(&[16]), 0, "the oldest engine image goes");
        assert!(!images.images.contains_key(&1));
        assert_eq!(images.pasted_bytes, 32);

        // Pasted pictures older than an engine image go for it.
        let mut images = store();
        assert_eq!(images.pasted_kept(&[16, 16]), 0);
        let raw = images.enqueue(1, 2, 2, vec![10; 16]);
        converted(&mut images, raw);
        assert!(images.images.contains_key(&1), "the engine image stays");
        assert_eq!(images.pasted_evicted, 1, "the oldest pasted picture went");
        assert_eq!(images.pasted_bytes, 16);

        // Four pastes of 16 bytes in a budget of 64 all stay.
        let mut images = ImageStore {
            budget: 64,
            ..ImageStore::default()
        };
        for _ in 0..4 {
            assert_eq!(images.pasted_kept(&[16]), 0);
        }
        assert_eq!(images.pasted_bytes, 64);
        assert_eq!(
            images.pasted_kept(&[16]),
            1,
            "the oldest pasted goes, not the new one"
        );

        // The count cap's pictures leave the count and the order.
        let mut images = store();
        assert_eq!(images.pasted_kept(&[16, 16]), 0);
        images.pasted_removed(2, 32);
        assert_eq!(images.pasted_bytes, 0);
        assert_eq!(
            images.pasted_kept(&[32]),
            0,
            "the whole budget is free again"
        );
    }

    #[test]
    fn image_layers_follow_rio_thresholds() {
        assert_eq!(ImageLayer::from_z(i32::MIN), ImageLayer::Background);
        assert_eq!(ImageLayer::from_z(i32::MIN / 2 - 1), ImageLayer::Background);
        assert_eq!(ImageLayer::from_z(i32::MIN / 2), ImageLayer::BelowText);
        assert_eq!(ImageLayer::from_z(-1), ImageLayer::BelowText);
        assert_eq!(ImageLayer::from_z(0), ImageLayer::AboveText);
    }

    #[test]
    fn a_crop_places_the_whole_image_behind_its_visible_part() {
        let paint = ImagePaint::new(
            render_image(4, 4, &[0; 64]).unwrap(),
            KittyOverlayGeometry {
                x: 100.,
                y: 50.,
                width: 40.,
                height: 20.,
                source_rect: [0.25, 0.5, 0.75, 1.0],
            },
            ImageLayer::AboveText,
        )
        .unwrap();
        // The lower-right quarter of the image is the visible 40 x 20 at
        // (100, 50): the whole image is 80 x 40 at (80, 30).
        assert_eq!(
            paint.whole,
            Bounds::new(point(px(80.), px(30.)), size(px(80.), px(40.)))
        );
        assert_eq!(
            paint.visible,
            Bounds::new(point(px(100.), px(50.)), size(px(40.), px(20.)))
        );
        // Nothing visible: no paint.
        let empty = KittyOverlayGeometry {
            x: 0.,
            y: 0.,
            width: 0.,
            height: 1.,
            source_rect: [0., 0., 1., 1.],
        };
        assert!(
            ImagePaint::new(
                render_image(1, 1, &[0; 4]).unwrap(),
                empty,
                ImageLayer::AboveText
            )
            .is_none()
        );
    }
}
