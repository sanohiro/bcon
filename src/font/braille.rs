//! Braille patterns are an 8-bit mask on a two-column, four-row grid.
use super::freetype::{FtGlyph, LcdMode};

pub(crate) fn is_pattern(ch: char) -> bool {
    ('\u{2800}'..='\u{28ff}').contains(&ch)
}

pub(super) fn rasterize(bits: u8, w: u32, h: u32, ascent: f32, mode: LcdMode) -> FtGlyph {
    // Keep dots in the same places for every font, weight and LCD order.
    // Derive each center from its grid fraction so odd sizes don't drift.
    if bits == 0 || w == 0 || h == 0 {
        return FtGlyph {
            refined_curves: false,
            bitmap: Vec::new(),
            width: 0,
            height: 0,
            bearing_x: 0,
            bearing_y: 0,
            advance: w as f32,
        };
    }
    let channels = if mode == LcdMode::Grayscale { 1 } else { 3 };
    let mut bitmap = vec![0; (w * h * channels) as usize];
    let side = ((w * 3 + 5) / 10).min((h * 3 + 10) / 20).max(1);
    for (row, pair) in [[1, 8], [2, 16], [4, 32], [64, 128]]
        .into_iter()
        .enumerate()
    {
        for (col, mask) in pair.into_iter().enumerate() {
            if bits & mask == 0 {
                continue;
            }
            let x = ((2 * col as u32 + 1) * w + 2 - 2 * side) / 4;
            let y = ((2 * row as u32 + 1) * h + 4 - 4 * side) / 8;
            for dy in y..(y + side).min(h) {
                let start = ((dy * w + x) * channels) as usize;
                bitmap[start..start + (side * channels) as usize].fill(255);
                if side >= 3 && (dy == y || dy + 1 == y + side) {
                    for dx in [0, side - 1] {
                        let edge = start + (dx * channels) as usize;
                        bitmap[edge..edge + channels as usize].fill(178);
                    }
                }
            }
        }
    }
    FtGlyph {
        refined_curves: false,
        width: w,
        height: h,
        bearing_x: 0,
        bearing_y: ascent.round() as i32,
        advance: w as f32,
        bitmap,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_are_unions_of_their_dots() {
        for (w, h) in [(7, 18), (10, 23), (12, 28)] {
            let glyph = |bits| rasterize(bits, w, h, 12., LcdMode::Grayscale);
            assert!(glyph(0).bitmap.is_empty());
            let mut dots = vec![0; (w * h) as usize];
            for bit in 0..8 {
                let dot = glyph(1 << bit);
                assert!(dot.bitmap.contains(&255));
                for (pixel, value) in dots.iter_mut().zip(dot.bitmap) {
                    if value != 0 {
                        assert_eq!(*pixel, 0);
                        *pixel = 1 << bit;
                    }
                }
            }
            for bits in 1..=255 {
                let mask = glyph(bits);
                assert_eq!(mask.advance, w as f32);
                for (&bit, sample) in dots.iter().zip(mask.bitmap) {
                    assert_eq!(bit & bits != 0, sample != 0);
                }
            }
            for mode in [LcdMode::LcdHorizontal, LcdMode::LcdVertical] {
                let mask = rasterize(255, w, h, 12., mode);
                assert_eq!(mask.bitmap.len(), dots.len() * 3);
                assert!(mask
                    .bitmap
                    .chunks_exact(3)
                    .all(|rgb| rgb[0] == rgb[1] && rgb[1] == rgb[2]));
            }
        }
    }
}
