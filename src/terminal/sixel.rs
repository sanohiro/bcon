//! Sixel graphics decoder
//!
//! Parses Sixel image data sent via DCS sequences and converts to RGBA images.
//!
//! ## Sixel Format Overview
//!
//! Sixel is a bitmap graphics format designed for serial terminals.
//! Each character encodes 6 vertical pixels (hence "six-pixel" → "sixel").
//!
//! ### Sequence Structure
//! ```text
//! DCS Pa ; Pb ; Ph q [sixel-data] ST
//! ```
//! - `Pa`: Pixel aspect ratio macro (ignored; raster attributes set it)
//! - `Pb`: Background mode (1 = transparent, 0/2 = declared area in color 0)
//! - `Ph`: Horizontal grid size (ignored by most implementations)
//!
//! ### Data Characters
//! - `0x3F-0x7E` ('?' to '~'): 6-bit pixel pattern, value = char - 0x3F
//! - `#Pc;Pu;Px;Py;Pz`: Define color Pc (Pu=1: HLS, Pu=2: RGB as 0-100% each)
//! - `"Pan;Pad;Ph;Pv`: Raster attributes (pixel aspect ratio, image size)
//! - `#Pc`: Select color Pc for subsequent pixels
//! - `!n<char>`: RLE - repeat character n times
//! - `$`: Carriage return (X = 0, stay on same row)
//! - `-`: Line feed (X = 0, Y += 6)
//!
//! ## References
//! - VT340 Graphics Programming: <https://vt100.net/docs/vt3xx-gp/chapter14.html>
//! - libsixel: <https://github.com/saitoha/libsixel>
//! - Sixel format: <https://en.wikipedia.org/wiki/Sixel>

use log::{trace, warn};
use std::collections::HashMap;

/// Maximum image dimension (16384 pixels - supports 8K and beyond)
const MAX_IMAGE_DIMENSION: u32 = 16384;

/// Maximum pixel buffer size (256MB - same as Kitty)
const MAX_PIXEL_BUFFER_SIZE: usize = 256 * 1024 * 1024;

/// Number of color registers (xterm's default)
pub const COLOR_REGISTERS: usize = 1024;

/// Pixel value of a position no sixel has painted
const HOLE: u16 = COLOR_REGISTERS as u16;

/// Sixel image data (after decoding)
#[derive(Debug, Clone)]
pub struct SixelImage {
    /// Unique image ID
    pub id: u32,
    /// Image width (pixels)
    pub width: u32,
    /// Image height (pixels)
    pub height: u32,
    /// RGBA pixel data (row-major, 4 bytes/pixel)
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(super) struct Registers(Vec<[u8; 4]>);

impl Default for Registers {
    fn default() -> Self {
        // Default palette (VT340 compatible 16 colors + rest filled with black)
        let mut palette = vec![[0, 0, 0, 255]; COLOR_REGISTERS + 1];
        palette[HOLE as usize] = [0; 4];

        // VT340 default 16 colors
        palette[0] = [0, 0, 0, 255]; // black
        palette[1] = [51, 51, 204, 255]; // blue
        palette[2] = [204, 33, 33, 255]; // red
        palette[3] = [51, 204, 51, 255]; // green
        palette[4] = [204, 51, 204, 255]; // magenta
        palette[5] = [51, 204, 204, 255]; // cyan
        palette[6] = [204, 204, 51, 255]; // yellow
        palette[7] = [135, 135, 135, 255]; // gray 50%
        palette[8] = [68, 68, 68, 255]; // gray 25%
        palette[9] = [84, 84, 255, 255]; // light blue
        palette[10] = [255, 84, 84, 255]; // light red
        palette[11] = [84, 255, 84, 255]; // light green
        palette[12] = [255, 84, 255, 255]; // light magenta
        palette[13] = [84, 255, 255, 255]; // light cyan
        palette[14] = [255, 255, 84, 255]; // light yellow
        palette[15] = [204, 204, 204, 255]; // gray 75%

        Self(palette)
    }
}

/// Decoder internal state
#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    /// Normal (waiting for sixel data)
    Normal,
    /// # command (color definition/selection) parsing
    Color,
    /// ! RLE count parsing
    Rle,
    /// " raster attributes parsing (Pan;Pad;Ph;Pv)
    RasterAttr,
}

/// Sixel decoder
///
/// Receives data in streaming fashion, generates SixelImage via finish() at the end.
pub struct SixelDecoder {
    /// Opaque RGBA registers, one transparent entry, then the colors of
    /// registers redefined after painting
    palette: Vec<[u8; 4]>,
    /// Palette entry each register paints with
    entries: Vec<u16>,
    /// Registers that have painted a pixel
    used: Vec<bool>,
    /// Entries added past HOLE, by color
    added: HashMap<[u8; 4], u16>,
    /// Currently selected color register and its palette entry
    register: u16,
    current_color: u16,
    /// Whether the selected register painted since it was selected
    drew: bool,
    /// Pixel buffer (palette entries; HOLE = unpainted)
    pixels: Vec<u16>,
    /// Allocated buffer width
    width: u32,
    /// Allocated buffer height
    height: u32,
    /// Extent of the painted pixels (exclusive). As in xterm, a band's
    /// unset bits and `?` sixels do not grow the image.
    painted_w: u32,
    painted_h: u32,
    /// Widest width requested from `ensure_size`. The buffer may be padded
    /// beyond it, but never narrowed below it.
    used_w: u32,
    /// An oversized image has been reported
    warned: bool,
    /// Buffer reallocations that copied existing pixels
    #[cfg(test)]
    reallocs: u32,
    /// Current drawing X coordinate
    x: u32,
    /// Current drawing Y coordinate (row in 6-pixel units)
    y: u32,
    /// RLE count (None for single)
    rle_count: Option<u32>,
    /// Parameter accumulation buffer
    param_buf: String,
    /// Internal state
    state: State,
    /// Pixel aspect ratio from raster attributes (vertical:horizontal)
    aspect: (u32, u32),
    /// Image size declared by raster attributes (Ph, Pv)
    declared: (u32, u32),
    /// P2 = 1: unpainted pixels stay transparent. Otherwise (0 or 2) the
    /// declared area starts out in color register 0.
    transparent_background: bool,
    /// Whether sixel data has started (the background is laid then)
    started: bool,
}

/// Paint the first `count` of eight sixel columns at column `at` of a six-row
/// band and return their combined bits. The compiler turns the arithmetic
/// into vector selections; written with conditions it branches per pixel.
#[inline]
fn paint_columns(band: &mut [u16], width: usize, at: usize, columns: &[u8; 8], count: usize, color: u16) -> u8 {
    const KEEP: [[u16; 8]; 9] = {
        let mut keep = [[0; 8]; 9];
        let mut i = 0;
        while i < 72 {
            if i % 8 < i / 8 { keep[i / 8][i % 8] = 63; }
            i += 1;
        }
        keep
    };
    let mut bits = [0; 8];
    for i in 0..8 { bits[i] = u16::from(columns[i]).wrapping_sub(63) & KEEP[count][i]; }
    for bit in 0..6 {
        let row: &mut [u16; 8] = band[bit * width + at..].first_chunk_mut().unwrap();
        for (pixel, bits) in row.iter_mut().zip(bits) {
            *pixel ^= (*pixel ^ color) & (bits >> bit & 1).wrapping_neg();
        }
    }
    bits.iter().fold(0, |all, bits| all | bits) as u8
}

/// Paint complete groups of 16 literal columns, leaving commands and
/// partial groups to the portable decoder.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn paint_wide(band: &mut [u16], width: usize, at: usize, bytes: &[u8], color: u16) -> (usize, usize, u8) {
    use std::arch::x86_64::*;
    let mut len = 0;
    let mut last = 0;
    let mut union = _mm_setzero_si128();
    let ink = _mm256_set1_epi16(color as i16);
    for chunk in bytes.chunks_exact(16) {
        // SAFETY: the chunk contains exactly 16 bytes.
        let chars = unsafe { _mm_loadu_si128(chunk.as_ptr().cast()) };
        let bits = _mm_sub_epi8(chars, _mm_set1_epi8(63));
        // Shift 0..63 to the lowest 64 signed bytes for a single comparison.
        let signed = _mm_xor_si128(bits, _mm_set1_epi8(i8::MIN));
        if _mm_movemask_epi8(_mm_cmpgt_epi8(signed, _mm_set1_epi8(-65))) != 0 { break; }
        let nonempty = !_mm_movemask_epi8(_mm_cmpeq_epi8(bits, _mm_setzero_si128())) as u16;
        if nonempty != 0 {
            union = _mm_or_si128(union, bits);
            last = at + len + 16 - nonempty.leading_zeros() as usize;
            let patterns = _mm256_cvtepu8_epi16(bits);
            for bit in 0..6 {
                let pixels = band[bit * width + at + len..].first_chunk_mut::<16>().unwrap();
                let mask = _mm256_set1_epi16(1 << bit);
                let keep = _mm256_cmpeq_epi16(_mm256_and_si256(patterns, mask), _mm256_setzero_si256());
                // SAFETY: each row slice contains 16 writable u16 pixels.
                unsafe {
                    let ptr = pixels.as_mut_ptr().cast();
                    let old = _mm256_loadu_si256(ptr);
                    _mm256_storeu_si256(ptr, _mm256_blendv_epi8(ink, old, keep));
                }
            }
        }
        len += 16;
    }
    let mut lanes = [0u8; 16];
    // SAFETY: lanes holds the entire vector.
    unsafe { _mm_storeu_si128(lanes.as_mut_ptr().cast(), union); }
    (len, last, lanes.into_iter().fold(0, |a, b| a | b))
}

/// Expand eight 16-bit indices at a time into packed RGBA pixels.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn expand_palette(data: &mut Vec<[u8; 4]>, indices: &[u16], palette: &[[u8; 4]]) {
    use std::arch::x86_64::*;
    let limit = _mm256_set1_epi32(palette.len() as i32);
    let mut groups = indices.chunks_exact(8);
    for group in &mut groups {
        // SAFETY: each group contains exactly 16 bytes.
        let idx = _mm256_cvtepu16_epi32(unsafe { _mm_loadu_si128(group.as_ptr().cast()) });
        assert_eq!(_mm256_movemask_epi8(_mm256_cmpgt_epi32(limit, idx)), -1);
        // SAFETY: all eight zero-extended indices are in bounds. Each
        // element occupies four bytes and gather permits unaligned reads.
        let pixels = unsafe { _mm256_i32gather_epi32::<4>(palette.as_ptr().cast(), idx) };
        // SAFETY: both representations occupy 32 bytes and accept every bit pattern.
        data.extend_from_slice(&unsafe { std::mem::transmute::<__m256i, [[u8; 4]; 8]>(pixels) });
    }
    data.extend(groups.remainder().iter().map(|&idx| palette[idx as usize]));
}

fn decimal(text: &str) -> u32 {
    text.bytes().fold(0u32, |n, b| n.saturating_mul(10).saturating_add((b - b'0') as u32))
}

impl SixelDecoder {
    /// Create new decoder with default parameters (P2 = 0)
    pub fn new() -> Self {
        Self::with_params(&[])
    }

    /// Create a decoder for `DCS P1 ; P2 ; P3 q`. P1 (aspect ratio macro)
    /// and P3 (grid size) are ignored, as in most modern terminals; raster
    /// attributes give the aspect ratio. P2 selects the background mode.
    pub fn with_params(params: &[u16]) -> Self {
        Self::with_registers(params, None)
    }

    pub(super) fn with_registers(params: &[u16], shared: Option<&Registers>) -> Self {
        // Stage changes locally so CAN/SUB never publish a partial palette.
        let palette = shared.map_or_else(|| Registers::default().0, |r| r.0.clone());
        Self {
            palette,
            entries: (0..HOLE).collect(),
            used: vec![false; COLOR_REGISTERS],
            added: HashMap::new(),
            register: 0,
            current_color: 0,
            drew: false,
            pixels: Vec::new(),
            width: 0,
            height: 0,
            painted_w: 0,
            painted_h: 0,
            used_w: 0,
            warned: false,
            #[cfg(test)]
            reallocs: 0,
            x: 0,
            y: 0,
            rle_count: None,
            param_buf: String::new(),
            state: State::Normal,
            aspect: (1, 1),
            declared: (0, 0),
            transparent_background: params.get(1) == Some(&1),
            started: false,
        }
    }

    /// Parse the `P1;P2;P3` text of a DCS introducer.
    pub fn params_from_text(text: &[u8]) -> Vec<u16> {
        text.split(|&b| b == b';')
            .map(|p| std::str::from_utf8(p).ok().and_then(|p| p.parse().ok()).unwrap_or(0))
            .collect()
    }

    /// Process one byte in streaming fashion
    #[inline(always)]
    pub fn push(&mut self, byte: u8) {
        match self.state {
            State::Normal => self.handle_normal(byte),
            State::Color => self.handle_color(byte),
            State::Rle => self.handle_rle(byte),
            State::RasterAttr => self.handle_raster_attr(byte),
        }
    }

    /// Handle a run of literal columns, a color selection or a repeat that
    /// `bytes` holds completely. Return 0 to leave the byte to `push`.
    #[inline]
    pub(super) fn push_run(&mut self, bytes: &[u8]) -> usize {
        if self.state != State::Normal { return 0; }
        match bytes[0] {
            b'?'..=b'~' => self.push_literals(bytes),
            command @ (b'#' | b'!') => {
                // Parse the short parameter once. Leave split and long
                // commands to the streaming state machine.
                let mut number = 0;
                let mut digits = 0;
                let next = loop {
                    let Some(&b) = bytes.get(digits + 1) else { return 0 };
                    if !b.is_ascii_digit() { break b; }
                    if digits == 4 { return 0; }
                    number = number * 10 + u32::from(b - b'0');
                    digits += 1;
                };
                if digits == 0 { return 0; }
                match next {
                    b'?'..=b'~' if command == b'!' => {
                        self.draw_sixel(next - b'?', number.max(1));
                        digits + 2
                    }
                    // A parameter list defines the color.
                    _ if command == b'#' && next != b';' => {
                        self.select(number);
                        digits + 1
                    }
                    _ => 0,
                }
            }
            _ => 0,
        }
    }

    /// Paint consecutive literal columns inside an allocated six-row band.
    /// Leave color changes, repeats, growth and terminators to the caller.
    fn push_literals(&mut self, bytes: &[u8]) -> usize {
        let y = self.y * 6;
        if !self.started || self.rle_count.is_some() || y + 6 > self.height || self.x >= self.width {
            return 0;
        }
        // A single column between commands needs no eight-column read and rewrite.
        if bytes.get(1).is_some_and(|b| !matches!(*b, b'?'..=b'~')) {
            self.draw_sixel(bytes[0] - b'?', 1);
            return 1;
        }
        let w = self.width as usize;
        let color = self.current_color;
        let start = self.x as usize;
        let bytes = &bytes[..bytes.len().min(w - start)];
        let band = &mut self.pixels[y as usize * w..][..6 * w];
        let (mut len, mut last, mut mask) = (0, 0, 0u8);
        while let Some(columns) = bytes[len..].first_chunk() {
            const ONES: u64 = u64::MAX / 255;
            let word = u64::from_le_bytes(*columns);
            let low = word & (ONES * 0x7f);
            let other = (word | (low + ONES) | !(low + ONES * 0x41)) & (ONES * 0x80);
            let count = other.trailing_zeros() as usize / 8;
            if count == 0 { break; }
            let bits = paint_columns(band, w, start + len, columns, count, color);
            if bits != 0 {
                mask |= bits;
                last = start + len + columns[..count].iter().rposition(|&b| b != b'?').unwrap() + 1;
            }
            len += count;
            if count != 8 { break; }
            // Input length includes later commands. Wait for two complete
            // groups so short color runs never pay the AVX2 call overhead.
            #[cfg(target_arch = "x86_64")]
            if len == 16 && bytes.len() >= 64 && std::is_x86_feature_detected!("avx2") {
                // SAFETY: AVX2 was detected at runtime.
                let (n, end, wide) = unsafe { paint_wide(band, w, start + len, &bytes[len..], color) };
                len += n;
                last = last.max(end);
                mask |= wide;
            }
        }
        // Fewer than eight columns before the edge or the end of the input.
        for &byte in &bytes[len..] {
            let bits = byte.wrapping_sub(b'?');
            if bits >= 64 { break; }
            for bit in (0..6).filter(|bit| bits >> bit & 1 != 0) { band[bit * w + start + len] = color; }
            mask |= bits;
            len += 1;
            if bits != 0 { last = start + len; }
        }
        self.x += len as u32;
        if mask != 0 {
            self.drew = true;
            self.used_w = self.used_w.max(last as u32);
            self.painted_w = self.painted_w.max(last as u32);
            self.painted_h = self.painted_h.max(y + 8 - mask.leading_zeros());
        }
        len
    }

    /// Handle normal state
    #[inline(always)]
    fn handle_normal(&mut self, byte: u8) {
        match byte {
            b'#' => {
                // Color command start
                self.param_buf.clear();
                self.state = State::Color;
            }
            b'!' => {
                // RLE start
                self.param_buf.clear();
                self.state = State::Rle;
            }
            b'$' => {
                // Graphics return (X=0)
                self.x = 0;
            }
            b'-' => {
                // Graphics newline (Y+=6, X=0)
                self.y = (self.y + 1).min(MAX_IMAGE_DIMENSION);
                self.x = 0;
            }
            b'"' => {
                // Raster attributes start
                self.param_buf.clear();
                self.state = State::RasterAttr;
            }
            0x3F..=0x7E => {
                // Sixel data character (6-bit pattern)
                let pattern = byte - 0x3F;
                let count = self.rle_count.take().unwrap_or(1);
                self.draw_sixel(pattern, count);
            }
            _ => {
                // Ignore
            }
        }
    }

    /// Handle color command (#Pc or #Pc;Pu;Px;Py;Pz)
    #[inline(always)]
    fn handle_color(&mut self, byte: u8) {
        match byte {
            b'0'..=b'9' | b';' => {
                if self.param_buf.len() < 64 {
                    self.param_buf.push(byte as char);
                }
            }
            _ => {
                // Command end, parse and apply
                self.parse_color_command();
                self.state = State::Normal;
                self.handle_normal(byte);
            }
        }
    }

    /// Handle RLE count (!n)
    #[inline(always)]
    fn handle_rle(&mut self, byte: u8) {
        match byte {
            b'0'..=b'9' => {
                if self.param_buf.len() < 64 {
                    self.param_buf.push(byte as char);
                }
            }
            _ => {
                // Count finalized; zero or omitted counts as 1
                let count: u32 = decimal(&self.param_buf);
                self.rle_count = Some(count.clamp(1, MAX_IMAGE_DIMENSION));
                self.state = State::Normal;
                if !(0x3F..=0x7E).contains(&byte) {
                    self.rle_count = None;
                }
                self.handle_normal(byte);
            }
        }
    }

    /// Handle raster attributes ("Pan;Pad;Ph;Pv)
    #[inline(always)]
    fn handle_raster_attr(&mut self, byte: u8) {
        match byte {
            b'0'..=b'9' | b';' => {
                if self.param_buf.len() < 64 {
                    self.param_buf.push(byte as char);
                }
            }
            _ => {
                self.parse_raster_attr();
                self.state = State::Normal;
                self.handle_normal(byte);
            }
        }
    }

    /// Select a color register. DEC terminals wrap the index.
    #[inline]
    fn select(&mut self, register: u32) -> u16 {
        let register = (register as usize % COLOR_REGISTERS) as u16;
        self.used[self.register as usize] |= std::mem::take(&mut self.drew);
        self.register = register;
        self.current_color = self.entries[register as usize];
        register
    }

    /// Parse color command
    fn parse_color_command(&mut self) {
        let mut numbers = self.param_buf.split(';').map(decimal);
        let register = numbers.next().unwrap_or(0);
        let values = [numbers.next(), numbers.next(), numbers.next(), numbers.next()];
        let color_idx = self.select(register);
        if let [Some(pu), Some(px), Some(py), Some(pz)] = values {
            // Color definition: #Pc;Pu;Px;Py;Pz (1 = HLS, 2 = RGB 0-100)
            let rgb = match pu {
                1 => hls_to_rgb(px.min(360), py.min(100), pz.min(100)),
                2 => (
                    percent_channel(px),
                    percent_channel(py),
                    percent_channel(pz),
                ),
                _ => return,
            };
            self.define(color_idx, [rgb.0, rgb.1, rgb.2, 255]);
            trace!("Sixel: color definition #{} = {:?}", color_idx, rgb);
        }
    }

    /// Set a register. Pixels it already painted keep their color: high
    /// color encoders (img2sixel -I) reuse the registers in every band.
    fn define(&mut self, register: u16, color: [u8; 4]) {
        let entry = &mut self.entries[register as usize];
        if self.palette[*entry as usize] == color {
            return;
        }
        if *entry != register || self.used[register as usize] {
            let next = self.palette.len();
            if let Some(&shared) = self.added.get(&color) {
                *entry = shared;
            } else if next <= u16::MAX as usize {
                self.palette.push(color);
                self.added.insert(color, next as u16);
                *entry = next as u16;
            }
            // More than 64511 added colors: keep the previous one.
        } else {
            self.palette[register as usize] = color;
        }
        self.current_color = *entry;
    }

    /// Parse raster attributes; omitted or zero aspect values count as 1.
    fn parse_raster_attr(&mut self) {
        let mut parts = self.param_buf.split(';').map(decimal);
        let mut next = || parts.next().unwrap_or(0);
        let (pan, pad, ph, pv) = (next().max(1), next().max(1), next(), next());
        self.aspect = reduce_aspect(pan, pad);
        if ph > 0 && pv > 0 {
            self.declared = (ph.min(MAX_IMAGE_DIMENSION), pv.min(MAX_IMAGE_DIMENSION));
            self.ensure_size(self.declared.0, self.declared.1);
        }
        trace!("Sixel: raster attributes {}:{} {}x{}", pan, pad, ph, pv);
    }

    /// Lay the background when the first sixel arrives (xterm): with P2 of
    /// 0 or 2 the declared area starts out in color register 0.
    #[cold]
    fn start(&mut self) {
        self.started = true;
        if self.transparent_background {
            return;
        }
        let (w, h) = (self.declared.0.min(self.width), self.declared.1.min(self.height));
        for row in 0..h {
            let start = (row * self.width) as usize;
            self.pixels[start..start + w as usize].fill(0);
        }
        self.painted_w = self.painted_w.max(w);
        self.painted_h = self.painted_h.max(h);
    }

    /// Draw Sixel pattern — hot path, called for every sixel data character.
    /// Writes directly to the pixel buffer without per-pixel ensure_size.
    #[inline(always)]
    fn draw_sixel(&mut self, pattern: u8, count: u32) {
        if !self.started {
            self.start();
        }
        let py_base = self.y * 6;
        if py_base >= MAX_IMAGE_DIMENSION {
            return;
        }
        let count = count.min(MAX_IMAGE_DIMENSION.saturating_sub(self.x));
        if pattern == 0 {
            // Moves right without painting or growing the image.
            self.x += count;
            return;
        }
        self.drew = true;
        let max_x = self.x + count;
        // Single ensure_size for the entire run
        self.ensure_size(max_x, py_base + 6);
        let w = self.width;
        let color = self.current_color;
        let pixels = &mut self.pixels;
        let len = pixels.len();
        let painted = count.min(w.saturating_sub(self.x));
        let mut lowest = 0;
        // Literal columns are common in dithered images. Visit only the
        // set bits in ascending order so the last write gives the height.
        if painted == 1 {
            let mut bits = pattern;
            while bits != 0 {
                let bit = bits.trailing_zeros();
                let offset = ((py_base + bit) * w + self.x) as usize;
                if offset >= len { break; }
                pixels[offset] = color;
                lowest = py_base + bit + 1;
                bits &= bits - 1;
            }
        } else {
            for bit in 0u32..6 {
                if (pattern >> bit) & 1 == 0 {
                    continue;
                }
                let row_start = ((py_base + bit) * w + self.x) as usize;
                if row_start + painted as usize <= len {
                    pixels[row_start..row_start + painted as usize].fill(color);
                    lowest = py_base + bit + 1;
                }
            }
        }
        if painted > 0 && lowest > 0 {
            self.painted_w = self.painted_w.max(self.x + painted);
            self.painted_h = self.painted_h.max(lowest);
        }
        self.x += count;
    }

    /// Ensure image size
    #[inline(always)]
    fn ensure_size(&mut self, new_w: u32, new_h: u32) {
        self.ensure_size_with_limit(new_w, new_h, MAX_PIXEL_BUFFER_SIZE / 4);
    }

    fn ensure_size_with_limit(&mut self, new_w: u32, new_h: u32, max_pixels: usize) {
        let needed_w = self.used_w.max(new_w).min(MAX_IMAGE_DIMENSION);
        if new_w <= self.width && new_h <= self.height {
            self.used_w = needed_w;
            return;
        }

        // With no raster header a single band can grow one pixel at a time,
        // so pad the stride geometrically. Padding is limited to what fits
        // the byte cap at the current height, and is dropped again when the
        // height grows, so it never makes an otherwise valid image too big.
        let target_h = new_h.max(self.height).min(MAX_IMAGE_DIMENSION);
        let max_w = (max_pixels / target_h.max(1) as usize)
            .min(MAX_IMAGE_DIMENSION as usize) as u32;
        if needed_w > max_w {
            // Every further sixel column of the image ends up here.
            if !std::mem::replace(&mut self.warned, true) {
                warn!("Sixel: image size {needed_w}x{target_h} exceeds buffer limit, ignoring");
            }
            return;
        }
        let padded = if new_w > self.width { self.width.saturating_mul(2) } else { self.width };
        // Once height exhausts the budget, shed all padding at once.
        // Clamping the old stride to max_w would copy the entire image
        // again for every subsequent six-pixel band.
        let target_w = if self.width > max_w { needed_w } else { padded.max(needed_w).min(max_w) };
        self.used_w = needed_w;

        if self.width == target_w {
            self.pixels.resize((target_w * target_h) as usize, HOLE);
            self.height = target_h;
        } else if self.width == 0 {
            // Initialize
            self.width = target_w;
            self.height = target_h;
            self.pixels = vec![HOLE; (target_w * target_h) as usize];
        } else {
            // Restride, preserving the used columns
            #[cfg(test)]
            {
                self.reallocs += 1;
            }
            let copy_w = self.width.min(target_w) as usize;
            let mut new_pixels = vec![HOLE; (target_w * target_h) as usize];
            for row in 0..self.height as usize {
                let src = row * self.width as usize;
                let dst = row * target_w as usize;
                new_pixels[dst..dst + copy_w].copy_from_slice(&self.pixels[src..src + copy_w]);
            }
            self.pixels = new_pixels;
            self.width = target_w;
            self.height = target_h;
        }
    }

    #[cfg(test)]
    pub fn finish(self, id: u32) -> Option<SixelImage> {
        self.finish_with_registers(id, None)
    }

    pub(super) fn finish_with_registers(mut self, id: u32, shared: Option<&mut Registers>) -> Option<SixelImage> {
        // ST can terminate a register definition without any pixel data.
        if self.state == State::Color {
            self.parse_color_command();
        }
        if self.state == State::RasterAttr { self.parse_raster_attr(); }
        if !self.started { self.start(); }
        let image = self.render(id);
        if let Some(registers) = shared {
            for (color, &entry) in registers.0.iter_mut().zip(&self.entries) {
                *color = self.palette[entry as usize];
            }
        }
        image
    }

    /// Decode complete, generate RGBA image. The image is the declared
    /// raster size grown to cover every painted pixel, scaled by the pixel
    /// aspect ratio.
    fn render(&self, id: u32) -> Option<SixelImage> {
        let (src_w, src_h) = (
            self.declared.0.max(self.painted_w).min(self.width),
            self.declared.1.max(self.painted_h).min(self.height),
        );
        if src_w == 0 || src_h == 0 {
            return None;
        }
        let (pix_v, pix_h) = self.aspect;
        let (width, height) = (src_w * pix_h, src_h * pix_v);
        if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
            warn!("Sixel: scaled image {}x{} exceeds the size limit, skipping", width, height);
            return None;
        }

        // Check RGBA buffer size (4 bytes per pixel)
        let rgba_size = (width as usize)
            .checked_mul(height as usize)
            .and_then(|wh| wh.checked_mul(4));
        let rgba_size = match rgba_size {
            Some(size) if size <= MAX_PIXEL_BUFFER_SIZE => size,
            _ => {
                warn!("Sixel: RGBA buffer too large ({}x{}x4), skipping", width, height);
                return None;
            }
        };

        // The transparent entry at HOLE lets us expand a row directly into packed RGBA pixels.
        let rgba = |idx: u16| self.palette[idx as usize];
        let mut data = Vec::with_capacity(rgba_size / 4);
        let expand = |data: &mut Vec<[u8; 4]>, indices: &[u16]| {
            #[cfg(target_arch = "x86_64")]
            if indices.len() >= 128 && std::is_x86_feature_detected!("avx2") {
                // SAFETY: AVX2 was detected above.
                return unsafe { expand_palette(data, indices, &self.palette) };
            }
            data.extend(indices.iter().map(|&idx| rgba(idx)));
        };
        for row in 0..src_h {
            let start = (row * self.width) as usize;
            let line_start = data.len();
            let indices = &self.pixels[start..start + src_w as usize];
            if pix_h == 1 {
                expand(&mut data, indices);
            } else {
                for &idx in indices {
                    let pixel = rgba(idx);
                    for _ in 0..pix_h {
                        data.push(pixel);
                    }
                }
            }
            let line_end = data.len();
            for _ in 1..pix_v {
                data.extend_from_within(line_start..line_end);
            }
        }

        let data = data.into_flattened();
        trace!("Sixel: decode complete {}x{} ({} bytes)", width, height, data.len());

        Some(SixelImage { id, width, height, data })
    }
}

/// Reduce a pixel aspect ratio (vertical:horizontal) to factors of at most ten.
fn reduce_aspect(vertical: u32, horizontal: u32) -> (u32, u32) {
    fn gcd(a: u32, b: u32) -> u32 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    let g = gcd(vertical, horizontal).max(1);
    let (mut v, mut h) = (vertical / g, horizontal / g);
    if v.max(h) <= 10 { return (v.max(1), h.max(1)); }
    // Scale both axes together. Choose the closest representable ratio.
    let target = v as f64 / h.max(1) as f64;
    let mut error = f64::INFINITY;
    for den in 1..=10 {
        let num = (target * den as f64).round().clamp(1., 10.) as u32;
        let delta = (target - num as f64 / den as f64).abs();
        if delta < error {
            (v, h) = (num, den);
            error = delta;
        }
    }
    (v, h)
}

impl Default for SixelDecoder {
    fn default() -> Self {
        Self::new()
    }
}

fn percent_channel(value: u32) -> u8 {
    ((value.min(100) * 255 + 50) / 100) as u8
}

/// Convert HLS (0-360, 0-100, 0-100) to RGB (0-255)
/// DEC's hue wheel starts at blue (0 = blue, 120 = red, 240 = green), so it is
/// rotated onto the usual red-based wheel first, as xterm does.
fn hls_to_rgb(h: u32, l: u32, s: u32) -> (u8, u8, u8) {
    if s == 0 {
        // Achromatic
        let v = percent_channel(l);
        return (v, v, v);
    }

    let h = ((h + 240) % 360) as f32;
    let l = l as f32 / 100.0;
    let s = s as f32 / 100.0;

    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;

    let (r1, g1, b1) = match h as u32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    let r = ((r1 + m) * 255.0).round().min(255.0).max(0.0) as u8;
    let g = ((g1 + m) * 255.0).round().min(255.0).max(0.0) as u8;
    let b = ((b1 + m) * 255.0).round().min(255.0).max(0.0) as u8;

    (r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hls_hue_follows_the_dec_color_wheel() {
        // DEC HLS: 0 = blue, 120 = red, 240 = green.
        assert_eq!(hls_to_rgb(0, 50, 100), (0, 0, 255));
        assert_eq!(hls_to_rgb(120, 50, 100), (255, 0, 0));
        assert_eq!(hls_to_rgb(240, 50, 100), (0, 255, 0));
        assert_eq!(hls_to_rgb(360, 50, 100), (0, 0, 255));
    }

    #[test]
    fn incomplete_repeat_preserves_the_next_command() {
        assert_eq!(decode(&[], b"!5-@").height, 7);
        assert_eq!(decode(&[], b"!5#1@").data, decode(&[], b"#1@").data);
        assert_eq!(reduce_aspect(100, 9), (10, 1));
        assert_eq!(reduce_aspect(9, 100), (1, 10));
    }

    #[test]
    fn declared_empty_raster_obeys_background_mode() {
        for (mode, alpha) in [(0, 255), (1, 0), (2, 255)] {
            let image = decode(&[0, mode], b"\"1;1;2;3");
            assert_eq!((image.width, image.height), (2, 3));
            assert!(image.data.chunks_exact(4).all(|p| p[3] == alpha));
        }
    }

    #[test]
    fn test_simple_sixel() {
        let mut decoder = SixelDecoder::new();
        // 1x6 red vertical line
        // #0;2;100;0;0 sets color 0 to red
        // ? (0x3F) is all bits 0
        // ~ (0x7E) is all bits 1 (paints 6 vertical pixels)
        for b in b"#0;2;100;0;0~" {
            decoder.push(*b);
        }
        let img = decoder.finish(1).unwrap();
        assert_eq!(img.width, 1);
        assert_eq!(img.height, 6);
        // First pixel is red
        assert_eq!(&img.data[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn palette_255_and_transparent_pixel_are_distinct() {
        let mut decoder = SixelDecoder::new();
        for &byte in b"#255;2;100;0;0@?@" {
            decoder.push(byte);
        }
        let image = decoder.finish(1).unwrap();
        assert_eq!(&image.data[..8], &[255, 0, 0, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn last_register_and_wrapped_zero_leave_holes_transparent() {
        let img = decode(&[0, 1], b"#1023;2;100;0;0@?#1024;2;0;100;0@#1023@");
        assert_eq!(img.data, [
            255, 0, 0, 255, 0, 0, 0, 0, 0, 255, 0, 255, 255, 0, 0, 255,
        ]);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn wide_palette_matches_scalar_including_holes_and_redefined_colors() {
        if !std::is_x86_feature_detected!("avx2") { return; }
        let palette: Vec<_> = (0..=u16::MAX).map(|i| (u32::from(i) * 65537).to_ne_bytes()).collect();
        let indices: Vec<_> = (0..=u16::MAX).rev().collect();
        for tail in 0..8 {
            let mut data = vec![[0; 4]];
            // SAFETY: AVX2 was detected above.
            unsafe { super::expand_palette(&mut data, &indices[tail..], &palette); }
            assert_eq!(data[0], [0; 4]);
            assert!(data[1..].iter().eq(palette.iter().rev().skip(tail)));
        }
    }

    #[test]
    fn long_literals_preserve_prior_ink_and_stop_at_each_command_lane() {
        for lane in 0..16 {
            let mut bytes = b"\"1;1;257;12#1!257~$#2".to_vec();
            bytes.extend((0..128 + lane).map(|i| b'?' + (i % 64) as u8));
            bytes.extend_from_slice(b"#3!2~-#4");
            bytes.extend([b'?'; 80]);
            bytes.extend(b'?'..=b'~');
            bytes.extend([b'?'; 47]);
            let expected = decode(&[0, 1], &bytes);
            for chunk in [63, 64, 65, 97, 4096] {
                assert_eq!(decode_runs(&[0, 1], &bytes, chunk).data, expected.data);
            }
        }
    }

    #[test]
    fn literal_columns_match_runs_for_every_sixel_mask() {
        for pattern in b'?'..=b'~' {
            for count in [2, 7, 65] {
                let prefix = b"\"1;1;1;1#1;2;100;0;0";
                let mut literal = prefix.to_vec();
                literal.extend(std::iter::repeat_n(pattern, count));
                let mut run = prefix.to_vec();
                run.extend_from_slice(format!("!{count}").as_bytes());
                run.push(pattern);
                let a = decode(&[0, 1], &literal);
                let b = decode(&[0, 1], &run);
                assert_eq!((a.width, a.height), (b.width, b.height));
                assert_eq!(a.data, b.data, "pattern={pattern} count={count}");
            }
        }
    }

    #[test]
    fn redefined_registers_keep_painted_pixels() {
        // img2sixel -I: every pass defines and paints the same registers.
        let mut shared = Registers::default();
        let mut decoder = SixelDecoder::with_registers(&[0, 1], Some(&shared));
        for &b in b"#0;2;100;0;0@#1;2;0;100;0@#0;2;0;0;100@#1;2;100;0;0@#0;2;0;100;0@#1@" {
            decoder.push(b);
        }
        let image = decoder.finish_with_registers(1, Some(&mut shared)).unwrap();
        let (r, g, b) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]);
        assert_eq!(image.data, [r, g, b, r, g, r].concat());
        assert_eq!(shared.0.len(), COLOR_REGISTERS + 1);
        assert_eq!((shared.0[0], shared.0[1], shared.0[HOLE as usize]), (g, r, [0; 4]));
        // A background register defined after the first sixel still applies.
        let img = decode(&[], b"\"1;1;2;1#1;2;100;0;0@#0;2;0;0;100");
        assert_eq!(img.data, [r, b].concat());
    }

    #[test]
    fn high_color_bands_match_the_source_pixels() {
        // More distinct colors than registers, 255 at a time.
        let mut data = Vec::new();
        let mut expected = Vec::new();
        for band in 0..20u32 {
            for reg in 0..255u32 {
                let (r, g, b) = (reg % 101, band * 5, reg / 101 * 30);
                data.extend_from_slice(format!("#{reg};2;{r};{g};{b}@").as_bytes());
                expected.extend([percent_channel(r), percent_channel(g), percent_channel(b), 255]);
            }
            data.push(b'-');
        }
        let image = decode(&[0, 1], &data);
        assert_eq!((image.width, image.height), (255, 115));
        for (band, row) in expected.chunks_exact(255 * 4).enumerate() {
            let start = band * 6 * 255 * 4;
            assert_eq!(&image.data[start..start + row.len()], row, "band {band}");
        }
    }

    #[test]
    fn oversized_parameters_saturate() {
        let mut decoder = SixelDecoder::new();
        for &byte in b"#99999999999999999999;2;99999999999999999999;0;0!99999999999999999999~" {
            decoder.push(byte);
        }
        assert_eq!(decoder.x, MAX_IMAGE_DIMENSION);
        assert_eq!(decoder.palette[COLOR_REGISTERS - 1], [255, 0, 0, 255]);
    }

    #[test]
    fn test_rle() {
        let mut decoder = SixelDecoder::new();
        // Repeat 3 times
        for b in b"#0;2;0;100;0!3~" {
            decoder.push(*b);
        }
        let img = decoder.finish(1).unwrap();
        assert_eq!(img.width, 3);
        assert_eq!(img.height, 6);
    }

    #[test]
    fn test_color_selection() {
        let mut decoder = SixelDecoder::new();
        // Set color 0 to red, color 1 to blue and draw
        for b in b"#0;2;100;0;0~#1;2;0;0;100~" {
            decoder.push(*b);
        }
        let img = decoder.finish(1).unwrap();
        assert_eq!(img.width, 2);
        // First column is red
        assert_eq!(&img.data[0..4], &[255, 0, 0, 255]);
        // Second column is blue
        assert_eq!(&img.data[4..8], &[0, 0, 255, 255]);
    }

    #[test]
    fn tall_image_drops_stride_padding_once() {
        let mut d = SixelDecoder::new();
        // Use a small pixel budget to cross the stride limit in a few bands.
        d.ensure_size_with_limit(32, 6, 4096);
        d.ensure_size_with_limit(33, 6, 4096);
        assert_eq!(d.width, 64);
        d.pixels[5 * 64 + 32] = 7;
        let before = d.reallocs;
        for height in (12..=120).step_by(6) {
            d.ensure_size_with_limit(33, height, 4096);
        }
        assert_eq!(d.reallocs - before, 1);
        assert_eq!(d.height, 120);
        assert_eq!(d.pixels[5 * d.width as usize + 32], 7);
    }

    #[test]
    fn wide_band_after_many_rows_grows_geometrically() {
        let mut decoder = SixelDecoder::new();
        let mut data = b"#1;2;100;0;0".to_vec();
        data.extend(std::iter::repeat_n(b'-', 100));
        data.extend(std::iter::repeat_n(b'~', 6000));
        data.iter().for_each(|&b| decoder.push(b));
        assert!(decoder.reallocs < 32, "{} reallocations", decoder.reallocs);
        let image = decoder.finish(1).unwrap();
        assert_eq!((image.width, image.height), (6000, 606));
        let last_row = 605 * 6000 * 4;
        assert_eq!(&image.data[last_row..last_row + 4], &[255, 0, 0, 255]);
        assert_eq!(&image.data[image.data.len() - 4..], &[255, 0, 0, 255]);
    }

    #[test]
    fn huge_raster_aspect_does_not_overflow() {
        assert_eq!(reduce_aspect(u32::MAX, 1), (10, 1));
        assert_eq!(reduce_aspect(1, u32::MAX), (1, 10));
    }

    fn decode(params: &[u16], data: &[u8]) -> SixelImage {
        let mut decoder = SixelDecoder::with_params(params);
        data.iter().for_each(|&b| decoder.push(b));
        decoder.finish(1).unwrap()
    }

    fn decode_runs(params: &[u16], data: &[u8], chunk: usize) -> SixelImage {
        let mut decoder = SixelDecoder::with_params(params);
        for mut bytes in data.chunks(chunk) {
            while !bytes.is_empty() {
                let n = decoder.push_run(bytes);
                if n == 0 { decoder.push(bytes[0]); }
                bytes = &bytes[n.max(1)..];
            }
        }
        decoder.finish(1).unwrap()
    }

    #[test]
    fn sixel_literal_runs_match_individual_columns() {
        for header in [b"".as_slice(), b"\"1;1;19;11", b"\"1;1;180;24"] {
            let mut data = header.to_vec();
            data.extend_from_slice(b"#1!3~???");
            data.extend(b'?'..=b'~');
            data.extend_from_slice(b"???$#1;2;100;20;0????@!2~-#3???@A??-#4!3~?@???");
            for params in [[0, 0], [0, 1]] {
                let a = decode(&params, &data);
                for chunk in [1, 5, 17, 4096] {
                    let b = decode_runs(&params, &data, chunk);
                    assert_eq!((a.width, a.height), (b.width, b.height));
                    assert_eq!(a.data, b.data);
                }
            }
        }
    }

    #[test]
    fn sixel_runs_match_single_bytes_for_random_commands() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 33) as usize % n
        };
        let commands = ["$", "-", "#", "!", ";", "#0", "#0012", "#1024", "#99999", "!0~", "!3#2", "!7$", "!12~", "!00005N",
            "!300A", "#2;2;9;80;30", "#3;1;120;50", "\r\n", "\x7f", "\u{e9}", "?", "????????"];
        for round in 0..400 {
            let mut data = [&b""[..], b"\"1;1;40;12", b"\"1;1;7;30"][round % 3].to_vec();
            for _ in 0..60 {
                if next(2) == 0 {
                    data.extend_from_slice(commands[next(commands.len())].as_bytes());
                } else {
                    data.extend((0..next(30)).map(|_| b'?' + next(64) as u8));
                }
            }
            data.extend_from_slice(b"#1~");
            let params = [0, (round % 2) as u16];
            let a = decode(&params, &data);
            for chunk in [1, 1 + next(20), 4096] {
                let b = decode_runs(&params, &data, chunk);
                assert_eq!((a.width, a.height), (b.width, b.height), "{:?}", data.escape_ascii().to_string());
                assert!(a.data == b.data, "chunk {chunk}: {}", data.escape_ascii());
            }
        }
    }

    #[test]
    #[ignore = "Sixel decode timing"]
    fn bench_sixel_decode() {
        for (width, height) in [(640, 360), (1000, 564), (1920, 1080)] {
            let mut body = Vec::new();
            for _ in 0..height / 6 {
                for color in 1..=4 {
                    body.extend_from_slice(format!("#{color}").as_bytes());
                    body.extend((0..width).map(|x| (63 + (x * 13 + color * 17) % 64) as u8));
                    body.push(b'$');
                }
                body.extend_from_slice(b"#5~-");
            }
            let reference = decode(&[0, 1], &body);
            assert_eq!((reference.width, reference.height), (width, height));
            for declared in [false, true] {
                let mut bytes = if declared {
                    format!("\"1;1;{width};{height}").into_bytes()
                } else {
                    Vec::new()
                };
                bytes.extend_from_slice(&body);
                let mut times = Vec::new();
                for _ in 0..9 {
                    let start = std::time::Instant::now();
                    let image = decode_runs(&[0, 1], &bytes, 4096);
                    times.push(start.elapsed());
                    assert_eq!(image.data, reference.data);
                }
                times.sort_unstable();
                eprintln!("{width}x{height} declared={declared} median {:?}", times[4]);
            }
        }
    }

    #[test]
    fn incremental_stride_and_band_growth_match_preallocated_raster() {
        let body = b"#1~~~~~-$#2!3~??~-$#3!11~";
        let grown = decode(&[0, 1], body);
        let declared = decode(&[0, 1], &[&b"\"1;1;11;18"[..], body].concat());
        assert_eq!((grown.width, grown.height), (11, 18));
        assert_eq!(grown.data, declared.data);
    }

    #[test]
    fn size_follows_painted_pixels_and_raster_attributes() {
        // One painted bit: 1x1, not a full 6-pixel band.
        let img = decode(&[0, 1], b"#1@");
        assert_eq!((img.width, img.height), (1, 1));
        // Trailing '?' sixels and unset bits do not grow the image.
        let img = decode(&[0, 1], b"#1A??");
        assert_eq!((img.width, img.height), (1, 2));
        // A declared raster size is kept even when not fully painted...
        let img = decode(&[0, 1], b"\"1;1;4;3#1@");
        assert_eq!((img.width, img.height), (4, 3));
        // ...and painted pixels beyond it still count.
        let img = decode(&[0, 1], b"\"1;1;2;2#1~~~");
        assert_eq!((img.width, img.height), (3, 6));
    }

    #[test]
    fn palette_percentages_round_to_the_nearest_channel() {
        let img = decode(&[], b"#1;2;3;50;99@#2;1;0;50;0@#3;2;0;100;101@");
        assert_eq!(
            img.data,
            [8, 128, 252, 255, 128, 128, 128, 255, 0, 255, 255, 255]
        );
    }

    #[test]
    fn background_mode_fills_the_declared_area_with_register_0() {
        // P2 = 0: unpainted pixels in the raster area take register 0.
        let img = decode(&[0, 0], b"\"1;1;2;1#0;2;0;0;100#1;2;100;0;0@");
        assert_eq!(img.data, [255, 0, 0, 255, 0, 0, 255, 255]);
        // P2 = 1: they stay transparent.
        let img = decode(&[0, 1], b"\"1;1;2;1#1;2;100;0;0@");
        assert_eq!(img.data, [255, 0, 0, 255, 0, 0, 0, 0]);
        // Without raster attributes there is no area to fill (xterm).
        let img = decode(&[], b"#1;2;100;0;0@?@");
        assert_eq!(&img.data[4..8], &[0, 0, 0, 0]);
    }

    #[test]
    fn raster_aspect_ratio_scales_pixels() {
        let img = decode(&[0, 1], b"\"2;1;1;1#1@");
        assert_eq!((img.width, img.height), (1, 2));
        // Partial raster attributes are accepted; zero means 1.
        let img = decode(&[0, 1], b"\"0;0#1@");
        assert_eq!((img.width, img.height), (1, 1));
        assert_eq!(reduce_aspect(200, 100), (2, 1));
        assert_eq!(reduce_aspect(1, 50), (1, 10));
    }

    #[test]
    fn color_registers_wrap_and_reach_past_255() {
        let img = decode(&[0, 1], b"#300;2;0;100;0@#1324@");
        assert_eq!(&img.data[..8], &[0, 255, 0, 255, 0, 255, 0, 255]);
        // An unknown color space defines nothing but still selects.
        let img = decode(&[0, 1], b"#2;9;100;100;100@");
        assert_eq!(&img.data[..4], &[204, 33, 33, 255]);
    }

    #[test]
    fn dcs_parameter_text_is_parsed() {
        assert_eq!(SixelDecoder::params_from_text(b"0;1;0"), [0, 1, 0]);
        assert_eq!(SixelDecoder::params_from_text(b";1"), [0, 1]);
    }

}
