//! Cell-aligned Nerd Font progress bars. The caller checks the resolved glyph name.
use super::freetype::{FtGlyph, LcdMode};

pub(super) fn rasterize(
    ch: char, width: u32, cell_h: u32, em: u32, ascent: f32, mode: LcdMode,
) -> Option<FtGlyph> {
    let height = em.min(cell_h);
    if width.max(height) > super::lcd_atlas::ATLAS_SIDE { return None; }
    let stroke = ((height + 6) / 13).max(1);
    let gap = (height / 8).max(1);
    let inset = stroke + gap;
    if height <= 2 * inset || width <= inset {
        return None;
    }
    let left = matches!(ch, '\u{ee00}' | '\u{ee03}');
    let right = matches!(ch, '\u{ee02}' | '\u{ee05}');
    let full = ch >= '\u{ee03}';
    let channels = if mode == LcdMode::Grayscale { 1 } else { 3 };
    let mut bitmap = vec![0; (width * height * channels) as usize];
    // A filled segment touches the next one exactly at the cell boundary.
    for y in 0..height {
        for x in 0..width {
            let dy = y.min(height - 1 - y);
            let dx = if left { x } else if right { width - 1 - x } else { width };
            if dy < stroke || dx < stroke || (full && dy >= inset && dx >= inset) {
                let start = ((y * width + x) * channels) as usize;
                bitmap[start..start + channels as usize].fill(255);
            }
        }
    }
    Some(FtGlyph {
        curve_tone: false,
        width,
        height,
        bearing_x: 0,
        bearing_y: ascent.round() as i32 - ((cell_h - height) / 2) as i32,
        advance: width as f32,
        bitmap,
    })
}

#[test]
fn bar_ends_and_centers_join_without_overhang() {
    for (w, h, size) in [(7, 16, 12), (10, 23, 16), (12, 28, 20)] {
        for mode in [LcdMode::Grayscale, LcdMode::LcdHorizontal, LcdMode::LcdVertical] {
            let glyph = |ch| rasterize(ch, w, h, size, 12., mode).unwrap();
            let channels = if mode == LcdMode::Grayscale { 1 } else { 3 };
            for chars in [['\u{ee00}', '\u{ee01}', '\u{ee02}'], ['\u{ee03}', '\u{ee04}', '\u{ee05}']] {
                let [left, mid, right] = chars.map(glyph);
                let column = |g: &FtGlyph, x| g.bitmap.chunks_exact(w as usize * channels)
                    .flat_map(|row| &row[x * channels..(x + 1) * channels]).copied().collect::<Vec<_>>();
                let end = w as usize - 1;
                assert_eq!(column(&left, end), column(&mid, 0));
                assert_eq!(column(&mid, 0), column(&mid, end));
                assert_eq!(column(&mid, end), column(&right, 0));
                assert!(column(&left, 0).iter().chain(&column(&right, end)).all(|&p| p == 255));
                assert!(mid.bitmap.contains(&0));
                assert_eq!(column(&mid, 0)[size as usize / 2 * channels], if chars[0] == '\u{ee03}' { 255 } else { 0 });
            }
        }
    }
}
