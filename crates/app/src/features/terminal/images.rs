//! Terminal graphics decoded by rio-vt (Kitty, sixel, iTerm2) and painted
//! into GPUI layers.

use std::collections::HashMap;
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
/// it: conversion runs on the UI thread, and the engine takes images of up
/// to 10000 x 10000.
pub(super) const MAX_IMAGE_SIDE: usize = 4096;

/// Whether the pane converts an image this big.
pub(super) fn within_image_cap(width: usize, height: usize) -> bool {
    width <= MAX_IMAGE_SIDE && height <= MAX_IMAGE_SIDE
}

/// The images the engine decoded, by the keys it addresses them with (a
/// Kitty image id, or a sixel/iTerm2 graphic id above `1 << 32`), and the
/// ones it dropped since the last repaint: their textures are freed then.
#[derive(Default)]
pub(super) struct ImageStore {
    pub(super) images: HashMap<u64, DecodedImage>,
    pub(super) dropped: Vec<Arc<RenderImage>>,
}

pub(super) struct DecodedImage {
    pub(super) image: Arc<RenderImage>,
    pub(super) width: usize,
    pub(super) height: usize,
}

impl ImageStore {
    /// Keeps what an update from the engine carries and forgets what it
    /// removed; the same key uploaded again replaces its pixels.
    pub(super) fn update(&mut self, queues: UpdateQueues) {
        for key in queues.remove_queue {
            if let Some(old) = self.images.remove(&key) {
                self.dropped.push(old.image);
            }
        }
        for (image_id, data) in queues.pending_images {
            self.keep(u64::from(image_id), data.width, data.height, &data.pixels);
        }
        for data in queues.pending {
            self.keep(
                (1 << 32) + data.id.get(),
                data.width,
                data.height,
                &data.pixels,
            );
        }
    }

    fn keep(&mut self, key: u64, width: usize, height: usize, pixels: &[u8]) {
        if !within_image_cap(width, height) {
            return;
        }
        let Some(image) = render_image(width, height, pixels) else {
            return;
        };
        let decoded = DecodedImage {
            image,
            width,
            height,
        };
        if let Some(old) = self.images.insert(key, decoded) {
            self.dropped.push(old.image);
        }
    }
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
