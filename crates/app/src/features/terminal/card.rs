//! Pasted-image path detection in visible terminal rows and the hover card
//! that previews a pasted picture while the pointer rests on its path.

use std::sync::Arc;

use gpui_kit::{
    App, BorderStyle, Bounds, ContentMask, Corners, Pixels, Point, RenderImage, ShapedLine, Size,
    TextAlign, Window, point, px, quad, size,
};
use rio_vt::crosswords::grid::row::Row;
use rio_vt::crosswords::square::{Square, Wide};

use super::paste::PastedImage;
use super::{RunStyle, colors};
use crate::shared::{language, ui};
/// A pasted image's path as the visible rows show it: for each row it runs
/// through, `(row, first column, cells)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PathSpan {
    pub(super) image: usize,
    pub(super) parts: Vec<(usize, usize, usize)>,
}

/// Where a frame painted each pasted path, with its image: for the pointer.
pub(super) type PathBounds = Vec<(Bounds<Pixels>, usize)>;

/// The pasted image whose path the pointer is on, and the rectangle it
/// is on: for its card.
pub(super) type Hovered = (usize, Bounds<Pixels>);

/// The pasted paths the visible rows show, kept from the last frame: looked
/// for again when the rows or the paths change, not on each repaint.
#[derive(Default)]
pub(super) struct PathSpans {
    key: Option<u64>,
    spans: Vec<PathSpan>,
}

impl PathSpans {
    /// The spans of the pasted `paths` in `rows`.
    pub(super) fn get(&mut self, rows: &[Row<Square>], paths: &[PastedImage]) -> &[PathSpan] {
        let key = spans_key(rows, paths);
        if self.key != Some(key) {
            self.spans = path_spans(rows, paths);
            self.key = Some(key);
        }
        &self.spans
    }
}

/// The pasted images of a frame, with where their paths were last found in
/// the rows.
pub(super) struct PastedPaths<'a> {
    pub(super) images: &'a [PastedImage],
    pub(super) spans: &'a mut PathSpans,
}

impl<'a> PastedPaths<'a> {
    pub(super) fn new(images: &'a [PastedImage], spans: &'a mut PathSpans) -> Self {
        Self { images, spans }
    }
}

/// What `path_spans` reads of the rows and of the pasted paths: the same
/// key means the same spans.
fn spans_key(rows: &[Row<Square>], paths: &[PastedImage]) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher as _};
    let mut hash = DefaultHasher::new();
    for cells in rows {
        for square in &cells.inner {
            square.c().hash(&mut hash);
            std::mem::discriminant(&square.wide()).hash(&mut hash);
            square.wrapline().hash(&mut hash);
        }
    }
    for path in paths {
        path.path.hash(&mut hash);
    }
    hash.finish()
}

/// Space around the card of a pasted picture.
const CARD_PADDING: f32 = 3.;

/// What a frame keeps of a pasted image for its card: the picture, its
/// pixel size, and the header line in the pane's own foreground.
pub(super) struct PathPaint {
    pub(super) index: usize,
    pub(super) image: Arc<RenderImage>,
    pub(super) natural: (usize, usize),
    pub(super) style: RunStyle,
}

/// Where the visible rows show each pasted image's path: every place it
/// occurs, across the soft wrap of a line too.
pub(super) fn path_spans(rows: &[Row<Square>], pasted: &[PastedImage]) -> Vec<PathSpan> {
    let mut spans = Vec::new();
    let mut first = 0;
    while first < rows.len() {
        // One logical line: this row and every row it soft-wraps into, as
        // its characters and the cell of each.
        let mut text = Vec::new();
        let mut cells = Vec::new();
        let mut last = first;
        loop {
            for (col, square) in rows[last].inner.iter().enumerate() {
                if matches!(square.wide(), Wide::Spacer | Wide::LeadingSpacer) {
                    continue;
                }
                let c = square.c();
                // A wide character takes the next cell too.
                let width = if matches!(square.wide(), Wide::Wide) {
                    2
                } else {
                    1
                };
                text.push(if c.is_control() { ' ' } else { c });
                cells.push((last, col, width));
            }
            let wrapped = rows[last]
                .inner
                .last()
                .is_some_and(|square| square.wrapline());
            last += 1;
            if !wrapped || last == rows.len() {
                break;
            }
        }
        for (image, pasted) in pasted.iter().enumerate() {
            let needle: Vec<char> = pasted.path.chars().collect();
            if needle.is_empty() || text.len() < needle.len() {
                continue;
            }
            for start in 0..=text.len() - needle.len() {
                if text[start..start + needle.len()] != needle[..] {
                    continue;
                }
                let mut parts: Vec<(usize, usize, usize)> = Vec::new();
                let mut end = None;
                for (row, col, width) in cells[start..start + needle.len()].iter().copied() {
                    if end != Some((row, col)) {
                        parts.push((row, col, 0));
                    }
                    if let Some((_, _, count)) = parts.last_mut() {
                        *count += width;
                    }
                    end = Some((row, col + width));
                }
                spans.push(PathSpan { image, parts });
            }
        }
        first = last;
    }
    spans
}

/// The pasted image whose path contains `position`, if any, and the
/// rectangle the pointer is on.
pub(super) fn hovered_path(
    path_bounds: &[(Bounds<Pixels>, usize)],
    position: Point<Pixels>,
) -> Option<Hovered> {
    path_bounds
        .iter()
        .find(|(bounds, _)| bounds.contains(&position))
        .map(|(bounds, index)| (*index, *bounds))
}

/// Where a path's card (its header line and picture, `card` big) fits in
/// the pane: under the path, or above it when the pane ends first. A card
/// wider than the pane gets the pane's width.
fn card_bounds(path: Bounds<Pixels>, card: Size<Pixels>, pane: Bounds<Pixels>) -> Bounds<Pixels> {
    let pane_end = pane.origin + pane.size.into();
    let mut origin = point(
        path.origin.x,
        path.origin.y + path.size.height + px(CARD_PADDING),
    );
    if origin.y + card.height > pane_end.y {
        origin.y = path.origin.y - card.height - px(CARD_PADDING);
    }
    if origin.x + card.width > pane_end.x {
        origin.x = pane_end.x - card.width;
    }
    Bounds::new(
        point(origin.x.max(pane.origin.x), origin.y.max(pane.origin.y)),
        size(card.width.min(pane.size.width), card.height),
    )
}

/// The size of a pasted picture in its card: its own, until the pane's
/// width or three fifths of its height make it smaller.
fn picture_size(natural: (usize, usize), pane: Size<Pixels>) -> Size<Pixels> {
    let (natural_width, natural_height) = (natural.0.max(1) as f32, natural.1.max(1) as f32);
    let scale = (f32::from(pane.width) / natural_width)
        .min(f32::from(pane.height) * 0.6 / natural_height)
        .min(1.);
    size(px(natural_width * scale), px(natural_height * scale))
}

/// The card's header line: the catalog's text with the picture's number and
/// pixel size filled in.
fn image_card_header(text: &str, number: usize, natural: (usize, usize)) -> String {
    text.replace("{index}", &number.to_string())
        .replace("{width}", &natural.0.to_string())
        .replace("{height}", &natural.1.to_string())
}
/// The card of a pasted picture while the pointer rests on its path: its
/// header line over the whole picture, next to the path.
pub(super) fn paint_card(
    paths: &[PathPaint],
    cell: Size<Pixels>,
    hovered: Hovered,
    pane: Bounds<Pixels>,
    shaped: &dyn Fn(&str, &RunStyle) -> ShapedLine,
    window: &mut Window,
    cx: &mut App,
) {
    let (index, over) = hovered;
    let Some(picture) = paths.iter().find(|path| path.index == index) else {
        return;
    };
    let image = picture_size(picture.natural, pane.size);
    let header = image_card_header(
        &language::text(cx, "terminal.image_card.header"),
        picture.index + 1,
        picture.natural,
    );
    let line = shaped(&header, &picture.style);
    let card = card_bounds(
        over,
        size(image.width.max(line.width()), cell.height + image.height),
        pane,
    );
    let panel = Bounds::new(
        card.origin - gpui_kit::point(px(CARD_PADDING), px(CARD_PADDING)),
        card.size + size(px(2. * CARD_PADDING), px(2. * CARD_PADDING)),
    );
    window.paint_quad(quad(
        panel,
        px(4.),
        colors::hsla(colors::background_default()),
        px(1.),
        ui::petal_active(),
        BorderStyle::default(),
    ));
    // The header stays in the card, cut at the pane's edge in a narrow one.
    window.with_content_mask(Some(ContentMask { bounds: card }), |window| {
        let _ = line.paint(card.origin, cell.height, TextAlign::Left, None, window, cx);
    });
    let at = card.origin + gpui_kit::point(px(0.), cell.height);
    let _ = window.paint_image(
        panel,
        Bounds::new(at, image),
        Corners::default(),
        picture.image.clone(),
        0,
        false,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pointer picks the path whose cells hold it, and gets the rectangle
    /// it is on for the card.
    #[test]
    fn the_pointer_picks_the_pasted_path_under_it() {
        let first = (
            Bounds::new(point(px(0.), px(0.)), size(px(144.), px(16.))),
            0,
        );
        let over_first = Some((0, first.0));
        let second = (
            Bounds::new(point(px(0.), px(16.)), size(px(104.), px(16.))),
            1,
        );
        let hits = [first, second];
        let over_second = Some((1, second.0));
        assert_eq!(hovered_path(&hits, point(px(50.), px(8.))), over_first);
        assert_eq!(hovered_path(&hits, point(px(150.), px(8.))), None);
        assert_eq!(hovered_path(&hits, point(px(50.), px(0.))), over_first);
        assert_eq!(hovered_path(&hits, point(px(120.), px(24.))), None);
        assert_eq!(hovered_path(&hits, point(px(50.), px(24.))), over_second);
    }

    /// The card with the picture goes under the path, or above it when the
    /// pane ends first, and stays inside the pane's left and right edges.
    #[test]
    fn the_card_of_a_pasted_picture_stays_in_the_pane() {
        let pane = Bounds::new(point(px(0.), px(0.)), size(px(400.), px(100.)));
        let path = Bounds::new(point(px(0.), px(0.)), size(px(144.), px(16.)));
        let card = size(px(200.), px(36.));
        assert_eq!(
            card_bounds(path, card, pane),
            Bounds::new(point(px(0.), px(19.)), size(px(200.), px(36.)))
        );
        // A path near the pane's bottom: above it, ending a padding over it.
        let near_bottom = Bounds::new(point(px(0.), px(84.)), size(px(144.), px(16.)));
        assert_eq!(
            card_bounds(near_bottom, card, pane),
            Bounds::new(point(px(0.), px(45.)), size(px(200.), px(36.)))
        );
        // A card wider than the room on the right moves left to the pane's edge.
        assert_eq!(
            card_bounds(path, size(px(400.), px(36.)), pane).origin.x,
            px(0.)
        );
    }

    /// A card wider than the pane (a long header in a narrow pane) gets the
    /// pane's width: the header fits in the pane.
    #[test]
    fn the_card_of_a_pasted_picture_fits_a_narrow_pane() {
        let pane = Bounds::new(point(px(10.), px(0.)), size(px(120.), px(100.)));
        let path = Bounds::new(point(px(10.), px(0.)), size(px(80.), px(16.)));
        assert_eq!(
            card_bounds(path, size(px(400.), px(36.)), pane),
            Bounds::new(point(px(10.), px(19.)), size(px(120.), px(36.)))
        );
    }

    /// The card's picture keeps its own size until the pane's width or three
    /// fifths of its height makes it smaller.
    #[test]
    fn a_pasted_picture_shrinks_only_to_fit_the_pane() {
        let picture = |natural: (usize, usize), width: f32, height: f32| {
            let got = picture_size(natural, size(px(width), px(height)));
            (f32::from(got.width), f32::from(got.height))
        };
        let near = |got: (f32, f32), want: (f32, f32)| {
            (got.0 - want.0).abs() < 0.01 && (got.1 - want.1).abs() < 0.01
        };
        // Its own size.
        assert!(near(picture((200, 50), 400., 100.), (200., 50.)));
        // Wider than the pane: the pane's width.
        assert!(near(picture((800, 100), 400., 100.), (400., 50.)));
        // Taller than three fifths of the pane: that height.
        assert!(near(picture((100, 300), 400., 100.), (20., 60.)));
        // A picture without pixels still gets one.
        assert!(near(picture((0, 0), 400., 100.), (1., 1.)));
    }

    /// The card's header is the catalog's text with the picture's number
    /// and pixel size filled in, whatever each language writes there.
    #[test]
    fn the_image_card_header_is_filled_from_the_catalog_text() {
        assert_eq!(
            image_card_header("[Image#{index}] png · {width}×{height}", 1, (1200, 800)),
            "[Image#1] png · 1200×800"
        );
        assert_eq!(
            image_card_header("[Imagen#{index}] png · {width}×{height}", 3, (64, 64)),
            "[Imagen#3] png · 64×64"
        );
    }
}
