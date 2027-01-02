//! Ink of single cells, for the text of a pane and the character under the
//! cursor: lines, blocks, icons and the style of their glyphs.

use crate::constants::{self, ALPHA_THRESHOLD, LINE_THICKNESS_SCALE};
use crate::font::lcd_atlas::FontStyle;
use crate::terminal::grid::{Cell, CellAttrs, Grid};
use crate::{drawing, font, gpu, rgb_f32};

/// sRGB to linear conversion (same calculation as shader)
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear value of a color channel. Terminal colors are 8-bit levels, so
/// only blended colors need the power function.
pub fn srgb_level(c: f32) -> f32 {
    static LEVELS: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    let level = (c * 255.0).round() as u8;
    if f32::from(level) / 255.0 != c { return srgb_to_linear(c); }
    LEVELS.get_or_init(|| std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)))[usize::from(level)]
}

/// Linear to sRGB conversion (same calculation as shader)
pub fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Check if character is a Powerline, block, or rounded corner transition glyph
/// These glyphs create visual transitions between background colors
#[inline]
pub fn is_transition_char(ch: char) -> bool {
    constants::is_transition_char(ch as u32)
}

// Pass 1 must paint the background when Pass 2 skips the foreground.
pub fn ink_visible(attrs: CellAttrs, blink_visible: bool) -> bool {
    !attrs.contains(CellAttrs::HIDDEN) && (blink_visible || !attrs.contains(CellAttrs::BLINK))
}

pub fn cell_font_style(attrs: CellAttrs) -> FontStyle {
    match (attrs.contains(CellAttrs::BOLD), attrs.contains(CellAttrs::ITALIC)) {
        (true, true) => FontStyle::BoldItalic,
        (true, false) => FontStyle::Bold,
        (false, true) => FontStyle::Italic,
        (false, false) => FontStyle::Regular,
    }
}

/// Undercurl geometry relative to the cell top. The quad ends at the cell
/// bottom, so no ink leaves the row and partial repaints erase the wave.
pub struct CurlyWave { pub top: f32, pub center: f32, pub amplitude: f32, pub wavelength: f32, pub thickness: f32 }

impl CurlyWave {
    pub fn new(cell_w: f32, cell_h: f32, ascent: f32) -> Self {
        let desc = (cell_h - ascent).max(2.0);
        let amplitude = (desc * 0.3).clamp(1.0, 3.0);
        let thickness = (desc * 0.12).clamp(1.0, 1.5);
        let half = amplitude + thickness * 0.5 + 0.5;
        Self { top: cell_h - 2.0 * half, center: cell_h - half, amplitude, thickness,
               wavelength: (cell_w * 1.3).max(6.0) }
    }
}

/// Thickness of underlines and strikethrough. One pixel at common sizes,
/// growing with large and high density text.
pub fn decoration_height(cell_h: f32) -> f32 {
    (cell_h * 0.05).round().max(1.0)
}

/// Parts of a line outside the marked glyph columns and a margin around them.
/// Leave out pieces up to `sliver` wide, such as the inside of a descender.
pub fn clear_spans(ink: &[bool], margin: usize, sliver: usize) -> impl Iterator<Item = (f32, f32)> + '_ {
    let mut next = 0;
    std::iter::from_fn(move || loop {
        let start = next;
        if start >= ink.len() { return None; }
        let hit = ink[start..].iter().position(|&i| i).map(|i| start + i);
        let end = hit.map_or(ink.len(), |hit| hit.saturating_sub(margin).max(start));
        next = hit.map_or(ink.len(), |hit| {
            hit + ink[hit..].iter().take_while(|&&i| i).count() + margin
        });
        if end - start > sliver || (start == 0 && end == ink.len()) {
            return Some((start as f32, end as f32));
        }
    })
}

/// A short run can consist of nothing but descenders. Its line may carry a
/// diagnostic, so draw it across them instead of dropping it.
pub fn keep_line(ink: &mut [bool], margin: usize, sliver: usize) {
    if clear_spans(ink, margin, sliver).next().is_none() {
        ink.fill(false);
    }
}

#[test]
fn underlines_leave_room_around_descenders() {
    let spans = |ink: &str, margin| {
        clear_spans(&ink.bytes().map(|b| b == b'#').collect::<Vec<_>>(), margin, 2 * margin).collect::<Vec<_>>()
    };
    assert_eq!(spans("..", 1), [(0., 2.)]);
    assert_eq!(spans("....#.....", 1), [(0., 3.), (6., 10.)]);
    assert_eq!(spans(".....#..#.....", 1), [(0., 4.), (10., 14.)]);
    assert_eq!(spans("#........#", 2), []);
    assert_eq!(spans("#.........#", 2), [(3., 8.)]);
    assert_eq!(spans("###", 1), []);
    let mut ink = [false, true, true, true, false];
    keep_line(&mut ink, 1, 2);
    assert_eq!(ink, [false; 5]);
    let mut ink = [true, false, false, false, false, false];
    keep_line(&mut ink, 1, 2);
    assert!(ink[0]);
}

#[test]
fn decorations_scale_with_large_cells() {
    assert_eq!([16., 20., 28., 38., 60.].map(decoration_height), [1., 1., 1., 2., 3.]);
}

/// One color over another, in sRGB as the GPU blends
pub fn blend(over: [f32; 3], alpha: f32, under: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| over[i] * alpha + under[i] * (1.0 - alpha))
}

/// Color and opacity of the selection
pub fn selection_tint(grid: &Grid) -> ([f32; 3], f32) {
    grid.colors.selection_bg.map_or((rgb_f32(grid.default_colors.selection_bg), 0.35), |color| (rgb_f32(color), 1.0))
}

/// Color of a search match: orange for the current one, yellow for others
pub fn match_tint(current: bool) -> [f32; 4] {
    if current { [1.0, 0.6, 0.0, 0.5] } else { [1.0, 1.0, 0.0, 0.3] }
}

/// Faint text (SGR 2) moves a third of the way to its background, so it stays
/// weaker than normal text on light themes too. Halfway was hard to read on black.
pub fn faint(fg: [f32; 4], bg: [f32; 4]) -> [f32; 4] {
    let mix = |i: usize| (2. * fg[i] + bg[i]) / 3.;
    [mix(0), mix(1), mix(2), fg[3]]
}

#[test]
fn faint_text_loses_contrast_on_dark_and_light_backgrounds() {
    let (black, white) = ([0., 0., 0., 1.], [1.; 4]);
    assert_eq!(faint(white, black), [2. / 3., 2. / 3., 2. / 3., 1.]);
    assert_eq!(faint(black, white), [1. / 3., 1. / 3., 1. / 3., 1.]);
}

pub struct BlockText {
    pub row: usize,
    pub cursor: usize,
    pub x: f32,
    pub y: f32,
    pub baseline: f32,
    pub width: f32,
    pub fg: [f32; 4],
    pub bg: [f32; 3],
    pub blink_visible: bool,
}

pub fn draw_block_text(
    renderer: &mut gpu::LcdTextRendererInstanced,
    atlas: &mut font::LcdGlyphAtlas,
    grid: &Grid,
    shaped: Option<&[Option<font::shaper::ShapedGlyph>]>,
    font_data: Option<&font::fontconfig::FontData>,
    block: BlockText,
) {
    let BlockText { row, cursor, x, y, baseline, width, fg, bg, blink_visible } = block;
    // Shaping stops at spaces. Include immediate neighbors for italic
    // overhangs even when the cursor itself is on a space.
    let mut first = cursor.saturating_sub(1);
    let mut end = (cursor + 2).min(grid.cols());
    while shaped.is_some() && first > 0 && grid.cell(row, first).ch() != ' ' {
        first -= 1;
    }
    while shaped.is_some() && end < grid.cols() && grid.cell(row, end - 1).ch() != ' ' {
        end += 1;
    }
    let mut skip = first;
    for col in first..end {
        let cell = grid.cell(row, col);
        if col < skip || cell.width == 0 || cell.grapheme == " "
            || !ink_visible(cell.attrs, blink_visible)
            || (col != cursor && cell.attrs.contains(CellAttrs::IS_EMOJI))
        {
            continue;
        }
        let origin = x + (col as f32 - cursor as f32) * atlas.cell_width;
        let start = renderer.instance_count();
        let cell_w = atlas.cell_width;
        let fit = |renderer: &mut gpu::LcdTextRendererInstanced| {
            if cell.attrs.contains(CellAttrs::SIZED_TEXT) {
                renderer.fit_text_width(start, origin, cell_w * cell.width as f32);
            }
        };
        // The text pass draws these without a font glyph.
        if let Some(shape) = drawing::cell_mask::Shape::for_char(cell.ch()) {
            if col == cursor {
                renderer.push_cell_mask(shape, [x, y, width, atlas.cell_height], fg, bg, atlas);
            }
            continue;
        }
        if constants::is_block_element(cell.ch() as u32) {
            if col == cursor {
                draw_block_element(cell.ch() as u32, [x, y, width, atlas.cell_height], fg, bg, atlas, renderer);
            }
            continue;
        }
        if col == cursor && ('─'..='╿').contains(&cell.ch())
            && draw_box_drawing(cell.ch(), x, y, width, atlas.cell_height, fg, bg, atlas, renderer)
        {
            continue;
        }
        if let Some(bar) = progress_bar(cell, atlas) {
            if col == cursor {
                renderer.push_glyph_with_info(&bar, origin, baseline, fg, bg, 1.0);
            }
            continue;
        }
        let style = rendered_style(cell, atlas);
        if is_narrow_icon(cell, style) {
            let spare = col + 1 < grid.cols() && icon_has_space(cell, grid.cell(row, col + 1))
                && !(col > 0 && is_narrow_icon(grid.cell(row, col - 1), style));
            if let Some(icon) = if spare { atlas.wide_icon(cell.ch()) } else { atlas.fitted_icon(cell.ch()) } {
                renderer.push_glyph_with_info(&icon, origin, baseline, fg, bg, 1.0);
                continue;
            }
        }
        if col.abs_diff(cursor) <= 1 && cell.grapheme.len() > cell.ch().len_utf8() {
            // A later pane may have evicted the layout. Resolve neighboring
            // marks too, so their ink cannot move into the cursor column.
            if let Some(glyphs) = font_data.and_then(|data| atlas.resolve_cluster(&cell.grapheme, style, data)) {
                for glyph in glyphs {
                    renderer.push_glyph_with_info(glyph, origin, baseline, fg, bg, 1.0);
                }
                fit(renderer);
                continue;
            }
        }
        if let Some(sg) = shaped.and_then(|map| *map.get(col)?).filter(|g| g.glyph_id != 0) {
            let key = sg.key(style);
            if let Some(info) = atlas.get_glyph_by_id(&key) {
                let info = sg.placed(*info);
                let left = (origin + info.bearing_x).round();
                if left < x + width && left + info.width as f32 > x {
                    renderer.push_glyph_with_info(&info, origin, baseline, fg, bg, 1.0);
                }
                skip = col + sg.cell_span as usize;
                continue;
            }
        }
        if col.abs_diff(cursor) <= 1 {
            // Block elements and Powerline symbols have no cached glyph yet.
            for ch in cell.grapheme.chars().filter(|&ch| !font::lcd_atlas::is_selector(ch)) {
                atlas.ensure_glyph_styled(ch, style, origin.fract());
            }
            renderer.push_text_with_bg_lcd_styled(
                &cell.grapheme, origin, baseline, fg, bg, 1.0, style, atlas,
            );
            fit(renderer);
        }
    }
}

/// Shades mix the encoded colors, so the three steps look evenly spaced on
/// dark and light backgrounds. Linear light made ░ too bright on black.
pub fn draw_block_element(
    cp: u32, [x, y, w, h]: [f32; 4], fg: [f32; 4], bg: [f32; 3],
    atlas: &font::LcdGlyphAtlas, renderer: &mut gpu::LcdTextRendererInstanced,
) {
    drawing::blocks::rects(cp, w, h, |dx, dy, w, h, shade| {
        if shade == 1. {
            renderer.push_rect(x + dx, y + dy, w, h, fg, atlas);
        } else {
            let [r, g, b] = std::array::from_fn(|i| bg[i] + (fg[i] - bg[i]) * shade);
            renderer.push_rect_with_bg(x + dx, y + dy, w, h, [r, g, b, fg[3]], bg, atlas);
        }
    });
}

pub fn progress_bar(cell: &Cell, atlas: &mut font::LcdGlyphAtlas) -> Option<font::lcd_atlas::GlyphInfo> {
    if !('\u{ee00}'..='\u{ee05}').contains(&cell.ch())
        || cell.width != 1 || cell.grapheme.len() != cell.ch().len_utf8()
    {
        return None;
    }
    atlas.progress_bar(cell.ch())
}

// Use the upright icon in both text passes. Bold and italic outlines can
// extend into an occupied neighbor even in a Mono Nerd Font.
pub fn rendered_style(cell: &Cell, atlas: &mut font::LcdGlyphAtlas) -> FontStyle {
    let style = cell_font_style(cell.attrs);
    if style != FontStyle::Regular && font::freetype::is_icon_pua(cell.ch())
        && is_narrow_icon(cell, FontStyle::Regular)
    {
        atlas.ensure_glyph(cell.ch());
        if atlas.get_glyph(cell.ch()).is_some_and(|g| g.nerd == font::freetype::NerdSymbol::Icon) {
            return FontStyle::Regular;
        }
    }
    style
}

pub fn is_narrow_icon(cell: &Cell, style: FontStyle) -> bool {
    // Japanese fonts draw one-cell symbols such as ① and ※ two cells wide.
    let symbol = match cell.ch() as u32 {
        0x2500..=0x259f | 0x2800..=0x28ff => false,
        0x2000..=0x2bff => true,
        _ if font::freetype::is_icon_pua(cell.ch()) => style == FontStyle::Regular,
        _ => false,
    };
    symbol && cell.width == 1 && cell.grapheme.len() == cell.ch().len_utf8()
        && !is_transition_char(cell.ch())
}

/// Text-default pictographs outside the BMP are one cell wide and rarely in
/// text fonts, so they also try the emoji font, fitted into their cell.
pub fn uses_emoji_font(cell: &Cell) -> bool {
    cell.attrs.contains(CellAttrs::IS_EMOJI)
        || (cell.ch() as u32 >= 0x1F000 && font::emoji::is_emoji(cell.ch()))
}

// Private-use icons can have a one-cell advance and a two-cell outline.
// Only borrow space from a plain blank with the same background.
pub fn icon_has_space(cell: &Cell, next: &Cell) -> bool {
    next.width == 1 && next.grapheme == " " && next.bg == cell.bg
        && !cell.attrs.contains(CellAttrs::INVERSE)
        && next.attrs.is_empty()
}

#[test]
fn icon_space_requires_an_undecorated_matching_blank() {
    let icon = Cell::empty();
    let mut next = Cell::empty();
    assert!(icon_has_space(&icon, &next));
    next.grapheme = "x".into();
    assert!(!icon_has_space(&icon, &next));
    next.grapheme = " ".into();
    next.attrs = CellAttrs::INVERSE;
    assert!(!icon_has_space(&icon, &next));
    next.attrs = CellAttrs::empty();
    next.width = 0;
    assert!(!icon_has_space(&icon, &next));
}

/// Draw box-drawing characters programmatically for pixel-perfect alignment.
/// Uses procedural rendering to ensure exact pixel alignment regardless of font.
pub fn draw_box_drawing(
    ch: char,
    x: f32,
    y: f32,
    cell_w: f32,
    cell_h: f32,
    fg: [f32; 4],
    bg: [f32; 3],
    atlas: &font::LcdGlyphAtlas,
    tr: &mut gpu::LcdTextRendererInstanced,
) -> bool {
    // Line thickness: proportional to cell height, clamped for visibility
    let t = (cell_h * LINE_THICKNESS_SCALE).clamp(1.0, 2.0).round();
    // Line centers - where the middle of the line stroke sits
    let line_cx = (x + (cell_w - t) * 0.5).round() + t * 0.5;
    let line_cy = (y + (cell_h - t) * 0.5).round() + t * 0.5;
    if matches!(ch, '╭' | '╮' | '╰' | '╯') {
        let sx = if matches!(ch, '╭' | '╰') { 1.0 } else { -1.0 };
        let sy = if matches!(ch, '╭' | '╮') { 1.0 } else { -1.0 };
        // Leave room for a straight join at the cell edge, even on odd grids.
        let radius = ((cell_w.min(cell_h) - 2.0) * 0.5).max(0.5);
        for row in 0..cell_h as i32 {
            let v = sy * (y + row as f32 + 0.5 - line_cy);
            if v < -t {
                continue;
            }
            draw_coverage_row(x, y + row as f32, cell_w as i32, fg, bg, atlas, tr, |col| {
                let u = sx * (x + col as f32 + 0.5 - line_cx);
                corner_coverage(u, v, radius, t)
            });
        }
        return true;
    }

    drawing::box_lines::draw(ch, cell_w, cell_h, atlas.cell_width, t, |dx, dy, w, h| {
        tr.push_rect(x + dx, y + dy, w, h, fg, atlas);
    })
}

fn draw_coverage_row(
    x: f32, y: f32, width: i32, fg: [f32; 4], bg: [f32; 3],
    atlas: &font::LcdGlyphAtlas, tr: &mut gpu::LcdTextRendererInstanced,
    coverage: impl Fn(i32) -> f32,
) {
    let mut start = 0;
    let mut alpha = coverage(0);
    for end in 1..=width {
        let next = if end < width { coverage(end) } else { 0.0 };
        if next != alpha {
            if alpha > ALPHA_THRESHOLD {
                let color = [fg[0], fg[1], fg[2], fg[3] * alpha];
                tr.push_rect_with_bg(x + start as f32, y, (end - start) as f32, 1.0, color, bg, atlas);
            }
            start = end;
            alpha = next;
        }
    }
}

// Measure distance to a quarter circle and its two tangent rays.
// Local axes point along the two arms of the corner.
pub fn corner_coverage(u: f32, v: f32, radius: f32, thickness: f32) -> f32 {
    let dx = (radius - u).max(0.0);
    let dy = (radius - v).max(0.0);
    let distance = ((dx * dx + dy * dy).sqrt() - radius).abs();
    (0.5 * thickness + 0.5 - distance).clamp(0.0, 1.0)
}

#[test]
fn rounded_corner_has_straight_joins_and_an_open_elbow() {
    for width in 7..=14 {
        for t in [1.0_f32, 2.0] {
            let w = width as f32;
            let center = ((w - t) * 0.5).round() + t * 0.5;
            let radius = (w - 2.0) * 0.5;
            // The geometric center can be partially covered on small cells.
            assert!(corner_coverage(0.0, 0.0, radius, t) < 0.5);
            assert_eq!(corner_coverage(-0.5, -0.5, radius, t), 0.0);
            for edge in [center - 0.5, w - center - 0.5] {
                for pixel in 0..width {
                    let d = pixel as f32 + 0.5 - center;
                    let expected = if d.abs() < t * 0.5 { 1.0 } else { 0.0 };
                    assert_eq!(corner_coverage(edge, d, radius, t), expected);
                    assert_eq!(corner_coverage(d, edge, radius, t), expected);
                }
            }
        }
    }
}
