//! The characters the terminal's own line painter leaves to the font
//! (`gentle_core::box_drawing`: the dashed, double and diagonal lines) and
//! the Block Elements, drawn as lines and fills that fill their cells, so
//! they join across rows and columns at any line height. The text painter
//! would draw them at their natural size, which leaves a gap between two
//! rows of `┆` or of the `▎` a TUI quotes with.

use gpui_kit::{Bounds, Hsla, PathBuilder, Pixels, Point, Size, Window, fill, point, px, size};

/// What one direction of a box-drawing character draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Weight {
    None,
    Light,
    Heavy,
    Double,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Diagonal {
    None,
    /// `╱`, from the lower left corner up to the right.
    Forward,
    /// `╲`, from the upper left corner down to the right.
    Backward,
    /// `╳`.
    Cross,
}

/// What a box-drawing character draws in its cell: a line for each
/// direction it goes to (up, down, left and right), then how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Glyph {
    /// Up, down, left and right.
    arms: [Weight; 4],
    /// The lines are dashed: this many dashes to a cell.
    dashes: u8,
    diagonal: Diagonal,
}

const PLAIN: Glyph = Glyph {
    arms: [Weight::None; 4],
    dashes: 0,
    diagonal: Diagonal::None,
};

const UP: usize = 0;
const DOWN: usize = 1;
const LEFT: usize = 2;
const RIGHT: usize = 3;

/// The runs of characters in `GLYPHS`, from their first code point on: the
/// triple and quadruple dashes, the double dashes, the double lines and the
/// diagonals.
const RUNS: [(u32, u32); 4] = [(0x2504, 8), (0x254c, 4), (0x2550, 29), (0x2571, 3)];

/// Generated from the Unicode names; do not edit by hand.
const GLYPHS: [Glyph; 44] = [
    Glyph {
        arms: [Weight::None, Weight::None, Weight::Light, Weight::Light],
        dashes: 3,
        ..PLAIN
    }, // ┄ LIGHT TRIPLE DASH HORIZONTAL
    Glyph {
        arms: [Weight::None, Weight::None, Weight::Heavy, Weight::Heavy],
        dashes: 3,
        ..PLAIN
    }, // ┅ HEAVY TRIPLE DASH HORIZONTAL
    Glyph {
        arms: [Weight::Light, Weight::Light, Weight::None, Weight::None],
        dashes: 3,
        ..PLAIN
    }, // ┆ LIGHT TRIPLE DASH VERTICAL
    Glyph {
        arms: [Weight::Heavy, Weight::Heavy, Weight::None, Weight::None],
        dashes: 3,
        ..PLAIN
    }, // ┇ HEAVY TRIPLE DASH VERTICAL
    Glyph {
        arms: [Weight::None, Weight::None, Weight::Light, Weight::Light],
        dashes: 4,
        ..PLAIN
    }, // ┈ LIGHT QUADRUPLE DASH HORIZONTAL
    Glyph {
        arms: [Weight::None, Weight::None, Weight::Heavy, Weight::Heavy],
        dashes: 4,
        ..PLAIN
    }, // ┉ HEAVY QUADRUPLE DASH HORIZONTAL
    Glyph {
        arms: [Weight::Light, Weight::Light, Weight::None, Weight::None],
        dashes: 4,
        ..PLAIN
    }, // ┊ LIGHT QUADRUPLE DASH VERTICAL
    Glyph {
        arms: [Weight::Heavy, Weight::Heavy, Weight::None, Weight::None],
        dashes: 4,
        ..PLAIN
    }, // ┋ HEAVY QUADRUPLE DASH VERTICAL
    Glyph {
        arms: [Weight::None, Weight::None, Weight::Light, Weight::Light],
        dashes: 2,
        ..PLAIN
    }, // ╌ LIGHT DOUBLE DASH HORIZONTAL
    Glyph {
        arms: [Weight::None, Weight::None, Weight::Heavy, Weight::Heavy],
        dashes: 2,
        ..PLAIN
    }, // ╍ HEAVY DOUBLE DASH HORIZONTAL
    Glyph {
        arms: [Weight::Light, Weight::Light, Weight::None, Weight::None],
        dashes: 2,
        ..PLAIN
    }, // ╎ LIGHT DOUBLE DASH VERTICAL
    Glyph {
        arms: [Weight::Heavy, Weight::Heavy, Weight::None, Weight::None],
        dashes: 2,
        ..PLAIN
    }, // ╏ HEAVY DOUBLE DASH VERTICAL
    Glyph {
        arms: [Weight::None, Weight::None, Weight::Double, Weight::Double],
        ..PLAIN
    }, // ═ DOUBLE HORIZONTAL
    Glyph {
        arms: [Weight::Double, Weight::Double, Weight::None, Weight::None],
        ..PLAIN
    }, // ║ DOUBLE VERTICAL
    Glyph {
        arms: [Weight::None, Weight::Light, Weight::None, Weight::Double],
        ..PLAIN
    }, // ╒ DOWN SINGLE AND RIGHT DOUBLE
    Glyph {
        arms: [Weight::None, Weight::Double, Weight::None, Weight::Light],
        ..PLAIN
    }, // ╓ DOWN DOUBLE AND RIGHT SINGLE
    Glyph {
        arms: [Weight::None, Weight::Double, Weight::None, Weight::Double],
        ..PLAIN
    }, // ╔ DOUBLE DOWN AND RIGHT
    Glyph {
        arms: [Weight::None, Weight::Light, Weight::Double, Weight::None],
        ..PLAIN
    }, // ╕ DOWN SINGLE AND LEFT DOUBLE
    Glyph {
        arms: [Weight::None, Weight::Double, Weight::Light, Weight::None],
        ..PLAIN
    }, // ╖ DOWN DOUBLE AND LEFT SINGLE
    Glyph {
        arms: [Weight::None, Weight::Double, Weight::Double, Weight::None],
        ..PLAIN
    }, // ╗ DOUBLE DOWN AND LEFT
    Glyph {
        arms: [Weight::Light, Weight::None, Weight::None, Weight::Double],
        ..PLAIN
    }, // ╘ UP SINGLE AND RIGHT DOUBLE
    Glyph {
        arms: [Weight::Double, Weight::None, Weight::None, Weight::Light],
        ..PLAIN
    }, // ╙ UP DOUBLE AND RIGHT SINGLE
    Glyph {
        arms: [Weight::Double, Weight::None, Weight::None, Weight::Double],
        ..PLAIN
    }, // ╚ DOUBLE UP AND RIGHT
    Glyph {
        arms: [Weight::Light, Weight::None, Weight::Double, Weight::None],
        ..PLAIN
    }, // ╛ UP SINGLE AND LEFT DOUBLE
    Glyph {
        arms: [Weight::Double, Weight::None, Weight::Light, Weight::None],
        ..PLAIN
    }, // ╜ UP DOUBLE AND LEFT SINGLE
    Glyph {
        arms: [Weight::Double, Weight::None, Weight::Double, Weight::None],
        ..PLAIN
    }, // ╝ DOUBLE UP AND LEFT
    Glyph {
        arms: [Weight::Light, Weight::Light, Weight::None, Weight::Double],
        ..PLAIN
    }, // ╞ VERTICAL SINGLE AND RIGHT DOUBLE
    Glyph {
        arms: [Weight::Double, Weight::Double, Weight::None, Weight::Light],
        ..PLAIN
    }, // ╟ VERTICAL DOUBLE AND RIGHT SINGLE
    Glyph {
        arms: [Weight::Double, Weight::Double, Weight::None, Weight::Double],
        ..PLAIN
    }, // ╠ DOUBLE VERTICAL AND RIGHT
    Glyph {
        arms: [Weight::Light, Weight::Light, Weight::Double, Weight::None],
        ..PLAIN
    }, // ╡ VERTICAL SINGLE AND LEFT DOUBLE
    Glyph {
        arms: [Weight::Double, Weight::Double, Weight::Light, Weight::None],
        ..PLAIN
    }, // ╢ VERTICAL DOUBLE AND LEFT SINGLE
    Glyph {
        arms: [Weight::Double, Weight::Double, Weight::Double, Weight::None],
        ..PLAIN
    }, // ╣ DOUBLE VERTICAL AND LEFT
    Glyph {
        arms: [Weight::None, Weight::Light, Weight::Double, Weight::Double],
        ..PLAIN
    }, // ╤ DOWN SINGLE AND HORIZONTAL DOUBLE
    Glyph {
        arms: [Weight::None, Weight::Double, Weight::Light, Weight::Light],
        ..PLAIN
    }, // ╥ DOWN DOUBLE AND HORIZONTAL SINGLE
    Glyph {
        arms: [Weight::None, Weight::Double, Weight::Double, Weight::Double],
        ..PLAIN
    }, // ╦ DOUBLE DOWN AND HORIZONTAL
    Glyph {
        arms: [Weight::Light, Weight::None, Weight::Double, Weight::Double],
        ..PLAIN
    }, // ╧ UP SINGLE AND HORIZONTAL DOUBLE
    Glyph {
        arms: [Weight::Double, Weight::None, Weight::Light, Weight::Light],
        ..PLAIN
    }, // ╨ UP DOUBLE AND HORIZONTAL SINGLE
    Glyph {
        arms: [Weight::Double, Weight::None, Weight::Double, Weight::Double],
        ..PLAIN
    }, // ╩ DOUBLE UP AND HORIZONTAL
    Glyph {
        arms: [Weight::Light, Weight::Light, Weight::Double, Weight::Double],
        ..PLAIN
    }, // ╪ VERTICAL SINGLE AND HORIZONTAL DOUBLE
    Glyph {
        arms: [Weight::Double, Weight::Double, Weight::Light, Weight::Light],
        ..PLAIN
    }, // ╫ VERTICAL DOUBLE AND HORIZONTAL SINGLE
    Glyph {
        arms: [
            Weight::Double,
            Weight::Double,
            Weight::Double,
            Weight::Double,
        ],
        ..PLAIN
    }, // ╬ DOUBLE VERTICAL AND HORIZONTAL
    Glyph {
        arms: [Weight::None, Weight::None, Weight::None, Weight::None],
        diagonal: Diagonal::Forward,
        ..PLAIN
    }, // ╱ LIGHT DIAGONAL UPPER RIGHT TO LOWER LEFT
    Glyph {
        arms: [Weight::None, Weight::None, Weight::None, Weight::None],
        diagonal: Diagonal::Backward,
        ..PLAIN
    }, // ╲ LIGHT DIAGONAL UPPER LEFT TO LOWER RIGHT
    Glyph {
        arms: [Weight::None, Weight::None, Weight::None, Weight::None],
        diagonal: Diagonal::Cross,
        ..PLAIN
    }, // ╳ LIGHT DIAGONAL CROSS
];

/// The lines `c` draws, if it is one of the box-drawing characters drawn here.
fn lines(c: char) -> Option<Glyph> {
    let code = c as u32;
    let mut base = 0;
    for &(first, count) in &RUNS {
        if let Some(offset) = code.checked_sub(first).filter(|offset| *offset < count) {
            return Some(GLYPHS[base + offset as usize]);
        }
        base += count as usize;
    }
    None
}

/// A part of the cell filled solid, as a Block Element draws it: fractions
/// of the cell from its corner, and how opaque.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Block {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    opacity: f32,
}

/// What a Block Element fills: one part, or two for the quadrants.
type Fills = [Block; 2];

const NOTHING: Block = Block {
    x: 0.,
    y: 0.,
    width: 0.,
    height: 0.,
    opacity: 1.,
};

const fn block(x: f32, y: f32, width: f32, height: f32, opacity: f32) -> Block {
    Block {
        x,
        y,
        width,
        height,
        opacity,
    }
}

const fn part(x: f32, y: f32, width: f32, height: f32, opacity: f32) -> Fills {
    [block(x, y, width, height, opacity), NOTHING]
}

/// Two parts, for the quadrants that are not one rectangle.
const fn pair(first: Block, second: Block) -> Fills {
    [first, second]
}

/// From U+2580 on: the Block Elements, the halves and eighth parts, the
/// shades (as translucency) and the quadrants.
const BLOCKS: [Fills; 32] = [
    part(0., 0., 1., 0.5, 1.),      // ▀ upper half
    part(0., 0.875, 1., 0.125, 1.), // ▁ lower one eighth
    part(0., 0.75, 1., 0.25, 1.),   // ▂ lower one quarter
    part(0., 0.625, 1., 0.375, 1.), // ▃ lower three eighths
    part(0., 0.5, 1., 0.5, 1.),     // ▄ lower half
    part(0., 0.375, 1., 0.625, 1.), // ▅ lower five eighths
    part(0., 0.25, 1., 0.75, 1.),   // ▆ lower three quarters
    part(0., 0.125, 1., 0.875, 1.), // ▇ lower seven eighths
    part(0., 0., 1., 1., 1.),       // █ full
    part(0., 0., 0.875, 1., 1.),    // ▉ left seven eighths
    part(0., 0., 0.75, 1., 1.),     // ▊ left three quarters
    part(0., 0., 0.625, 1., 1.),    // ▋ left five eighths
    part(0., 0., 0.5, 1., 1.),      // ▌ left half
    part(0., 0., 0.375, 1., 1.),    // ▍ left three eighths
    part(0., 0., 0.25, 1., 1.),     // ▎ left one quarter
    part(0., 0., 0.125, 1., 1.),    // ▏ left one eighth
    part(0.5, 0., 0.5, 1., 1.),     // ▐ right half
    part(0., 0., 1., 1., 0.25),     // ░ light shade
    part(0., 0., 1., 1., 0.5),      // ▒ medium shade
    part(0., 0., 1., 1., 0.75),     // ▓ dark shade
    part(0., 0., 1., 0.125, 1.),    // ▔ upper one eighth
    part(0.875, 0., 0.125, 1., 1.), // ▕ right one eighth
    part(0., 0.5, 0.5, 0.5, 1.),    // ▖ lower left
    part(0.5, 0.5, 0.5, 0.5, 1.),   // ▗ lower right
    part(0., 0., 0.5, 0.5, 1.),     // ▘ upper left
    pair(block(0., 0., 0.5, 1., 1.), block(0.5, 0.5, 0.5, 0.5, 1.)), // ▙ upper left, lower left and lower right
    pair(block(0., 0., 0.5, 0.5, 1.), block(0.5, 0.5, 0.5, 0.5, 1.)), // ▚ upper left and lower right
    pair(block(0., 0., 1., 0.5, 1.), block(0., 0.5, 0.5, 0.5, 1.)), // ▛ upper left, upper right and lower left
    pair(block(0., 0., 1., 0.5, 1.), block(0.5, 0.5, 0.5, 0.5, 1.)), // ▜ upper left, upper right and lower right
    part(0.5, 0., 0.5, 0.5, 1.),                                     // ▝ upper right
    pair(block(0.5, 0., 0.5, 0.5, 1.), block(0., 0.5, 0.5, 0.5, 1.)), // ▞ upper right and lower left
    pair(block(0.5, 0., 0.5, 0.5, 1.), block(0., 0.5, 1., 0.5, 1.)), // ▟ upper right, lower left and lower right
];

/// What `c` draws: the lines of a box-drawing character, or the fills of a
/// Block Element.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Shape {
    Lines(Glyph),
    Fill(Fills),
}

/// What `c` draws, if the pane draws it itself.
pub(crate) fn shape(c: char) -> Option<Shape> {
    if let Some(lines) = lines(c) {
        return Some(Shape::Lines(lines));
    }
    let index = (c as u32).checked_sub(0x2580)?;
    (index < BLOCKS.len() as u32).then(|| Shape::Fill(BLOCKS[index as usize]))
}

/// One line of a glyph, in its cell's pixels from the cell's corner.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stroke {
    from: Point<Pixels>,
    to: Point<Pixels>,
    width: Pixels,
}

/// How far the line of arm `arm` runs from the edge it goes to, toward and
/// past the cell's middle: to the middle when nothing crosses it, a little
/// past a single line it crosses, to the farther line of a double one it
/// ends on, and to the near line of a double one it joins or, in a corner
/// of double lines, to the other's line on its own side of the corner.
/// `side` is the line's own side of the middle (-1 or 1 for the two lines
/// of a double one, 0 otherwise).
fn reach(arms: [Weight; 4], arm: usize, side: f32, mid: f32, spread: f32, thick: f32) -> f32 {
    let weight = arms[arm];
    let opposite = arms[arm ^ 1];
    let [first, second] = if arm < 2 {
        [arms[LEFT], arms[RIGHT]]
    } else {
        [arms[UP], arms[DOWN]]
    };
    if first == Weight::None && second == Weight::None {
        return mid;
    }
    if weight != Weight::Double {
        let ends_on_double =
            opposite == Weight::None && (first == Weight::Double || second == Weight::Double);
        return if ends_on_double {
            mid + spread
        } else {
            mid + thick / 2.
        };
    }
    if first != Weight::Double && second != Weight::Double {
        return mid;
    }
    if opposite == Weight::Double || (first != Weight::None && second != Weight::None) {
        return mid - spread;
    }
    // A corner of double lines: the line nearer the corner (on the side the
    // other line comes from) runs on to the other's farther line.
    let corner_side = if second == Weight::Double { -1. } else { 1. };
    mid + if side == corner_side { spread } else { -spread }
}

/// The lines of an arm, each side of the middle: two for a double line.
fn sides(weight: Weight, mid: f32, spread: f32) -> Vec<(f32, f32)> {
    match weight {
        Weight::Double => vec![(-1., mid - spread), (1., mid + spread)],
        _ => vec![(0., mid)],
    }
}

/// A vertical line `x` pixels in, from `from` to `to`: placed to cover
/// whole pixels, so it stays crisp.
fn vertical(out: &mut Vec<Stroke>, x: f32, from: f32, to: f32, width: Pixels) {
    let half = f32::from(width) / 2.;
    let x = (x - half).round() + half;
    out.push(Stroke {
        from: point(px(x), px(from)),
        to: point(px(x), px(to)),
        width,
    });
}

/// A horizontal line `y` pixels in, from `from` to `to`.
fn horizontal(out: &mut Vec<Stroke>, y: f32, from: f32, to: f32, width: Pixels) {
    let half = f32::from(width) / 2.;
    let y = (y - half).round() + half;
    out.push(Stroke {
        from: point(px(from), px(y)),
        to: point(px(to), px(y)),
        width,
    });
}

/// The lines of `glyph` in a cell of `cell` pixels. Every line reaches the
/// edge it goes to, so a neighbor's line continues it. A light line is a
/// pixel thick and a heavy one twice that, for a cell of the text's size;
/// both grow with the interface size.
fn strokes(glyph: Glyph, cell: Size<Pixels>) -> Vec<Stroke> {
    let (width, height) = (f32::from(cell.width), f32::from(cell.height));
    let light = px((height / 16.).round().max(1.));
    let heavy = px((height / 7.).round().max(2.));
    let thickness = |weight: Weight| match weight {
        Weight::Heavy => heavy,
        _ => light,
    };
    // A double line's two lines, each this far from the cell's middle.
    let spread = height / 6.;
    let (mid_x, mid_y) = (width / 2., height / 2.);
    let mut out = Vec::new();
    let line = |out: &mut Vec<Stroke>, from: (f32, f32), to: (f32, f32), width: Pixels| {
        out.push(Stroke {
            from: point(px(from.0), px(from.1)),
            to: point(px(to.0), px(to.1)),
            width,
        });
    };

    match glyph.diagonal {
        Diagonal::None => {}
        Diagonal::Forward => line(&mut out, (0., height), (width, 0.), light),
        Diagonal::Backward => line(&mut out, (0., 0.), (width, height), light),
        Diagonal::Cross => {
            line(&mut out, (0., height), (width, 0.), light);
            line(&mut out, (0., 0.), (width, height), light);
        }
    }
    if glyph.diagonal != Diagonal::None {
        return out;
    }

    let arms = glyph.arms;
    if glyph.dashes > 0 {
        // Each arm is half the cell: the dashes of the cell it covers, cut
        // at the middle.
        let dashes = f32::from(glyph.dashes);
        let part = |length: f32| length / (2. * dashes - 1.);
        for arm in [UP, DOWN] {
            for dash in 0..glyph.dashes {
                let (from, to) = (
                    part(height) * dash as f32 * 2.,
                    part(height) * (dash as f32 * 2. + 1.),
                );
                let (from, to) = if arm == UP {
                    (from, to.min(mid_y))
                } else {
                    (from.max(mid_y), to)
                };
                if arms[arm] != Weight::None && to > from {
                    vertical(&mut out, mid_x, from, to, thickness(arms[arm]));
                }
            }
        }
        for arm in [LEFT, RIGHT] {
            for dash in 0..glyph.dashes {
                let (from, to) = (
                    part(width) * dash as f32 * 2.,
                    part(width) * (dash as f32 * 2. + 1.),
                );
                let (from, to) = if arm == LEFT {
                    (from, to.min(mid_x))
                } else {
                    (from.max(mid_x), to)
                };
                if arms[arm] != Weight::None && to > from {
                    horizontal(&mut out, mid_y, from, to, thickness(arms[arm]));
                }
            }
        }
        return out;
    }

    for (arm, start, towards) in [(UP, 0., 1.), (DOWN, height, -1.)] {
        if arms[arm] == Weight::None {
            continue;
        }
        for (side, x) in sides(arms[arm], mid_x, spread) {
            let far = reach(
                arms,
                arm,
                side,
                mid_y,
                spread,
                f32::from(thickness(arms[arm])),
            );
            vertical(
                &mut out,
                x,
                start,
                start + towards * far,
                thickness(arms[arm]),
            );
        }
    }
    for (arm, start, towards) in [(LEFT, 0., 1.), (RIGHT, width, -1.)] {
        if arms[arm] == Weight::None {
            continue;
        }
        for (side, y) in sides(arms[arm], mid_y, spread) {
            let far = reach(
                arms,
                arm,
                side,
                mid_x,
                spread,
                f32::from(thickness(arms[arm])),
            );
            horizontal(
                &mut out,
                y,
                start,
                start + towards * far,
                thickness(arms[arm]),
            );
        }
    }
    out
}

/// The pixels a block fills in a cell of `cell` pixels, from the cell's
/// corner: its partial side in whole pixels, so it stays crisp, and its full
/// side the cell's own, so neighbors join.
fn bounds(block: Block, cell: Size<Pixels>) -> Bounds<Pixels> {
    let (width, height) = (f32::from(cell.width), f32::from(cell.height));
    let side = |part: f32, whole: f32| {
        if part < 1. {
            (part * whole).round().max(1.)
        } else {
            whole
        }
    };
    // A side that reaches the cell's edge starts where its whole pixels
    // end there, so the parts of a block meet on one pixel in a cell of
    // odd size, which has no exact middle.
    let start = |at: f32, end: f32, whole: f32, side: f32| {
        px(if end >= 1. {
            whole - side
        } else {
            (at * whole).round()
        })
    };
    let (side_x, side_y) = (side(block.width, width), side(block.height, height));
    Bounds::new(
        point(
            start(block.x, block.x + block.width, width, side_x),
            start(block.y, block.y + block.height, height, side_y),
        ),
        size(px(side_x), px(side_y)),
    )
}

/// Paints what a cell holds, `at` its corner, in its color: the lines of a
/// box-drawing character, or the fills of a Block Element.
pub(crate) fn paint(
    shape: Shape,
    cell: Size<Pixels>,
    color: Hsla,
    at: Point<Pixels>,
    window: &mut Window,
) {
    match shape {
        Shape::Lines(glyph) => {
            for stroke in strokes(glyph, cell) {
                let mut path = PathBuilder::stroke(stroke.width);
                path.move_to(at + stroke.from);
                path.line_to(at + stroke.to);
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        }
        Shape::Fill(fills) => {
            for block in fills {
                if block.width > 0. {
                    window.paint_quad(fill(bounds(block, cell) + at, color.opacity(block.opacity)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Diagonal, RUNS, Shape, Weight, bounds, lines, pair, part, shape, strokes};
    use gpui_kit::{Pixels, Size, px, size};

    fn cell() -> Size<Pixels> {
        size(px(8.), px(16.))
    }

    /// The lines of `c` in an 8 x 16 cell: x0, y0, x1, y1, width.
    fn drawn(c: char) -> Vec<(f32, f32, f32, f32, f32)> {
        let Shape::Lines(glyph) = shape(c).unwrap_or_else(|| panic!("{c} is not drawn here"))
        else {
            panic!("{c} is not drawn as lines");
        };
        strokes(glyph, cell())
            .iter()
            .map(|stroke| {
                (
                    f32::from(stroke.from.x),
                    f32::from(stroke.from.y),
                    f32::from(stroke.to.x),
                    f32::from(stroke.to.y),
                    f32::from(stroke.width),
                )
            })
            .collect()
    }

    /// What a Block Element fills in an 8 x 16 cell: x, y, width, height
    /// and opacity of each of its fills.
    fn filled(c: char) -> Vec<(f32, f32, f32, f32, f32)> {
        filled_in(c, cell())
    }

    /// What a Block Element fills in a cell of `cell` pixels.
    fn filled_in(c: char, cell: Size<Pixels>) -> Vec<(f32, f32, f32, f32, f32)> {
        let Shape::Fill(fills) = shape(c).unwrap_or_else(|| panic!("{c} is not a Block Element"))
        else {
            panic!("{c} is not a Block Element");
        };
        fills
            .iter()
            .filter(|block| block.width > 0.)
            .map(|block| {
                let bounds = bounds(*block, cell);
                (
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                    block.opacity,
                )
            })
            .collect()
    }

    /// Whether a line ends on `edge` (0 or the cell's size) along `axis`
    /// (0 for x, 1 for y).
    fn touches(lines: &[(f32, f32, f32, f32, f32)], axis: usize, edge: f32) -> bool {
        lines.iter().any(|line| {
            [[line.0, line.1], [line.2, line.3]]
                .iter()
                .any(|end| (end[axis] - edge).abs() < 0.001)
        })
    }

    /// The characters drawn here as lines: the runs over `GLYPHS`.
    fn glyph_runs_covered() -> Vec<char> {
        RUNS.iter()
            .flat_map(|&(first, count)| {
                (first..first + count).map(|code| char::from_u32(code).unwrap())
            })
            .collect()
    }

    #[test]
    fn only_what_the_line_painter_leaves_is_drawn() {
        for c in glyph_runs_covered() {
            assert!(matches!(shape(c), Some(Shape::Lines(_))), "{c}");
        }
        assert_eq!(glyph_runs_covered().len(), 44);
        // #680's own characters, and everything else.
        for c in ['│', '─', '┌', '┼', '┏', '╭', '╴', 'a', ' ', '|'] {
            assert_eq!(shape(c), None, "{c:?}");
        }
        // Every Block Element is a fill; nothing past them.
        for code in 0x2580..=0x259F {
            assert!(
                matches!(shape(char::from_u32(code).unwrap()), Some(Shape::Fill(_))),
                "{code:04X}"
            );
        }
        assert_eq!(shape(char::from_u32(0x25A0).unwrap()), None);
    }

    /// The point of drawing lines: each reaches the edge it goes to, so a
    /// neighbor's continues it, and no line ends on another edge.
    #[test]
    fn every_line_reaches_its_edge() {
        let (w, h) = (8., 16.);
        for c in glyph_runs_covered() {
            let glyph = lines(c).unwrap();
            if glyph.diagonal != Diagonal::None {
                continue;
            }
            let lines = drawn(c);
            assert!(!lines.is_empty(), "{c}");
            for (arm, axis, edge) in [
                (glyph.arms[0], 1, 0.),
                (glyph.arms[1], 1, h),
                (glyph.arms[2], 0, 0.),
                (glyph.arms[3], 0, w),
            ] {
                if arm != Weight::None {
                    assert!(touches(&lines, axis, edge), "{c} reaches its edge");
                } else {
                    assert!(!touches(&lines, axis, edge), "{c} leaves its edge alone");
                }
            }
        }
    }

    #[test]
    fn double_lines_join_like_the_glyph() {
        let spread = 16. / 6.;
        let near = |lines: &[(f32, f32, f32, f32, f32)], x0: f32, y0: f32, x1: f32, y1: f32| {
            lines.iter().any(|line| {
                (line.0 - x0).abs() < 0.001
                    && (line.1 - y0).abs() < 0.001
                    && (line.2 - x1).abs() < 0.001
                    && (line.3 - y1).abs() < 0.001
                    && line.4 == 1.
            })
        };
        // Two lines, each side of the middle, from edge to edge.
        assert_eq!(
            drawn('═'),
            [
                (0., 5.5, 4., 5.5, 1.),
                (0., 10.5, 4., 10.5, 1.),
                (8., 5.5, 4., 5.5, 1.),
                (8., 10.5, 4., 10.5, 1.)
            ]
        );
        let top_left = drawn('╔');
        assert_eq!(top_left.len(), 4);
        // The lines nearer the corner run on to the others' farther line.
        assert!(near(&top_left, 1.5, 16., 1.5, 8. - spread));
        assert!(near(&top_left, 6.5, 16., 6.5, 8. + spread));
        assert!(near(&top_left, 8., 5.5, 4. - spread, 5.5));
        assert!(near(&top_left, 8., 10.5, 4. + spread, 10.5));
        // A single line between two double ones runs on to the farther one.
        assert!(near(&drawn('╒'), 4.5, 16., 4.5, 8. - spread));
        // A tee of double lines stops at the near one.
        let tee = drawn('╦');
        assert_eq!(tee.len(), 6);
        for line in &tee {
            if line.0 == line.2 {
                assert_eq!(line.1, 16., "{line:?}");
                assert!((line.3 - (8. + spread)).abs() < 0.001, "{line:?}");
            }
        }
    }

    #[test]
    fn dashes_and_diagonals() {
        assert_eq!(
            drawn('┄'),
            [
                (0., 8.5, 1.6, 8.5, 1.),
                (3.2, 8.5, 4., 8.5, 1.),
                (4., 8.5, 4.8, 8.5, 1.),
                (6.4, 8.5, 8., 8.5, 1.)
            ]
        );
        // Four pieces: the middle dash is cut in two at the cell's middle.
        assert_eq!(drawn('┇').len(), 4);
        assert!(
            drawn('┇')
                .iter()
                .all(|line| line.4 == 2. && line.0 == line.2)
        );
        // A double dash: one dash to each half of the cell.
        let double = drawn('╌');
        assert_eq!(double.len(), 2);
        assert_eq!(double[0], (0., 8.5, 8. / 3., 8.5, 1.));
        assert!(
            (double[1].0 - 16. / 3.).abs() < 0.001 && double[1].2 == 8.,
            "{double:?}"
        );
        assert_eq!(drawn('╱'), [(0., 16., 8., 0., 1.)]);
        assert_eq!(drawn('╳').len(), 2);
    }

    #[test]
    fn block_elements_fill_their_part_of_the_cell() {
        assert_eq!(shape('▎'), Some(Shape::Fill(part(0., 0., 0.25, 1., 1.))));
        assert_eq!(shape('▐'), Some(Shape::Fill(part(0.5, 0., 0.5, 1., 1.))));
        assert_eq!(shape('░'), Some(Shape::Fill(part(0., 0., 1., 1., 0.25))));
        assert_eq!(
            shape('▚'),
            Some(Shape::Fill(pair(
                super::block(0., 0., 0.5, 0.5, 1.),
                super::block(0.5, 0.5, 0.5, 0.5, 1.)
            )))
        );
        // A partial side is whole pixels, so it stays crisp; a full side is
        // the cell's own, so neighbors join.
        assert_eq!(filled('▎'), [(0., 0., 2., 16., 1.)]);
        assert_eq!(filled('▏'), [(0., 0., 1., 16., 1.)]);
        assert_eq!(filled('▁'), [(0., 14., 8., 2., 1.)]);
        assert_eq!(filled('▀'), [(0., 0., 8., 8., 1.)]);
        assert_eq!(filled('▕'), [(7., 0., 1., 16., 1.)]);
        assert_eq!(filled('▚').len(), 2);
    }

    /// In a cell of odd size, as a font's cells often are, the parts of a
    /// block meet, on one pixel at most: none is left out between two
    /// halves (in a 9 px cell the left half ends at 5 and the right one
    /// starts at 4), and a part that reaches the cell's edge reaches its
    /// last pixel.
    #[test]
    fn block_elements_meet_in_a_cell_of_odd_size() {
        let near = |a: f32, b: f32| (a - b).abs() < 0.001;
        for cell in [size(px(9.), px(17.)), size(px(7.), px(15.))] {
            let (width, height) = (f32::from(cell.width), f32::from(cell.height));
            for code in 0x2580..=0x259F {
                let c = char::from_u32(code).unwrap();
                let Some(Shape::Fill(fills)) = shape(c) else {
                    continue;
                };
                let pixels: Vec<_> = fills
                    .iter()
                    .filter(|block| block.width > 0.)
                    .map(|block| (*block, bounds(*block, cell)))
                    .collect();
                // Every part against every other: a part that ends where
                // another begins meets it, with no pixel left out between
                // them and at most the one they share.
                let meets = |end: Pixels, start: Pixels| {
                    (-1.001..=0.001).contains(&(f32::from(start) - f32::from(end)))
                };
                for (a, a_px) in &pixels {
                    for (b, b_px) in &pixels {
                        if (a.x, a.y, a.width, a.height) == (b.x, b.y, b.width, b.height) {
                            continue;
                        }
                        if near(a.x + a.width, b.x) {
                            assert!(
                                meets(a_px.origin.x + a_px.size.width, b_px.origin.x),
                                "{c} in {width} x {height}: {:?} and {:?} don't meet",
                                a_px,
                                b_px
                            );
                        }
                        if near(a.y + a.height, b.y) {
                            assert!(
                                meets(a_px.origin.y + a_px.size.height, b_px.origin.y),
                                "{c} in {width} x {height}: {:?} and {:?} don't meet",
                                a_px,
                                b_px
                            );
                        }
                    }
                }
                for (block, px) in pixels {
                    if near(block.x, 0.) {
                        assert_eq!(f32::from(px.origin.x), 0., "{c}");
                    }
                    if near(block.y, 0.) {
                        assert_eq!(f32::from(px.origin.y), 0., "{c}");
                    }
                    if near(block.x + block.width, 1.) {
                        assert!(near(f32::from(px.origin.x + px.size.width), width), "{c}");
                    }
                    if near(block.y + block.height, 1.) {
                        assert!(near(f32::from(px.origin.y + px.size.height), height), "{c}");
                    }
                }
            }
        }
    }
}
