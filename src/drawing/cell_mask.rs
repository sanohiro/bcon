//! Cell-sized coverage for generated shapes. Coordinates are local to the
//! cell so colors, cursor inversion and position do not affect the key.
use crate::constants::{AA_WIDTH_OUTLINE, ALPHA_THRESHOLD_OUTLINE, OUTLINE_STROKE_HALF};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Shape {
    Powerline { right: bool },
}

impl Shape {
    pub fn for_char(ch: char) -> Option<Self> {
        match ch {
            '\u{e0b1}' | '\u{e0b3}' => Some(Self::Powerline {
                right: ch == '\u{e0b1}',
            }),
            _ => None,
        }
    }

    /// Sample at pixel centers, with the same line width on both sides.
    pub fn coverage(self, w: u32, h: u32, x: u32, y: u32) -> f32 {
        match self {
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

#[cfg(test)]
mod tests {
    use super::*;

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
