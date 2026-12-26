//! Support thin horizontal strokes in small, high-contrast Han faces.
use super::{unpack_bitmap, FtGlyph, LcdMode};
use freetype::{face::LoadFlag, render_mode::RenderMode, Face};
use std::rc::Rc;

// A quarter of the way across 田, either axis crosses three straight
// strokes. Measure the unhinted mask once per face and size, independent
// of the phase of the first real glyph. Skip missing or unusual outlines.
pub(super) fn measure(face: &Face<Rc<Vec<u8>>>) -> Option<u8> {
    let index = face.get_char_index('田' as usize).filter(|&id| id != 0)?;
    let flags = LoadFlag::NO_HINTING | LoadFlag::NO_BITMAP | LoadFlag::IGNORE_TRANSFORM;
    face.load_glyph(index, flags).ok()?;
    let glyph = face.glyph();
    glyph.outline()?;
    glyph.render_glyph(RenderMode::Normal).ok()?;
    let (w, h, mask) = unpack_bitmap(&glyph.bitmap(), LcdMode::Grayscale)?;
    if !(8..=24).contains(&w) || !(8..=24).contains(&h) {
        return None;
    }
    let w = w as usize;
    let horizontal = thickness(mask[w / 4..].iter().step_by(w))?;
    let vertical = thickness(mask.chunks_exact(w).nth(h as usize / 4)?.iter())?;
    // Fade out as the hairline approaches 5/8 px or 2/3 the vertical
    // stroke width. Cap the extra coverage at about one tenth of a pixel.
    Some((160u16.saturating_sub(horizontal) / 2)
        .min((2 * vertical).saturating_sub(3 * horizontal) / 4)
        .min(28) as u8)
}

fn thickness<'a>(line: impl Iterator<Item = &'a u8>) -> Option<u16> {
    let mut sum = 0;
    let mut strokes = 0;
    let mut inside = false;
    for &sample in line {
        sum += u16::from(sample);
        if sample >= 24 && !inside {
            strokes += 1;
        }
        inside = sample >= 24;
    }
    (strokes == 3).then_some(sum / 3)
}

pub(super) fn support(glyph: &mut FtGlyph, limit: u8) {
    let w = glyph.width as usize;
    if limit == 0 || w < 3 {
        return;
    }
    // Require a ridge running through this pixel. Leave the open ends,
    // tapered tips, vertical stems and gaps between strokes alone.
    let src = glyph.bitmap.clone();
    for (i, pixel) in glyph.bitmap.iter_mut().enumerate() {
        if i % w == 0 || i % w == w - 1 || *pixel >= 160 {
            continue;
        }
        let above = i.checked_sub(w).map_or(0, |j| src[j]);
        let below = src.get(i + w).copied().unwrap_or(0);
        let ridge = pixel.saturating_sub(above.max(below));
        let sides = src[i - 1].min(src[i + 1]);
        *pixel += limit.min((160 - *pixel) / 2).min(ridge / 3).min(sides / 3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_three_distinct_strokes() {
        assert_eq!(thickness([90, 0, 50, 40, 0, 90].iter()), Some(90));
        assert_eq!(thickness([90, 50, 40, 0, 90].iter()), None);
        assert_eq!(thickness([0, 0, 0].iter()), None);
    }

    #[test]
    fn lift_only_supported_ridges() {
        let mut glyph = FtGlyph {
            bitmap: vec![
                0, 105, 105, 105, 255, 48,
                0,   0,   0,   0, 255, 48,
                0, 125, 125, 125, 255, 48,
            ],
            width: 6, height: 3, bearing_x: 0, bearing_y: 0, advance: 16., curve_tone: false,
        };
        let original = glyph.bitmap.clone();
        support(&mut glyph, 0);
        assert_eq!(glyph.bitmap, original);
        support(&mut glyph, 20);
        assert_eq!(glyph.bitmap, [
            0, 105, 125, 125, 255, 48,
            0,   0,   0,   0, 255, 48,
            0, 125, 142, 142, 255, 48,
        ]);
    }
}
