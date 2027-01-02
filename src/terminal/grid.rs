//! Character grid - the core data structure for terminal emulation
//!
//! This module manages the 2D cell array that represents the terminal screen state,
//! including text content, colors, attributes, and cursor position.
//!
//! ## Architecture
//!
//! ```text
//! ┌─────────────────────────────────────────┐
//! │              Scrollback Buffer          │  ← Historical lines (VecDeque)
//! ├─────────────────────────────────────────┤
//! │  ┌───────────────────────────────────┐  │
//! │  │          Primary Screen           │  │  ← Main visible area
//! │  │   (cells: VecDeque<Row>)          │  │
//! │  │                                   │  │
//! │  │  cursor: (row, col)               │  │
//! │  │  scroll_region: (top, bottom)     │  │
//! │  └───────────────────────────────────┘  │
//! │  ┌───────────────────────────────────┐  │
//! │  │       Alternate Screen            │  │  ← For vim/less/etc.
//! │  │   (saved_screen: Option<...>)     │  │
//! │  └───────────────────────────────────┘  │
//! └─────────────────────────────────────────┘
//! ```
//!
//! ## Wide Character Handling
//!
//! East Asian Wide characters (CJK, emoji) occupy 2 cells:
//! - First cell: Contains the character with `width = 2`
//! - Second cell: Continuation cell with `width = 0`, empty grapheme
//!
//! ## Image Support
//!
//! Images (Sixel, Kitty) are stored separately in `image_placements` and
//! rendered on top of text. Each placement tracks position in cell coordinates.

use std::collections::VecDeque;
use std::sync::{Arc, OnceLock};

use bitflags::bitflags;
use smol_str::SmolStr;
use unicode_normalization::UnicodeNormalization;
use unicode_width::UnicodeWidthChar;

use crate::font::emoji::{has_emoji_variation, is_emoji, is_emoji_presentation, is_regional_indicator};

/// Convert char to SmolStr efficiently
/// For ASCII (1 byte), uses inline storage directly
#[inline]
fn char_to_smolstr(ch: char) -> SmolStr {
    let mut buf = [0u8; 4];
    let s = ch.encode_utf8(&mut buf);
    SmolStr::new_inline(s)
}

/// Texts of ASCII cells. Loops over whole runs copy them straight into the
/// cells: building or moving one on the stack stalls on reading back the bytes
/// just written. Using this in `char_to_smolstr` slowed redraws by up to 10%.
static ASCII_TEXT: [SmolStr; 128] = {
    let mut table = [const { SmolStr::new_inline("") }; 128];
    let mut byte = 0;
    while byte < 128 {
        let utf8 = [byte as u8];
        let Ok(text) = std::str::from_utf8(&utf8) else { panic!() };
        std::mem::forget(std::mem::replace(&mut table[byte], SmolStr::new_inline(text)));
        byte += 1;
    }
    table
};

/// Replace the text of a cell. An assignment from `ascii_text` goes through
/// the stack, which costs more than all other work on the cell.
#[inline]
fn set_ascii_text(text: &mut SmolStr, byte: u8) {
    if text.is_heap_allocated() { *text = SmolStr::new_inline(""); }
    // SAFETY: as above, and the replaced text is inline too, so nothing leaks.
    unsafe { std::ptr::copy_nonoverlapping(&ASCII_TEXT[usize::from(byte & 127)], text, 1); }
}

#[test]
fn ascii_text_matches_every_byte() {
    for byte in 0..128 {
        let text = &ASCII_TEXT[usize::from(byte)];
        assert_eq!(text.as_str(), (byte as char).to_string());
        assert!(!text.is_heap_allocated());
        for old in ["", "é", "a text too long to be stored inline"] {
            let mut replaced = SmolStr::new(old);
            set_ascii_text(&mut replaced, byte);
            assert_eq!(&replaced, text);
        }
    }
}

// Collect two slices directly into SmolStr's inline storage when possible.
fn append_scalar(text: &mut SmolStr, ch: char) {
    let mut buf = [0; 4];
    *text = [text.as_str(), ch.encode_utf8(&mut buf)].into_iter().collect();
}

/// `base` and a combining mark in NFC, or None if a cell cannot hold them.
fn with_mark(base: &str, mark: char) -> Option<SmolStr> {
    use unicode_normalization::{char::compose, is_nfc_quick, IsNormalized};
    if base.is_empty() || base.len() + mark.len_utf8() > MAX_GRAPHEME_BYTES { return None; }
    let mut chars = base.chars();
    if let (Some(first), None) = (chars.next(), chars.next()) {
        if let Some(ch) = compose(first, mark) { return Some(char_to_smolstr(ch)); }
    }
    let mut text = SmolStr::new(base);
    append_scalar(&mut text, mark);
    if is_nfc_quick(text.chars()) != IsNormalized::Yes { text = text.nfc().collect(); }
    Some(text)
}

/// Cursor style (DECSCUSR)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorStyle {
    /// Block cursor (default)
    #[default]
    Block,
    /// Underline cursor
    Underline,
    /// Bar (vertical line) cursor
    Bar,
}

/// Hyperlink information (OSC 8)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hyperlink {
    /// Link ID (optional)
    pub id: Option<String>,
    /// URL
    pub url: String,
}

/// Column indexes in compact rows take 16 bits.
const MAX_COLUMNS: usize = u16::MAX as usize;
/// A narrower grid has no place for wide characters, so reflowing to one
/// column would remove them from the whole history.
pub const MIN_COLUMNS: usize = 2;

/// Maximum scrollback lines
const MAX_SCROLLBACK: usize = 10000;
const MAX_GRAPHEME_BYTES: usize = 256;
/// Most image placements one screen keeps. Each new placement scans the
/// list, so an unbounded list lets output stall the pane.
const MAX_IMAGE_PLACEMENTS: usize = 4096;

/// Image placement information
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagePlacement {
    /// Image ID (corresponds to ImageRegistry ID)
    pub id: u32,
    /// Placement row (absolute: cursor_row + scrollback_total at placement time, or screen-relative for DECSDM)
    pub row: u64,
    /// Placement column (grid coordinates)
    pub col: usize,
    /// Occupied cell width
    pub width_cells: usize,
    /// Occupied cell height
    pub height_cells: usize,
    /// Image pixel width
    pub pixel_width: u32,
    /// Image pixel height
    pub pixel_height: u32,
    pub is_sixel: bool,
    /// Named Kitty placements can be exposed again by deleting a higher layer.
    pub named: bool,
    /// Rows permanently clipped by scrolling inside the top/bottom margins.
    pub clipped_top: usize,
    pub clipped_bottom: usize,
    /// Only Sixel DECSDM is anchored to the display.
    pub screen_fixed: bool,
    /// Z-index for layering (negative = below text, positive/zero = above text)
    pub z: i32,
    /// Sub-cell pixel offset X (Kitty X parameter)
    pub offset_x: u32,
    /// Sub-cell pixel offset Y (Kitty Y parameter)
    pub offset_y: u32,
    /// Source rectangle within image (pixels, 0 = full image)
    pub src_x: u32,
    pub src_y: u32,
    pub src_w: u32,
    pub src_h: u32,
    /// Display size the client asked for in cells (c, r; 0 = automatic)
    pub req_cols: u32,
    pub req_rows: u32,
    /// Virtual placement for Unicode placeholder (U+10EEEE). Has no screen
    /// position (row/col are 0), so erase/scroll/overwrite must leave it alone.
    pub is_virtual: bool,
    /// Placement ID (for Unicode placeholder matching)
    pub placement_id: u32,
    /// Parent image ID for relative placement (0 = no parent)
    pub parent_id: u32,
    /// Parent placement ID (0 = any)
    pub parent_placement_id: u32,
    /// Horizontal cell offset from parent
    pub rel_h: i32,
    /// Vertical cell offset from parent
    pub rel_v: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ImageMode {
    Kitty { no_cursor_move: bool, named: bool },
    SixelBelow,
    SixelRight,
    SixelDisplay,
}

impl ImagePlacement {
    /// Screen rows the drawn image touches: a pixel offset pushes it into the
    /// row below its cell height.
    pub fn covered_rows(&self) -> usize {
        self.height_cells + usize::from(self.offset_y > 0)
    }

    /// Keep the source and requested size intact. A scaled image can have
    /// fewer source pixels than rows, so integer source cropping loses data.
    pub fn visible_region(&self, cw: f32, ch: f32) -> (f32, f32, f32, (f32, f32, f32, f32)) {
        let (width, height) = self.draw_size(cw, ch);
        let (u0, v0, u1, v1) = self.uv();
        let offset = self.offset_y as f32;
        if height == 0. || (self.clipped_top == 0 && self.clipped_bottom == 0) {
            return (offset, width, height, (u0, v0, u1, v1));
        }
        let cut = self.clipped_top as f32 * ch;
        let start = (cut - offset).clamp(0., height);
        let end = if self.clipped_bottom == 0 {
            height
        } else {
            (cut + self.height_cells as f32 * ch - offset).clamp(start, height)
        };
        let uv = (u0, v0 + (v1 - v0) * (start / height), u1, v0 + (v1 - v0) * (end / height));
        ((offset - cut).max(0.), width, end - start, uv)
    }

    /// Move a Sixel image whose first row is in the region, or return false
    /// if it leaves the region. Report rows that may need redrawing.
    fn scroll_sixel(&mut self, top: u64, end: u64, n: usize, up: bool, removed: &mut Vec<(u64, usize)>) -> bool {
        if self.row < top || self.row >= end { return true; }
        let n = n as u64;
        let leaves = if up { self.row < top + n } else { self.row + n + self.height_cells as u64 > end };
        if up || leaves { removed.push((self.row, self.covered_rows())); }
        if leaves { return false; }
        self.row = if up { self.row - n } else { self.row + n };
        true
    }

    fn scroll_kitty(&mut self, top: u64, end: u64, n: usize, up: bool) -> bool {
        // A placement crossing a margin stays fixed, even if its first
        // row is inside the scrolling region.
        if self.row < top || self.row + self.height_cells as u64 > end {
            return true;
        }
        let room = if up { self.row - top } else { end - self.row - self.height_cells as u64 };
        let clipped = n.saturating_sub(room as usize);
        if clipped >= self.height_cells {
            return false;
        }
        self.height_cells -= clipped;
        if up {
            self.row -= (n - clipped) as u64;
            self.clipped_top += clipped;
        } else {
            self.row += n as u64;
            self.clipped_bottom += clipped;
        }
        true
    }

    /// The displayed part of the image: the source rectangle (x, y, w, h)
    /// clipped to the image, with w/h of 0 meaning "to the image edge".
    pub fn source_rect(&self) -> (u32, u32, u32, u32) {
        let x = self.src_x.min(self.pixel_width);
        let y = self.src_y.min(self.pixel_height);
        let clip = |req: u32, room: u32| if req == 0 { room } else { req.min(room) };
        (x, y, clip(self.src_w, self.pixel_width - x).max(1), clip(self.src_h, self.pixel_height - y).max(1))
    }

    /// Source rectangle as texture coordinates (u0, v0, u1, v1)
    pub fn uv(&self) -> (f32, f32, f32, f32) {
        let (x, y, w, h) = self.source_rect();
        let (pw, ph) = (self.pixel_width.max(1) as f32, self.pixel_height.max(1) as f32);
        (x as f32 / pw, y as f32 / ph, (x + w) as f32 / pw, (y + h) as f32 / ph)
    }

    /// Drawn size in pixels, as kitty draws it: c and r together stretch
    /// the image over that many cells, one of them alone scales it keeping
    /// the source aspect ratio, and neither shows it at its pixel size.
    pub fn draw_size(&self, cell_w: f32, cell_h: f32) -> (f32, f32) {
        if self.src_x >= self.pixel_width || self.src_y >= self.pixel_height { return (0., 0.); }
        let (_, _, w, h) = self.source_rect();
        let (w, h) = (w as f32, h as f32);
        let across = (self.req_cols as f32 * cell_w - self.offset_x as f32).max(1.);
        let down = (self.req_rows as f32 * cell_h - self.offset_y as f32).max(1.);
        match (self.req_cols, self.req_rows) {
            (0, 0) => (w, h),
            (_, 0) => (across, across * h / w),
            (0, _) => (down * w / h, down),
            _ => (across, down),
        }
    }

    /// Cells (cols, rows) the placement occupies, following kitty's
    /// `update_dest_rect`: the drawn size plus the cell offset, rounded up.
    pub fn cells(&self, cell_w: u32, cell_h: u32) -> (usize, usize) {
        let (cw, ch) = (cell_w.max(1) as f64, cell_h.max(1) as f64);
        let (_, _, w, h) = self.source_rect();
        let (w, h) = (w as f64, h as f64);
        let (ox, oy) = (self.offset_x as f64, self.offset_y as f64);
        let cols = match (self.req_cols, self.req_rows) {
            (0, 0) => ((w + ox) / cw).ceil(),
            (0, r) => ((ch * r as f64 + oy) * w / h / cw).ceil(),
            (c, _) => c as f64,
        };
        let rows = match (self.req_cols, self.req_rows) {
            (0, 0) => ((h + oy) / ch).ceil(),
            (c, 0) => ((cw * c as f64 + ox) * h / w / ch).ceil(),
            (_, r) => r as f64,
        };
        let rows = rows.clamp(1.0, 1e6) as usize;
        (cols.clamp(1.0, 1e6) as usize, rows.saturating_sub(self.clipped_top + self.clipped_bottom).max(1))
    }
}

/// Kitty Graphics Unicode placeholder character
pub const IMAGE_PLACEHOLDER_CHAR: char = '\u{10EEEE}';

/// Diacritical marks used for Unicode placeholder row/col encoding.
/// These are combining characters with class 230 (above) from Unicode 6.0.0.
/// Index in this table = the row/column number. Must be kitty's
/// rowcolumn-diacritics.txt verbatim (sorted; looked up by binary search).
const PLACEHOLDER_DIACRITICS: &[char] = &[
    '\u{0305}', '\u{030D}', '\u{030E}', '\u{0310}', '\u{0312}', '\u{033D}', '\u{033E}',
    '\u{033F}', '\u{0346}', '\u{034A}', '\u{034B}', '\u{034C}', '\u{0350}', '\u{0351}',
    '\u{0352}', '\u{0357}', '\u{035B}', '\u{0363}', '\u{0364}', '\u{0365}', '\u{0366}',
    '\u{0367}', '\u{0368}', '\u{0369}', '\u{036A}', '\u{036B}', '\u{036C}', '\u{036D}',
    '\u{036E}', '\u{036F}', '\u{0483}', '\u{0484}', '\u{0485}', '\u{0486}', '\u{0487}',
    '\u{0592}', '\u{0593}', '\u{0594}', '\u{0595}', '\u{0597}', '\u{0598}', '\u{0599}',
    '\u{059C}', '\u{059D}', '\u{059E}', '\u{059F}', '\u{05A0}', '\u{05A1}', '\u{05A8}',
    '\u{05A9}', '\u{05AB}', '\u{05AC}', '\u{05AF}', '\u{05C4}', '\u{0610}', '\u{0611}',
    '\u{0612}', '\u{0613}', '\u{0614}', '\u{0615}', '\u{0616}', '\u{0617}', '\u{0657}',
    '\u{0658}', '\u{0659}', '\u{065A}', '\u{065B}', '\u{065D}', '\u{065E}', '\u{06D6}',
    '\u{06D7}', '\u{06D8}', '\u{06D9}', '\u{06DA}', '\u{06DB}', '\u{06DC}', '\u{06DF}',
    '\u{06E0}', '\u{06E1}', '\u{06E2}', '\u{06E4}', '\u{06E7}', '\u{06E8}', '\u{06EB}',
    '\u{06EC}', '\u{0730}', '\u{0732}', '\u{0733}', '\u{0735}', '\u{0736}', '\u{073A}',
    '\u{073D}', '\u{073F}', '\u{0740}', '\u{0741}', '\u{0743}', '\u{0745}', '\u{0747}',
    '\u{0749}', '\u{074A}', '\u{07EB}', '\u{07EC}', '\u{07ED}', '\u{07EE}', '\u{07EF}',
    '\u{07F0}', '\u{07F1}', '\u{07F3}', '\u{0816}', '\u{0817}', '\u{0818}', '\u{0819}',
    '\u{081B}', '\u{081C}', '\u{081D}', '\u{081E}', '\u{081F}', '\u{0820}', '\u{0821}',
    '\u{0822}', '\u{0823}', '\u{0825}', '\u{0826}', '\u{0827}', '\u{0829}', '\u{082A}',
    '\u{082B}', '\u{082C}', '\u{082D}', '\u{0951}', '\u{0953}', '\u{0954}', '\u{0F82}',
    '\u{0F83}', '\u{0F86}', '\u{0F87}', '\u{135D}', '\u{135E}', '\u{135F}', '\u{17DD}',
    '\u{193A}', '\u{1A17}', '\u{1A75}', '\u{1A76}', '\u{1A77}', '\u{1A78}', '\u{1A79}',
    '\u{1A7A}', '\u{1A7B}', '\u{1A7C}', '\u{1B6B}', '\u{1B6D}', '\u{1B6E}', '\u{1B6F}',
    '\u{1B70}', '\u{1B71}', '\u{1B72}', '\u{1B73}', '\u{1CD0}', '\u{1CD1}', '\u{1CD2}',
    '\u{1CDA}', '\u{1CDB}', '\u{1CE0}', '\u{1DC0}', '\u{1DC1}', '\u{1DC3}', '\u{1DC4}',
    '\u{1DC5}', '\u{1DC6}', '\u{1DC7}', '\u{1DC8}', '\u{1DC9}', '\u{1DCB}', '\u{1DCC}',
    '\u{1DD1}', '\u{1DD2}', '\u{1DD3}', '\u{1DD4}', '\u{1DD5}', '\u{1DD6}', '\u{1DD7}',
    '\u{1DD8}', '\u{1DD9}', '\u{1DDA}', '\u{1DDB}', '\u{1DDC}', '\u{1DDD}', '\u{1DDE}',
    '\u{1DDF}', '\u{1DE0}', '\u{1DE1}', '\u{1DE2}', '\u{1DE3}', '\u{1DE4}', '\u{1DE5}',
    '\u{1DE6}', '\u{1DFE}', '\u{20D0}', '\u{20D1}', '\u{20D4}', '\u{20D5}', '\u{20D6}',
    '\u{20D7}', '\u{20DB}', '\u{20DC}', '\u{20E1}', '\u{20E7}', '\u{20E9}', '\u{20F0}',
    '\u{2CEF}', '\u{2CF0}', '\u{2CF1}', '\u{2DE0}', '\u{2DE1}', '\u{2DE2}', '\u{2DE3}',
    '\u{2DE4}', '\u{2DE5}', '\u{2DE6}', '\u{2DE7}', '\u{2DE8}', '\u{2DE9}', '\u{2DEA}',
    '\u{2DEB}', '\u{2DEC}', '\u{2DED}', '\u{2DEE}', '\u{2DEF}', '\u{2DF0}', '\u{2DF1}',
    '\u{2DF2}', '\u{2DF3}', '\u{2DF4}', '\u{2DF5}', '\u{2DF6}', '\u{2DF7}', '\u{2DF8}',
    '\u{2DF9}', '\u{2DFA}', '\u{2DFB}', '\u{2DFC}', '\u{2DFD}', '\u{2DFE}', '\u{2DFF}',
    '\u{A66F}', '\u{A67C}', '\u{A67D}', '\u{A6F0}', '\u{A6F1}', '\u{A8E0}', '\u{A8E1}',
    '\u{A8E2}', '\u{A8E3}', '\u{A8E4}', '\u{A8E5}', '\u{A8E6}', '\u{A8E7}', '\u{A8E8}',
    '\u{A8E9}', '\u{A8EA}', '\u{A8EB}', '\u{A8EC}', '\u{A8ED}', '\u{A8EE}', '\u{A8EF}',
    '\u{A8F0}', '\u{A8F1}', '\u{AAB0}', '\u{AAB2}', '\u{AAB3}', '\u{AAB7}', '\u{AAB8}',
    '\u{AABE}', '\u{AABF}', '\u{AAC1}', '\u{FE20}', '\u{FE21}', '\u{FE22}', '\u{FE23}',
    '\u{FE24}', '\u{FE25}', '\u{FE26}', '\u{10A0F}', '\u{10A38}', '\u{1D185}', '\u{1D186}',
    '\u{1D187}', '\u{1D188}', '\u{1D189}', '\u{1D1AA}', '\u{1D1AB}', '\u{1D1AC}', '\u{1D1AD}',
    '\u{1D242}', '\u{1D243}', '\u{1D244}',
];
const _: () = assert!(PLACEHOLDER_DIACRITICS.len() == 297);

#[test]
fn placeholder_diacritics_round_trip() {
    for (index, &mark) in PLACEHOLDER_DIACRITICS.iter().enumerate() {
        assert_eq!(diacritical_to_index(mark), Some(index));
    }
}

/// Decode a diacritical mark to its index in the placeholder table.
/// Returns None if the character is not a recognized placeholder diacritical.
pub fn diacritical_to_index(ch: char) -> Option<usize> {
    PLACEHOLDER_DIACRITICS.binary_search(&ch).ok()
}

/// A Unicode placeholder cell (U+10EEEE) decoded with kitty's rules
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaceholderCell {
    fg: Color,
    underline: Option<Color>,
    /// Image row and column this cell shows
    pub row: u32,
    pub col: u32,
    /// Most significant byte of the image id (third diacritic)
    msb: u32,
}

impl PlaceholderCell {
    /// Decode `cell`. Kitty spec: omitted diacritics are inherited from
    /// `left`, the placeholder cell directly to the left, when it has the
    /// same foreground and underline colors: no diacritics continue its row
    /// at the next column; a row alone continues the column when the rows
    /// match; row and column take the id byte when they follow on directly.
    pub fn decode(cell: &Cell, left: Option<PlaceholderCell>) -> Self {
        let mut marks = [0; 3];
        let mut count = 0;
        for i in cell.grapheme.chars().skip(1).filter_map(diacritical_to_index).take(3) {
            marks[count] = i as u32;
            count += 1;
        }
        let left = left.filter(|l| l.fg == cell.fg && l.underline == cell.underline_color);
        let (row, col, msb) = match (&marks[..count], left) {
            ([], Some(l)) => (l.row, l.col + 1, l.msb),
            ([], None) => (0, 0, 0),
            (&[row], Some(l)) if l.row == row => (row, l.col + 1, l.msb),
            (&[row], _) => (row, 0, 0),
            (&[row, col], Some(l)) if l.row == row && l.col + 1 == col => (row, col, l.msb),
            (&[row, col], _) => (row, col, 0),
            (&[row, col, msb, ..], _) => (row, col, msb),
        };
        Self { fg: cell.fg, underline: cell.underline_color, row, col, msb }
    }

    /// Image id: the foreground color (24-bit or 8-bit) plus the id byte
    pub fn image_id(&self) -> u32 {
        let low = match self.fg {
            Color::Rgb(r, g, b) => u32::from_be_bytes([0, r, g, b]),
            Color::Indexed(i) => i as u32,
            Color::Default => 0,
        };
        low | self.msb << 24
    }

    /// Placement id from the underline color (0 = any placement)
    pub fn placement_id(&self) -> u32 {
        match self.underline {
            Some(Color::Rgb(r, g, b)) => u32::from_be_bytes([0, r, g, b]),
            Some(Color::Indexed(i)) => i as u32,
            _ => 0,
        }
    }
}

/// Where tile (`row`, `col`) of a placeholder box shows its image. Kitty
/// fits the image into the `cols` x `rows` cell box keeping its aspect
/// ratio, centered. Returns the pixel rect within the cell (x, y, w, h) and
/// the texture rect (u0, v0, u1, v1), or None if the image misses the cell.
pub fn placeholder_tile(
    (img_w, img_h): (u32, u32),
    (cols, rows): (u32, u32),
    (row, col): (u32, u32),
    (cell_w, cell_h): (f32, f32),
) -> Option<([f32; 4], [f32; 4])> {
    let (iw, ih) = (img_w.max(1) as f32, img_h.max(1) as f32);
    let (box_w, box_h) = (cols.max(1) as f32 * cell_w, rows.max(1) as f32 * cell_h);
    let scale = (box_w / iw).min(box_h / ih);
    let (dw, dh) = (iw * scale, ih * scale);
    let (ox, oy) = ((box_w - dw) / 2.0, (box_h - dh) / 2.0);
    let (tx, ty) = (col as f32 * cell_w, row as f32 * cell_h);
    let x0 = tx.max(ox);
    let y0 = ty.max(oy);
    let x1 = (tx + cell_w).min(ox + dw);
    let y1 = (ty + cell_h).min(oy + dh);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some((
        [x0 - tx, y0 - ty, x1 - x0, y1 - y0],
        [(x0 - ox) / dw, (y0 - oy) / dh, (x1 - ox) / dw, (y1 - oy) / dh],
    ))
}

/// Text color
#[derive(Debug, Clone, Copy, PartialEq, Hash)]
pub enum Color {
    /// Default color (foreground: white, background: black)
    Default,
    /// 256-color palette index
    Indexed(u8),
    /// True Color (24bit RGB)
    Rgb(u8, u8, u8),
}

impl Color {
    fn bits(self) -> u32 {
        match self {
            Self::Default => 0,
            Self::Indexed(i) => 1 << 24 | u32::from(i),
            Self::Rgb(r, g, b) => u32::from_be_bytes([2, r, g, b]),
        }
    }

}

/// Pre-computed 256-color palette as RGBA (compile-time generated)
/// This avoids runtime computation for every color lookup.
const fn generate_palette() -> [[f32; 4]; 256] {
    let mut palette = [[0.0f32; 4]; 256];

    // Helper to convert u8 RGB to normalized f32 RGBA
    const fn rgb(r: u8, g: u8, b: u8) -> [f32; 4] {
        [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0]
    }

    // Helper for 6x6x6 color cube value
    const fn cube_val(v: u8) -> u8 {
        if v == 0 {
            0
        } else {
            55 + 40 * v
        }
    }

    // Standard 16 colors (ANSI)
    palette[0] = rgb(0, 0, 0); // black
    palette[1] = rgb(205, 0, 0); // red
    palette[2] = rgb(0, 205, 0); // green
    palette[3] = rgb(205, 205, 0); // yellow
    palette[4] = rgb(0, 0, 238); // blue
    palette[5] = rgb(205, 0, 205); // magenta
    palette[6] = rgb(0, 205, 205); // cyan
    palette[7] = rgb(229, 229, 229); // white
    palette[8] = rgb(127, 127, 127); // bright black
    palette[9] = rgb(255, 0, 0); // bright red
    palette[10] = rgb(0, 255, 0); // bright green
    palette[11] = rgb(255, 255, 0); // bright yellow
    palette[12] = rgb(92, 92, 255); // bright blue
    palette[13] = rgb(255, 0, 255); // bright magenta
    palette[14] = rgb(0, 255, 255); // bright cyan
    palette[15] = rgb(255, 255, 255); // bright white

    // 216-color cube (16-231): 6x6x6 RGB values
    let mut i = 16usize;
    while i < 232 {
        let n = (i - 16) as u8;
        let b_val = n % 6;
        let g_val = (n / 6) % 6;
        let r_val = n / 36;
        palette[i] = rgb(cube_val(r_val), cube_val(g_val), cube_val(b_val));
        i += 1;
    }

    // Grayscale (232-255): 24 shades from dark to light
    let mut i = 232usize;
    while i < 256 {
        let v = (8 + 10 * (i - 232)) as u8;
        palette[i] = rgb(v, v, v);
        i += 1;
    }

    palette
}

static PALETTE_256: [[f32; 4]; 256] = generate_palette();

/// Underline style (CSI 4:x m)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum UnderlineStyle {
    #[default]
    None,
    /// Single line (CSI 4 m or CSI 4:1 m)
    Single,
    /// Double line (CSI 4:2 m)
    Double,
    /// Wavy line (CSI 4:3 m) - curly/wavy
    Curly,
    /// Dotted line (CSI 4:4 m)
    Dotted,
    /// Dashed line (CSI 4:5 m)
    Dashed,
}

bitflags! {
    /// Cell character attributes
    #[derive(Debug, Clone, Copy, PartialEq, Default, Hash)]
    pub struct CellAttrs: u16 {
        const BOLD      = 0b0000_0000_0001;
        const DIM       = 0b0000_0000_0010;
        const ITALIC    = 0b0000_0000_0100;
        const UNDERLINE = 0b0000_0000_1000;  // Backward compatible (used with UnderlineStyle)
        const BLINK     = 0b0000_0001_0000;
        const INVERSE   = 0b0000_0010_0000;
        const HIDDEN    = 0b0000_0100_0000;
        const STRIKE    = 0b0000_1000_0000;
        const OVERLINE  = 0b0001_0000_0000;  // Overline (CSI 53 m)
        const PROTECTED = 1 << 11; // DECSCA, independent of SGR
        const IS_EMOJI  = 0b0010_0000_0000;  // Contains emoji (cached for rendering)
        /// Blank padding before a wide character that wrapped to the next
        /// row. It is not text: reflow drops it.
        const WIDE_SPACER = 0b0100_0000_0000;
        const SIZED_TEXT = 1 << 12; // OSC 66 width differs from the natural advance
    }
}

/// Data for one cell
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    /// Grapheme cluster (supports multiple codepoints for emoji ligatures, flags, etc.)
    /// Uses SmolStr for inline storage (no heap allocation for short strings up to 22 bytes)
    pub grapheme: SmolStr,
    pub fg: Color,
    pub bg: Color,
    pub attrs: CellAttrs,
    /// Character width: 1=half-width, 2=full-width(head), 0=full-width(continuation)
    pub width: u8,
    /// Hyperlink (OSC 8)
    pub hyperlink: Option<Arc<Hyperlink>>,
    /// Underline style (CSI 4:x m)
    pub underline_style: UnderlineStyle,
    /// Underline color (CSI 58;2;r;g;b m) - Uses foreground color if None
    pub underline_color: Option<Color>,
}

/// Static space character for default cells
static SPACE: SmolStr = SmolStr::new_inline(" ");

/// Static reference for empty cell
static EMPTY_CELL: OnceLock<Cell> = OnceLock::new();

impl Cell {
    /// Create empty cell
    pub fn empty() -> Cell {
        Cell {
            grapheme: SPACE.clone(),
            fg: Color::Default,
            bg: Color::Default,
            attrs: CellAttrs::empty(),
            width: 1,
            hyperlink: None,
            underline_style: UnderlineStyle::None,
            underline_color: None,
        }
    }

    /// Padding left at the right edge when a wide character wraps
    fn wide_spacer(fg: Color, bg: Color, attrs: CellAttrs) -> Cell {
        Cell { fg, bg, attrs: CellAttrs::WIDE_SPACER | (attrs & CellAttrs::INVERSE), ..Cell::empty() }
    }

    /// Static reference to empty cell
    pub fn empty_ref() -> &'static Cell {
        EMPTY_CELL.get_or_init(|| Cell::empty())
    }

    /// Whether this equals an erased cell with this background.
    #[inline]
    fn is_blank(&self, bg: Color) -> bool {
        self.is_space() && self.bg == bg && self.fg == Color::Default && self.attrs.is_empty() && self.width == 1
            && self.hyperlink.is_none() && self.underline_style == UnderlineStyle::None && self.underline_color.is_none()
    }

    #[inline]
    pub fn is_space(&self) -> bool {
        matches!(self.grapheme.as_bytes(), [b' '])
    }

    /// The style of the cell. The emoji flag belongs to its text.
    #[inline]
    fn pen(&self) -> Pen {
        Pen { fg: self.fg, bg: self.bg, attrs: self.attrs - CellAttrs::IS_EMOJI,
            underline_style: self.underline_style, underline_color: self.underline_color }
    }

    #[inline]
    fn has_pen(&self, pen: &Pen) -> bool {
        self.fg == pen.fg && self.bg == pen.bg && self.attrs - CellAttrs::IS_EMOJI == pen.attrs
            && self.underline_style == pen.underline_style && self.underline_color == pen.underline_color
    }

    #[inline]
    fn set_pen(&mut self, pen: &Pen) {
        self.fg = pen.fg;
        self.bg = pen.bg;
        self.attrs = pen.attrs;
        self.underline_style = pen.underline_style;
        self.underline_color = pen.underline_color;
    }

    /// Backward compatible: returns first character
    #[inline(always)]
    pub fn ch(&self) -> char {
        match self.grapheme.as_bytes() {
            [byte] => char::from(*byte),
            _ => self.grapheme.chars().next().unwrap_or(' '),
        }
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            grapheme: SPACE.clone(),
            fg: Color::Default,
            bg: Color::Default,
            attrs: CellAttrs::empty(),
            width: 1,
            hyperlink: None,
            underline_style: UnderlineStyle::None,
            underline_color: None,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct DisplayRow<'a>(&'a Row, usize);

impl<'a> DisplayRow<'a> {
    pub(super) fn blinking(self) -> bool {
        match self.0.edited_cells() {
            Some(cells) => cells.iter().any(|cell| cell.attrs.contains(CellAttrs::BLINK)),
            None => self.0.spans.iter().any(|span|
                span.pen().is_some_and(|pen| pen.attrs.contains(CellAttrs::BLINK))),
        }
    }

    // Off-screen scans must not populate the viewport's persistent cell cache.
    pub(super) fn temporary_cells(self) -> Option<Vec<Cell>> {
        (self.0.cells.get().is_none() && self.0.rich_end() != 0).then(|| self.0.expand())
    }

    fn new(row: &'a Row) -> Self {
        Self(row, row.cells.get().map_or(row.ascii.len(), Vec::len))
    }

    /// During an alternate-screen resize history still has its old width.
    /// Clip before shaping so ligatures cannot span the right pane edge.
    pub fn clipped(self, cols: usize) -> Self {
        Self(self.0, self.1.min(cols))
    }

    /// Leave out spaces at the end that need neither a glyph nor a line
    /// through or above them. Backgrounds and underlines do not count.
    pub fn without_trailing_blanks(self) -> Self {
        let lines = CellAttrs::OVERLINE | CellAttrs::STRIKE;
        let end = match self.0.edited_cells() {
            Some(cells) => cells[..self.1].iter().rposition(|c| !c.is_space() || c.attrs.intersects(lines)).map_or(0, |i| i + 1),
            None => {
                let ink = self.0.spans.iter().rev().find(|span| !matches!(span,
                    Span::Styled { pen, .. } if !pen.attrs.intersects(lines))).map_or(0, Span::end);
                ink.min(self.1).max(self.0.ascii[..self.1].trim_ascii_end().len())
            }
        };
        Self(self.0, end)
    }

    pub fn ascii(self) -> Option<&'a [u8]> {
        self.0.plain().map(|bytes| &bytes[..self.1])
    }

    /// Styles and links preserve byte offsets. Wrap padding is omitted from search text.
    pub(super) fn search_ascii(self) -> Option<&'a [u8]> {
        if self.0.edited_cells().is_some() || !self.0.spans.iter().all(|span| matches!(span,
            Span::Styled { pen, .. } if !pen.attrs.contains(CellAttrs::WIDE_SPACER)))
        {
            return None;
        }
        Some(&self.0.ascii[..self.1])
    }

    /// The pane clear covers these runs. Compact ASCII cannot contain
    /// hyperlinks or transition glyphs. Dense rows need the cell scan.
    pub fn foreground_only(self) -> bool {
        self.0.edited_cells().is_none() && self.0.links.is_none() && self.0.spans.iter().all(|span| matches!(span,
            Span::Styled { pen, .. } if pen.bg == Color::Default
                && !pen.attrs.contains(CellAttrs::INVERSE)
                && pen.underline_style == UnderlineStyle::None))
    }

    pub fn cells(self) -> &'a [Cell] { &self.0.as_slice()[..self.1] }
    pub fn len(self) -> usize { self.1 }
}

/// Most lines in a fast text stream reach history before they are displayed.
/// Store ASCII bytes with spans for styled runs and Unicode symbols.
/// A slice reader or an overlapping write can request a dense cell array.
/// After materialization only `cells` is authoritative, until the next reset.
#[derive(Default, Clone)]
struct Row {
    prompt: bool,
    bookmark: bool,
    /// Cells at the end of an edited row that are known to be erased, so that
    /// clearing to the end of a line only touches what was written.
    blank_tail: u16,
    ascii: Vec<u8>,
    // Ordered non-overlapping exceptions on a compact line. Destructive
    // edits materialize the line first, including both halves of wide cells.
    spans: Vec<Span>,
    /// Hyperlinks (OSC 8) by column range, in order. Rare enough to box.
    links: Option<Box<Links>>,
    cells: std::cell::OnceCell<Vec<Cell>>,
}

// The common single-link row needs only the outer Box. Keep rows
// without links pointer-sized here, and spill longer lists as needed.
type Links = smallvec::SmallVec<[(u16, u16, Arc<Hyperlink>); 1]>;

#[derive(Clone, Hash)]
enum Span {
    // A double-width BMP scalar fits exactly in its two column bytes.
    // Only span-free columns may be read directly as ASCII.
    Wide { start: u16, end: u16, pen: Pen },
    Styled { start: u16, end: u16, pen: Pen },
    /// Single-width BMP characters from one `narrow_byte` window, such as
    /// Cyrillic text or rules, with any ASCII between them.
    Narrow { start: u16, end: u16, window: u16, pen: Pen },
    /// One emoji or supplementary scalar, repeated to `end`.
    Glyph { start: u16, end: u16, pen: Pen, ch: char, shape: Shape },
    /// Several scalars in the default style.
    Cluster { start: u16, shape: Shape, text: SmolStr },
    Rich { start: u16, shape: Shape, data: Box<(SmolStr, Pen)> },
}
// History keeps one entry per change of style or script.
const _: () = assert!(std::mem::size_of::<Span>() == 32);

bitflags! {
    #[derive(Clone, Copy, PartialEq, Hash)]
    struct Shape: u8 {
        const WIDE = 1;
        const EMOJI = 2;
        /// The continuation cell carries the emoji flag as well.
        const TAIL_EMOJI = 4;
    }
}

impl Shape {
    fn new(width: u8, emoji: bool, tail_emoji: bool) -> Self {
        let mut shape = Self::empty();
        shape.set(Self::WIDE, width == 2);
        shape.set(Self::EMOJI, emoji);
        shape.set(Self::TAIL_EMOJI, tail_emoji);
        shape
    }

    fn width(self) -> usize { 1 + usize::from(self.contains(Self::WIDE)) }
}

/// A grapheme outside the ASCII and plain double-width runs.
struct Symbol {
    start: usize,
    text: SmolStr,
    pen: Pen,
    shape: Shape,
}

impl Span {
    fn start(&self) -> usize {
        usize::from(match self {
            Self::Styled { start, .. } | Self::Wide { start, .. } | Self::Narrow { start, .. } | Self::Glyph { start, .. }
                | Self::Cluster { start, .. } | Self::Rich { start, .. } => *start,
        })
    }

    fn end(&self) -> usize {
        match self {
            Self::Styled { end, .. } | Self::Wide { end, .. } | Self::Narrow { end, .. } | Self::Glyph { end, .. } => usize::from(*end),
            Self::Cluster { start, shape, .. } | Self::Rich { start, shape, .. } => usize::from(*start) + shape.width(),
        }
    }

    fn pen(&self) -> Option<&Pen> {
        match self {
            Self::Styled { pen, .. } | Self::Wide { pen, .. } | Self::Narrow { pen, .. } | Self::Glyph { pen, .. } => Some(pen),
            Self::Cluster { .. } => None,
            Self::Rich { data, .. } => Some(&data.1),
        }
    }
}

#[inline]
pub(super) fn printable_prefix(bytes: &[u8]) -> usize {
    #[cfg(target_arch = "x86_64")]
    if bytes.len() >= 16 {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86-64. The first 16 bytes fit
        // even for an unaligned slice ending at a row boundary.
        let mask = unsafe {
            let data = _mm_loadu_si128(bytes.as_ptr().cast());
            let shifted = _mm_add_epi8(data, _mm_set1_epi8(1));
            _mm_movemask_epi8(_mm_cmpgt_epi8(_mm_set1_epi8(33), shifted))
        };
        if mask != 0 { return mask.trailing_zeros() as usize; }
        if bytes.len() >= 48 && std::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor supports AVX2 and at least 32 bytes remain.
            return 16 + unsafe { printable_avx2(&bytes[16..]) };
        }
        return 16 + printable_words(&bytes[16..]);
    }
    #[cfg(target_arch = "aarch64")]
    if bytes.len() >= 16 && crate::neon::available() {
        // SAFETY: NEON is available. The helper reads only complete blocks.
        let n = unsafe { crate::neon::printable_blocks(bytes) };
        return n + printable_words(&bytes[n..]);
    }
    printable_words(bytes)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn printable_avx2(bytes: &[u8]) -> usize {
    use std::arch::x86_64::*;
    assert!(bytes.len() >= 32);
    let last = bytes.len() - 32;
    let mut pos = 0;
    loop {
        // SAFETY: pos never exceeds len - 32. No alignment is required.
        let data = unsafe { _mm256_loadu_si256(bytes.as_ptr().add(pos).cast()) };
        // Wrapping addition maps printable ASCII to signed 33..=127.
        // DEL becomes -128 and all high bytes land in -127..=0.
        let shifted = _mm256_add_epi8(data, _mm256_set1_epi8(1));
        let stop = _mm256_cmpgt_epi8(_mm256_set1_epi8(33), shifted);
        let mask = _mm256_movemask_epi8(stop);
        if mask != 0 {
            return pos + mask.trailing_zeros() as usize;
        }
        if pos == last { return bytes.len(); }
        // Overlap the last block with bytes already known to be printable.
        pos = (pos + 32).min(last);
    }
}

/// Colored grep output and prompts erase the rest of the row many times.
#[inline]
fn all_spaces(bytes: &[u8]) -> bool {
    let mut blocks = bytes.chunks_exact(16);
    blocks.by_ref().all(|block| u128::from_ne_bytes(block.try_into().unwrap()) == u128::from_ne_bytes([b' '; 16]))
        && blocks.remainder().iter().all(|&b| b == b' ')
}

// With the high bit set, each subtraction stays in its own byte.
#[inline]
fn printable_words(bytes: &[u8]) -> usize {
    const HIGH: u64 = 0x8080_8080_8080_8080;
    let mut pos = 0;
    for word in bytes.chunks_exact(8) {
        let bits = u64::from_le_bytes(word.try_into().unwrap());
        let low = (bits | HIGH) - 0x2020_2020_2020_2020;
        let del = (bits | HIGH) - 0x7f7f_7f7f_7f7f_7f7f;
        let stop = (bits | !low | del) & HIGH;
        if stop != 0 {
            return pos + stop.trailing_zeros() as usize / 8;
        }
        pos += 8;
    }
    bytes[pos..].iter().position(|&b| !matches!(b, b' '..=b'~'))
        .map_or(bytes.len(), |i| pos + i)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
unsafe fn decode_wide(bytes: &[u8], dst: &mut [u8]) -> (usize, u16) {
    use std::arch::x86_64::*;
    let (mut n, mut last) = (0, 0);
    while n * 3 + 16 <= bytes.len() && n * 2 + 8 <= dst.len() {
        // SAFETY: the loop guards a full 16-byte read and an 8-byte write.
        let b = unsafe { _mm_loadu_si128(bytes.as_ptr().add(n * 3).cast()) };
        // Gather four lead bytes into u16 lanes. Place the final continuation
        // byte first in each pair for the multiply-add (low + high * 64).
        let lead = _mm_shuffle_epi8(b, _mm_setr_epi8(0,-1,3,-1,6,-1,9,-1,-1,-1,-1,-1,-1,-1,-1,-1));
        let tails = _mm_shuffle_epi8(b, _mm_setr_epi8(2,1,5,4,8,7,11,10,-1,-1,-1,-1,-1,-1,-1,-1));
        let ok = _mm_cmpeq_epi8(_mm_and_si128(tails, _mm_set1_epi8(-64)), _mm_set1_epi8(-128));
        if _mm_movemask_epi8(ok) & 255 != 255 { break; }
        let mask = _mm_set1_epi16(0x3f3f);
        let pair = _mm_maddubs_epi16(_mm_and_si128(tails,mask),_mm_set1_epi16(0x4001));
        let cps = _mm_or_si128(pair, _mm_slli_epi16(lead,12));
        // Restrict to E0..EF, then ordinary_wide excludes overlong
        // sequences, surrogates and every scalar outside E3..E9.
        let tag = _mm_cmpeq_epi16(_mm_and_si128(lead,_mm_set1_epi16(240)), _mm_set1_epi16(224));
        if _mm_movemask_epi8(tag) & 255 != 255 { break; }
        let values = [_mm_extract_epi16(cps, 0) as u16, _mm_extract_epi16(cps, 1) as u16,
                      _mm_extract_epi16(cps, 2) as u16, _mm_extract_epi16(cps, 3) as u16];
        if !values.iter().copied().all(ordinary_wide) { break; }
        last = values[3];
        // SAFETY: the eight output bytes fit by the loop condition.
        unsafe { _mm_storel_epi64(dst.as_mut_ptr().add(n * 2).cast(), cps); }
        n += 4;
    }
    (n, last)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn decode_wide_avx2(bytes: &[u8], dst: &mut [u8]) -> (usize, u16) {
    use std::arch::x86_64::*;
    let (mut n, mut last) = (0, 0);
    for (input, out) in bytes.chunks_exact(24).zip(dst.chunks_exact_mut(16)) {
        // SAFETY: two overlapping loads cover exactly bytes 0..24.
        let data = unsafe {
            _mm256_loadu2_m128i(input.as_ptr().add(8).cast(), input.as_ptr().cast())
        };
        // Each half has four triples, starting at offsets 0 and 4 respectively.
        // Reverse each triple into a zero-extended 32-bit lane.
        let triples = _mm256_shuffle_epi8(data, _mm256_setr_epi8(
            2, 1, 0, -1, 5, 4, 3, -1, 8, 7, 6, -1, 11, 10, 9, -1,
            6, 5, 4, -1, 9, 8, 7, -1, 12, 11, 10, -1, 15, 14, 13, -1,
        ));
        // Check 1110xxxx 10xxxxxx 10xxxxxx. The range check below restricts
        // the lead to E3..E9, excluding overlong encodings and surrogates.
        let tags = _mm256_and_si256(triples, _mm256_set1_epi32(0xf0c0c0));
        let valid = _mm256_cmpeq_epi32(tags, _mm256_set1_epi32(0xe08080));
        if _mm256_movemask_epi8(valid) != -1 { break; }

        // Combine the payload as low + 64 * middle + 4096 * high.
        let bits = _mm256_and_si256(triples, _mm256_set1_epi32(0x0f3f3f));
        let pairs = _mm256_maddubs_epi16(bits, _mm256_set1_epi32(0x00014001));
        let codes = _mm256_madd_epi16(pairs, _mm256_set1_epi32(0x10000001));
        let cps = _mm_packus_epi32(_mm256_castsi256_si128(codes), _mm256_extracti128_si256::<1>(codes));
        // For each range, (cp - start) wrapping in u16 is at most
        // end - start exactly when cp is inside. Saturate matches to zero.
        let mut outside = _mm_set1_epi16(-1);
        for (start, end) in WIDE_RANGES {
            let offset = _mm_sub_epi16(cps, _mm_set1_epi16(start as i16));
            let excess = _mm_subs_epu16(offset, _mm_set1_epi16((end - start) as i16));
            outside = _mm_min_epu16(outside, excess);
        }
        if _mm_testz_si128(outside, outside) == 0 { break; }
        // SAFETY: out holds eight little-endian u16s. Commit only accepted groups.
        unsafe { _mm_storeu_si128(out.as_mut_ptr().cast(), cps); }
        last = _mm_extract_epi16::<7>(cps) as u16;
        n += 8;
    }
    (n, last)
}

/// The columns of a character that needs no context. Emoji, controls and
/// combining marks have none.
#[inline]
fn text_width(cp: u16) -> Option<(char, usize)> {
    let ch = char::from_u32(cp.into())?;
    let width = match cp {
        // Box drawing, block elements and Braille need no table lookup.
        0x2500..=0x259f | 0x2800..=0x28ff => 1,
        _ if ordinary_wide(cp) => 2,
        _ if is_emoji_presentation(cp.into()) => return None,
        _ => ch.width().filter(|width| (1..=2).contains(width))?,
    };
    Some((ch, width))
}

/// A combining mark that only extends the text of the previous cell.
/// Joiners, selectors and keycaps can also change its width.
fn decode_mark(bytes: &[u8]) -> Option<(char, usize)> {
    let (cp, len) = decode_bmp(bytes)?;
    let ch = char::from_u32(cp.into())?;
    (!matches!(ch, '\u{200d}' | '\u{20e3}' | '\u{fe0e}' | '\u{fe0f}') && ch.width() == Some(0)).then_some((ch, len))
}

/// A character outside the BMP that fills one or two cells on its own, such
/// as a Nerd Font icon or a rare ideograph.
fn decode_astral(bytes: &[u8]) -> Option<(char, usize)> {
    let ch = std::str::from_utf8(bytes.get(..4)?).ok()?.chars().next()?;
    let width = ch.width().filter(|width| (1..=2).contains(width))?;
    (ch.len_utf8() == 4 && !is_emoji_presentation(ch as u32)).then_some((ch, width))
}

/// Graphs mix the whole Braille block, so one window holds all of it.
const BRAILLE: u16 = 0x2800 >> 7;

/// Window and column byte of a non-ASCII character in a `Span::Narrow`.
/// Like SCSU, a window covers 128 characters and leaves ASCII bytes alone.
#[inline]
fn narrow_byte(cp: u16) -> (u16, u8) {
    match cp >> 7 {
        window if window | 1 == BRAILLE | 1 => (BRAILLE, cp as u8),
        window => (window, cp as u8 | 0x80),
    }
}

/// The character a `Span::Narrow` column holds.
#[inline]
fn narrow_char(window: u16, byte: u8) -> char {
    let cp = match byte {
        _ if window == BRAILLE => 0x2800 | u32::from(byte),
        0x80.. => u32::from(window) << 7 | u32::from(byte & 0x7f),
        _ => byte.into(),
    };
    char::from_u32(cp).unwrap()
}

#[test]
fn narrow_windows_round_trip_every_character() {
    for cp in 0x80..=0xffff {
        let Some(ch) = char::from_u32(cp) else { continue };
        let (window, byte) = narrow_byte(cp as u16);
        assert_eq!(narrow_char(window, byte), ch);
        assert!(window == BRAILLE || !byte.is_ascii());
    }
    assert_eq!(narrow_char(narrow_byte('ж' as u16).0, b' '), ' ');
}

/// Decode one complete two- or three-byte UTF-8 sequence.
#[inline]
fn decode_bmp(bytes: &[u8]) -> Option<(u16, usize)> {
    let bits = |b: u8| u16::from(b & 63);
    match *bytes {
        [a @ 0xc2..=0xdf, b @ 0x80..=0xbf, ..] => Some((u16::from(a & 31) << 6 | bits(b), 2)),
        [a @ 0xe0..=0xef, b @ 0x80..=0xbf, c @ 0x80..=0xbf, ..] => {
            let cp = u16::from(a & 15) << 12 | bits(b) << 6 | bits(c);
            // Reject overlong encodings and surrogates.
            (cp >= 0x800 && !(0xd800..=0xdfff).contains(&cp)).then_some((cp, 3))
        }
        _ => None,
    }
}

const WIDE_RANGES: [(u16, u16); 5] = [
    (0x3000, 0x3002), (0x3041, 0x3096), (0x30a1, 0x30ff),
    (0x3400, 0x4dbf), (0x4e00, 0x9fff),
];

fn ordinary_wide(cp: u16) -> bool {
    WIDE_RANGES.iter().any(|&(start, end)| (start..=end).contains(&cp))
}

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
#[test]
fn wide_blocks_leave_unaccepted_groups_untouched() {
    #[cfg(target_arch = "x86_64")]
    let decode = |bytes: &[u8], dst: &mut [u8]| {
        // SAFETY: the test checks AVX2 support before calling this closure.
        unsafe { decode_wide_avx2(bytes, dst) }
    };
    #[cfg(target_arch = "x86_64")]
    if !is_x86_feature_detected!("avx2") { return; }
    #[cfg(target_arch = "aarch64")]
    let decode = |bytes: &[u8], dst: &mut [u8]| {
        // SAFETY: the test checks NEON support before calling this closure.
        unsafe { crate::neon::decode_wide(bytes, dst, ordinary_wide) }
    };
    #[cfg(target_arch = "aarch64")]
    if !crate::neon::available() { return; }

    let text = "日本語の表示と入力を確認します。";
    let expected: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    for capacity in 0..=expected.len() {
        let mut dst = [0xa5; 34];
        let (n, last) = decode(text.as_bytes(), &mut dst[1..1 + capacity]);
        assert_eq!(n, capacity / 16 * 8);
        assert_eq!(last, text.encode_utf16().take(n).last().unwrap_or(0));
        assert_eq!(&dst[1..1 + n * 2], &expected[..n * 2]);
        assert_eq!(dst[0], 0xa5);
        assert!(dst[1 + n * 2..].iter().all(|&b| b == 0xa5));
    }
    for lane in 0..16 {
        let mut bytes = text.as_bytes().to_vec();
        // A well-formed combining mark still belongs to scalar rendering.
        bytes[lane * 3..lane * 3 + 3].copy_from_slice("\u{3099}".as_bytes());
        let mut dst = [0xa5; 32];
        let (n, _) = decode(&bytes, &mut dst);
        assert_eq!(n, lane / 8 * 8);
        assert_eq!(&dst[..n * 2], &expected[..n * 2]);
        assert!(dst[n * 2..].iter().all(|&b| b == 0xa5));
    }
    // Exercise every three-byte BMP scalar against the scalar classifier.
    for cp in 0x800..=0xffff {
        let Some(ch) = char::from_u32(cp) else { continue };
        let mut bytes = *b"........................";
        for triple in bytes.chunks_exact_mut(3) {
            ch.encode_utf8(triple);
        }
        let mut dst = [0xa5; 16];
        if ordinary_wide(cp as u16) {
            assert_eq!(decode(&bytes, &mut dst), (8, cp as u16));
            assert!(dst.chunks_exact(2).all(|v| v == (cp as u16).to_le_bytes()));
        } else {
            assert_eq!(decode(&bytes, &mut dst), (0, 0));
            assert_eq!(dst, [0xa5; 16]);
        }
    }
}

#[test]
fn wide_run_classification_matches_single_char() {
    for cp in (0..=u16::MAX).filter(|&cp| ordinary_wide(cp)) {
        assert_eq!(char::from_u32(cp.into()).unwrap().width(), Some(2));
        assert!(!is_emoji_presentation(cp.into()));
    }
}

impl Row {
    /// The cells if they are the only copy. Cells expanded for reading
    /// leave the bytes and spans valid, and those are faster to test.
    #[inline]
    fn edited_cells(&self) -> Option<&Vec<Cell>> {
        self.cells.get().filter(|_| self.ascii.is_empty())
    }

    /// First column of the erased cells at the end, as far as known.
    fn blank_from(&self) -> usize {
        if self.ascii.is_empty() { return self.cells.get().map_or(0, Vec::len) - usize::from(self.blank_tail); }
        let written = self.ascii.iter().rposition(|&byte| byte != b' ').map_or(0, |last| last + 1);
        written.max(self.rich_end())
    }

    /// Cells to overwrite. Other mutable access forgets the erased end.
    fn edit(&mut self, range: std::ops::Range<usize>) -> &mut [Cell] {
        let blank = self.blank_from().max(range.end);
        let _ = &mut **self;
        self.keep_blank(blank);
        &mut self.cells.get_mut().unwrap()[range]
    }

    /// The cells from `col` on are still erased after an edit.
    fn keep_blank(&mut self, col: usize) {
        self.blank_tail = self.cells.get().map_or(0, |cells| cells.len() - col) as u16;
    }

    /// Erase an edited row from `col` on.
    fn erase_from(&mut self, col: usize, bg: Color) {
        let blank = if bg == Color::Default { self.blank_from() } else { usize::MAX };
        let cells = &mut **self;
        let (len, end) = (cells.len(), blank.min(cells.len()));
        if col < end { erase_cells(&mut cells[col..end], bg); }
        if bg == Color::Default { self.blank_tail = (len - col.min(end)) as u16; }
    }

    /// Hash of everything the renderer draws from this row. The same text
    /// can hash differently after an edit, which only costs a repaint.
    /// Return 0 for blinking text, whose pixels also depend on the time.
    fn drawn_hash(&self, state: &impl std::hash::BuildHasher) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = state.build_hasher();
        match self.edited_cells() {
            Some(cells) => for c in cells {
                if c.attrs.contains(CellAttrs::BLINK) { return 0; }
                let text = c.grapheme.as_bytes();
                let short = if text.len() <= 4 {
                    let mut bytes = [0; 4];
                    bytes[..text.len()].copy_from_slice(text);
                    u32::from_le_bytes(bytes)
                } else {
                    text.hash(&mut h);
                    u32::MAX
                };
                h.write_u64(u64::from(short) | u64::from(c.fg.bits()) << 32);
                h.write_u64(u64::from(c.bg.bits()) | u64::from(c.attrs.bits()) << 32 | u64::from(c.width) << 48
                    | u64::from(c.hyperlink.is_some()) << 56 | (c.underline_style as u64) << 57);
                if let Some(color) = c.underline_color { h.write_u32(color.bits()); }
            },
            None => {
                if DisplayRow::new(self).blinking() { return 0; }
                self.ascii.hash(&mut h);
                self.spans.hash(&mut h);
                for (start, end, _) in self.links.iter().flat_map(|links| links.iter()) { (start, end).hash(&mut h); }
            }
        }
        h.finish().max(1)
    }

    fn has_color_symbols(&self) -> bool {
        match self.edited_cells() {
            // The first two bytes of U+1F000 and later compare above these.
            Some(cells) => cells.iter().any(|c| c.attrs.contains(CellAttrs::IS_EMOJI)
                || c.grapheme.as_bytes().get(..2).is_some_and(|lead| lead >= &[0xf0, 0x9f][..])),
            None => self.spans.iter().any(|s| match s {
                Span::Styled { .. } | Span::Wide { .. } | Span::Narrow { .. } => false,
                Span::Glyph { shape, ch, .. } => shape.contains(Shape::EMOJI) || *ch as u32 >= 0x1f000,
                Span::Cluster { shape, text, .. } => shape.contains(Shape::EMOJI)
                    || text.chars().next().is_some_and(|ch| ch as u32 >= 0x1f000),
                Span::Rich { shape, data, .. } => shape.contains(Shape::EMOJI)
                    || data.0.chars().next().is_some_and(|ch| ch as u32 >= 0x1f000),
            }),
        }
    }

    /// The text of a row without styles, links or other scripts.
    fn plain(&self) -> Option<&[u8]> {
        (self.edited_cells().is_none() && self.spans.is_empty() && self.links.is_none()).then_some(self.ascii.as_slice())
    }

    /// First column after the last span or link.
    #[inline]
    fn rich_end(&self) -> usize {
        let end = self.spans.last().map_or(0, Span::end);
        match &self.links {
            None => end,
            Some(links) => links.last().map_or(end, |l| end.max(usize::from(l.1))),
        }
    }

    /// Blank a compact row from `col` on. Return false if the row needs
    /// its cells, or if `col` would split a wide character.
    fn erase_tail(&mut self, col: usize, bg: Color) -> bool {
        // An expanded copy is disposable while the bytes are present.
        if self.ascii.is_empty() || col > self.ascii.len() { return false; }
        let at = col as u16;
        if self.rich_end() > col {
            let keep = self.spans.partition_point(|span| span.start() < col);
            let split = self.spans[..keep].last().is_some_and(|span| span.end() > col && match span {
                Span::Styled { .. } | Span::Narrow { .. } => false,
                Span::Wide { start, .. } => (at - start) % 2 != 0,
                Span::Glyph { start, shape, .. } => usize::from(at - start) % shape.width() != 0,
                Span::Cluster { .. } | Span::Rich { .. } => true,
            });
            if split { return false; }
            self.spans.truncate(keep);
            if let Some(Span::Styled { end, .. } | Span::Wide { end, .. } | Span::Narrow { end, .. }
                | Span::Glyph { end, .. }) = self.spans.last_mut() {
                *end = at.min(*end);
            }
            if let Some(links) = &mut self.links {
                links.retain(|l| l.0 < at);
                if let Some(last) = links.last_mut() { last.1 = at.min(last.1); }
                if links.is_empty() { self.links = None; }
            }
        }
        self.cells.take();
        self.ascii[col..].fill(b' ');
        self.style(col, self.ascii.len(), &Pen { bg, ..Pen::default() });
        true
    }

    /// Drop cells that were only expanded for reading. Any mutable access
    /// empties `ascii`, which marks the cells as the only copy.
    fn compact(&mut self) {
        if !self.ascii.is_empty() {
            self.cells.take();
        } else if let Some(row) = self.cells.get().and_then(|cells| Self::from_cells(cells)) {
            *self = Self { prompt: self.prompt, bookmark: self.bookmark, ..row };
        }
    }

    // Reading a default character must not expand an entire history row.
    #[inline]
    fn read_cell(&self, col: usize) -> Option<&Cell> {
        if let Some(cells) = self.cells.get() {
            return cells.get(col);
        }
        if col < self.rich_end() {
            return self.as_slice().get(col);
        }
        static ASCII: OnceLock<[Cell; 128]> = OnceLock::new();
        let byte = *self.ascii.get(col)?;
        Some(&ASCII.get_or_init(|| std::array::from_fn(|b| Cell {
            grapheme: char_to_smolstr(b as u8 as char),
            ..Cell::empty()
        }))[byte as usize])
    }

    /// Resize without reflow. Extend only plain background padding, never
    /// the attributes or link of the last printed character.
    fn resize_columns(&mut self, cols: usize) {
        if self.can_append(cols) {
            if let Some(Span::Styled { end, pen, .. }) = self.spans.last_mut() {
                if usize::from(*end) == self.ascii.len() && self.ascii.last() == Some(&b' ')
                    && *pen == (Pen { bg: pen.bg, ..Pen::default() })
                    && self.links.as_ref().and_then(|links| links.last()).is_none_or(|l| usize::from(l.1) < self.ascii.len())
                {
                    *end = cols as u16;
                }
            }
            self.ascii.resize(cols, b' ');
        } else {
            // Cutting a span requires materializing the original row.
            let fill = trailing_fill(self).cloned().unwrap_or_default();
            self.resize(cols, fill);
            if let Some(last) = self.last_mut().filter(|c| c.width == 2) {
                *last = Cell::empty();
            }
        }
    }

    fn blank(cols: usize) -> Self {
        Self { ascii: vec![b' '; cols], ..Self::default() }
    }

    // Reflow works in cells, but keeping that representation in history
    // would permanently expand every line after a single width change.
    fn from_reflow(cells: Vec<Cell>) -> Self {
        Self::from_cells(&cells).unwrap_or_else(|| Self::dense(cells))
    }

    /// The compact form of `cells`, or None if it cannot represent them.
    fn from_cells(cells: &[Cell]) -> Option<Self> {
        let ascii = |c: &Cell| c.width == 1 && c.grapheme.len() == 1 && !c.attrs.contains(CellAttrs::IS_EMOJI);
        let mut row = Self::blank(cells.len());
        let mut col = 0;
        while col < cells.len() {
            let c = &cells[col];
            let pen = c.pen();
            let start = col;
            if ascii(c) {
                loop {
                    row.ascii[col] = cells[col].grapheme.as_bytes()[0];
                    col += 1;
                    if !cells.get(col).is_some_and(|next| ascii(next) && next.hyperlink == c.hyperlink && next.has_pen(&pen)) { break; }
                }
                row.style(start, col, &pen);
            } else {
                let emoji = c.attrs.contains(CellAttrs::IS_EMOJI);
                let mut tail_emoji = false;
                match c.width {
                    1 => {}
                    2 => {
                        let tail = cells.get(col + 1)?;
                        if tail.width != 0 || !tail.grapheme.is_empty() || tail.hyperlink != c.hyperlink || !tail.has_pen(&pen) {
                            return None;
                        }
                        tail_emoji = tail.attrs.contains(CellAttrs::IS_EMOJI);
                    }
                    _ => return None,
                }
                let mut chars = c.grapheme.chars();
                let ch = chars.next()?;
                let single = chars.next().is_none();
                if single && c.width == 2 && !emoji && !tail_emoji && ch.len_utf16() == 1 {
                    row.push_wide(col, ch as u16, &pen);
                } else {
                    let shape = Shape::new(c.width, emoji, tail_emoji);
                    if single { row.push_glyph(col, ch, shape, &pen); }
                    else { row.push_symbol(Symbol { start: col, text: c.grapheme.clone(), pen, shape }); }
                }
                col += usize::from(c.width);
            }
            if let Some(link) = &c.hyperlink { row.link(start, col, link); }
        }
        row.spans.shrink_to_fit();
        Some(row)
    }

    fn dense(cells: Vec<Cell>) -> Self {
        Self { cells: cells.into(), ..Self::default() }
    }

    fn reset(&mut self, cols: usize, bg: Color) {
        self.prompt = false;
        self.bookmark = false;
        // Keep a small number of style changes across reuse, but release
        // larger allocations when output switches back to plain text.
        if self.spans.capacity() > 8 {
            self.spans = Vec::new();
        } else {
            self.spans.clear();
        }
        if self.links.is_some() { self.links = None; }
        self.cells.take();
        if self.ascii.len() == cols {
            self.ascii.fill(b' ');
        } else {
            self.ascii.clear();
            self.ascii.resize(cols, b' ');
        }
        if bg != Pen::default().bg {
            self.style(0, cols, &Pen { bg, ..Pen::default() });
        }
    }

    /// Open the plain background fill at the end of the row for a write at `col`.
    #[inline]
    fn open_fill(&mut self, col: usize) -> Option<Color> {
        if self.cells.get().is_some() { return None; }
        let Some(Span::Styled { start, end, pen }) = self.spans.last_mut() else { return None };
        let bg = pen.bg;
        if usize::from(*end) != self.ascii.len() || usize::from(*end) <= col || usize::from(*start) > col
            || *pen != (Pen { bg, ..Pen::default() }) || self.links.as_ref().is_some_and(|l| l.last().is_some_and(|l| usize::from(l.1) > col))
            || !all_spaces(&self.ascii[col..]) { return None; }
        if usize::from(*start) == col { self.spans.pop(); } else { *end = col as u16; }
        Some(bg)
    }

    #[inline]
    fn close_fill(&mut self, col: usize, fill: Option<Color>) {
        if let Some(bg) = fill { self.style(col, self.ascii.len(), &Pen { bg, ..Pen::default() }); }
    }

    #[inline]
    fn can_append(&self, col: usize) -> bool {
        self.cells.get().is_none() && self.rich_end() <= col
    }

    /// The grapheme ending at `col` if nothing on a compact row follows it.
    fn last_symbol(&self, col: usize) -> Option<Symbol> {
        if self.cells.get().is_some() || self.links.is_some() || !self.can_append(col + 1) { return None; }
        let one = |ch| char_to_smolstr(ch);
        let ascii = |pen: &Pen| Symbol { start: col, text: one(self.ascii[col] as char), pen: pen.clone(), shape: Shape::empty() };
        Some(match self.spans.last().filter(|s| s.end() == col + 1) {
            None => ascii(&Pen::default()),
            Some(Span::Styled { pen, .. }) => ascii(pen),
            Some(Span::Wide { pen, .. }) => {
                let cp = u16::from_le_bytes([self.ascii[col - 1], self.ascii[col]]);
                Symbol { start: col - 1, text: one(char::from_u32(cp.into())?), pen: pen.clone(), shape: Shape::WIDE }
            }
            Some(Span::Narrow { window, pen, .. }) =>
                Symbol { start: col, text: one(narrow_char(*window, self.ascii[col])), pen: pen.clone(), shape: Shape::empty() },
            Some(Span::Glyph { pen, ch, shape, .. }) =>
                Symbol { start: col + 1 - shape.width(), text: one(*ch), pen: pen.clone(), shape: *shape },
            Some(Span::Cluster { start, shape, text }) =>
                Symbol { start: usize::from(*start), text: text.clone(), pen: Pen::default(), shape: *shape },
            Some(Span::Rich { start, shape, data }) =>
                Symbol { start: usize::from(*start), text: data.0.clone(), pen: data.1.clone(), shape: *shape },
        })
    }

    /// Replace the grapheme returned by `last_symbol`.
    fn replace_last_symbol(&mut self, symbol: Symbol) {
        let at = symbol.start as u16;
        if let Some(span) = self.spans.last_mut().filter(|s| s.end() > symbol.start) {
            match span {
                Span::Styled { start, end, .. } | Span::Wide { start, end, .. } | Span::Narrow { start, end, .. }
                    | Span::Glyph { start, end, .. } if *start < at => *end = at,
                _ => { self.spans.pop(); }
            }
        }
        self.ascii[symbol.start..symbol.start + symbol.shape.width()].fill(b' ');
        self.push_symbol(symbol);
    }

    /// Add a combining mark to the character before `col`. Return false if
    /// the row needs its cells for that.
    fn append_mark(&mut self, col: usize, mark: char) -> bool {
        let Some(mut symbol) = col.checked_sub(1).and_then(|last| self.last_symbol(last)) else { return false };
        if let Some(text) = with_mark(&symbol.text, mark) {
            symbol.text = text;
            self.replace_last_symbol(symbol);
        }
        true
    }

    fn push_symbol(&mut self, symbol: Symbol) {
        let Symbol { start, text, pen, shape } = symbol;
        let mut chars = text.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            if shape == Shape::WIDE && ch.len_utf16() == 1 {
                self.push_wide(start, ch as u16, &pen);
            } else {
                self.push_glyph(start, ch, shape, &pen);
            }
        } else {
            self.push_cluster(start, text, shape, &pen);
        }
    }

    #[inline]
    fn push_cluster(&mut self, start: usize, text: SmolStr, shape: Shape, pen: &Pen) {
        let start = start as u16;
        self.spans.push(if *pen == Pen::default() {
            Span::Cluster { start, shape, text }
        } else {
            Span::Rich { start, shape, data: Box::new((text, pen.clone())) }
        });
    }

    #[inline]
    fn push_glyph(&mut self, at: usize, ch: char, shape: Shape, pen: &Pen) {
        if shape.is_empty() && ch.len_utf16() == 1 {
            let (window, byte) = narrow_byte(ch as u16);
            self.ascii[at] = byte;
            self.mark_narrow(at, at + 1, window, pen);
            return;
        }
        let (start, end) = (at as u16, (at + shape.width()) as u16);
        if let Some(Span::Glyph { end: last, pen: prev, ch: same, shape: prev_shape, .. }) = self.spans.last_mut() {
            if *last == start && *same == ch && *prev_shape == shape && prev == pen {
                *last = end;
                return;
            }
        }
        self.spans.push(Span::Glyph { start, end, pen: pen.clone(), ch, shape });
    }

    #[inline]
    fn push_wide(&mut self, col: usize, cp: u16, pen: &Pen) {
        self.ascii[col..col + 2].copy_from_slice(&cp.to_le_bytes());
        self.mark_wide(col, col + 2, pen);
    }

    fn link(&mut self, start: usize, end: usize, link: &Arc<Hyperlink>) {
        let links = self.links.get_or_insert_with(Default::default);
        if let Some((_, last, prev)) = links.last_mut() {
            if usize::from(*last) == start && (Arc::ptr_eq(prev, link) || prev == link) {
                *last = end as u16;
                return;
            }
        }
        links.push((start as u16, end as u16, link.clone()));
    }

    fn write_ascii(&mut self, start: usize, bytes: &[u8], pen: &Pen) {
        let end = start + bytes.len();
        self.ascii[start..end].copy_from_slice(bytes);
        self.style(start, end, pen);
    }

    #[inline]
    fn style(&mut self, start: usize, end: usize, pen: &Pen) {
        if *pen == Pen::default() || start == end {
            return;
        }
        let (start, end) = (start as u16, end as u16);
        if let Some(Span::Styled { end: last, pen: prev, .. }) = self.spans.last_mut() {
            if *last == start && prev == pen {
                *last = end;
                return;
            }
        }
        self.spans.push(Span::Styled { start, end, pen: pen.clone() });
    }

    /// Combine short emoji sequences directly from their UTF-8 bytes. Leave
    /// partial sequences, modifiers and ambiguous boundaries to put_char.
    fn append_emoji(&mut self, start: usize, bytes: &[u8], pen: &Pen, last: &mut char) -> usize {
        // Bound lookahead even for a continuous stream of non-ASCII text.
        let bytes = &bytes[..bytes.len().min(14)];
        let len = if let Some(word) = bytes.first_chunk::<8>() {
            let ascii = !u64::from_le_bytes(*word) & 0x8080_8080_8080_8080;
            if ascii != 0 {
                ascii.trailing_zeros() as usize / 8
            } else {
                8 + bytes[8..].iter().take_while(|b| !b.is_ascii()).count()
            }
        } else {
            bytes.iter().position(u8::is_ascii).unwrap_or(bytes.len())
        };
        let Ok(text) = std::str::from_utf8(&bytes[..len]) else { return 0 };
        let mut chars = text.chars();
        let Some(base) = chars.next() else { return 0 };
        let presentation = is_emoji_presentation(base as u32);
        match (chars.next(), chars.next()) {
            // A preceding RI could instead form a pair with this base.
            (Some(other), None) if is_regional_indicator(base) && is_regional_indicator(other)
                && start > 0 && self.spans.last().is_none_or(|span| span.end() < start) => {}
            _ if is_regional_indicator(base) || matches!(base, '\u{1f3fb}'..='\u{1f3ff}') => return 0,
            (None, None) if presentation => {}
            (Some('\u{fe0f}'), None) if presentation
                || (base.width() == Some(1) && has_emoji_variation(base)) => {}
            (Some('\u{200d}'), Some(other)) if presentation && is_emoji_presentation(other as u32)
                && chars.next().is_none() => {}
            _ => return 0,
        }
        if text.len() == base.len_utf8() {
            self.push_glyph(start, base, Shape::all(), pen);
        } else {
            self.push_cluster(start, SmolStr::new_inline(text), Shape::all(), pen);
        }
        *last = base;
        len
    }

    /// Append complete UTF-8 triples of ordinary double-width characters.
    /// Other scalars (including combining marks) go through put_char.
    fn append_wide(&mut self, start: usize, bytes: &[u8], pen: &Pen, last_char: &mut char) -> usize {
        let mut end = start;
        let mut last = 0;
        #[cfg(target_arch = "x86_64")]
        if bytes.len() >= 24 && self.ascii.len() - start >= 16 && bytes[6] >= 0xe3
            && (0xe3..=0xe9).contains(&bytes[9]) && is_x86_feature_detected!("ssse3") {
            // SAFETY: both decoders check slice bounds and run only on supported CPUs.
            let dst = &mut self.ascii[start..];
            let (n, ch) = if is_x86_feature_detected!("avx2") {
                unsafe { decode_wide_avx2(bytes, dst) }
            } else {
                unsafe { decode_wide(bytes, dst) }
            };
            end += n * 2;
            last = ch;
        }
        #[cfg(target_arch = "aarch64")]
        if bytes.len() >= 24 && self.ascii.len() - start >= 16
            && (0xe3..=0xe9).contains(&bytes[3]) && crate::neon::available() {
            // SAFETY: NEON is available. The decoder bounds each load and store.
            let (n, ch) = unsafe {
                crate::neon::decode_wide(bytes, &mut self.ascii[start..], ordinary_wide)
            };
            end += n * 2;
            last = ch;
        }
        let bytes = &bytes[(end-start)/2*3..];
        for triple in bytes.chunks_exact(3).take((self.ascii.len() - end) / 2) {
            let [a, b, c] = [triple[0], triple[1], triple[2]];
            // E3..E9 cannot encode surrogates or overlong sequences.
            if !(0xe3..=0xe9).contains(&a) || b & 0xc0 != 0x80 || c & 0xc0 != 0x80 {
                break;
            }
            let cp = (u16::from(a & 15) << 12) | (u16::from(b & 63) << 6) | u16::from(c & 63);
            if !ordinary_wide(cp) { break; }
            self.ascii[end..end + 2].copy_from_slice(&cp.to_le_bytes());
            end += 2;
            last = cp;
        }
        if end > start {
            self.mark_wide(start, end, pen);
            *last_char = char::from_u32(last.into()).unwrap();
        }
        (end - start) / 2 * 3
    }

    /// Append other BMP characters that fill one or two cells on their own.
    /// Combining marks, emoji and split sequences go through put_char.
    /// Return the bytes and columns written.
    // Keep the hot wide and emoji arms of the text loop small.
    #[inline(never)]
    fn append_bmp(&mut self, start: usize, bytes: &[u8], pen: &Pen, last: &mut char) -> (usize, usize) {
        let (mut used, mut col) = (0, start);
        // Columns from `run` on are narrow, share `window` and need a span.
        let (mut run, mut window) = (start, 0);
        while let Some((cp, len)) = decode_bmp(&bytes[used..]) {
            let Some((ch, width)) = text_width(cp) else { break };
            // append_emoji looks for a selector after these bases.
            if col + width > self.ascii.len() || (used != 0 && has_emoji_variation(ch)) { break; }
            let (next, byte) = narrow_byte(cp);
            if (width == 2 || next != window) && run != col {
                self.mark_narrow(run, col, window, pen);
                run = col;
            }
            if width == 2 {
                self.push_wide(col, cp, pen);
                run += 2;
            } else {
                self.ascii[col] = byte;
                window = next;
            }
            col += width;
            used += len;
            *last = ch;
        }
        if run != col { self.mark_narrow(run, col, window, pen); }
        (used, col - start)
    }

    /// Append a combining mark or a character outside the BMP. Return the
    /// bytes and columns written.
    #[inline(never)]
    fn append_rare(&mut self, col: usize, bytes: &[u8], pen: &Pen, last: &mut char) -> (usize, usize) {
        if let Some((mark, len)) = decode_mark(bytes) {
            return if self.append_mark(col, mark) { (len, 0) } else { (0, 0) };
        }
        match decode_astral(bytes) {
            Some((ch, width)) if col + width <= self.ascii.len() => {
                self.push_glyph(col, ch, Shape::new(width as u8, false, false), pen);
                *last = ch;
                (4, width)
            }
            _ => (0, 0),
        }
    }

    #[inline]
    fn mark_narrow(&mut self, start: usize, end: usize, window: u16, pen: &Pen) {
        let (start, end) = (start as u16, end as u16);
        if let Some(Span::Narrow { end: last, window: same, pen: prev, .. }) = self.spans.last_mut() {
            // Columns after the last span hold ASCII in the default style.
            // The next word or rule can extend the span across them.
            if *same == window && prev == pen && (*last == start || window != BRAILLE && *pen == Pen::default()) {
                *last = end;
                return;
            }
        }
        self.spans.push(Span::Narrow { start, end, window, pen: pen.clone() });
    }

    fn mark_wide(&mut self, start: usize, end: usize, pen: &Pen) {
        let (start, end) = (start as u16, end as u16);
        if let Some(Span::Wide { end: last, pen: prev, .. }) = self.spans.last_mut() {
            if *last == start && prev == pen {
                *last = end;
                return;
            }
        }
        self.spans.push(Span::Wide { start, end, pen: pen.clone() });
    }

    fn expand(&self) -> Vec<Cell> {
        self.expand_prefix(self.ascii.len())
    }

    fn expand_for_reflow(&self, wrapped: bool) -> Vec<Cell> {
        if wrapped { return self.expand(); }
        // Only plain trailing spaces can be omitted. Keep one after a
        // styled suffix so trailing_fill cannot extend its background.
        let mut end = self.ascii.len();
        let keep = self.rich_end() + 1;
        while end > keep && self.ascii[end - 1] == b' ' { end -= 1; }
        self.expand_prefix(end)
    }

    fn expand_prefix(&self, end: usize) -> Vec<Cell> {
        let mut cells = ascii_cells(&self.ascii[..end]);
        for span in &self.spans {
            let range = span.start()..span.end();
            if let Some(pen) = span.pen().filter(|pen| **pen != Pen::default()) {
                for cell in &mut cells[range.clone()] { cell.set_pen(pen); }
            }
            let mut put = |col: usize, text: SmolStr, shape: Shape| {
                let head = &mut cells[col];
                head.grapheme = text;
                head.width = shape.width() as u8;
                head.attrs.set(CellAttrs::IS_EMOJI, shape.contains(Shape::EMOJI));
                if shape.contains(Shape::WIDE) {
                    let tail = &mut cells[col + 1];
                    tail.grapheme = SmolStr::new_inline("");
                    tail.width = 0;
                    tail.attrs.set(CellAttrs::IS_EMOJI, shape.contains(Shape::TAIL_EMOJI));
                }
            };
            match span {
                Span::Styled { .. } => {}
                Span::Wide { .. } => for col in range.step_by(2) {
                    let cp = u16::from_le_bytes([self.ascii[col], self.ascii[col + 1]]);
                    put(col, char_to_smolstr(char::from_u32(cp.into()).unwrap()), Shape::WIDE);
                },
                Span::Narrow { window, .. } => for col in range {
                    put(col, char_to_smolstr(narrow_char(*window, self.ascii[col])), Shape::empty());
                },
                Span::Glyph { ch, shape, .. } => for col in range.step_by(shape.width()) {
                    put(col, char_to_smolstr(*ch), *shape);
                },
                Span::Cluster { shape, text, .. } => put(range.start, text.clone(), *shape),
                Span::Rich { shape, data, .. } => put(range.start, data.0.clone(), *shape),
            }
        }
        for (start, end, link) in self.links.iter().flat_map(|links| links.iter()) {
            for cell in &mut cells[usize::from(*start)..usize::from(*end)] { cell.hyperlink = Some(link.clone()); }
        }
        cells
    }
}

#[cfg(test)]
impl Row {
    /// The cells without filling the cache.
    fn expand_or_cells(&self) -> Vec<Cell> {
        self.cells.get().cloned().unwrap_or_else(|| self.expand())
    }
}

impl std::ops::Deref for Row {
    type Target = Vec<Cell>;

    fn deref(&self) -> &Self::Target {
        self.cells.get_or_init(|| self.expand())
    }
}

impl std::ops::DerefMut for Row {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.blank_tail = 0;
        if self.cells.get().is_none() {
            self.cells = self.expand().into();
        }
        // The cells may now differ. Keep the buffer, but not as a source.
        self.ascii.clear();
        self.cells.get_mut().unwrap()
    }
}

/// Plain cells with these characters. Columns of other symbols hold bytes
/// above ASCII and become spaces until their span is applied.
// On x86 copying a complete template is faster than separate field
// stores. On ARM keep the smaller table of inline strings.
#[cfg(target_arch = "x86_64")]
fn ascii_cells(bytes: &[u8]) -> Vec<Cell> {
    static PLAIN: std::sync::LazyLock<[Cell; 128]> = std::sync::LazyLock::new(|| {
        std::array::from_fn(|i| Cell {
            grapheme: ASCII_TEXT[i].clone(), width: 1, hyperlink: None,
            fg: Color::Default, bg: Color::Default, attrs: CellAttrs::empty(),
            underline_style: UnderlineStyle::None, underline_color: None,
        })
    });
    let table = &*PLAIN;
    bytes.iter().map(|&byte| {
        let byte = if byte.is_ascii() { byte } else { b' ' };
        // SAFETY: all cells in the table have inline text and no hyperlink.
        unsafe { std::ptr::read(&table[usize::from(byte)]) }
    }).collect()
}

#[cfg(not(target_arch = "x86_64"))]
fn ascii_cells(bytes: &[u8]) -> Vec<Cell> {
    let mut cells: Vec<Cell> = Vec::with_capacity(bytes.len());
    for (slot, &byte) in cells.spare_capacity_mut().iter_mut().zip(bytes) {
        let byte = if byte.is_ascii() { byte } else { b' ' };
        let Cell { grapheme: _, fg, bg, attrs, width, hyperlink, underline_style, underline_color } = Cell::empty();
        let cell = slot.as_mut_ptr();
        // SAFETY: this initializes every field of a cell in the spare
        // capacity. The texts are inline, so a bitwise copy is complete.
        unsafe {
            (&raw mut (*cell).grapheme).copy_from_nonoverlapping(&ASCII_TEXT[usize::from(byte)], 1);
            (&raw mut (*cell).fg).write(fg);
            (&raw mut (*cell).bg).write(bg);
            (&raw mut (*cell).attrs).write(attrs);
            (&raw mut (*cell).width).write(width);
            (&raw mut (*cell).hyperlink).write(hyperlink);
            (&raw mut (*cell).underline_style).write(underline_style);
            (&raw mut (*cell).underline_color).write(underline_color);
        }
    }
    // SAFETY: the loop initialized one cell for each byte.
    unsafe { cells.set_len(bytes.len()); }
    cells
}

#[test]
fn expanded_ascii_matches_plain_cells() {
    let bytes: Vec<_> = (0..=255).collect();
    for (cell, b) in ascii_cells(&bytes).into_iter().zip(bytes) {
        let ch = if b.is_ascii() { char::from(b) } else { ' ' };
        assert_eq!(cell, Cell { grapheme: char_to_smolstr(ch), ..Cell::empty() });
    }
}

/// Blank whole cells in place.
fn erase_cells(cells: &mut [Cell], bg: Color) {
    let pen = Pen { bg, ..Pen::default() };
    for cell in cells {
        set_ascii_text(&mut cell.grapheme, b' ');
        cell.set_pen(&pen);
        cell.width = 1;
        if cell.hyperlink.is_some() { cell.hyperlink = None; }
    }
}

/// Pen state (current drawing attributes)
#[derive(Debug, Clone, PartialEq, Hash)]
struct Pen {
    fg: Color,
    bg: Color,
    attrs: CellAttrs,
    underline_style: UnderlineStyle,
    underline_color: Option<Color>,
}

impl Default for Pen {
    fn default() -> Self {
        Self {
            fg: Color::Default,
            bg: Color::Default,
            attrs: CellAttrs::empty(),
            underline_style: UnderlineStyle::None,
            underline_color: None,
        }
    }
}

/// Character set (SCS - Select Character Set)
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Charset {
    /// ASCII (ESC ( B)
    #[default]
    Ascii,
    /// DEC Special Graphics / Line Drawing (ESC ( 0)
    DecSpecial,
}

/// Map DEC Special Graphics charset (0x60-0x7E → Unicode line drawing)
/// Reference: VT100 User Guide, Table 3-9
fn map_dec_special(ch: char) -> char {
    match ch {
        '_' => ' ',        // Blank
        '`' => '◆',        // Diamond
        'a' => '▒',        // Checkerboard
        'b' => '\u{2409}', // HT symbol
        'c' => '\u{240C}', // FF symbol
        'd' => '\u{240D}', // CR symbol
        'e' => '\u{240A}', // LF symbol
        'f' => '°',        // Degree
        'g' => '±',        // Plus/minus
        'h' => '\u{2424}', // NL symbol
        'i' => '\u{240B}', // VT symbol
        'j' => '┘',        // Lower-right corner
        'k' => '┐',        // Upper-right corner
        'l' => '┌',        // Upper-left corner
        'm' => '└',        // Lower-left corner
        'n' => '┼',        // Crossing lines
        'o' => '⎺',        // Horizontal line - scan 1
        'p' => '⎻',        // Horizontal line - scan 3
        'q' => '─',        // Horizontal line - scan 5
        'r' => '⎼',        // Horizontal line - scan 7
        's' => '⎽',        // Horizontal line - scan 9
        't' => '├',        // Left tee
        'u' => '┤',        // Right tee
        'v' => '┴',        // Bottom tee
        'w' => '┬',        // Top tee
        'x' => '│',        // Vertical bar
        'y' => '≤',        // Less-than-or-equal
        'z' => '≥',        // Greater-than-or-equal
        '{' => 'π',        // Pi
        '|' => '≠',        // Not-equal
        '}' => '£',        // UK pound
        '~' => '·',        // Centered dot
        _ => ch,
    }
}

/// Saved cursor state for DECSC (ESC 7) / DECRC (ESC 8)
/// Per VT220 spec, saves: position, pen, charset, origin mode, auto-wrap
#[derive(Debug, Clone)]
struct SavedCursor {
    cols: usize,
    row: usize,
    col: usize,
    pen: Pen,
    charset_g0: Charset,
    charset_g1: Charset,
    active_charset: u8,
    origin_mode: bool,
    auto_wrap: bool,
}

// ========== Sub-structures for Grid ==========

/// Terminal mode flags (DECSET/DECRST)
#[derive(Debug, Clone, Default)]
pub struct TerminalModes {
    /// Cursor visibility flag (DECTCEM, ?25)
    pub cursor_visible: bool,
    /// Auto-wrap mode (DECAWM, ?7)
    pub auto_wrap: bool,
    /// Application cursor keys mode (DECCKM, ?1)
    pub application_cursor_keys: bool,
    pub application_keypad: bool,
    pub auto_repeat: bool,
    pub delete_sends_del: bool,
    pub backarrow_sends_bs: bool,
    /// Bracketed paste mode (?2004)
    pub bracketed_paste: bool,
    /// Mouse mode (?9=X10, ?1000=normal, ?1002=button, ?1003=all events)
    pub mouse_mode: MouseMode,
    /// SGR mouse mode (?1006) - extended coordinate format
    pub mouse_sgr: bool,
    /// SGR mouse pixel mode (?1016) - pixel coordinates
    pub mouse_sgr_pixels: bool,
    /// Focus event reporting flag (?1004)
    pub send_focus_events: bool,
    /// Synchronized Update mode (?2026)
    pub synchronized_update: bool,
    pub reverse_wrap: bool,
    pub theme_updates: bool,
    pub follow_output: bool,
    pub inhibit_input_follow: bool,
    pub alternate_scroll: bool,
    pub visibility_updates: bool,
    pub size_updates: bool,
    /// Origin mode (DECOM, ?6) - cursor addressing relative to scroll region
    pub origin_mode: bool,
    /// Insert/Replace mode (IRM, CSI 4 h/l)
    pub insert_mode: bool,
    /// Reverse video mode (DECSCNM, ?5) - swap fg/bg for entire screen
    pub reverse_video: bool,
    /// Sixel display mode (DECSDM, ?80): sixel images go to the top-left
    /// corner, without scrolling or moving the cursor
    pub sixel_display_mode: bool,
    /// Sixel cursor to the right of the image (?8452)
    pub sixel_cursor_right: bool,
    /// Line feed/new line mode (LNM, CSI 20 h): LF, VT and FF also return
    pub linefeed_newline: bool,
    pub mouse_utf8: bool,
    /// URXVT mouse encoding (?1015)
    pub mouse_urxvt: bool,
}

impl TerminalModes {
    pub fn new() -> Self {
        Self {
            cursor_visible: true,
            auto_wrap: true,
            auto_repeat: true,
            ..Default::default()
        }
    }
}

/// Cursor appearance state
#[derive(Debug, Clone, Default)]
pub struct CursorAppearance {
    /// Cursor style (DECSCUSR)
    pub style: CursorStyle,
    /// Cursor blink flag
    pub blink: bool,
}

/// What moves the cursor of a shell to a click in its command line
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PromptClick {
    Arrows,
    /// The shell takes an SGR mouse press (`click_events`), with rows
    /// counted from the screen or from the prompt
    Event { relative: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub struct FinishedCommand {
    pub command: String,
    pub time: std::time::Duration,
    pub exit_code: Option<i32>,
}

/// Shell integration state (OSC 133)
#[derive(Debug, Clone, Default)]
pub struct ShellState {
    /// How the prompt on screen takes clicks, until its command starts
    pub(super) click: Option<PromptClick>,
    /// Where the prompt ended (OSC 133 B)
    pub(super) input: Option<(u64, usize)>,
    /// Command line and start time of the running command
    pub(super) running: Option<(String, std::time::Instant)>,
    /// Commands that ran long enough to report, until the main loop takes them
    pub finished: Vec<FinishedCommand>,
    /// Absolute row and column of OSC 133 C and D, with an exclusive end.
    pub(super) output: [Option<(u64, usize)>; 2],
    pub(super) pending_prompt: Option<(u64, usize)>,
    // Prompt, OSC 133 C and exclusive D. Reflow remaps all three together.
    pub(super) commands: VecDeque<[(u64, usize); 3]>,
}

/// Keyboard protocol state
#[derive(Debug, Clone, Default)]
pub struct KeyboardState {
    /// modifyOtherKeys level (0=disabled, 1=partial, 2=full)
    pub modify_other_keys: u8,
    /// Kitty keyboard protocol flags (current)
    /// Bit 0: Report ambiguous keys in CSI u format
    /// Bit 1: Report event type (press/repeat/release)
    /// Bit 2: Report alternate keys
    /// Bit 3: Report all keys in CSI u format
    /// Bit 4: Report associated text
    pub kitty_flags: u32,
    /// Kitty keyboard protocol stack (for nested push/pop)
    /// Max depth: 256 (per Kitty spec)
    pub kitty_stack: Vec<u32>,
    // Only physical presses delivered past the IME can have a matching release.
    reported_keys: std::collections::HashSet<u32>,
}

/// Input modes from before a program changed them
#[derive(Debug)]
pub(super) struct InputModes {
    mouse: (MouseMode, [bool; 4]),
    focus_events: bool,
    modify_other_keys: u8,
    kitty: (u32, Vec<u32>),
    alternate_screen: bool,
}

impl KeyboardState {
    pub fn note_press(&mut self, code: u32) {
        if self.kitty_flags & 2 != 0 {
            self.reported_keys.insert(code);
        } else {
            self.reported_keys.remove(&code);
        }
    }

    pub fn take_release(&mut self, code: u32) -> bool {
        self.reported_keys.remove(&code) && self.kitty_flags & 2 != 0
    }

    /// Push current flags onto stack and set new flags
    pub fn kitty_push(&mut self, flags: u32) {
        // Stack limit per Kitty spec
        const MAX_STACK_DEPTH: usize = 256;
        // A full stack drops its oldest entry (spec)
        if self.kitty_stack.len() >= MAX_STACK_DEPTH {
            self.kitty_stack.remove(0);
        }
        self.kitty_stack.push(self.kitty_flags);
        self.kitty_flags = flags;
    }

    /// Pop flags from stack (restore previous state)
    /// If count is 0, pop one entry
    /// If count > 0, pop that many entries
    pub fn kitty_pop(&mut self, count: u16) {
        let n = if count == 0 { 1 } else { count as usize };
        for _ in 0..n {
            if let Some(flags) = self.kitty_stack.pop() {
                self.kitty_flags = flags;
            } else {
                // Stack empty, reset to default
                self.kitty_flags = 0;
                break;
            }
        }
    }
}

type Rgb = (u8, u8, u8);
pub(super) type PaletteSnapshot = (DynamicColors, [Option<Rgb>; 256]);

#[derive(Debug, Clone, Copy)]
pub struct DefaultColors {
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor: Rgb,
    pub selection_bg: Rgb,
}

impl DefaultColors {
    pub fn new(fg: (f32, f32, f32), bg: (f32, f32, f32), cursor: (f32, f32, f32)) -> Self {
        let rgb = |(r, g, b): (f32, f32, f32)| {
            ((r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8)
        };
        Self { fg: rgb(fg), bg: rgb(bg), cursor: rgb(cursor), selection_bg: rgb(bg) }
    }
}

/// Dynamic colors (OSC 10/11/12)
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DynamicColors {
    /// OSC 10 foreground color (RGB, None = use default)
    pub fg: Option<(u8, u8, u8)>,
    /// OSC 11 background color (RGB, None = use default)
    pub bg: Option<(u8, u8, u8)>,
    /// OSC 12 cursor color (RGB, None = use default)
    pub cursor: Option<(u8, u8, u8)>,
    pub selection_bg: Option<Rgb>,
    pub selection_fg: Option<Rgb>,
}

/// Character grid
pub struct Grid {
    // ===== Core display state =====
    /// Cell array (row-major)
    cells: VecDeque<Row>,
    /// Number of columns
    cols: usize,
    /// Number of rows
    rows: usize,
    /// Cursor row (0-indexed)
    pub cursor_row: usize,
    /// Cursor column (0-indexed)
    pub cursor_col: usize,
    /// Current pen state
    pen: Pen,
    sgr_stack: Vec<(u32, Pen)>,
    sgr_overflow: usize,
    /// Scrollback history (oldest at front, newest at back)
    scrollback: VecDeque<Row>,
    /// Scrollback wrapped flags (true = line continues to the next)
    scrollback_wrapped: VecDeque<bool>,
    /// Maximum scrollback lines
    pub max_scrollback: usize,
    /// Last printed character for REP. NUL means nothing has been printed.
    last_char: char,
    /// Top of scroll region (0-indexed)
    scroll_top: usize,
    /// Bottom of scroll region (0-indexed, inclusive)
    scroll_bottom: usize,
    /// Cursor position right after a ZWJ was joined to the previous cell;
    /// the next character continues the sequence only from there
    zwj_cursor: Option<(usize, usize)>,
    /// Alternate screen buffer (?1049)
    alternate_screen: Option<AlternateScreen>,
    /// Bell notification flag (reset after drawing)
    pub bell_triggered: bool,
    /// Current hyperlink (OSC 8)
    pub current_hyperlink: Option<Arc<Hyperlink>>,
    /// Reopen a repeated OSC 8 link without keeping its URL alive.
    pub(super) last_hyperlink: std::sync::Weak<Hyperlink>,
    /// Image placement list
    pub image_placements: Vec<ImagePlacement>,
    pub(super) palette_changed: bool,
    pub(super) placement_added: bool,
    /// Latest font metrics, also used when restoring a saved main screen.
    pub(super) image_cell_size: Option<(u32, u32)>,
    /// Cumulative number of lines scrolled off the top (for absolute image positioning)
    scrollback_total: u64,

    // ===== Character set state (SCS) =====
    /// G0 character set
    charset_g0: Charset,
    /// G1 character set
    charset_g1: Charset,
    /// Active character set: 0 = G0, 1 = G1
    active_charset: u8,

    // ===== Tab stops =====
    /// Custom tab stop positions (true = tab stop at this column)
    tab_stops: Vec<bool>,

    // ===== DEC saved cursor (ESC 7/8) =====
    /// Saved cursor state (DECSC/DECRC) - separate from SCOSC (CSI s/u)
    saved_dec_cursor: Option<SavedCursor>,
    inactive_alt_cursor: Option<SavedCursor>,

    // ===== Window title (OSC 0/2) =====
    /// Window title (stored for tmux/status line queries)
    pub window_title: Option<String>,
    /// Titles saved by XTWINOPS 22, restored by 23
    pub title_stack: Vec<Option<String>>,

    // ===== Custom 256-color palette (OSC 4) =====
    /// Custom color palette overrides (None = use default)
    pub(super) custom_palette: [Option<Rgb>; 256],
    pub(super) pointers: [Vec<super::pointer_shape::PointerShape>; 2],
    pub(super) color_stack: VecDeque<PaletteSnapshot>,
    // xterm numbered entries survive a pop. Kitty's OSC stack consumes entries.
    pub(super) xterm_palettes: Vec<Option<PaletteSnapshot>>,
    pub(super) palette_depth: usize,
    pub(super) attribute_extent: u16,

    // ===== Grouped state =====
    /// Terminal mode flags
    pub modes: TerminalModes,
    /// Last coordinates and button/modifier code in the current mouse protocol.
    pub(super) last_motion_report: std::cell::Cell<Option<(usize, usize, u8)>>,
    pub(super) visible: bool,
    pub(super) saved_modes: Vec<(u16, bool)>,
    /// DECSET 1070 defaults to private registers. Only shared mode needs storage.
    pub(super) sixel_registers: Option<super::sixel::Registers>,
    pub(super) just_reset: bool,
    /// The parser is between characters and control sequences.
    pub(super) vt_ground: bool,
    pub(crate) frame_complete: bool,
    // Changes held back when a synchronized update spans PTY batches.
    sync_pending: bool,
    // Cursor of the last complete frame while a synchronized update runs.
    sync_cursor: Option<(usize, usize, bool)>,
    pub(crate) sync_deadline: Option<std::time::Instant>,
    /// PTY commands since the start of this read batch could change visible content or UI.
    pub(crate) output_changed: bool,
    /// Rows scrolled outside history since the last draw. A single region
    /// scroll dirties the entire region even when just one row moved.
    pub(crate) region_scrolled: usize,
    /// Cursor appearance
    pub cursor: CursorAppearance,
    /// Shell integration
    pub shell: ShellState,
    /// The program in front reads single keys and redraws its own input line
    pub(super) line_editor: bool,
    /// Modes before the first one turned on in this output batch
    pub(super) modes_before: Option<InputModes>,
    /// Shortest command to report when it finishes
    pub report_commands: Option<std::time::Duration>,
    /// Keyboard protocol
    pub keyboard: KeyboardState,
    /// Dynamic colors
    pub colors: DynamicColors,
    pub default_colors: DefaultColors,
    /// Per-row wrapped flag (true = line wraps to next row, no explicit newline)
    wrapped_lines: VecDeque<bool>,
    /// Row buffer pool for scrollback reuse (reduces allocations)
    row_pool: Vec<Row>,
    /// Dirty row flags (true = row needs redraw)
    dirty_rows: Vec<bool>,
    /// Dirty rows whose only damage is an edit of their text.
    only_edited: Vec<bool>,
    /// Hash of the content on the display by row, or 0 if unknown.
    drawn: Vec<u64>,
    /// Hashes that become `drawn` when the current frame is finished.
    drawing: Vec<u64>,
    /// Frames to draw without comparing rows after most of them changed.
    skip_pause: u8,
    row_hasher: foldhash::fast::RandomState,
    /// Rows whose drawn ink reached into a neighbor, by screen position.
    overhang: Vec<std::cell::Cell<bool>>,
    // Image damage still invalidates the GL grid, but need not invalidate
    // the separate terminal plane. Text damage wins until frame completion.
    text_dirty: bool,
    pub scroll_on_input: bool,
    pub cell_baseline: u32,
    pub(super) follow_output_pending: bool,
    /// Earliest absolute row edited during this PTY batch, independent of paint damage.
    pub(super) edited_from: u64,
    // The last viewport checked and found to contain no blinking text.
    pub(super) no_blink_at: Option<usize>,
    // Some only after a reusable frame. Until the renderer copies it,
    // every shifted row must still appear dirty to ordinary consumers.
    pending_scroll: Option<usize>,
    /// All rows dirty flag (optimization for full screen updates)
    all_dirty: bool,
    /// Every row needs drawing only because the view moved over history.
    view_moved: bool,
    /// Custom ANSI 16 colors palette (from config)
    ansi_palette: Option<[[f32; 4]; 16]>,
}

/// Mouse tracking mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseMode {
    /// Mouse tracking disabled
    #[default]
    None,
    /// X10 mode (?9) - primary button presses only
    X10,
    /// Normal tracking (?1000) - presses and releases
    Normal,
    /// Button event mode (?1002) - press/release/drag
    ButtonEvent,
    /// Any event mode (?1003) - includes movement
    AnyEvent,
}

/// Alternate screen buffer
struct AlternateScreen {
    saved_dec_cursor: Option<SavedCursor>,
    cols: usize,
    rows: usize,
    cells: VecDeque<Row>,
    wrapped_lines: VecDeque<bool>,
    cursor_row: usize,
    cursor_col: usize,
    pen: Pen,
    scroll_top: usize,
    scroll_bottom: usize,
    // Additional state saved/restored with Mode 1049
    charset_g0: Charset,
    charset_g1: Charset,
    active_charset: u8,
    modes_snapshot: ModeSnapshot,
    /// Main screen image placements (virtual ones stay active on both)
    image_placements: Vec<ImagePlacement>,
    /// Main screen Kitty keyboard flags and stack: each screen has its own
    keyboard: (u32, Vec<u32>),
}

/// Snapshot of mode flags for alternate screen save/restore
#[derive(Debug, Clone)]
struct ModeSnapshot {
    origin_mode: bool,
    insert_mode: bool,
    reverse_video: bool,
    auto_wrap: bool,
}

impl Grid {
    /// Create grid with specified size
    pub fn new(cols: usize, rows: usize) -> Self {
        Self::with_scrollback(cols, rows, MAX_SCROLLBACK)
    }

    /// Create grid with specified size and scrollback limit
    pub fn with_scrollback(cols: usize, rows: usize, max_scrollback: usize) -> Self {
        let cols = cols.clamp(MIN_COLUMNS, MAX_COLUMNS);
        let rows = rows.max(1);
        // Initialize default tab stops at every 8th column
        let mut tab_stops = vec![false; cols];
        Self::default_tab_stops(&mut tab_stops);

        Self {
            cells: vec![Row::blank(cols); rows].into(),
            cols,
            rows,
            cursor_row: 0,
            cursor_col: 0,
            pen: Pen::default(),
            sgr_stack: Vec::new(),
            sgr_overflow: 0,
            scrollback: VecDeque::new(),
            scrollback_wrapped: VecDeque::new(),
            max_scrollback,
            last_char: '\0',
            scroll_top: 0,
            scroll_bottom: rows - 1,
            zwj_cursor: None,
            alternate_screen: None,
            bell_triggered: false,
            current_hyperlink: None,
            last_hyperlink: std::sync::Weak::new(),
            image_placements: Vec::new(),
            palette_changed: true,
            placement_added: true,
            image_cell_size: None,
            scrollback_total: 0,
            charset_g0: Charset::Ascii,
            charset_g1: Charset::Ascii,
            active_charset: 0,
            tab_stops,
            saved_dec_cursor: None,
            inactive_alt_cursor: None,
            window_title: None,
            title_stack: Vec::new(),
            custom_palette: [None; 256],
            pointers: Default::default(),
            color_stack: VecDeque::new(),
            xterm_palettes: Vec::new(),
            palette_depth: 0,
            attribute_extent: 0,
            modes: TerminalModes::new(),
            last_motion_report: Default::default(),
            visible: true,
            saved_modes: Vec::new(),
            sixel_registers: None,
            just_reset: false,
            vt_ground: true,
            frame_complete: false,
            sync_pending: false,
            sync_cursor: None,
            output_changed: true,
            region_scrolled: 0,
            sync_deadline: None,
            cursor: CursorAppearance::default(),
            shell: ShellState::default(),
            line_editor: false,
            modes_before: None,
            report_commands: None,
            keyboard: KeyboardState::default(),
            colors: DynamicColors::default(),
            default_colors: DefaultColors { fg: (255, 255, 255), bg: (0, 0, 0), cursor: (255, 255, 255), selection_bg: (0, 0, 0) },
            wrapped_lines: vec![false; rows].into(),
            row_pool: Vec::new(),
            pending_scroll: None,
            dirty_rows: vec![true; rows], // All rows dirty initially
            only_edited: Vec::new(),
            drawn: Vec::new(),
            drawing: Vec::new(),
            skip_pause: 0,
            row_hasher: Default::default(),
            overhang: Vec::new(),
            all_dirty: true,
            view_moved: false,
            text_dirty: true,
            scroll_on_input: true,
            cell_baseline: 0,
            follow_output_pending: false,
            edited_from: u64::MAX,
            no_blink_at: None,
            ansi_palette: None,
        }
    }

    /// Set custom ANSI 16 colors palette
    pub fn reset(&mut self) {
        let palette = self.ansi_palette;
        let default_colors = self.default_colors;
        let (scroll_on_input, baseline) = (self.scroll_on_input, self.cell_baseline);
        let visible = self.visible;
        let (report_commands, image_cell_size) = (self.report_commands, self.image_cell_size);
        *self = Self::with_scrollback(self.cols, self.rows, self.max_scrollback);
        self.scroll_on_input = scroll_on_input;
        self.cell_baseline = baseline;
        self.visible = visible;
        self.report_commands = report_commands;
        self.image_cell_size = image_cell_size;
        self.ansi_palette = palette;
        self.default_colors = default_colors;
        self.edited_from = 0;
        self.just_reset = true;
    }

    /// Preserve a paint request that cannot be presented in this update.
    pub(crate) fn defer_sync_redraw(&mut self) {
        self.sync_pending |= self.modes.synchronized_update;
    }

    pub fn set_synchronized_update(&mut self, enable: bool) {
        if self.modes.synchronized_update && !enable {
            self.output_changed |= std::mem::take(&mut self.sync_pending);
            self.frame_complete |= self.output_changed;
        }
        self.modes.synchronized_update = enable;
        if enable {
            let cursor = self.shown_cursor();
            self.sync_cursor = Some(cursor);
            self.sync_deadline.get_or_insert_with(|| {
                std::time::Instant::now() + std::time::Duration::from_millis(500)
            });
        } else {
            self.sync_cursor = None;
            self.sync_deadline = None;
        }
    }

    /// Row, column and visibility of the cursor to draw. Another pane can
    /// request a frame in the middle of a synchronized update.
    pub fn shown_cursor(&self) -> (usize, usize, bool) {
        let (row, col, visible) = self.sync_cursor.filter(|_| self.modes.synchronized_update)
            .unwrap_or((self.cursor_row, self.cursor_col, self.modes.cursor_visible));
        // Pending wrap stores the insertion point one past the last cell.
        (row.min(self.rows.saturating_sub(1)), col.min(self.cols.saturating_sub(1)), visible)
    }

    /// A block drawn on a continuation must repaint the entire wide glyph.
    /// Keep the logical cursor and the IME caret at their actual positions.
    pub fn block_cursor_col(&self, row: usize, col: usize) -> usize {
        if col > 0 && self.cell(row, col).width == 0 && self.cell(row, col - 1).width == 2 {
            col - 1
        } else {
            col
        }
    }

    pub fn expire_synchronized_update(&mut self) -> bool {
        if self
            .sync_deadline
            .is_some_and(|when| std::time::Instant::now() >= when)
        {
            self.set_synchronized_update(false);
            return self.frame_complete;
        }
        false
    }

    pub fn mark_blinking_rows(&mut self) -> bool {
        let mut found = false;
        for row in 0..self.rows {
            if DisplayRow::new(&self.cells[row]).blinking() {
                self.mark_dirty(row);
                found = true;
            }
        }
        found
    }

    pub fn visibility_report(&self) -> &'static [u8] {
        if self.visible { b"\x1b[?999;1n" } else { b"\x1b[?999;2n" }
    }

    /// Classify the pane background, ignoring transient reverse video.
    pub fn theme_report(&self) -> &'static [u8] {
        let (r, g, b) = self.colors.bg.unwrap_or(self.default_colors.bg);
        if 299 * r as u32 + 587 * g as u32 + 114 * b as u32 >= 128000 {
            b"\x1b[?997;2n"
        } else {
            b"\x1b[?997;1n"
        }
    }

    pub fn size_report(&self, width: u32, height: u32) -> String {
        format!("\x1b[48;{};{};{};{}t", self.rows, self.cols,
            self.rows * height as usize, self.cols * width as usize)
    }

    /// Resolve this pane's default cell colors for both clearing and drawing.
    pub fn display_colors(&self) -> ((f32, f32, f32), (f32, f32, f32)) {
        let normalize = |(r, g, b): Rgb| (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
        let fg = normalize(self.colors.fg.unwrap_or(self.default_colors.fg));
        let bg = normalize(self.colors.bg.unwrap_or(self.default_colors.bg));
        if self.reverse_video() {
            (bg, fg)
        } else {
            (fg, bg)
        }
    }

    pub fn set_ansi_palette(&mut self, palette: [[f32; 4]; 16]) {
        self.ansi_palette = Some(palette);
        self.palette_changed = true;
    }

    /// Convert Color to RGBA using custom palette for indexed colors
    pub fn color_to_rgba(&self, color: &Color, is_foreground: bool) -> [f32; 4] {
        match color {
            Color::Default => {
                if is_foreground {
                    [1.0, 1.0, 1.0, 1.0] // white
                } else {
                    [0.0, 0.0, 0.0, 0.0] // transparent
                }
            }
            Color::Indexed(idx) => {
                // Check OSC 4 custom palette first
                if let Some((r, g, b)) = self.custom_palette[*idx as usize] {
                    return [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0];
                }
                // Use config palette for colors 0-15
                if *idx < 16 {
                    if let Some(ref palette) = self.ansi_palette {
                        return palette[*idx as usize];
                    }
                }
                // Fallback to default palette
                PALETTE_256[*idx as usize]
            }
            Color::Rgb(r, g, b) => [*r as f32 / 255.0, *g as f32 / 255.0, *b as f32 / 255.0, 1.0],
        }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Cumulative scroll count for absolute image positioning
    pub fn scrollback_total(&self) -> u64 {
        self.scrollback_total
    }

    // ========== Dirty row tracking ==========

    #[inline]
    fn invalidate_text(&mut self) {
        self.text_dirty = true;
        self.no_blink_at = None;
    }

    /// Mark a row as dirty (needs redraw)
    #[inline]
    pub fn mark_dirty(&mut self, row: usize) {
        if row < self.rows {
            self.invalidate_text();
            self.dirty_rows[row] = true;
            if let Some(only) = self.only_edited.get_mut(row) { *only = false; }
        }
    }

    // Painting the cursor, selection or a blink must not invalidate searches.
    #[inline]
    fn note_edit(&mut self, row: usize) {
        // A single PTY read can contain edits on both sides of a mode change.
        self.follow_output_pending |= self.modes.follow_output;
        self.edited_from = self.edited_from.min(self.scrollback_total + row as u64);
    }

    #[inline]
    fn mark_edited(&mut self, row: usize) {
        self.note_edit(row);
        if row >= self.rows { return; }
        self.invalidate_text();
        if !std::mem::replace(&mut self.dirty_rows[row], true) {
            if let Some(only) = self.only_edited.get_mut(row) { *only = true; }
        }
    }

    /// Mark all rows as dirty
    #[inline]
    pub fn mark_all_dirty(&mut self) {
        self.invalidate_text();
        self.mark_images_dirty();
    }

    #[inline]
    pub fn text_dirty(&self) -> bool {
        self.text_dirty
    }

    /// Request a full redraw on the composited path, preserving any
    /// independent damage to the terminal layer.
    #[inline]
    pub fn mark_images_dirty(&mut self) {
        self.pending_scroll = None;
        self.all_dirty = true;
        self.view_moved = false;
        self.dirty_rows.fill(true);
    }

    /// The view moved over history. Rows that changed stay marked, so that
    /// the renderer can tell whether it may move the pixels as well.
    pub fn mark_view_moved(&mut self) {
        if self.pending_scroll.unwrap_or(0) > 0 || (self.all_dirty && !self.view_moved) {
            return self.mark_all_dirty();
        }
        self.invalidate_text();
        self.pending_scroll = None;
        self.all_dirty = true;
        self.view_moved = true;
    }

    /// Whether nothing but the view position changed since the last frame.
    pub fn only_view_moved(&self) -> bool {
        self.view_moved && !self.dirty_rows.contains(&true)
    }

    /// Check if a row is dirty
    #[inline]
    pub fn is_row_dirty(&self, row: usize) -> bool {
        self.all_dirty || (row < self.rows && (self.pending_scroll.unwrap_or(0) > 0 || self.dirty_rows[row]))
    }

    /// Scaled emoji can round differently on the scanout and retained
    /// render targets. Keep them on the same target across text repaints.
    pub fn has_color_symbols(&self) -> bool {
        self.cells.iter().any(Row::has_color_symbols)
    }

    // Use accumulated damage here. A final short PTY read may no longer
    // contain the scroll that invalidated most of the pane before a flip.
    pub(crate) fn large_region_update(&self) -> bool {
        self.region_scrolled >= self.rows
            && (self.scroll_top != 0 || self.scroll_bottom + 1 != self.rows)
            && self.dirty_row_indices().nth(self.rows * 3 / 4).is_some()
    }

    /// Conservatively count styled and expanded rows as occupied.
    pub fn is_sparse_screen(&self) -> bool {
        let mut occupied = 0;
        for row in 0..self.rows {
            if !self.plain_row(row).is_some_and(|line| line.trim_ascii_end().is_empty()) {
                occupied += 1;
                if occupied > 4 { return false; }
            }
        }
        true
    }

    /// Check if all rows are dirty (full screen redraw needed)
    #[inline]
    pub fn is_all_dirty(&self) -> bool {
        self.all_dirty
    }

    /// Check if any row is dirty
    #[inline]
    pub fn has_dirty_rows(&self) -> bool {
        self.all_dirty || self.dirty_rows.iter().any(|&d| d)
    }

    /// Clear all dirty flags (call after rendering)
    #[inline]
    pub fn clear_dirty(&mut self) {
        // A frame that did not copy the scrolled rows drew all of them.
        self.shift_drawn(self.pending_scroll.unwrap_or(0));
        self.drawn.resize(self.rows, 0);
        self.drawing.resize(self.rows, 0);
        for ((drawn, new), dirty) in self.drawn.iter_mut().zip(&self.drawing).zip(&self.dirty_rows) {
            if *dirty || self.all_dirty { *drawn = *new; }
        }
        self.drawing.clear();
        self.only_edited.clear();
        self.only_edited.resize(self.rows, false);
        self.region_scrolled = 0;
        self.pending_scroll = None;
        self.text_dirty = false;
        self.all_dirty = false;
        self.view_moved = false;
        self.dirty_rows.fill(false);
    }

    fn shift_drawn(&mut self, rows: usize) {
        self.drawn.drain(..rows.min(self.drawn.len()));
        self.drawn.resize(self.rows, 0);
    }

    /// Clear damage of rows that were rewritten with what the display already
    /// shows. Programs such as Ink erase and print their whole output again
    /// for each update. Call right before drawing, with `plain` unset if
    /// anything but the text decides how the live rows look.
    pub fn skip_unchanged_rows(&mut self, plain: bool) {
        self.drawing.clear();
        self.drawing.resize(self.rows, 0);
        if !plain || self.all_dirty || !self.image_placements.is_empty() { return; }
        if self.skip_pause > 0 {
            self.skip_pause -= 1;
            return;
        }
        let shift = self.pending_scroll.unwrap_or(0);
        let (mut same, mut changed) = (0, 0);
        for row in 0..self.rows {
            if !self.dirty_rows[row] { continue; }
            let hash = self.cells[row].drawn_hash(&self.row_hasher);
            self.drawing[row] = hash;
            let drawn = self.drawn.get(row + shift).copied().unwrap_or(0);
            if hash != 0 && hash == drawn && self.only_edited.get(row) == Some(&true) {
                self.dirty_rows[row] = false;
                same += 1;
            } else if drawn != 0 {
                changed += 1;
            }
        }
        // Scrolling through a file rewrites every row with other text.
        if changed >= 8 && same < changed / 4 { self.skip_pause = 7; }
    }

    pub fn track_scroll(&mut self) {
        debug_assert!(!self.has_dirty_rows());
        self.pending_scroll = Some(0);
    }

    pub fn plan_scroll_copy(&mut self) -> usize {
        let shift = self.pending_scroll.unwrap_or(0);
        if shift == 0 { return 0; }
        // Sampling a scaled color bitmap at a different screen position
        // can change edge pixels. Rasterize those rows at the new position.
        let mut redraw = 0;
        for (line, dirty) in self.cells.iter().zip(&mut self.dirty_rows) {
            if !*dirty {
                *dirty = line.has_color_symbols();
            }
            if *dirty {
                redraw += 1;
                if redraw > self.rows / 4 { return 0; }
            }
        }
        shift
    }

    /// The renderer moved the drawn rows up by `shift`.
    pub fn scroll_copied(&mut self, shift: usize) {
        self.pending_scroll = None;
        self.shift_drawn(shift);
        self.overhang.resize_with(self.rows, Default::default);
        // The last row that left may have drawn into the new first row, and
        // ink of that row above its cells was not part of the copy.
        if shift > 0 && self.overhang.iter().skip(shift - 1).take(2).any(|o| o.get()) { self.dirty_rows[0] = true; }
        self.overhang.drain(..shift.min(self.rows));
        self.overhang.resize_with(self.rows, Default::default);
    }

    /// Record whether the ink of a repainted row left its cells.
    pub fn note_overhang(&self, row: usize, overhangs: bool) {
        if let Some(cell) = self.overhang.get(row) { cell.set(overhangs); }
    }

    /// Repaint neighbors that share ink with a dirty row. Accents on capitals
    /// can reach into the row above in fonts with tight line spacing.
    pub fn spread_overhang(&mut self) {
        self.overhang.resize_with(self.rows, Default::default);
        if self.all_dirty || self.pending_scroll.unwrap_or(0) > 0
            || !self.overhang.iter().any(|o| o.get()) { return; }
        for row in (1..self.rows).chain((1..self.rows).rev()) {
            if (self.dirty_rows[row - 1] || self.dirty_rows[row])
                && (self.overhang[row - 1].get() || self.overhang[row].get())
            {
                self.dirty_rows[row - 1..=row].fill(true);
            }
        }
    }

    /// One scissor can cover the edit only if there are no holes. In
    /// particular, a clean image between dirty rows must never be erased.
    pub fn cursor_edit_band(&self) -> Option<(usize, usize)> {
        if self.all_dirty || !self.is_row_dirty(self.cursor_row) { return None; }
        let mut rows = self.dirty_row_indices();
        let first = rows.next()?;
        let mut end = first + 1;
        for row in rows {
            if row != end { return None; }
            end += 1;
        }
        Some((first, end))
    }

    /// Get iterator of dirty row indices
    pub fn dirty_row_indices(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.rows).filter(move |&row| self.is_row_dirty(row))
    }

    /// Create a blank cell using current SGR background color
    /// Used by erase operations (ECH, EL, ED) per ECMA-48 spec
    #[inline]
    fn blank_cell(&self) -> Cell {
        Cell {
            grapheme: SPACE.clone(),
            fg: Color::Default,
            bg: self.pen.bg,
            attrs: CellAttrs::default(),
            width: 1,
            hyperlink: None,
            underline_style: UnderlineStyle::None,
            underline_color: None,
        }
    }

    // ========== Compatibility accessors (delegate to sub-structs) ==========
    // These provide backward compatibility during migration

    // TerminalModes
    #[inline]
    pub fn cursor_visible(&self) -> bool {
        self.modes.cursor_visible
    }
    /// The first screen row no longer continues the newest history line.
    fn break_history_wrap(&mut self) {
        if self.alternate_screen.is_none() {
            if let Some(wrapped) = self.scrollback_wrapped.back_mut() {
                if *wrapped { self.edited_from = self.edited_from.min(self.scrollback_total.saturating_sub(1)); }
                *wrapped = false;
            }
        }
    }

    /// `row` no longer continues the line above it.
    fn break_wrap_above(&mut self, row: usize) {
        let Some(above) = row.checked_sub(1) else { return self.break_history_wrap() };
        if std::mem::take(&mut self.wrapped_lines[above]) { self.note_edit(above); }
    }

    /// Whether `line`, counted from the oldest history row through the
    /// screen, soft-wraps into the next one. The alternate screen never
    /// continues the history.
    pub fn line_wrapped(&self, line: usize) -> bool {
        let history = self.scrollback_wrapped.len();
        if line + 1 == history && self.alternate_screen.is_some() {
            false
        } else if line < history {
            self.scrollback_wrapped[line]
        } else {
            self.wrapped_lines.get(line - history).copied().unwrap_or(false)
        }
    }
    #[cfg(test)]
    pub fn is_line_wrapped(&self, row: usize) -> bool {
        self.wrapped_lines[row]
    }
    #[inline]
    pub fn application_cursor_keys(&self) -> bool {
        self.modes.application_cursor_keys
    }
    #[inline]
    pub fn synchronized_update(&self) -> bool {
        self.modes.synchronized_update
    }

    // ShellState
    #[inline]
    // Absolute anchors survive normal history scrolling, but not a destructive
    // move of just part of the screen. Never copy unrelated replacement rows.
    fn discard_moved_output(&mut self, top: usize, bottom: usize) {
        if self.is_alternate_screen() { return; }
        let first = self.scrollback_total + top as u64;
        let after = self.scrollback_total + bottom as u64 + 1;
        self.shell.commands.retain(|&[(prompt, _), _, end]| prompt >= after || end <= (first, 0));
        if self.shell.pending_prompt.is_some_and(|(r, _)| (first..after).contains(&r)) {
            self.shell.pending_prompt = None;
        }
        if self.shell.input.is_some_and(|(r, _)| (first..after).contains(&r)) { self.shell.input = None; }
        if let [Some((start, _)), end] = self.shell.output {
            let last = end.map_or(u64::MAX, |(row, col)| row.saturating_sub(u64::from(col == 0)));
            if start <= self.scrollback_total + bottom as u64 && last >= self.scrollback_total + top as u64 {
                self.shell.output = [None; 2];
            }
        }
    }

    /// Navigation only. A bookmark cannot begin or end an OSC 133 command.
    pub(super) fn mark_cursor_line(&mut self) {
        if self.alternate_screen.is_none() {
            self.cells[self.cursor_row].bookmark = true;
        }
    }

    pub fn mark_prompt(&mut self) {
        if self.alternate_screen.is_none() {
            // Zsh pads an unfinished line until it wraps. The prompt below
            // it is a new line and must not join it on resize.
            if self.cursor_col == 0 {
                self.break_wrap_above(self.cursor_row);
            }
            self.cells[self.cursor_row].prompt = true;
            self.shell.pending_prompt = Some((self.scrollback_total + self.cursor_row as u64, 0));
        }
    }

    pub(super) fn command_at_prompt(&self, offset: usize) -> Option<[(u64, usize); 2]> {
        let index = self.scrollback.len().checked_sub(offset)?;
        if !self.scrollback.get(index)?.prompt { return None; }
        let top = self.scrollback_total.checked_sub(offset as u64)?;
        self.shell.commands.iter().rev().find_map(|&[(r, _), start, end]| {
            (r == top).then_some([start, end])
        })
    }

    /// Whether the history holds a prompt or mark that `prompt_offset` could reach
    pub fn has_prompt_history(&self) -> bool {
        self.alternate_screen.is_none() && self.scrollback.iter().any(|row| row.prompt || row.bookmark)
    }

    pub fn prompt_offset(&self, offset: usize, previous: bool) -> usize {
        if self.alternate_screen.is_some() { return 0; }
        let len = self.scrollback.len();
        let top = len.saturating_sub(offset);
        if previous {
            self.scrollback.range(..top).rposition(|row| row.prompt || row.bookmark)
                .map_or(offset, |i| len - i)
        } else {
            self.scrollback.range((top + 1).min(len)..).position(|row| row.prompt || row.bookmark)
                .map_or(0, |i| len - (top + 1 + i))
        }
    }

    // KeyboardState
    #[inline]
    pub fn modify_other_keys(&self) -> u8 {
        self.keyboard.modify_other_keys
    }

    /// Call before turning on a mode that changes what keys or the mouse send
    pub(super) fn note_input_mode(&mut self) {
        if self.modes_before.is_some() { return; }
        let m = &self.modes;
        self.modes_before = Some(InputModes {
            mouse: (m.mouse_mode, [m.mouse_sgr, m.mouse_sgr_pixels, m.mouse_urxvt, m.mouse_utf8]),
            focus_events: m.send_focus_events,
            modify_other_keys: self.keyboard.modify_other_keys,
            kitty: (self.keyboard.kitty_flags, self.keyboard.kitty_stack.clone()),
            alternate_screen: self.alternate_screen.is_some(),
        });
    }

    /// Undo what a program left behind when it ended without cleaning up
    pub(super) fn restore_input_modes(&mut self, before: InputModes) {
        let m = &mut self.modes;
        let cursor = m.cursor_visible;
        (m.mouse_mode, [m.mouse_sgr, m.mouse_sgr_pixels, m.mouse_urxvt, m.mouse_utf8]) = before.mouse;
        m.send_focus_events = before.focus_events;
        m.cursor_visible = true;
        self.last_motion_report.set(None);
        self.pointers = Default::default();
        self.keyboard.modify_other_keys = before.modify_other_keys;
        // Each screen has its own flags. Only those of the old one are known.
        match &mut self.alternate_screen {
            Some(main) if !before.alternate_screen => {
                main.keyboard = before.kitty;
                self.keyboard.kitty_flags = 0;
                self.keyboard.kitty_stack.clear();
            }
            None if before.alternate_screen => {}
            _ => (self.keyboard.kitty_flags, self.keyboard.kitty_stack) = before.kitty,
        }
        self.keyboard.reported_keys.clear();
        self.output_changed |= !cursor;
    }

    /// Reset enhanced input modes (Kitty keyboard, mouse capture, etc.)
    /// Called by user via Ctrl+Shift+Escape when terminal is in a bad state
    pub fn reset_enhanced_modes(&mut self) {
        // Reset Kitty keyboard protocol
        self.keyboard.kitty_flags = 0;
        self.keyboard.kitty_stack.clear();
        self.keyboard.reported_keys.clear();
        self.pointers = Default::default();
        self.keyboard.modify_other_keys = 0;

        // Reset mouse modes
        self.last_motion_report.set(None);
        self.modes.mouse_mode = MouseMode::None;
        self.modes.mouse_sgr = false;
        self.modes.mouse_sgr_pixels = false;
        self.modes.mouse_urxvt = false;
        self.modes.follow_output = false;
        self.modes.inhibit_input_follow = false;
        self.modes.mouse_utf8 = false;
        self.modes.application_keypad = false;

        // Reset other enhanced modes
        self.modes.bracketed_paste = false;
        self.modes.send_focus_events = false;

        log::trace!("Enhanced input modes reset");
    }

    // DynamicColors
    #[inline]
    pub fn osc_fg_color(&self) -> Option<(u8, u8, u8)> {
        self.colors.fg
    }
    #[inline]
    pub fn osc_bg_color(&self) -> Option<(u8, u8, u8)> {
        self.colors.bg
    }
    #[inline]
    pub fn osc_cursor_color(&self) -> Option<(u8, u8, u8)> {
        self.colors.cursor
    }

    // New mode accessors
    #[inline]
    pub fn reverse_video(&self) -> bool {
        self.modes.reverse_video
    }

    #[inline]
    #[cfg(test)]
    pub fn origin_mode(&self) -> bool {
        self.modes.origin_mode
    }

    /// Get reference to cell (bounds-checked to prevent panic)
    pub fn cell(&self, row: usize, col: usize) -> &Cell {
        // Fall back to the last cell rather than panicking.
        // This can happen during resize race or out-of-bounds escape sequences.
        let (r, c) = self.cell_index(row, col).unwrap_or((self.rows - 1, self.cols - 1));
        self.cells[r].read_cell(c).unwrap()
    }

    /// Get mutable reference to cell (bounds-checked to prevent panic)
    fn cell_mut(&mut self, row: usize, col: usize) -> &mut Cell {
        let (r, c) = self.cell_index(row, col).unwrap_or((self.rows - 1, self.cols - 1));
        &mut self.cells[r][c]
    }

    /// Index in `cells` of a screen position. A column past the end continues
    /// on the following screen rows, as with a flat row-major buffer.
    #[inline]
    fn cell_index(&self, row: usize, col: usize) -> Option<(usize, usize)> {
        let (row, col) = if col < self.cols {
            (row, col)
        } else {
            (row.checked_add(col / self.cols)?, col % self.cols)
        };
        (row < self.rows).then_some((row, col))
    }

    // ========== Wide character helpers ==========

    /// Find head cell of wide character (skip continuation cells with width=0)
    fn find_wide_char_head(&self, row: usize, mut col: usize) -> usize {
        while col > 0 && self.cell(row, col).width == 0 {
            col -= 1;
        }
        col
    }

    /// Clear paired cell when overwriting partial cell of wide character
    ///
    /// - Overwriting width=2 cell (head) -> clear right neighbor continuation cell (width=0)
    /// - Overwriting width=0 cell (continuation) -> clear left neighbor head cell (width=2)
    fn clear_wide_char_at(&mut self, row: usize, col: usize) {
        let w = self.cell(row, col).width;
        if w == 2 {
            // Overwriting head cell -> clear right neighbor continuation cell
            if col + 1 < self.cols {
                *self.cell_mut(row, col + 1) = self.blank_cell();
            }
        } else if w == 0 {
            // Overwriting continuation cell -> clear left neighbor head cell
            if col > 0 {
                *self.cell_mut(row, col - 1) = self.blank_cell();
            }
        }
    }

    /// After printing in the last column the cursor waits at `cols` for the
    /// next character to wrap. Any other cursor or editing operation cancels
    /// that pending wrap and acts on the last column, as in xterm.
    fn cancel_pending_wrap(&mut self) {
        // The row was filled again and ends here.
        if self.cursor_col == self.cols && std::mem::take(&mut self.wrapped_lines[self.cursor_row]) {
            self.note_edit(self.cursor_row);
        }
        self.cursor_col = self.cursor_col.min(self.cols - 1);
    }

    /// The cell before the cursor: on the cursor row, or the last cell of
    /// the row above when that row soft-wrapped into this one.
    fn previous_cell(&self) -> Option<(usize, usize)> {
        if self.cursor_col > 0 {
            Some((self.cursor_row, self.cursor_col - 1))
        } else if self.cursor_row > 0 && self.wrapped_lines[self.cursor_row - 1] {
            Some((self.cursor_row - 1, self.cols - 1))
        } else {
            None
        }
    }

    /// Whether the character cell before the cursor starts with an emoji
    /// (text-default ones such as U+270C included)
    fn previous_is_emoji(&self) -> bool {
        self.previous_cell().is_some_and(|(row, col)| {
            let col = if self.cell(row, col).width == 0 && col > 0 { col - 1 } else { col };
            self.cell(row, col).grapheme.chars().next().is_some_and(is_emoji)
        })
    }

    /// Take the pending wrap of a full row before a run of text. Return
    /// false if there is none or put_char has to handle the first character.
    #[cold]
    fn wrap_before_run(&mut self) -> bool {
        let wrap = self.cursor_col >= self.cols && self.modes.auto_wrap && !self.modes.insert_mode
            && self.zwj_cursor.is_none();
        if wrap { self.soft_wrap(); }
        wrap
    }

    fn soft_wrap(&mut self) {
        self.cursor_col = 0;
        if self.cursor_row == self.scroll_bottom {
            self.wrapped_lines[self.cursor_row] = true;
            self.scroll_up(1);
        } else if self.cursor_row + 1 < self.rows {
            self.wrapped_lines[self.cursor_row] = true;
            self.cursor_row += 1;
        }
        // Below a scrolling region the last row is overwritten instead.
    }

    /// Combine combining character (dakuten, handakuten, etc.) with previous cell using NFC normalization
    ///
    /// macOS saves filenames in NFD (decomposed form), so
    /// "da" may be sent as "ta" + U+3099 (combining dakuten)
    fn combine_with_previous(&mut self, combining: char) {
        // Find previous cell
        let Some((row, col)) = self.previous_cell() else {
            return;
        };

        if self.cells[row].append_mark(col + 1, combining) {
            self.mark_edited(row);
            return;
        }

        // Go back to head cell if continuation cell
        let col = if self.cell(row, col).width == 0 && col > 0 {
            col - 1
        } else {
            col
        };

        let Some(text) = with_mark(&self.cell(row, col).grapheme, combining) else { return };
        self.cell_mut(row, col).grapheme = text;
        self.mark_edited(row);
    }

    /// Add ZWJ or Variation Selector to previous cell's grapheme
    fn combine_grapheme(&mut self, ch: char) -> bool {
        let Some((row, col)) = self.previous_cell() else {
            return false;
        };

        fn extend(text: &mut SmolStr, ch: char) -> Option<(bool, bool)> {
            if text.is_empty() || text == " " || text.len() + ch.len_utf8() > MAX_GRAPHEME_BYTES {
                return None;
            }
            let base = text.chars().next()?;
            let widen = match ch {
                '\u{FE0F}' => has_emoji_variation(base),
                '\u{20E3}' => matches!(base, '0'..='9' | '#' | '*'),
                '\u{1F3FB}'..='\u{1F3FF}' => is_emoji(base),
                _ => false,
            };
            append_scalar(text, ch);
            Some((widen || is_emoji_presentation(ch as u32), widen))
        }

        // A presentation selector can arrive in a later PTY read. Move
        // the complete styled grapheme, not just its last scalar.
        if col + 1 == self.cols
            && matches!(ch, '\u{FE0F}' | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}')
            && self.cell(row, col).width == 1
        {
            let mut head = self.cell(row, col).clone();
            if let Some((_, true)) = extend(&mut head.grapheme, ch) {
                // Never store a wide presentation in a single cell. Consume
                // the modifier without replacing the base when it cannot wrap.
                if !self.modes.auto_wrap || row != self.cursor_row
                    || (row != self.scroll_bottom && row + 1 >= self.rows)
                {
                    return true;
                }
                *self.cell_mut(row, col) = Cell::wide_spacer(head.fg, head.bg, head.attrs);
                self.mark_edited(row);
                self.soft_wrap();
                let dest = self.cursor_row;
                if self.modes.insert_mode { self.insert_chars(2); }
                self.remove_images_at_cell(dest, 0, 2);
                self.clear_wide_char_at(dest, 0);
                self.clear_wide_char_at(dest, 1);
                head.attrs.insert(CellAttrs::IS_EMOJI);
                head.width = 2;
                *self.cell_mut(dest, 1) = Cell {
                    width: 0, grapheme: SmolStr::default(), ..head.clone()
                };
                *self.cell_mut(dest, 0) = head;
                self.cursor_col = 2;
                self.mark_edited(dest);
                return true;
            }
        }

        // Only the last span can grow without disturbing another rich cell.
        if let Some(mut symbol) = self.cells[row].last_symbol(col).filter(|_| !self.modes.insert_mode) {
            let Some((mark, widen)) = extend(&mut symbol.text, ch) else { return false };
            if mark { symbol.shape.insert(Shape::EMOJI); }
            if widen && symbol.shape.width() == 1 && symbol.start + 1 < self.cols {
                symbol.shape.insert(Shape::WIDE);
                symbol.shape.set(Shape::TAIL_EMOJI, symbol.shape.contains(Shape::EMOJI));
                self.cursor_col = symbol.start + 2;
                self.remove_images_at_cell(row, col + 1, 1);
            }
            self.cells[row].replace_last_symbol(symbol);
            self.mark_edited(row);
            return true;
        }

        let col = if self.cell(row, col).width == 0 && col > 0 { col - 1 } else { col };
        let cols = self.cols;
        let cell = self.cell_mut(row, col);
        let Some((mark, presentation)) = extend(&mut cell.grapheme, ch) else { return false };
        if mark { cell.attrs.insert(CellAttrs::IS_EMOJI); }
        if presentation {
            if cell.width == 1 && col + 1 < cols {
                cell.width = 2;
                // Create continuation cell
                let fg = cell.fg;
                let bg = cell.bg;
                let attrs = cell.attrs;
                let underline_style = cell.underline_style;
                let underline_color = cell.underline_color;
                let hyperlink = cell.hyperlink.clone();
                // A late presentation selector claims one more column.
                // In insert mode make room before writing the continuation.
                if self.modes.insert_mode && self.cursor_row == row {
                    self.insert_chars(1);
                }
                self.remove_images_at_cell(row, col + 1, 1);
                self.clear_wide_char_at(row, col + 1);
                static EMPTY: SmolStr = SmolStr::new_inline("");
                *self.cell_mut(row, col + 1) = Cell {
                    grapheme: EMPTY.clone(),
                    fg,
                    bg,
                    attrs,
                    width: 0,
                    hyperlink,
                    underline_style,
                    underline_color,
                };
                // Advance cursor past the widened cell so next char doesn't
                // overwrite the continuation cell (which would clear the head)
                self.cursor_col = (col + 2).min(self.cols);
            }
        }
        self.mark_edited(row);
        true
    }

    /// Try to merge Regional Indicator with previous RI to form a flag emoji.
    ///
    /// Regional Indicators (U+1F1E6..U+1F1FF) are combined in pairs to form
    /// country flag emoji. For example: 🇯 (U+1F1EF) + 🇵 (U+1F1F5) = 🇯🇵
    ///
    /// When a single RI exists in the previous cell and the current character
    /// is also an RI, we merge them into a single grapheme cluster.
    ///
    /// Returns `true` if merge succeeded (cursor should not advance).
    fn try_merge_regional_indicator(&mut self, ch: char) -> bool {
        // Find previous cell (skip continuation cells with width=0)
        let Some((row, col)) = self.previous_cell() else {
            return false;
        };

        fn merge(text: &mut SmolStr, ch: char) -> bool {
            let mut chars = text.chars();
            if !chars.next().is_some_and(crate::font::emoji::is_regional_indicator)
                || chars.next().is_some()
            {
                return false;
            }
            append_scalar(text, ch);
            true
        }
        let merged = if let Some(mut symbol) = self.cells[row].last_symbol(col) {
            let merged = merge(&mut symbol.text, ch);
            if merged { self.cells[row].replace_last_symbol(symbol); }
            merged
        } else {
            let col = self.find_wide_char_head(row, col);
            is_regional_indicator(self.cell(row, col).ch())
                && merge(&mut self.cell_mut(row, col).grapheme, ch)
        };
        if merged {
            self.mark_edited(row);
        }
        merged
    }

    // ========== Character writing ==========

    // Match one complete semicolon-form color. Leave omitted components,
    // extra attributes and unusual spellings to the regular parser.
    fn sgr_color(mode: u8, input: &[u8]) -> Option<(Color, usize)> {
        let mut pos = 0;
        let mut component = |end| {
            let start = pos;
            let mut value = 0u16;
            while pos - start < 3 && input.get(pos)?.is_ascii_digit() {
                value = value * 10 + u16::from(input[pos] - b'0');
                pos += 1;
            }
            if pos == start || *input.get(pos)? != end { return None; }
            pos += 1;
            u8::try_from(value).ok()
        };
        let color = match mode {
            b'5' => Color::Indexed(component(b'm')?),
            b'2' => Color::Rgb(component(b';')?, component(b';')?, component(b'm')?),
            _ => return None,
        };
        Some((color, pos))
    }

    /// Attribute codes shared by the complete VT parser and the run writer.
    #[inline]
    pub(super) fn sgr_attr(&mut self, code: u16) {
        match code {
            1 => self.set_attr(CellAttrs::BOLD),
            2 => self.set_attr(CellAttrs::DIM),
            3 => self.set_attr(CellAttrs::ITALIC),
            4 => self.set_underline_style(UnderlineStyle::Single),
            5 => self.set_attr(CellAttrs::BLINK),
            7 => self.set_attr(CellAttrs::INVERSE),
            8 => self.set_attr(CellAttrs::HIDDEN),
            9 => self.set_attr(CellAttrs::STRIKE),
            21 => self.clear_attr(CellAttrs::BOLD),
            22 => {
                self.clear_attr(CellAttrs::BOLD);
                self.clear_attr(CellAttrs::DIM);
            }
            23 => self.clear_attr(CellAttrs::ITALIC),
            24 => self.set_underline_style(UnderlineStyle::None),
            25 => self.clear_attr(CellAttrs::BLINK),
            27 => self.clear_attr(CellAttrs::INVERSE),
            28 => self.clear_attr(CellAttrs::HIDDEN),
            29 => self.clear_attr(CellAttrs::STRIKE),
            _ => {}
        }
    }

    /// Ground-state shortcut for common log colors. Consume only complete
    /// SGR sequences, leaving all other CSI syntax to the VT parser.
    pub(super) fn simple_sgr(&mut self, bytes: &[u8]) -> usize {
        let [0x1b, b'[', params @ ..] = bytes else { return 0 };
        match params {
            [b'm', ..] => { self.reset_attrs(); 3 }
            [b'0', b'm', ..] => { self.reset_attrs(); 4 }
            [code @ (b'1'..=b'5' | b'7'..=b'9'), b'm', ..] => {
                self.sgr_attr(u16::from(code - b'0'));
                4
            }
            [b'2', code @ (b'1'..=b'5' | b'7'..=b'9'), b'm', ..] => {
                self.sgr_attr(20 + u16::from(code - b'0'));
                5
            }
            [b'3', color @ b'0'..=b'7', b'm', ..] => {
                self.set_fg(Color::Indexed(color - b'0'));
                5
            }
            [b'4', color @ b'0'..=b'7', b'm', ..] => {
                self.set_bg(Color::Indexed(color - b'0'));
                5
            }
            [b'1', b'0', color @ b'0'..=b'7', b'm', ..] => {
                self.set_bg(Color::Indexed(8 + color - b'0'));
                6
            }
            [b'9', color @ b'0'..=b'7', b'm', ..] => {
                self.set_fg(Color::Indexed(8 + color - b'0'));
                5
            }
            [b'3', b'9', b'm', ..] => { self.set_fg(Color::Default); 5 }
            [b'4', b'9', b'm', ..] => { self.set_bg(Color::Default); 5 }
            [b'1', b';', b'3', color @ b'0'..=b'7', b'm', ..] => {
                self.set_attr(CellAttrs::BOLD);
                self.set_fg(Color::Indexed(color - b'0'));
                7
            }
            [kind @ (b'3' | b'4'), b'8', b';', mode, b';', rest @ ..] => {
                let Some((color, len)) = Self::sgr_color(*mode, rest) else { return 0 };
                if *kind == b'3' { self.set_fg(color); } else { self.set_bg(color); }
                7 + len
            }
            _ => 0,
        }
    }

    /// Start or end the OSC 8 link for the following text. An empty URI
    /// ends the link.
    pub(super) fn set_hyperlink(&mut self, meta: &[u8], uri: &[u8]) {
        // Each cell keeps its link through the scrollback, so bound it as
        // VTE does (2083 bytes); a longer link is not a link.
        const MAX_URI: usize = 2083;
        if uri.is_empty() {
            self.current_hyperlink = None;
            return;
        }
        let uri = String::from_utf8_lossy(uri);
        if uri.len() > MAX_URI {
            self.current_hyperlink = None;
            return;
        }
        let meta = String::from_utf8_lossy(meta);
        let id = meta.split(':').find_map(|p| p.strip_prefix("id="))
            .filter(|id| id.len() <= MAX_URI);
        // Compare borrowed fields before allocating. OSC 8 closure ends the
        // active span, but the previous row may still own the same link.
        let same = |link: &Arc<Hyperlink>| link.id.as_deref() == id && link.url == uri;
        if self.current_hyperlink.as_ref().is_some_and(same) {
            return;
        }
        if let Some(link) = self.last_hyperlink.upgrade().filter(same) {
            self.current_hyperlink = Some(link);
            return;
        }
        let link = Arc::new(Hyperlink { id: id.map(str::to_owned), url: uri.into_owned() });
        self.last_hyperlink = Arc::downgrade(&link);
        self.current_hyperlink = Some(link);
    }

    /// Apply an OSC 8 that is complete in `bytes` and return its length.
    /// Leave split, long and non-ASCII commands to the string state machine.
    pub(super) fn simple_link(&mut self, bytes: &[u8]) -> usize {
        let Some(data) = bytes.strip_prefix(b"\x1b]8;") else { return 0 };
        let data = &data[..data.len().min(4096)];
        let len = printable_prefix(data);
        let end = match data[len..] {
            [7, ..] => 1,
            [0x1b, b'\\', ..] => 2,
            _ => return 0,
        };
        let Some(split) = memchr::memchr(b';', &data[..len]) else { return 0 };
        self.set_hyperlink(&data[..split], &data[split + 1..len]);
        4 + len + end
    }

    /// Cursor movement and erasure with at most two numbers. Return false to
    /// leave anything else to the VT parser.
    pub(super) fn simple_csi(&mut self, action: u8, params: &[u16]) -> bool {
        // Zero and an omitted count both mean one.
        let count = |i: usize| params.get(i).map_or(1, |&n| usize::from(n).max(1));
        let first = count(0);
        match (action, params.len()) {
            (b'H', 1 | 2) => self.move_cursor_to(first, count(1)),
            (b'A', 1) => self.move_cursor_up(first),
            (b'B', 1) => self.move_cursor_down(first),
            (b'C', 1) => self.move_cursor_forward(first),
            (b'D', 1) => self.move_cursor_backward(first),
            (b'G', 1) => self.move_cursor_to_col(first),
            (b'd', 1) => self.move_cursor_to(first, self.cursor_col + 1),
            (b'K', 1) => self.erase_in_line(params[0]),
            (b'X', 1) => self.erase_chars(first),
            _ => return false,
        }
        true
    }

    /// Once a wide run starts, keep the same compact row borrowed across
    /// changes of script. Stop before any operation needing full grid state.
    pub(super) fn put_mixed_prefix(&mut self, bytes: &[u8]) -> usize {
        let mut col = self.cursor_col;
        if col + 1 >= self.cols || self.modes.insert_mode || self.zwj_cursor.is_some()
            || self.sixel_on_cursor_row()
        {
            // A combining mark would still belong to the full row.
            let wide = decode_bmp(bytes).is_some_and(|(cp, _)| ordinary_wide(cp));
            return if wide && self.wrap_before_run() { self.put_mixed_prefix(bytes) } else { 0 };
        }
        let start = col;
        let styled = self.pen != Pen::default();
        let Some(line) = self.cells.get_mut(self.cursor_row) else { return 0 };
        let fill = line.open_fill(col);
        if !line.can_append(col) { return self.overwrite_cells(bytes); }
        let charset = if self.active_charset == 0 { self.charset_g0 } else { self.charset_g1 };
        let mut used = 0;
        while used < bytes.len() && col < self.cols {
            let rest = &bytes[used..];
            match rest[0] {
                0xe3..=0xe9 => {
                    let n = line.append_wide(col, rest, &self.pen, &mut self.last_char);
                    if n != 0 {
                        used += n;
                        col += n / 3 * 2;
                        continue;
                    }
                }
                // No box, block or Braille character starts an emoji.
                0xe2 | 0xf0 if col + 1 < self.cols && !matches!(rest.get(1), Some(0x94 | 0x95 | 0xa0..=0xa3)) => {
                    let n = line.append_emoji(col, rest, &self.pen, &mut self.last_char);
                    if n != 0 {
                        used += n;
                        col += 2;
                        continue;
                    }
                }
                b' '..=b'~' if matches!(charset, Charset::Ascii) => {
                    let n = printable_prefix(&rest[..rest.len().min(self.cols - col)]);
                    line.ascii[col..col + n].copy_from_slice(&rest[..n]);
                    if styled { line.style(col, col + n, &self.pen); }
                    self.last_char = rest[n - 1] as char;
                    used += n;
                    col += n;
                    continue;
                }
                0xc2..=0xf4 => {}
                _ => break,
            }
            let (mut n, mut width) = line.append_bmp(col, rest, &self.pen, &mut self.last_char);
            if n == 0 {
                (n, width) = line.append_rare(col, rest, &self.pen, &mut self.last_char);
                if n == 0 { break; }
            }
            used += n;
            col += width;
        }
        line.close_fill(col, fill);
        if used > 0 {
            if let Some(link) = self.current_hyperlink.as_ref().filter(|_| col > start) { line.link(start, col, link); }
            self.cursor_col = col;
            self.mark_edited(self.cursor_row);
        }
        used
    }

    /// Replace cells in the middle of a row. Leave a character that would
    /// split a wide cell to put_char.
    fn overwrite_cells(&mut self, bytes: &[u8]) -> usize {
        let (mut used, mut col) = (0, self.cursor_col);
        let blank = self.cells[self.cursor_row].blank_from();
        let cells = &mut *self.cells[self.cursor_row];
        while let Some((cp, len)) = decode_bmp(&bytes[used..]) {
            let Some((ch, width)) = text_width(cp) else { break };
            let Some(target) = cells.get_mut(col..col + width) else { break };
            if !matches!((width, target[0].width), (1, 1) | (2, 2)) && target.iter().any(|c| c.width != 1) { break; }
            let head = Cell {
                grapheme: char_to_smolstr(ch),
                fg: self.pen.fg,
                bg: self.pen.bg,
                attrs: self.pen.attrs,
                width: width as u8,
                hyperlink: self.current_hyperlink.clone(),
                underline_style: self.pen.underline_style,
                underline_color: self.pen.underline_color,
            };
            if let [_, tail] = target {
                *tail = Cell { grapheme: SmolStr::new_inline(""), width: 0, ..head.clone() };
            }
            target[0] = head;
            self.last_char = ch;
            used += len;
            col += width;
        }
        self.cells[self.cursor_row].keep_blank(blank.max(col));
        if used != 0 {
            self.cursor_col = col;
            self.mark_edited(self.cursor_row);
        }
        used
    }

    /// Consume printable ASCII and interleaved SGR, returning bytes consumed. Leave wrap, wide-cell
    /// repair, charset mapping and other side effects to put_char.
    pub(super) fn put_ascii_prefix(&mut self, bytes: &[u8]) -> usize {
        let charset = if self.active_charset == 0 { self.charset_g0 } else { self.charset_g1 };
        if self.cursor_col >= self.cols || self.modes.insert_mode || self.zwj_cursor.is_some()
            || self.sixel_on_cursor_row() || !matches!(charset, Charset::Ascii)
        {
            return if self.wrap_before_run() { self.put_ascii_prefix(bytes) } else { 0 };
        }
        let Some((row, start)) = self.cell_index(self.cursor_row, self.cursor_col) else { return 0 };
        let end = start + (self.cols - self.cursor_col).min(bytes.len());
        let target = &mut self.cells[row];
        // The common append case has no trailing background to reopen.
        // A successful open_fill removes the only span past start and
        // already checks that no link extends beyond it.
        let mut fill = None;
        if target.can_append(start) || {
            fill = target.open_fill(start);
            fill.is_some()
        } {
            // A plain SGR changes only the pen. Keep the same row open
            // across color changes, including a trailing background fill.
            let len = printable_prefix(&bytes[..end - start]);
            target.write_ascii(start, &bytes[..len], &self.pen);
            let mut used = len;
            let mut col = start + len;
            let mut last = len;
            while col < self.cols && bytes.get(used) == Some(&0x1b) {
                let sgr = self.simple_sgr(&bytes[used..]);
                if sgr == 0 { break; }
                used += sgr;
                let rest = &bytes[used..];
                if !matches!(rest.first(), Some(b' '..=b'~')) { break; }
                let len = printable_prefix(&rest[..rest.len().min(self.cols - col)]);
                self.cells[row].write_ascii(col, &rest[..len], &self.pen);
                col += len;
                used += len;
                last = used;
            }
            self.last_char = bytes[last - 1] as char;
            let target = &mut self.cells[row];
            if let Some(link) = self.current_hyperlink.as_ref() {
                target.link(start, col, link);
            }
            target.close_fill(col, fill);
            self.cursor_col = col;
            self.mark_edited(row);
            return used;
        }
        let mut written = 0;
        let run = printable_prefix(&bytes[..end - start]);
        let (pen, link) = (self.pen.clone(), &self.current_hyperlink);
        let linked = link.is_some();
        for (cell, &byte) in target.edit(start..start + run).iter_mut().zip(bytes) {
            if cell.width != 1 { break; }
            set_ascii_text(&mut cell.grapheme, byte);
            cell.set_pen(&pen);
            if linked || cell.hyperlink.is_some() { cell.hyperlink = link.clone(); }
            written += 1;
        }
        if written != 0 {
            self.last_char = bytes[written - 1] as char;
            self.cursor_col += written;
            self.mark_edited(self.cursor_row);
        }
        written
    }

    /// Text erases only scrolling Sixel images on its own row. Images in
    /// history and Kitty placements must not slow down every character.
    fn sixel_on_cursor_row(&self) -> bool {
        let row = self.scrollback_total + self.cursor_row as u64;
        self.image_placements.iter().any(|p| p.is_sixel && !p.screen_fixed
            && row >= p.row && row < p.row + p.height_cells as u64)
    }

    /// Skip a literal overwrite only while the batch is otherwise clean.
    /// Leave wrapping, combining, links and image removal to put_char.
    pub fn repeat_unchanged(&mut self, ch: char) -> bool {
        if self.output_changed || self.cursor_col >= self.cols || self.modes.insert_mode
            || self.zwj_cursor.is_some() || self.current_hyperlink.is_some()
            || !self.image_placements.is_empty() || self.modes.synchronized_update
        {
            return false;
        }
        let charset = if self.active_charset == 0 { self.charset_g0 } else { self.charset_g1 };
        if !matches!(charset, Charset::Ascii) { return false; }
        let width = match ch {
            ' '..='~' => 1,
            'ぁ'..='ヿ' | '一'..='鿿' if ch.width() == Some(2) => 2,
            _ => return false,
        };
        let cell = self.cell(self.cursor_row, self.cursor_col);
        if cell.width != width || cell.grapheme.as_str() != ch.encode_utf8(&mut [0; 4])
            || cell.fg != self.pen.fg || cell.bg != self.pen.bg || cell.attrs != self.pen.attrs
            || cell.underline_style != self.pen.underline_style
            || cell.underline_color != self.pen.underline_color || cell.hyperlink.is_some()
        {
            return false;
        }
        self.last_char = ch;
        self.cursor_col += width as usize;
        true
    }

    /// Write character at cursor position and advance cursor.
    ///
    /// Handles the complexity of Unicode text rendering in terminals:
    /// - **ZWJ sequences**: Emoji like 👨‍👩‍👧 are formed by joining with U+200D
    /// - **Variation Selectors**: U+FE0F forces emoji presentation
    /// - **Regional Indicators**: Pairs form flag emoji (🇯🇵)
    /// - **Combining characters**: Diacritics merge with previous cell
    /// - **Wide characters**: CJK and emoji occupy 2 cells
    /// - **Auto-wrap**: Line breaks at right edge (if enabled)
    pub fn put_char(&mut self, ch: char) {
        // ZWJ (Zero Width Joiner) combines with previous cell
        if ch == '\u{200D}' {
            self.zwj_cursor = self.combine_grapheme(ch).then_some((self.cursor_row, self.cursor_col));
            return;
        }

        if matches!(ch, '\u{FE0F}' | '\u{20E3}') {
            if ch == '\u{20E3}' { self.zwj_cursor = None; }
            self.combine_grapheme(ch);
            return;
        }

        if ch == '\u{FE0E}' {
            let Some((row, col)) = self.previous_cell() else { return };
            let col = if col > 0 && self.cell(row, col).width == 0 { col - 1 } else { col };
            let head = self.cell(row, col);
            let narrow = row == self.cursor_row && head.width == 2 && head.grapheme.chars().count() == 1
                && has_emoji_variation(head.ch()) && self.cursor_col == col + 2;
            if self.combine_grapheme(ch) && narrow {
                let head = self.cell_mut(row, col);
                head.width = 1;
                head.attrs.remove(CellAttrs::IS_EMOJI);
                *self.cell_mut(row, col + 1) = self.blank_cell();
                self.cursor_col -= 1;
            }
            return;
        }

        // Tag characters for subdivision flag sequences (🏴󠁧󠁢󠁥󠁮󠁧󠁿)
        // U+E0020..U+E007E (tag characters) and U+E007F (cancel tag)
        if ('\u{E0020}'..='\u{E007F}').contains(&ch) {
            self.combine_grapheme(ch);
            self.zwj_cursor = None;
            return;
        }

        // During ZWJ sequence, next character combines with previous cell
        // (includes emoji, skin tone modifiers, etc.)
        // (UTS #51 ED-16: any emoji element, including text-default ones
        // such as U+2642 or U+2764). The sequence ends if the cursor moved.
        if self.zwj_cursor.take() == Some((self.cursor_row, self.cursor_col))
            && (is_emoji(ch) || ('\u{1F3FB}'..='\u{1F3FF}').contains(&ch))
            && self.combine_grapheme(ch)
        {
            return;
        }

        // Fitzpatrick skin tone modifiers combine with a previous emoji;
        // on their own they are shown as a color swatch.
        if ('\u{1F3FB}'..='\u{1F3FF}').contains(&ch) && self.previous_is_emoji() && self.combine_grapheme(ch) {
            return;
        }

        // Regional Indicator: merge as flag if previous cell is also RI
        let cp = ch as u32;
        if (0x1F1E6..=0x1F1FF).contains(&cp) {
            if self.try_merge_regional_indicator(ch) {
                return;
            }
        }

        // Determine character width
        // Emoji may return 1 from unicode-width but terminals need 2 cells
        let emoji = !ch.is_ascii() && is_emoji_presentation(cp);
        let char_width = if ch.is_ascii_graphic() || ch == ' ' {
            1
        } else if emoji {
            2 // Force emoji to width=2
        } else {
            match ch.width() {
                None => return, // Control character -> skip
                Some(0) => {
                    // Combining character (dakuten, etc.) -> combine with previous cell
                    self.combine_with_previous(ch);
                    return;
                }
                // U+17D8 is three columns wide, but a cell spans two at most.
                Some(w) => w.min(2),
            }
        };

        self.put_glyph(ch, emoji, char_width, None);
    }

    pub(super) fn put_sized_text(&mut self, text: &str, width: usize) {
        use unicode_segmentation::UnicodeSegmentation;
        if text.is_empty() || text.chars().any(char::is_control) { return; }
        self.output_changed = true;
        if matches!(width, 1 | 2) && text.len() <= MAX_GRAPHEME_BYTES
            && text.graphemes(true).count() == 1
        {
            let ch = text.chars().next().unwrap();
            self.zwj_cursor = None;
            self.put_glyph(ch, is_emoji_presentation(ch as u32), width, Some(text));
        } else {
            // Preserve text when the requested layout cannot fit one Cell.
            for ch in text.chars() { self.put_char(ch); }
        }
    }

    fn resolve_pending_wrap(&mut self) {
        // Wrap at right edge (only if auto_wrap is enabled)
        if self.cursor_col >= self.cols {
            if self.modes.auto_wrap {
                self.soft_wrap();
            } else {
                // Stay at last column if auto_wrap is disabled
                self.cursor_col = self.cols - 1;
            }
        }
    }

    fn put_glyph(&mut self, ch: char, emoji: bool, char_width: usize, forced: Option<&str>) {
        self.resolve_pending_wrap();
        // Wide character doesn't fit at right edge -> fill current cell with space and move to next line
        if char_width == 2 && self.cursor_col + 1 >= self.cols {
            if !self.modes.auto_wrap { return; }
            self.clear_wide_char_at(self.cursor_row, self.cursor_col);
            let spacer = Cell::wide_spacer(self.pen.fg, self.pen.bg, self.pen.attrs);
            let (col, line) = (self.cursor_col, &mut self.cells[self.cursor_row]);
            if line.can_append(col) {
                line.write_ascii(col, b" ", &spacer.pen());
            } else {
                line[col] = spacer;
            }
            self.mark_edited(self.cursor_row);
            self.soft_wrap();
        }

        // Apply character set mapping (SCS)
        let ch = if char_width == 1 {
            let active_cs = if self.active_charset == 0 {
                self.charset_g0
            } else {
                self.charset_g1
            };
            match active_cs {
                Charset::DecSpecial => map_dec_special(ch),
                Charset::Ascii => ch,
            }
        } else {
            ch
        };

        let fg = self.pen.fg;
        let bg = self.pen.bg;
        let mut attrs = self.pen.attrs;
        if forced.is_some_and(|text| unicode_width::UnicodeWidthStr::width(text) != char_width) {
            attrs.insert(CellAttrs::SIZED_TEXT);
        }
        let underline_style = self.pen.underline_style;
        let underline_color = self.pen.underline_color;

        // Set IS_EMOJI flag for emoji characters (cached for rendering)
        if emoji {
            attrs.insert(CellAttrs::IS_EMOJI);
        }

        // IRM: Insert mode - shift characters right before writing
        if self.modes.insert_mode {
            self.insert_chars(char_width);
        }

        let Some((row, col)) = self.cell_index(self.cursor_row, self.cursor_col) else {
            return;
        };
        let line = &mut self.cells[row];
        let fill = if forced.is_none() { line.open_fill(col) } else { None };
        let compact = forced.is_none() && line.can_append(col);
        if compact && ch.is_ascii() {
            line.write_ascii(col, &[ch as u8], &self.pen);
        } else if compact && char_width == 2 && !emoji && ch.len_utf16() == 1 {
            line.push_wide(col, ch as u16, &self.pen);
        } else if compact {
            line.push_glyph(col, ch, Shape::new(char_width as u8, emoji, emoji), &self.pen);
        } else {
            self.clear_wide_char_at(row, col);
            self.cells[row][col] = Cell {
                grapheme: forced.map_or_else(|| char_to_smolstr(ch), SmolStr::new),
                fg,
                bg,
                attrs,
                width: char_width as u8,
                hyperlink: self.current_hyperlink.clone(),
                underline_style,
                underline_color,
            };
        }

        if compact {
            // Spans cover both halves of a wide character.
            if let Some(link) = &self.current_hyperlink { self.cells[row].link(col, col + char_width, link); }
            self.cells[row].close_fill(col + char_width, fill);
        } else if char_width == 2 {
            let next_col = self.cursor_col + 1;
            if next_col < self.cols {
                // Also clear existing wide character at continuation cell
                self.clear_wide_char_at(self.cursor_row, next_col);
                // Use static empty string for continuation cell
                static EMPTY: SmolStr = SmolStr::new_inline("");
                *self.cell_mut(self.cursor_row, next_col) = Cell {
                    grapheme: EMPTY.clone(),
                    fg,
                    bg,
                    attrs,
                    width: 0,
                    hyperlink: self.current_hyperlink.clone(),
                    underline_style,
                    underline_color,
                };
            }
        }

        // Remove scrolling Sixel images overlapping the written cells
        self.remove_images_at_cell(self.cursor_row, self.cursor_col, char_width);

        self.cursor_col += char_width;
        self.last_char = ch;

        // Mark row as dirty
        self.mark_edited(self.cursor_row);
    }

    // ========== Cursor movement ==========

    /// Move cursor to absolute position (1-indexed -> 0-indexed)
    /// When origin mode (DECOM) is active, coordinates are relative to scroll region
    pub fn move_cursor_to(&mut self, row: usize, col: usize) {
        if self.modes.origin_mode {
            // DECOM: row is relative to scroll region top, clamped to scroll region
            let abs_row = self.scroll_top + row.saturating_sub(1);
            self.cursor_row = abs_row.min(self.scroll_bottom);
        } else {
            self.cursor_row = row.saturating_sub(1).min(self.rows - 1);
        }
        self.cursor_col = col.saturating_sub(1).min(self.cols - 1);
    }

    /// Move cursor up (CSI A)
    /// Stops at the top margin when starting inside the scroll region.
    pub fn move_cursor_up(&mut self, n: usize) {
        self.cancel_pending_wrap();
        let top = if self.cursor_row >= self.scroll_top { self.scroll_top } else { 0 };
        self.cursor_row = self.cursor_row.saturating_sub(n).max(top);
    }

    /// Move cursor down (CSI B)
    /// Stops at the bottom margin when starting inside the scroll region.
    pub fn move_cursor_down(&mut self, n: usize) {
        self.cancel_pending_wrap();
        let bottom = if self.cursor_row <= self.scroll_bottom { self.scroll_bottom } else { self.rows - 1 };
        self.cursor_row = self.cursor_row.saturating_add(n).min(bottom);
    }

    /// Move cursor down without regard to the scroll region (CSI e)
    pub fn move_cursor_down_absolute(&mut self, n: usize) {
        self.cancel_pending_wrap();
        let bottom = if self.modes.origin_mode { self.scroll_bottom } else { self.rows - 1 };
        self.cursor_row = self.cursor_row.saturating_add(n).min(bottom);
    }

    /// Move cursor to a column (CHA / HPA, 1-based); the row is unchanged.
    pub fn move_cursor_to_col(&mut self, col: usize) {
        self.cursor_col = col.saturating_sub(1).min(self.cols - 1);
    }

    /// Move cursor right (CSI C)
    pub fn move_cursor_forward(&mut self, n: usize) {
        self.cursor_col = (self.cursor_col + n).min(self.cols - 1);
    }

    /// Move cursor left (CSI D)
    pub fn move_cursor_backward(&mut self, n: usize) {
        self.cancel_pending_wrap();
        self.cursor_col = self.cursor_col.saturating_sub(n);
    }

    // ========== Erase ==========

    #[cfg(test)]
    pub fn erased_ends_are_blank(&self) -> bool {
        self.cells.iter().all(|row| row.edited_cells().is_none_or(|cells|
            cells[row.blank_from()..].iter().all(|cell| cell.is_blank(Color::Default))))
    }

    fn already_blank(&self, row: usize, start: usize, end: usize) -> bool {
        let line = &self.cells[row];
        if line.prompt || line.bookmark || self.wrapped_lines[row] || !self.image_placements.is_empty() {
            return false;
        }
        let bg = self.pen.bg;
        if let Some(cells) = line.edited_cells() {
            let end = if bg == Color::Default { end.min(line.blank_from()) } else { end };
            return start >= end || cells[start..end].iter().all(|cell| cell.is_blank(bg));
        }
        let same = line.rich_end() <= start && bg == Color::Default
            || line.links.is_none() && matches!(line.spans.last(), Some(Span::Styled { start: first, end: last, pen })
                if usize::from(*first) <= start && usize::from(*last) >= end && *pen == (Pen { bg, ..Pen::default() }));
        same && all_spaces(&line.ascii[start..end])
    }

    pub fn protected(&self) -> bool {
        self.pen.attrs.contains(CellAttrs::PROTECTED)
    }

    /// DECSEL and DECSED operate on whole characters, including both halves
    /// of a wide cell when the cursor bisects it.
    pub fn selective_erase(&mut self, mode: u16, display: bool) {
        if mode > 2 { return; }
        self.cancel_pending_wrap();
        let first = if display && mode != 0 { 0 } else { self.cursor_row };
        let last = if display && mode != 1 { self.rows - 1 } else { self.cursor_row };
        let blank = self.blank_cell();
        for row in first..=last {
            let mut start = if mode == 0 && row == first { self.cursor_col } else { 0 };
            let mut end = if mode == 1 && row == last { self.cursor_col + 1 } else { self.cols };
            if self.already_blank(row, start, end) { continue; }
            if start > 0 && self.cell(row, start).width == 0 { start -= 1; }
            if end < self.cols && self.cell(row, end).width == 0 { end += 1; }
            while start < end {
                if self.cell(row, start).attrs.contains(CellAttrs::PROTECTED) {
                    start += 1;
                    continue;
                }
                self.output_changed = true;
                let left = start;
                while start < end && !self.cell(row, start).attrs.contains(CellAttrs::PROTECTED) {
                    *self.cell_mut(row, start) = blank.clone();
                    start += 1;
                }
                if start == self.cols { self.wrapped_lines[row] = false; }
                self.remove_images_at_cell(row, left, start - left);
                self.mark_edited(row);
            }
        }
    }

    /// Erase display (CSI J)
    /// mode: 0=from cursor, 1=to cursor, 2=entire screen
    /// Uses current SGR background color per ECMA-48
    pub fn erase_in_display(&mut self, mode: u16) {
        if mode <= 2 {
            if mode != 1 { self.cancel_pending_wrap(); }
            let first = if mode == 0 { self.cursor_row } else { 0 };
            let last = if mode == 1 { self.cursor_row } else { self.rows - 1 };
            // Erasing a continuation row from its first cell ends the line above.
            if mode == 0 && self.cursor_col == 0 && self.cursor_row > 0 { self.break_wrap_above(self.cursor_row); }
            if (first..=last).all(|row| {
                let start = if mode == 0 && row == first { self.cursor_col } else { 0 };
                let end = if mode == 1 && row == last { (self.cursor_col + 1).min(self.cols) } else { self.cols };
                self.already_blank(row, start, end)
            }) {
                if mode == 2 || (mode == 0 && (self.cursor_row, self.cursor_col) == (0, 0)) {
                    self.break_history_wrap();
                }
                return;
            }
        }
        self.output_changed = true;
        match mode {
            0 => {
                // Erase from cursor to end
                if (self.cursor_row, self.cursor_col) == (0, 0) { self.break_history_wrap(); }
                self.erase_in_line(0);
                self.wrapped_lines[self.cursor_row] = false;
                for row in (self.cursor_row + 1)..self.rows {
                    self.clear_row_with_bg(row);
                    self.wrapped_lines[row] = false;
                    self.remove_images_at_cell(row, 0, self.cols);
                    self.mark_edited(row);
                }
            }
            1 => {
                // Erase from start to cursor
                self.break_history_wrap();
                for row in 0..self.cursor_row {
                    self.clear_row_with_bg(row);
                    self.wrapped_lines[row] = false;
                    self.remove_images_at_cell(row, 0, self.cols);
                    self.mark_edited(row);
                }
                self.erase_in_line(1);
            }
            3 => self.clear_scrollback(),
            2 => {
                self.cancel_pending_wrap();
                // Reset prompt marks too. Filling through DerefMut would
                // expand compact rows just to overwrite every cell.
                for row in &mut self.cells {
                    row.reset(self.cols, self.pen.bg);
                }
                self.note_edit(0);
                self.discard_moved_output(0, self.rows - 1);
                // Clear all wrapped flags
                self.wrapped_lines.make_contiguous().fill(false);
                self.break_history_wrap();
                // Like kitty, clear every image on screen, C=1 ones included,
                // so `clear` works. Virtual placements and images already in
                // the scrollback stay (DECSDM uses screen rows).
                let first_screen_row = self.scrollback_total;
                self.image_placements.retain(|p| {
                    p.is_virtual
                        || (!p.screen_fixed && p.row + p.covered_rows() as u64 <= first_screen_row)
                });
                // Mark all rows dirty
                self.mark_all_dirty();
            }
            _ => {}
        }
    }

    /// Erase saved lines (ED 3); the screen is left alone.
    fn clear_scrollback(&mut self) {
        while let Some(row) = self.scrollback.pop_front() {
            if self.row_pool.len() < 32 {
                self.row_pool.push(row);
            }
        }
        self.scrollback_wrapped.clear();
        // ED 3 explicitly discards history. Keep room for the small row
        // pool, but release the backing arrays of a long session.
        self.scrollback.shrink_to(32);
        self.scrollback_wrapped.shrink_to(32);
        // Placements are anchored to absolute rows; drop the ones now gone.
        let first_screen_row = self.scrollback_total;
        self.shell.commands.retain(|cmd| cmd[0].0 >= first_screen_row);
        self.shell.pending_prompt = self.shell.pending_prompt.filter(|&(r, _)| r >= first_screen_row);
        self.image_placements.retain(|p| {
            p.screen_fixed || p.is_virtual || p.row + p.covered_rows() as u64 > first_screen_row
        });
    }

    /// Erase line (CSI K)
    /// mode: 0=from cursor, 1=to cursor, 2=entire line
    /// Uses current SGR background color per ECMA-48
    pub fn erase_in_line(&mut self, mode: u16) {
        // Erasing to the left keeps a pending wrap, as in xterm.
        if mode != 1 { self.cancel_pending_wrap(); }
        let row = self.cursor_row;
        let start = if mode == 0 { self.cursor_col } else { 0 };
        let end = if mode == 1 { (self.cursor_col + 1).min(self.cols) } else { self.cols };
        if self.already_blank(row, start, end) { return; }
        self.output_changed = true;
        let blank = self.blank_cell();
        match mode {
            0 if self.cells[row].erase_tail(start, self.pen.bg) => {
                self.wrapped_lines[row] = false;
                self.remove_images_at_cell(row, start, self.cols.saturating_sub(start));
            }
            0 => {
                // Also clear left neighbor head cell if start position is continuation cell (width=0)
                if self.cursor_col < self.cols && self.cell(row, self.cursor_col).width == 0 {
                    if self.cursor_col > 0 {
                        *self.cell_mut(row, self.cursor_col - 1) = blank.clone();
                    }
                }
                self.cells[row].erase_from(start, self.pen.bg);
                // The line no longer runs on into the next one (xterm).
                self.wrapped_lines[row] = false;
                self.remove_images_at_cell(row, self.cursor_col, self.cols.saturating_sub(self.cursor_col));
            }
            1 => {
                let end = self.cursor_col.min(self.cols - 1);
                // Also clear right neighbor continuation cell if end position is head cell (width=2)
                if self.cell(row, end).width == 2 && end + 1 < self.cols {
                    *self.cell_mut(row, end + 1) = blank.clone();
                }
                erase_cells(&mut self.cells[row][..=end], self.pen.bg);
                self.remove_images_at_cell(row, 0, end + 1);
            }
            2 => {
                self.clear_row_with_bg(row);
                self.wrapped_lines[row] = false;
                self.remove_images_at_cell(row, 0, self.cols);
            }
            _ => {}
        }

        // Mark row as dirty
        self.mark_edited(row);
    }

    /// Clear row with current background color
    fn clear_row_with_bg(&mut self, row: usize) {
        if row < self.rows {
            self.cells[row].reset(self.cols, self.pen.bg);
        }
    }

    /// Redraw the screen rows a removed (absolute-row) placement covered
    /// (see `ImagePlacement::covered_rows`),
    /// since the renderer only repaints dirty rows.
    fn mark_image_rows_dirty(&mut self, removed: &[(u64, usize)]) {
        for &(row, height) in removed {
            let top = row.saturating_sub(self.scrollback_total) as usize;
            let bottom = (row + height as u64).saturating_sub(self.scrollback_total) as usize;
            for screen_row in top..bottom.min(self.rows) {
                self.dirty_rows[screen_row] = true;
                if let Some(only) = self.only_edited.get_mut(screen_row) { *only = false; }
            }
        }
    }

    /// Only scrolling Sixel images are erased by text operations.
    fn remove_images_at_cell(&mut self, row: usize, col: usize, width: usize) {
        self.splice_sixel_row(row, col, width, width);
    }

    /// Replace removed cells with blank cells, moving the remaining pixels
    /// with the text for ICH, DCH and insert mode. Equal lengths just erase.
    fn splice_sixel_row(&mut self, row: usize, col: usize, removed_cells: usize, inserted: usize) {
        if (removed_cells == 0 && inserted == 0) || self.image_placements.is_empty() {
            return;
        }
        let abs_row = row as u64 + self.scrollback_total;
        let source = col.saturating_add(removed_cells);
        let shifting = removed_cells != inserted;
        let Some((cw, ch)) = self.image_cell_size else { return };
        let overlaps = |p: &ImagePlacement| {
            !p.screen_fixed && p.is_sixel && abs_row >= p.row && abs_row < p.row + p.height_cells as u64
                && col < p.col + p.width_cells && (shifting || source > p.col)
        };
        let Some(first) = self.image_placements.iter().position(overlaps) else { return };
        self.output_changed = true;
        // Replace each intersecting placement in place in the stacking order.
        // Appending all strips at the end would cover newer overlapping images.
        let mut removed = Vec::new();
        let mut count = self.image_placements.len();
        let mut fragments = Vec::with_capacity(count - first);
        for p in self.image_placements.drain(first..) {
            if !overlaps(&p) {
                fragments.push(p);
                continue;
            }
            removed.push((p.row, p.covered_rows()));
            count -= 1;
            // The four remaining strips share one texture. Crop in source
            // pixels so the last partial cell is never stretched.
            let (x, y, w, h) = p.source_rect();
            let r = (abs_row - p.row) as usize;
            let left = col.saturating_sub(p.col);
            let right = source.saturating_sub(p.col).min(p.width_cells);
            let dest = (p.col + right).saturating_sub(removed_cells) + inserted;
            let tail = p.width_cells - right;
            let visible = if shifting { tail.min(self.cols.saturating_sub(dest)) } else { tail };
            let before = fragments.len();
            for (dx, dy, cols, rows, dst_col) in [
                (0, 0, p.width_cells, r, p.col),
                (0, r + 1, p.width_cells, p.height_cells - r - 1, p.col),
                (0, r, left, 1, p.col),
                (right, r, visible, 1, dest),
            ] {
                if cols == 0 || rows == 0 { continue; }
                let sx = (dx as u32).saturating_mul(cw);
                let sy = (dy as u32).saturating_mul(ch);
                if sx >= w || sy >= h { continue; }
                fragments.push(ImagePlacement {
                    row: p.row + dy as u64, col: dst_col,
                    width_cells: cols, height_cells: rows,
                    src_x: x + sx, src_y: y + sy,
                    src_w: (cols as u32).saturating_mul(cw).min(w - sx),
                    src_h: (rows as u32).saturating_mul(ch).min(h - sy),
                    ..p.clone()
                });
            }
            if count + fragments.len() - before > MAX_IMAGE_PLACEMENTS {
                fragments.truncate(before);
            }
            count += fragments.len() - before;
        }
        self.image_placements.extend(fragments);
        // One image can vanish while another splits, keeping the count.
        self.placement_added = true;
        self.mark_image_rows_dirty(&removed);
    }

    // ========== Scroll ==========

    /// Rotate a region left, keeping soft wraps attached to the same rows.
    /// A full-screen scroll advances both rings without shifting all live
    /// row descriptors. Only partial regions need contiguous slices.
    fn rotate_rows(&mut self, top: usize, bottom: usize, count: usize) {
        if top == 0 && bottom + 1 == self.rows {
            self.cells.rotate_left(count);
            self.wrapped_lines.rotate_left(count);
        } else {
            self.cells.make_contiguous()[top..=bottom].rotate_left(count);
            self.wrapped_lines.make_contiguous()[top..=bottom].rotate_left(count);
        }
    }

    /// Scroll up (n lines)
    /// Scrolls within scroll region if set
    pub fn scroll_up(&mut self, n: usize) {
        if self.scroll_top == 0 && self.scroll_bottom + 1 < self.rows && self.alternate_screen.is_none() {
            // Rows leaving the top of the main screen enter history even when
            // rows below the region stay (xterm). Scroll the whole screen,
            // then open the gap above the fixed rows again.
            let bottom = self.scroll_bottom;
            let n = n.min(bottom + 1);
            // Images on the fixed rows, and Kitty images crossing into them,
            // keep their place on screen. The others follow the text.
            let fixed = self.scrollback_total + bottom as u64 + 1;
            for p in self.image_placements.iter_mut().filter(|p| !p.screen_fixed && !p.is_virtual) {
                if p.row >= fixed || (!p.is_sixel && p.row + p.height_cells as u64 > fixed) { p.row += n as u64; }
            }
            self.scroll_bottom = self.rows - 1;
            self.scroll_up(n);
            self.scroll_top = bottom + 1 - n;
            let images = std::mem::take(&mut self.image_placements);
            // The last row may have just wrapped into the gap.
            let above = self.scroll_top.checked_sub(1).filter(|&row| self.wrapped_lines[row]);
            self.scroll_down(n);
            if let Some(row) = above { self.wrapped_lines[row] = true; }
            self.image_placements = images;
            (self.scroll_top, self.scroll_bottom) = (0, bottom);
            return;
        }
        self.invalidate_text();
        let top = self.scroll_top;
        let bottom = self.scroll_bottom;
        let region_height = bottom - top + 1;
        let n = n.min(region_height);

        // Save to scrollback only for full-screen scroll
        let to_scrollback = top == 0 && bottom == self.rows - 1 && self.alternate_screen.is_none();
        if !to_scrollback {
            self.region_scrolled = self.region_scrolled.saturating_add(n);
            self.discard_moved_output(top, bottom);
        }
        let first = if to_scrollback { self.rows } else { top };
        self.note_edit(first);
        if n != 0 && !to_scrollback { self.break_wrap_above(top); }
        if to_scrollback {
            // The history limit can be reduced after the grid is created.
            while self.scrollback.len() > self.max_scrollback {
                self.scrollback.pop_front();
                self.scrollback_wrapped.pop_front();
            }
        }
        let save_rows = to_scrollback && self.max_scrollback != 0;
        if save_rows {
            // Transfer ownership of each row to history. Reuse the oldest
            // allocation for the blank row without moving the outgoing cells.
            for i in 0..n {
                if self.scrollback.len() == self.max_scrollback {
                    // Exchange with the evicted row in place. Both rings
                    // advance by one, even when wrap flags differ.
                    let oldest = self.scrollback.front_mut().unwrap();
                    std::mem::swap(oldest, &mut self.cells[i]);
                    if oldest.cells.get().is_some() { oldest.compact(); }
                    self.scrollback.rotate_left(1);
                    self.scrollback_wrapped.pop_front();
                    self.scrollback_wrapped.push_back(self.wrapped_lines[i]);
                } else {
                    let outgoing = std::mem::replace(&mut self.cells[i], self.row_pool.pop().unwrap_or_default());
                    self.push_history(outgoing, self.wrapped_lines[i]);
                }
                self.cells[i].reset(self.cols, self.pen.bg);
            }
        }

        self.rotate_rows(top, bottom, n);
        for row in (bottom + 1 - n)..=bottom {
            if !save_rows {
                self.clear_row_with_bg(row);
            }
            self.wrapped_lines[row] = false;
        }

        // Adjust image placements for scroll
        if to_scrollback {
            // Full-screen scroll: increment absolute counter
            // Scrolling images use absolute coords, so no adjustment needed
            self.scrollback_total += n as u64;
            // Prune images beyond max_scrollback
            let min_visible_abs = self.scrollback_total.saturating_sub(self.max_scrollback as u64);
            self.image_placements.retain(|p| {
                if p.screen_fixed || p.is_virtual {
                    return true;
                }
                p.row + p.covered_rows() as u64 > min_visible_abs
            });
        } else {
            // Partial scroll region: adjust images within region using absolute coords
            let abs_top = top as u64 + self.scrollback_total;
            let abs_bottom = bottom as u64 + self.scrollback_total;
            let mut removed = Vec::new();
            self.image_placements.retain_mut(|p| {
                if p.screen_fixed || p.is_virtual {
                    return true;
                }
                if !p.is_sixel && (top > 0 || bottom + 1 < self.rows || self.alternate_screen.is_some()) {
                    return p.scroll_kitty(abs_top, abs_bottom + 1, n, true);
                }
                p.scroll_sixel(abs_top, abs_bottom + 1, n, true, &mut removed)
            });
            // A placement can extend past the region, below the rows redrawn here.
            self.mark_image_rows_dirty(&removed);
        }

        // Move damage with the content, even for multiple scrolls and
        // writes in one frame. Abandon the copy once a quarter moves.
        if let Some(previous) = self.pending_scroll {
            if to_scrollback {
                if previous + n <= self.rows / 4 {
                    self.dirty_rows.copy_within(n.., 0);
                    self.dirty_rows[self.rows - n..].fill(true);
                    if self.only_edited.len() == self.rows {
                        self.only_edited.copy_within(n.., 0);
                        self.only_edited[self.rows - n..].fill(false);
                    }
                    self.pending_scroll = Some(previous + n);
                } else {
                    self.mark_all_dirty();
                }
                return;
            }
        }

        // A continuous stream can scroll thousands of times between draws.
        if !self.all_dirty || self.view_moved {
            self.view_moved = false;
            if top == 0 && bottom + 1 == self.rows {
                self.mark_all_dirty();
            } else {
                self.dirty_rows[top..=bottom].fill(true);
            }
        }
    }

    // ========== Scrollback ==========

    /// Number of scrollback lines
    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    fn push_history(&mut self, row: Row, wrapped: bool) {
        let expanded = row.cells.get().is_some();
        // Grow geometrically without allocating a final power-of-two
        // block beyond the configured limit. Full history reuses the
        // evicted row and already has a free slot.
        let len = self.scrollback.len();
        debug_assert!(len < self.max_scrollback);
        if len == self.scrollback.capacity() {
            self.scrollback.reserve_exact((self.max_scrollback - len).min(len.max(32)));
        }
        self.scrollback.push_back(row);
        self.scrollback_wrapped.push_back(wrapped);
        // Drawing expands visible rows, and edits leave only cells.
        if expanded { self.scrollback.back_mut().unwrap().compact(); }
    }

    /// Release the cell cache of history rows that left the viewport.
    pub(super) fn compact_history(&mut self, old: usize, new: usize) {
        let len = self.scrollback.len();
        let view = |offset: usize| len.saturating_sub(offset)..(len.saturating_sub(offset) + self.rows + 1).min(len);
        let shown = view(new);
        for i in view(old).filter(|i| !shown.contains(i)) { self.scrollback[i].compact(); }
    }

    pub(crate) fn display_row(&self, row: usize, offset: usize) -> Option<DisplayRow<'_>> {
        if row < offset {
            self.scrollback.get(self.scrollback.len().checked_sub(offset - row)?).map(DisplayRow::new)
        } else {
            self.cells.get(row - offset).map(DisplayRow::new)
        }
    }

    pub(crate) fn plain_row(&self, row: usize) -> Option<&[u8]> {
        let row = &self.cells[row];
        row.plain()
    }

    /// Read compact history without permanently expanding thousands of
    /// rows into cells. Only wide and symbol spans change the stored text.
    pub(super) fn search_line(&self, index: usize, line: &mut String, columns: &mut Vec<(u16, u16)>) {
        // Grid widths (including pre-resize history) are bounded by MAX_COLUMNS.
        let bounds = |start: usize, end: usize| {
            debug_assert!(start <= end && end <= MAX_COLUMNS);
            (start as u16, end as u16)
        };
        let row = if index < self.scrollback.len() { &self.scrollback[index] }
                  else { &self.cells[index - self.scrollback.len()] };
        // Append so a query can span several physical rows.
        if let Some(cells) = row.cells.get() {
            for (col, cell) in cells.iter().enumerate().filter(|(_, cell)| {
                cell.width != 0 && !cell.attrs.contains(CellAttrs::WIDE_SPACER)
            }) {
                line.push_str(if cell.grapheme.is_empty() { " " } else { &cell.grapheme });
                columns.resize(line.len(), bounds(col, col + usize::from(cell.width)));
            }
            return;
        }
        // Between non-ASCII spans each byte occupies exactly one column.
        let append_ascii = |start: usize, end: usize, line: &mut String, columns: &mut Vec<_>| {
            if start == end { return; }
            line.push_str(std::str::from_utf8(&row.ascii[start..end]).unwrap());
            columns.extend((start..end).map(|col| bounds(col, col + 1)));
        };
        let mut col = 0;
        for span in &row.spans {
            let spacer = span.pen().is_some_and(|pen| pen.attrs.contains(CellAttrs::WIDE_SPACER));
            if matches!(span, Span::Styled { .. }) && !spacer { continue; }
            append_ascii(col, span.start(), line, columns);
            col = span.start();
            match span {
                // Wrap padding is not text.
                _ if spacer => col = span.end(),
                Span::Styled { .. } => {}
                Span::Wide { .. } => while col < span.end() {
                    let cp = u16::from_le_bytes([row.ascii[col], row.ascii[col + 1]]);
                    line.push(char::from_u32(cp.into()).unwrap());
                    columns.resize(line.len(), bounds(col, col + 2));
                    col += 2;
                },
                Span::Narrow { window, .. } => for &low in &row.ascii[col..span.end()] {
                    line.push(narrow_char(*window, low));
                    columns.resize(line.len(), bounds(col, col + 1));
                    col += 1;
                },
                Span::Glyph { ch, shape, .. } => while col < span.end() {
                    line.push(*ch);
                    columns.resize(line.len(), bounds(col, col + shape.width()));
                    col += shape.width();
                },
                Span::Cluster { text, .. } => {
                    line.push_str(text);
                    columns.resize(line.len(), bounds(col, span.end()));
                    col = span.end();
                }
                Span::Rich { data, .. } => {
                    line.push_str(&data.0);
                    columns.resize(line.len(), bounds(col, span.end()));
                    col = span.end();
                }
            }
        }
        append_ascii(col, row.ascii.len(), line, columns);
    }

    #[cfg(test)]
    pub(super) fn history_is_compact(&self, row: usize) -> bool {
        self.scrollback[row].cells.get().is_none()
    }

    pub(super) fn history_cell(&self, row: usize, col: usize) -> Option<&Cell> {
        self.scrollback.get(row)?.read_cell(col)
    }

    #[cfg(test)]
    pub(super) fn test_history(&self) -> Vec<Vec<Cell>> {
        self.scrollback.iter().map(|r| r.cells.get().cloned().unwrap_or_else(|| r.expand())).collect()
    }
    #[cfg(test)]
    pub(super) fn expanded_history(&self) -> usize {
        self.scrollback.iter().filter(|r| r.cells.get().is_some()).count()
    }
    #[cfg(test)]
    pub(super) fn test_row(&self, row: usize) -> Vec<Cell> {
        let r = &self.cells[row];
        r.cells.get().cloned().unwrap_or_else(|| r.expand())
    }

    pub fn screen_row(&self, row: usize) -> &[Cell] {
        &self.cells[row]
    }

    /// Get scrollback line (0 = oldest line)
    #[cfg(test)]
    pub fn scrollback_row(&self, idx: usize) -> Option<&[Cell]> {
        self.scrollback.get(idx).map(|v| v.as_slice())
    }

    /// Cells of any retained row, without filling the history cache
    #[cfg(test)]
    pub(super) fn row_cells(&self, row: usize) -> Vec<Cell> {
        let len = self.scrollback.len();
        if row < len { &self.scrollback[row] } else { &self.cells[row - len] }.expand_or_cells()
    }

    // ========== Control characters ==========

    /// Line feed (LF)
    pub fn linefeed(&mut self) {
        self.cancel_pending_wrap();
        if self.cursor_row == self.scroll_bottom {
            // Scrolling changes pixels even with a hidden cursor.
            self.output_changed = true;
            self.scroll_up(1);
        } else if self.cursor_row < self.rows - 1 {
            self.cursor_row += 1;
        }
    }

    /// Reverse index (RI / ESC M)
    pub fn reverse_index(&mut self) {
        self.cancel_pending_wrap();
        if self.cursor_row == self.scroll_top {
            self.output_changed = true;
            self.scroll_down(1);
        } else if self.cursor_row > 0 {
            self.cursor_row -= 1;
        }
    }

    /// Carriage return (CR)
    pub fn carriage_return(&mut self) {
        self.cancel_pending_wrap();
        self.cursor_col = 0;
    }

    /// Tab (HT) - move to next tab stop
    pub fn tab(&mut self) {
        if self.cursor_col >= self.cols - 1 { return; }
        // Search for next tab stop from current position
        for col in (self.cursor_col + 1)..self.cols {
            if self.tab_stops[col] {
                self.cursor_col = col;
                return;
            }
        }
        // No tab stop found - move to last column
        self.cursor_col = self.cols - 1;
    }

    /// Move forward `n` tab stops (CHT)
    pub fn tab_forward(&mut self, n: usize) {
        for _ in 0..n.max(1) {
            if self.cursor_col >= self.cols - 1 { break; }
            self.tab();
        }
    }

    /// Move back `n` tab stops, stopping at column 0 (CBT)
    pub fn tab_backward(&mut self, n: usize) {
        self.cancel_pending_wrap();
        for _ in 0..n.max(1) {
            let col = self.cursor_col.min(self.cols - 1);
            if col == 0 { break; }
            self.cursor_col = (0..col).rev().find(|&c| self.tab_stops[c]).unwrap_or(0);
        }
    }

    /// Screen alignment pattern (DECALN, ESC # 8): fill the screen with
    /// 'E', reset the margins and home the cursor
    pub fn screen_alignment(&mut self) {
        self.discard_moved_output(0, self.rows - 1);
        self.note_edit(0);
        self.break_history_wrap();
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.modes.origin_mode = false;
        self.image_placements.retain(|p| p.is_virtual);
        for row in 0..self.rows {
            for col in 0..self.cols {
                *self.cell_mut(row, col) = Cell { grapheme: SmolStr::new_inline("E"), ..Cell::default() };
            }
            self.wrapped_lines[row] = false;
        }
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.mark_all_dirty();
    }

    fn default_tab_stops(stops: &mut [bool]) {
        for stop in stops.iter_mut().skip(8).step_by(8) { *stop = true; }
    }

    /// DECCIR uses physical coordinates, including when DECOM is set.
    pub(super) fn cursor_report(&self) -> String {
        let bit = |attr, value| if self.pen.attrs.contains(attr) { value } else { 0 };
        let rendition = 0x40u8 | bit(CellAttrs::BOLD, 1) | bit(CellAttrs::UNDERLINE, 2)
            | bit(CellAttrs::BLINK, 4) | bit(CellAttrs::INVERSE, 8);
        let protection = 0x40u8 | bit(CellAttrs::PROTECTED, 1);
        let pending = self.modes.auto_wrap && self.cursor_col == self.cols;
        let flags = 0x40u8 | u8::from(self.modes.origin_mode) | (u8::from(pending) << 3);
        let code = |cs| match cs { Charset::Ascii => 'B', Charset::DecSpecial => '0' };
        format!("\x1bP1$u{};{};1;{};{};{};{};2;L;{}{}AA\x1b\\",
            self.cursor_row + 1, (self.cursor_col + 1).min(self.cols),
            rendition as char, protection as char, flags as char,
            self.active_charset, code(self.charset_g0), code(self.charset_g1))
    }

    pub(super) fn restore_cursor_report(&mut self, data: &[u8]) {
        // Validate every field before changing the live cursor. The UTF-8 grid
        // supports GL shifts between G0 and G1 and fixed Latin-1 G2/G3 slots.
        let mut parts = data.split(|&b| b == b';');
        let fields: [_; 10] = std::array::from_fn(|_| parts.next().unwrap_or_default());
        let [row, col, b"1", [rend @ 0x40..=0x4f], [protect @ 0x40..=0x41],
            [flags @ (0x40 | 0x41 | 0x48 | 0x49)], [gl @ (b'0' | b'1')], b"2", b"L",
            [g0 @ (b'B' | b'0'), g1 @ (b'B' | b'0'), b'A', b'A']] = fields else { return };
        if parts.next().is_some() { return; }
        let position = |field: &[u8], limit| {
            if !field.iter().all(u8::is_ascii_digit) { return None; }
            let n = std::str::from_utf8(field).ok()?.parse::<usize>().ok()?;
            (1..=limit).contains(&n).then(|| n - 1)
        };
        let Some(row) = position(row, self.rows) else { return };
        let Some(col) = position(col, self.cols) else { return };
        let origin = flags & 1 != 0;
        if origin && !(self.scroll_top..=self.scroll_bottom).contains(&row) { return; }
        if flags & 8 != 0 && col + 1 != self.cols { return; }
        self.cursor_row = row;
        self.cursor_col = if flags & 8 != 0 && self.modes.auto_wrap { self.cols } else { col };
        self.modes.origin_mode = origin;
        self.pen.attrs.set(CellAttrs::BOLD, rend & 1 != 0);
        self.pen.attrs.set(CellAttrs::BLINK, rend & 4 != 0);
        self.pen.attrs.set(CellAttrs::INVERSE, rend & 8 != 0);
        self.pen.attrs.set(CellAttrs::PROTECTED, protect & 1 != 0);
        self.set_underline_style(if rend & 2 != 0 { UnderlineStyle::Single } else { UnderlineStyle::None });
        self.active_charset = gl - b'0';
        let charset = |c| if c == b'0' { Charset::DecSpecial } else { Charset::Ascii };
        self.charset_g0 = charset(*g0);
        self.charset_g1 = charset(*g1);
        self.zwj_cursor = None;
    }

    pub(super) fn report_tab_stops(&self, reply: &mut Vec<u8>) {
        reply.extend_from_slice(b"\x1bP2$u");
        let mut first = true;
        for (col, &stop) in self.tab_stops.iter().enumerate() {
            if stop {
                if !first { reply.push(b'/'); }
                first = false;
                reply.extend_from_slice((col + 1).to_string().as_bytes());
            }
        }
        reply.extend_from_slice(b"\x1b\\");
    }

    pub(super) fn restore_tab_stops(&mut self, data: &[u8]) {
        let mut stops = vec![false; self.cols];
        if !data.is_empty() {
            for field in data.split(|&b| b == b'/') {
                if !field.iter().all(u8::is_ascii_digit) { return; }
                let Ok(text) = std::str::from_utf8(field) else { return };
                let Ok(col) = text.parse::<usize>() else { return };
                if col == 0 { return; }
                if col <= self.cols { stops[col - 1] = true; }
            }
        }
        self.tab_stops = stops;
    }

    pub(super) fn reset_tab_stops(&mut self) {
        self.tab_stops.fill(false);
        Self::default_tab_stops(&mut self.tab_stops);
    }

    /// Set tab stop at current cursor column (ESC H / HTS)
    pub fn set_tab_stop(&mut self) {
        if self.cursor_col < self.cols {
            self.tab_stops[self.cursor_col] = true;
        }
    }

    /// Clear tab stops (CSI g / TBC)
    /// mode 0: clear at cursor column, mode 3: clear all
    pub fn clear_tab_stop(&mut self, mode: u16) {
        match mode {
            0 => {
                if self.cursor_col < self.cols {
                    self.tab_stops[self.cursor_col] = false;
                }
            }
            3 => {
                self.tab_stops.fill(false);
            }
            _ => {}
        }
    }

    /// Shift Out (SO / 0x0E) - activate G1 charset
    pub fn shift_out(&mut self) {
        self.active_charset = 1;
    }

    /// Shift In (SI / 0x0F) - activate G0 charset
    pub fn shift_in(&mut self) {
        self.active_charset = 0;
    }

    /// Set G0 character set (ESC ( C)
    pub fn set_charset_g0(&mut self, charset: Charset) {
        self.charset_g0 = charset;
    }

    /// Set G1 character set (ESC ) C)
    pub fn set_charset_g1(&mut self, charset: Charset) {
        self.charset_g1 = charset;
    }

    /// Backspace (BS)
    /// Move cursor left by 1 column only.
    /// Note: Do NOT auto-adjust for wide characters here.
    /// Shells like bash/zsh send multiple BS bytes for wide chars,
    /// so each BS should move exactly 1 column.
    pub fn backspace(&mut self) {
        self.cancel_pending_wrap();
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
        } else if self.modes.reverse_wrap && self.modes.auto_wrap
            && self.cursor_row > self.scroll_top && self.cursor_row <= self.scroll_bottom
            && self.wrapped_lines[self.cursor_row - 1]
        {
            self.cursor_row -= 1;
            self.cursor_col = self.cols - 1;
        }
    }

    // ========== SGR (attribute setting) ==========

    /// SGR reset
    pub fn reset_attrs(&mut self) {
        let protection = self.pen.attrs & CellAttrs::PROTECTED;
        self.pen = Pen::default();
        self.pen.attrs = protection;
    }

    /// Set foreground color
    pub fn set_fg(&mut self, color: Color) {
        self.pen.fg = color;
    }

    /// Set background color
    pub fn set_bg(&mut self, color: Color) {
        self.pen.bg = color;
    }

    /// Set attribute
    pub fn set_attr(&mut self, attr: CellAttrs) {
        self.pen.attrs.insert(attr);
    }

    /// Clear attribute
    pub fn clear_attr(&mut self, attr: CellAttrs) {
        self.pen.attrs.remove(attr);
    }

    /// Set underline style (CSI 4:x m)
    pub fn set_underline_style(&mut self, style: UnderlineStyle) {
        self.pen.underline_style = style;
        // Backward compatible: also set UNDERLINE flag
        if style != UnderlineStyle::None {
            self.pen.attrs.insert(CellAttrs::UNDERLINE);
        } else {
            self.pen.attrs.remove(CellAttrs::UNDERLINE);
        }
    }

    /// Set underline color (CSI 58;2;r;g;b m)
    pub fn set_underline_color(&mut self, color: Color) {
        self.pen.underline_color = Some(color);
    }

    /// Reset underline color (CSI 59 m)
    pub fn reset_underline_color(&mut self) {
        self.pen.underline_color = None;
    }

    /// Sixel images move with inserted and deleted lines, as in foot. Kitty
    /// images stay in place, as in kitty.
    fn move_sixel_rows(&mut self, top: usize, bottom: usize, n: usize, up: bool) {
        if self.image_placements.is_empty() { return; }
        let (top, end) = (self.scrollback_total + top as u64, self.scrollback_total + bottom as u64 + 1);
        let mut removed = Vec::new();
        self.image_placements.retain_mut(|p| {
            !p.is_sixel || p.screen_fixed || p.is_virtual || p.scroll_sixel(top, end, n, up, &mut removed)
        });
        self.mark_image_rows_dirty(&removed);
    }

    /// Delete lines and scroll (CSI M)
    /// Operates within scroll region
    pub fn delete_lines(&mut self, n: usize) {
        let bottom = self.scroll_bottom;
        // Do nothing if cursor is outside scroll region
        if self.cursor_row < self.scroll_top || self.cursor_row > bottom {
            return;
        }
        // The cursor moves to the left margin (VT510, xterm)
        self.cursor_col = 0;
        let n = n.min(bottom - self.cursor_row + 1);
        let start = self.cursor_row;
        self.break_wrap_above(start);

        // Move rows from start+n to bottom to start
        self.discard_moved_output(start, bottom);
        self.rotate_rows(start, bottom, n);
        self.move_sixel_rows(start, bottom, n, true);

        // Clear bottom (using current background)
        for row in (bottom + 1 - n)..=bottom {
            self.clear_row_with_bg(row);
            self.wrapped_lines[row] = false;
        }

        // Mark affected rows as dirty
        for row in start..=bottom {
            self.mark_edited(row);
        }
    }

    pub(super) fn column_index(&mut self, backward: bool) {
        self.cancel_pending_wrap();
        if (backward && self.cursor_col == 0) || (!backward && self.cursor_col == self.cols - 1) {
            self.edit_columns(0, 1, backward);
        } else if backward {
            self.cursor_col -= 1;
        } else {
            self.cursor_col += 1;
        }
    }

    pub(super) fn edit_columns(&mut self, col: usize, count: usize, insert: bool) {
        if !(self.scroll_top..=self.scroll_bottom).contains(&self.cursor_row) { return; }
        let col = col.min(self.cols - 1);
        for row in self.scroll_top..=self.scroll_bottom {
            if insert {
                self.insert_at(row, col, count);
            } else {
                self.delete_at(row, col, count);
            }
        }
        self.output_changed = true;
    }

    /// Delete characters (CSI P / DCH)
    /// Delete n characters from cursor position and shift right characters left
    pub fn delete_chars(&mut self, n: usize) {
        self.cancel_pending_wrap();
        self.delete_at(self.cursor_row, self.cursor_col, n);
    }

    fn delete_at(&mut self, row: usize, col: usize, n: usize) {
        let n = n.min(self.cols - col);

        if n == 0 { return; }
        let blank = self.blank_cell();
        self.splice_sixel_row(row, col, n, 0);

        // Handle wide character at cursor position
        // If cursor is on continuation cell (width=0), clear the orphaned head cell
        if self.cell(row, col).width == 0 && col > 0 {
            *self.cell_mut(row, col - 1) = blank.clone();
        }

        // Handle wide character at deletion boundary (col + n)
        // Its head lies inside the deleted range, so the continuation that
        // would shift in to `col` must be blanked.
        if col + n < self.cols && self.cell(row, col + n).width == 0 {
            *self.cell_mut(row, col + n) = blank.clone();
        }

        // Left-shift via rotate (avoids per-cell String clone/alloc)
        if row < self.rows && col < self.cols {
            self.cells[row][col..].rotate_left(n);
        }

        // Fill right end with spaces (using current background)
        let end = self.cols;
        erase_cells(&mut self.cells[row][end - n..end], self.pen.bg);
        self.wrapped_lines[row] = false;

        self.mark_edited(row);
    }

    /// Insert characters (CSI @ / ICH)
    /// Insert n spaces at cursor position and shift right characters right
    /// Uses current SGR background color for inserted spaces
    pub fn insert_chars(&mut self, n: usize) {
        self.cancel_pending_wrap();
        self.insert_at(self.cursor_row, self.cursor_col, n);
    }

    fn insert_at(&mut self, row: usize, col: usize, n: usize) {
        let n = n.min(self.cols - col);

        if n == 0 { return; }
        let blank = self.blank_cell();
        self.splice_sixel_row(row, col, 0, n);

        // Handle wide character at cursor position
        // If cursor is on continuation cell (width=0), the insertion splits the
        // character: clear both halves so neither is left orphaned.
        if self.cell(row, col).width == 0 {
            if col > 0 {
                *self.cell_mut(row, col - 1) = blank.clone();
            }
            *self.cell_mut(row, col) = blank.clone();
        }

        // A head shifted into the last column would lose its continuation.
        let boundary = self.cols - n;
        if boundary > col && self.cell(row, boundary - 1).width == 2 {
            *self.cell_mut(row, boundary - 1) = blank.clone();
            // The program draws it again in the next line.
            if self.wrapped_lines[row] { self.cell_mut(row, boundary - 1).attrs.insert(CellAttrs::WIDE_SPACER); }
        }

        // Right-shift via rotate (avoids per-cell String clone/alloc)
        if row < self.rows && col < self.cols {
            self.cells[row][col..].rotate_right(n);
        }

        // Fill insertion position with spaces (using current background)
        erase_cells(&mut self.cells[row][col..col + n], self.pen.bg);
        // Text pushed against the edge can still run on into the next line.
        if col + n == self.cols { self.wrapped_lines[row] = false; }

        self.mark_edited(row);
    }

    /// Erase characters (CSI X / ECH)
    /// Overwrite n characters from cursor position with spaces (no shift)
    /// Uses current SGR background color per ECMA-48
    pub fn erase_chars(&mut self, n: usize) {
        self.cancel_pending_wrap();
        let row = self.cursor_row;
        let col = self.cursor_col;
        let n = n.min(self.cols - col);

        if self.already_blank(row, col, col + n) { return; }
        self.remove_images_at_cell(row, col, n);
        self.output_changed = true;

        // Handle wide character at start position
        // If start is on continuation cell (width=0), clear the head cell too
        if self.cell(row, col).width == 0 && col > 0 {
            *self.cell_mut(row, col - 1) = self.blank_cell();
        }

        // A continuation cell just past the range loses its head (the last
        // erased cell); clear it so no orphan is left behind.
        let end_col = col + n;
        if end_col < self.cols && self.cell(row, end_col).width == 0 {
            *self.cell_mut(row, end_col) = self.blank_cell();
        }

        erase_cells(&mut self.cells[row][col..end_col], self.pen.bg);
        if end_col == self.cols { self.wrapped_lines[row] = false; }

        self.mark_edited(row);
    }

    /// Scroll down (CSI T / SD)
    /// Scroll down n lines (blank lines enter from top)
    /// Scrolls within scroll region if set
    pub fn scroll_down(&mut self, n: usize) {
        self.note_edit(self.scroll_top);
        self.invalidate_text();
        let top = self.scroll_top;
        let bottom = self.scroll_bottom;
        let region_height = bottom - top + 1;
        let n = n.min(region_height);
        self.break_wrap_above(top);

        // Shift rows down within scroll region
        self.discard_moved_output(top, bottom);
        self.rotate_rows(top, bottom, bottom + 1 - top - n);
        self.wrapped_lines[bottom] = false;

        // Fill top with spaces (using current background)
        for row in top..(top + n) {
            self.clear_row_with_bg(row);
            self.wrapped_lines[row] = false;
        }

        // Adjust image placements for scroll down (uses absolute coords)
        let abs_top = top as u64 + self.scrollback_total;
        let abs_bottom = bottom as u64 + self.scrollback_total;
        let mut removed = Vec::new();
        self.image_placements.retain_mut(|p| {
            if p.screen_fixed || p.is_virtual {
                return true;
            }
            if !p.is_sixel {
                return p.scroll_kitty(abs_top, abs_bottom + 1, n, false);
            }
            p.scroll_sixel(abs_top, abs_bottom + 1, n, false, &mut removed)
        });
        self.mark_image_rows_dirty(&removed);

        // A continuous stream can scroll thousands of times between draws.
        if !self.all_dirty || self.view_moved {
            self.view_moved = false;
            self.dirty_rows[top..=bottom].fill(true);
        }
    }

    /// Save cursor state (DECSC / ESC 7, SCOSC / CSI s)
    /// Saves position, pen, charset, origin mode, auto-wrap per VT220 spec
    pub fn save_dec_cursor(&mut self) {
        self.saved_dec_cursor = Some(SavedCursor {
            cols: self.cols,
            row: self.cursor_row,
            col: self.cursor_col,
            pen: self.pen.clone(),
            charset_g0: self.charset_g0,
            charset_g1: self.charset_g1,
            active_charset: self.active_charset,
            origin_mode: self.modes.origin_mode,
            auto_wrap: self.modes.auto_wrap,
        });
    }

    /// Restore cursor state (DECRC / ESC 8, SCORC / CSI u)
    pub fn restore_dec_cursor(&mut self) {
        if let Some(saved) = self.saved_dec_cursor.clone() {
            self.cursor_row = saved.row.min(self.rows - 1);
            self.cursor_col = if saved.auto_wrap && saved.cols == self.cols && saved.col == self.cols {
                self.cols
            } else {
                saved.col.min(self.cols - 1)
            };
            self.pen = saved.pen;
            self.charset_g0 = saved.charset_g0;
            self.charset_g1 = saved.charset_g1;
            self.active_charset = saved.active_charset;
            self.modes.origin_mode = saved.origin_mode;
            self.modes.auto_wrap = saved.auto_wrap;
        } else {
            // Nothing saved: home, default rendition, origin mode off and
            // character sets reset (xterm's CursorRestoreFlags)
            self.cursor_row = 0;
            self.cursor_col = 0;
            self.pen = Pen::default();
            self.modes.origin_mode = false;
            self.charset_g0 = Charset::Ascii;
            self.charset_g1 = Charset::Ascii;
            self.active_charset = 0;
        }
    }

    /// Soft terminal reset (DECSTR / CSI ! p)
    /// Resets modes and attributes without clearing screen
    /// Reference: VT220 spec, xterm source code
    pub fn soft_reset(&mut self) {
        // DECSTR: Does NOT reset cursor position (per VT220 spec)
        // Reset pen (SGR)
        self.pen = Pen::default();
        // Reset modes
        self.modes.reverse_wrap = false;
        self.modes.theme_updates = false;
        self.modes.alternate_scroll = false;
        self.modes.follow_output = false;
        self.modes.inhibit_input_follow = false;
        self.modes.visibility_updates = false;
        self.modes.auto_repeat = true;
        self.modes.delete_sends_del = false;
        self.modes.backarrow_sends_bs = false;
        self.saved_modes.clear();
        self.sgr_stack.clear();
        self.attribute_extent = 0;
        self.sgr_overflow = 0;
        self.modes.size_updates = false;
        self.modes.insert_mode = false;
        self.modes.origin_mode = false;
        self.modes.auto_wrap = true;
        self.modes.reverse_video = false;
        self.modes.cursor_visible = true;
        self.modes.application_cursor_keys = false;
        self.modes.application_keypad = false;
        // Reset cursor style
        self.cursor = CursorAppearance::default();
        // Reset scroll region
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        // Reset character sets
        self.charset_g0 = Charset::Ascii;
        self.charset_g1 = Charset::Ascii;
        self.active_charset = 0;
        // Reset saved cursor
        self.saved_dec_cursor = None;
        // Reset keyboard modes
        self.keyboard.kitty_flags = 0;
        self.keyboard.kitty_stack.clear();
        self.keyboard.modify_other_keys = 0;
        // Reset hyperlink
        self.current_hyperlink = None;
        // Mark all dirty
        self.mark_all_dirty();
    }

    // Preserve explicit overrides across config reloads, even when their
    // current display color is identical to the configured default.
    fn replace_palette_entry(&mut self, index: u8, value: Option<Rgb>) -> bool {
        if self.custom_palette[index as usize] == value { return false; }
        let color = Color::Indexed(index);
        let before = self.color_to_rgba(&color, true);
        self.custom_palette[index as usize] = value;
        self.color_to_rgba(&color, true) != before
    }

    fn invalidate_palette(&mut self) {
        self.palette_changed = true;
        self.output_changed = true;
        self.mark_all_dirty();
    }

    pub fn set_palette_color(&mut self, index: u8, r: u8, g: u8, b: u8) {
        if self.replace_palette_entry(index, Some((r, g, b))) {
            self.invalidate_palette();
        }
    }

    /// Get palette color (OSC 4 query)
    pub fn get_palette_color(&self, index: u8) -> Rgb {
        self.custom_palette[index as usize].unwrap_or_else(|| {
            let [r, g, b, _] = self.color_to_rgba(&Color::Indexed(index), true);
            ((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
        })
    }

    pub fn reset_palette_color(&mut self, index: Option<u8>) {
        let indices = index.map_or(0..=255, |i| i..=i);
        let mut changed = false;
        for i in indices {
            changed |= self.replace_palette_entry(i, None);
        }
        if changed { self.invalidate_palette(); }
    }

    /// Check if a DEC private mode is set (for DECRQM)
    pub fn is_mode_set(&self, mode: u16) -> Option<bool> {
        match mode {
            1 => Some(self.modes.application_cursor_keys),
            5 => Some(self.modes.reverse_video),
            6 => Some(self.modes.origin_mode),
            7 => Some(self.modes.auto_wrap),
            8 => Some(self.modes.auto_repeat),
            66 => Some(self.modes.application_keypad),
            67 => Some(self.modes.backarrow_sends_bs),
            1037 => Some(self.modes.delete_sends_del),
            25 => Some(self.modes.cursor_visible),
            9 => Some(self.modes.mouse_mode == MouseMode::X10),
            1000 => Some(self.modes.mouse_mode == MouseMode::Normal),
            1002 => Some(self.modes.mouse_mode == MouseMode::ButtonEvent),
            1003 => Some(self.modes.mouse_mode == MouseMode::AnyEvent),
            1004 => Some(self.modes.send_focus_events),
            1005 => Some(self.modes.mouse_utf8),
            1006 => Some(self.modes.mouse_sgr),
            1016 => Some(self.modes.mouse_sgr_pixels),
            1049 => Some(self.alternate_screen.is_some()),
            2004 => Some(self.modes.bracketed_paste),
            45 => Some(self.modes.reverse_wrap),
            1010 => Some(!self.modes.follow_output),
            1011 => Some(self.scroll_on_input && !self.modes.inhibit_input_follow),
            1007 => Some(self.modes.alternate_scroll),
            2031 => Some(self.modes.theme_updates),
            2033 => Some(self.modes.visibility_updates),
            2048 => Some(self.modes.size_updates),
            2026 => Some(self.modes.synchronized_update),
            80 => Some(self.modes.sixel_display_mode),
            12 => Some(self.cursor.blink),
            47 | 1047 => Some(self.alternate_screen.is_some()),
            1015 => Some(self.modes.mouse_urxvt),
            1070 => Some(self.sixel_registers.is_none()),
            8452 => Some(self.modes.sixel_cursor_right),
            _ => None, // Unknown mode
        }
    }

    pub(super) fn push_sgr(&mut self, mask: u32) {
        // Count excess pushes so matching pops cannot consume an outer frame.
        if self.sgr_stack.len() == 10 {
            self.sgr_overflow = self.sgr_overflow.saturating_add(1);
        } else {
            self.sgr_stack.push((mask, self.pen.clone()));
        }
    }

    pub(super) fn pop_sgr(&mut self) {
        if self.sgr_overflow != 0 {
            self.sgr_overflow -= 1;
            return;
        }
        let Some((mask, saved)) = self.sgr_stack.pop() else { return };
        if mask == u32::MAX {
            let protected = self.protected();
            self.pen = saved;
            self.pen.attrs.set(CellAttrs::PROTECTED, protected);
            return;
        }
        for (code, attr) in [
            (1, CellAttrs::BOLD), (2, CellAttrs::DIM), (3, CellAttrs::ITALIC),
            (5, CellAttrs::BLINK), (7, CellAttrs::INVERSE), (8, CellAttrs::HIDDEN),
            (9, CellAttrs::STRIKE),
        ] {
            if mask & (1u32 << code) != 0 {
                self.pen.attrs.set(attr, saved.attrs.contains(attr));
            }
        }
        if mask & (1 << 4) != 0 || (mask & (1 << 21) != 0
            && (saved.underline_style == UnderlineStyle::Double || self.pen.underline_style == UnderlineStyle::Double))
        {
            self.set_underline_style(saved.underline_style);
        }
        if mask & (1 << 30) != 0 { self.pen.fg = saved.fg; }
        if mask & (1 << 31) != 0 { self.pen.bg = saved.bg; }
    }

    /// DEC rectangles are inclusive and one-based, relative to the margins in DECOM.
    /// One that starts outside the page is empty, as in xterm.
    pub(super) fn rectangle(&self, [top, left, bottom, right]: [usize; 4])
        -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)>
    {
        let (base, last) = if self.modes.origin_mode { self.scroll_region() } else { (0, self.rows - 1) };
        let start = base + top.saturating_sub(1);
        let end = if bottom == 0 { last + 1 } else { (base + bottom).min(last + 1) };
        let left = left.saturating_sub(1);
        let right = if right == 0 { self.cols } else { right.min(self.cols) };
        (start < end && left < right).then_some((start..end, left..right))
    }

    /// DECERA, DECSERA and DECFRA leave the cursor and line wrapping alone.
    pub(super) fn edit_rectangle(&mut self, rows: std::ops::Range<usize>, cols: std::ops::Range<usize>,
        fill: Option<char>, selective: bool)
    {
        let blank = self.blank_cell();
        let replacement = if let Some(ch) = fill {
            let charset = if self.active_charset == 0 { self.charset_g0 } else { self.charset_g1 };
            let ch = if charset == Charset::DecSpecial { map_dec_special(ch) } else { ch };
            Cell {
                grapheme: char_to_smolstr(ch), width: 1, hyperlink: None,
                fg: self.pen.fg, bg: self.pen.bg, attrs: self.pen.attrs,
                underline_style: self.pen.underline_style, underline_color: self.pen.underline_color,
            }
        } else {
            blank.clone()
        };
        for row in rows {
            // Repair a bisected wide glyph, but never extend a fill past the rectangle.
            let mut col = cols.start;
            let mut end = cols.end;
            if col > 0 && self.cell(row, col).width == 0 { col -= 1; }
            if end < self.cols && self.cell(row, end).width == 0 { end += 1; }
            let mut changed = false;
            while col < end {
                if selective && self.cell(row, col).attrs.contains(CellAttrs::PROTECTED) {
                    col += 1;
                    continue;
                }
                let start = col;
                while col < end {
                    let old = self.cell(row, col);
                    if selective && old.attrs.contains(CellAttrs::PROTECTED) { break; }
                    let mut space;
                    let target = if selective {
                        // DECSERA changes the character but keeps its rendition.
                        space = old.clone();
                        space.grapheme = SPACE.clone();
                        space.width = 1;
                        space.hyperlink = None;
                        space.attrs.remove(CellAttrs::IS_EMOJI | CellAttrs::WIDE_SPACER | CellAttrs::SIZED_TEXT);
                        &space
                    } else if cols.contains(&col) {
                        &replacement
                    } else {
                        &blank
                    };
                    if old != target {
                        *self.cell_mut(row, col) = target.clone();
                        changed = true;
                    }
                    col += 1;
                }
                self.remove_images_at_cell(row, start, col - start);
            }
            if changed {
                self.output_changed = true;
                self.mark_edited(row);
            }
        }
    }

    /// Copy bottom-up when moving down, so overlapping copies need only one row of scratch.
    pub(super) fn copy_rectangle(&mut self, rows: std::ops::Range<usize>, cols: std::ops::Range<usize>,
        top: usize, left: usize)
    {
        let Some((dest_rows, dest_cols)) = self.rectangle([top, left, 0, 0]) else { return };
        let height = rows.len().min(dest_rows.len());
        let width = cols.len().min(dest_cols.len());
        let left = dest_cols.start;
        let end = left + width;
        let mut line = Vec::with_capacity(width);
        for i in 0..height {
            let offset = if dest_rows.start > rows.start { height - i - 1 } else { i };
            let dest = dest_rows.start + offset;
            line.clear();
            line.extend_from_slice(&self.screen_row(rows.start + offset)[cols.start..cols.start + width]);
            if line[0].width == 0 { line[0] = self.blank_cell(); }
            if line[width - 1].width == 2 { line[width - 1] = self.blank_cell(); }
            self.remove_images_at_cell(dest, left, width);
            if self.screen_row(dest)[left..end] == line { continue; }
            self.clear_wide_char_at(dest, left);
            self.clear_wide_char_at(dest, end - 1);
            self.cells[dest][left..end].clone_from_slice(&line);
            self.mark_edited(dest);
            self.output_changed = true;
        }
    }

    pub(super) fn change_rectangle_attrs(&mut self, rows: std::ops::Range<usize>,
        cols: std::ops::Range<usize>, set: CellAttrs, clear: CellAttrs, toggle: CellAttrs)
    {
        for row in rows.clone() {
            let stream = self.attribute_extent != 2;
            let mut start = if stream && row > rows.start { 0 } else { cols.start };
            let mut end = if stream && row + 1 < rows.end { self.cols } else { cols.end };
            // Compact rows do not distinguish typed trailing spaces from padding.
            // Follow the same content boundary as reflow, keeping interior spaces.
            if stream {
                end = end.min(row_content_len(self.screen_row(row)));
                if start >= end { continue; }
            }
            if start > 0 && self.cell(row, start).width == 0 { start -= 1; }
            if end < self.cols && self.cell(row, end).width == 0 { end += 1; }
            let mut changed = false;
            for col in start..end {
                let old = self.cell(row, col).attrs;
                let attrs = ((old - clear) | set) ^ toggle;
                if attrs == old { continue; }
                let cell = self.cell_mut(row, col);
                cell.attrs = attrs;
                if (old ^ attrs).contains(CellAttrs::UNDERLINE) {
                    cell.underline_style = if attrs.contains(CellAttrs::UNDERLINE) {
                        UnderlineStyle::Single
                    } else { UnderlineStyle::None };
                }
                changed = true;
            }
            if changed {
                self.mark_dirty(row);
                self.output_changed = true;
            }
        }
    }

    pub(super) fn rectangle_sgr(&self, rows: std::ops::Range<usize>, cols: std::ops::Range<usize>) -> String {
        let first = self.cell(rows.start, cols.start);
        let mut common = Pen {
            attrs: first.attrs,
            fg: first.fg,
            bg: first.bg,
            underline_style: first.underline_style,
            underline_color: first.underline_color,
        };
        for row in rows {
            for col in cols.clone() {
                let cell = self.cell(row, col);
                common.attrs &= cell.attrs;
                if cell.fg != common.fg { common.fg = Color::Default; }
                if cell.bg != common.bg { common.bg = Color::Default; }
                if cell.underline_style != common.underline_style { common.underline_style = UnderlineStyle::None; }
                if cell.underline_color != common.underline_color { common.underline_color = None; }
                if common == Pen::default() { return "0".into(); }
            }
        }
        Self::format_sgr(&common)
    }

    /// The current SGR state as SGR parameters (for DECRQSS), starting
    /// with 0 so that replaying it reproduces the state exactly
    pub fn pen_sgr(&self) -> String {
        Self::format_sgr(&self.pen)
    }

    fn format_sgr(pen: &Pen) -> String {
        let mut sgr = vec!["0".to_string()];
        for (attr, code) in [
            (CellAttrs::BOLD, "1"),
            (CellAttrs::DIM, "2"),
            (CellAttrs::ITALIC, "3"),
            (CellAttrs::BLINK, "5"),
            (CellAttrs::INVERSE, "7"),
            (CellAttrs::HIDDEN, "8"),
            (CellAttrs::STRIKE, "9"),
            (CellAttrs::OVERLINE, "53"),
        ] {
            if pen.attrs.contains(attr) {
                sgr.push(code.into());
            }
        }
        match pen.underline_style {
            UnderlineStyle::None => {}
            UnderlineStyle::Single => sgr.push("4".into()),
            UnderlineStyle::Double => sgr.push("4:2".into()),
            UnderlineStyle::Curly => sgr.push("4:3".into()),
            UnderlineStyle::Dotted => sgr.push("4:4".into()),
            UnderlineStyle::Dashed => sgr.push("4:5".into()),
        }
        let color = |base: u16, color: &Color| match *color {
            Color::Default => None,
            Color::Indexed(i) if i < 8 && base != 58 => Some((base - 8 + u16::from(i)).to_string()),
            Color::Indexed(i) if i < 16 && base != 58 => Some((base + 44 + u16::from(i)).to_string()),
            Color::Indexed(i) => Some(format!("{base};5;{i}")),
            Color::Rgb(r, g, b) => Some(format!("{base};2;{r};{g};{b}")),
        };
        sgr.extend(color(38, &pen.fg));
        sgr.extend(color(48, &pen.bg));
        sgr.extend(pen.underline_color.as_ref().and_then(|c| color(58, c)));
        sgr.join(";")
    }

    /// Get scroll region top/bottom (for DECRQSS)
    pub fn scroll_region_1based(&self) -> (usize, usize) {
        (self.scroll_top + 1, self.scroll_bottom + 1)
    }

    /// Repeat last character (CSI b / REP)
    pub fn repeat_char(&mut self, n: usize) {
        let ch = self.last_char;
        if ch == '\0' || n == 0 { return; }
        self.output_changed = true;
        for _ in 0..n {
            self.put_char(ch);
        }
    }

    /// Set scroll region (CSI r / DECSTBM)
    /// top, bottom are 1-indexed. 0 is treated as default value.
    pub fn set_scroll_region(&mut self, top: usize, bottom: usize) {
        let top = if top == 0 { 1 } else { top };
        let bottom = if bottom == 0 { self.rows } else { bottom };

        // Convert to 0-indexed
        let top = (top - 1).min(self.rows - 1);
        let bottom = (bottom - 1).min(self.rows - 1);

        if top >= bottom {
            // Invalid region: ignored entirely, the cursor stays (xterm)
            return;
        }
        self.scroll_top = top;
        self.scroll_bottom = bottom;
        // Move cursor to home (respecting DECOM)
        if self.modes.origin_mode {
            self.cursor_row = self.scroll_top;
        } else {
            self.cursor_row = 0;
        }
        self.cursor_col = 0;
    }

    /// Get scroll region
    pub fn scroll_region(&self) -> (usize, usize) {
        (self.scroll_top, self.scroll_bottom)
    }

    /// Move the screen's image placements out, leaving the virtual ones
    /// (Unicode placeholder definitions belong to no screen). Kitty spec:
    /// the alternate screen starts without images, and the main screen's
    /// return with its text.
    fn take_screen_placements(&mut self) -> Vec<ImagePlacement> {
        let (virtual_, screen) = std::mem::take(&mut self.image_placements)
            .into_iter()
            .partition(|p| p.is_virtual);
        self.image_placements = virtual_;
        screen
    }

    pub(super) fn last_printed(&self) -> char { self.last_char }

    /// Drop the alternate screen's placements and bring back the main ones.
    fn restore_screen_placements(&mut self, main: Vec<ImagePlacement>) {
        self.placement_added = true;
        self.image_placements.retain(|p| p.is_virtual);
        // Virtual definitions created on the alternate screen share the
        // placement budget with the restored main screen.
        let excess = (main.len() + self.image_placements.len()).saturating_sub(MAX_IMAGE_PLACEMENTS);
        self.image_placements.drain(..excess);
        self.image_placements.extend(main);
    }

    /// Switch to alternate screen buffer (?1049 set)
    pub fn enter_alternate_screen(&mut self) {
        if self.alternate_screen.is_none() {
            // Save DECSC cursor before switching (per xterm ?1049 spec)
            self.save_dec_cursor();
        }
        if self.enter_alternate_screen_1047() {
            // 1049 inherits the active position, including pending wrap.
            self.pen = Pen::default();
        }
    }

    /// Switch to alternate screen without cursor save (?1047 set).
    /// Returns whether the main screen was shown before.
    pub fn enter_alternate_screen_1047(&mut self) -> bool {
        self.note_edit(0);
        if self.alternate_screen.is_some() { return false; }
        let saved = AlternateScreen {
            saved_dec_cursor: self.saved_dec_cursor.take(),
            cols: self.cols,
            rows: self.rows,
            cells: std::mem::take(&mut self.cells),
            wrapped_lines: std::mem::take(&mut self.wrapped_lines),
            cursor_row: self.cursor_row,
            cursor_col: self.cursor_col,
            pen: self.pen.clone(),
            scroll_top: self.scroll_top,
            scroll_bottom: self.scroll_bottom,
            charset_g0: self.charset_g0,
            charset_g1: self.charset_g1,
            active_charset: self.active_charset,
            modes_snapshot: ModeSnapshot {
                origin_mode: self.modes.origin_mode,
                insert_mode: self.modes.insert_mode,
                reverse_video: self.modes.reverse_video,
                auto_wrap: self.modes.auto_wrap,
            },
            image_placements: self.take_screen_placements(),
            keyboard: (
                std::mem::take(&mut self.keyboard.kitty_flags),
                std::mem::take(&mut self.keyboard.kitty_stack),
            ),
        };
        self.alternate_screen = Some(saved);
        self.saved_dec_cursor = self.inactive_alt_cursor.take();
        self.cells = vec![Row::blank(self.cols); self.rows].into();
        self.wrapped_lines = vec![false; self.rows].into();
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.mark_all_dirty();
        true
    }

    /// Return to main screen buffer (?1049 reset)
    pub fn leave_alternate_screen(&mut self) {
        self.show_main_screen(true);
    }

    /// Return from alternate screen (?1047 reset)
    pub fn leave_alternate_screen_1047(&mut self) {
        self.show_main_screen(false);
    }

    /// `restore` also brings back the modes and the DECSC cursor (?1049).
    fn show_main_screen(&mut self, restore: bool) {
        let Some(saved) = self.alternate_screen.take() else {
            // xterm restores the cursor even when already on the main screen.
            if restore { self.restore_dec_cursor(); }
            return;
        };
        self.note_edit(0);
        self.inactive_alt_cursor = self.saved_dec_cursor.take();
        self.saved_dec_cursor = saved.saved_dec_cursor;
        let (cols, rows) = (self.cols, self.rows);
        // Damage and pending scroll copies belong to the alternate screen.
        self.dirty_rows.resize(saved.rows, true);
        self.mark_all_dirty();
        self.cols = saved.cols;
        self.rows = saved.rows;
        self.cells = saved.cells;
        self.wrapped_lines = saved.wrapped_lines;
        self.cursor_row = saved.cursor_row;
        self.cursor_col = saved.cursor_col;
        self.pen = saved.pen;
        self.scroll_top = saved.scroll_top;
        self.scroll_bottom = saved.scroll_bottom;
        self.charset_g0 = saved.charset_g0;
        self.charset_g1 = saved.charset_g1;
        self.active_charset = saved.active_charset;
        if restore {
            self.modes.origin_mode = saved.modes_snapshot.origin_mode;
            self.modes.insert_mode = saved.modes_snapshot.insert_mode;
            self.modes.reverse_video = saved.modes_snapshot.reverse_video;
            self.modes.auto_wrap = saved.modes_snapshot.auto_wrap;
        }
        self.restore_screen_placements(saved.image_placements);
        (self.keyboard.kitty_flags, self.keyboard.kitty_stack) = saved.keyboard;
        if restore { self.restore_dec_cursor(); }
        // History is reflowed only now, so every search hit may move.
        if (cols, rows) != (self.cols, self.rows) { self.edited_from = 0; }
        self.resize(cols, rows);
        self.mark_all_dirty();
    }

    pub fn pointer_shape(&self) -> super::pointer_shape::PointerShape {
        self.pointers[self.is_alternate_screen() as usize].last().copied().unwrap_or_default()
    }

    pub fn is_alternate_screen(&self) -> bool {
        self.alternate_screen.is_some()
    }

    /// Insert lines (CSI L)
    /// Operates within scroll region
    pub fn insert_lines(&mut self, n: usize) {
        let bottom = self.scroll_bottom;
        // Do nothing if cursor is outside scroll region
        if self.cursor_row < self.scroll_top || self.cursor_row > bottom {
            return;
        }
        // The cursor moves to the left margin (VT510, xterm)
        self.cursor_col = 0;
        let n = n.min(bottom - self.cursor_row + 1);
        self.break_wrap_above(self.cursor_row);

        // Shift down
        self.discard_moved_output(self.cursor_row, bottom);
        self.rotate_rows(self.cursor_row, bottom, bottom + 1 - self.cursor_row - n);
        self.wrapped_lines[bottom] = false;
        self.move_sixel_rows(self.cursor_row, bottom, n, false);

        // Clear inserted rows (using current background)
        for row in self.cursor_row..(self.cursor_row + n) {
            self.clear_row_with_bg(row);
            self.wrapped_lines[row] = false;
        }

        // Mark affected rows as dirty
        for row in self.cursor_row..=bottom {
            self.mark_edited(row);
        }
    }

    // ========== Image placement ==========

    /// Place an image onto the grid.
    ///
    /// Return IDs whose last placement was covered at the same z-index.
    /// Reclaim anonymous frames immediately, but keep named images available
    /// for later placement until explicitly deleted or evicted.
    pub fn place_image(
        &mut self,
        id: u32,
        placement_id: u32,
        pixel_width: u32,
        pixel_height: u32,
        cell_width: u32,
        cell_height: u32,
        mode: ImageMode,
        display_cols: u32,
        display_rows: u32,
        z_index: i32,
        offset_x: u32,
        offset_y: u32,
        src_x: u32,
        src_y: u32,
        src_w: u32,
        src_h: u32,
    ) -> Vec<u32> {
        if cell_width == 0 || cell_height == 0 {
            log::warn!("place_image: cell size not set, skipping placement");
            return Vec::new();
        }

        let mut placement = ImagePlacement {
            id,
            row: self.cursor_row as u64,
            col: self.cursor_col,
            width_cells: 0,
            height_cells: 0,
            pixel_width,
            pixel_height,
            clipped_top: 0,
            clipped_bottom: 0,
            named: matches!(mode, ImageMode::Kitty { named: true, .. }),
            is_sixel: matches!(mode, ImageMode::SixelBelow | ImageMode::SixelRight | ImageMode::SixelDisplay),
            screen_fixed: matches!(mode, ImageMode::SixelDisplay),
            z: z_index,
            offset_x: offset_x.min(cell_width - 1),
            offset_y: offset_y.min(cell_height - 1),
            src_x,
            src_y,
            src_w,
            src_h,
            req_cols: display_cols,
            req_rows: display_rows,
            is_virtual: false,
            placement_id,
            parent_id: 0,
            parent_placement_id: 0,
            rel_h: 0,
            rel_v: 0,
        };
        if placement.is_sixel { self.image_cell_size = Some((cell_width, cell_height)); }
        let (width_cells, height_cells) = placement.cells(cell_width, cell_height);
        (placement.width_cells, placement.height_cells) = (width_cells, height_cells);

        // Decoded images already obey this limit on each pixel axis. Apply
        // the same bound to explicit display sizes before moving the cursor.
        if width_cells > 16_384 || height_cells > 16_384 {
            return Vec::new();
        }

        // Kitty C=1 suppresses cursor movement, not scrolling. Keep the
        // pending wrap on the cursor but anchor to the last visible cell.
        let stay = placement.screen_fixed || matches!(mode, ImageMode::Kitty { no_cursor_move: true, .. });
        if !stay { self.resolve_pending_wrap(); }
        if !placement.screen_fixed {
            placement.row = self.scrollback_total + self.cursor_row as u64;
            placement.col = self.cursor_col.min(self.cols - 1);
        }
        // Only the last numbered C=1 placement can be replaced without changing
        // stacking order, moving the cursor or creating another placement.
        if stay && placement.named && placement_id != 0
            && self.image_placements.last() == Some(&placement)
        {
            return Vec::new();
        }

        log::info!(
            "place_image: id={} at ({},{}) {}x{} cells, C={}",
            id,
            self.cursor_row,
            self.cursor_col,
            width_cells,
            height_cells,
            u8::from(stay)
        );

        let mut superseded: Vec<u32> = Vec::new();
        // Spec: a placement with the same image and placement id replaces
        // the earlier one (moving or resizing it without flicker).
        self.remove_placement(id, placement_id);

        let row_end = placement.row + height_cells as u64;
        let col_end = placement.col + width_cells;
        // Cell coverage can retire anonymous video frames, but is no
        // proof of opacity and must never delete a named Kitty layer.
        if !placement.named {
            self.image_placements.retain(|p| {
                if !p.named && p.screen_fixed == placement.screen_fixed && !p.is_virtual && p.z == z_index && p.is_sixel == placement.is_sixel
                    && p.row >= placement.row && p.row + p.height_cells as u64 <= row_end
                    && p.col >= placement.col && p.col + p.width_cells <= col_end
                {
                    superseded.push(p.id);
                    return false;
                }
                true
            });
        }
        let mut placed = true;
        if !stay {
            // Kitty and Sixel mode 8452 leave the cursor just to the right
            // on the last row. Resolve wrapping before scrolling so a
            // placement ending on the bottom row need not scroll twice.
            let right = self.cursor_col + width_cells;
            let beside = matches!(mode, ImageMode::Kitty { no_cursor_move: false, .. } | ImageMode::SixelRight) && right < self.cols;
            let target_cursor_row = self.cursor_row + height_cells - usize::from(beside);
            let inside = (self.scroll_top..=self.scroll_bottom).contains(&self.cursor_row);
            let bottom = if inside { self.scroll_bottom } else { self.rows - 1 };
            let non_scrollback_region = self.scroll_top > 0
                || self.scroll_bottom + 1 < self.rows
                || self.alternate_screen.is_some();
            let mut deferred = if !placement.is_sixel && inside && target_cursor_row > bottom && non_scrollback_region {
                Some(placement)
            } else {
                self.push_placement(placement);
                None
            };
            if inside && target_cursor_row > bottom {
                let scroll_needed = target_cursor_row - bottom;
                let region_height = self.scroll_bottom - self.scroll_top + 1;
                let mut remaining = scroll_needed;
                while remaining > 0 {
                    let batch = region_height.min(remaining);
                    self.scroll_up(batch);
                    remaining -= batch;
                }
                // The text moved even if the image left a one-row region
                // entirely and no placement reports the change.
                self.output_changed = true;
                if let Some(mut p) = deferred.take() {
                    let room = self.cursor_row - self.scroll_top;
                    let clipped = scroll_needed.saturating_sub(room);
                    if clipped < p.height_cells {
                        p.row = self.scrollback_total + (self.cursor_row - (scroll_needed - clipped)) as u64;
                        p.height_cells -= clipped;
                        p.clipped_top += clipped;
                        self.push_placement(p);
                    } else {
                        placed = false;
                    }
                }
            }
            self.cursor_row = target_cursor_row.min(bottom);
            self.cursor_col = if beside { right } else { 0 };
        } else {
            self.push_placement(placement);
        }

        // The new image changes the pixels of the rows it covers. Without
        // this a pane that prints nothing after the image (yazi's preview,
        // `img2sixel; sleep`) is never redrawn and the image stays unseen.
        if placed {
            if let Some(p) = self.image_placements.last() {
                let top = if p.screen_fixed { p.row + self.scrollback_total } else { p.row };
                self.mark_image_rows_dirty(&[(top, p.covered_rows())]);
            }
        }

        // A covered placement can share its pixel data with another placement.
        superseded.retain(|id| !self.references_image(*id));
        superseded
    }

    /// The parent a relative placement names: placement `placement_id` of
    /// image `id`, or any placement of it for 0. Virtual placements are not
    /// supported as parents.
    pub fn find_parent(&self, id: u32, placement_id: u32) -> Option<&ImagePlacement> {
        self.image_placements.iter().find(|p| {
            p.named && p.id == id && !p.is_virtual && (placement_id == 0 || p.placement_id == placement_id)
        })
    }

    /// Spec: reject a relative placement (`id`, `placement_id`) under
    /// `parent` that would close a cycle (ECYCLE) or exceed the chain depth
    /// (ETOODEEP; at least 8 must be allowed).
    pub fn check_relative_chain(
        &self,
        id: u32,
        placement_id: u32,
        parent: &ImagePlacement,
    ) -> Result<(), &'static str> {
        const MAX_DEPTH: usize = 16;
        let mut current = parent;
        for _ in 0..MAX_DEPTH {
            if placement_id != 0 && current.id == id && current.placement_id == placement_id {
                return Err("ECYCLE:relative placement would form a cycle");
            }
            if current.parent_id == 0 {
                return Ok(());
            }
            match self.find_parent(current.parent_id, current.parent_placement_id) {
                Some(next) => current = next,
                None => return Ok(()),
            }
        }
        Err("ETOODEEP:relative placement chain is too deep")
    }

    /// Origin (row, col) of placement `placement_id` of image `id`
    pub fn placement_origin(&self, id: u32, placement_id: u32) -> Option<(u64, usize)> {
        (placement_id != 0)
            .then(|| self.find_parent(id, placement_id).map(|p| (p.row, p.col)))
            .flatten()
    }

    /// Reapply each offset to its immediate parent. Translating the chain
    /// by a single delta loses negative offsets clamped at the top or left.
    pub fn move_relative_children(&mut self, id: u32, placement_id: u32, old: (u64, usize), new: (u64, usize)) {
        if new == old {
            return;
        }
        let mut parents = vec![(id, placement_id, new)];
        let mut moved = std::collections::HashSet::new();
        while let Some((pid, ppid, (row, col))) = parents.pop() {
            for (i, p) in self.image_placements.iter_mut().enumerate() {
                let child = p.parent_id == pid && (p.parent_placement_id == 0 || p.parent_placement_id == ppid);
                // With Q=0 a descendant can also match the parent of
                // the placement whose position was just set explicitly.
                if child && !p.is_virtual && (p.id, p.placement_id) != (id, placement_id) && moved.insert(i) {
                    p.row = row.saturating_add_signed(p.rel_v as i64);
                    p.col = col.saturating_add_signed(p.rel_h as isize);
                    parents.push((p.id, p.placement_id, (p.row, p.col)));
                }
            }
        }
        self.mark_all_dirty();
    }

    /// Drop orphaned placements and optionally recompute offsets after reflow. With Q=0
    /// the parent is any placement of the image, so a chain may otherwise
    /// resolve to itself once its root is gone. A breadth-first walk down
    /// from the roots visits each placement once.
    fn resolve_relative_placements(placements: &mut Vec<ImagePlacement>, reposition: bool) -> bool {
        if placements.iter().all(|p| p.parent_id == 0) {
            return false;
        }
        let mut children: std::collections::HashMap<u32, Vec<usize>> = Default::default();
        for (i, p) in placements.iter().enumerate() {
            if p.parent_id != 0 {
                children.entry(p.parent_id).or_default().push(i);
            }
        }
        let mut anchored: Vec<bool> = placements.iter().map(|p| p.parent_id == 0).collect();
        let mut queue: std::collections::VecDeque<usize> = (0..placements.len()).filter(|&i| anchored[i]).collect();
        while let Some(i) = queue.pop_front() {
            let parent = &placements[i];
            if parent.is_virtual {
                continue;
            }
            let (id, pid, row, col) = (parent.id, parent.placement_id, parent.row, parent.col);
            for &c in children.get(&id).map_or(&[][..], Vec::as_slice) {
                let ppid = placements[c].parent_placement_id;
                if !anchored[c] && (ppid == 0 || ppid == pid) {
                    if reposition {
                        let child = &mut placements[c];
                        child.row = row.saturating_add_signed(child.rel_v as i64);
                        child.col = col.saturating_add_signed(child.rel_h as isize);
                    }
                    anchored[c] = true;
                    queue.push_back(c);
                }
            }
        }
        let mut index = 0;
        let before = placements.len();
        placements.retain(|_| {
            index += 1;
            anchored[index - 1]
        });
        placements.len() != before
    }

    /// Remove relative placements whose parent is gone, and theirs.
    /// Returns whether any were removed.
    pub fn remove_orphaned_placements(&mut self) -> bool {
        Self::resolve_relative_placements(&mut self.image_placements, false)
    }

    /// Place a decoded sixel image. With DECSDM (?80) it goes to the
    /// top-left corner and neither scrolls nor moves the cursor. Otherwise
    /// it goes at the cursor, which then moves below it, or with ?8452 to
    /// its right on its last row, as xterm does.
    pub fn place_sixel(&mut self, id: u32, width: u32, height: u32, cell_w: u32, cell_h: u32) -> Vec<u32> {
        let place = |grid: &mut Self, mode| {
            grid.place_image(id, 0, width, height, cell_w, cell_h, mode, 0, 0,
                0, // z=0: removed by text writes (yazi preview clear)
                0, 0, 0, 0, 0, 0)
        };
        if self.modes.sixel_display_mode {
            let cursor = (self.cursor_row, self.cursor_col);
            (self.cursor_row, self.cursor_col) = (0, 0);
            let superseded = place(self, ImageMode::SixelDisplay);
            (self.cursor_row, self.cursor_col) = cursor;
            return superseded;
        }
        let mode = if self.modes.sixel_cursor_right { ImageMode::SixelRight } else { ImageMode::SixelBelow };
        place(self, mode)
    }

    /// Re-key internal placements without changing their pixels or stacking order.
    pub(super) fn rename_image(&mut self, old: u32, new: u32) {
        let saved = self.alternate_screen.iter_mut().flat_map(|alt| &mut alt.image_placements);
        for placement in self.image_placements.iter_mut().chain(saved) {
            if placement.id == old { placement.id = new; }
        }
    }

    /// Filter both screens. Returns whether the visible screen changed.
    pub fn retain_image_placements(&mut self, keep: impl Fn(u32) -> bool) -> bool {
        // A replacement or eviction invalidates dependent placements
        // before a later command can reuse the same ID on either screen.
        let retain = |placements: &mut Vec<ImagePlacement>| {
            let count = placements.len();
            placements.retain(|p| keep(p.id));
            if placements.len() == count { return false; }
            Self::resolve_relative_placements(placements, false);
            true
        };
        if let Some(alt) = &mut self.alternate_screen {
            retain(&mut alt.image_placements);
        }
        retain(&mut self.image_placements)
    }

    /// Add a placement, dropping the oldest beyond `MAX_IMAGE_PLACEMENTS`.
    pub fn push_placement(&mut self, placement: ImagePlacement) {
        if self.image_placements.len() >= MAX_IMAGE_PLACEMENTS {
            let excess = self.image_placements.len() + 1 - MAX_IMAGE_PLACEMENTS;
            self.image_placements.drain(..excess);
            self.mark_images_dirty();
        }
        self.placement_added = true;
        self.output_changed = true;
        self.image_placements.push(placement);
    }

    /// Remove the placement `placement_id` of image `id` (none for id 0).
    pub fn remove_placement(&mut self, id: u32, placement_id: u32) {
        if placement_id == 0 {
            return;
        }
        let mut removed = Vec::new();
        self.image_placements.retain(|p| {
            let keep = p.is_virtual || p.id != id || p.placement_id != placement_id;
            if !keep {
                let top = if p.screen_fixed { p.row + self.scrollback_total } else { p.row };
                removed.push((top, p.covered_rows()));
            }
            keep
        });
        self.mark_image_rows_dirty(&removed);
    }

    /// Whether any placement, including those of the main screen kept while
    /// the alternate screen is shown, still shows image `id`.
    pub fn placed_image_ids(&self) -> std::collections::HashSet<u32> {
        let alt = self.alternate_screen.iter().flat_map(|alt| &alt.image_placements);
        self.image_placements.iter().chain(alt).map(|p| p.id).collect()
    }

    /// Whether any placement, on either screen, shows image `id`
    pub fn references_image(&self, id: u32) -> bool {
        self.image_placements.iter().any(|p| p.id == id)
            || self
                .alternate_screen
                .as_ref()
                .is_some_and(|alt| alt.image_placements.iter().any(|p| p.id == id))
    }

    /// Resize grid with reflow
    ///
    /// When column count changes, text is reflowed (re-wrapped) to fit the new width.
    /// Wrapped lines (soft wraps) are joined into logical lines and re-split.
    /// Alternate screen is not reflowed (standard behavior).
    pub fn resize(&mut self, new_cols: usize, new_rows: usize) {
        self.resize_tracking(new_cols, new_rows, &mut [None; 5]);
    }

    /// Follow a new font size, also with images on the hidden main screen.
    pub(super) fn set_image_cell_size(&mut self, (old_width, old_height): (u32, u32), (width, height): (u32, u32)) {
        self.image_cell_size = Some((width, height));
        if (old_width, old_height) == (width, height) { return; }
        let scale = |offset: u32, old: u32, new: u32| {
            ((offset * new + old / 2) / old.max(1)).min(new.saturating_sub(1))
        };
        let saved = self.alternate_screen.iter_mut().flat_map(|alt| &mut alt.image_placements);
        for p in self.image_placements.iter_mut().chain(saved) {
            p.offset_x = scale(p.offset_x, old_width, width);
            p.offset_y = scale(p.offset_y, old_height, height);
        }
    }

    /// Passive positions relative to the oldest retained line, before and
    /// after resize. Unlike cursor marks they never cause rows to be kept.
    pub(super) fn resize_tracking(&mut self, new_cols: usize, new_rows: usize,
        positions: &mut [Option<(usize, usize)>; 5],
    ) {
        let new_cols = new_cols.clamp(MIN_COLUMNS, MAX_COLUMNS);
        let new_rows = new_rows.max(1);
        let oldest = self.scrollback_total - self.scrollback.len() as u64;
        // Inline images consume whole rows. Keep their previous heights until
        // reflow has accounted for the space the producer originally left.
        let mut height_changed = false;
        if let Some((w, h)) = self.image_cell_size {
            for p in &mut self.image_placements {
                let (cols, rows) = p.cells(w, h);
                p.width_cells = cols;
                if !p.is_virtual && self.alternate_screen.is_none() && !p.screen_fixed && p.parent_id == 0 {
                    height_changed |= p.height_cells != rows;
                } else {
                    p.height_cells = rows;
                }
            }
        }
        if new_cols == self.cols && new_rows == self.rows && !height_changed {
            return;
        }

        let old_cols = self.cols;
        let old_rows = self.rows;

        let mut reflowed = false;
        if (new_cols != old_cols || height_changed) && self.alternate_screen.is_none() {
            // === Reflow needed ===
            reflowed = self.reflow_resize(new_cols, new_rows, height_changed, positions);
        } else {
            // === Column count unchanged or alternate screen: simple resize ===
            // Keep the cursor row on screen when the main screen gets shorter:
            // rows above it go to history, only rows below it are dropped.
            let pushed = (self.cursor_row + 1).saturating_sub(new_rows);
            if pushed > 0 && self.alternate_screen.is_none() {
                self.scroll_top = 0;
                self.scroll_bottom = self.rows - 1;
                self.scroll_up(pushed);
                self.cursor_row -= pushed;
                if let Some(saved) = &mut self.saved_dec_cursor {
                    saved.row = saved.row.saturating_sub(pushed);
                }
            }
            self.cells.resize_with(new_rows, Row::default);
            for row in &mut self.cells {
                row.resize_columns(new_cols);
            }
            self.cols = new_cols;
            self.rows = new_rows;

            // Resize wrapped_lines
            self.wrapped_lines.resize(new_rows, false);
        }

        if !reflowed {
            if !self.is_alternate_screen() {
                let limit = self.scrollback_total + new_rows as u64;
                self.shell.commands.retain(|cmd| cmd.iter().all(|&(r, _)| r < limit));
                for (_, c) in self.shell.commands.iter_mut().flatten() { *c = (*c).min(new_cols); }
                for pos in self.shell.output.iter_mut().chain([&mut self.shell.pending_prompt, &mut self.shell.input]) {
                    *pos = pos.filter(|&(r, _)| r < limit).map(|(r, c)| (r, c.min(new_cols)));
                }
            }
            let lost = self.scrollback_total - self.scrollback.len() as u64 - oldest;
            for mark in positions {
                *mark = mark.and_then(|(r, c)| {
                    let r = r.checked_sub(lost as usize)?;
                    (r < self.scrollback.len() + new_rows && c < new_cols).then_some((r, c))
                });
            }
        }

        // Keep cursor position within new size. Column `cols` is a pending
        // wrap: reflow maps it deliberately, and an unchanged width keeps it.
        self.cursor_row = self.cursor_row.min(new_rows.saturating_sub(1));
        let pending_wrap = self.cursor_col == new_cols && (reflowed || new_cols == old_cols);
        if !pending_wrap {
            self.cursor_col = self.cursor_col.min(new_cols.saturating_sub(1));
        }

        // Update scroll region
        self.scroll_top = 0;
        self.scroll_bottom = new_rows.saturating_sub(1);

        // The saved main screen is resized on restore. Screen-relative
        // Sixel images and virtual definitions do not follow text reflow.
        if !reflowed && new_rows < old_rows {
            self.image_placements.retain(|p| p.is_virtual || p.screen_fixed || p.parent_id != 0
                || p.row < self.scrollback_total + new_rows as u64);
        }
        if reflowed || new_rows < old_rows {
            Self::resolve_relative_placements(&mut self.image_placements, reflowed);
        }

        // Clear row pool if column count changed (old rows have wrong size)
        if new_cols != old_cols {
            self.row_pool.clear();
            // Keep the tab stops set so far; new columns get the default
            // stop every 8 columns
            let old = self.tab_stops.len();
            self.tab_stops.resize(new_cols, false);
            for i in old..new_cols {
                self.tab_stops[i] = i % 8 == 0;
            }
        }

        // Resize dirty_rows and mark all dirty
        self.dirty_rows.resize(new_rows, true);
        self.mark_all_dirty();
    }

    /// First screen row of the input that a line editor redraws by itself.
    /// It expects its rows where it left them: wrapping them again leaves
    /// copies of the prompt behind or makes it erase the output above.
    fn edited_row(&self) -> Option<usize> {
        if !self.line_editor { return None; }
        let mut row = self.cursor_row;
        while row > 0 && self.wrapped_lines[row - 1] { row -= 1; }
        // A marked prompt can span several lines.
        if self.shell.click.is_some() {
            if let Some((prompt, _)) = self.shell.pending_prompt {
                row = row.min(prompt.saturating_sub(self.scrollback_total) as usize);
            }
        }
        Some(row)
    }

    /// Perform reflow resize: re-wrap all lines to new column width
    /// Returns whether the cursor was mapped through the reflow (the
    /// padding-only fast path leaves it in place).
    fn reflow_resize(&mut self, new_cols: usize, new_rows: usize, height_changed: bool, positions: &mut [Option<(usize, usize)>; 5]) -> bool {
        // A width change that touches only blank padding needs no line
        // reconstruction. Reject cuts through wide cells or styled spans.
        if !height_changed && new_cols > 0 && new_rows == self.rows && self.scrollback.len() <= self.max_scrollback
            && self.image_placements.iter().all(|p| p.screen_fixed || p.is_virtual || p.parent_id != 0 || p.col < new_cols)
            && !self.scrollback_wrapped.iter().chain(&self.wrapped_lines).any(|&v| v)
            && self.scrollback.iter().chain(&self.cells).all(|row| {
                if let Some(cells) = row.cells.get() {
                    return cells.get(new_cols..).is_none_or(|tail| !tail.iter().any(is_content_cell))
                        && cells.get(new_cols - 1).is_none_or(|cell| cell.width != 2);
                }
                row.rich_end() <= new_cols
                    && row.ascii.get(new_cols..).is_none_or(|tail| tail.iter().all(|&b| b == b' '))
            })
        {
            for row in self.scrollback.iter_mut().chain(&mut self.cells) {
                row.resize_columns(new_cols);
            }
            self.cols = new_cols;
            return false;
        }
        // 1. Collect all logical lines (scrollback + screen)
        //    A logical line = sequence of physical rows joined by wrapped flags
        let history_len = self.scrollback.len();
        let edited = self.edited_row().map_or(usize::MAX, |row| history_len + row);
        let oldest_line = self.scrollback_total.saturating_sub(history_len as u64);

        // Walk image anchors once in source order without changing draw order.
        // Relative children are positioned from their parents after reflow.
        let mut placements = std::mem::take(&mut self.image_placements);
        let mut anchors = Vec::new();
        // End of the current image block in source and destination rows.
        let (mut source_end, mut dest_end) = (0usize, 0usize);
        for (i, p) in placements.iter_mut().enumerate() {
            if p.screen_fixed || p.is_virtual || p.parent_id != 0 { continue; }
            if let Some(row) = p.row.checked_sub(oldest_line) {
                anchors.push((row as usize, i));
            } else if let Some((w, h)) = self.image_cell_size {
                // The origin has already scrolled out of retained history.
                // Only the remaining tail can reserve rows in the new layout.
                let clipped = (oldest_line - p.row) as usize;
                source_end = source_end.max(p.height_cells.saturating_sub(clipped));
                p.height_cells = p.cells(w, h).1;
                dest_end = dest_end.max(p.height_cells.saturating_sub(clipped));
            }
        }
        anchors.sort_unstable();
        let mut anchors = anchors.as_slice();

        // Bound padding even for extreme aspect ratios or many overlapping images.
        let mut padding_budget = history_len + new_rows;

        // The cursor, the saved cursor and the old top of the screen, then
        // the positions of the user and the output of the last command.
        const OWN_MARKS: usize = 3;
        let mut marks = [
            Some((history_len + self.cursor_row, self.cursor_col)),
            self.saved_dec_cursor.as_ref().map(|c| (history_len + c.row, c.col)),
            Some((history_len, 0)),
            positions[0], positions[1], positions[2], positions[3], positions[4],
            self.shell.output[0].and_then(|(r, c)| r.checked_sub(oldest_line).map(|r| (r as usize, c))),
            self.shell.output[1].and_then(|(r, c)| r.checked_sub(oldest_line).map(|r| (r as usize, c))),
        ];
        let output_start = marks.len() - self.shell.output.len();
        let mut new_marks = marks.map(|_| None);
        // Visit historical endpoints once, even with a long scrollback.
        let mut history = self.shell.commands.iter().flatten().copied().map(Some)
            .chain([self.shell.pending_prompt, self.shell.input]).collect::<Vec<_>>();
        let mut ordered = Vec::new();
        for (index, mark) in history.iter_mut().enumerate() {
            if let Some((row, col)) = mark.take() {
                if let Some(row) = row.checked_sub(oldest_line) {
                    ordered.push((row as usize, col, index));
                }
            }
        }
        ordered.sort_unstable();
        let mut ordered = ordered.into_iter().peekable();
        // Most scrollback precedes all cursor and viewport marks.
        let first_mark = marks.iter().flatten().map(|&(r, _)| r).min().unwrap_or(0);

        // 2. Re-wrap each logical line to new_cols
        let mut reflowed_rows = Vec::new();
        let mut content_end = 0;
        let mut reflowed_wrapped: Vec<bool> = Vec::new();
        let mut prompts = VecDeque::new();

        for mut logical in self.logical_lines(edited) {
            let old_row = |i: usize| if i < history_len {
                &self.scrollback[i]
            } else {
                &self.cells[i - history_len]
            };
            let marked = old_row(logical.start_row).prompt;
            let start = logical.start_row;
            let end = start + logical.row_offsets.len();
            let count = anchors.partition_point(|&(row, _)| row < end);
            let (here, rest) = anchors.split_at(count);
            anchors = rest;

            // Reuse blank rows already reserved by the producer. Insert any
            // shortfall before the next line, or release surplus blank rows
            // without deleting text, prompt marks, other images or cursors.
            if start >= source_end && dest_end > reflowed_rows.len() {
                let extra = (dest_end - reflowed_rows.len()).min(padding_budget);
                padding_budget -= extra;
                reflowed_rows.resize_with(reflowed_rows.len() + extra, || Row::blank(new_cols));
                reflowed_wrapped.resize(reflowed_rows.len(), false);
            } else if start < source_end && reflowed_rows.len() >= dest_end && !marked && !old_row(start).bookmark && here.is_empty()
                && end == start + 1 && !logical.cells.iter().any(is_content_cell)
                && !marks[..OWN_MARKS].iter().flatten().any(|&(row, _)| row == start)
            {
                continue;
            }
            if marked { prompts.push_back(reflowed_rows.len()); }

            // An image origin is content even when no glyph follows it.
            // Include that cell so an origin at the margin starts a new row.
            let anchor_end = here.iter().filter_map(|&(row, i)| {
                logical.cell_index(row, placements[i].col).map(|index| index + 1)
            }).max().unwrap_or(0);
            if anchor_end > logical.cells.len() {
                logical.cells.resize_with(anchor_end, Cell::default);
            }
            let cells = std::mem::take(&mut logical.cells);
            let fixed = start >= edited;
            let (chunks, starts) = if fixed {
                (vec![fit_row(cells, new_cols)], vec![0])
            } else {
                reflow_line(cells, new_cols, anchor_end)
            };
            let n_chunks = chunks.len();

            for &(row, i) in here {
                let p = &mut placements[i];
                let index = logical.row_offsets[row - start] + p.col;
                let chunk = starts.partition_point(|&start| start <= index).saturating_sub(1);
                let dest = reflowed_rows.len() + chunk;
                p.row = oldest_line + dest as u64;
                p.col = index - starts[chunk];
                if fixed { p.col = p.col.min(new_cols - 1); }
                if let Some((w, h)) = self.image_cell_size.filter(|_| height_changed) {
                    let old_height = p.height_cells;
                    p.height_cells = p.cells(w, h).1;
                    if old_height != p.height_cells {
                        source_end = source_end.max(row + old_height);
                        dest_end = dest_end.max(dest + p.height_cells);
                    }
                }
                content_end = content_end.max(dest.saturating_add(p.covered_rows()));
            }

            while let Some((row, col, i)) = ordered.next_if(|&(row, _, _)| row < end) {
                if row < start { continue; }
                if i % 3 == 0 {
                    history[i] = Some((oldest_line + reflowed_rows.len() as u64, 0));
                } else if let Some(index) = logical.cell_index(row, col) {
                    let chunk = starts.partition_point(|&s| s <= index).saturating_sub(1);
                    let mut col = index - starts[chunk];
                    col = col.min(new_cols);
                    history[i] = Some((oldest_line + (reflowed_rows.len() + chunk) as u64, col));
                }
            }
            // A position maps to the output row holding its source cell.
            if end > first_mark {
                // The cursor may stay just past a full row (pending wrap).
                for (i, (mark, new_mark)) in marks.iter_mut().zip(&mut new_marks).enumerate() {
                    let Some(index) = mark.and_then(|(row, col)| logical.cell_index(row, col)) else { continue };
                    let chunk = starts.partition_point(|&start| start <= index).saturating_sub(1);
                    let col = index - starts[chunk];
                    // A cursor in blank padding can land exactly at the new
                    // margin. Only preserve wrap after an actual full row.
                    if i >= output_start {
                        *new_mark = Some((reflowed_rows.len() + chunk, col.min(new_cols)));
                        *mark = None;
                        continue;
                    }
                    if i >= OWN_MARKS && col >= new_cols { continue; }
                    let wrap = i == 0 && col == new_cols
                        && (self.cursor_col == self.cols || row_content_len(&chunks[chunk]) == new_cols);
                    let col = if wrap { col } else { col.min(new_cols.saturating_sub(1)) };
                    *new_mark = Some((reflowed_rows.len() + chunk, col));
                    *mark = None;
                }
            }

            let first_chunk = reflowed_rows.len();
            for (i, chunk) in chunks.into_iter().enumerate() {
                if chunk.iter().any(is_content_cell) { content_end = content_end.max(reflowed_rows.len() + 1); }
                reflowed_rows.push(Row::from_reflow(chunk));
                reflowed_wrapped.push(i < n_chunks - 1);
            }
            // A cursor-line bookmark can also be on a soft continuation.
            for (i, &offset) in logical.row_offsets.iter().enumerate() {
                if old_row(start + i).bookmark {
                    let dest = first_chunk + starts.partition_point(|&s| s <= offset).saturating_sub(1);
                    reflowed_rows[dest].bookmark = true;
                    content_end = content_end.max(dest + 1);
                }
            }
        }
        let [new_cursor, new_saved_dec, old_top, ..] = new_marks;
        let (new_cursor_row, new_cursor_col) = new_cursor.unwrap_or((0, 0));
        let old_top = old_top.map_or(0, |(row, _)| row);

        // Blank rows below the cursor carry nothing. Dropping them keeps a
        // narrower screen from pushing the text above into history, but
        // keep enough that history is not pulled back onto the screen (a
        // prompt at the top after `clear` stays there).
        let keep = content_end
            .max(new_cursor_row + 1)
            .max((old_top + new_rows).min(reflowed_rows.len()));
        reflowed_rows.truncate(keep);
        reflowed_wrapped.truncate(keep);

        // 3. Distribute reflowed rows into scrollback + screen
        let total = reflowed_rows.len();
        // Screen shows the last new_rows lines, ensuring cursor stays visible
        let default_start = total.saturating_sub(new_rows);
        let screen_start = if new_cursor_row < default_start {
            // Cursor would be in scrollback — pull screen up to include it
            new_cursor_row
        } else {
            default_start
        };

        self.scrollback.clear();
        self.scrollback_wrapped.clear();
        self.cells.clear();
        self.wrapped_lines.clear();
        for (i, (mut row, wrapped)) in reflowed_rows.into_iter().zip(reflowed_wrapped).enumerate() {
            if prompts.front() == Some(&i) {
                row.prompt = true;
                prompts.pop_front();
            }
            if i < screen_start.saturating_sub(self.max_scrollback) { continue; }
            if i < screen_start {
                self.push_history(row, wrapped);
            } else if i - screen_start < new_rows {
                self.cells.push_back(row);
                self.wrapped_lines.push_back(wrapped);
            }
        }
        self.cells.resize_with(new_rows, || Row::blank(new_cols));
        self.wrapped_lines.resize(new_rows, false);
        // Count even the rows evicted by the history limit. An image can
        // start before the oldest retained row and still have a visible tail.
        let lost = screen_start - self.scrollback.len();
        for (position, mapped) in positions.iter_mut().zip(&new_marks[OWN_MARKS..]) {
            *position = mapped.and_then(|(r, c)| {
                let r = r.checked_sub(lost)?;
                (r < self.scrollback.len() + new_rows).then_some((r, c))
            });
        }
        for pos in &mut history {
            *pos = pos.filter(|&(r, _)| (lost..screen_start + new_rows).contains(&((r - oldest_line) as usize)));
        }
        self.shell.input = history.pop().flatten();
        self.shell.pending_prompt = history.pop().flatten();
        self.shell.commands = history.chunks_exact(3).filter_map(|cmd| match cmd {
            &[Some(prompt), Some(start), Some(end)] => Some([prompt, start, end]),
            _ => None,
        }).collect();
        for (pos, mapped) in self.shell.output.iter_mut().zip(&new_marks[output_start..]) {
            *pos = mapped.filter(|&(r, _)| r >= lost && r < screen_start + new_rows)
                .map(|(r, c)| (oldest_line + r as u64, c));
        }
        self.scrollback_total = oldest_line + screen_start as u64;
        let retained_start = self.scrollback_total - self.scrollback.len() as u64;
        placements.retain(|p| {
            p.is_virtual || p.screen_fixed || p.parent_id != 0
                || (p.row + p.covered_rows() as u64 > retained_start
                    && p.row < self.scrollback_total + new_rows as u64)
        });
        self.image_placements = placements;

        self.cols = new_cols;
        self.rows = new_rows;

        // Convert to screen-relative positions
        let screen_pos = |(row, col): (usize, usize)| {
            (row.saturating_sub(screen_start).min(new_rows.saturating_sub(1)), col)
        };
        (self.cursor_row, self.cursor_col) = screen_pos((new_cursor_row, new_cursor_col));
        if let (Some(saved), Some(pos)) = (&mut self.saved_dec_cursor, new_saved_dec) {
            (saved.row, saved.col) = screen_pos(pos);
            saved.cols = new_cols;
        }
        true
    }

    /// Expand scrollback and screen one logical line at a time.
    /// Consecutive rows with wrapped=true are merged into one logical line,
    /// except from row `edited` on.
    fn logical_lines(&self, edited: usize) -> impl Iterator<Item = LogicalLine> + '_ {
        let mut rows = self.scrollback.iter().zip(&self.scrollback_wrapped)
            .chain(self.cells.iter().zip(&self.wrapped_lines)).enumerate().peekable();
        std::iter::from_fn(move || {
            let start_row = rows.peek()?.0;
            let mut line = LogicalLine { cells: Vec::new(), start_row, row_offsets: Vec::new() };
            for (i, (row, &wrapped)) in rows.by_ref() {
                let wrapped = wrapped && i + 1 < edited;
                line.row_offsets.push(line.cells.len());
                if let Some(cells) = row.cells.get() {
                    line.cells.extend_from_slice(cells);
                } else if line.cells.is_empty() {
                    // Keep the temporary expansion as the logical line instead
                    // of cloning its cells or filling the history cache.
                    line.cells = row.expand_for_reflow(wrapped);
                } else {
                    line.cells.extend(row.expand_for_reflow(wrapped));
                }
                if !wrapped { break; }
                // Reflow inserts fresh padding if a wide character wraps again.
                if line.cells.last().is_some_and(|c| c.attrs.contains(CellAttrs::WIDE_SPACER)) {
                    line.cells.pop();
                }
            }
            Some(line)
        })
    }
}

/// A logical line: one or more physical rows joined by soft wraps
struct LogicalLine {
    /// All cells concatenated from the physical rows
    cells: Vec<Cell>,
    /// Absolute row index where this logical line starts (scrollback + screen)
    start_row: usize,
    /// Index in `cells` where each physical row starts
    row_offsets: Vec<usize>,
}

impl LogicalLine {
    /// Index in `cells` of `col` on absolute row `row`, if the row is part
    /// of this line.
    fn cell_index(&self, row: usize, col: usize) -> Option<usize> {
        let offset = *self.row_offsets.get(row.checked_sub(self.start_row)?)?;
        Some(offset + col)
    }
}

/// Re-wrap a logical line's cells to fit within `new_cols` columns.
/// Returns a Vec of rows, each row is a Vec<Cell> of exactly `new_cols` length.
fn reflow_line(cells: Vec<Cell>, new_cols: usize, anchor_end: usize) -> (Vec<Vec<Cell>>, Vec<usize>) {
    // A uniform background-only suffix fills the remainder of the final
    // row. It must not create extra rows when the pane gets narrower.
    let fill = trailing_fill(&cells).cloned();
    let content_len = if let Some(fill) = &fill {
        cells.iter().rposition(|c| c != fill).map_or(0, |i| i + 1)
    } else {
        row_content_len(&cells)
    }.max(anchor_end);

    // Move each cell out of the temporary logical line. Only the last
    // row needs padding, and only a wide character needs a new tail.
    let mut rows = Vec::new();
    let mut starts = vec![0];
    let mut row = Vec::with_capacity(new_cols);
    let mut source = cells.into_iter().take(content_len).enumerate();
    while let Some((i, cell)) = source.next() {
        if cell.width == 0 { continue; }
        let wide = cell.width == 2;
        if wide && row.len() + 1 == new_cols {
            row.push(Cell::wide_spacer(cell.fg, cell.bg, cell.attrs));
        }
        if row.len() == new_cols {
            rows.push(row);
            starts.push(i);
            row = Vec::with_capacity(new_cols);
        }
        if wide {
            let tail = Cell {
                width: 0,
                grapheme: SmolStr::new_inline(""),
                fg: cell.fg,
                bg: cell.bg,
                attrs: cell.attrs,
                hyperlink: cell.hyperlink.clone(),
                underline_style: cell.underline_style,
                underline_color: cell.underline_color,
            };
            row.push(cell);
            row.push(tail);
            source.next();
        } else {
            row.push(cell);
        }
    }
    row.resize(new_cols, fill.unwrap_or_default());
    rows.push(row);
    (rows, starts)
}

/// Cut or extend one row without moving its text to another row.
fn fit_row(mut cells: Vec<Cell>, cols: usize) -> Vec<Cell> {
    let fill = trailing_fill(&cells).cloned().unwrap_or_default();
    cells.resize(cols, fill);
    if let Some(last) = cells.last_mut().filter(|c| c.width == 2) {
        *last = Cell { bg: last.bg, ..Cell::default() };
    }
    cells
}

fn trailing_fill(cells: &[Cell]) -> Option<&Cell> {
    cells.last().filter(|c| c.bg != Color::Default && **c == (Cell { bg: c.bg, ..Cell::default() }))
}

fn is_content_cell(cell: &Cell) -> bool {
    cell.grapheme.as_str() != " " || cell.bg != Color::Default || cell.fg != Color::Default
        || !cell.attrs.difference(CellAttrs::WIDE_SPACER).is_empty() || cell.width != 1 || cell.hyperlink.is_some()
        || cell.underline_style != UnderlineStyle::None || cell.underline_color.is_some()
}

/// Position after the last meaningful cell, including styled blanks.
fn row_content_len(cells: &[Cell]) -> usize {
    cells.iter().rposition(is_content_cell).map_or(0, |i| i + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_grid() -> Grid {
        Grid::with_scrollback(100, 40, 1000)
    }

    fn rows_text(grid: &Grid) -> Vec<String> {
        (0..grid.rows()).map(|r| grid.screen_row(r).iter().map(|c| c.ch()).collect()).collect()
    }

    #[test]
    fn overhanging_ink_repaints_its_neighbors() {
        let mut g = Grid::with_scrollback(4, 6, 10);
        let dirty = |g: &Grid| g.dirty_row_indices().collect::<Vec<_>>();
        g.clear_dirty();
        g.spread_overhang();
        for row in [2, 3] { g.note_overhang(row, true); }
        g.mark_dirty(5);
        g.spread_overhang();
        assert_eq!(dirty(&g), [5]);
        g.mark_dirty(4);
        g.spread_overhang();
        assert_eq!(dirty(&g), [1, 2, 3, 4, 5]);
        // The flags follow the pixels when the frame is scrolled by a copy.
        g.clear_dirty();
        g.scroll_copied(2);
        assert_eq!(dirty(&g), [0]);
        g.mark_dirty(1);
        g.spread_overhang();
        assert_eq!(dirty(&g), [0, 1, 2]);
    }

    #[test]
    fn split_graphemes_redraw_after_each_presentation() {
        for dense in [false, true] {
            for (base, suffix, expected) in [
                ('か', "\u{3099}", "が"),
                ('🇯', "🇵", "🇯🇵"),
                ('👩', "\u{200d}💻", "👩‍💻"),
                ('👍', "🏾", "👍🏾"),
                ('1', "\u{fe0f}\u{20e3}", "1️⃣"),
            ] {
                let mut grid = Grid::new(8, 2);
                grid.scroll_up(2);
                if dense {
                    let _ = grid.screen_row(0);
                }
                grid.put_char(base);
                for ch in suffix.chars() {
                    grid.clear_dirty();
                    grid.put_char(ch);
                    assert!(grid.is_row_dirty(0), "{base} + {ch:?}, dense={dense}");
                    assert!(!grid.is_row_dirty(1));
                }
                assert_eq!(grid.cell(0, 0).grapheme.as_str(), expected);
            }
        }
    }

    #[test]
    fn sparse_screen_counts_compact_and_expanded_rows() {
        let mut grid = Grid::new(80, 24);
        assert!(grid.is_sparse_screen());
        assert!(!grid.has_color_symbols());
        for row in 0..5 {
            grid.move_cursor_to(row + 1, 1);
            grid.put_char(if row == 0 { '界' } else { 'x' });
            assert_eq!(grid.is_sparse_screen(), row < 4);
        }
    }

    #[test]
    fn printable_prefix_handles_unaligned_blocks_and_short_tails() {
        let mut buf = [b'~'; 192];
        for start in 0..32 {
            for len in 0..=128 {
                let bytes = &mut buf[start..start + len];
                assert_eq!(printable_prefix(bytes), len);
                for pos in [0, 15, 16, 31, 32, 63, 64, 95, 96, len.saturating_sub(1)] {
                    if pos >= len { continue; }
                    for byte in [0, 0x1b, 0x1f, b' ', 0x7f, 0x80, 0xe3, 0xff] {
                        bytes[pos] = byte;
                        let expected = bytes.iter().take_while(|&&b| (32..=126).contains(&b)).count();
                        assert_eq!(printable_prefix(bytes), expected, "start={start} len={len} pos={pos}");
                    }
                    bytes[pos] = b'~';
                }
            }
        }
    }

    #[test]
    fn printable_prefix_stops_at_every_control_and_utf8_lane() {
        let mut buf = [b'x'; 79];
        for offset in 0..buf.len() {
            for byte in 0..=255 {
                buf[offset] = byte;
                let expected = if matches!(byte, b' '..=b'~') { buf.len() } else { offset };
                assert_eq!(printable_prefix(&buf), expected);
            }
            buf[offset] = b'x';
        }
    }

    #[test]
    fn edit_band_requires_contiguous_damage_including_the_cursor() {
        let mut g = Grid::new(80, 24);
        assert_eq!(g.cursor_edit_band(), None);
        g.clear_dirty();
        g.cursor_row = 21;
        g.mark_dirty(20);
        assert_eq!(g.cursor_edit_band(), None);
        g.mark_dirty(21);
        assert_eq!(g.cursor_edit_band(), Some((20, 22)));
        g.mark_dirty(23);
        assert_eq!(g.cursor_edit_band(), None);
        g.mark_dirty(22);
        assert_eq!(g.cursor_edit_band(), Some((20, 24)));
    }

    #[test]
    fn scroll_repaints_color_symbols_at_their_new_position() {
        for dense in [false, true] {
            let mut g = Grid::new(10, 12);
            g.scroll_up(12);
            g.cursor_row = 4;
            assert_eq!(g.put_mixed_prefix("✅".as_bytes()), 3);
            if dense { let _ = g.screen_row(4); }
            assert!(g.has_color_symbols());
            g.clear_dirty();
            g.track_scroll();
            g.scroll_up(1);
            assert_eq!(g.plan_scroll_copy(), 1);
            g.scroll_copied(1);
            assert_eq!(g.dirty_row_indices().collect::<Vec<_>>(), [3, 11]);
        }
    }

    #[test]
    fn scroll_damage_moves_with_rows_and_falls_back_until_copied() {
        let mut g = Grid::new(10, 24);
        g.clear_dirty();
        g.track_scroll();
        g.mark_dirty(5);
        g.scroll_up(2);
        g.mark_dirty(10);
        g.scroll_up(1);
        assert_eq!(g.plan_scroll_copy(), 3);
        assert_eq!(g.dirty_row_indices().count(), 24);
        g.scroll_copied(3);
        assert_eq!(g.dirty_row_indices().collect::<Vec<_>>(), [2, 9, 21, 22, 23]);
        g.clear_dirty();
        g.track_scroll();
        g.scroll_up(6);
        g.scroll_up(1);
        assert_eq!(g.plan_scroll_copy(), 0);
        assert!(g.is_all_dirty());
        g.clear_dirty();
        g.track_scroll();
        g.scroll_up(1);
        g.mark_all_dirty();
        assert_eq!(g.plan_scroll_copy(), 0);
    }

    #[test]
    fn compact_emoji_match_scalar_writes() {
        let mut g = Grid::with_scrollback(12, 2, 0);
        let snapshot = |g: &Grid| {
            (g.cursor_col, g.last_char, g.zwj_cursor, format!("{:?}", &g.screen_row(0)[..6]))
        };
        let mut accepted = 0;
        for cp in (0x2000..=0x2fff).chain(0x1f000..=0x1ffff) {
            let base = char::from_u32(cp).unwrap();
            if !is_emoji_presentation(cp) && !has_emoji_variation(base) { continue; }
            for suffix in ["", "\u{fe0f}", "\u{200d}💻", "🇵", "🏽"] {
                let text = format!("{base}{suffix}");
                g.scroll_up(2);
                g.cursor_col = 0;
                g.put_char(' ');
                let len = g.put_mixed_prefix(text.as_bytes());
                if len == 0 { continue; }
                // The base may be consumed alone when the suffix needs put_char.
                accepted += usize::from(len == text.len());
                for ch in text[len..].chars() { g.put_char(ch); }
                let actual = snapshot(&g);

                g.scroll_up(2);
                g.cursor_col = 0;
                let _ = g.screen_row(0);
                g.put_char(' ');
                for ch in text.chars() { g.put_char(ch); }
                assert_eq!(actual, snapshot(&g), "{text:?}");
            }
        }
        assert!(accepted > 3000);
    }

    #[test]
    #[ignore = "local row expansion measurement, run with --release --ignored --nocapture"]
    fn bench_row_expand() {
        for (name, text, color) in [
            ("short", "ls -la", false),
            ("ascii", "the quick brown fox jumps over the lazy dog 0123456789 the quick brown fox jumps over the lazy dog", false),
            ("styled", "the quick brown fox jumps over the lazy dog 0123456789 the quick brown fox jumps over the lazy dog", true),
            ("japanese", "日本語の文章をたくさん出力して速度を測ります。漢字かな交じり文を表示する", false),
            ("russian", "Система была перезагружена после обновления и готова к работе", false),
        ] {
            let mut g = Grid::new(120, 2);
            if color { g.set_fg(Color::Rgb(1, 2, 3)); }
            for ch in text.chars() { g.put_char(ch); }
            let mut times = [0.0; 41];
            for time in &mut times {
                let start = std::time::Instant::now();
                for _ in 0..1000 { std::hint::black_box(g.cells[0].expand()); }
                *time = start.elapsed().as_secs_f64() * 1e6;
            }
            times.sort_by(f64::total_cmp);
            eprintln!("expand {name}: {:.0}ns", times[20]);
        }
    }

    #[test]
    fn batched_bmp_characters_match_scalar_writes() {
        for a in 0..=255 {
            for b in 0..=255 {
                for c in [0, 0x7f, 0x80, 0x9f, 0xa0, 0xbf, 0xc0, 0xff] {
                    let len = match a { 0xc0..=0xdf => 2, 0xe0..=0xef => 3, _ => 0 };
                    let expected = std::str::from_utf8(&[a, b, c][..len]).ok()
                        .and_then(|s| s.chars().next()).map(|ch| (ch as u16, len));
                    assert_eq!(decode_bmp(&[a, b, c]), expected, "{a:x} {b:x} {c:x}");
                    if len != 0 { assert_eq!(decode_bmp(&[a, b, c][..len - 1]), None); }
                }
            }
        }
        let mut grids = [0; 2].map(|_| Grid::with_scrollback(6, 2, 0));
        for ch in ('\u{80}'..='\u{ffff}').filter(|&ch| ch != '\u{200d}') {
            // Include repeats, a following mark and the right edge.
            for text in [format!("{ch}{ch}"), format!("x{ch}\u{301}y"), format!("abcd{ch}")] {
                let states = [0, 1].map(|i| {
                    let g = &mut grids[i];
                    g.scroll_up(2);
                    g.move_cursor_to(1, 1);
                    let mut rest = text.as_str();
                    while let Some(ch) = rest.chars().next() {
                        let n = if i == 0 { g.put_mixed_prefix(rest.as_bytes()) } else { 0 };
                        if n == 0 { g.put_char(ch); }
                        rest = &rest[if n == 0 { ch.len_utf8() } else { n }..];
                    }
                    (g.cursor_row, g.cursor_col, g.last_char, g.cells.iter().map(Row::expand).collect::<Vec<_>>())
                });
                assert!(states[0] == states[1], "{text:?}");
            }
        }
    }

    #[test]
    fn wide_decoder_stops_before_bad_bytes_in_every_lane() {
        let source = "日本語の表示と入力を確認する。".repeat(2);
        let mut grid = Grid::with_scrollback(100, 2, 0);
        for pos in 0..source.len() {
            for byte in [0x1b, 0xff, 0, 0x7f] {
                let mut bytes = source.as_bytes().to_vec();
                bytes[pos] = byte;
                grid.scroll_up(2);
                grid.cursor_col = 0;
                let consumed = grid.put_mixed_prefix(&bytes);
                assert_eq!(consumed, pos / 3 * 3);
                assert_eq!(grid.cursor_col, pos / 3 * 2);
                for (i, ch) in source[..consumed].chars().enumerate() {
                    assert_eq!(grid.cell(0, 2 * i).ch(), ch);
                }
            }
        }
    }

    #[test]
    fn compact_search_has_the_same_byte_columns_as_dense_cells() {
        let mut g = Grid::with_scrollback(60, 3, 1);
        g.scroll_up(3);
        let text = "色付き 🇯🇵 👩‍💻 cafe";
        assert_eq!(g.put_mixed_prefix(text.as_bytes()), text.len());
        g.scroll_up(1);
        let (mut compact, mut dense) = ((String::new(), Vec::new()), (String::new(), Vec::new()));
        g.search_line(0, &mut compact.0, &mut compact.1);
        assert!(g.scrollback[0].cells.get().is_none());
        let _ = g.scrollback_row(0);
        g.search_line(0, &mut dense.0, &mut dense.1);
        assert_eq!(compact, dense);
    }

    #[test]
    fn wide_runs_stop_before_partial_or_invalid_scalars() {
        let mut g = Grid::with_scrollback(15, 2, 3);
        g.scroll_up(2);
        for suffix in [b"\xe3".as_slice(), b"\xe3\x81", b"\xe3\x81\x1b", b"\xe4\xff\x80", "\u{200d}".as_bytes()] {
            let bytes = ["字".as_bytes(), suffix].concat();
            assert_eq!(g.put_mixed_prefix(&bytes), 3);
        }
        assert_eq!(g.put_mixed_prefix("一二三".as_bytes()), 6);
        assert!(matches!(g.cells[0].spans.as_slice(), [Span::Wide { start: 0, end: 14, .. }]));
        assert!(g.plain_row(0).is_none());
        assert_eq!(g.cell(0, 12).ch(), '二');
        assert_eq!(g.cell(0, 13).width, 0);
        assert_eq!(g.cell(0, 14).ch(), ' ');
    }

    #[test]
    fn widening_a_row_extends_only_plain_background() {
        for (link, fill) in [(None, Color::Rgb(1, 2, 3)), (Some(Hyperlink { id: None, url: "http://a.b/c".into() }), Color::Default)] {
            let mut cells = vec![Cell { bg: Color::Rgb(1, 2, 3), ..Cell::default() }; 6];
            cells[0].grapheme = "a".into();
            for cell in &mut cells { cell.hyperlink = link.clone().map(Into::into); }
            let mut rows = [Row::from_cells(&cells).unwrap(), Row::dense(cells)];
            for row in &mut rows { row.resize_columns(9); }
            assert!(rows.iter().all(|row| row[8].bg == fill && row[8].hyperlink.is_none()), "{link:?}");
        }
    }

    #[test]
    fn reflow_trims_only_unwrapped_plain_padding() {
        let mut cells = vec![Cell::default(); 80];
        cells[4].bg = Color::Indexed(3);
        let row = Row::from_cells(&cells).unwrap();
        assert_eq!(row.expand_for_reflow(true), cells);
        assert_eq!(row.expand_for_reflow(false), cells[..6]);
        cells[13].hyperlink = Some(Arc::new(Hyperlink { id: None, url: "file:a".into() }));
        let row = Row::from_cells(&cells).unwrap();
        assert_eq!(row.expand_for_reflow(false), cells[..15]);
        for width in 2..=100 {
            assert_eq!(reflow_line(row.expand_for_reflow(false), width, 0),
                       reflow_line(cells.clone(), width, 0));
        }
    }

    #[test]
    fn compact_rows_match_dense_cells_across_edits_and_reflow() {
        fn build(dense: bool) -> Grid {
            let mut g = Grid::with_scrollback(48, 2, 3);
            g.scroll_up(2);
            if dense {
                let _ = g.screen_row(0);
            }
            g.set_attr(CellAttrs::BLINK | CellAttrs::BOLD);
            g.set_fg(Color::Indexed(3));
            g.put_char('a');
            assert_eq!(g.put_ascii_prefix(b"bc"), 2);
            g.reset_attrs();
            for ch in "日本語 👩‍💻 🇯🇵 ❤️ ✅ 123".chars() {
                g.put_char(ch);
            }
            g.clear_dirty();
            assert!(g.mark_blinking_rows());
            assert!(g.is_row_dirty(0));
            assert_eq!(g.cells[0].cells.get().is_some(), dense);
            assert!(g.plain_row(0).is_none());
            g
        }
        for col in 1..=28 {
            let mut compact = build(false);
            let mut dense = build(true);
            for g in [&mut compact, &mut dense] {
                g.move_cursor_to(1, col);
                g.put_char('X');
                g.put_ascii_prefix(b"YZ");
                g.delete_chars(1);
                g.insert_chars(2);
                g.resize(17, 3);
            }
            assert_eq!(compact.scrollback_len(), dense.scrollback_len());
            for i in 0..compact.scrollback_len() {
                assert_eq!(format!("{:?}", compact.scrollback_row(i)),
                    format!("{:?}", dense.scrollback_row(i)), "history at column {col}");
            }
            for i in 0..compact.rows() {
                assert_eq!(format!("{:?}", compact.screen_row(i)),
                    format!("{:?}", dense.screen_row(i)), "screen at column {col}");
            }
        }
    }

    /// Every operation gives the same cells whether the rows were compact,
    /// expanded for drawing or already edited as cells.
    #[test]
    fn compact_rows_match_dense_cells_under_random_edits() {
        let text = ["abc", " ", "x", "日本", "語", "─", "│", "──", "é", "e\u{301}", "か\u{3099}", "✅", "❤\u{fe0f}", "✌\u{fe0f}",
            "👩\u{200d}💻", "🇯", "🇯🇵", "👍\u{1f3fd}", "1\u{fe0f}\u{20e3}", "\u{200d}", "\u{fe0f}", "\u{301}", "カタカナ", "한", "𠮷", "ﾊﾟ", "\u{fe0e}", "☺\u{fe0e}", "⌚\u{fe0e}", "🇯🇵🇺", "\u{1f3fd}", "\u{20e3}", "\u{e0067}", "\u{17d8}", "\u{200d}♂\u{fe0f}", "<\u{338}", "\u{212a}\u{301}", "qqxx", "あ\u{3099}", "\u{1f1ef}",
            "Привет", "żółw", "⣀⣿▁█", "「」！", "한국어", "©\u{fe0f}", "→✔", "ไทย", "été à ", "мир и ", "\u{f024b} ", "𠮷"];
        let link = |n: usize| (n != 0).then(|| Arc::new(Hyperlink { id: None, url: format!("file:{n}") }));
        for seed in 1..=if cfg!(debug_assertions) { 60u64 } else { 3000 } {
            let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let mut rand = |n: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 16) as usize % n
            };
            let cols = 7 + rand(20);
            // Compact, dense before each operation, and read before some.
            let mut grids = [0; 3].map(|_| Grid::with_scrollback(cols, 4, 6));
            for step in 0..150 {
                let (op, a, b, c) = (rand(48), rand(56), rand(6), rand(256));
                let read = rand(3) == 0;
                for (i, g) in grids.iter_mut().enumerate() {
                    if i == 1 { for row in g.cells.iter_mut() { let _ = row.as_mut_slice(); } }
                    if i == 2 && read { for row in 0..g.rows { let _ = g.screen_row(row); } }
                    let left = a % g.cols;
                    let area = ((b % 3).min(g.rows - 1)..3.min(g.rows), left..(left + 1 + c % g.cols).min(g.cols));
                    match op {
                        0..=8 => {
                            let bytes = text[a % text.len()].repeat(1 + b % 4);
                            let mut rest = bytes.as_str();
                            // Mix the batched writers with single characters.
                            while let Some(ch) = rest.chars().next() {
                                let n = match rest.as_bytes()[0] {
                                    _ if c % 4 == 0 => 0,
                                    b' '..=b'~' => g.put_ascii_prefix(rest.as_bytes()),
                                    0xc2..=0xf4 => g.put_mixed_prefix(rest.as_bytes()),
                                    _ => 0,
                                };
                                if n == 0 { g.put_char(ch); }
                                rest = &rest[if n == 0 { ch.len_utf8() } else { n }..];
                            }
                        }
                        9 => g.reset_attrs(),
                        10 => g.set_fg(Color::Indexed(c as u8 % 3)),
                        11 => g.set_bg(if b == 0 { Color::Default } else { Color::Rgb(1, 2, b as u8) }),
                        12 => g.set_attr([CellAttrs::BOLD, CellAttrs::INVERSE, CellAttrs::BLINK][b % 3]),
                        13 => g.current_hyperlink = link(b % 3),
                        14 | 15 => { g.carriage_return(); g.linefeed(); }
                        16 => g.erase_in_line(b as u16 % 3),
                        17 => g.erase_chars(1 + b),
                        18 => g.move_cursor_to(1 + b, 1 + a),
                        19 => if b % 2 == 0 { g.insert_chars(1 + b) } else { g.delete_chars(1 + b) },
                        20 => g.move_cursor_backward(1 + b),
                        21 => if b < 2 { g.erase_in_display(b as u16) },
                        22 => if b == 0 { g.resize(5 + a, 4) },
                        23 => { g.modes.insert_mode = b == 0; }
                        24 => g.repeat_char(1 + b),
                        25 => if b < 3 { g.set_attr(CellAttrs::PROTECTED) } else { g.clear_attr(CellAttrs::PROTECTED) },
                        26 => g.selective_erase(b as u16 % 3, c % 2 == 0),
                        27 => g.set_scroll_region(b % 3, if c % 2 == 0 { 0 } else { 3 + b % 2 }),
                        28 => g.insert_lines(1 + b % 3),
                        29 => g.delete_lines(1 + b % 3),
                        30 => if b % 2 == 0 { g.scroll_up(1 + b % 3) } else { g.scroll_down(1 + b % 3) },
                        31 => if b < 2 { g.enter_alternate_screen() } else { g.leave_alternate_screen() },
                        32 => if b < 3 { g.save_dec_cursor() } else { g.restore_dec_cursor() },
                        33 => g.put_sized_text(["a", "日", "e\u{301}", "✅", "†", " "][b], 1 + c % 2),
                        34 => g.edit_rectangle(area.0, area.1, [None, Some('z'), Some('é')][c % 3], b == 5),
                        35 => { let to = 1 + b * 2 % g.cols; g.copy_rectangle(area.0, area.1, 1 + c % 3, to); }
                        36 => g.change_rectangle_attrs(area.0, area.1, CellAttrs::BOLD, CellAttrs::empty(), CellAttrs::INVERSE),
                        37 => g.move_cursor_to(1 + b % 4, g.cols - c % 3),
                        38 => g.reverse_index(),
                        39 => { if c % 2 == 0 { g.mark_prompt() } else { g.mark_cursor_line() } }
                        40 => g.set_underline_style([UnderlineStyle::None, UnderlineStyle::Curly][b % 2]),
                        41 => if b == 0 { g.modes.auto_wrap = c % 3 != 0 },
                        42 => if b == 0 { g.resize(3 + a, 2 + c % 5) },
                        43 => g.backspace(),
                        44 => g.column_index(b % 2 == 0),
                        45 => if b == 0 { g.charset_g0 = if c % 3 == 0 { Charset::DecSpecial } else { Charset::Ascii } },
                        46 => {
                            let n = g.scrollback.len();
                            if n > 0 && i != 0 {
                                let _ = g.scrollback_row(a % n);
                                g.compact_history(n.min(b), 0);
                            }
                        }
                        _ => g.erase_in_line(0),
                    }
                }
                let dump = |g: &Grid| {
                    let flags = g.scrollback.iter().chain(&g.cells).map(|r| r.prompt).collect::<Vec<_>>();
                    let color = g.cells.iter().map(|r| r.has_color_symbols()).collect::<Vec<_>>();
                    for row in g.scrollback.iter().chain(&g.cells).filter(|row| row.cells.get().is_none()) {
                        let spans = row.spans.iter().map(|s| (s.start(), s.end())).collect::<Vec<_>>();
                        let links = row.links.iter().flat_map(|l| l.iter()).map(|l| (l.0.into(), l.1.into())).collect::<Vec<_>>();
                        for ranges in [spans, links] {
                            assert!(ranges.iter().all(|r| r.0 < r.1 && r.1 <= row.ascii.len()));
                            assert!(ranges.windows(2).all(|r| r[0].1 <= r[1].0));
                        }
                    }
                    let rows = g.scrollback.iter().chain(&g.cells).map(|row| row.expand_or_cells()).collect::<Vec<_>>();
                    for (row, cells) in g.scrollback.iter().chain(&g.cells).zip(&rows) {
                        let end = DisplayRow::new(row).without_trailing_blanks().len();
                        let blank = |c: &Cell| c.is_space() && !c.attrs.intersects(CellAttrs::OVERLINE | CellAttrs::STRIKE);
                        assert!(cells[end..].iter().all(blank), "seed {seed} step {step}: text after {end}");
                    }
                    let mut found = (String::new(), Vec::new());
                    for i in 0..rows.len() { g.search_line(i, &mut found.0, &mut found.1); }
                    (rows, found, g.cursor_row, g.cursor_col, g.wrapped_lines.clone(), g.scrollback_wrapped.clone(), flags, color)
                };
                let expected = dump(&grids[1]);
                for i in [0, 2] {
                    let actual = dump(&grids[i]);
                    for (row, (x, y)) in actual.0.iter().zip(&expected.0).enumerate() {
                        for (col, (x, y)) in x.iter().zip(y).enumerate() {
                            assert_eq!(x, y, "seed {seed} step {step} op {op} grid {i} row {row} col {col}");
                        }
                    }
                    assert_eq!(actual.1, expected.1, "seed {seed} step {step} op {op} grid {i}");
                    assert!(actual == expected, "seed {seed} step {step} op {op} grid {i}");
                }
                assert!(grids[0].scrollback.iter().all(|row| row.cells.get().is_none()), "seed {seed} step {step}: dense history");
            }
        }
    }

    #[test]
    fn resize_recompacts_history_and_clears_split_wide_cells() {
        let mut g = Grid::new(10, 3);
        for _ in 0..100 {
            for ch in "12345日本".chars() { g.put_char(ch); }
            g.carriage_return();
            g.linefeed();
        }
        g.resize(7, 3);
        assert!(g.scrollback.len() > 100);
        assert!(g.scrollback.iter().all(|r| r.cells.get().is_none()));
        g.enter_alternate_screen();
        g.put_char('a');
        g.put_char('日');
        g.resize(2, 3);
        assert_eq!(g.cell(0, 1).width, 1);
    }

    #[test]
    fn a_pane_squeezed_to_one_column_keeps_wide_characters() {
        let mut g = Grid::with_scrollback(10, 3, 100);
        for line in ["a日本b", "漢字", "x"] {
            for ch in line.chars() { g.put_char(ch); }
            g.carriage_return();
            g.linefeed();
        }
        g.resize(1, 3);
        g.resize(10, 3);
        let history = (0..g.scrollback_len()).flat_map(|i| g.scrollback_row(i).unwrap().iter());
        let screen = (0..g.rows()).flat_map(|r| g.screen_row(r).iter());
        let text: String = history.chain(screen).filter(|c| c.width != 0).map(|c| c.ch()).collect();
        assert_eq!(text.split_whitespace().collect::<Vec<_>>(), ["a日本b", "漢字", "x"]);
    }

    #[test]
    fn overwriting_the_row_below_a_region_does_not_continue_it() {
        let mut g = Grid::new(4, 3);
        g.set_scroll_region(1, 2);
        g.move_cursor_to(3, 1);
        for ch in "abcde".chars() { g.put_char(ch); }
        assert_eq!(rows_text(&g)[2], "ebcd");
        assert!(!g.is_line_wrapped(2));
    }

    #[test]
    fn replacing_screen_top_breaks_history_continuation() {
        for align in [true, false] {
            let mut grid = Grid::new(3, 3);
            for ch in "abcdefghij".chars() { grid.put_char(ch); }
            assert!(grid.line_wrapped(0));
            if align {
                grid.screen_alignment();
            } else {
                grid.scroll_bottom = 1;
                grid.cursor_row = 0;
                grid.delete_lines(1);
            }
            assert!(!grid.line_wrapped(0));
        }
    }

    #[test]
    fn a_widening_selector_needs_room_for_both_cells() {
        for (base, selector) in [('❤', '\u{fe0f}'), ('1', '\u{20e3}'), ('✌', '🏽')] {
            for cols in [2, 4] {
                let mut g = Grid::new(cols, 2);
                g.modes.auto_wrap = false;
                g.cursor_col = cols - 1;
                g.put_char(base);
                g.clear_dirty();
                g.put_char(selector);
                assert_eq!(g.cell(0, cols - 1).grapheme.as_str(), base.to_string());
                assert_eq!(g.cell(0, cols - 1).width, 1);
                assert_eq!((g.cursor_row, g.cursor_col), (0, cols));
                assert!(!g.is_row_dirty(0));
            }
        }
    }

    #[test]
    fn wide_wrap_damages_source_and_failed_keycap_does_not_widen_space() {
        let mut g = Grid::new(4, 3);
        g.cursor_col = 1;
        g.put_char('\u{20e3}');
        assert_eq!(g.cell(0, 0).width, 1);
        g.cursor_col = 3;
        g.clear_dirty();
        g.put_char('日');
        assert!(g.is_row_dirty(0));
    }

    #[test]
    fn compact_history_expands_on_read_and_survives_reuse() {
        let mut grid = Grid::with_scrollback(8, 1, 2);
        grid.scroll_up(1);
        grid.put_char('a');
        assert_eq!(grid.put_ascii_prefix(b"bc def"), 6);
        grid.carriage_return();
        grid.put_char('A');
        assert_eq!(grid.cell(0, 0).ch(), 'A');
        assert!(!grid.mark_blinking_rows());
        assert_eq!(grid.plain_row(0), Some(&b"Abc def "[..]));
        grid.linefeed();
        assert_eq!(grid.history_cell(1, 1).unwrap().ch(), 'b');
        assert!(grid.scrollback.back().unwrap().cells.get().is_none());
        let text = |row: &[Cell]| row.iter().map(Cell::ch).collect::<String>();
        assert_eq!(text(grid.scrollback_row(1).unwrap()), "Abc def ");

        grid.carriage_return();
        grid.put_ascii_prefix(b"new");
        grid.set_fg(Color::Indexed(3));
        grid.put_char('日');
        assert_eq!(grid.cell(0, 3).fg, Color::Indexed(3));
        assert_eq!(grid.cell(0, 4).width, 0);
        grid.set_fg(Color::Default);
        grid.scroll_up(1);
        grid.scroll_up(1);
        assert_eq!(text(grid.screen_row(0)), "        ");
        assert_eq!(grid.scrollback_row(0).unwrap()[3].ch(), '日');
    }

    #[test]
    fn ring_keeps_wraps_aligned_across_region_edits_and_screen_switches() {
        let mut g = Grid::with_scrollback(4, 5, 2);
        for ch in "aaaabbbbccccddddeeee".chars() {
            g.put_char(ch);
        }
        g.scroll_up(1);
        assert_eq!(rows_text(&g), ["bbbb", "cccc", "dddd", "eeee", "    "]);
        assert_eq!(g.wrapped_lines, [true, true, true, false, false]);
        g.set_scroll_region(2, 4);
        g.scroll_down(1);
        assert_eq!(rows_text(&g), ["bbbb", "    ", "cccc", "dddd", "    "]);
        assert_eq!(g.wrapped_lines, [false, false, true, false, false]);
        g.move_cursor_to(2, 1);
        g.delete_lines(1);
        assert_eq!(g.wrapped_lines, [false, true, false, false, false]);
        g.insert_lines(1);
        assert_eq!(g.wrapped_lines, [false, false, true, false, false]);
        g.set_scroll_region(0, 0);
        g.scroll_down(1);
        g.enter_alternate_screen();
        g.scroll_up(3);
        g.leave_alternate_screen();
        assert_eq!(rows_text(&g), ["    ", "bbbb", "    ", "cccc", "dddd"]);
        assert_eq!(g.wrapped_lines, [false, false, false, true, false]);
        assert_eq!(g.scrollback_len(), 1);
        g.resize(4, 7);
        assert_eq!(g.cell(3, 0).ch(), 'c');
        assert!(g.is_line_wrapped(3));
        assert!(!g.is_line_wrapped(4));
    }

    #[test]
    #[ignore = "local scrollback span retention and reuse measurement"]
    fn bench_history_switch() {
        for rows in [10000, 10001] {
            let mut grid = Grid::with_scrollback(100, 37, rows);
            for (name, period) in [("styled", 1), ("plain", 0), ("alternating", 2), ("sparse", 10)] {
                let start = std::time::Instant::now();
                for i in 0..200_000 {
                    if period != 0 && i % period == 0 {
                        grid.cells[36].style(0, 4, &Pen { fg: Color::Indexed(2), ..Pen::default() });
                    }
                    grid.scroll_up(1);
                }
                let elapsed = start.elapsed();
                let slots: usize = grid.scrollback.iter().map(|r| r.spans.capacity()).sum();
                eprintln!("switch {rows} {name} {} {}", slots * std::mem::size_of::<Span>(), elapsed.as_micros());
            }
        }
    }

    #[test]
    fn history_releases_large_buffers_on_erase_and_refills() {
        let mut grid = Grid::with_scrollback(12, 3, 513);
        for _ in 0..2 {
            for _ in 0..600 {
                grid.scroll_up(1);
            }
            assert_eq!(grid.scrollback_len(), 513);
            assert_eq!(grid.scrollback_wrapped.len(), 513);
            let capacity = grid.scrollback.capacity();
            grid.clear_scrollback();
            assert!(grid.scrollback.capacity() < capacity);
            assert!(grid.scrollback_wrapped.is_empty());
            assert_eq!(grid.scrollback_len(), 0);
        }
    }

    #[test]
    fn scroll_moves_wide_cells_and_reuses_only_evicted_history() {
        let mut grid = Grid::with_scrollback(4, 3, 2);
        grid.put_char('日');
        grid.put_char('本');
        grid.put_char('語'); // soft-wraps to the second row
        grid.set_bg(Color::Indexed(3));
        grid.scroll_up(2);
        assert_eq!(grid.scrollback_row(0).unwrap()[2].ch(), '本');
        assert_eq!(grid.scrollback_row(1).unwrap()[0].ch(), '語');
        assert_eq!(grid.scrollback_row(1).unwrap()[1].width, 0);
        assert_eq!(grid.scrollback_wrapped, [true, false]);
        for row in 1..3 {
            assert!(grid.screen_row(row).iter().all(|cell|
                cell.ch() == ' ' && cell.bg == Color::Indexed(3) && cell.width == 1));
        }
        grid.scroll_up(1);
        assert_eq!(grid.scrollback_row(0).unwrap()[0].ch(), '語');
        assert_eq!(grid.scrollback_wrapped, [false, false]);
        grid.max_scrollback = 0;
        grid.scroll_up(3);
        assert_eq!(grid.scrollback_len(), 0);
        assert_eq!(grid.scrollback_total(), 6);
        assert!(grid.scrollback_wrapped.is_empty());
        assert!(grid.screen_row(0).iter().all(|c| c.bg == Color::Indexed(3)));
    }

    #[test]
    fn large_region_damage_survives_the_next_read_but_not_a_draw() {
        let mut grid = Grid::new(80, 24);
        assert!(!grid.large_region_update());
        grid.clear_dirty();
        grid.set_scroll_region(7, 24);
        grid.scroll_up(18);
        grid.scroll_up(6);
        assert!(!grid.large_region_update());
        grid.clear_dirty();
        grid.set_scroll_region(2, 24);
        grid.scroll_up(23);
        assert!(!grid.large_region_update());
        grid.scroll_up(1);
        assert!(grid.large_region_update());
        grid.clear_dirty();
        assert!(!grid.large_region_update());
        assert_eq!(grid.region_scrolled, 0);
    }

    #[test]
    fn scrolling_inside_margins_leaves_history_and_header_intact() {
        let mut grid = Grid::new(10, 4);
        grid.put_char('H');
        grid.set_scroll_region(2, 4);
        grid.cursor_row = 3;
        grid.put_char('X');
        grid.linefeed();
        assert_eq!(grid.region_scrolled, 1);
        assert_eq!(grid.scrollback_total(), 0);
        assert_eq!(grid.cell(0, 0).ch(), 'H');
        assert_eq!(grid.cell(2, 0).ch(), 'X');

        grid.region_scrolled = 0;
        grid.set_scroll_region(1, 4);
        grid.scroll_up(1);
        assert_eq!(grid.region_scrolled, 0);
        assert_eq!(grid.scrollback_total(), 1);
    }

    #[test]
    fn rotated_rows_survive_whole_buffer_operations() {
        let fill = |grid: &mut Grid, from: u8, n: u8| {
            for c in from..from + n {
                grid.carriage_return();
                grid.put_char(char::from(c));
                grid.linefeed();
            }
        };
        // Scrolling rotates the rows. Each whole-buffer operation
        // must still see the rows in screen order.
        let mut grid = Grid::with_scrollback(3, 4, 10);
        fill(&mut grid, b'a', 6);
        assert_eq!(rows_text(&grid), ["d  ", "e  ", "f  ", "   "]);
        assert_eq!(grid.scrollback_row(2).unwrap()[0].ch(), 'c');
        grid.enter_alternate_screen();
        fill(&mut grid, b'v', 5);
        grid.leave_alternate_screen();
        assert_eq!(rows_text(&grid), ["d  ", "e  ", "f  ", "   "]);
        grid.enter_alternate_screen_1047();
        grid.leave_alternate_screen_1047();
        assert_eq!(rows_text(&grid), ["d  ", "e  ", "f  ", "   "]);
        fill(&mut grid, b'g', 1);
        // Same width: the cursor row stays on screen, the top goes to history.
        grid.resize(3, 3);
        assert_eq!(rows_text(&grid), ["f  ", "g  ", "   "]);
        assert_eq!(grid.cursor_row, 2);
        fill(&mut grid, b'h', 2);
        grid.resize(5, 3);
        assert_eq!(rows_text(&grid), ["h    ", "i    ", "     "]);
        // IL/DL and SD/SU inside a region rotate only that region.
        grid.cursor_row = 0;
        grid.insert_lines(1);
        assert_eq!(rows_text(&grid), ["     ", "h    ", "i    "]);
        grid.delete_lines(2);
        assert_eq!(rows_text(&grid), ["i    ", "     ", "     "]);
        grid.scroll_down(1);
        assert_eq!(rows_text(&grid), ["     ", "i    ", "     "]);
        assert_eq!(grid.cell(9, 0).ch(), ' ');
    }

    #[test]
    fn zero_dimensions_keep_the_smallest_grid() {
        let mut grid = Grid::new(0, 0);
        assert_eq!((grid.cols(), grid.rows()), (MIN_COLUMNS, 1));
        grid.resize(4, 3);
        grid.resize(0, 0);
        assert_eq!((grid.cols(), grid.rows()), (MIN_COLUMNS, 1));
        assert_eq!(grid.shown_cursor(), (0, 0, true));
    }

    #[test]
    fn fresh_screens_keep_blank_rows_compact() {
        let mut grid = Grid::new(80, 24);
        let check = |grid: &Grid| {
            for row in 0..grid.rows() {
                assert_eq!(grid.cell(row, 79).ch(), ' ');
                assert_eq!(grid.plain_row(row), Some(&[b' '; 80][..]));
            }
        };
        check(&grid);
        grid.resize(80, 30);
        check(&grid);
        grid.enter_alternate_screen();
        grid.resize(90, 25);
        grid.resize(80, 24);
        check(&grid);
        grid.leave_alternate_screen();
        grid.enter_alternate_screen_1047();
        check(&grid);
        grid.leave_alternate_screen_1047();
        check(&grid);
    }

    #[test]
    fn scrolling_alternate_screen_preserves_main_history() {
        let mut grid = Grid::with_scrollback(6, 3, 20);
        grid.put_char('a');
        grid.scroll_up(1);
        let total = grid.scrollback_total();
        grid.enter_alternate_screen();
        grid.put_char('b');
        grid.scroll_up(3);
        grid.leave_alternate_screen();
        assert_eq!(grid.scrollback_total(), total);
        assert_eq!(grid.scrollback_len(), 1);
        assert_eq!(grid.scrollback_row(0).unwrap()[0].ch(), 'a');
    }

    #[test]
    fn erasing_and_clearing_follow_xterm_wrap_and_cursor_state() {
        // EL ends a soft wrap, so reflow keeps the rewritten line apart.
        for mode in [0, 2] {
            let mut grid = Grid::new(10, 4);
            put_str(&mut grid, "abcdefghijKLMNO");
            assert!(grid.is_line_wrapped(0));
            (grid.cursor_row, grid.cursor_col) = (0, 2);
            grid.erase_in_line(mode);
            assert!(!grid.is_line_wrapped(0));
        }
        // ED 2 leaves no pending wrap behind.
        let mut grid = Grid::new(10, 4);
        put_str(&mut grid, "0123456789");
        grid.erase_in_display(2);
        put_str(&mut grid, "X");
        assert_eq!((grid.cursor_row, rows_text(&grid)[0].trim_end()), (0, "         X"));
        // ?1049l on the main screen still restores the saved cursor.
        let mut grid = Grid::new(10, 4);
        (grid.cursor_row, grid.cursor_col) = (2, 4);
        grid.save_dec_cursor();
        (grid.cursor_row, grid.cursor_col) = (0, 0);
        grid.leave_alternate_screen();
        assert_eq!((grid.cursor_row, grid.cursor_col), (2, 4));
    }

    fn put_str(grid: &mut Grid, text: &str) {
        text.chars().for_each(|ch| grid.put_char(ch));
    }

    #[test]
    fn wide_char_wrap_padding_is_not_text_after_reflow() {
        let mut grid = Grid::with_scrollback(4, 3, 100);
        put_str(&mut grid, "abc日");
        assert_eq!(grid.cursor_row, 1);
        grid.resize(5, 3);
        grid.resize(10, 3);
        assert_eq!(rows_text(&grid)[0].trim_end(), "abc日");
        assert_eq!((grid.cursor_row, grid.cursor_col), (0, 5));
        assert_eq!(grid.scrollback_total(), grid.scrollback_len() as u64);
    }

    #[test]
    fn reflow_keeps_the_cursor_on_its_cell() {
        // Cursor on 'f', the first cell of the second row of "abcdefgh".
        let mut grid = Grid::with_scrollback(5, 3, 100);
        put_str(&mut grid, "abcdefgh");
        grid.cursor_row = 1;
        grid.cursor_col = 0;
        grid.save_dec_cursor();
        grid.resize(4, 3);
        assert_eq!((grid.cursor_row, grid.cursor_col), (1, 1));
        assert_eq!(grid.cell(1, 1).ch(), 'f');
        grid.cursor_row = 0;
        grid.cursor_col = 0;
        grid.restore_dec_cursor();
        assert_eq!((grid.cursor_row, grid.cursor_col), (1, 1), "the saved cursor moves too");
        // A space inside the line counts toward the cursor column.
        let mut grid = Grid::with_scrollback(10, 3, 100);
        put_str(&mut grid, "$ echo ab def");
        grid.resize(6, 3);
        assert_eq!(grid.cell(grid.cursor_row, grid.cursor_col - 1).ch(), 'f');
    }

    #[test]
    fn reflow_keeps_a_prompt_at_the_top_after_clear() {
        let mut grid = Grid::with_scrollback(8, 5, 100);
        for _ in 0..8 {
            put_str(&mut grid, "abcdefg");
            grid.carriage_return();
            grid.linefeed();
        }
        // `clear`: scroll the screen into history, prompt on row 0.
        let history = grid.scrollback_len();
        grid.erase_in_display(2);
        grid.cursor_row = 0;
        grid.cursor_col = 0;
        put_str(&mut grid, "$ ");
        grid.resize(6, 5);
        assert_eq!(grid.cursor_row, 0);
        assert_eq!(rows_text(&grid)[0].trim_end(), "$");
        assert!(grid.scrollback_len() >= history);
    }

    #[test]
    fn restoring_shorter_screen_discards_alternate_damage() {
        for save_cursor in [false, true] {
            let mut g = Grid::new(80, 24);
            g.move_cursor_to(22, 1);
            if save_cursor { g.enter_alternate_screen(); } else { g.enter_alternate_screen_1047(); }
            g.resize(80, 20);
            g.clear_dirty();
            g.track_scroll();
            if save_cursor { g.leave_alternate_screen(); } else { g.leave_alternate_screen_1047(); }
            assert_eq!(g.dirty_rows.len(), 20);
            assert_eq!(g.cursor_row, 19);
            assert!(g.pending_scroll.is_none() && g.all_dirty);
        }
    }

    #[test]
    fn reflow_preserves_only_a_real_pending_wrap() {
        let mut grid = Grid::new(8, 4);
        grid.move_cursor_to_col(5);
        grid.resize(4, 3);
        grid.put_char('X');
        assert_eq!(grid.cell(0, 3).ch(), 'X');

        let mut grid = Grid::new(8, 4);
        put_str(&mut grid, "abcdefgh");
        grid.resize(4, 3);
        grid.put_char('X');
        assert_eq!(grid.cell(1, 3).ch(), 'h');
        assert_eq!(grid.cell(2, 0).ch(), 'X');
    }

    #[test]
    fn resize_keeps_erase_background_without_wrapping_blank_padding() {
        for text in ["", "ab", "abcdefg", "日abcde"] {
            let mut g = Grid::with_scrollback(10, 4, 20);
            put_str(&mut g, text);
            g.set_bg(Color::Indexed(4));
            g.erase_in_line(0);
            g.set_bg(Color::Default);
            g.carriage_return();
            g.linefeed();
            put_str(&mut g, "next");
            let original = g.screen_row(0).to_vec();
            g.resize(5, 4);
            let last = usize::from(text.len() > 5);
            assert_eq!(g.scrollback_len(), 0);
            assert!(!g.is_line_wrapped(last));
            assert_eq!(g.cell(last, 4).bg, Color::Indexed(4));
            assert_eq!(g.cell(last + 1, 0).ch(), 'n');
            g.resize(10, 4);
            assert_eq!(g.screen_row(0), original);
            g.resize(14, 4);
            assert_eq!(g.cell(0, 13).bg, Color::Indexed(4));
        }
    }

    #[test]
    fn resize_extends_background_on_alternate_screen_and_compact_history() {
        let mut g = Grid::with_scrollback(8, 2, 20);
        g.set_bg(Color::Indexed(5));
        g.erase_in_line(0);
        g.scroll_up(1);
        g.resize(6, 2);
        assert!(g.history_is_compact(0));
        g.resize(12, 2);
        assert!(g.history_is_compact(0));
        assert_eq!(g.history_cell(0, 11).unwrap().bg, Color::Indexed(5));
        g.enter_alternate_screen();
        g.set_bg(Color::Indexed(6));
        g.erase_in_line(0);
        g.resize(16, 2);
        assert_eq!(g.cell(0, 15).bg, Color::Indexed(6));
        g.cursor_col = 15;
        g.put_char('a');
        g.resize(17, 2);
        assert_eq!(g.cell(0, 16).bg, Color::Default);
    }

    #[test]
    fn fast_path_resize_clamps_the_cursor() {
        let mut grid = Grid::with_scrollback(16, 3, 100);
        put_str(&mut grid, "user@host:~$ ");
        assert_eq!(grid.cursor_col, 13);
        grid.resize(13, 3);
        assert_eq!(grid.cursor_col, 12);
    }

    #[test]
    fn narrowing_does_not_count_blank_rows_below_the_cursor() {
        let mut grid = Grid::with_scrollback(8, 10, 100);
        for line in ["12345678", "abcdefgh", "ABCDEFGH"] {
            put_str(&mut grid, line);
        }
        grid.resize(4, 10);
        assert_eq!(grid.scrollback_len(), 0);
        assert_eq!(rows_text(&grid)[0], "1234");
    }

    #[test]
    fn wide_character_edit_boundaries_use_the_erase_background() {
        for (col, op, blanks) in [
            (1, 'P', &[1, 5][..]), (2, 'P', &[1, 5]),
            (2, '@', &[1, 2, 3, 5]), (1, '@', &[1, 5]),
            (2, 'x', &[1]), (1, 'x', &[2]),
        ] {
            let mut g = Grid::with_scrollback(6, 2, 0);
            for ch in "a界b字".chars() { g.put_char(ch); }
            g.cursor_col = col;
            g.set_bg(Color::Indexed(4));
            match op {
                'P' => g.delete_chars(1),
                '@' => g.insert_chars(1),
                _ => g.put_char('x'),
            }
            for &i in blanks {
                assert_eq!(g.cell(0, i), &g.blank_cell(), "{op} at {col}, blank {i}");
            }
        }
    }

    #[test]
    fn erase_chars_leaves_no_orphaned_continuation() {
        let mut grid = Grid::new(8, 1);
        grid.put_char('あ');
        grid.put_char('い');
        grid.carriage_return();
        grid.erase_chars(1);
        assert_eq!(grid.cell(0, 1).width, 1);
        assert_eq!(grid.cell(0, 2).ch(), 'い');
    }

    #[test]
    fn shrinking_rows_keeps_the_cursor_line_and_moves_the_top_to_history() {
        let mut grid = Grid::with_scrollback(4, 6, 100);
        for (i, ch) in "ABCDEF".chars().enumerate() {
            if i > 0 {
                grid.carriage_return();
                grid.linefeed();
            }
            grid.put_char(ch);
        }
        grid.cursor_row = 4;
        grid.save_dec_cursor();
        grid.cursor_row = 5;
        grid.resize(4, 3);
        let first = |row: &[Cell]| row[0].ch();
        assert_eq!(rows_text(&grid).iter().map(|r| r.chars().next().unwrap()).collect::<String>(), "DEF");
        assert_eq!((0..3).map(|i| first(grid.scrollback_row(i).unwrap())).collect::<String>(), "ABC");
        assert_eq!(grid.cursor_row, 2);
        assert_eq!(grid.scrollback_total(), 3);
        grid.restore_dec_cursor();
        assert_eq!(grid.cursor_row, 1, "the saved cursor stays on line E");
    }

    #[test]
    fn resize_while_on_alternate_screen_restores_main_screen_geometry() {
        for mode_1049 in [false, true] {
            let mut grid = Grid::new(8, 3);
            grid.put_char('A');
            if mode_1049 {
                grid.enter_alternate_screen();
            } else {
                grid.enter_alternate_screen_1047();
            }
            grid.resize(13, 5);
            if mode_1049 {
                grid.leave_alternate_screen();
            } else {
                grid.leave_alternate_screen_1047();
            }
            assert_eq!(grid.cells.len(), 5);
            assert!(grid.cells.iter().all(|row| row.len() == 13));
            assert_eq!(grid.cell(0, 0).grapheme.as_str(), "A");
            assert_eq!(grid.scroll_bottom, 4);
            grid.erase_in_display(2);
        }
    }

    // ---- place_image cursor advancement ----

    #[test]
    fn place_image_cursor_below_image() {
        let mut g = make_grid();
        g.cursor_row = 0;
        g.cursor_col = 2;
        g.place_image(1, 0, 640, 480, 10, 20, ImageMode::SixelBelow, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        // 480/20 = 24 rows. cursor should land at row 24, not inside image.
        assert_eq!(g.cursor_row, 24);
        assert_eq!(g.cursor_col, 0);
        assert_eq!(g.image_placements.len(), 1);
        assert_eq!(g.image_placements[0].col, 2);
    }

    #[test]
    fn place_image_cursor_scrolls_when_at_bottom() {
        let mut g = make_grid();
        g.cursor_row = 30; // near bottom (40 rows)
        g.cursor_col = 0;
        // Image 24 rows tall, only 10 rows below cursor → must scroll
        g.place_image(1, 0, 640, 480, 10, 20, ImageMode::SixelBelow, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        // cursor should be at rows-1 = 39, below image
        assert_eq!(g.cursor_row, 39);
        // image placement should exist
        assert_eq!(g.image_placements.len(), 1);
    }

    #[test]
    fn place_image_cursor_not_inside_image_exact_fit() {
        let mut g = make_grid();
        g.cursor_row = 16;
        // Image exactly fills remaining rows: 24 rows, rows_below=24
        g.place_image(1, 0, 640, 480, 10, 20, ImageMode::SixelBelow, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        // 16 + 24 = 40 = rows → needs scroll
        assert_eq!(g.cursor_row, 39);
    }

    #[test]
    fn negative_kitty_images_keep_independent_positions() {
        let mut g = make_grid();
        for (id, col) in [(1, 2), (2, 56)] {
            g.cursor_row = 0;
            g.cursor_col = col;
            let old = g.place_image(id, 0, 100, 60, 10, 20, ImageMode::Kitty { no_cursor_move: false, named: true }, 0, 0, -1, 0, 0, 0, 0, 0, 0);
            assert!(old.is_empty());
        }
        assert_eq!(g.image_placements.iter().map(|p| p.col).collect::<Vec<_>>(), [2, 56]);
    }

    #[test]
    fn sixel_consecutive_images_stack_vertically() {
        let mut g = make_grid();
        // First chafa -f sixel at row 0
        g.cursor_row = 0;
        g.cursor_col = 2;
        g.place_image(1, 0, 640, 200, 10, 20, ImageMode::SixelBelow, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        // 200/20 = 10 rows. cursor now at row 10.
        assert_eq!(g.cursor_row, 10);
        assert_eq!(g.image_placements.len(), 1);

        // Second chafa -f sixel at row 10 (below first)
        g.cursor_col = 2;
        g.place_image(2, 0, 640, 200, 10, 20, ImageMode::SixelBelow, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        // Both images should coexist (different rows, no overlap)
        assert_eq!(g.image_placements.len(), 2);
        assert_eq!(g.image_placements[0].id, 1);
        assert_eq!(g.image_placements[1].id, 2);
    }

    #[test]
    fn cropping_an_image_by_text_redraws_the_rows_it_covered() {
        let mut g = make_grid();
        g.cursor_row = 3;
        g.cursor_col = 0;
        g.place_image(1, 0, 100, 60, 10, 20, ImageMode::SixelBelow, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        g.clear_dirty();
        g.cursor_row = 3;
        g.put_char('X');
        assert_eq!(g.image_placements.len(), 2);
        assert_eq!(g.dirty_row_indices().collect::<Vec<_>>(), [3, 4, 5]);
    }

    #[test]
    fn margins_clip_scaled_images_and_preserve_crossing_placements() {
        let mut g = make_grid();
        for (id, row, col) in [(1, 2, 0), (2, 4, 8)] {
            g.cursor_row = row;
            g.cursor_col = col;
            g.place_image(id, 0, 1, 1, 10, 20, ImageMode::Kitty { no_cursor_move: false, named: true }, 4, 4, 0, 0, 0, 0, 0, 0, 0);
        }
        g.scroll_top = 2;
        g.scroll_bottom = 5;
        let fixed = g.image_placements[1].clone();
        g.scroll_up(1);
        g.scroll_down(2);
        let p = &g.image_placements[0];
        assert_eq!((p.row, p.height_cells), (4, 2));
        assert_eq!(p.visible_region(10., 20.), (0., 40., 40., (0., 0.25, 1., 0.75)));
        assert_eq!(p.cells(10, 20), (4, 2));
        g.scroll_up(4);
        assert_eq!(g.image_placements, [fixed]);
    }

    #[test]
    fn region_scroll_dropping_an_image_redraws_rows_below_the_region() {
        let mut g = make_grid();
        g.cursor_row = 2;
        g.cursor_col = 0;
        // 4 rows tall, starting inside a 2..=3 region and extending below it.
        g.place_image(1, 0, 100, 80, 10, 20, ImageMode::SixelBelow, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        g.scroll_top = 2;
        g.scroll_bottom = 3;
        g.clear_dirty();
        g.scroll_up(1);
        assert!(g.image_placements.is_empty());
        assert_eq!(g.dirty_row_indices().collect::<Vec<_>>(), [2, 3, 4, 5]);
    }

    #[test]
    fn sixel_insert_delete_move_only_the_edited_band() {
        let mut g = Grid::with_scrollback(8, 6, 10);
        g.place_sixel(1, 55, 47, 10, 20);
        g.cursor_row = 1;
        g.cursor_col = 2;
        g.insert_chars(1);
        let strips = |g: &Grid| g.image_placements.iter()
            .map(|p| (p.row, p.col, p.source_rect())).collect::<Vec<_>>();
        assert_eq!(strips(&g), [
            (0, 0, (0, 0, 55, 20)), (2, 0, (0, 40, 55, 7)),
            (1, 0, (0, 20, 20, 20)), (1, 3, (20, 20, 35, 20)),
        ]);
        g.delete_chars(2);
        assert_eq!(strips(&g)[3], (1, 2, (30, 20, 25, 20)));
        g.cursor_col = 0;
        g.insert_chars(5);
        assert_eq!(strips(&g)[3], (1, 7, (30, 20, 10, 20)));
        g.delete_chars(8);
        assert_eq!(strips(&g).len(), 2);
    }

    #[test]
    fn partial_line_erase_only_removes_intersecting_sixels() {
        let mut g = make_grid();
        g.cursor_col = 5;
        g.place_sixel(1, 20, 20, 10, 20);
        g.cursor_row = 0;
        g.cursor_col = 7;
        g.erase_in_line(0);
        g.cursor_col = 4;
        g.erase_in_line(1);
        assert!(g.references_image(1));
        g.cursor_col = 5;
        g.erase_in_line(1);
        assert_eq!(g.image_placements[0].source_rect(), (10, 0, 10, 20));
        g.erase_in_line(2);
        assert!(!g.references_image(1));
    }

    #[test]
    fn sixel_erase_keeps_layer_order_and_partial_edge_pixels() {
        let mut g = make_grid();
        g.place_sixel(1, 45, 55, 10, 20);
        g.cursor_row = 0;
        g.cursor_col = 3;
        g.place_sixel(2, 10, 20, 10, 20);
        g.cursor_row = 1;
        g.cursor_col = 1;
        g.erase_chars(1);
        assert_eq!(g.image_placements.last().unwrap().id, 2);
        assert_eq!(g.image_placements[1].source_rect(), (0, 40, 45, 15));
        assert_eq!(g.image_placements[3].source_rect(), (20, 20, 25, 20));
        g.erase_in_display(0);
        assert_eq!(g.image_placements.iter().map(|p| p.source_rect()).collect::<Vec<_>>(),
            [(0, 0, 45, 20), (0, 20, 10, 20), (0, 0, 10, 20)]);
        g.erase_in_display(1);
        assert!(g.image_placements.is_empty());
    }

    #[test]
    fn widening_grapheme_covers_the_entire_destination() {
        for materialized in [false, true] {
            let mut g = make_grid();
            g.place_sixel(1, 30, 20, 10, 20);
            g.cursor_row = 0;
            g.put_char('❤');
            if materialized { assert_eq!(g.cell(0, 0).width, 1); }
            g.put_char('\u{fe0f}');
            assert_eq!(g.cell(0, 0).width, 2);
            assert_eq!(g.image_placements[0].source_rect(), (20, 0, 10, 20));
        }
        let mut g = make_grid();
        g.cursor_row = 1;
        g.place_sixel(1, 30, 20, 10, 20);
        g.cursor_row = 0;
        g.cursor_col = g.cols - 1;
        for ch in "❤️".chars() { g.put_char(ch); }
        assert_eq!((g.cursor_row, g.cursor_col), (1, 2));
        assert_eq!(g.image_placements[0].source_rect(), (20, 0, 10, 20));
    }

    #[test]
    fn widening_grapheme_in_insert_mode_keeps_following_text() {
        let mut g = make_grid();
        for ch in "界abc".chars() { g.put_char(ch); }
        g.cursor_col = 0;
        g.modes.insert_mode = true;
        for ch in "❤️".chars() { g.put_char(ch); }
        assert_eq!(g.cell(0, 2).ch(), '界');
        assert_eq!(g.cell(0, 3).width, 0);
        assert_eq!(g.cell(0, 4).ch(), 'a');
    }

    #[test]
    fn sixel_cropped_by_text_writes() {
        let mut g = make_grid();
        g.cursor_row = 0;
        g.cursor_col = 2;
        g.place_image(1, 0, 960, 720, 10, 20, ImageMode::SixelBelow, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        g.cursor_row = 0;
        g.cursor_col = 2;
        g.put_char('X');
        assert_eq!(g.image_placements.len(), 2);
        assert_eq!(g.image_placements[0].source_rect(), (0, 20, 960, 700));
        assert_eq!(g.image_placements[1].source_rect(), (10, 0, 950, 20));
    }

    // ---- z>=0 dedup (kitty/yazi) ----

    #[test]
    fn kitty_dedup_does_not_reuse_position() {
        let mut g = make_grid();
        // Image A at (0, 5)
        g.cursor_row = 0;
        g.cursor_col = 5;
        g.place_image(1, 0, 200, 200, 10, 20, ImageMode::Kitty { no_cursor_move: false, named: true }, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        assert_eq!(g.image_placements[0].col, 5);

        // Image B at (10, 20) — different position, z=0
        g.cursor_row = 10;
        g.cursor_col = 20;
        g.place_image(2, 0, 200, 200, 10, 20, ImageMode::Kitty { no_cursor_move: false, named: true }, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        // Should NOT reuse image A's position
        assert_eq!(g.image_placements.last().unwrap().col, 20);
    }

    #[test]
    fn kitty_image_survives_text_writes_and_partial_erases() {
        let mut g = make_grid();
        g.cursor_row = 5;
        g.cursor_col = 0;
        g.place_image(1, 0, 200, 200, 10, 20, ImageMode::Kitty { no_cursor_move: false, named: true }, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        assert_eq!(g.image_placements.len(), 1);
        g.cursor_row = 5;
        g.cursor_col = 0;
        g.put_char('X');
        g.erase_in_line(2);
        g.erase_in_display(0);
        g.erase_in_display(1);
        assert_eq!(g.image_placements.len(), 1);
        g.erase_in_display(2);
        assert_eq!(g.image_placements.len(), 0);
    }

    // ---- overlay (C=1) ----

    #[test]
    fn overlay_not_removed_by_text() {
        let mut g = make_grid();
        g.cursor_row = 0;
        g.cursor_col = 0;
        g.place_image(1, 0, 200, 200, 10, 20, ImageMode::Kitty { no_cursor_move: true, named: false }, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        // Overlay should survive text writes
        g.cursor_row = 0;
        g.cursor_col = 0;
        g.put_char('X');
        assert_eq!(g.image_placements.len(), 1);
    }

    #[test]
    fn clear_screen_removes_overlays_keeps_scrollback() {
        let mut g = make_grid();
        // A normal image that scrolls fully into the scrollback.
        g.place_image(1, 0, 20, 20, 10, 20, ImageMode::SixelBelow, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        g.cursor_row = g.rows - 1;
        for _ in 0..g.rows {
            g.linefeed();
        }
        g.cursor_row = 0;
        g.cursor_col = 0;
        g.place_image(2, 0, 20, 20, 10, 20, ImageMode::Kitty { no_cursor_move: true, named: false }, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        g.cursor_row = 3;
        g.place_image(3, 0, 20, 20, 10, 20, ImageMode::SixelBelow, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        g.erase_in_display(2);
        let ids: Vec<u32> = g.image_placements.iter().map(|p| p.id).collect();
        assert_eq!(ids, vec![1]);
    }

    #[test]
    fn overlay_scrolls_with_the_text_and_goes_with_ed3() {
        let mut g = make_grid();
        // Some history first, so absolute and screen rows differ.
        g.cursor_row = g.rows - 1;
        for _ in 0..3 {
            g.linefeed();
        }
        assert_eq!(g.scrollback_total(), 3);
        g.cursor_col = 0;
        g.place_image(1, 0, 20, 20, 10, 20, ImageMode::Kitty { no_cursor_move: true, named: false }, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        // The row is absolute, like a normal placement's.
        let row = (g.rows - 1) as u64 + 3;
        assert_eq!(g.image_placements[0].row, row);
        g.linefeed();
        g.linefeed();
        let p = &g.image_placements[0];
        assert_eq!(p.row, row);
        assert_eq!(p.row - g.scrollback_total(), (g.rows - 3) as u64);
        // Scrolled into the scrollback it is still there, until ED 3.
        for _ in 0..g.rows {
            g.linefeed();
        }
        assert_eq!(g.image_placements.len(), 1);
        g.erase_in_display(3);
        assert!(g.image_placements.is_empty());
    }

    #[test]
    fn overlay_scrolls_off_with_its_scroll_region() {
        let mut g = make_grid();
        g.cursor_row = g.rows - 1;
        for _ in 0..3 {
            g.linefeed();
        }
        g.set_scroll_region(2, 10);
        g.cursor_row = 5;
        g.cursor_col = 0;
        g.place_image(1, 0, 20, 20, 10, 20, ImageMode::Kitty { no_cursor_move: true, named: false }, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        assert_eq!(g.image_placements[0].row, 3 + 5);
        g.scroll_up(2);
        assert_eq!(g.image_placements[0].row, 3 + 3);
        g.scroll_up(10);
        assert!(g.image_placements.is_empty());
    }

    #[test]
    fn overlay_dedup_same_position() {
        let mut g = make_grid();
        g.cursor_row = 0;
        g.cursor_col = 0;
        g.place_image(1, 0, 200, 200, 10, 20, ImageMode::Kitty { no_cursor_move: true, named: false }, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        g.place_image(2, 0, 200, 200, 10, 20, ImageMode::Kitty { no_cursor_move: true, named: false }, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        // Second overlay at same position should supersede first
        assert_eq!(g.image_placements.len(), 1);
        assert_eq!(g.image_placements[0].id, 2);
    }
}

#[test]
fn releases_require_matching_pane_and_negotiated_press() {
    let mut a = KeyboardState::default();
    let mut b = KeyboardState::default();
    a.note_press(4);
    a.kitty_push(3);
    b.kitty_push(3);
    assert!(!a.take_release(4));
    a.note_press(4);
    assert!(!b.take_release(4));
    assert!(a.take_release(4));
    assert!(!a.take_release(4));
    a.note_press(4);
    a.kitty_pop(1);
    assert!(!a.take_release(4));
}
