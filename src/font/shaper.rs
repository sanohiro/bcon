//! Text shaping
//!
//! Uses rustybuzz for text shaping to detect
//! programming font ligatures (`==`, `->`, `!=`, etc.).
//!
//! Since terminals use fixed-width grids, shaping only affects
//! **glyph selection** (positions are fixed to cell grid).

use super::lcd_atlas::{FontStyle, GlyphInfo, GlyphKey, LcdGlyphAtlas};
use crate::terminal::grid::{Cell, CellAttrs, DisplayRow, Grid};
use log::debug;
use std::collections::HashMap;
use std::str::FromStr;

// Hidden cells and cells with another style split regular shaping runs.
// Treat them as spaces in both the regular-face run and its cache key.
#[inline]
fn regular_char(cell: &Cell) -> char {
    if cell.attrs.intersects(CellAttrs::BOLD | CellAttrs::ITALIC | CellAttrs::HIDDEN | CellAttrs::SIZED_TEXT) {
        ' '
    } else if let [byte] = cell.grapheme.as_bytes() {
        // A one-byte grapheme cannot be a cluster or a custom-drawn symbol.
        char::from(*byte)
    } else {
        let ch = cell.ch();
        // A multi-scalar cell needs its own glyphs and offsets. Keep it out
        // of both ligature runs and their single-scalar cache keys.
        if cell.grapheme.len() != ch.len_utf8() {
            ' '
        } else if crate::cell_ink::is_letter(ch) {
            ch
        } else if super::braille::is_pattern(ch) || super::lcd_atlas::is_box_glyph(ch)
            || (ch >= '\u{e0b0}' && !matches!(ch, '\u{1f000}'..='\u{1faff}') && (crate::drawing::cell_mask::Shape::for_char(ch).is_some()
                || (ch >= '\u{1cc00}' && crate::constants::is_block_element(ch as u32))))
        {
            ' '
        } else {
            ch
        }
    }
}

// Use two spare bits in both row and segment keys to distinguish the
// three native styles. Include adjacent ASCII letters and numbers: a font
// can explicitly suppress a substitution inside an identifier or path.
// The regular shaper still sees a space at every styled position.
const STYLE_MASK: u32 = 3 << 21;

fn cell_key(cell: &Cell, styled: bool) -> u32 {
    // Continuations produce no glyph. Wide CJK scalars always produce the
    // same fallback slot, with the actual character read by the painter.
    // UTF-8 E3..ED spans U+3000..U+D7FF for a single three-byte scalar.
    if cell.width == 0 { return 0; }
    if cell.width == 2 && matches!(cell.grapheme.as_bytes(), [0xe3..=0xed, _, _])
        && !cell.attrs.intersects(CellAttrs::BOLD | CellAttrs::ITALIC | CellAttrs::HIDDEN | CellAttrs::SIZED_TEXT)
    {
        return (2 << 24) | '界' as u32;
    }
    let ch = if !cell.attrs.intersects(CellAttrs::BOLD | CellAttrs::ITALIC) {
        regular_char(cell) as u32
    } else if styled && cell.width == 1 && cell.grapheme.len() == 1
        && cell.grapheme.as_bytes()[0].is_ascii_graphic()
        && !cell.attrs.intersects(CellAttrs::HIDDEN | CellAttrs::SIZED_TEXT | CellAttrs::IS_EMOJI)
    {
        let style = crate::cell_ink::cell_font_style(cell.attrs);
        u32::from(cell.grapheme.as_bytes()[0]) | ((style as u32) << 21)
    } else {
        ' ' as u32
    };
    ch | ((cell.width as u32) << 24)
}

/// Glyph at its original column in the cell's selected face. A zero ID uses character fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShapedGlyph {
    pub glyph_id: u16,
    pub cell_span: u8,
    join_left: bool,
    join_right: bool,
}

/// Some fonts draw one stroke with a glyph per cell, such as the shaft of
/// Fira Code's `->`. Such pieces have equal, opposite overhangs at the
/// shared edge. A blank followed by a multi-cell glyph does not match.
pub(super) fn pieces_join(face: &rustybuzz::Face, left: u32, right: u32) -> bool {
    let bounds = |id| face.glyph_bounding_box(rustybuzz::ttf_parser::GlyphId(id as u16));
    let advance = face.glyph_hor_advance(rustybuzz::ttf_parser::GlyphId(left as u16));
    let (Some(l), Some(r), Some(advance)) = (bounds(left), bounds(right), advance) else { return false };
    let overhang = i32::from(l.x_max) - i32::from(advance);
    overhang > 0 && overhang == -i32::from(r.x_min) && overhang <= i32::from(advance) / 8
}

impl ShapedGlyph {
    pub(crate) fn key(self, style: FontStyle) -> GlyphKey {
        GlyphKey { joined: self.join_left || self.join_right, ..GlyphKey::shaped(style, self.glyph_id) }
    }

    /// Clip the shared edge on a copy. The atlas entry is also usable
    /// elsewhere in the string without its joining neighbor.
    pub(crate) fn placed(self, mut info: GlyphInfo) -> GlyphInfo {
        if self.join_left && info.bearing_x < 0. {
            let pixels = (-info.bearing_x) as u32;
            if pixels < info.width {
                info.bearing_x = 0.;
                info.width -= pixels;
                info.atlas[0] += (pixels * 2) as u16;
                info.atlas[2] -= (pixels * 2) as u16;
            }
        }
        info
    }
}

const RUN_START: u32 = 1 << 23;

type Row = Vec<Option<ShapedGlyph>>;
// The bounded maps compare complete keys even on a hash collision.
// Separate storage lets callers borrow a hit without copying the row.
#[derive(Default)]
struct RowCache {
    index: HashMap<Vec<u32>, usize, foldhash::fast::RandomState>,
    glyphs: Vec<Row>,
}

/// Text shaper
pub struct TextShaper<'a> {
    face_main: rustybuzz::Face<'a>,
    buffer: rustybuzz::UnicodeBuffer,
    // The face and features are fixed for the lifetime of this shaper.
    plans: Vec<(
        rustybuzz::Script,
        rustybuzz::Direction,
        rustybuzz::ShapePlan,
    )>,
    ascii_supported: [Option<bool>; 128],
    row_key: Vec<u32>,
    rows: RowCache,
    segments: HashMap<Vec<u32>, Row, foldhash::fast::RandomState>,
    /// Previous generation of `rows`: a full cache keeps recent rows here
    /// instead of reshaping the whole screen at once.
    old_rows: RowCache,
    style_generation: Option<usize>,
    features: Vec<rustybuzz::Feature>,
    result_buf: Row,
}

impl<'a> TextShaper<'a> {
    /// For test and benchmark faces without a named instance.
    pub fn new(font_data: &'a [u8], index: u32) -> Option<Self> {
        Some(Self::from_face(rustybuzz::Face::from_slice(font_data, index)?))
    }

    pub(crate) fn from_face(face_main: rustybuzz::Face<'a>) -> Self {
        // Enable OTF features: calt, liga, clig
        let features = ["calt", "liga", "clig"]
            .iter()
            .filter_map(|s| rustybuzz::Feature::from_str(s).ok())
            .collect();

        debug!("TextShaper initialized");

        Self {
            face_main,
            buffer: rustybuzz::UnicodeBuffer::new(),
            plans: Vec::new(),
            ascii_supported: [None; 128],
            row_key: Vec::new(),
            rows: Default::default(),
            segments: Default::default(),
            old_rows: Default::default(),
            style_generation: None,
            features,
            result_buf: Vec::with_capacity(256),
        }
    }

    /// Shape one line
    ///
    /// Scans cells in line and shapes consecutive half-width character segments
    /// that exist in main font using rustybuzz. CJK/wide characters pass through without shaping.
    ///
    /// Returns one slot per column, ready for the renderer.
    pub fn shape_line(&mut self, grid: &Grid, row: usize) -> &[Option<ShapedGlyph>] {
        let Some(source) = grid.display_row(row, 0) else { return &[] };
        self.shape_row(source, None, None, &[])
    }

    pub(crate) fn shape_row(
        &mut self,
        source: DisplayRow<'_>,
        cursor: Option<usize>,
        selection: Option<(usize, usize)>,
        matches: &[(usize, usize, usize)],
    ) -> &[Option<ShapedGlyph>] {
        self.shape_render_row(source, cursor, selection, matches, None)
    }

    pub(crate) fn shape_render_row(
        &mut self,
        source: DisplayRow<'_>,
        cursor: Option<usize>,
        selection: Option<(usize, usize)>,
        matches: &[(usize, usize, usize)],
        atlas: Option<&mut LcdGlyphAtlas>,
    ) -> &[Option<ShapedGlyph>] {
        let cols = source.len();
        // An atlas resize resolves native faces again. Their availability
        // and grid compatibility can change with the new pixel size.
        let generation = atlas.as_ref().map(|a| a.style_generation);
        if generation != self.style_generation {
            self.rows = Default::default();
            self.old_rows = Default::default();
            self.segments.clear();
            self.style_generation = generation;
        }
        let mut has_styled = false;
        // Key by text, style and cell widths
        // so moving a line during scrolling or reflow cannot produce a stale hit.
        let cacheable = cols <= 1024;
        self.row_key.clear();
        {
            // Unicode scalars use 21 bits. Pack width in the high byte so the
            // whole row can be hashed as a contiguous slice of integers.
            if let Some(ascii) = source.ascii() {
                self.row_key
                    .extend(ascii.iter().map(|&b| b as u32 | (1 << 24)));
            } else {
                // A spare bit marks a break before this column. Cache by the
                // resulting runs, independent of the actual highlight colors.
                let mut previous: Option<&Cell> = None;
                self.row_key.extend(
                    source.cells().iter().map(|cell| {
                        let key = cell_key(cell, atlas.is_some());
                        has_styled |= key & STYLE_MASK != 0 && (key as u8).is_ascii_punctuation();
                        let split = previous.is_some_and(|p| p.fg != cell.fg || p.attrs != cell.attrs
                            || (p.bg != cell.bg && p.attrs.intersects(
                                CellAttrs::INVERSE | CellAttrs::BOLD | CellAttrs::ITALIC)));
                        previous = Some(cell);
                        if split { key | RUN_START } else { key }
                    }),
                );
            }
            let mut split = |col: usize| {
                if let Some(key) = self.row_key.get_mut(col) {
                    *key |= RUN_START;
                }
            };
            if let Some(col) = cursor {
                split(col);
                split(col + 1);
            }
            if let Some((start, end)) = selection {
                split(start);
                split(end);
            }
            for &(start, end, _) in matches {
                split(start);
                split(end);
            }
        }
        if cacheable {
            if let Some(&index) = self.rows.index.get(&self.row_key) {
                return &self.rows.glyphs[index];
            }
            if let Some((key, index)) = self.old_rows.index.remove_entry(&self.row_key) {
                let shaped = std::mem::take(&mut self.old_rows.glyphs[index]);
                return self.cache_row(key, shaped);
            }
        }
        self.shape_uncached(source, cacheable, atlas.filter(|_| has_styled))
    }

    // Keep plan lookup and glyph fallback out of the row-cache hit path.
    #[inline(never)]
    fn shape_uncached(
        &mut self,
        source: DisplayRow<'_>,
        cacheable: bool,
        atlas: Option<&mut LcdGlyphAtlas>,
    ) -> &[Option<ShapedGlyph>] {
        let cols = source.len();
        self.result_buf.clear();
        self.result_buf.resize(cols, None);
        // The cache key already holds the regular-face scalar and width.
        // Styled operators are shaped separately after the regular pass.
        for col in 0..cols {
            let key = self.row_key[col];
            let ch = if key & STYLE_MASK == 0 {
                char::from_u32(key & 0x1f_ffff).unwrap()
            } else { ' ' };
            self.push_cell(col, ch, (key >> 24) as u8);
        }
        self.flush_segment(cols);
        if let Some(atlas) = atlas {
            self.shape_styled(source, atlas);
        }

        if cacheable {
            let shaped = std::mem::take(&mut self.result_buf);
            return self.cache_row(self.row_key.clone(), shaped);
        }
        &self.result_buf
    }

    fn shape_styled(&mut self, source: DisplayRow<'_>, atlas: &mut LcdGlyphAtlas) {
        let mut end = 0;
        while end < self.row_key.len() {
            let start = end;
            end += 1;
            let style = self.row_key[start] & STYLE_MASK;
            if style == 0 { continue; }
            while end < self.row_key.len()
                && self.row_key[end] & (STYLE_MASK | RUN_START) == style
            {
                end += 1;
            }
            let key = &self.row_key[start..end];
            // Bound work for long borders and repeated punctuation.
            if !(2..=32).contains(&key.len()) || !key.windows(2).any(|pair| {
                (pair[0] as u8).is_ascii_punctuation() && (pair[1] as u8).is_ascii_punctuation()
            }) {
                continue;
            }
            let slots = &mut self.result_buf[start..end];
            if let Some(glyphs) = self.segments.get(key) {
                slots.copy_from_slice(glyphs);
                continue;
            }
            let style = crate::cell_ink::cell_font_style(source.cells()[start].attrs);
            let mut bytes = [0; 32];
            for (byte, &k) in bytes.iter_mut().zip(key) {
                *byte = k as u8;
            }
            if let Some((run, changed, joins)) = atlas.shape_operators(style, &bytes[..key.len()], &self.features) {
                for (i, (slot, info)) in slots.iter_mut().zip(run.glyph_infos()).enumerate() {
                    if changed & (1 << i) == 0 { continue; }
                    *slot = Some(ShapedGlyph {
                        glyph_id: info.glyph_id as u16,
                        cell_span: 1,
                        join_left: joins & (1 << i) != 0,
                        join_right: joins >> i & 2 != 0,
                    });
                }
            }
            if self.segments.len() == 256 {
                self.segments.clear();
            }
            self.segments.insert(key.to_vec(), slots.to_vec());
        }
    }

    #[inline]
    fn push_cell(&mut self, col: usize, ch: char, width: u8) {
        let visible = width != 0 && !matches!(ch, ' ' | '\0');
        if visible && width == 1 && self.supports(ch) {
            if self.row_key.get(col).is_some_and(|key| key & RUN_START != 0) {
                self.flush_segment(col);
            }
            self.buffer.add(ch, col as u32);
        } else {
            self.flush_segment(col);
            if visible {
                self.result_buf[col] = Some(ShapedGlyph {
                    glyph_id: 0,
                    cell_span: width,
                    join_left: false,
                    join_right: false,
                });
            }
        }
    }

    fn supports(&mut self, ch: char) -> bool {
        let lookup = || self.face_main.glyph_index(ch).is_some_and(|id| id.0 != 0);
        if ch.is_ascii() {
            *self.ascii_supported[ch as usize].get_or_insert_with(lookup)
        } else {
            lookup()
        }
    }

    fn cache_row(&mut self, key: Vec<u32>, shaped: Row) -> &[Option<ShapedGlyph>] {
        if self.rows.glyphs.len() >= 256 {
            std::mem::swap(&mut self.rows, &mut self.old_rows);
            self.rows.index.clear();
            self.rows.glyphs.clear();
        }
        let index = self.rows.glyphs.len();
        self.rows.index.insert(key, index);
        self.rows.glyphs.push(shaped);
        &self.rows.glyphs[index]
    }

    fn join_pieces(&mut self, start: usize, end: usize) {
        for col in start + 1..end {
            let pair = [col - 1, col].map(|col| {
                let ch = self.row_key.get(col).and_then(|key| char::from_u32(key & 0x1f_ffff))?;
                self.result_buf[col].filter(|glyph| {
                    ch.is_ascii_punctuation() && glyph.cell_span == 1 && glyph.glyph_id != 0
                        && self.face_main.glyph_index(ch).is_some_and(|id| id.0 != glyph.glyph_id)
                })
            });
            let [Some(left), Some(right)] = pair else { continue };
            if pieces_join(&self.face_main, left.glyph_id.into(), right.glyph_id.into()) {
                self.result_buf[col - 1].as_mut().unwrap().join_right = true;
                self.result_buf[col].as_mut().unwrap().join_left = true;
            }
        }
    }

    fn shape_segment(&mut self) -> rustybuzz::GlyphBuffer {
        let mut buffer = std::mem::take(&mut self.buffer);
        buffer.guess_segment_properties();
        let script = buffer.script();
        let direction = buffer.direction();
        // Language is unset. rustybuzz exposes an unset script as UNKNOWN
        // for runs of digits and punctuation. Preserve None when planning.
        let plan = match self
            .plans
            .iter()
            .position(|p| (p.0, p.1) == (script, direction))
        {
            Some(i) => &self.plans[i].2,
            None => {
                let plan = rustybuzz::ShapePlan::new(
                    &self.face_main,
                    direction,
                    (script != rustybuzz::script::UNKNOWN).then_some(script),
                    None,
                    &self.features,
                );
                if self.plans.len() == 8 {
                    self.plans.clear();
                }
                self.plans.push((script, direction, plan));
                &self.plans.last().unwrap().2
            }
        };
        rustybuzz::shape_with_plan(&self.face_main, plan, buffer)
    }

    fn flush_segment(&mut self, end: usize) {
        if self.buffer.is_empty() {
            return;
        }
        // Each add represents one consecutive single-width cell. The run
        // is shaped in isolation. Only cluster offsets depend on its column.
        let start = end - self.buffer.len();
        let cacheable = end <= self.row_key.len() && end - start <= 32;
        if cacheable {
            if let Some(glyphs) = self.segments.get(&self.row_key[start..end]) {
                self.result_buf[start..end].copy_from_slice(glyphs);
                self.buffer.clear();
                return;
            }
        }
        let glyph_buffer = self.shape_segment();
        let infos = glyph_buffer.glyph_infos();
        let rtl = infos
            .first()
            .zip(infos.last())
            .is_some_and(|(a, b)| a.cluster > b.cluster);
        let mut next = end as u32;
        let mut cell_span = 1;
        for index in 0..infos.len() {
            // Visit clusters in descending column order in either writing direction.
            let i = if rtl { index } else { infos.len() - 1 - index };
            let info = &infos[i];
            let glyph_id = info.glyph_id as u16;
            let cluster = info.cluster;
            if cluster != next {
                cell_span = next.saturating_sub(cluster).clamp(1, u8::MAX as u32) as u8;
                next = cluster;
            }
            // For a shared cluster the renderer uses the last glyph in
            // rustybuzz output order. LTR output is visited backwards here.
            let slot = &mut self.result_buf[cluster as usize];
            if rtl || slot.is_none() {
                *slot = Some(ShapedGlyph {
                    glyph_id,
                    cell_span,
                    join_left: false,
                    join_right: false,
                });
            }
        }
        if !rtl {
            self.join_pieces(start, end);
        }
        if cacheable {
            if self.segments.len() == 256 {
                self.segments.clear();
            }
            self.segments.insert(
                self.row_key[start..end].to_vec(),
                self.result_buf[start..end].to_vec(),
            );
        }
        self.buffer = glyph_buffer.clear();
    }
}

#[test]
#[ignore = "requires a local font or BCON_FONT"]
fn cached_plans_match_fresh_shaping() {
    let data = crate::load_test_font().unwrap();
    let mut shaper = TextShaper::new(&data, 0).unwrap();
    // Force hits, script changes and eviction, including unassigned script runs.
    for text in [
        "ffi",
        "->",
        "abc",
        "123",
        "سلام",
        "שלום",
        "عربي",
        "é",
        "日本語",
        "한국",
        "हिन्दी",
        "Ελλάδα",
        "текст",
        "===",
        "ffi",
        "سلام",
    ] {
        let mut fresh = rustybuzz::UnicodeBuffer::new();
        for (col, ch) in text.chars().enumerate() {
            fresh.add(ch, col as u32);
            shaper.buffer.add(ch, col as u32);
        }
        let expected = rustybuzz::shape(&shaper.face_main, &shaper.features, fresh);
        let actual = shaper.shape_segment();
        let glyphs = |buf: &rustybuzz::GlyphBuffer| {
            buf.glyph_infos()
                .iter()
                .map(|g| (g.cluster, g.glyph_id))
                .collect::<Vec<_>>()
        };
        assert_eq!(glyphs(&actual), glyphs(&expected), "{text}");
        shaper.buffer = actual.clear();
    }
}

#[test]
#[ignore = "requires a local font or BCON_FONT"]
fn cached_segments_match_uncached_at_different_columns() {
    let data = crate::load_test_font().unwrap();
    let mut shaper = TextShaper::new(&data, 0).unwrap();
    for i in 0..650 {
        let mut grid = Grid::new(96, 1);
        for ch in format!(
            "{i} {}ffi => 日本語 שלום == سلام 👩‍💻 -> abc",
            " ".repeat(i % 13)
        )
        .chars()
        {
            grid.put_char(ch);
        }
        let mut reference = TextShaper::new(&data, 0).unwrap();
        // A new shaper has nothing cached.
        let expected = reference.shape_line(&grid, 0);
        assert_eq!(shaper.shape_line(&grid, 0), expected);
        assert_eq!(shaper.shape_line(&grid, 0), expected);
    }
}

#[test]
#[ignore = "requires a local font or BCON_FONT"]
fn bench_shaped_rows() {
    use std::hint::black_box;
    use std::time::Instant;

    let data = crate::load_test_font().unwrap();
    let mut shaper = TextShaper::new(&data, 0).unwrap();
    let rows: Vec<_> = (0..600)
        .map(|i| {
            let mut grid = Grid::new(100, 2);
            for ch in format!("日本語 {i} foo->bar == baz != ffi  => <= === abcde | 1234567890 (:;) 👩‍💻 é سلام  שלום").chars() {
                grid.put_char(ch);
            }
            grid
        })
        .collect();

    let expected = shaper.shape_line(&rows[0], 0).to_vec();
    assert_eq!(expected.len(), 100);
    for col in [0, 2, 4] {
        let wide = expected[col].unwrap();
        assert_eq!((wide.glyph_id, wide.cell_span), (0, 2));
        assert!(expected[col + 1].is_none());
    }
    assert!(expected[6].is_none());
    assert!(expected[7].is_some());

    // Exercise a cache hit, promotion after one generation and a cold miss.
    for count in [32, 300, 600] {
        for grid in &rows[..count] {
            shaper.shape_line(grid, 0);
        }
        assert_eq!(shaper.shape_line(&rows[0], 0), expected);
        let loops = if count == 32 { 300_000 } else { 6_000 };
        let start = Instant::now();
        for grid in rows[..count].iter().cycle().take(loops) {
            black_box(shaper.shape_line(grid, 0));
        }
        eprintln!("{count} rows, {:?} per row", start.elapsed() / loops as u32);
    }
}

#[test]
#[ignore = "requires a local font or BCON_FONT"]
fn styled_cells_split_regular_runs_on_cache_hits() {
    let data = crate::load_test_font().unwrap();
    let mut shaper = TextShaper::new(&data, 0).unwrap();
    for attrs in [CellAttrs::empty(), CellAttrs::BOLD, CellAttrs::ITALIC,
                  CellAttrs::BOLD | CellAttrs::ITALIC, CellAttrs::HIDDEN, CellAttrs::empty()] {
        let mut grid = Grid::new(4, 1);
        grid.put_char('=');
        grid.set_attr(attrs);
        grid.put_char('>');
        grid.reset_attrs();
        grid.put_char('x');
        let mut reference = TextShaper::new(&data, 0).unwrap();
        let expected = reference.shape_line(&grid, 0);
        for _ in 0..2 {
            let actual = shaper.shape_line(&grid, 0);
            assert_eq!(actual, expected);
            if !attrs.is_empty() {
                assert_eq!(actual[0].unwrap().cell_span, 1);
                assert!(actual[1].is_none());
            }
        }
    }
}

#[test]
fn combining_cells_and_generated_shapes_split_single_scalar_runs() {
    let mut grid = Grid::new(8, 1);
    for ch in "xx\u{301}x\u{323}⣿x\u{1fb3c}".chars() {
        grid.put_char(ch);
    }
    assert_eq!(grid.cell(0, 1).grapheme.as_str(), "x\u{301}");
    assert_eq!(grid.cell(0, 2).grapheme.as_str(), "x\u{323}");
    for (col, expected) in "x   x ".chars().enumerate() {
        assert_eq!(regular_char(grid.cell(0, col)), expected);
    }
}

#[test]
#[ignore = "requires a local font or BCON_FONT"]
fn ligature_boundaries_match_individual_glyph_pixels() {
    use super::fontconfig::FontData;
    use super::freetype::{FaceSource, FtFont, HintingMode, LcdFilterMode, LcdMode};
    use crate::terminal::grid::Color;

    let bytes = crate::font::fontconfig::FontBytes::from(crate::load_test_font().unwrap());
    let font = FtFont::load(
        FaceSource::Memory(FontData { bytes: bytes.clone(), index: 0 }),
        20, LcdMode::Grayscale, LcdFilterMode::Default, None, HintingMode::Light,
    ).unwrap();
    let pixels = |row: &[Option<ShapedGlyph>]| row.iter().map(|glyph| {
        glyph.map(|g| font.rasterize_glyph_id(g.glyph_id.into()).unwrap().bitmap)
    }).collect::<Vec<_>>();
    let mut shaper = TextShaper::new(&bytes, 0).unwrap();
    for pair in ["->", "==", "!="] {
        let mut grid = Grid::new(2, 1);
        let mut styled = Grid::new(2, 1);
        let mut expected = Vec::new();
        for ch in pair.chars() {
            grid.put_char(ch);
            styled.put_char(ch);
            styled.set_fg(Color::Indexed(1));
            let mut single = Grid::new(2, 1);
            single.put_char(ch);
            expected.extend(pixels(&shaper.shape_line(&single, 0)[..1]));
        }
        let source = grid.display_row(0, 0).unwrap();
        let normal = pixels(shaper.shape_line(&grid, 0));
        eprintln!("{pair} differs from isolated glyphs: {}", normal != expected);
        assert_eq!(pixels(shaper.shape_row(source, Some(1), None, &[])), expected);
        assert_eq!(pixels(shaper.shape_row(source, None, Some((0, 1)), &[])), expected);
        assert_eq!(pixels(shaper.shape_row(source, None, None, &[(1, 2, 0)])), expected);
        assert_eq!(pixels(shaper.shape_line(&styled, 0)), expected);
        assert_eq!(pixels(shaper.shape_line(&grid, 0)), normal);
    }
}

/// Compare the font's native positions with the fixed-grid renderer's slots.
/// Glyph substitution and metrics vary across font versions.
#[test]
#[ignore = "requires BCON_FONT pointing to a local font"]
fn report_shaping_positions() {
    use super::fontconfig::FontData;
    use super::freetype::{FaceSource, FtFont, HintingMode, LcdFilterMode, LcdMode};
    let path = std::env::var("BCON_FONT").unwrap();
    let bytes = crate::font::fontconfig::FontBytes::from(std::fs::read(&path).unwrap());
    let index = std::env::var("BCON_FONT_INDEX").map_or(0, |s| s.parse().unwrap());
    let data = FontData { bytes, index };
    let font = FtFont::load(
        FaceSource::Memory(data.clone()),
        16, LcdMode::Grayscale, LcdFilterMode::Default, None, HintingMode::Light,
    ).unwrap();
    let mut shaper = TextShaper::from_face(font.shaping_face(&data).unwrap());
    eprintln!("font={path} index={index} units/em={}", shaper.face_main.units_per_em());
    for text in ["->", "=>", "===", "!==", "ffi", "x\u{301}X", "x\u{323}X"] {
        let mut grid = Grid::new(unicode_width::UnicodeWidthStr::width(text), 1);
        let mut column = 0;
        for c in text.chars() {
            grid.put_char(c);
            column += unicode_width::UnicodeWidthChar::width(c).unwrap() as u32;
            shaper.buffer.add(c, column - 1);
        }
        let raw = shaper.shape_segment();
        eprintln!("input={text:?}");
        for (info, pos) in raw.glyph_infos().iter().zip(raw.glyph_positions()) {
            let glyph = font.rasterize_glyph_id(info.glyph_id).unwrap();
            let mut ink = None;
            if glyph.width != 0 {
                for (i, &coverage) in glyph.bitmap.iter().enumerate() {
                    if coverage == 0 { continue; }
                    let x = glyph.bearing_x + (i % glyph.width as usize) as i32;
                    let (lo, hi) = ink.unwrap_or((x, x));
                    ink = Some((lo.min(x), hi.max(x)));
                }
            }
            eprintln!("cluster={} gid={} advance=({}, {}) offset=({}, {}) ink_px={ink:?}",
                info.cluster, info.glyph_id, pos.x_advance, pos.y_advance, pos.x_offset, pos.y_offset);
        }
        let slots = shaper.shape_line(&grid, 0).to_vec();
        eprintln!("grid={slots:?}");
        assert_eq!(slots.len(), column as usize);
        assert_eq!(shaper.shape_line(&grid, 0), slots);
        // Multi-scalar cells take a separate rendering path.
        if text.is_ascii() && raw.glyph_infos().iter().all(|g| g.glyph_id != 0) {
            for info in raw.glyph_infos() {
                let count = raw.glyph_infos().iter().filter(|g| g.cluster == info.cluster).count();
                if count == 1 {
                    assert_eq!(slots[info.cluster as usize].unwrap().glyph_id as u32, info.glyph_id);
                }
            }
        }
        shaper.buffer = raw.clear();
    }
}

#[test]
fn operator_keys_separate_styles_and_exclude_special_cells() {
    let mut cell = Cell { grapheme: ">".into(), ..Cell::empty() };
    let mut keys = Vec::new();
    for attrs in [CellAttrs::empty(), CellAttrs::BOLD, CellAttrs::ITALIC,
                  CellAttrs::BOLD | CellAttrs::ITALIC] {
        cell.attrs = attrs;
        let key = cell_key(&cell, true);
        assert!(!keys.contains(&key));
        assert_eq!(key & RUN_START, 0);
        assert_eq!(key & 0x1fffff, '>' as u32);
        keys.push(key);
    }
    let excluded = |cell: &Cell| assert_eq!(cell_key(cell, true) & STYLE_MASK, 0);
    for flag in [CellAttrs::SIZED_TEXT, CellAttrs::HIDDEN, CellAttrs::IS_EMOJI] {
        cell.attrs = CellAttrs::BOLD | flag;
        excluded(&cell);
    }
    cell.attrs = CellAttrs::BOLD;
    for width in [0, 2] {
        cell.width = width;
        excluded(&cell);
    }
    cell.width = 1;
    for s in ["あ", ">\u{301}", " "] {
        cell.grapheme = s.into();
        excluded(&cell);
    }
}

#[test]
fn wide_fallback_slots_share_keys_but_exclude_hidden_and_combining_cells() {
    let mut cell = Cell { grapheme: "日".into(), width: 2, ..Cell::empty() };
    let fallback = cell_key(&cell, true);
    cell.grapheme = "語".into();
    assert_eq!(cell_key(&cell, true), fallback);
    cell.attrs = CellAttrs::HIDDEN;
    assert_ne!(cell_key(&cell, true), fallback);
    cell.attrs = CellAttrs::empty();
    cell.grapheme = "か\u{3099}".into();
    assert_ne!(cell_key(&cell, true), fallback);
}
