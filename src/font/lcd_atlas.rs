//! LCD subpixel rendering glyph atlas
//!
//! Uses FreeType for LCD subpixel rendering.
//! Used separately from the normal grayscale atlas.

use anyhow::{anyhow, Result};
use glow::HasContext;
use log::{debug, info, warn};
use std::collections::HashMap;

use super::freetype::{FtFont, FtGlyph, HintingMode, LcdFilterMode, LcdMode, SubpixelPhase};

pub fn is_selector(ch: char) -> bool {
    matches!(ch as u32, 0xfe00..=0xfe0f | 0xe0100..=0xe01ef)
}

/// Glyph ID based lookup key
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub struct GlyphKey {
    pub font_idx: u8,
    pub glyph_id: u16,
}

/// Glyph key with subpixel phase
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PhasedGlyphKey {
    ch: char,
    phase: u8, // 0, 1, 2
}

pub const ATLAS_SIDE: u32 = 2048;
const _: () = assert!(ATLAS_SIDE * 2 <= u16::MAX as u32);

/// Glyph information
#[derive(Debug, Clone, Copy, Default)]
#[allow(dead_code)]
pub struct GlyphInfo {
    /// Origin and extent in half texels, independent of GPU texture growth.
    pub atlas: [u16; 4],
    pub width: u32,
    pub height: u32,
    pub bearing_x: f32,
    pub bearing_y: f32,
    pub advance: f32,
}

/// Font style variant
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontStyle {
    Regular,
    Bold,
    Italic,
    BoldItalic,
}

// Center the em box of the selected CJK fallback, never the ink bounds.
// Keep a common origin for punctuation, kana and synthetic bold variants.
fn place_cjk(mut glyph: FtGlyph, ch: char, cell: f32, em: u32) -> FtGlyph {
    glyph.bearing_x += cjk_offset(ch, glyph.advance, cell, em);
    glyph
}

fn cjk_offset(ch: char, advance: f32, cell: f32, em: u32) -> i32 {
    let extra = 2.0 * cell - em as f32;
    if extra > 0.0
        && advance >= em as f32
        && advance < 2.0 * cell
        && matches!(ch as u32, 0x3000..=0x30ff | 0x31f0..=0x31ff | 0x3400..=0x4dbf
            | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0xff01..=0xff60 | 0x20000..=0x323af)
        && unicode_width::UnicodeWidthChar::width(ch) == Some(2)
    {
        // Emboldening can increase the advance. Stay within the available space.
        let room = 2.0 * cell - advance;
        return (extra * 0.5).round().min(room) as i32;
    }
    0
}

// Reduce partial coverage a by half of a * (1 - a), rounded to 8 bits.
fn cjk_bold_coverage(sample: u8) -> u8 {
    let a = u16::from(sample);
    sample - ((a * (255 - a) + 255) / 510) as u8
}

fn adjust_cjk_bold(bitmap: &mut [u8], width: usize, mode: LcdMode) {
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
        } else {
            *sample = cjk_bold_coverage(*sample);
        }
    }
}

/// LCD subpixel rendering glyph atlas
#[allow(dead_code)]
pub struct LcdGlyphAtlas {
    full: bool,
    texture: glow::Texture,
    /// Glyphs without subpixel phase (backward compatible)
    glyphs: HashMap<char, GlyphInfo>,
    ascii: [Option<GlyphInfo>; 128],
    fitted_icons: HashMap<char, GlyphInfo>,
    clusters: HashMap<String, Option<Vec<GlyphInfo>>>,
    /// Glyphs with subpixel phase (1/3px precision)
    phased_glyphs: HashMap<PhasedGlyphKey, GlyphInfo>,
    glyph_id_map: HashMap<GlyphKey, GlyphInfo>,
    /// Bold glyphs (synthetic embolden)
    bold_glyphs: HashMap<char, GlyphInfo>,
    bold_phased_glyphs: HashMap<PhasedGlyphKey, GlyphInfo>,
    /// Italic glyphs (synthetic shear)
    italic_glyphs: HashMap<char, GlyphInfo>,
    italic_phased_glyphs: HashMap<PhasedGlyphKey, GlyphInfo>,
    /// Bold+Italic glyphs
    bold_italic_glyphs: HashMap<char, GlyphInfo>,
    bold_italic_phased_glyphs: HashMap<PhasedGlyphKey, GlyphInfo>,
    pub atlas_width: u32,
    pub atlas_height: u32,
    texture_rows: u32,
    pub cell_width: f32,
    pub cell_height: f32,
    pub ascent: f32,
    solid_uv: (f32, f32),

    // FreeType font
    font_main: FtFont,
    // Cache successful lookups and misses until the next font size change.
    styles: [std::cell::OnceCell<Option<FtFont>>; 3],
    cjk_bold: std::cell::OnceCell<Option<FtFont>>,
    font_symbols: Option<FtFont>,
    font_cjk: Option<FtFont>,
    /// Symbols and CJK fonts that could not take the current size. They
    /// are retried on the next size change.
    parked_fonts: [Option<FtFont>; 2],
    /// Dynamically loaded fallback fonts (from fontconfig, keyed by file path)
    font_fallbacks: Vec<((std::path::PathBuf, u32), FtFont)>,
    font_size: u32,
    /// LCD settings (stored for creating fallback fonts)
    lcd_mode: LcdMode,
    lcd_filter: LcdFilterMode,
    lcd_weights: Option<[u8; 5]>,
    hinting_mode: HintingMode,

    // Shelf packing
    cursor_x: u32,
    cursor_y: u32,
    row_height: u32,

    // CPU-side texture data (RGB8)
    atlas_data: Vec<u8>,
    damage: super::AtlasDamage,

    /// Enable subpixel phase rendering
    subpixel_positioning: bool,
}

#[allow(dead_code)]
impl LcdGlyphAtlas {
    /// Compute the same cell geometry before EGL setup and when rendering.
    pub fn metrics(font: &FtFont, size: f32) -> (f32, f32, f32) {
        let (ascent, descender, line_height) = font.line_metrics();
        // Leave one pixel below the descent to prevent clipping.
        let height = line_height.max(ascent - descender).ceil() + 1.0;
        let width = font.rasterize('M').map(|g| g.advance.round())
            .unwrap_or((size * 0.6).round());
        (width, height, ascent)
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

        // Atlas size (RGB8 uses 3x memory)
        let atlas_width = ATLAS_SIDE;
        let atlas_height = ATLAS_SIDE;

        // RGB8 format (3 bytes per pixel)
        let mut atlas_data = vec![0u8; (atlas_width * 2 * 3) as usize];

        // White pixel for rectangle drawing (2x2)
        let aw = atlas_width as usize;
        for y in 0..2 {
            for x in 0..2 {
                let idx = (y * aw + x) * 3;
                atlas_data[idx] = 255; // R
                atlas_data[idx + 1] = 255; // G
                atlas_data[idx + 2] = 255; // B
            }
        }
        let solid_uv = (0.5 / atlas_width as f32, 0.5 / atlas_height as f32);

        let mut glyphs = HashMap::new();

        // Shelf packing initial position
        let pad = 4u32;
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

                let required = ((y0 + bh) * atlas_width * 3) as usize;
                if required > atlas_data.len() {
                    atlas_data.resize(required, 0);
                }
                // Copy RGB bitmap
                for y in 0..bh {
                    for x in 0..bw {
                        let pixel_idx = (y * bw + x) as usize;
                        let dst_idx = (((y0 + y) * atlas_width + (x0 + x)) * 3) as usize;
                        if let Some(rgb) = glyph_pixel_rgb(&ft_glyph.bitmap, pixel_idx, lcd_mode) {
                            if dst_idx + 2 < atlas_data.len() {
                                atlas_data[dst_idx..dst_idx + 3].copy_from_slice(&rgb);
                            }
                        }
                    }
                }

                glyphs.insert(
                    ch,
                    GlyphInfo {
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
        let (texture, texture_rows) = Self::create_texture(gl, atlas_width, atlas_height, &atlas_data)?;

        info!(
            "LCD glyph atlas generated: {}x{}, {} glyphs (subpixel_positioning={})",
            atlas_width,
            atlas_height,
            glyphs.len(),
            subpixel_positioning
        );

        Ok(Self {
            texture,
            ascii: std::array::from_fn(|b| glyphs.get(&(b as u8 as char)).copied()),
            glyphs,
            fitted_icons: HashMap::new(),
            clusters: HashMap::new(),
            full: false,
            phased_glyphs: HashMap::new(),
            glyph_id_map: HashMap::new(),
            bold_glyphs: HashMap::new(),
            bold_phased_glyphs: HashMap::new(),
            italic_glyphs: HashMap::new(),
            italic_phased_glyphs: HashMap::new(),
            bold_italic_glyphs: HashMap::new(),
            bold_italic_phased_glyphs: HashMap::new(),
            atlas_width,
            atlas_height,
            cell_width,
            cell_height,
            ascent,
            solid_uv,
            font_main,
            styles: Default::default(),
            cjk_bold: Default::default(),
            font_symbols,
            font_cjk,
            parked_fonts: [None, None],
            font_fallbacks: Vec::new(),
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
            damage: Default::default(),
            texture_rows,
        })
    }

    /// Try to rasterize a character from the static font chain (main → symbols → CJK)
    fn rasterize_from_static_fonts(&self, ch: char) -> Option<FtGlyph> {
        if let Some(g) = self.font_main.rasterize(ch) {
            return Some(g);
        }
        if let Some(ref symbols) = self.font_symbols {
            if let Some(g) = symbols.rasterize(ch) {
                return Some(g);
            }
        }
        if let Some(ref cjk) = self.font_cjk {
            if let Some(g) = cjk.rasterize(ch) {
                return Some(place_cjk(g, ch, self.cell_width, self.font_size));
            }
        }
        None
    }

    /// Try to rasterize from already-loaded fontconfig fallback fonts
    fn rasterize_from_fallbacks(&mut self, ch: char) -> Option<FtGlyph> {
        let (index, glyph) = self
            .font_fallbacks
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, (_, font))| font.rasterize(ch).map(|glyph| (index, glyph)))?;
        // Recently used fonts stay at the back.
        self.font_fallbacks[index..].rotate_left(1);
        Some(glyph)
    }

    /// Load a new fallback font via fontconfig for a specific character
    fn load_fontconfig_fallback(&mut self, ch: char) -> Option<FtGlyph> {
        let matched = super::fontconfig::find_font_for_char(ch)?;
        let key = (matched.path.clone(), matched.index);
        if self.font_fallbacks.iter().any(|(existing, _)| *existing == key) { return None; }
        let font = FtFont::load(
            super::freetype::FaceSource::File(matched),
            self.font_size,
            self.lcd_mode,
            self.lcd_filter,
            self.lcd_weights,
            self.hinting_mode,
        )
        .ok()?;

        let glyph = font.rasterize(ch)?;
        info!(
            "Fontconfig fallback loaded: {} (for U+{:04X} '{}')",
            key.0.display(), ch as u32, ch
        );
        const MAX_FALLBACK_FONTS: usize = 32;
        if self.font_fallbacks.len() >= MAX_FALLBACK_FONTS {
            self.font_fallbacks.remove(0);
        }
        self.font_fallbacks.push((key, font));
        Some(glyph)
    }

    /// Ensure glyph for character
    /// Additional subpixel phases are cached on demand.
    /// Fallback chain: main -> symbols -> CJK -> cached fallbacks -> fontconfig -> tofu
    pub fn ensure_glyph(&mut self, ch: char) {
        // Tofu character for missing glyphs
        const TOFU: char = '\u{25A1}'; // □ WHITE SQUARE

        if self.full || ch <= ' ' {
            return;
        }

        // Normal glyph (Phase0 or without phase)
        if self.get_glyph(ch).is_none() {
            let ft_glyph = if super::braille::is_pattern(ch) {
                super::braille::rasterize(
                    ch as u8, self.cell_width as u32, self.cell_height as u32, self.ascent, self.lcd_mode,
                )
            } else if let Some(g) = self.rasterize_from_static_fonts(ch) {
                g
            } else if let Some(g) = self.rasterize_from_fallbacks(ch) {
                g
            } else if let Some(g) = self.load_fontconfig_fallback(ch) {
                g
            } else {
                // All fallbacks exhausted - use tofu
                if ch != TOFU {
                    self.ensure_glyph(TOFU);
                    if let Some(tofu_info) = self.glyphs.get(&TOFU).cloned() {
                        self.cache_glyph(ch, tofu_info);
                    }
                }
                return;
            };

            if let Some(info) = self.pack_glyph(&ft_glyph, &format!("U+{:04X}", ch as u32)) {
                self.cache_glyph(ch, info);
            }
        }

    }

    /// Single-cell variant of an oversized symbol next to occupied text.
    pub fn fitted_icon(&mut self, ch: char) -> Option<GlyphInfo> {
        if let Some(&info) = self.fitted_icons.get(&ch) {
            return Some(info);
        }
        self.ensure_glyph(ch);
        let original = *self.get_glyph(ch)?;
        // Leave normal mono icons and their filter padding alone.
        if original.width as f32 <= self.cell_width + 1.0
            || original.bearing_x + original.width as f32 <= self.cell_width + 2.0
        {
            return None;
        }
        if self.full { return None; }
        let face = if self.font_main.get_glyph_index(ch).is_some_and(|id| id != 0) {
            &mut self.font_main
        } else {
            self.font_symbols.as_mut()?
        };
        let scale = self.cell_width / (original.width as f32 - 1.0);
        let mut glyph = face.fit_icon(ch, scale)?;
        glyph.bearing_x = ((self.cell_width - glyph.width as f32) / 2.0).round() as i32;
        if glyph.width == 0 || glyph.height == 0 || glyph.width > original.width {
            return None;
        }
        let delta = (glyph.height as f32 - original.height as f32) / 2.0;
        glyph.bearing_y = (original.bearing_y + delta).round() as i32;
        glyph.advance = self.cell_width;
        let info = self.pack_glyph(&glyph, "narrow icon")?;
        self.fitted_icons.insert(ch, info);
        Some(info)
    }

    fn pack_glyph(&mut self, glyph: &FtGlyph, label: &str) -> Option<GlyphInfo> {
        let bw = glyph.width;
        let bh = glyph.height;

        if bw == 0 || bh == 0 || bw > self.atlas_width || bh > self.atlas_height {
            return Some(GlyphInfo { advance: glyph.advance, ..Default::default() });
        }

        let pad = 4u32;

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
        let required = ((y0 + bh) * self.atlas_width * 3) as usize;
        if required > self.atlas_data.len() {
            self.atlas_data.resize(required, 0);
        }

        for y in 0..bh {
            for x in 0..bw {
                let pixel_idx = (y * bw + x) as usize;
                let dst_idx = (((y0 + y) * self.atlas_width + (x0 + x)) * 3) as usize;
                if let Some(rgb) = glyph_pixel_rgb(&glyph.bitmap, pixel_idx, self.lcd_mode) {
                    if dst_idx + 2 < self.atlas_data.len() {
                        self.atlas_data[dst_idx..dst_idx + 3].copy_from_slice(&rgb);
                    }
                }
            }
        }

        self.cursor_x += bw + pad;
        self.row_height = self.row_height.max(bh);
        self.damage.add(x0..x0 + bw, y0..y0 + bh);

        Some(GlyphInfo {
            atlas: [x0, y0, bw, bh].map(|v| (v * 2) as u16),
            width: bw,
            height: bh,
            bearing_x: glyph.bearing_x as f32,
            bearing_y: glyph.bearing_y as f32,
            advance: glyph.advance,
        })
    }

    /// Upload to GPU
    pub fn upload_if_dirty(&mut self, gl: &glow::Context) {
        if self.damage.rows.is_empty() { return; }
        let mut damage = std::mem::take(&mut self.damage);
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            if damage.rows.end > self.texture_rows {
                self.texture_rows = super::texture_rows(damage.rows.end, self.atlas_height);
                gl.tex_image_2d(
                    glow::TEXTURE_2D, 0, glow::RGB8 as i32, self.atlas_width as i32,
                    self.texture_rows as i32, 0, glow::RGB, glow::UNSIGNED_BYTE, None,
                );
                // Redefining the texture discards every previous shelf.
                damage.rows.start = 0;
                damage.cols = 0..self.atlas_width;
            }
            damage.upload(gl, self.atlas_width, glow::RGB, &self.atlas_data);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }

        debug!("LCD atlas re-uploaded: {} glyphs", self.glyphs.len());
    }

    pub fn solid_uv(&self) -> (f32, f32) {
        self.solid_uv
    }

    pub fn get_glyph(&self, ch: char) -> Option<&GlyphInfo> {
        if ch.is_ascii() {
            self.ascii[ch as usize].as_ref()
        } else {
            self.glyphs.get(&ch)
        }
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
        let ft_glyph = if let Some(g) = self.font_main.rasterize_with_phase(ch, phase) {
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
            .and_then(|f| f.rasterize_with_phase(ch, phase))
        {
            place_cjk(g, ch, self.cell_width, self.font_size)
        } else {
            let mut found = None;
            for (_path, font) in &mut self.font_fallbacks {
                if let Some(g) = font.rasterize_with_phase(ch, phase) {
                    found = Some(g);
                    break;
                }
            }
            match found {
                Some(g) => g,
                None => return,
            }
        };

        if let Some(info) =
            self.pack_glyph(&ft_glyph, &format!("U+{:04X}@{}", ch as u32, phase as u8))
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
        if super::braille::is_pattern(ch) {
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
        let has_base = self.styled_maps(style).0.contains_key(&ch);
        if !has_base {
            let ft_glyph = self.rasterize_styled_from_chain(ch, style).or_else(|| {
                // A styled glyph may be the first use of a new fallback face.
                self.load_fontconfig_fallback(ch)?;
                self.rasterize_styled_from_chain(ch, style)
            });
            if let Some(g) = ft_glyph {
                if let Some(info) = self.pack_glyph(&g, &format!("U+{:04X}/{:?}", ch as u32, style))
                {
                    self.styled_maps_mut(style).0.insert(ch, info);
                }
            } else {
                // Fallback: ensure regular glyph and copy
                self.ensure_glyph(ch);
                if let Some(info) = self.get_glyph(ch).cloned() {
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
                        &format!("U+{:04X}/{:?}@{}", ch as u32, style, phase as u8),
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
            .get(&ch)
            .or_else(|| self.get_glyph_phased(ch, x_frac))
    }

    /// Get references to styled glyph maps (immutable)
    fn styled_maps(
        &self,
        style: FontStyle,
    ) -> (
        &HashMap<char, GlyphInfo>,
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
        &mut HashMap<char, GlyphInfo>,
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

    fn native_style(&mut self, ch: char, style: FontStyle, phase: SubpixelPhase) -> Option<FtGlyph> {
        let (slot, bold, italic) = match style {
            FontStyle::Regular => return None,
            FontStyle::Bold => (0, true, false),
            FontStyle::Italic => (1, false, true),
            FontStyle::BoldItalic => (2, true, true),
        };
        // Preserve the fallback chain for characters absent from the main face.
        self.font_main.get_glyph_index(ch).filter(|&id| id != 0)?;
        let face = &mut self.styles[slot];
        face.get_or_init(|| {
            self.font_main.styled_face(bold, italic, self.lcd_filter, self.lcd_weights)
        });
        let glyph = face.get_mut()?.as_mut()?.rasterize_with_phase(ch, phase)?;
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
        let regular = self.font_cjk.as_mut()?;
        let advance = regular.cjk_advance_px(ch)?;
        if advance <= 0.0 || advance > 2.0 * self.cell_width {
            return None;
        }
        self.cjk_bold.get_or_init(|| {
            regular.sibling_face(true, false, self.lcd_filter, self.lcd_weights)
        });
        let bold = self.cjk_bold.get_mut()?.as_mut()?;
        let mut glyph = if style == FontStyle::BoldItalic {
            bold.rasterize_italic_with_phase(ch, phase)?
        } else {
            bold.rasterize_with_phase(ch, phase)?
        };
        if glyph.advance != advance {
            return None;
        }
        // Open counters in dense CJK bold faces once at cache insertion.
        // Keep the outline metrics, solid strokes and empty padding intact.
        adjust_cjk_bold(&mut glyph.bitmap, glyph.width as usize, self.lcd_mode);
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
            ($font:expr) => {
                match style {
                    FontStyle::Regular => $font.rasterize_with_phase(ch, phase),
                    FontStyle::Bold => $font.rasterize_bold_with_phase(ch, phase),
                    FontStyle::Italic => $font.rasterize_italic_with_phase(ch, phase),
                    FontStyle::BoldItalic => $font.rasterize_bold_italic_with_phase(ch, phase),
                }
            };
        }

        if let Some(g) = self.native_style(ch, style, phase) {
            return Some(g);
        }
        if let Some(g) = try_font!(&mut self.font_main) {
            return Some(g);
        }
        if let Some(ref mut symbols) = self.font_symbols {
            if let Some(g) = try_font!(symbols) {
                return Some(g);
            }
        }
        if let Some(g) = self.native_cjk_bold(ch, style, phase) {
            return Some(place_cjk(g, ch, self.cell_width, self.font_size));
        }
        if let Some(ref mut cjk) = self.font_cjk {
            if let Some(g) = try_font!(cjk) {
                return Some(place_cjk(g, ch, self.cell_width, self.font_size));
            }
        }
        for (_path, font) in &mut self.font_fallbacks {
            if let Some(g) = try_font!(font) {
                return Some(g);
            }
        }
        None
    }

    pub fn cluster(&self, text: &str) -> Option<&[GlyphInfo]> {
        self.clusters.get(text)?.as_deref()
    }

    // Keep rare multi-scalar cells out of the ASCII and ligature paths.
    // Bound both successful layouts and misses. Glyph masks stay in the atlas.
    pub fn resolve_cluster(&mut self, text: &str, font: &super::fontconfig::FontData) -> Option<&[GlyphInfo]> {
        if !self.clusters.contains_key(text) {
            if self.clusters.len() >= 512 { self.clusters.clear(); }
            let glyphs = self.shape_cluster(text, font);
            self.clusters.insert(text.to_owned(), glyphs);
        }
        self.cluster(text)
    }

    fn shape_cluster(&mut self, text: &str, font: &super::fontconfig::FontData) -> Option<Vec<GlyphInfo>> {
        let mut chars = text.chars();
        let base = chars.next()?;
        let second = chars.next()?;
        if is_selector(second) && chars.next().is_none() {
            if let Some(id) = self.font_main.variant_id(base, second) {
                let key = GlyphKey { font_idx: 0, glyph_id: id.try_into().ok()? };
                return Some(vec![self.resolve_glyph_id(key)?]);
            }
            let cjk = self.font_cjk.as_mut()?;
            let id = cjk.variant_id(base, second)?;
            // Cache the unplaced bitmap by face and glyph, even across
            // cluster cache eviction. Apply the CJK origin only to the copy.
            let key = GlyphKey { font_idx: 1, glyph_id: id.try_into().ok()? };
            let mut info = self.resolve_glyph_id(key)?;
            info.bearing_x += cjk_offset(base, info.advance, self.cell_width, self.font_size) as f32;
            return Some(vec![info]);
        }
        if !text.chars().skip(1).all(unicode_normalization::char::is_combining_mark) {
            return None;
        }
        let face = rustybuzz::Face::from_slice(&font.bytes, font.index & 0xffff)?;
        let mut buffer = rustybuzz::UnicodeBuffer::new();
        buffer.push_str(text);
        let run = rustybuzz::shape(&face, &[], buffer);
        if run.is_empty() || run.glyph_infos().iter().any(|g| g.glyph_id == 0) {
            return None;
        }
        let scale = self.font_size as f32 / face.units_per_em() as f32;
        let mut x = 0.;
        let mut y = 0.;
        let mut result = Vec::with_capacity(run.len());
        for (g, pos) in run.glyph_infos().iter().zip(run.glyph_positions()) {
            let key = GlyphKey { font_idx: 0, glyph_id: g.glyph_id.try_into().ok()? };
            let mut glyph = self.resolve_glyph_id(key)?;
            glyph.bearing_x += x + pos.x_offset as f32 * scale;
            glyph.bearing_y += y + pos.y_offset as f32 * scale;
            result.push(glyph);
            x += pos.x_advance as f32 * scale;
            y += pos.y_advance as f32 * scale;
        }
        Some(result)
    }

    /// Resolve a shaped glyph with one lookup on the common cache hit.
    pub fn resolve_glyph_id(&mut self, key: GlyphKey) -> Option<GlyphInfo> {
        if let Some(info) = self.glyph_id_map.get(&key) {
            return Some(*info);
        }
        self.ensure_glyph_id(key);
        self.get_glyph_by_id(&key).copied()
    }

    /// Rasterizes from the selected face using glyph ID and caches in glyph_id_map
    pub fn ensure_glyph_id(&mut self, key: GlyphKey) {
        if self.full || self.glyph_id_map.contains_key(&key) {
            return;
        }

        let face = match key.font_idx {
            0 => Some(&self.font_main),
            1 => self.font_cjk.as_ref(),
            _ => None,
        };
        if let Some(ft_glyph) = face.and_then(|f| f.rasterize_glyph_id(key.glyph_id as u32)) {
            if let Some(info) = self.pack_glyph(&ft_glyph, &format!("GID:{}", key.glyph_id)) {
                self.glyph_id_map.insert(key, info);
            }
        }
    }

    /// Get cached glyph by glyph ID
    pub fn get_glyph_by_id(&self, key: &GlyphKey) -> Option<&GlyphInfo> {
        self.glyph_id_map.get(key)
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
        (self.texture, self.texture_rows) =
            Self::create_texture(gl, self.atlas_width, self.atlas_height, &self.atlas_data)?;
        self.damage = Default::default();
        Ok(())
    }

    fn create_texture(gl: &glow::Context, atlas_width: u32, atlas_height: u32,
                      atlas_data: &[u8]) -> Result<(glow::Texture, u32)> {
        // A failed shelf wrap can leave the cursor beyond the last populated row.
        let rows = (atlas_data.len() / (atlas_width as usize * 3)) as u32;
        let texture_rows = super::texture_rows(rows, atlas_height);

        // Create OpenGL texture (RGB8)
        let texture = unsafe {
            let tex = gl
                .create_texture()
                .map_err(|e| anyhow!("Failed to create texture: {}", e))?;

            gl.bind_texture(glow::TEXTURE_2D, Some(tex));

            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGB8 as i32,
                atlas_width as i32,
                texture_rows as i32,
                0,
                glow::RGB,
                glow::UNSIGNED_BYTE,
                None,
            );
            // Only packed shelves and the solid-color texel are sampled (NEAREST).
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D, 0, 0, 0, atlas_width as i32, rows as i32,
                glow::RGB, glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(&atlas_data[..(rows * atlas_width * 3) as usize]),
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

            gl.bind_texture(glow::TEXTURE_2D, None);
            tex
        };
        Ok((texture, texture_rows))
    }

    /// Mark texture as needing re-upload (call after GPU state loss, e.g., suspend/resume)
    pub fn invalidate(&mut self) {
        self.damage = super::AtlasDamage {
            cols: 0..self.atlas_width,
            rows: 0..(self.atlas_data.len() / (self.atlas_width as usize * 3)) as u32,
        };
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
        self.fitted_icons.clear();
        self.clusters.clear();
        self.phased_glyphs.clear();
        self.glyph_id_map.clear();
        self.bold_glyphs.clear();
        self.bold_phased_glyphs.clear();
        self.italic_glyphs.clear();
        self.italic_phased_glyphs.clear();
        self.bold_italic_glyphs.clear();
        self.bold_italic_phased_glyphs.clear();
        self.atlas_data = vec![0; self.atlas_width as usize * 2 * 3];

        // Replace white pixel
        let aw = self.atlas_width as usize;
        for y in 0..2 {
            for x in 0..2 {
                let idx = (y * aw + x) * 3;
                self.atlas_data[idx] = 255;
                self.atlas_data[idx + 1] = 255;
                self.atlas_data[idx + 2] = 255;
            }
        }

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
            .retain_mut(|(_, font)| font.set_size(new_size_u32).is_ok());

        (self.cell_width, self.cell_height, self.ascent) = Self::metrics(&self.font_main, new_size);
        self.styles = Default::default();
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

// The GPU atlas always uses RGB8, while FreeType grayscale glyphs contain R8.
fn glyph_pixel_rgb(bitmap: &[u8], pixel: usize, mode: LcdMode) -> Option<[u8; 3]> {
    if mode == LcdMode::Grayscale {
        bitmap.get(pixel).map(|&coverage| [coverage; 3])
    } else {
        let start = pixel * 3;
        bitmap
            .get(start..start + 3)
            .map(|rgb| [rgb[0], rgb[1], rgb[2]])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let mut pixels = [255, 128, 255];
            adjust_cjk_bold(&mut pixels, width, LcdMode::Grayscale);
            assert_eq!(pixels, [255, 45, 255]);
        }
    }

    #[test]
    fn cjk_bold_respects_row_edges_and_lcd_channels() {
        let src = [0, 255, 128, 255, 128, 0];
        for mode in [LcdMode::Grayscale, LcdMode::LcdHorizontal, LcdMode::LcdVertical] {
            let mut pixels = src;
            adjust_cjk_bold(&mut pixels, 2, mode);
            assert_eq!(pixels, src.map(cjk_bold_coverage));
        }
        adjust_cjk_bold(&mut [], 0, LcdMode::Grayscale);
    }

    #[test]
    fn cjk_placement_preserves_relative_bearings_and_advance() {
        let offset = |ch, left, advance, cell| {
            let glyph = FtGlyph {
                bitmap: vec![], width: 0, height: 0, bearing_x: left, bearing_y: 0, advance,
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
    fn grayscale_glyph_pixels_expand_without_color_or_truncation() {
        let coverage = [0, 64, 128, 255];
        let rgb: Vec<u8> = (0..coverage.len())
            .flat_map(|pixel| glyph_pixel_rgb(&coverage, pixel, LcdMode::Grayscale).unwrap())
            .collect();
        assert_eq!(rgb, [0, 0, 0, 64, 64, 64, 128, 128, 128, 255, 255, 255]);
        assert_eq!(glyph_pixel_rgb(&coverage, 4, LcdMode::Grayscale), None);
        for mode in [LcdMode::LcdHorizontal, LcdMode::LcdVertical] {
            assert_eq!(
                glyph_pixel_rgb(&[10, 20, 30, 40, 50, 60], 1, mode),
                Some([40, 50, 60])
            );
        }
    }
}
