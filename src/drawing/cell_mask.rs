//! Cell-sized coverage for generated shapes. Coordinates are local to the
//! cell so colors, cursor inversion and position do not affect the key.
use crate::constants::{
    AA_WIDTH_OUTLINE, ALPHA_THRESHOLD, ALPHA_THRESHOLD_OUTLINE, LINE_THICKNESS_SCALE, OUTLINE_STROKE_HALF, WEDGE_END, WEDGE_START,
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Shape {
    Powerline { right: bool },
    Wedge(u8),
    Symbol(u32),
    Branch(u32),
    /// Rounded box corner, by the sides where its arms leave the cell
    Corner { right: bool, down: bool },
}

impl Shape {
    pub fn for_char(ch: char) -> Option<Self> {
        match ch as u32 {
            0xe0b1 | 0xe0b3 => Some(Self::Powerline {
                right: ch as u32 == 0xe0b1,
            }),
            WEDGE_START..=WEDGE_END => Some(Self::Wedge((ch as u32 - WEDGE_START) as u8)),
            cp if super::blocks::is_shape(cp) => Some(Self::Symbol(cp)),
            cp @ super::branch::START..=super::branch::END => Some(Self::Branch(cp)),
            _ => None,
        }
    }

    /// Fraction of a cell pixel covered by the shape.
    pub fn coverage(self, w: u32, h: u32, x: u32, y: u32) -> f32 {
        match self {
            Self::Wedge(index) => wedge(index, w, h, x, y),
            Self::Branch(cp) => super::branch::coverage(cp, w, h, x, y),
            Self::Corner { right, down } => corner(right, down, w as f32, h as f32, x as f32, y as f32),
            Self::Symbol(cp) => super::blocks::shape_coverage(cp, w, h, x, y),
            Self::Powerline { right } => {
                use super::geometry::distance_to_segment;
                let (far, bottom) = ((w - 1) as f32, (h - 1) as f32);
                let (base, tip) = if right { (0., far) } else { (far, 0.) };
                let edge =
                    |start| distance_to_segment(x as f32, y as f32, base, start, tip, bottom * 0.5);
                let d = edge(0.).min(edge(bottom));
                let a = 1. - (d - OUTLINE_STROKE_HALF).max(0.) / AA_WIDTH_OUTLINE;
                if a > ALPHA_THRESHOLD_OUTLINE {
                    a
                } else {
                    0.
                }
            }
        }
    }
}

/// Thickness of light box lines, also where a corner meets them
pub fn line_thickness(cell_h: f32) -> f32 {
    (cell_h * LINE_THICKNESS_SCALE).clamp(1.0, 2.0).round()
}

fn corner(right: bool, down: bool, w: f32, h: f32, x: f32, y: f32) -> f32 {
    let t = line_thickness(h);
    // Distance along an arm, from the middle of its line
    let along = |at: f32, size: f32, forward: bool| {
        let d = at + 0.5 - (((size - t) * 0.5).round() + t * 0.5);
        if forward { d } else { -d }
    };
    // Leave room for a straight join at the cell edge, even on odd grids.
    let radius = ((w.min(h) - 2.0) * 0.5).max(0.5);
    let a = crate::cell_ink::corner_coverage(along(x, w, right), along(y, h, down), radius, t);
    if a > ALPHA_THRESHOLD { a } else { 0. }
}

// Each of the first 11 diagonals starts at the left edge. Entries give
// its left height in thirds of a cell, its run in half cells and its
// right height in thirds, all measured from the top. Unicode repeats
// these with mirrored x, then repeats all 22 with the opposite fill.
const CUTS: [(i64, i64, i64); 11] = [
    (2, 1, 3),
    (2, 2, 3),
    (1, 1, 3),
    (1, 2, 3),
    (0, 1, 3), // lower left
    (1, 1, 0),
    (1, 2, 0),
    (2, 1, 0),
    (2, 2, 0),
    (3, 1, 0),
    (2, 2, 1), // lower right
];

fn wedge(index: u8, width: u32, height: u32, x: u32, y: u32) -> f32 {
    let (y0, run, y1) = CUTS[(index % 11) as usize];
    let x = if index % 22 >= 11 { width - 1 - x } else { x };
    let (w, h, x, y) = (
        i64::from(width),
        i64::from(height),
        i64::from(x),
        i64::from(y),
    );
    // Evaluate the half plane at the pixel corner farthest above the
    // diagonal, in integer units. a and b are the absolute changes across
    // one pixel in x and y. The atlas limit keeps products in i64 range.
    let dx = 2 * (y1 - y0) * h;
    let a = dx.abs();
    let b = 3 * run * w;
    let z = dx * x + dx.max(0) - run * w * (3 * y - y0 * h);
    // Area above the line. In local coordinates this is the triangle
    // u + v < z clipped to [0, a] x [0, b]. Subtract the two corners
    // outside the pixel. Round once so opposite fills add to exactly 255.
    let above = if z <= 0 {
        0
    } else if z >= a + b {
        255
    } else {
        let twice_area = z * z - (z - a).max(0).pow(2) - (z - b).max(0).pow(2);
        (255 * twice_area + a * b) / (2 * a * b)
    };
    let ink = if index >= 22 { above } else { 255 - above };
    ink as f32 / 255.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wedges_have_the_expected_areas_and_complements() {
        // Independently sum the expected triangular cutouts in twelfths
        // of a cell, including the half-cell diagonal across the middle.
        let expected = [1., 2., 2., 4., 3., 11., 10., 10., 8., 9., 6.];
        let area = |i: u32, w, h, x, y| {
            let ch = char::from_u32(0x1fb3c + i).unwrap();
            (Shape::for_char(ch).unwrap().coverage(w, h, x, y) * 255.).round() as u32
        };
        for (w, h) in [(1, 1), (5, 11), (7, 16), (10, 20), (12, 25), (43, 89)] {
            for i in 0..11 {
                let mut sum = 0;
                for y in 0..h {
                    for x in 0..w {
                        let a = area(i, w, h, x, y);
                        let b = area(i + 11, w, h, w - 1 - x, y);
                        assert_eq!(a, b);
                        assert_eq!(a + area(i + 22, w, h, x, y), 255);
                        assert_eq!(b + area(i + 33, w, h, w - 1 - x, y), 255);
                        if x > 0 {
                            let prev = area(i, w, h, x - 1, y);
                            assert!(if i < 5 { prev >= a } else { prev <= a });
                        }
                        if y > 0 {
                            assert!(area(i, w, h, x, y - 1) <= a);
                        }
                        sum += a;
                    }
                }
                let target = (w * h * 255) as f32 * expected[i as usize] / 12.;
                // Only pixels crossing the line can round by up to half a step.
                assert!((sum as f32 - target).abs() <= (w + h) as f32 / 2.);
            }
        }
    }

    #[test]
    fn powerline_outlines_reflect_and_keep_the_original_ink_bounds() {
        let right = Shape::for_char('\u{e0b1}').unwrap();
        let left = Shape::for_char('\u{e0b3}').unwrap();
        for (w, h, expected) in [(7, 16, 40), (10, 20, 56), (12, 25, 66)] {
            let mut ink = 0;
            for y in 0..h {
                for x in 0..w {
                    let a = right.coverage(w, h, x, y);
                    assert!((0.0..=1.0).contains(&a));
                    assert!((a - left.coverage(w, h, w - x - 1, y)).abs() < 0.00001);
                    assert!((a - right.coverage(w, h, x, h - 1 - y)).abs() < 0.00001);
                    ink += usize::from(a > 0.);
                }
            }
            assert_eq!(ink, expected);
        }
    }
}
