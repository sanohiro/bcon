//! FreeType glyph atlas for grayscale and LCD subpixel rendering.

use anyhow::{anyhow, Result};
use glow::HasContext;
use log::{debug, info, warn};
use smol_str::SmolStr;
type HashMap<K, V> = std::collections::HashMap<K, V, foldhash::fast::RandomState>;

use super::glyph_table::GlyphTable;
use super::freetype::{FtFont, FtGlyph, HintingMode, LcdFilterMode, LcdMode, NerdSymbol, SubpixelPhase};
use crate::drawing::cell_mask::Shape;

pub fn is_selector(ch: char) -> bool {
    matches!(ch as u32, 0xfe00..=0xfe0f | 0xe0100..=0xe01ef)
}

/// Glyph ID based lookup key
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphKey {
    pub font_idx: u8,
    pub glyph_id: u16,
    /// Part of a stroke that continues in the next or previous cell
    pub joined: bool,
}

impl From<GlyphKey> for u32 {
    fn from(key: GlyphKey) -> Self {
        Self::from(key.font_idx) << 17 | Self::from(key.joined) << 16 | Self::from(key.glyph_id)
    }
}

/// Glyph key with subpixel phase
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PhasedGlyphKey {
    ch: char,
    phase: u8, // 0, 1, 2
}

pub const ATLAS_SIDE: u32 = 2048;
// NEAREST samples the glyph itself. Leave one clear texel on each side.
const GLYPH_GAP: u32 = 2;
const _: () = assert!(ATLAS_SIDE * 2 <= u16::MAX as u32);

/// Glyph information
#[derive(Debug, Clone, Copy, Default)]
pub struct GlyphInfo {
    pub(crate) nerd: NerdSymbol,
    pub(crate) curve_tone: bool,
    /// Origin and extent in half texels, independent of GPU texture growth.
    pub atlas: [u16; 4],
    pub width: u32,
    pub height: u32,
    pub bearing_x: f32,
    pub bearing_y: f32,
    pub advance: f32,
}

impl GlyphInfo {
    // Confine subpixel filter padding and rounding to the occupied cell.
    // The atlas coordinates count half texels; the bitmap stays unchanged.
    fn in_cell(mut self, width: u32) -> Self {
        let excess = self.width.saturating_sub(width);
        let left = (-self.bearing_x).clamp(0., excess as f32) as u16;
        self.atlas[0] += 2 * left;
        self.atlas[2] -= 2 * excess as u16;
        self.width -= excess;
        self.bearing_x = self.bearing_x.clamp(0., (width - self.width) as f32);
        self
    }
}

#[test]
fn icon_padding_is_clipped_on_the_overhanging_side() {
    for (bearing_x, width, offset) in [(-1., 11, 2), (0., 11, 0), (-1., 12, 2)] {
        let glyph = GlyphInfo { bearing_x, width, atlas: [8, 6, 2 * width as u16, 24], ..Default::default() };
        let fitted = glyph.in_cell(10);
        assert_eq!(fitted.atlas, [8 + offset, 6, 20, 24]);
        assert_eq!((fitted.bearing_x, fitted.width), (0., 10));
    }
}

/// Font style variant
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontStyle {
    Regular,
    Bold,
    Italic,
    BoldItalic,
}

const TOFU: char = '\u{25A1}'; // WHITE SQUARE

// Missing scalars share one atlas slot, so atlas fullness doesn't limit
// their count. Allocate one bitmap per group of 64 scalars and style.
#[derive(Default)]
struct TofuAliases(HashMap<(FontStyle, u32), u64>);

impl TofuAliases {
    fn insert(&mut self, ch: char, style: FontStyle) {
        *self.0.entry((style, ch as u32 / 64)).or_default() |= 1 << (ch as u32 % 64);
    }

    fn contains(&self, ch: char, style: FontStyle) -> bool {
        self.0.get(&(style, ch as u32 / 64))
            .is_some_and(|bits| bits & (1 << (ch as u32 % 64)) != 0)
    }
}

impl GlyphKey {
    pub(crate) fn shaped(style: FontStyle, glyph_id: u16) -> Self {
        // 0 is the regular face, 1 the CJK fallback. Styled glyph IDs are
        // local to the selected sibling and must never alias those faces.
        let font_idx = match style {
            FontStyle::Regular => 0,
            FontStyle::Bold => 2,
            FontStyle::Italic => 3,
            FontStyle::BoldItalic => 4,
        };
        Self { font_idx, glyph_id, joined: false }
    }
}

// Each set of sibling faces owns its own glyph ID namespace. Use a
// generation rather than just the size, since two resizes can occur
// between frames, or a new atlas can have the same metrics.
fn next_style_generation() -> usize {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

// A font can have an anchor for the lowercase letter but no anchor for
// the capital. Keep deliberate negative bearings and valid GPOS offsets
// intact, but don't let the accent move to a different letter or row.
fn place_accent(
    letter: &mut GlyphInfo, mark: &mut GlyphInfo, ch: char,
    (cell, ascent, height): (f32, f32, f32), mode: LcdMode,
) {
    let center = mark.bearing_x + mark.width as f32 * 0.5;
    if mark.width == 0 || mark.width as f32 > cell || mark.height as f32 > height {
        return;
    }
    let misplaced = !(0.0..cell).contains(&center);
    let h = mark.height as f32;
    match unicode_normalization::char::canonical_combining_class(ch) {
        230 => {
            if misplaced { mark.bearing_y = letter.bearing_y + h + 1.; }
            if mark.bearing_y > ascent {
                mark.bearing_y = ascent;
                // On a capital with a second accent, lowering the whole
                // stack can put the letter on the descender line. Limit
                // the movement to one pixel at 16 px, then fit just the
                // accent in the headroom, keeping at least two rows.
                if letter.bearing_y + h > ascent {
                    let spare = height - ascent + letter.bearing_y - letter.height as f32;
                    let limit = (height / 20.).round().max(1.);
                    letter.bearing_y -= spare.clamp(0., limit).min(letter.bearing_y + h - ascent);
                    // Keep filtered LCD samples on their original rows.
                    if mode == LcdMode::Grayscale {
                        mark.height = mark.height.min((ascent - letter.bearing_y).max(2.) as u32);
                    }
                }
            }
        }
        220 => {
            if misplaced { mark.bearing_y = letter.bearing_y - letter.height as f32 - 1.; }
            mark.bearing_y = mark.bearing_y.max(ascent - height + h);
        }
        _ => return,
    }
    if misplaced {
        mark.bearing_x = ((cell - mark.width as f32) * 0.5).round();
    }
}

struct StyledFace {
    font: FtFont,
    data: Option<super::fontconfig::FontData>,
    // Printable ASCII is LTR, with either Latin or unset script.
    plans: [std::cell::OnceCell<rustybuzz::ShapePlan>; 2],
}

// A precomposed letter can have accents above the face's ascender. Fit
// only the detached top component, keeping the body and baseline intact.
// Average coverage vertically over each destination row in source units.
fn fit_high_mark(glyph: &FtGlyph, excess: usize) -> Option<Vec<u8>> {
    let w = glyph.width as usize;
    let h = glyph.height as usize;
    let top = glyph.bitmap.chunks_exact(w).take(h / 2).position(|row| row.iter().all(|&p| p == 0))?;
    let rows = top.checked_sub(excess)?;
    if rows < 2 || rows * 2 < top { return None; }
    let mut result = Vec::with_capacity((h - excess) * w);
    for y in 0..rows {
        let start = y * top;
        let end = start + top;
        for x in 0..w {
            let mut sum = 0;
            for src in start / rows..end.div_ceil(rows) {
                let overlap = end.min((src + 1) * rows) - start.max(src * rows);
                sum += usize::from(glyph.bitmap[src * w + x]) * overlap;
            }
            result.push(((sum + top / 2) / top) as u8);
        }
    }
    result.extend_from_slice(&glyph.bitmap[top * w..]);
    Some(result)
}

fn is_wide_cjk(ch: char) -> bool {
    matches!(ch as u32, 0x3000..=0x30ff | 0x31f0..=0x31ff | 0x3400..=0x4dbf
            | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0xff01..=0xff60 | 0x20000..=0x323af)
        && unicode_width::UnicodeWidthChar::width(ch) == Some(2)
}

/// Characters that tend to appear many at a time.
fn is_batched(ch: char) -> bool {
    matches!(ch, 'ぁ'..='ヺ' | '\u{3400}'..='\u{4dbf}' | '一'..='鿿' | '가'..='힣')
}

// Center the CJK fallback by its metrics, never by the ink bounds.
// Keep a common origin for punctuation, kana and synthetic bold variants.
fn place_cjk(mut glyph: FtGlyph, ch: char, cell: f32, em: u32) -> FtGlyph {
    glyph.bearing_x += cjk_offset(ch, glyph.advance, cell, em);
    glyph
}

fn cjk_offset(ch: char, advance: f32, cell: f32, em: u32) -> i32 {
    let extra = 2.0 * cell - em as f32;
    let room = 2.0 * cell - advance;
    if extra <= 0.0 || room <= 0.0 || advance <= 0.0 {
        return 0;
    }
    // Hangul syllables and wide jamo can share a sub-em advance even
    // in a CJK face. Leave tight grids alone to allow for overhangs.
    if matches!(ch as u32, 0x1100..=0x115f | 0x3131..=0x318e | 0xa960..=0xa97c | 0xac00..=0xd7a3)
        && unicode_width::UnicodeWidthChar::width(ch) == Some(2)
    {
        return (room * 0.5).round() as i32;
    }
    if advance >= em as f32 && is_wide_cjk(ch) {
        // Emboldening can increase the advance. Stay within the available space.
        return (extra * 0.5).round().min(room) as i32;
    }
    0
}

// Reduce partial coverage a by half of a * (1 - a), rounded to 8 bits.
fn cjk_bold_coverage(sample: u8) -> u8 {
    let a = u16::from(sample);
    sample - ((a * (255 - a) + 255) / 510) as u8
}

fn adjust_cjk_bold(bitmap: &mut [u8], width: usize, mode: LcdMode, preserve_strokes: bool) {
    // LCD samples are separate color channels, not adjacent grayscale pixels.
    if mode != LcdMode::Grayscale || width == 0 {
        for sample in bitmap {
            *sample = cjk_bold_coverage(*sample);
        }
        return;
    }

    // Read the original coverage so that the result is independent of scan order.
    let src = bitmap.to_vec();
    for (i, sample) in bitmap.iter_mut().enumerate() {
        let x = i % width;
        let horizontal = if x > 0 && x + 1 < width {
            src[i - 1].min(src[i + 1])
        } else {
            0
        };
        let vertical = if i >= width && i + width < src.len() {
            src[i - width].min(src[i + width])
        } else {
            0
        };
        // Only open gaps with higher coverage on both sides of one axis.
        let flank = horizontal.max(vertical);
        if flank > *sample {
            let a = f32::from(*sample) / 255.0;
            let gap = f32::from(flank) / 255.0 - a;
            *sample = ((a - (0.5 + 1.6 * gap) * a * (1.0 - a)) * 255.0).round() as u8;
        } else if !preserve_strokes {
            *sample = cjk_bold_coverage(*sample);
        }
    }
}

// Slanting a small bold outline can leave a gray bridge between strokes.
// Only deepen valleys surrounded on at least three sides. This excludes
// ridges along either axis, including one-pixel horizontal hairlines.
fn open_italic_counters(mask: &mut [u8], width: usize) {
    if width < 3 || mask.len() / width < 3 {
        return;
    }
    let mut opened = mask.to_vec();
    let mut count = 0;
    for i in width..mask.len() - width {
        if i % width == 0 || i % width == width - 1 {
            continue;
        }
        let (l, r) = (mask[i - 1], mask[i + 1]);
        let (u, d) = (mask[i - width], mask[i + width]);
        // Second-lowest neighbor. Keep at least 48/255 of a partial
        // stroke and leave fainter samples unchanged.
        let rim = l.min(r).max(u.min(d)).min(l.max(r)).min(u.max(d));
        let dip = rim.saturating_sub(mask[i]).min(mask[i].saturating_sub(48));
        if dip > 0 {
            opened[i] -= dip - dip / 5;
            count += 1;
        }
    }
    // Leave sparse glyphs with only isolated corners alone.
    if count >= 5 {
        mask.copy_from_slice(&opened);
    }
}

// A named ExtraBold or Black instance can itself be the regular face.
// Open its Han counters once, just as wide_bold does for a real sibling.
// Keep the two paths separate so their adjustments never stack.
pub(super) fn base_glyph(
    font: &mut FtFont, ch: char, phase: SubpixelPhase, cell: Option<(f32, f32, f32)>,
) -> Option<FtGlyph> {
    let mut glyph = if phase == SubpixelPhase::Phase0 {
        font.rasterize_in_cell(ch, cell, phase)?
    } else {
        font.rasterize_phased_in_cell(ch, phase, cell)?
    };
    if cell.is_some() && ('一'..='鿿').contains(&ch) && font.heavy_grayscale()
        && glyph.advance == font.size() as f32
    {
        adjust_cjk_bold(&mut glyph.bitmap, glyph.width as usize, LcdMode::Grayscale, true);
    }
    Some(glyph)
}

// Lift partial coverage by up to 32/255 without extending the mask.
fn emphasize(bitmap: &mut [u8]) {
    for sample in bitmap {
        *sample = 255 - cjk_bold_coverage(255 - *sample);
    }
}

// Expanding the outline again closes the last gaps at these weights.
// Match the emphasis of kana and Han in mixed Japanese text.
fn synthetic_bold(
    font: &mut FtFont, ch: char, phase: SubpixelPhase, cell: Option<(f32, f32, f32)>, italic: bool,
) -> Option<FtGlyph> {
    if cell.is_some() && matches!(ch, 'ぁ'..='ゖ' | 'ァ'..='ヺ' | 'ー' | '一'..='鿿')
        && font.heavy_grayscale()
    {
        let mut glyph = if italic {
            font.rasterize_italic_with_phase(ch, phase)?
        } else {
            base_glyph(font, ch, phase, cell)?
        };
        if glyph.advance == font.size() as f32 {
            emphasize(&mut glyph.bitmap);
            return Some(glyph);
        }
    }
    if italic {
        font.rasterize_bold_italic_with_phase(ch, phase)
    } else {
        font.rasterize_bold_with_phase(ch, phase)
    }
}

/// Straight box drawing arms that come from the font. Dashes, light arcs
/// and diagonals do not have a uniform profile at the cell edge.
pub(crate) fn is_box_glyph(ch: char) -> bool {
    matches!(ch as u32, 0x2500..=0x2503 | 0x250c..=0x254b | 0x2550..=0x256c | 0x2574..=0x257f)
}

// The cell is a pixel taller than the font's line, which leaves a gap
// between rows. Repeat the solid part of each arm that reaches an edge.
fn fill_box_cell(glyph: FtGlyph, w: i32, h: i32, ascent: f32) -> FtGlyph {
    let (gw, gh) = (glyph.width as i32, glyph.height as i32);
    let (left, top) = (glyph.bearing_x, ascent.round() as i32 - glyph.bearing_y);
    if gw < 1 || gh < 1 { return glyph; }
    let channels = glyph.bitmap.len() / (gw * gh) as usize;
    let at = |x: i32, y: i32| ((0..gw).contains(&x) && (0..gh).contains(&y))
        .then(|| &glyph.bitmap[(y * gw + x) as usize * channels..][..channels]);
    // Source position for an edge pixel and the direction to the center.
    let arm = |i: i32, len: i32, near: bool, far: bool| {
        if near && len > 4 && i < 2 { (2, 1) }
        else if far && len > 4 && i > len - 3 { (len - 3, -1) }
        else { (i, 0) }
    };
    let same = |a: Option<&[u8]>, b: Option<&[u8]>| a.zip(b)
        .is_some_and(|(a, b)| a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) < 16));
    let mut bitmap = vec![0; (w * h) as usize * channels];
    for (i, px) in bitmap.chunks_exact_mut(channels).enumerate() {
        let (x, y) = (i as i32 % w - left, i as i32 / w - top);
        let (mut sx, dx) = arm(x, gw, left <= 0, left + gw >= w);
        let (mut sy, dy) = arm(y, gh, top <= 1, top + gh >= h - 1);
        // Only an arm is uniform along its direction. Leave a stroke that
        // runs parallel to a nearby edge where the font put it.
        if dx != 0 && !same(at(sx, sy), at(sx + dx, sy)) { sx = x; }
        if dy != 0 && !same(at(sx, sy), at(sx, sy + dy)) { sy = y; }
        if let Some(source) = at(sx, sy) { px.copy_from_slice(source); }
    }
    FtGlyph { curve_tone: false, bitmap, width: w as u32, height: h as u32, bearing_x: 0,
        bearing_y: ascent.round() as i32, advance: glyph.advance }
}

#[test]
fn box_fill_extends_arms_without_smearing_parallel_strokes() {
    // An antialiased vertical stroke in columns 0..3 of an 8x10 bitmap.
    let row = [90, 255, 40, 0, 0, 0, 0, 0];
    let glyph = |bitmap| FtGlyph { curve_tone: false, bitmap, width: 8, height: 10, bearing_x: 0, bearing_y: 9, advance: 8. };
    let filled = fill_box_cell(glyph(row.repeat(10)), 8, 12, 10.);
    assert_eq!(filled.bitmap, row.repeat(12));
    // A horizontal arm with a faded end reaches the edge at full strength.
    let mut arm = vec![0; 80];
    arm[40..48].copy_from_slice(&[60, 255, 255, 255, 255, 255, 255, 60]);
    let filled = fill_box_cell(glyph(arm), 8, 12, 10.);
    assert_eq!(filled.bitmap[48..56], [255; 8]);
}

// Cache the sibling with the regular face, so both leave the cache
// together. Only a fallback used for bold CJK allocates a second font.
type BoldFace = std::cell::OnceCell<Option<Box<FtFont>>>;

struct Fallback {
    key: FallbackKey,
    font: FtFont,
    bold: BoldFace,
}

/// File and face index, shared with the characters drawn from the font
pub(crate) type FallbackKey = std::rc::Rc<super::fontconfig::FontMatch>;

/// LCD subpixel rendering glyph atlas
pub struct LcdGlyphAtlas {
    full: bool,
    texture: glow::Texture,
    /// Glyphs without subpixel phase (backward compatible)
    glyphs: GlyphTable,
    tofu_aliases: TofuAliases,
    ascii: [Option<GlyphInfo>; 128],
    /// None marks a symbol that already fits its cell.
    fitted_icons: HashMap<char, Option<GlyphInfo>>,
    wide_icons: HashMap<char, Option<GlyphInfo>>,
    cell_masks: HashMap<(Shape, u32, u32), GlyphInfo>,
    clusters: HashMap<(SmolStr, FontStyle), Option<Vec<GlyphInfo>>>,
    /// Glyphs with subpixel phase (1/3px precision)
    phased_glyphs: HashMap<PhasedGlyphKey, GlyphInfo>,
    glyph_id_map: GlyphTable,
    /// Bold glyphs (synthetic embolden)
    bold_glyphs: GlyphTable,
    bold_phased_glyphs: HashMap<PhasedGlyphKey, GlyphInfo>,
    /// Italic glyphs (synthetic shear)
    italic_glyphs: GlyphTable,
    italic_phased_glyphs: HashMap<PhasedGlyphKey, GlyphInfo>,
    /// Bold+Italic glyphs
    bold_italic_glyphs: GlyphTable,
    bold_italic_phased_glyphs: HashMap<PhasedGlyphKey, GlyphInfo>,
    pub atlas_width: u32,
    pub atlas_height: u32,
    texture_rows: u32,
    texture_format: AtlasFormat,
    pub cell_width: f32,
    pub cell_height: f32,
    pub ascent: f32,

    // FreeType font
    font_main: FtFont,
    // Cache successful lookups and misses until the next font size change.
    styles: [std::cell::OnceCell<Option<StyledFace>>; 3],
    cjk_bold: BoldFace,
    font_symbols: Option<FtFont>,
    font_cjk: Option<FtFont>,
    /// Symbols and CJK fonts that could not take the current size. They
    /// are retried on the next size change.
    parked_fonts: [Option<FtFont>; 2],
    /// Dynamically loaded fallback fonts (from fontconfig, keyed by file path)
    font_fallbacks: Vec<Fallback>,
    /// Fallback font that supplied each cached regular glyph
    fallback_sources: HashMap<char, FallbackKey>,
    font_size: u32,
    pub(super) style_generation: usize,
    /// LCD settings (stored for creating fallback fonts)
    lcd_mode: LcdMode,
    lcd_filter: LcdFilterMode,
    lcd_weights: Option<[u8; 5]>,
    hinting_mode: HintingMode,

    // Shelf packing
    cursor_x: u32,
    cursor_y: u32,
    row_height: u32,

    // CPU-side texture data (R8 for grayscale, RGB8 for LCD)
    atlas_data: Vec<u8>,
    damage: super::AtlasDamage,

    /// Enable subpixel phase rendering
    subpixel_positioning: bool,
    missed: bool,
    helpers: super::helpers::Helpers,
}

// Some faces reserve an unusually large descent, yet put even the
// ASCII pipe above the row. Center that stroke in the existing leading
// only if it overflows. Keep one shared baseline across styles and scripts.
fn row_ascent(font: &FtFont, height: f32, ascent: f32, descender: f32) -> f32 {
    let em = font.size() as f32;
    if ascent >= 0.75 * em || height <= 1.0 + em.max(ascent - descender) {
        return ascent;
    }
    let Some(bar) = font.rasterize('|') else { return ascent };
    let top = bar.bearing_y as f32;
    let span = bar.height as f32;
    if top <= ascent || top >= span || span > height {
        return ascent;
    }
    let centered = top + ((height - span) / 2.0).round();
    centered.min(height - (em / 4.0).ceil()).max(ascent)
}

impl LcdGlyphAtlas {
    /// Compute the same cell geometry before EGL setup and when rendering.
    pub fn metrics(font: &FtFont, size: f32) -> (f32, f32, f32) {
        let (ascent, descender, line_height) = font.line_metrics();
        // Leave one pixel below the descent to prevent clipping.
        let height = line_height.max(ascent - descender).ceil() + 1.0;
        let width = font.rasterize('M').map(|g| g.advance.round())
            .unwrap_or((size * 0.6).round());
        (width, height, row_ascent(font, height, ascent, descender))
    }

    pub fn new(
        gl: &glow::Context,
        font_main: FtFont,
        font_size: u32,
        font_symbols: Option<FtFont>,
        font_cjk: Option<FtFont>,
        lcd_mode: LcdMode,
        lcd_filter: LcdFilterMode,
        lcd_weights: Option<[u8; 5]>,
        subpixel_positioning: bool,
        hinting_mode: HintingMode,
    ) -> Result<Self> {
        let (cell_width, cell_height, ascent) = Self::metrics(&font_main, font_size as f32);
        info!(
            "LCD font metrics: ascent={:.1}, cell={}x{:.0}",
            ascent, cell_width, cell_height
        );

        // Atlas size
        let atlas_width = ATLAS_SIDE;
        let atlas_height = ATLAS_SIDE;

        let format = AtlasFormat::for_context(gl, lcd_mode);
        let mut atlas_data = format.empty(atlas_width);

        let mut glyphs = GlyphTable::default();

        // Shelf packing initial position
        let pad = GLYPH_GAP;
        let mut cursor_x = 4u32;
        let mut cursor_y = 0u32;
        let mut row_height = 0u32;

        crate::latency::startup_mark("ascii_start");
        // ASCII preload
        for ch in (0x20u8..=0x7Eu8).map(|c| c as char) {
            if let Some(ft_glyph) = font_main.rasterize(ch) {
                if ft_glyph.width == 0 || ft_glyph.height == 0
                    || ft_glyph.width > atlas_width || ft_glyph.height > atlas_height
                {
                    continue;
                }

                let bw = ft_glyph.width;
                let bh = ft_glyph.height;

                // Move to next row if doesn't fit
                if cursor_x + bw + pad > atlas_width {
                    cursor_y += row_height + pad;
                    cursor_x = 0;
                    row_height = 0;
                }

                if cursor_y + bh > atlas_height {
                    warn!("LCD atlas overflow: '{}'", ch);
                    continue;
                }

                let x0 = cursor_x;
                let y0 = cursor_y;

                format.write(&mut atlas_data, atlas_width, [x0, y0, bw, bh], &ft_glyph.bitmap);

                glyphs.insert(
                    ch,
                    GlyphInfo {
                        nerd: NerdSymbol::Other,
                        curve_tone: ft_glyph.curve_tone,
                        atlas: [x0, y0, bw, bh].map(|v| (v * 2) as u16),
                        width: bw,
                        height: bh,
                        bearing_x: ft_glyph.bearing_x as f32,
                        bearing_y: ft_glyph.bearing_y as f32,
                        advance: ft_glyph.advance,
                    },
                );

                cursor_x += bw + pad;
                row_height = row_height.max(bh);
            }
        }

        crate::latency::startup_mark("ascii_glyphs");
        let (texture, texture_rows) = Self::create_texture(gl, atlas_width, atlas_height, format, &atlas_data)?;

        info!(
            "LCD glyph atlas generated: {}x{}, {} glyphs (subpixel_positioning={})",
            atlas_width,
            atlas_height,
            glyphs.len(),
            subpixel_positioning
        );

        Ok(Self {
            texture,
            ascii: std::array::from_fn(|b| glyphs.get(b as u32).copied()),
            glyphs,
            tofu_aliases: Default::default(),
            fitted_icons: HashMap::default(),
            wide_icons: HashMap::default(),
            cell_masks: HashMap::default(),
            clusters: HashMap::default(),
            full: false,
            phased_glyphs: HashMap::default(),
            glyph_id_map: GlyphTable::default(),
            bold_glyphs: GlyphTable::default(),
            bold_phased_glyphs: HashMap::default(),
            italic_glyphs: GlyphTable::default(),
            italic_phased_glyphs: HashMap::default(),
            bold_italic_glyphs: GlyphTable::default(),
            bold_italic_phased_glyphs: HashMap::default(),
            atlas_width,
            atlas_height,
            cell_width,
            cell_height,
            ascent,
            font_main,
            styles: Default::default(),
            style_generation: next_style_generation(),
            cjk_bold: Default::default(),
            font_symbols,
            font_cjk,
            parked_fonts: [None, None],
            font_fallbacks: Vec::new(),
            fallback_sources: HashMap::default(),
            font_size,
            lcd_mode,
            lcd_filter,
            lcd_weights,
            hinting_mode,
            cursor_x,
            cursor_y,
            row_height,
            atlas_data,
            subpixel_positioning,
            missed: false,
            helpers: Default::default(),
            damage: Default::default(),
            texture_rows,
            texture_format: format,
        })
    }

    // Japanese monospace faces can supply the wide glyph directly. Apply
    // the same vertical fit and curve treatment as the CJK face when the
    // cell pair matches the em (allow a pixel for odd sizes). Preserve
    // wider grids' existing bearings and avoid expanding an uncentered face.
    fn main_cell(&self) -> Option<(f32, f32, f32)> {
        let extra = 2. * self.cell_width - self.font_size as f32;
        (0.0..=1.0).contains(&extra).then_some((self.cell_width, self.ascent, self.cell_height))
    }

    /// Try to rasterize a character from the static font chain (main → symbols → CJK)
    fn rasterize_from_static_fonts(&mut self, ch: char) -> Option<(FtGlyph, NerdSymbol)> {
        let cell = self.main_cell();
        if let Some(g) = base_glyph(&mut self.font_main, ch, SubpixelPhase::Phase0, cell) {
            return Some((g, self.font_main.nerd_symbol(ch)));
        }
        if let Some(ref mut symbols) = self.font_symbols {
            if let Some(g) = symbols.rasterize(ch) {
                return Some((g, symbols.nerd_symbol(ch)));
            }
        }
        if let Some(ref mut cjk) = self.font_cjk {
            let cell = Some((self.cell_width, self.ascent, self.cell_height));
            if let Some(g) = base_glyph(cjk, ch, SubpixelPhase::Phase0, cell) {
                return Some((place_cjk(g, ch, self.cell_width, self.font_size), cjk.nerd_symbol(ch)));
            }
        }
        None
    }

    /// Try to rasterize from already-loaded fontconfig fallback fonts
    fn rasterize_from_fallbacks(&mut self, ch: char) -> Option<FtGlyph> {
        let cell = Some((self.cell_width, self.ascent, self.cell_height));
        let (index, glyph) = self
            .font_fallbacks
            .iter_mut()
            .enumerate()
            .rev()
            .find_map(|(index, face)| {
                let glyph = base_glyph(&mut face.font, ch, SubpixelPhase::Phase0, cell)?;
                Some((index, glyph))
            })?;
        // Recently used fonts stay at the back.
        self.font_fallbacks[index..].rotate_left(1);
        self.note_fallback_source(ch);
        Some(glyph)
    }

    fn note_fallback_source(&mut self, ch: char) {
        if let Some(face) = self.font_fallbacks.last() {
            self.fallback_sources.insert(ch, face.key.clone());
        }
    }

    /// Move the font of the regular glyph to the back, where lookups start,
    /// so that every style and phase of a character uses one typeface.
    fn prefer_regular_fallback(&mut self, ch: char) {
        self.ensure_glyph(ch);
        let Some(source) = self.fallback_sources.get(&ch) else { return };
        if let Some(index) = self.fallback_index(source) {
            self.font_fallbacks[index..].rotate_left(1);
        } else if let Some(font) = self.open_fallback(source) {
            // The atlas can outlive the face cache. Reopen the exact face
            // used for the regular glyph, including its collection index.
            self.add_fallback(source.clone(), font);
        }
    }

    fn fallback_index(&self, face: &super::fontconfig::FontMatch) -> Option<usize> {
        self.font_fallbacks.iter().position(|f| f.key.index == face.index && f.key.path == face.path)
    }

    fn open_fallback(&self, face: &super::fontconfig::FontMatch) -> Option<FtFont> {
        FtFont::load(
            super::freetype::FaceSource::File(face.clone()),
            self.font_size,
            self.lcd_mode,
            self.lcd_filter,
            self.lcd_weights,
            self.hinting_mode,
        ).ok()
    }

    /// Load a new fallback font via fontconfig for a specific character
    fn load_fontconfig_fallback(&mut self, ch: char) -> Option<FtGlyph> {
        let key = std::rc::Rc::new(super::fontconfig::find_font_for_char(ch)?);
        if self.fallback_index(&key).is_some() { return None; }
        let mut font = self.open_fallback(&key)?;
        let cell = Some((self.cell_width, self.ascent, self.cell_height));
        let glyph = base_glyph(&mut font, ch, SubpixelPhase::Phase0, cell)?;
        info!(
            "Fontconfig fallback loaded: {} (for U+{:04X} '{}')",
            key.path.display(), ch as u32, ch
        );
        self.add_fallback(key, font);
        self.note_fallback_source(ch);
        Some(glyph)
    }

    #[cfg(test)]
    pub(crate) fn assert_same_glyphs(&self, other: &Self) {
        // The order in the atlas may differ, but neither ink nor placement.
        let glyph = |atlas: &Self, ch| {
            let info = *atlas.glyphs.get(ch).unwrap();
            let bytes = AtlasFormat::new(atlas.lcd_mode).channels;
            let [x, y, w, h] = info.atlas.map(|v| usize::from(v) / 2);
            let ink: Vec<u8> = (y..y + h).flat_map(|row| {
                let start = (row * atlas.atlas_width as usize + x) * bytes;
                atlas.atlas_data[start..start + w * bytes].iter().copied()
            }).collect();
            (format!("{:?}", GlyphInfo { atlas: [0; 4], ..info }), ink)
        };
        assert_eq!(self.glyphs.len(), other.glyphs.len());
        for ch in self.glyphs.keys() { assert!(glyph(self, ch) == glyph(other, ch), "{ch:x}"); }
    }

    /// Whether a CJK glyph was prepared since the last call.
    pub fn take_missed(&mut self) -> bool {
        std::mem::take(&mut self.missed)
    }

    /// Prepare the CJK glyphs that a frame is about to need on several cores.
    /// Whatever this skips is prepared when it is drawn.
    pub fn prepare(&mut self, chars: impl Iterator<Item = char>) {
        // About 1 ms of work. Fewer glyphs are not worth waking the helpers.
        const WORTHWHILE: usize = 32;
        let mut seen = std::collections::HashSet::new();
        // Take the face of the first one. Usually it has all the others.
        let mut from_main = None;
        let chars: std::sync::Arc<[char]> = chars.filter(|&ch| {
            is_batched(ch) && self.get_glyph(ch).is_none() && seen.insert(ch) && {
                let main = self.font_main.has_glyph(ch);
                *from_main.get_or_insert(main) == main
                    && (main || !self.font_symbols.as_ref().is_some_and(|font| font.has_glyph(ch)))
            }
        }).collect();
        if self.full || chars.is_empty() { return; }
        let main = from_main == Some(true);
        let cell = if main { self.main_cell() } else { Some((self.cell_width, self.ascent, self.cell_height)) };
        let Some(font) = (if main { Some(&mut self.font_main) } else { self.font_cjk.as_mut() }) else { return };
        let settings = super::helpers::Settings {
            face: font.source.clone(), size: self.font_size, lcd_mode: self.lcd_mode,
            lcd_filter: self.lcd_filter, lcd_weights: self.lcd_weights, hinting: self.hinting_mode,
        };
        // The next screen of text may bring many more.
        if chars.len() < WORTHWHILE { return self.helpers.warm_up(settings); }
        let glyphs = self.helpers.rasterize(settings, cell, chars.clone(), font);
        for (&ch, glyph) in chars.iter().zip(glyphs) {
            if self.full { return; }
            let Some(mut glyph) = glyph else { continue };
            if !main { glyph = place_cjk(glyph, ch, self.cell_width, self.font_size); }
            if let Some(info) = self.pack_glyph(&glyph, format_args!("U+{:04X}", ch as u32)) {
                self.cache_glyph(ch, info);
            }
        }
    }

    pub(crate) fn add_fallback(&mut self, key: FallbackKey, font: FtFont) {
        const MAX_FALLBACK_FONTS: usize = 32;
        if self.font_fallbacks.len() >= MAX_FALLBACK_FONTS {
            self.font_fallbacks.remove(0);
        }
        self.font_fallbacks.push(Fallback { key, font, bold: Default::default() });
    }

    /// Ensure glyph for character
    /// Additional subpixel phases are cached on demand.
    /// Fallback chain: main -> symbols -> CJK -> cached fallbacks -> fontconfig -> tofu
    pub fn ensure_glyph(&mut self, ch: char) {
        if self.full || ch <= ' ' {
            return;
        }

        // Normal glyph (Phase0 or without phase)
        if self.get_glyph(ch).is_none() {
            self.missed |= is_batched(ch);
            let mut nerd = NerdSymbol::Other;
            let ft_glyph = if super::braille::is_pattern(ch) {
                super::braille::rasterize(
                    ch as u8, self.cell_width as u32, self.cell_height as u32, self.ascent, self.lcd_mode,
                )
            } else if let Some((g, symbol)) = self.rasterize_from_static_fonts(ch).or_else(|| {
                let g = self.rasterize_from_fallbacks(ch).or_else(|| self.load_fontconfig_fallback(ch))?;
                // Both fallback paths leave the selected face at the back.
                let nerd = self.font_fallbacks.last_mut()?.font.nerd_symbol(ch);
                Some((place_cjk(g, ch, self.cell_width, self.font_size), nerd))
            }) {
                nerd = symbol;
                if is_box_glyph(ch) {
                    fill_box_cell(g, self.cell_width as i32, self.cell_height as i32, self.ascent)
                } else { g }
            } else {
                // All fallbacks exhausted - use tofu
                if ch != TOFU {
                    self.ensure_glyph(TOFU);
                    if let Some(&tofu) = self.glyphs.get(TOFU) {
                        if ch.is_ascii() {
                            self.ascii[ch as usize] = Some(tofu);
                        } else {
                            self.tofu_aliases.insert(ch, FontStyle::Regular);
                        }
                    }
                }
                return;
            };

            if let Some(mut info) = self.pack_glyph(&ft_glyph, format_args!("U+{:04X}", ch as u32)) {
                info.nerd = nerd;
                self.cache_glyph(ch, info);
            }
        }

    }

    /// Progress bars always use the full cell, including next to a blank.
    /// Keep the original font glyph available for clusters and wide text.
    pub(crate) fn progress_bar(&mut self, ch: char) -> Option<GlyphInfo> {
        self.ensure_glyph(ch);
        if self.get_glyph(ch)?.nerd != NerdSymbol::Progress { return None; }
        self.fitted_icon(ch)
    }

    /// Single-cell variant of an oversized symbol next to occupied text.
    pub fn fitted_icon(&mut self, ch: char) -> Option<GlyphInfo> {
        if let Some(&info) = self.fitted_icons.get(&ch) {
            return info;
        }
        let result = self.fit_icon(ch);
        // A missing icon uses no atlas space, even if the fallback
        // fonts also lack the white square. Don't cache those misses.
        if !self.full && (result.is_some() || self.glyphs.contains(ch)) {
            self.fitted_icons.insert(ch, result);
        }
        result
    }

    /// Mono Nerd Fonts shrink icons to one cell, which blurs their details.
    /// Restore the usual size of an icon that has a blank cell after it.
    pub fn wide_icon(&mut self, ch: char) -> Option<GlyphInfo> {
        if let Some(&info) = self.wide_icons.get(&ch) {
            return info;
        }
        let result = self.widen_icon(ch);
        if !self.full && (result.is_some() || self.glyphs.contains(ch)) {
            self.wide_icons.insert(ch, result);
        }
        result
    }

    fn widen_icon(&mut self, ch: char) -> Option<GlyphInfo> {
        self.prefer_regular_fallback(ch);
        let original = *self.get_glyph(ch)?;
        if original.nerd != NerdSymbol::Icon || self.full { return None; }
        let face = self.icon_face(ch).filter(|face| face.is_nerd_mono())?;
        // Shrunk icons fill the 0.6 em cell. The median icon was 1.4 times
        // as large, and none is taller than about 0.9 em.
        let (width, height, em) = face.outline_size(ch)?;
        if !(0.58..0.65).contains(&(width / em)) { return None; }
        let scale = 1.4f32.min(0.9 * em / height);
        if scale < 1.1 { return None; }
        let mut glyph = face.fit_icon(ch, scale)?;
        glyph.bearing_y = (original.bearing_y + (glyph.height as f32 - original.height as f32) / 2.).round() as i32;
        glyph.advance = original.advance;
        self.pack_glyph(&glyph, format_args!("wide icon"))
    }

    fn icon_face(&mut self, ch: char) -> Option<&mut FtFont> {
        // Same order as ensure_glyph.
        std::iter::once(&mut self.font_main)
            .chain(self.font_symbols.as_mut())
            .chain(self.font_cjk.as_mut())
            .chain(self.font_fallbacks.iter_mut().rev().map(|f| &mut f.font))
            .find(|face| face.get_glyph_index(ch).is_some_and(|id| id != 0))
    }

    fn fit_icon(&mut self, ch: char) -> Option<GlyphInfo> {
        self.prefer_regular_fallback(ch);
        let original = *self.get_glyph(ch)?;
        if original.nerd == NerdSymbol::Progress {
            if self.full { return None; }
            let glyph = super::progress::rasterize(
                ch, self.cell_width as u32, self.cell_height as u32, self.font_size, self.ascent, self.lcd_mode,
            )?;
            return self.pack_glyph(&glyph, format_args!("progress bar"));
        }
        let nerd = original.nerd == NerdSymbol::Icon;
        let padding = if self.lcd_mode == LcdMode::LcdHorizontal { 2. } else { 0. };
        if nerd {
            if original.width as f32 <= self.cell_width + padding {
                return Some(original.in_cell(self.cell_width as u32));
            }
        } else if original.width as f32 <= self.cell_width + 1.0
            || original.bearing_x + original.width as f32 <= self.cell_width + 2.0
        {
            return None;
        }
        if self.full { return None; }
        let scale = self.cell_width / (original.width as f32 - if nerd { padding } else { 1. });
        let mut glyph = self.icon_face(ch)?.fit_icon(ch, scale)?;
        glyph.bearing_x = ((self.cell_width - glyph.width as f32) / 2.0).round() as i32;
        if glyph.width == 0 || glyph.height == 0 || glyph.width > original.width {
            return None;
        }
        let delta = (glyph.height as f32 - original.height as f32) / 2.0;
        glyph.bearing_y = (original.bearing_y + delta).round() as i32;
        glyph.advance = self.cell_width;
        let info = self.pack_glyph(&glyph, format_args!("narrow icon"))?;
        Some(if nerd { info.in_cell(self.cell_width as u32) } else { info })
    }

    /// Generated shapes occupy their own slots and bypass text hinting.
    pub(crate) fn cell_mask(&mut self, shape: Shape, width: u32, height: u32) -> Option<GlyphInfo> {
        let key = (shape, width, height);
        if let Some(&info) = self.cell_masks.get(&key) {
            return Some(info);
        }
        if self.full || width == 0 || height == 0 || width > self.atlas_width || height > self.atlas_height {
            return None;
        }
        let channels = AtlasFormat::new(self.lcd_mode).channels;
        let mut bitmap = vec![0; width as usize * height as usize * channels];
        for (y, row) in bitmap.chunks_exact_mut(width as usize * channels).enumerate() {
            for (x, pixel) in row.chunks_exact_mut(channels).enumerate() {
                let coverage = shape.coverage(width, height, x as u32, y as u32);
                pixel.fill((coverage * 255.).round() as u8);
            }
        }
        let info = self.pack_glyph(&FtGlyph {
            curve_tone: false, bitmap, width, height,
            bearing_x: 0, bearing_y: 0, advance: width as f32,
        }, format_args!("cell mask"))?;
        self.cell_masks.insert(key, info);
        Some(info)
    }

    fn pack_glyph(&mut self, glyph: &FtGlyph, label: std::fmt::Arguments<'_>) -> Option<GlyphInfo> {
        let bw = glyph.width;
        let mut bh = glyph.height;

        if bw == 0 || bh == 0 || bw > self.atlas_width || bh > self.atlas_height {
            return Some(GlyphInfo { advance: glyph.advance, ..Default::default() });
        }

        let mut bearing_y = glyph.bearing_y as f32;
        let fitted = if self.lcd_mode == LcdMode::Grayscale && glyph.advance == self.cell_width
            && bearing_y > self.ascent
        {
            fit_high_mark(glyph, (bearing_y - self.ascent) as usize)
        } else {
            None
        };
        if fitted.is_some() {
            bh -= (bearing_y - self.ascent) as u32;
            bearing_y = self.ascent;
        }
        let pad = GLYPH_GAP;

        if self.cursor_x + bw + pad > self.atlas_width {
            self.cursor_y += self.row_height + pad;
            self.cursor_x = 0;
            self.row_height = 0;
        }

        if self.cursor_y + bh > self.atlas_height {
            if !self.full { debug!("LCD atlas full at {label}"); }
            self.full = true;
            return None;
        }

        let x0 = self.cursor_x;
        let y0 = self.cursor_y;
        AtlasFormat::new(self.lcd_mode).write(
            &mut self.atlas_data, self.atlas_width, [x0, y0, bw, bh], fitted.as_deref().unwrap_or(&glyph.bitmap),
        );

        self.cursor_x += bw + pad;
        self.row_height = self.row_height.max(bh);
        self.damage.add(x0..x0 + bw, y0..y0 + bh);

        Some(GlyphInfo {
            nerd: NerdSymbol::Other,
            curve_tone: glyph.curve_tone,
            atlas: [x0, y0, bw, bh].map(|v| (v * 2) as u16),
            width: bw,
            height: bh,
            bearing_x: glyph.bearing_x as f32,
            bearing_y,
            advance: glyph.advance,
        })
    }

    /// Write a disposable coverage strip through the actual atlas transfer path.
    #[cfg(test)]
    pub(crate) fn upload_test_strip(&self, gl: &glow::Context, x: u32, mask: &[u8]) {
        let channels = self.texture_format.channels;
        let end = x + mask.len() as u32;
        assert!(end <= self.atlas_width);
        let mut row = vec![0; self.atlas_width as usize * channels];
        for (&coverage, pixel) in mask.iter().zip(row[x as usize * channels..].chunks_exact_mut(channels)) {
            pixel.fill(coverage);
        }
        let mut damage = super::AtlasDamage::default();
        damage.add(x..end, 0..1);
        self.bind(gl, 0);
        self.texture_format.upload(gl, self.atlas_width, damage, &row);
    }

    /// Upload to GPU
    pub fn upload_if_dirty(&mut self, gl: &glow::Context) {
        if self.damage.end() == 0 { return; }
        let format = self.texture_format;
        let mut damage = std::mem::take(&mut self.damage);
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            if damage.end() > self.texture_rows {
                let rows = super::texture_rows(damage.end(), self.atlas_height);
                let copy = self.texture_rows >= 128
                    && format.prefer_copy(&gl.get_parameter_string(glow::RENDERER));
                if !copy || !self.grow_by_copy(gl, rows, format) {
                    gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
                    gl.tex_image_2d(
                        glow::TEXTURE_2D, 0, format.internal as i32, self.atlas_width as i32,
                        rows as i32, 0, format.external, glow::UNSIGNED_BYTE, None,
                    );
                    damage = super::AtlasDamage::full(self.atlas_width, damage.end());
                }
                self.texture_rows = rows;
            }
            format.upload(gl, self.atlas_width, damage, &self.atlas_data);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }

        debug!("LCD atlas re-uploaded: {} glyphs", self.glyphs.len());
    }

    #[cfg(test)]
    pub(crate) fn gray_mask(&self, glyph: &GlyphInfo) -> Vec<u8> {
        assert_eq!(self.lcd_mode, LcdMode::Grayscale);
        let [x, y, w, h] = glyph.atlas.map(|v| usize::from(v) / 2);
        self.atlas_data.chunks(self.atlas_width as usize).skip(y).take(h)
            .flat_map(|row| row[x..x + w].iter().copied()).collect()
    }

    /// Whether a texel is clearly part of a glyph instead of its faint fringe
    pub(crate) fn has_ink(&self, x: usize, y: usize) -> bool {
        let channels = AtlasFormat::new(self.lcd_mode).channels;
        let start = (y * self.atlas_width as usize + x) * channels;
        self.atlas_data.get(start..start + channels).is_some_and(|texel| texel.iter().any(|&v| v >= 64))
    }

    /// Mark the columns where `width` texels from here are part of a glyph.
    pub(crate) fn mark_ink(&self, [x, y]: [usize; 2], width: usize, marks: &mut [bool]) {
        let channels = AtlasFormat::new(self.lcd_mode).channels;
        let start = (y * self.atlas_width as usize + x) * channels;
        let Some(texels) = self.atlas_data.get(start..start + width * channels) else { return };
        for (mark, texel) in marks.iter_mut().zip(texels.chunks_exact(channels)) {
            *mark |= texel.iter().any(|&v| v >= 64);
        }
    }

    pub fn get_glyph(&self, ch: char) -> Option<&GlyphInfo> {
        if ch.is_ascii() {
            self.ascii[ch as usize].as_ref()
        } else {
            self.glyphs.get(ch).or_else(|| {
                if self.tofu_aliases.contains(ch, FontStyle::Regular) { self.glyphs.get(TOFU) } else { None }
            })
        }
    }

    /// Regular glyph without a subpixel phase, rasterized on the first use
    pub fn resolve_glyph(&mut self, ch: char) -> Option<GlyphInfo> {
        if let Some(info) = self.get_glyph(ch) { return Some(*info); }
        self.ensure_glyph(ch);
        self.get_glyph(ch).copied()
    }

    fn cache_glyph(&mut self, ch: char, info: GlyphInfo) {
        if ch.is_ascii() {
            self.ascii[ch as usize] = Some(info);
        } else {
            self.glyphs.insert(ch, info);
        }
    }

    /// Get glyph with subpixel phase
    /// x_frac: Fractional part of X coordinate (0.0..1.0)
    /// Returns normal glyph if phase rendering is disabled
    pub fn get_glyph_phased(&self, ch: char, x_frac: f32) -> Option<&GlyphInfo> {
        if !self.subpixel_positioning {
            return self.get_glyph(ch);
        }

        let phase = SubpixelPhase::from_frac(x_frac);
        if phase == SubpixelPhase::Phase0 { return self.get_glyph(ch); }
        let key = PhasedGlyphKey { ch, phase: phase as u8 };
        self.phased_glyphs
            .get(&key)
            .or_else(|| self.get_glyph(ch))
    }

    /// Ensure glyph with subpixel phase
    pub fn ensure_glyph_phased(&mut self, ch: char, x_frac: f32) {
        if !self.subpixel_positioning {
            self.ensure_glyph(ch);
            return;
        }

        let phase = SubpixelPhase::from_frac(x_frac);
        let key = PhasedGlyphKey {
            ch,
            phase: phase as u8,
        };

        if self.full || self.phased_glyphs.contains_key(&key) || ch <= ' ' {
            return;
        }

        // Rasterize with subpixel phase
        // Fallback chain: main -> symbols -> CJK -> cached fallbacks
        let main_cell = self.main_cell();
        let cell = Some((self.cell_width, self.ascent, self.cell_height));
        let ft_glyph = if let Some(g) = base_glyph(&mut self.font_main, ch, phase, main_cell) {
            g
        } else if let Some(g) = self
            .font_symbols
            .as_mut()
            .and_then(|f| f.rasterize_with_phase(ch, phase))
        {
            g
        } else if let Some(g) = self
            .font_cjk
            .as_mut()
            .and_then(|f| base_glyph(f, ch, phase, cell))
        {
            place_cjk(g, ch, self.cell_width, self.font_size)
        } else {
            let mut found = None;
            self.prefer_regular_fallback(ch);
            for face in self.font_fallbacks.iter_mut().rev() {
                if let Some(g) = base_glyph(&mut face.font, ch, phase, cell) {
                    found = Some(place_cjk(g, ch, self.cell_width, self.font_size));
                    break;
                }
            }
            match found {
                Some(g) => g,
                None => return,
            }
        };

        if let Some(info) =
            self.pack_glyph(&ft_glyph, format_args!("U+{:04X}@{}", ch as u32, phase as u8))
        {
            self.phased_glyphs.insert(key, info);
        }
    }

    /// Get drawing position correction from subpixel phase
    pub fn phase_offset(&self, x_frac: f32) -> f32 {
        if !self.subpixel_positioning {
            return 0.0;
        }
        let phase = SubpixelPhase::from_frac(x_frac);
        // Subtract phase offset to place glyph at correct position
        -phase.offset()
    }

    /// Check if subpixel phase rendering is enabled
    pub fn is_subpixel_positioning_enabled(&self) -> bool {
        self.subpixel_positioning
    }

    /// Ensure styled glyph (bold/italic/bold_italic) is cached
    /// Falls back to regular glyph if styled rasterization fails
    pub fn ensure_glyph_styled(&mut self, ch: char, style: FontStyle, x_frac: f32) {
        if super::braille::is_pattern(ch) || is_box_glyph(ch) {
            self.ensure_glyph(ch);
            return;
        }
        if matches!(style, FontStyle::Regular) {
            self.ensure_glyph(ch);
            if self.subpixel_positioning && SubpixelPhase::from_frac(x_frac) != SubpixelPhase::Phase0 {
                self.ensure_glyph_phased(ch, x_frac);
            }
            return;
        }
        if self.full || ch <= ' ' {
            return;
        }

        // Non-phased glyph: check if already cached
        let has_base = self.styled_maps(style).0.contains(ch);
        if !has_base && !self.tofu_aliases.contains(ch, style) {
            let ft_glyph = self.rasterize_styled_from_chain(ch, style);
            if let Some(g) = ft_glyph {
                if let Some(info) = self.pack_glyph(&g, format_args!("U+{:04X}/{:?}", ch as u32, style))
                {
                    self.styled_maps_mut(style).0.insert(ch, info);
                }
            } else {
                // Fallback: ensure regular glyph and copy
                self.ensure_glyph(ch);
                if self.tofu_aliases.contains(ch, FontStyle::Regular) {
                    // get_glyph_styled already falls back to the regular slot.
                    self.tofu_aliases.insert(ch, style);
                } else if let Some(&info) = self.get_glyph(ch) {
                    self.styled_maps_mut(style).0.insert(ch, info);
                }
            }
        }

        // Phased glyphs
        if self.subpixel_positioning {
            let phase = SubpixelPhase::from_frac(x_frac);
            if phase != SubpixelPhase::Phase0 {
                let key = PhasedGlyphKey {
                    ch,
                    phase: phase as u8,
                };
                let has_phased = self.styled_maps(style).1.contains_key(&key);
                if has_phased {
                    return;
                }
                let ft_glyph = self.rasterize_styled_phased_from_chain(ch, phase, style);
                if let Some(g) = ft_glyph {
                    if let Some(info) = self.pack_glyph(
                        &g,
                        format_args!("U+{:04X}/{:?}@{}", ch as u32, style, phase as u8),
                    ) {
                        self.styled_maps_mut(style).1.insert(key, info);
                    }
                }
            }
        }
    }

    /// Get styled glyph (with subpixel phase)
    /// Falls back to regular glyph if styled variant not available
    pub fn get_glyph_styled(&self, ch: char, x_frac: f32, style: FontStyle) -> Option<&GlyphInfo> {
        if matches!(style, FontStyle::Regular) {
            return self.get_glyph_phased(ch, x_frac);
        }

        let (glyphs, phased) = self.styled_maps(style);

        if self.subpixel_positioning {
            let phase = SubpixelPhase::from_frac(x_frac);
            let key = PhasedGlyphKey {
                ch,
                phase: phase as u8,
            };
            if phase != SubpixelPhase::Phase0 {
                if let Some(info) = phased.get(&key) { return Some(info); }
            }
        }

        glyphs
            .get(ch)
            .or_else(|| self.get_glyph_phased(ch, x_frac))
    }

    /// Get references to styled glyph maps (immutable)
    fn styled_maps(
        &self,
        style: FontStyle,
    ) -> (
        &GlyphTable,
        &HashMap<PhasedGlyphKey, GlyphInfo>,
    ) {
        match style {
            FontStyle::Regular => (&self.glyphs, &self.phased_glyphs),
            FontStyle::Bold => (&self.bold_glyphs, &self.bold_phased_glyphs),
            FontStyle::Italic => (&self.italic_glyphs, &self.italic_phased_glyphs),
            FontStyle::BoldItalic => (&self.bold_italic_glyphs, &self.bold_italic_phased_glyphs),
        }
    }

    /// Get mutable references to styled glyph maps
    fn styled_maps_mut(
        &mut self,
        style: FontStyle,
    ) -> (
        &mut GlyphTable,
        &mut HashMap<PhasedGlyphKey, GlyphInfo>,
    ) {
        match style {
            FontStyle::Regular => (&mut self.glyphs, &mut self.phased_glyphs),
            FontStyle::Bold => (&mut self.bold_glyphs, &mut self.bold_phased_glyphs),
            FontStyle::Italic => (&mut self.italic_glyphs, &mut self.italic_phased_glyphs),
            FontStyle::BoldItalic => (
                &mut self.bold_italic_glyphs,
                &mut self.bold_italic_phased_glyphs,
            ),
        }
    }

    fn style_face(&mut self, style: FontStyle) -> Option<&mut StyledFace> {
        let (slot, bold, italic) = match style {
            FontStyle::Regular => return None,
            FontStyle::Bold => (0, true, false),
            FontStyle::Italic => (1, false, true),
            FontStyle::BoldItalic => (2, true, true),
        };
        let face = &mut self.styles[slot];
        face.get_or_init(|| {
            let (font, data) = self.font_main.styled_face(bold, italic, self.lcd_filter, self.lcd_weights)?;
            Some(StyledFace { font, data, plans: Default::default() })
        });
        face.get_mut()?.as_mut()
    }

    // Only accept substitutions that preserve the fixed grid exactly.
    // Missing real styles, offsets, merged clusters and proportional runs
    // all keep the normal per-character (including synthetic) fallback.
    pub(super) fn shape_operators(
        &mut self,
        style: FontStyle,
        text: &[u8],
        features: &[rustybuzz::Feature],
    ) -> Option<(rustybuzz::GlyphBuffer, u32, u32)> {
        if text.len() > u32::BITS as usize { return None; }
        for &byte in text {
            self.font_main.get_glyph_index(char::from(byte)).filter(|&id| id != 0)?;
        }
        let sibling = self.style_face(style)?;
        let data = sibling.data.as_ref()?;
        let face = sibling.font.exact_shaping_face(data)?;
        let advance = face.glyph_hor_advance(face.glyph_index('M')?)?;
        let mut buffer = rustybuzz::UnicodeBuffer::new();
        for (i, &byte) in text.iter().enumerate() {
            let ch = char::from(byte);
            if face.glyph_hor_advance(face.glyph_index(ch)?)? != advance { return None; }
            buffer.add(ch, i as u32);
        }
        buffer.guess_segment_properties();
        let script = match buffer.script() {
            rustybuzz::script::UNKNOWN => None,
            rustybuzz::script::LATIN => Some(rustybuzz::script::LATIN),
            _ => return None,
        };
        let plan = sibling.plans[usize::from(script.is_some())].get_or_init(|| {
            rustybuzz::ShapePlan::new(&face, buffer.direction(), script, None, features)
        });
        let shaped = rustybuzz::shape_with_plan(&face, plan, buffer);
        if shaped.len() != text.len() { return None; }
        let mut changed = 0;
        let mut joins = 0;
        let mut previous = None;
        for (i, (g, pos)) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()).enumerate() {
            if g.cluster != i as u32 || g.glyph_id == 0 || pos.x_advance != i32::from(advance)
                || pos.x_offset != 0 || pos.y_offset != 0 || pos.y_advance != 0
            {
                return None;
            }
            if g.glyph_id == u32::from(face.glyph_index(char::from(text[i]))?.0) {
                previous = None;
                continue;
            }
            // Neighbors supply contextual rules, not additional glyph
            // substitutions. Reject replacements involving nonoperators.
            if !text[i].is_ascii_punctuation() { return None; }
            changed |= 1 << i;
            // The second piece's faint fringe would paint over the first
            // piece's solid stroke. Keep true ligature overhangs intact.
            if let Some(left) = previous.replace(g.glyph_id) {
                if super::shaper::pieces_join(&face, left, g.glyph_id) { joins |= 1 << i; }
            }
        }
        (changed != 0).then_some((shaped, changed, joins))
    }

    fn native_style(&mut self, ch: char, style: FontStyle, phase: SubpixelPhase) -> Option<FtGlyph> {
        // Preserve the fallback chain for characters absent from the main face.
        self.font_main.get_glyph_index(ch).filter(|&id| id != 0)?;
        // On a Japanese monospace grid the bold sibling can also supply
        // two-cell glyphs. Require the same full-em advance in both faces.
        if matches!(style, FontStyle::Bold | FontStyle::BoldItalic) && is_wide_cjk(ch) {
            if let Some(cell) = self.main_cell() {
                let advance = self.font_main.cjk_advance_px(ch)?;
                if advance == self.font_size as f32 {
                    let mode = self.lcd_mode;
                    let bold = &mut self.style_face(FontStyle::Bold)?.font;
                    return Self::wide_bold(bold, ch, style, phase, advance, cell, mode);
                }
            }
        }
        let glyph = self.style_face(style)?.font.rasterize_with_phase(ch, phase)?;
        (glyph.advance == self.cell_width).then_some(glyph)
    }

    // CJK faces often have proportional Latin glyphs. Check the actual
    // character's advance instead of applying the main face's ASCII test.
    fn native_cjk_bold(
        &mut self,
        ch: char,
        style: FontStyle,
        phase: SubpixelPhase,
    ) -> Option<FtGlyph> {
        if !matches!(style, FontStyle::Bold | FontStyle::BoldItalic)
            || unicode_width::UnicodeWidthChar::width(ch) != Some(2)
        {
            return None;
        }
        let explicit = self.font_cjk.as_mut().and_then(|f| f.cjk_advance_px(ch));
        let (regular, sibling, advance) = if let Some(advance) = explicit {
            (self.font_cjk.as_mut()?, &mut self.cjk_bold, advance)
        } else {
            if !is_wide_cjk(ch) { return None; }
            // Also resolves the regular face on first use in a styled run.
            self.prefer_regular_fallback(ch);
            let index = self.fallback_index(self.fallback_sources.get(&ch)?)?;
            let face = &mut self.font_fallbacks[index];
            let advance = face.font.cjk_advance_px(ch)?;
            (&mut face.font, &mut face.bold, advance)
        };
        if advance <= 0.0 || advance > 2.0 * self.cell_width {
            return None;
        }
        sibling.get_or_init(|| {
            regular.sibling_face(true, false, self.lcd_filter, self.lcd_weights).map(Box::new)
        });
        let bold = sibling.get_mut()?.as_mut()?;
        let cell = (self.cell_width, self.ascent, self.cell_height);
        Self::wide_bold(bold, ch, style, phase, advance, cell, self.lcd_mode)
    }

    fn wide_bold(
        bold: &mut FtFont, ch: char, style: FontStyle, phase: SubpixelPhase,
        advance: f32, cell: (f32, f32, f32), mode: LcdMode,
    ) -> Option<FtGlyph> {
        let han = ('一'..='鿿').contains(&ch);
        let mut glyph = if style == FontStyle::BoldItalic {
            bold.rasterize_italic_with_phase(ch, phase)?
        } else {
            bold.rasterize_phased_in_cell(ch, phase, han.then_some(cell))?
        };
        if glyph.advance != advance {
            return None;
        }
        // Open counters in dense CJK bold faces once at cache insertion.
        // Keep the outline metrics, solid strokes and empty padding intact.
        // A partial pixel can be the entire horizontal stroke of a small
        // Mincho glyph. Open gaps without thinning the strokes themselves.
        let preserve_strokes = han && style == FontStyle::Bold && bold.small_grayscale();
        adjust_cjk_bold(&mut glyph.bitmap, glyph.width as usize, mode, preserve_strokes);
        if preserve_strokes {
            bold.support_hairlines(&mut glyph);
        } else if han && style == FontStyle::BoldItalic && advance == bold.size() as f32
            && bold.compact_grayscale() && bold.hairline_limit() > 0
        {
            open_italic_counters(&mut glyph.bitmap, glyph.width as usize);
        }
        Some(glyph)
    }

    /// Rasterize styled glyph from font chain (main → symbols → CJK → fallbacks)
    fn rasterize_styled_from_chain(&mut self, ch: char, style: FontStyle) -> Option<FtGlyph> {
        self.rasterize_styled_phased_from_chain(ch, SubpixelPhase::Phase0, style)
    }

    /// Rasterize styled glyph with phase from font chain
    fn rasterize_styled_phased_from_chain(
        &mut self,
        ch: char,
        phase: SubpixelPhase,
        style: FontStyle,
    ) -> Option<FtGlyph> {
        macro_rules! try_font {
            ($font:expr, $cell:expr) => {
                match style {
                    FontStyle::Regular => $font.rasterize_with_phase(ch, phase),
                    FontStyle::Bold => synthetic_bold($font, ch, phase, $cell, false),
                    FontStyle::Italic => $font.rasterize_italic_with_phase(ch, phase),
                    FontStyle::BoldItalic => synthetic_bold($font, ch, phase, $cell, true),
                }
            };
        }

        if let Some(g) = self.native_style(ch, style, phase) {
            return Some(g);
        }
        let main_cell = self.main_cell();
        let cell = Some((self.cell_width, self.ascent, self.cell_height));
        if let Some(g) = try_font!(&mut self.font_main, main_cell) {
            return Some(g);
        }
        if let Some(ref mut symbols) = self.font_symbols {
            if let Some(g) = try_font!(symbols, None) {
                return Some(g);
            }
        }
        if let Some(g) = self.native_cjk_bold(ch, style, phase) {
            return Some(place_cjk(g, ch, self.cell_width, self.font_size));
        }
        if let Some(ref mut cjk) = self.font_cjk {
            if let Some(g) = try_font!(cjk, cell) {
                return Some(place_cjk(g, ch, self.cell_width, self.font_size));
            }
        }
        self.prefer_regular_fallback(ch);
        for face in self.font_fallbacks.iter_mut().rev() {
            if let Some(g) = try_font!(&mut face.font, cell) {
                return Some(place_cjk(g, ch, self.cell_width, self.font_size));
            }
        }
        None
    }

    pub fn cluster(&self, text: &SmolStr, style: FontStyle) -> Option<&[GlyphInfo]> {
        self.clusters.get(&(text.clone(), style))?.as_deref()
    }

    // Keep rare multi-scalar cells out of the ASCII and ligature paths.
    // Bound both successful layouts and misses. Glyph masks stay in the atlas.
    pub fn resolve_cluster(
        &mut self, text: &SmolStr, style: FontStyle, font: &super::fontconfig::FontData,
    ) -> Option<&[GlyphInfo]> {
        let key = (text.clone(), style);
        if !self.clusters.contains_key(&key) {
            if self.clusters.len() >= 512 { self.clusters.clear(); }
            let glyphs = self.shape_cluster(text, style, font);
            self.clusters.insert(key, glyphs);
        }
        self.cluster(text, style)
    }

    fn shape_cluster(
        &mut self, text: &str, style: FontStyle, font: &super::fontconfig::FontData,
    ) -> Option<Vec<GlyphInfo>> {
        let mut chars = text.chars();
        let base = chars.next()?;
        let second = chars.next()?;
        let single = unicode_width::UnicodeWidthChar::width(base) == Some(1);
        if style != FontStyle::Regular && (!single || is_selector(second)) {
            return None;
        }
        if is_selector(second) && chars.next().is_none() {
            if let Some(id) = self.font_main.variant_id(base, second) {
                let key = GlyphKey { font_idx: 0, glyph_id: id.try_into().ok()?, joined: false };
                return Some(vec![self.resolve_glyph_id(key)?]);
            }
            let cjk = self.font_cjk.as_mut()?;
            let id = cjk.variant_id(base, second)?;
            // Cache the unplaced bitmap by face and glyph, even across
            // cluster cache eviction. Apply the CJK origin only to the copy.
            let key = GlyphKey { font_idx: 1, glyph_id: id.try_into().ok()?, joined: false };
            let mut info = self.resolve_glyph_id(key)?;
            info.bearing_x += cjk_offset(base, info.advance, self.cell_width, self.font_size) as f32;
            return Some(vec![info]);
        }
        if !text.chars().skip(1).all(unicode_normalization::char::is_combining_mark) {
            return None;
        }
        // Use the same sibling for both the positioning tables and glyph IDs.
        // For synthetic styles we can reuse positions only for an unchanged
        // one-to-one sequence, drawing the existing styled character masks.
        let em = self.font_size as f32;
        let (face, synthetic) = match self.style_face(style) {
            Some(s) => (s.font.exact_shaping_face(s.data.as_ref()?)?, false),
            None => (self.font_main.shaping_face(font)?, style != FontStyle::Regular),
        };
        let mut buffer = rustybuzz::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let ltr = buffer.direction() == rustybuzz::Direction::LeftToRight;
        if !ltr && style != FontStyle::Regular { return None; }
        let run = rustybuzz::shape(&face, &[], buffer);
        if run.is_empty() || run.glyph_infos().iter().any(|g| g.glyph_id == 0) {
            return None;
        }
        if face.units_per_em() == 0 { return None; }
        if synthetic && !text.chars().map(|ch| face.glyph_index(ch).map(|id| u32::from(id.0)))
            .eq(run.glyph_infos().iter().map(|g| Some(g.glyph_id)))
        {
            return None;
        }
        let scale = em / face.units_per_em() as f32;
        let mut x = 0.;
        let mut y = 0.;
        let mut result = Vec::with_capacity(run.len());
        let mut chars = text.chars();
        for (g, pos) in run.glyph_infos().iter().zip(run.glyph_positions()) {
            let mut glyph = if synthetic {
                let ch = chars.next()?;
                self.ensure_glyph_styled(ch, style, 0.);
                *self.get_glyph_styled(ch, 0., style)?
            } else {
                let key = GlyphKey::shaped(style, g.glyph_id.try_into().ok()?);
                self.resolve_glyph_id(key)?
            };
            glyph.bearing_x += x + pos.x_offset as f32 * scale;
            glyph.bearing_y += y + pos.y_offset as f32 * scale;
            result.push(glyph);
            x += pos.x_advance as f32 * scale;
            y += pos.y_advance as f32 * scale;
        }
        if ltr && single && text.chars().count() == 2 {
            if let [letter, mark] = result.as_mut_slice() {
                let cell = (self.cell_width, self.ascent, self.cell_height);
                place_accent(letter, mark, second, cell, self.lcd_mode);
            }
        }
        Some(result)
    }

    /// Resolve a shaped glyph with one lookup on the common cache hit.
    pub fn resolve_glyph_id(&mut self, key: GlyphKey) -> Option<GlyphInfo> {
        if let Some(info) = self.glyph_id_map.get(key) {
            return Some(*info);
        }
        self.ensure_glyph_id(key);
        self.get_glyph_by_id(&key).copied()
    }

    /// Rasterizes from the selected face using glyph ID and caches in glyph_id_map
    pub fn ensure_glyph_id(&mut self, key: GlyphKey) {
        if self.full || self.glyph_id_map.contains(key) {
            return;
        }

        let face = match key.font_idx {
            0 => Some(&self.font_main),
            1 => self.font_cjk.as_ref(),
            2..=4 => self.styles[key.font_idx as usize - 2].get()
                .and_then(Option::as_ref).map(|style| &style.font),
            _ => None,
        };
        let width = key.joined.then_some(self.cell_width);
        if let Some(ft_glyph) = face.and_then(|f| f.rasterize_glyph_id_in(key.glyph_id as u32, width)) {
            if let Some(info) = self.pack_glyph(&ft_glyph, format_args!("GID:{}", key.glyph_id)) {
                self.glyph_id_map.insert(key, info);
            }
        }
    }

    /// Get cached glyph by glyph ID
    pub fn get_glyph_by_id(&self, key: &GlyphKey) -> Option<&GlyphInfo> {
        self.glyph_id_map.get(*key)
    }

    pub fn bind(&self, gl: &glow::Context, unit: u32) {
        unsafe {
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
        }
    }

    pub fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_texture(self.texture);
        }
    }

    /// Recreate the texture from populated CPU shelves after EGL context loss.
    pub fn restore_texture(&mut self, gl: &glow::Context) -> Result<()> {
        let format = AtlasFormat::for_context(gl, self.lcd_mode);
        (self.texture, self.texture_rows) =
            Self::create_texture(gl, self.atlas_width, self.atlas_height, format, &self.atlas_data)?;
        self.texture_format = format;
        self.damage = Default::default();
        Ok(())
    }

    pub(crate) fn solid_texture(gl: &glow::Context, mode: LcdMode) -> Result<glow::Texture> {
        let format = AtlasFormat::new(mode);
        Self::create_texture(gl, 4, 2, format, &format.empty(4)).map(|(texture, _)| texture)
    }

    fn create_texture(gl: &glow::Context, atlas_width: u32, atlas_height: u32,
                      format: AtlasFormat, atlas_data: &[u8]) -> Result<(glow::Texture, u32)> {
        // A failed shelf wrap can leave the cursor beyond the last populated row.
        let rows = (atlas_data.len() / (atlas_width as usize * format.channels)) as u32;
        let texture_rows = super::texture_rows(rows, atlas_height);

        let texture = Self::allocate_texture(gl, atlas_width, texture_rows, format)?;
        // SAFETY: allocate_texture left the new texture bound in this context.
        unsafe {
            format.upload(gl, atlas_width, super::AtlasDamage::full(atlas_width, rows), atlas_data);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
        Ok((texture, texture_rows))
    }

    /// Leave the new texture bound for the initial upload or GPU copy.
    fn allocate_texture(gl: &glow::Context, atlas_width: u32, texture_rows: u32,
                        format: AtlasFormat) -> Result<glow::Texture> {
        // SAFETY: the atlas is created or grown with a current GLES context.
        let texture = unsafe {
            let tex = gl
                .create_texture()
                .map_err(|e| anyhow!("Failed to create texture: {}", e))?;

            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            // Replicate coverage for shaders that sample all three LCD channels.
            if format.external == glow::RED {
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_SWIZZLE_G, glow::RED as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_SWIZZLE_B, glow::RED as i32);
            }

            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                format.internal as i32,
                atlas_width as i32,
                texture_rows as i32,
                0,
                format.external,
                glow::UNSIGNED_BYTE,
                None,
            );
            // LCD subpixel uses NEAREST for accurate sampling
            // LINEAR causes RGB to mix and blur
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );

            tex
        };
        Ok(texture)
    }

    /// Keep the old texture until the copy succeeds. The caller uploads
    /// all dirty rectangles afterwards, including edits inside the copied area.
    fn grow_by_copy(&mut self, gl: &glow::Context, rows: u32, format: AtlasFormat) -> bool {
        // SAFETY: both textures belong to the current context. Only the
        // read FBO changes, and the source fits entirely in the new storage.
        unsafe {
            let Ok(dst) = Self::allocate_texture(gl, self.atlas_width, rows, format) else { return false };
            let Ok(fbo) = gl.create_framebuffer() else {
                gl.delete_texture(dst);
                return false;
            };
            let previous = std::num::NonZeroU32::new(gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING) as u32)
                .map(glow::NativeFramebuffer);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D, Some(self.texture), 0);
            let complete = gl.check_framebuffer_status(glow::READ_FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            if complete {
                gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 0, 0,
                    self.atlas_width as i32, self.texture_rows as i32);
            }
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, previous);
            gl.delete_framebuffer(fbo);
            if gl.get_error() != glow::NO_ERROR || !complete {
                gl.delete_texture(dst);
                return false;
            }
            gl.delete_texture(std::mem::replace(&mut self.texture, dst));
            true
        }
    }

    /// Mark texture as needing re-upload (call after GPU state loss, e.g., suspend/resume)
    pub fn invalidate(&mut self) {
        let stride = self.atlas_width as usize * AtlasFormat::new(self.lcd_mode).channels;
        self.damage = super::AtlasDamage::full(self.atlas_width, (self.atlas_data.len() / stride) as u32);
    }

    pub fn is_full(&self) -> bool { self.full }

    pub fn recycle_if_full(&mut self) -> bool {
        if !self.full { return false; }
        self.clear_glyphs();
        true
    }

    fn clear_glyphs(&mut self) {
        self.texture_rows = 0;
        self.full = false;
        // Clear atlas
        self.ascii.fill(None);
        self.glyphs.clear();
        self.tofu_aliases = Default::default();
        self.fallback_sources.clear();
        self.fitted_icons.clear();
        self.wide_icons.clear();
        self.cell_masks.clear();
        self.clusters.clear();
        self.phased_glyphs.clear();
        self.glyph_id_map.clear();
        self.bold_glyphs.clear();
        self.bold_phased_glyphs.clear();
        self.italic_glyphs.clear();
        self.italic_phased_glyphs.clear();
        self.bold_italic_glyphs.clear();
        self.bold_italic_phased_glyphs.clear();
        self.atlas_data = AtlasFormat::new(self.lcd_mode).empty(self.atlas_width);

        // Reset packing cursor
        self.cursor_x = 4;
        self.cursor_y = 0;
        self.row_height = 0;

        // Preload ASCII
        for ch in (0x20u8..=0x7Eu8).map(|c| c as char) {
            self.ensure_glyph(ch);
        }

        self.invalidate();
    }

    /// Change font size and rebuild atlas
    pub fn resize(&mut self, new_size: f32) -> (f32, f32) {
        let new_size_u32 = new_size as u32;
        if new_size_u32 == self.font_size {
            return (self.cell_width, self.cell_height);
        }

        // Change FreeType font size for all fonts
        if self.font_main.set_size(new_size_u32).is_err() {
            warn!("FreeType size change failed");
            return (self.cell_width, self.cell_height);
        }
        // A font stuck at the old size would no longer fit the cells. Park
        // it until a size it supports comes back.
        let [parked_symbols, parked_cjk] = &mut self.parked_fonts;
        for (name, slot, parked) in [
            ("symbols", &mut self.font_symbols, parked_symbols),
            ("CJK", &mut self.font_cjk, parked_cjk),
        ] {
            let Some(mut font) = slot.take().or_else(|| parked.take()) else { continue };
            if font.set_size(new_size_u32).is_ok() {
                *slot = Some(font);
            } else {
                warn!("Not using the {name} font: size {new_size_u32} not available");
                *parked = Some(font);
            }
        }

        self.font_fallbacks
            .retain_mut(|face| {
                face.bold = Default::default();
                face.font.set_size(new_size_u32).is_ok()
            });

        (self.cell_width, self.cell_height, self.ascent) = Self::metrics(&self.font_main, new_size);
        self.styles = Default::default();
        self.style_generation = next_style_generation();
        self.cjk_bold = Default::default();
        self.font_size = new_size_u32;

        self.clear_glyphs();

        info!(
            "LCD font resize complete: cell={}x{:.0}, ascent={:.1}",
            self.cell_width, self.cell_height, self.ascent
        );

        (self.cell_width, self.cell_height)
    }
}

#[derive(Clone, Copy)]
struct AtlasFormat {
    channels: usize,
    internal: u32,
    external: u32,
}

impl AtlasFormat {
    fn for_context(gl: &glow::Context, mode: LcdMode) -> Self {
        let mut format = Self::new(mode);
        // SAFETY: creation and restoration run with the target context current.
        if format.channels == 3 && unsafe { gl.get_parameter_string(glow::RENDERER) }.starts_with("llvmpipe") {
            // Keep the CPU atlas in FreeType's RGB layout. llvmpipe uploads
            // four-byte pixels faster even including the conversion below.
            format.internal = glow::RGBA8;
            format.external = glow::RGBA;
        }
        format
    }

    fn upload(self, gl: &glow::Context, width: u32, damage: super::AtlasDamage, data: &[u8]) {
        if self.external != glow::RGBA {
            damage.upload(gl, width, self.external, data);
            return;
        }
        let stride = width as usize * 3;
        let mut rgba = Vec::new();
        for rect in damage.regions() {
            let w = rect.cols.len();
            // Bound the temporary storage to 1 MiB even on context recovery.
            for y in (rect.rows.start..rect.rows.end).step_by(128) {
                let h = (rect.rows.end - y).min(128);
                let start = y as usize * stride + rect.cols.start as usize * 3;
                rgba.resize(w * h as usize * 4, 255);
                for (row, out) in data[start..].chunks(stride).zip(rgba.chunks_exact_mut(w * 4)) {
                    for (rgb, pixel) in row.chunks_exact(3).zip(out.chunks_exact_mut(4)) {
                        pixel[..3].copy_from_slice(rgb);
                    }
                }
                // SAFETY: tightly packed four-byte pixels cover this entire rectangle.
                unsafe {
                    gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, rect.cols.start as i32, y as i32,
                        w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(&rgba));
                }
            }
        }
    }

    fn prefer_copy(self, renderer: &str) -> bool {
        renderer.starts_with("D3D12") || renderer.starts_with("virgl (D3D12")
            || (self.channels == 3 && renderer.starts_with("llvmpipe"))
    }

    fn new(mode: LcdMode) -> Self {
        if mode == LcdMode::Grayscale {
            Self { channels: 1, internal: glow::R8, external: glow::RED }
        } else {
            Self { channels: 3, internal: glow::RGB8, external: glow::RGB }
        }
    }

    fn empty(self, width: u32) -> Vec<u8> {
        let stride = width as usize * self.channels;
        let mut pixels = vec![0; 2 * stride];
        // Reserve a solid 2x2 block for rectangle drawing.
        for row in pixels.chunks_exact_mut(stride) {
            row[..2 * self.channels].fill(255);
        }
        pixels
    }

    fn write(self, data: &mut Vec<u8>, width: u32, rect: [u32; 4], bitmap: &[u8]) {
        let [x, y, w, h] = rect.map(|v| v as usize);
        let stride = width as usize * self.channels;
        let bytes = w * self.channels;
        let required = (y + h) * stride;
        if data.len() < required {
            data.resize(required, 0);
        }
        for (row, src) in bitmap.chunks_exact(bytes).take(h).enumerate() {
            let start = (y + row) * stride + x * self.channels;
            data[start..start + bytes].copy_from_slice(src);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_growth_only_on_measured_renderers() {
        let gray = AtlasFormat::new(LcdMode::Grayscale);
        let lcd = AtlasFormat::new(LcdMode::LcdHorizontal);
        assert!(!gray.prefer_copy("llvmpipe (LLVM 19)"));
        assert!(lcd.prefer_copy("llvmpipe (LLVM 19)"));
        for format in [gray, lcd] {
            assert!(format.prefer_copy("D3D12 (NVIDIA GeForce RTX 4070 Ti)"));
            assert!(format.prefer_copy("virgl (D3D12 (NVIDIA GeForce RTX 4070 Ti))"));
            assert!(!format.prefer_copy("virgl (other)"));
            assert!(!format.prefer_copy("NVIDIA GeForce RTX 4070 Ti"));
        }
    }

    #[test]
    #[ignore = "requires surfaceless EGL and DejaVu Sans Mono"]
    fn atlas_growth_preserves_pixels_and_framebuffers() {
        crate::gpu_bench::with_gl(|gl| {
            // SAFETY: the test owns a current GLES context. Read back RGBA8
            // into a buffer large enough for every populated row.
            unsafe {
                let renderer = gl.get_parameter_string(glow::RENDERER);
                eprintln!("Renderer {renderer}");
                let read = gl.create_framebuffer().unwrap();
                let draw = gl.create_framebuffer().unwrap();
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(draw));
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(read));
                for mode in [LcdMode::Grayscale, LcdMode::LcdHorizontal] {
                    let mut atlas = crate::gpu_bench::test_atlas_mode(gl, 16, mode);
                    let format = AtlasFormat::new(mode);
                    let width = atlas.atlas_width;
                    let stride = width as usize * format.channels;
                    atlas.atlas_data.resize(stride * 128, 17);
                    atlas.damage = super::super::AtlasDamage::full(width, 128);
                    atlas.upload_if_dirty(gl);
                    let old = atlas.texture;
                    atlas.atlas_data.resize(stride * 140, 0);
                    atlas.atlas_data[stride * 124..].fill(91);
                    atlas.damage.add(0..width, 124..140);
                    atlas.upload_if_dirty(gl);
                    assert_eq!(atlas.texture != old, format.prefer_copy(&renderer));
                    assert_eq!(gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING) as u32, read.0.get());
                    assert_eq!(gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING) as u32, draw.0.get());
                    // Exercise two non-contiguous, strided updates after growth.
                    for (x, y) in [(2021, 10), (3, 132)] {
                        atlas.damage.add(x..x + 11, y..y + 5);
                        for row in y..y + 5 {
                            let start = row as usize * stride + x as usize * format.channels;
                            atlas.atlas_data[start..start + 11 * format.channels].fill(42);
                        }
                    }
                    atlas.upload_if_dirty(gl);
                    gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0,
                        glow::TEXTURE_2D, Some(atlas.texture), 0);
                    let mut pixels = vec![0; width as usize * 140 * 4];
                    gl.read_pixels(0, 0, width as i32, 140, glow::RGBA, glow::UNSIGNED_BYTE,
                        glow::PixelPackData::Slice(&mut pixels));
                    assert!(pixels.chunks_exact(4).zip(atlas.atlas_data.chunks_exact(format.channels))
                        .all(|(gpu, cpu)| &gpu[..format.channels] == cpu));
                    atlas.destroy(gl);
                }
                gl.delete_framebuffer(read);
                gl.delete_framebuffer(draw);
                assert_eq!(gl.get_error(), glow::NO_ERROR);
            }
        });
    }

    #[test]
    fn fitting_a_detached_top_mark_preserves_the_gap_and_body() {
        let mut glyph = FtGlyph {
            width: 2, height: 9, bearing_x: 0, bearing_y: 9, advance: 4., curve_tone: false,
            bitmap: vec![0, 240, 120, 120, 240, 0, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255, 255],
        };
        let fit = fit_high_mark(&glyph, 1).unwrap();
        assert_eq!(&fit[..4], &[40, 200, 200, 40]);
        assert_eq!(&fit[4..], &glyph.bitmap[6..]);
        assert!(fit_high_mark(&glyph, 2).is_none());
        glyph.bitmap[6] = 1;
        assert!(fit_high_mark(&glyph, 1).is_none());
    }

    #[test]
    fn detached_marks_stay_with_the_base_and_respect_existing_anchors() {
        let accent = |x, y, ch| {
            let mut letter = GlyphInfo { width: 9, height: 12, bearing_y: 12., ..Default::default() };
            let mut mark = GlyphInfo { width: 4, height: 3, bearing_x: x, bearing_y: y, ..Default::default() };
            place_accent(&mut letter, &mut mark, ch, (10., 15., 20.), LcdMode::Grayscale);
            (mark.bearing_x, mark.bearing_y)
        };
        assert_eq!(accent(13., 12., '\u{301}'), (3., 15.));
        assert_eq!(accent(12., -1., '\u{323}'), (3., -1.));
        assert_eq!(accent(4.5, 14.5, '\u{301}'), (4.5, 14.5));
        assert_eq!(accent(4.5, 16., '\u{301}'), (4.5, 15.));
        assert_eq!(accent(12., 8., '\u{338}'), (12., 8.));
        let mut capital = GlyphInfo { height: 14, bearing_y: 14., ..Default::default() };
        let mut acute = GlyphInfo { width: 4, height: 4, bearing_x: 3., bearing_y: 18., ..Default::default() };
        let mut lcd = (capital, acute);
        place_accent(&mut capital, &mut acute, '\u{301}', (10., 15., 20.), LcdMode::Grayscale);
        assert_eq!((capital.bearing_y, acute.bearing_y, acute.height), (13., 15., 2));
        place_accent(&mut lcd.0, &mut lcd.1, '\u{301}', (10., 15., 20.), LcdMode::LcdVertical);
        assert_eq!(lcd.1.height, 4);
    }

    #[test]
    fn tofu_aliases_are_specific_to_scalar_and_style() {
        use FontStyle::*;
        let mut aliases = TofuAliases::default();
        for ch in ['\u{ffbf}', '\u{ffc0}', '\u{10ffff}'] {
            aliases.insert(ch, Regular);
            aliases.insert(ch, BoldItalic);
            assert!(aliases.contains(ch, Regular));
            assert!(aliases.contains(ch, BoldItalic));
            assert!(!aliases.contains(ch, Bold));
            assert!(!aliases.contains(ch, Italic));
        }
        for ch in ['\u{ffbe}', '\u{ffc1}', '\u{ffff}'] {
            assert!(!aliases.contains(ch, Regular));
        }
    }

    #[test]
    #[ignore = "requires Mesa surfaceless EGL and DejaVu Sans Mono"]
    fn missing_characters_share_one_glyph_across_styles() {
        crate::gpu_bench::with_gl(|gl| {
            use FontStyle::*;
            let mut atlas = crate::gpu_bench::test_atlas(gl, 16);
            atlas.ensure_glyph('□');
            let tofu = atlas.get_glyph('□').unwrap().atlas;
            let count = atlas.glyphs.len();

            // Exclude private-use characters provided by any installed font.
            let missing = ('\u{f0000}'..='\u{10fffd}')
                .filter(|&ch| crate::font::fontconfig::find_font_for_char(ch).is_none())
                .collect::<Vec<_>>();
            assert!(missing.len() > 4096);
            #[cfg(target_env = "gnu")]
            let heap = || {
                // SAFETY: mallinfo2 only reads allocator statistics.
                let info = unsafe { libc::mallinfo2() };
                info.uordblks + info.hblkhd
            };
            #[cfg(target_env = "gnu")]
            let before = heap();
            #[cfg(target_env = "gnu")]
            let start = std::time::Instant::now();
            for &ch in &missing {
                assert!(atlas.fitted_icon(ch).is_none());
                for style in [Regular, Bold, Italic, BoldItalic] {
                    atlas.ensure_glyph_styled(ch, style, 0.);
                    assert_eq!(atlas.get_glyph_styled(ch, 0., style).unwrap().atlas, tofu);
                }
            }
            #[cfg(target_env = "gnu")]
            eprintln!("{} missing scalars in {:?}, heap delta {} bytes",
                missing.len(), start.elapsed(), heap() as isize - before as isize);
            assert_eq!(atlas.glyphs.len(), count);
            assert!(atlas.fitted_icons.is_empty());
            for style in [Bold, Italic, BoldItalic] {
                assert!(atlas.styled_maps(style).0.len() == 0);
            }
            atlas.resize(20.);
            assert!(atlas.get_glyph(missing[0]).is_none());
            atlas.destroy(gl);
        });
    }

    #[test]
    #[ignore = "requires Mesa surfaceless EGL and DejaVu Sans Mono"]
    fn accented_clusters_follow_style_and_stay_in_one_column() {
        crate::gpu_bench::with_gl(|gl| {
            use crate::font::freetype::FaceSource;
            use FontStyle::*;
            let face = crate::font::fontconfig::FontFinder::new().unwrap()
                .find_font("DejaVu Sans Mono").unwrap();
            let data = face.load().unwrap();
            let font = FtFont::load(FaceSource::File(face), 16, LcdMode::Grayscale,
                LcdFilterMode::Default, None, HintingMode::Light).unwrap();
            let mut atlas = LcdGlyphAtlas::new(gl, font, 16, None, None, LcdMode::Grayscale,
                LcdFilterMode::Default, None, true, HintingMode::Light).unwrap();
            for ch in ['ΐ', 'ΰ'] {
                for style in [Regular, Bold, Italic, BoldItalic] {
                    atlas.ensure_glyph_styled(ch, style, 0.);
                    let glyph = atlas.get_glyph_styled(ch, 0., style).unwrap();
                    assert!(glyph.bearing_y <= atlas.ascent, "{ch} {style:?} {glyph:?}");
                }
            }
            for text in ["я\u{301}", "О\u{301}", "x\u{301}", "x\u{323}"] {
                let text = SmolStr::new(text);
                let mut masks = Vec::new();
                for style in [Regular, Bold, Italic, BoldItalic] {
                    let glyphs = atlas.resolve_cluster(&text, style, &data).unwrap();
                    assert_eq!(glyphs.len(), 2);
                    let mark = glyphs[1];
                    masks.push(glyphs[0].atlas);
                    assert!(mark.width > 0 && mark.height > 0);
                    assert!((0.0..atlas.cell_width).contains(&(mark.bearing_x + mark.width as f32 * 0.5)),
                        "{text} {style:?} {mark:?}");
                    assert!(mark.bearing_y <= atlas.ascent);
                    assert!(mark.height as f32 - mark.bearing_y <= atlas.cell_height - atlas.ascent);
                }
                for (i, style) in [Regular, Bold, Italic, BoldItalic].into_iter().enumerate() {
                    assert_eq!(atlas.cluster(&text, style).unwrap()[0].atlas, masks[i]);
                    assert!(!masks[..i].contains(&masks[i]));
                }
            }
            atlas.resize(20.);
            assert!(atlas.cluster(&SmolStr::new("я\u{301}"), Bold).is_none());
            atlas.destroy(gl);
        });
    }

    #[test]
    #[ignore = "requires Nimbus Mono PS regular, bold, italic and bold italic"]
    fn low_ascent_face_keeps_accents_and_descenders_in_the_same_row() {
        use crate::font::freetype::FaceSource;
        let finder = crate::font::fontconfig::FontFinder::new().unwrap();
        let regular = finder.find_font("Nimbus Mono PS").unwrap();
        for size in [12, 13, 14, 16, 18, 20, 24, 32] {
            let font = FtFont::load(FaceSource::File(regular.clone()), size,
                LcdMode::Grayscale, LcdFilterMode::Default, None, HintingMode::Light).unwrap();
            let (width, height, baseline) = LcdGlyphAtlas::metrics(&font, size as f32);
            let (ascent, descender, line_height) = font.line_metrics();
            assert_eq!(height, line_height.max(ascent - descender).ceil() + 1.);
            assert_eq!(width, font.rasterize('M').unwrap().advance.round());
            let check = |face: &FtFont| {
                for ch in "|ÅÉĢŐÇЙЇΰgjpy".chars() {
                    let glyph = face.rasterize(ch).unwrap();
                    let y = baseline - glyph.bearing_y as f32;
                    assert!(y >= 0. && y + glyph.height as f32 <= height, "{ch} {size}px");
                }
            };
            check(&font);
            for (bold, italic) in [(true, false), (false, true), (true, true)] {
                check(&font.sibling_face(bold, italic, LcdFilterMode::Default, None).unwrap());
            }
        }
    }

    #[test]
    #[ignore = "requires Mesa surfaceless EGL and Noto Sans Mono CJK JP regular and bold"]
    fn primary_wide_bold_uses_the_matching_face() {
        crate::gpu_bench::with_gl(|gl| {
            let face = crate::font::fontconfig::FontFinder::new().unwrap()
                .find_font("Noto Sans Mono CJK JP").unwrap();
            let font = FtFont::load(crate::font::freetype::FaceSource::File(face), 16,
                LcdMode::Grayscale, LcdFilterMode::Default, None, HintingMode::Light).unwrap();
            let mut sibling = font.sibling_face(true, false, LcdFilterMode::Default, None).unwrap();
            let mut atlas = LcdGlyphAtlas::new(gl, font, 16, None, None,
                LcdMode::Grayscale, LcdFilterMode::Default, None, true, HintingMode::Light).unwrap();
            for size in [16, 15, 18] {
                atlas.resize(size as f32);
                sibling.set_size(size).unwrap();
                let cell = atlas.main_cell().unwrap();
                for ch in ['警', '報', 'の', '。'] {
                    for style in [FontStyle::Bold, FontStyle::BoldItalic] {
                        for x in [0., 0.35, 0.7] {
                            let expected = LcdGlyphAtlas::wide_bold(&mut sibling, ch, style,
                                SubpixelPhase::from_frac(x), size as f32, cell, LcdMode::Grayscale).unwrap();
                            atlas.ensure_glyph_styled(ch, style, x);
                            let g = atlas.get_glyph_styled(ch, x, style).unwrap();
                            assert_eq!(g.advance, size as f32);
                            assert_eq!(atlas.gray_mask(g), expected.bitmap, "{size}px {ch} {style:?} {x}");
                        }
                    }
                }
            }
        });
    }

    #[test]
    fn heavy_emphasis_keeps_openings_and_solid_strokes() {
        let mut pixels = [0, 255, 128, 255, 0];
        adjust_cjk_bold(&mut pixels, 5, LcdMode::Grayscale, true);
        emphasize(&mut pixels);
        assert_eq!(pixels, [0, 255, 64, 255, 0]);
        let mut ramp: Vec<u8> = (0..=255).collect();
        emphasize(&mut ramp);
        assert!(ramp.windows(2).all(|pair| pair[0] <= pair[1]));
        for (source, lifted) in (0u8..=255).zip(ramp) {
            assert!((source..=source.saturating_add(32)).contains(&lifted));
            assert_eq!(source == 0, lifted == 0);
            assert_eq!(source == 255, lifted == 255);
        }
    }

    #[test]
    #[ignore = "requires variable Noto Sans JP and Noto Serif JP"]
    fn named_heavy_japanese_preserves_metrics_and_opens_counters_once() {
        use crate::font::freetype::FaceSource;
        let finder = crate::font::fontconfig::FontFinder::new().unwrap();
        let cell = (10., 15., 20.);
        let same = |a: &FtGlyph, b: &FtGlyph| {
            let metrics = |g: &FtGlyph| (g.bearing_x, g.bearing_y, g.width, g.height, g.advance);
            assert_eq!(metrics(a), metrics(b));
            assert_eq!(a.bitmap, b.bitmap);
        };
        for family in ["Noto Sans JP", "Noto Serif JP"] {
            let bold = finder.find_style(family, true, false).unwrap().load().unwrap();
            // These families list Bold, ExtraBold and Black consecutively.
            for offset in 0..=2 {
                let mut face = bold.clone();
                face.index += offset << 16;
                let mode = LcdMode::Grayscale;
                let mut font = FtFont::load(FaceSource::Memory(face), 16, mode,
                    LcdFilterMode::Default, None, HintingMode::Light).unwrap();
                for size in [13, 14, 16, 18, 19] {
                    font.set_size(size).unwrap();
                    let active = offset > 0 && (14..=18).contains(&size);
                    assert_eq!(font.heavy_grayscale(), active);
                    for phase in [SubpixelPhase::Phase0, SubpixelPhase::Phase1, SubpixelPhase::Phase2] {
                        for ch in ['警', '響', 'ひ', 'ヴ', 'ー', 'A'] {
                            let mut expected = font.rasterize_phased_in_cell(ch, phase, Some(cell)).unwrap();
                            if active && matches!(ch, '警' | '響') {
                                adjust_cjk_bold(&mut expected.bitmap, expected.width as usize, mode, true);
                                let native = LcdGlyphAtlas::wide_bold(&mut font, ch, FontStyle::Bold,
                                    phase, size as f32, cell, mode).unwrap();
                                // Real siblings also receive the Mincho hairline lift.
                                let mut sibling = FtGlyph { bitmap: expected.bitmap.clone(), ..expected };
                                font.support_hairlines(&mut sibling);
                                same(&native, &sibling);
                            }
                            same(&base_glyph(&mut font, ch, phase, Some(cell)).unwrap(), &expected);
                            let slanted = font.rasterize_italic_with_phase(ch, phase).unwrap();
                            for (italic, mut reference) in [(false, expected), (true, slanted)] {
                                if active && ch != 'A' {
                                    emphasize(&mut reference.bitmap);
                                } else if italic {
                                    reference = font.rasterize_bold_italic_with_phase(ch, phase).unwrap();
                                } else {
                                    reference = font.rasterize_bold_with_phase(ch, phase).unwrap();
                                }
                                same(&synthetic_bold(&mut font, ch, phase, Some(cell), italic).unwrap(),
                                    &reference);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn italic_counters_leave_corners_and_sparse_masks_alone() {
        let mut mask = [220; 45];
        mask[15..30].copy_from_slice(&[220, 120, 220, 120, 220, 120, 220, 120, 220, 220, 220, 120, 80, 32, 220]);
        mask[30 + 9..].fill(80);
        let original = mask;
        open_italic_counters(&mut mask, 15);
        assert_eq!(mask, original);
        // A fifth gap with just three higher neighbors enables the pass.
        mask[15 + 9] = 120;
        open_italic_counters(&mut mask, 15);
        assert_eq!(&mask[15..30], &[220, 62, 220, 62, 220, 62, 220, 62, 220, 62, 220, 120, 80, 32, 220]);
    }

    #[test]
    #[ignore = "requires Noto Serif CJK TC Bold"]
    fn compact_italic_han_opens_gaps_without_moving_strokes() {
        use crate::font::freetype::FaceSource;
        let finder = crate::font::fontconfig::FontFinder::new().unwrap();
        let face = finder.find_style("Noto Serif CJK TC", true, false).unwrap();
        let mode = LcdMode::Grayscale;
        let mut font = FtFont::load(FaceSource::File(face), 12, mode,
            LcdFilterMode::Default, None, HintingMode::Light).unwrap();
        for size in [12, 14, 13, 11] {
            font.set_size(size).unwrap();
            let mut opened = false;
            for phase in [SubpixelPhase::Phase2, SubpixelPhase::Phase0, SubpixelPhase::Phase1] {
                for ch in "繁體地鐵讀取一".chars() {
                    let mut before = font.rasterize_italic_with_phase(ch, phase).unwrap();
                    let w = before.width as usize;
                    adjust_cjk_bold(&mut before.bitmap, w, mode, false);
                    let after = LcdGlyphAtlas::wide_bold(&mut font, ch, FontStyle::BoldItalic,
                        phase, size as f32, (8., 13., 18.), mode).unwrap();
                    let metrics = |g: &FtGlyph| (g.width, g.height, g.bearing_x, g.bearing_y, g.advance);
                    assert_eq!(metrics(&after), metrics(&before));
                    if ch == '一' { assert_eq!(after.bitmap, before.bitmap); }
                    for (i, (&a, &b)) in before.bitmap.iter().zip(&after.bitmap).enumerate() {
                        if a == b { continue; }
                        opened = true;
                        assert!(b < a && b >= 48 && a < 255);
                        let src = &before.bitmap;
                        assert!(i % w > 0 && i % w + 1 < w);
                        let neighbors = [src[i - 1], src[i + 1], src[i - w], src[i + w]];
                        assert!(neighbors.iter().filter(|&&v| v > a).count() >= 3);
                    }
                }
            }
            assert_eq!(opened, (12..=13).contains(&size), "{size}px");
        }
    }

    #[test]
    fn cjk_bold_keeps_solid_strokes_and_padding() {
        assert_eq!(cjk_bold_coverage(0), 0);
        assert_eq!(cjk_bold_coverage(128), 96);
        assert_eq!(cjk_bold_coverage(255), 255);
        for a in 1..=255 {
            assert!(cjk_bold_coverage(a - 1) <= cjk_bold_coverage(a));
            assert!((1..=a).contains(&cjk_bold_coverage(a)));
        }
    }

    #[test]
    fn cjk_bold_opens_grayscale_gaps_along_either_axis() {
        for width in [1, 3] {
            for preserve in [false, true] {
                let mut pixels = [255, 128, 255];
                adjust_cjk_bold(&mut pixels, width, LcdMode::Grayscale, preserve);
                assert_eq!(pixels, [255, 45, 255]);
            }
        }
    }

    #[test]
    fn small_bold_han_preserves_hairlines_while_opening_counters() {
        let mut pixels = [0, 115, 115, 0, 0, 255, 128, 255, 0, 115, 115, 0];
        adjust_cjk_bold(&mut pixels, 4, LcdMode::Grayscale, true);
        assert_eq!(pixels, [0, 115, 115, 0, 0, 255, 45, 255, 0, 115, 115, 0]);
    }

    #[test]
    fn cjk_bold_respects_row_edges_and_lcd_channels() {
        let src = [0, 255, 128, 255, 128, 0];
        for mode in [LcdMode::Grayscale, LcdMode::LcdHorizontal, LcdMode::LcdVertical] {
            let mut pixels = src;
            adjust_cjk_bold(&mut pixels, 2, mode, false);
            assert_eq!(pixels, src.map(cjk_bold_coverage));
            if mode != LcdMode::Grayscale {
                let mut pixels = src;
                adjust_cjk_bold(&mut pixels, 2, mode, true);
                assert_eq!(pixels, src.map(cjk_bold_coverage));
            }
        }
        adjust_cjk_bold(&mut [], 0, LcdMode::Grayscale, false);
    }

    #[test]
    fn cjk_placement_preserves_relative_bearings_and_advance() {
        let offset = |ch, left, advance, cell| {
            let glyph = FtGlyph {
                curve_tone: false, bitmap: vec![], width: 0, height: 0, bearing_x: left, bearing_y: 0, advance,
            };
            let placed = place_cjk(glyph, ch, cell, 16);
            assert_eq!(placed.advance, advance);
            placed.bearing_x - left
        };
        for (ch, left) in [('日', 2), ('。', 0), ('「', 9), ('ぁ', 1), ('｜', 7)] {
            assert_eq!(offset(ch, left, 16., 10.), 2);
            assert_eq!(offset(ch, left, 17., 10.), 2);
            assert_eq!(offset(ch, left, 16., 8.), 0);
            assert_eq!(offset(ch, left, 16., 7.), 0);
        }
        for ch in ['A', 'ｱ', '😀', '゙', '─'] {
            assert_eq!(offset(ch, 0, 16., 10.), 0);
        }
        assert_eq!(offset('日', 0, 8., 10.), 0);
        assert_eq!(offset('日', 0, 20., 10.), 0);
        assert_eq!(offset('日', 0, 19., 10.), 1);
    }

    #[test]
    fn hangul_fallback_centers_the_advance_only_on_roomy_grids() {
        for ch in ['가', '한', '힣', 'ㄱ', 'ᄀ', '\u{a960}'] {
            assert_eq!(cjk_offset(ch, 15., 10., 16), 3);
            assert_eq!(cjk_offset(ch, 16., 10., 16), 2);
            assert_eq!(cjk_offset(ch, 15., 8., 16), 0);
            assert_eq!(cjk_offset(ch, 15., 7., 16), 0);
            assert_eq!(cjk_offset(ch, 20., 10., 16), 0);
            assert_eq!(cjk_offset(ch, 0., 10., 16), 0);
        }
        for ch in ['\u{1161}', '\u{11a8}', '\u{ffa1}', '字', '。', 'A'] {
            assert_eq!(cjk_offset(ch, 15., 10., 16), 0);
        }
    }

    #[test]
    fn atlas_preserves_coverage_and_lcd_channels_across_shelves() {
        for (mode, channels) in [
            (LcdMode::Grayscale, 1),
            (LcdMode::LcdHorizontal, 3),
            (LcdMode::LcdVertical, 3),
        ] {
            let format = AtlasFormat::new(mode);
            let mut data = format.empty(4);
            let bitmap: Vec<_> = (0..4 * channels as u8).collect();
            format.write(&mut data, 4, [2, 1, 2, 2], &bitmap);
            assert_eq!(data.len(), 12 * channels);
            assert_eq!(&data[4 * channels..6 * channels], vec![255; 2 * channels]);
            assert_eq!(&data[6 * channels..8 * channels], &bitmap[..2 * channels]);
            assert_eq!(&data[8 * channels..10 * channels], vec![0; 2 * channels]);
            assert_eq!(&data[10 * channels..], &bitmap[2 * channels..]);
        }
    }
}
