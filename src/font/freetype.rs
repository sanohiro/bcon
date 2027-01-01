//! FreeType wrapper
//!
//! High-quality text rendering with LCD subpixel rendering

#![allow(dead_code)]

mod hairline;
mod instance;

use anyhow::{anyhow, Result};
use freetype::face::{LoadFlag, StyleFlag};
use freetype::ffi::FT_Library;
use freetype::render_mode::RenderMode;
use freetype::{LcdFilter, Library};
use log::info;
use super::fontconfig::{FontBytes, FontData};
use std::sync::Arc;

// Directly declare functions not exported by freetype-sys
extern "C" {
    fn FT_Get_Advance(
        face: freetype::ffi::FT_Face,
        glyph: freetype::ffi::FT_UInt,
        flags: freetype::ffi::FT_Int32,
        advance: *mut freetype::ffi::FT_Fixed,
    ) -> freetype::ffi::FT_Error;

    fn FT_Library_SetLcdFilterWeights(
        library: FT_Library,
        weights: *const u8,
    ) -> freetype::ffi::FT_Error;

    fn FT_Set_Transform(
        face: freetype::ffi::FT_Face,
        matrix: *const freetype::ffi::FT_Matrix,
        delta: *const freetype::ffi::FT_Vector,
    );

    fn FT_GlyphSlot_Embolden(slot: freetype::ffi::FT_GlyphSlot);
}

/// Subpixel phase (0, 1/3, 2/3 pixel offset)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubpixelPhase {
    /// 0/3 pixel (integer position)
    Phase0 = 0,
    /// 1/3 pixel
    Phase1 = 1,
    /// 2/3 pixel
    Phase2 = 2,
}

impl SubpixelPhase {
    /// Calculate phase from fractional part
    /// frac: range 0.0..1.0
    pub fn from_frac(frac: f32) -> Self {
        // 0.0-0.166.. -> Phase0, 0.166..-0.5 -> Phase1, 0.5-0.833.. -> Phase2, 0.833..-1.0 -> Phase0
        // Using 1/6 as boundary selects the nearest phase
        let phase = ((frac.rem_euclid(1.0) + 1.0 / 6.0) * 3.0) as u32 % 3;
        match phase {
            0 => Self::Phase0,
            1 => Self::Phase1,
            _ => Self::Phase2,
        }
    }

    /// Phase offset (in pixels)
    pub fn offset(self) -> f32 {
        match self {
            Self::Phase0 => 0.0,
            Self::Phase1 => 1.0 / 3.0,
            Self::Phase2 => 2.0 / 3.0,
        }
    }

    /// 26.6 fixed-point translation for FreeType
    fn fixed_offset(self) -> i64 {
        match self {
            Self::Phase0 => 0,
            Self::Phase1 => 21, // one third of a pixel
            Self::Phase2 => 43, // two thirds of a pixel
        }
    }
}

/// LCD rendering mode
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum LcdMode {
    /// Normal grayscale (R8)
    Grayscale,
    /// Horizontal RGB subpixel (LCD_V)
    LcdHorizontal,
    /// Vertical RGB subpixel
    LcdVertical,
}

impl Default for LcdMode {
    fn default() -> Self {
        Self::LcdHorizontal
    }
}

/// LCD filter setting
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum LcdFilterMode {
    None,
    Default,
    Light,
    Legacy,
    /// Custom weights (specified via lcd_weights)
    Custom,
}

impl Default for LcdFilterMode {
    fn default() -> Self {
        Self::Light
    }
}

impl LcdFilterMode {
    /// Convert from config string
    pub fn from_str(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "none" => Self::None,
            "default" => Self::Default,
            "light" => Self::Light,
            "legacy" => Self::Legacy,
            "custom" => Self::Custom,
            _ => Self::Light,
        }
    }

    fn to_freetype(self) -> Option<LcdFilter> {
        match self {
            Self::None => Some(LcdFilter::LcdFilterNone),
            Self::Default => Some(LcdFilter::LcdFilterDefault),
            Self::Light => Some(LcdFilter::LcdFilterLight),
            Self::Legacy => Some(LcdFilter::LcdFilterLegacy),
            Self::Custom => None, // Custom is configured via weights
        }
    }
}

/// Hinting mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(dead_code)]
pub enum HintingMode {
    /// Normal hinting (sharp, slightly thicker)
    #[default]
    Normal,
    /// Light hinting (natural curves, slightly thinner)
    Light,
    /// No hinting (macOS style, most natural)
    None,
}

impl HintingMode {
    pub fn from_str(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "light" => Self::Light,
            "none" | "off" => Self::None,
            _ => Self::Normal,
        }
    }

    fn to_load_flag(self) -> LoadFlag {
        match self {
            Self::Normal => LoadFlag::TARGET_LCD,
            Self::Light => LoadFlag::TARGET_LIGHT,
            Self::None => LoadFlag::NO_HINTING,
        }
    }
}

/// LCD subpixel order
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum LcdSubpixel {
    /// Horizontal RGB (common)
    Rgb,
    /// Horizontal BGR
    Bgr,
    /// Vertical RGB
    VRgb,
    /// Vertical BGR
    VBgr,
    /// Auto-detect (from DRM rotation)
    Auto,
}

impl Default for LcdSubpixel {
    fn default() -> Self {
        Self::Rgb
    }
}

impl LcdSubpixel {
    /// Convert from config string
    pub fn from_str(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "rgb" => Self::Rgb,
            "bgr" => Self::Bgr,
            "vrgb" => Self::VRgb,
            "vbgr" => Self::VBgr,
            "auto" => Self::Auto,
            _ => Self::Rgb,
        }
    }

    /// Convert to FreeType LcdMode
    pub fn to_lcd_mode(self) -> LcdMode {
        match self {
            Self::Rgb | Self::Bgr => LcdMode::LcdHorizontal,
            Self::VRgb | Self::VBgr => LcdMode::LcdVertical,
            Self::Auto => LcdMode::LcdHorizontal, // default
        }
    }

    /// Check if BGR type (needs R/B swap in shader)
    pub fn is_bgr(self) -> bool {
        matches!(self, Self::Bgr | Self::VBgr)
    }

    /// Auto-detect from rotation angle
    pub fn from_rotation(rotation: u32, base_bgr: bool) -> Self {
        // rotation: 0, 90, 180, 270
        match (rotation, base_bgr) {
            (0, false) => Self::Rgb,
            (0, true) => Self::Bgr,
            (180, false) => Self::Bgr,
            (180, true) => Self::Rgb,
            (90, false) => Self::VRgb,
            (90, true) => Self::VBgr,
            (270, false) => Self::VBgr,
            (270, true) => Self::VRgb,
            _ => Self::Rgb,
        }
    }
}

/// FreeType rasterization result
#[allow(dead_code)]
pub struct FtGlyph {
    /// Use the grayscale contrast curve for narrow glyphs and refined CJK outlines.
    pub(crate) curve_tone: bool,
    /// Bitmap data (grayscale: 1byte/pixel, LCD: 3bytes/pixel)
    pub bitmap: Vec<u8>,
    /// Bitmap width (pixels)
    pub width: u32,
    /// Bitmap height (pixels)
    pub height: u32,
    /// Horizontal offset from baseline
    pub bearing_x: i32,
    /// Vertical offset from baseline
    pub bearing_y: i32,
    /// Horizontal advance to next character (26.6 fixed point -> pixels)
    pub advance: f32,
}

/// Convert the actual FreeType bitmap format to the coverage layout expected by the atlas.
fn unpack_bitmap(bitmap: &freetype::Bitmap, target: LcdMode) -> Option<(u32, u32, Vec<u8>)> {
    use freetype::bitmap::PixelMode;
    let w = usize::try_from(bitmap.width()).ok()?;
    let h = usize::try_from(bitmap.rows()).ok()?;
    if w == 0 || h == 0 {
        return Some((0, 0, Vec::new()));
    }
    let mode = bitmap.pixel_mode().ok()?;
    let (width, height, row_bytes) = match mode {
        PixelMode::Mono => (w, h, w.div_ceil(8)),
        PixelMode::Gray2 => (w, h, w.div_ceil(4)),
        PixelMode::Gray4 => (w, h, w.div_ceil(2)),
        PixelMode::Gray => (w, h, w),
        PixelMode::Lcd if w % 3 == 0 => (w / 3, h, w),
        PixelMode::LcdV if h % 3 == 0 => (w, h / 3, w),
        _ => return None,
    };
    let pitch = usize::try_from(bitmap.pitch()).ok()?;
    if width > 4096 || height > 4096 || pitch < row_bytes || bitmap.raw().buffer.is_null() {
        return None;
    }
    // freetype-rs uses an i32 product to construct its buffer slice.
    bitmap.pitch().checked_mul(bitmap.rows())?;
    let buffer = bitmap.buffer();
    let channels = if target == LcdMode::Grayscale { 1 } else { 3 };
    let mut pixels = Vec::with_capacity(width * height * channels);
    for y in 0..height {
        let row = &buffer[y * pitch..y * pitch + row_bytes];
        if (mode == PixelMode::Lcd && channels == 3)
            || (mode == PixelMode::Gray && channels == 1 && bitmap.raw().num_grays == 256)
        {
            pixels.extend_from_slice(row);
            continue;
        }
        for x in 0..width {
            let coverage = match mode {
                PixelMode::Lcd => [row[3 * x], row[3 * x + 1], row[3 * x + 2]],
                PixelMode::LcdV => {
                    let i = 3 * y * pitch + x;
                    [buffer[i], buffer[i + pitch], buffer[i + 2 * pitch]]
                }
                PixelMode::Mono => [((row[x / 8] >> (7 - x % 8)) & 1) * 255; 3],
                PixelMode::Gray2 => [((row[x / 4] >> (6 - 2 * (x % 4))) & 3) * 85; 3],
                PixelMode::Gray4 => [((row[x / 2] >> (4 - 4 * (x % 2))) & 15) * 17; 3],
                PixelMode::Gray => {
                    let max = (i32::from(bitmap.raw().num_grays) - 1).clamp(1, 255) as u16;
                    [(u16::from(row[x]).min(max) * 255 / max) as u8; 3]
                }
                _ => return None,
            };
            if channels == 3 {
                pixels.extend_from_slice(&coverage);
            } else {
                pixels.push(
                    ((u16::from(coverage[0]) + u16::from(coverage[1]) + u16::from(coverage[2])) / 3)
                        as u8,
                );
            }
        }
    }
    Some((width as u32, height as u32, pixels))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NerdSymbol {
    #[default]
    Other,
    Icon,
    Progress,
}

pub(crate) fn is_icon_pua(ch: char) -> bool {
    matches!(ch as u32, 0xe000..=0xf8ff | 0xf0000..=0xffffd)
}

// Nerd Fonts also use abbreviated family names, e.g. JetBrainsMono NFM.
// Require a known glyph namespace as well: patched fonts can contain
// unrelated private-use glyphs inherited from the base font.
fn nerd_family(family: &str) -> bool {
    family.contains("Nerd Font")
        || matches!(family.split_whitespace().last(), Some("NF" | "NFM" | "NFP"))
}

fn nerd_mono_family(family: &str) -> bool {
    family.contains("Nerd Font Mono") || family.split_whitespace().last() == Some("NFM")
}

fn nerd_symbol(ch: char, name: &[u8]) -> NerdSymbol {
    // Other fonts reuse these codepoints (e.g. Fira Code). EE06..EE0B
    // are spinner frames, even in Nerd Fonts.
    const BARS: [&[u8]; 6] = [
        b"extra-progress_empty_left", b"extra-progress_empty_mid", b"extra-progress_empty_right",
        b"extra-progress_full_left", b"extra-progress_full_mid", b"extra-progress_full_right",
    ];
    if ('\u{ee00}'..='\u{ee05}').contains(&ch) {
        return if name == BARS[ch as usize - 0xee00] { NerdSymbol::Progress } else { NerdSymbol::Other };
    }
    let mut parts = name.splitn(2, |&b| b == b'-');
    if is_icon_pua(ch)
        && matches!(parts.next(), Some(b"fa" | b"fae" | b"oct" | b"md" | b"cod" | b"dev"
            | b"linux" | b"seti" | b"weather" | b"custom" | b"pom"))
        && parts.next().is_some_and(|tail| !tail.is_empty())
    {
        return NerdSymbol::Icon;
    }
    NerdSymbol::Other
}

/// FreeType font
#[allow(dead_code)]
pub struct FtFont {
    /// Other threads open their own face from the same bytes
    pub(super) source: FontData,
    library: Arc<Library>,
    face: freetype::Face<FontBytes>,
    nerd_family: bool,
    instance: Option<instance::Instance>,
    hairline: std::cell::OnceCell<u8>,
    /// Current font size (pixels)
    size_px: u32,
    /// LCD rendering mode
    lcd_mode: LcdMode,
    /// Hinting mode
    hinting_mode: HintingMode,
}

pub enum FaceSource {
    Memory(FontData),
    File(super::fontconfig::FontMatch),
}

#[allow(dead_code)]
impl FtFont {
    /// Load from font data
    pub fn load(
        source: FaceSource,
        size_px: u32,
        lcd_mode: LcdMode,
        lcd_filter: LcdFilterMode,
        lcd_weights: Option<[u8; 5]>,
        hinting_mode: HintingMode,
    ) -> Result<Self> {
        let library =
            Library::init().map_err(|e| anyhow!("FreeType initialization failed: {:?}", e))?;

        crate::latency::startup_mark("ft_library");
        // Enable filter for LCD mode
        if lcd_mode != LcdMode::Grayscale {
            if lcd_filter == LcdFilterMode::Custom {
                // Use custom weights
                if let Some(weights) = lcd_weights {
                    unsafe {
                        FT_Library_SetLcdFilterWeights(library.raw(), weights.as_ptr());
                    }
                    info!("FreeType LCD filter: Custom {:?}", weights);
                } else {
                    // Fallback to Light if no weights
                    let _ = library.set_lcd_filter(LcdFilter::LcdFilterLight);
                    info!("FreeType LCD filter: Light (no custom weights)");
                }
            } else if let Some(ft_filter) = lcd_filter.to_freetype() {
                let _ = library.set_lcd_filter(ft_filter);
                info!("FreeType LCD filter: {:?}", lcd_filter);
            }
        }

        // Keep shaping data shared in memory. Page in large packaged
        // collections on demand, preserving the selected TTC face.
        let source = match source {
            FaceSource::Memory(data) => data,
            FaceSource::File(face) => {
                let file = std::fs::File::open(&face.path)?;
                FontData { bytes: super::map_font(&file, &face.path)?.into(), index: face.index }
            }
        };
        let mut face = library.new_memory_face2(source.bytes.clone(), source.index as isize)
            .map_err(|e| anyhow!("FreeType font loading failed: {:?}", e))?;

        // Set pixel size
        face.set_pixel_sizes(0, size_px)
            .map_err(|e| anyhow!("FreeType size setting failed: {:?}", e))?;

        let family = face.family_name().unwrap_or_else(|| "unknown".to_string());

        info!(
            "FreeType font loaded: {} ({}px, {:?}, hinting={:?})",
            family, size_px, lcd_mode, hinting_mode
        );

        Ok(Self {
            source,
            instance: instance::Instance::read(&mut face, &library),
            hairline: Default::default(),
            library: Arc::new(library),
            nerd_family: nerd_family(&family),
            face,
            size_px,
            lcd_mode,
            hinting_mode,
        })
    }

    fn style_flags(&self) -> StyleFlag {
        self.instance.as_ref().map_or_else(|| self.face.style_flags(), |instance| instance.flags)
    }

    pub(crate) fn shaping_face<'a>(
        &self, data: &'a FontData,
    ) -> Option<rustybuzz::Face<'a>> {
        // Keep the base face for main fonts whose variation coordinates
        // cannot be represented by the shaper. Styled operators require
        // an exact match instead.
        self.exact_shaping_face(data).or_else(|| {
            rustybuzz::Face::from_slice(&data.bytes, data.index & 0xffff)
        })
    }

    pub(super) fn exact_shaping_face<'a>(
        &self, data: &'a FontData,
    ) -> Option<rustybuzz::Face<'a>> {
        let mut face = rustybuzz::Face::from_slice(&data.bytes, data.index & 0xffff)?;
        if data.index > 0xffff && !self.instance.as_ref()?.apply(&mut face) {
            return None;
        }
        Some(face)
    }

    /// Classify the face that actually supplied the regular glyph, once on
    /// atlas insertion. Leave unnamed glyphs and unknown private-use fonts alone.
    pub(super) fn nerd_symbol(&mut self, ch: char) -> NerdSymbol {
        if !self.nerd_family || !is_icon_pua(ch) || !self.face.has_glyph_names() {
            return NerdSymbol::Other;
        }
        let Some(id) = self.get_glyph_index(ch) else { return NerdSymbol::Other };
        let mut name = [0u8; 96];
        // SAFETY: the face is exclusively borrowed and the buffer is writable
        // for the specified length. No pointers escape the FreeType call.
        let error = unsafe {
            freetype::ffi::FT_Get_Glyph_Name(
                self.face.raw_mut(), id, name.as_mut_ptr().cast(), name.len() as _,
            )
        };
        if error != 0 { return NerdSymbol::Other; }
        let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
        nerd_symbol(ch, &name[..end])
    }

    /// Change font size
    pub fn set_size(&mut self, size_px: u32) -> Result<()> {
        self.face
            .set_pixel_sizes(0, size_px)
            .map_err(|e| anyhow!("FreeType size setting failed: {:?}", e))?;
        self.hairline.take();
        self.size_px = size_px;
        Ok(())
    }

    fn light_grayscale(&self) -> bool {
        self.lcd_mode == LcdMode::Grayscale && self.hinting_mode == HintingMode::Light
    }

    pub(super) fn small_grayscale(&self) -> bool {
        self.light_grayscale() && (14..=18).contains(&self.size_px)
    }

    pub(super) fn compact_grayscale(&self) -> bool {
        self.light_grayscale() && (12..=13).contains(&self.size_px)
    }

    // Measuring the face replaces its glyph slot. Call before loading
    // an outline or after copying out its bitmap.
    pub(super) fn hairline_limit(&self) -> u8 {
        *self.hairline.get_or_init(|| hairline::measure(&self.face).unwrap_or(0))
    }

    pub(super) fn heavy_grayscale(&self) -> bool {
        self.small_grayscale() && self.instance.as_ref().is_some_and(instance::Instance::heavy)
    }

    pub(super) fn support_hairlines(&self, data: &mut FtGlyph) {
        if let Some(&limit) = self.hairline.get() {
            hairline::support(data, limit);
        }
    }

    pub(super) fn has_glyph(&self, ch: char) -> bool {
        self.face.get_char_index(ch as usize).is_some_and(|index| index != 0)
    }

    /// Rasterize character
    pub fn rasterize(&self, ch: char) -> Option<FtGlyph> {
        self.rasterize_in_cell(ch, None, SubpixelPhase::Phase0)
    }

    pub(super) fn rasterize_in_cell(
        &self, ch: char, cell: Option<(f32, f32, f32)>, phase: SubpixelPhase,
    ) -> Option<FtGlyph> {
        let glyph_index = self.face.get_char_index(ch as usize);
        if glyph_index.is_none() || glyph_index == Some(0) {
            return None;
        }

        // A probe uses the same slot. Run it before loading the requested glyph.
        let sample = cell.is_some() && self.small_grayscale() && ('一'..='鿿').contains(&ch);
        if sample {
            self.hairline_limit();
        }

        // Load glyph (apply hinting mode)
        let load_flags = LoadFlag::DEFAULT | self.hinting_mode.to_load_flag();

        if self.face.load_char(ch as usize, load_flags).is_err() {
            return None;
        }

        let glyph = self.face.glyph();
        let mut han_fit = None;
        let compact_han = self.compact_grayscale() && ('一'..='鿿').contains(&ch);
        if let Some((width, ascent, height)) = cell.filter(|_| self.small_grayscale() || compact_han) {
            let full_em = glyph.metrics().horiAdvance == i64::from(self.size_px) * 64;
            let bold = self.style_flags().contains(StyleFlag::BOLD);
            if ('一'..='鿿').contains(&ch) && (!bold || (full_em && !compact_han)) {
                // Only widen full-em glyphs with at least two spare pixels per side.
                let room = full_em && 2. * width >= self.size_px as f32 + 4.;
                // SAFETY: the slot was just loaded and has no borrowed outline.
                han_fit = unsafe {
                    super::han::align(glyph, self.size_px, ascent as i32, height as i32,
                        room.then(|| phase.fixed_offset()), bold)
                };
            }
            // Keep the mask and gap adjustments for crowded horizontal strokes together.
            if !compact_han && !bold && han_fit.is_none()
                && matches!(ch, 'ぁ'..='ゖ' | 'ァ'..='ヺ' | '一'..='鿿')
            {
                let cjk = super::curves::Cjk { ch, ascent: ascent as i32, full_em };
                if let Some(mut data) = super::curves::rasterize(glyph, Some(cjk)) {
                    if sample { self.support_hairlines(&mut data); }
                    return Some(data);
                }
            }
        }

        // Select rendering mode
        let render_mode = match self.lcd_mode {
            LcdMode::Grayscale => RenderMode::Normal,
            LcdMode::LcdHorizontal => RenderMode::Lcd,
            LcdMode::LcdVertical => RenderMode::LcdV,
        };

        let mut data = self.render_loaded(glyph, render_mode)?;
        if let Some(fit) = han_fit {
            if let Some(y) = fit.compact_row {
                super::han::open_gaps(&mut data.bitmap, data.width as usize, data.bearing_y - 1 - y);
            }
            // Apply placement after the mask adjustment in outline coordinates.
            if fit.raise {
                data.bearing_y += 1;
            }
        }
        // Native bold needs this after its gap correction in the atlas.
        if sample && !self.style_flags().contains(StyleFlag::BOLD) {
            self.support_hairlines(&mut data);
        }
        Some(data)
    }

    /// Rasterize with subpixel phase
    /// phase: 0, 1/3, 2/3 pixel horizontal offset
    pub fn rasterize_with_phase(&mut self, ch: char, phase: SubpixelPhase) -> Option<FtGlyph> {
        self.rasterize_phased_in_cell(ch, phase, None)
    }

    pub(super) fn rasterize_phased_in_cell(
        &mut self, ch: char, phase: SubpixelPhase, cell: Option<(f32, f32, f32)>,
    ) -> Option<FtGlyph> {
        // Apply subpixel offset
        let delta = freetype::ffi::FT_Vector {
            x: phase.fixed_offset(),
            y: 0,
        };
        unsafe {
            FT_Set_Transform(self.face.raw_mut() as *mut _, std::ptr::null(), &delta);
        }

        let result = self.rasterize_in_cell(ch, cell, phase);
        unsafe {
            FT_Set_Transform(
                self.face.raw_mut() as *mut _,
                std::ptr::null(),
                std::ptr::null(),
            );
        }
        result
    }

    /// Re-render the outline instead of stretching the LCD mask after filtering.
    /// Skip hinting: edges fitted at the nominal size miss the pixels once scaled.
    pub(super) fn fit_icon(&mut self, ch: char, scale: f32) -> Option<FtGlyph> {
        let factor = (scale * 65536.0).round() as freetype::ffi::FT_Fixed;
        let mut matrix = freetype::Matrix { xx: factor, xy: 0, yx: 0, yy: factor };
        let mut delta = freetype::Vector { x: 0, y: 0 };
        self.face.set_transform(&mut matrix, &mut delta);
        let loaded = self.face.load_char(ch as usize, LoadFlag::NO_HINTING);
        // SAFETY: reset the live face to identity even on a missing glyph.
        unsafe { FT_Set_Transform(self.face.raw_mut() as *mut _, std::ptr::null(), std::ptr::null()); }
        loaded.ok()?;
        let mode = match self.lcd_mode {
            LcdMode::Grayscale => RenderMode::Normal,
            LcdMode::LcdHorizontal => RenderMode::Lcd,
            LcdMode::LcdVertical => RenderMode::LcdV,
        };
        self.render_loaded(self.face.glyph(), mode)
    }

    pub(super) fn is_nerd_mono(&self) -> bool {
        self.face.family_name().is_some_and(|name| nerd_mono_family(&name))
    }

    /// Width, height and em size in font units
    pub(super) fn outline_size(&self, ch: char) -> Option<(f32, f32, f32)> {
        self.face.load_char(ch as usize, LoadFlag::NO_SCALE).ok()?;
        let metrics = self.face.glyph().metrics();
        (metrics.height > 0).then_some((metrics.width as f32, metrics.height as f32, self.face.em_size() as f32))
    }

    pub(super) fn variant_id(&mut self, base: char, selector: char) -> Option<u32> {
        // SAFETY: the live face is exclusively borrowed for the cmap lookup.
        let id = unsafe {
            freetype::ffi::FT_Face_GetCharVariantIndex(self.face.raw_mut(), base as _, selector as _)
        };
        (id != 0).then_some(id)
    }

    /// Rasterize directly from glyph ID
    pub fn rasterize_glyph_id(&self, glyph_id: u32) -> Option<FtGlyph> {
        self.rasterize_glyph_id_in(glyph_id, None)
    }

    /// With a width, stretch the advance to it. The rounded cell can be up to
    /// half a pixel wider, which leaves a gap in strokes that span cells.
    /// Light hinting also moves symbols sideways by up to a quarter pixel,
    /// so take the horizontal position from the unhinted outline.
    pub(super) fn rasterize_glyph_id_in(&self, glyph_id: u32, width: Option<f32>) -> Option<FtGlyph> {
        let extent = || {
            let outline = self.face.glyph().outline()?;
            let xs = || outline.points().iter().map(|p| p.x);
            Some((xs().min()?, xs().max()?))
        };
        let target = width.and_then(|width| {
            self.face.load_glyph(glyph_id, LoadFlag::NO_HINTING).ok()?;
            let scale = width * 65536. / self.face.glyph().linear_hori_advance() as f32;
            let (left, right) = extent()?;
            scale.is_finite().then_some((left as f32 * scale, right as f32 * scale))
        });
        let load_flags = LoadFlag::DEFAULT | self.hinting_mode.to_load_flag();

        if self.face.load_glyph(glyph_id, load_flags).is_err() {
            return None;
        }

        let glyph = self.face.glyph();
        if let (Some(target), Some((left, right))) = (target, extent().filter(|(left, right)| left < right)) {
            let scale = (target.1 - target.0) / (right - left) as f32;
            let matrix = freetype::Matrix {
                xx: (scale * 65536.).round() as freetype::ffi::FT_Fixed, xy: 0, yx: 0, yy: 0x10000,
            };
            let offset = (target.0 - left as f32 * scale).round() as freetype::ffi::FT_Pos;
            // SAFETY: the slot was just loaded and has no borrowed outline.
            // Bitmap glyphs have an empty outline and do not get here.
            unsafe {
                freetype::ffi::FT_Outline_Transform(&glyph.raw().outline, &matrix);
                freetype::ffi::FT_Outline_Translate(&glyph.raw().outline, offset, 0);
            }
        }

        let render_mode = match self.lcd_mode {
            LcdMode::Grayscale => RenderMode::Normal,
            LcdMode::LcdHorizontal => RenderMode::Lcd,
            LcdMode::LcdVertical => RenderMode::LcdV,
        };

        self.render_loaded(glyph, render_mode)
    }

    /// Rasterize with synthetic bold (FT_GlyphSlot_Embolden)
    pub fn rasterize_bold(&mut self, ch: char) -> Option<FtGlyph> {
        self.rasterize_styled(ch, true, false)
    }

    /// Rasterize bold with subpixel phase
    pub fn rasterize_bold_with_phase(&mut self, ch: char, phase: SubpixelPhase) -> Option<FtGlyph> {
        self.rasterize_styled_with_phase(ch, phase, true, false)
    }

    /// Rasterize with synthetic italic
    pub fn rasterize_italic(&mut self, ch: char) -> Option<FtGlyph> {
        self.rasterize_styled(ch, false, true)
    }

    /// Rasterize italic with subpixel phase
    pub fn rasterize_italic_with_phase(
        &mut self,
        ch: char,
        phase: SubpixelPhase,
    ) -> Option<FtGlyph> {
        self.rasterize_styled_with_phase(ch, phase, false, true)
    }

    /// Rasterize with synthetic bold + italic
    pub fn rasterize_bold_italic(&mut self, ch: char) -> Option<FtGlyph> {
        self.rasterize_styled(ch, true, true)
    }

    /// Rasterize bold+italic with subpixel phase
    pub fn rasterize_bold_italic_with_phase(
        &mut self,
        ch: char,
        phase: SubpixelPhase,
    ) -> Option<FtGlyph> {
        self.rasterize_styled_with_phase(ch, phase, true, true)
    }

    pub fn rasterize_styled(&mut self, ch: char, bold: bool, italic: bool) -> Option<FtGlyph> {
        self.rasterize_styled_with_phase(ch, SubpixelPhase::Phase0, bold, italic)
    }

    fn rasterize_styled_with_phase(
        &mut self,
        ch: char,
        phase: SubpixelPhase,
        bold: bool,
        italic: bool,
    ) -> Option<FtGlyph> {
        self.face.get_char_index(ch as usize).filter(|&index| index != 0)?;
        let shear = if italic { 0.16 } else { 0.0 };
        let mut matrix = freetype::Matrix {
            xx: 0x10000,
            xy: (shear * 65536.0) as freetype::ffi::FT_Fixed,
            yx: 0,
            yy: 0x10000,
        };
        // Center the sheared outline within the cell. Ascender and delta are 26.6 values.
        let ascent = self.face.size_metrics()?.ascender;
        let mut delta = freetype::Vector {
            x: phase.fixed_offset() - (shear * ascent as f64 * 0.5).round() as freetype::ffi::FT_Pos,
            y: 0,
        };
        self.face.set_transform(&mut matrix, &mut delta);
        let flags = LoadFlag::DEFAULT | self.hinting_mode.to_load_flag();
        let loaded = self.face.load_char(ch as usize, flags);
        let face = self.face.raw_mut() as freetype::ffi::FT_Face;
        // FreeType applies the transform during load. Restore it even on failure.
        unsafe { FT_Set_Transform(face, std::ptr::null(), std::ptr::null()); }
        loaded.ok()?;
        if bold {
            unsafe { FT_GlyphSlot_Embolden((*face).glyph); }
        }
        let mode = match (italic, self.lcd_mode) {
            (true, _) | (_, LcdMode::Grayscale) => RenderMode::Normal,
            (_, LcdMode::LcdHorizontal) => RenderMode::Lcd,
            (_, LcdMode::LcdVertical) => RenderMode::LcdV,
        };
        self.render_loaded(self.face.glyph(), mode)
    }

    /// Use the same coverage for character, shaped and styled glyphs.
    fn render_loaded(&self, glyph: &freetype::GlyphSlot, mode: RenderMode) -> Option<FtGlyph> {
        let metrics = glyph.metrics();
        // The 26.6 advance remains stable across subpixel phases.
        // Up to 3/4 em includes monospaced letters and
        // digits while keeping full-em Han on their existing path.
        let narrow = (1..=i64::from(self.size_px) * 48).contains(&metrics.horiAdvance);
        // Keep 4× sampling and diagonal adjustments at 14–18 px. Native
        // masks can use the same dark-on-light contrast curve on their own.
        if narrow && self.small_grayscale() {
            if let Some(data) = super::curves::rasterize(glyph, None) {
                return Some(data);
            }
        }

        glyph.render_glyph(mode).ok()?;
        let (width, height, data) = unpack_bitmap(&glyph.bitmap(), self.lcd_mode)?;
        Some(FtGlyph {
            curve_tone: narrow && self.light_grayscale() && (12..=32).contains(&self.size_px),
            bitmap: data,
            width,
            height,
            // Bitmap offsets include LCD filter padding and transforms.
            bearing_x: glyph.bitmap_left(),
            bearing_y: glyph.bitmap_top(),
            advance: (metrics.horiAdvance >> 6) as f32,
        })
    }

    /// Get line metrics
    pub fn line_metrics(&self) -> (f32, f32, f32) {
        let size_metrics = self
            .face
            .size_metrics()
            .expect("FreeType size not set - call set_size() first");
        let ascender = (size_metrics.ascender >> 6) as f32;
        let descender = (size_metrics.descender >> 6) as f32;
        let height = (size_metrics.height >> 6) as f32;
        (ascender, descender, height)
    }

    /// Only accept a real sibling of the regular face. Fontconfig may
    /// substitute an unrelated font or suggest a synthetic style.
    pub(super) fn sibling_face(
        &self,
        bold: bool,
        italic: bool,
        filter: LcdFilterMode,
        weights: Option<[u8; 5]>,
    ) -> Option<Self> {
        self.load_sibling(bold, italic, filter, weights, false).map(|(font, _)| font)
    }

    fn load_sibling(
        &self,
        bold: bool,
        italic: bool,
        filter: LcdFilterMode,
        weights: Option<[u8; 5]>,
        shape: bool,
    ) -> Option<(Self, Option<FontData>)> {
        if !self.style_flags().is_empty() { return None; }
        let family = self.face.family_name()?;
        let matched = super::fontconfig::FontFinder::new().ok()?.find_style(&family, bold, italic)?;
        // Share one immutable copy between shaping and rasterization. Keep
        // large fallback collections file-backed.
        let data = if shape
            && matched.path.metadata().is_ok_and(|m| m.len() <= 4 * 1024 * 1024)
        {
            matched.load().ok()
        } else {
            None
        };
        let source = data.clone().map(FaceSource::Memory).unwrap_or(FaceSource::File(matched));
        let font = Self::load(
            source, self.size_px, self.lcd_mode,
            filter, weights, self.hinting_mode,
        ).ok()?;
        let flags = font.style_flags();
        if font.face.family_name()? != family
            || flags.contains(StyleFlag::BOLD) != bold
            || flags.contains(StyleFlag::ITALIC) != italic
        {
            return None;
        }
        Some((font, data))
    }

    // Light hinting preserves horizontal spacing. Ask for the scaled
    // advance without paging in the regular outline for a bold glyph.
    pub(super) fn cjk_advance_px(&mut self, ch: char) -> Option<f32> {
        if matches!(self.hinting_mode, HintingMode::Light)
            && self.face.is_scalable() && !self.face.has_fixed_sizes()
        {
            const FT_ADVANCE_FLAG_FAST_ONLY: i32 = 0x20000000;
            let id = self.get_glyph_index(ch).filter(|&id| id != 0)?;
            let mut advance = 0;
            // SAFETY: the face is live and exclusively borrowed for this call.
            let result = unsafe {
                FT_Get_Advance(
                    self.face.raw_mut(), id,
                    LoadFlag::TARGET_LIGHT.bits() | FT_ADVANCE_FLAG_FAST_ONLY,
                    &mut advance,
                )
            };
            // Only accept a full em (16.16, within one 26.6 unit).
            // Fractional advances can round differently after hinting.
            let em = i128::from(self.size_px) << 16;
            if result == 0 && i128::from(advance).abs_diff(em) <= 1024 {
                return Some(self.size_px as f32);
            }
        }
        self.advance_px(ch)
    }

    pub(super) fn advance_px(&self, ch: char) -> Option<f32> {
        let id = self.get_glyph_index(ch).filter(|&id| id != 0)?;
        self.face.load_glyph(id, self.hinting_mode.to_load_flag()).ok()?;
        Some((self.face.glyph().metrics().horiAdvance >> 6) as f32)
    }

    pub(super) fn styled_face(
        &self,
        bold: bool,
        italic: bool,
        filter: LcdFilterMode,
        weights: Option<[u8; 5]>,
    ) -> Option<(Self, Option<FontData>)> {
        let (font, data) = self.load_sibling(bold, italic, filter, weights, true)?;
        // Check grid compatibility without rendering or allocating bitmaps.
        let width = self.advance_px('M')?;
        for ch in ['M', 'i', '0'] {
            if font.advance_px(ch)? != width || self.advance_px(ch)? != width {
                return None;
            }
        }
        Some((font, data))
    }

    /// Get glyph ID for character
    pub fn get_glyph_index(&self, ch: char) -> Option<u32> {
        self.face.get_char_index(ch as usize)
    }

    /// Get current size
    pub fn size(&self) -> u32 {
        self.size_px
    }

    /// Get LCD mode
    pub fn lcd_mode(&self) -> LcdMode {
        self.lcd_mode
    }
}

#[cfg(test)]
mod bitmap_tests {
    use super::*;

    #[test]
    fn nerd_icons_require_a_known_family_and_namespace() {
        for family in ["Symbols Nerd Font Mono", "JetBrainsMono NF", "Hack NFM"] {
            assert!(nerd_family(family));
        }
        assert!(!nerd_family("Fira Code"));
        assert_eq!(nerd_symbol('\u{f07b}', b"fa-folder"), NerdSymbol::Icon);
        assert_eq!(nerd_symbol('\u{f0001}', b"md-vector_square"), NerdSymbol::Icon);
        for name in [b"uniEE00".as_slice(), b"pl-branch", b"extra-progress_spinner_1", b"fa-"] {
            assert_eq!(nerd_symbol('\u{ee00}', name), NerdSymbol::Other);
        }
        assert_eq!(nerd_symbol('a', b"fa-folder"), NerdSymbol::Other);
    }

    #[test]
    fn progress_bars_require_matching_codepoints_and_glyph_names() {
        let left = b"extra-progress_empty_left";
        assert_eq!(nerd_symbol('\u{ee00}', left), NerdSymbol::Progress);
        assert_eq!(nerd_symbol('\u{ee01}', left), NerdSymbol::Other);
        assert_eq!(nerd_symbol('\u{ee06}', b"extra-progress_spinner_1"), NerdSymbol::Other);
        assert_eq!(nerd_symbol('\u{ee00}', b"uniEE00"), NerdSymbol::Other);
    }

    #[test]
    #[ignore = "requires an installed monospace font"]
    fn lcd_positions_match_rendered_bitmap() {
        let face = crate::font::fontconfig::FontFinder::new().unwrap().find_monospace().unwrap();
        let font = FtFont::load(FaceSource::File(face), 16, LcdMode::LcdHorizontal,
            LcdFilterMode::Default, None, HintingMode::Light).unwrap();
        let mut changed = 0;
        for ch in '!'..='~' {
            let Some(glyph) = font.rasterize(ch) else { continue };
            let slot = font.face.glyph();
            assert_eq!((glyph.bearing_x, glyph.bearing_y), (slot.bitmap_left(), slot.bitmap_top()));
            if glyph.bearing_x != (slot.metrics().horiBearingX >> 6) as i32 { changed += 1; }
        }
        eprintln!("LCD bitmap and outline X differ for {changed} printable ASCII glyphs");
        assert!(crate::font::fontconfig::find_font_for_char('A').is_some());
        assert!(crate::font::fontconfig::find_font_for_char('\u{10ffff}').is_none());
    }

    #[test]
    #[ignore = "requires an installed monospace font"]
    fn overwriting_a_user_font_keeps_its_face_usable() {
        let mut face = crate::font::fontconfig::FontFinder::new().unwrap().find_monospace().unwrap();
        let copy = tempfile::NamedTempFile::new().unwrap();
        std::fs::copy(&face.path, copy.path()).unwrap();
        face.path = copy.path().into();
        let font = FtFont::load(FaceSource::File(face), 16, LcdMode::Grayscale,
            LcdFilterMode::Default, None, HintingMode::Light).unwrap();
        copy.as_file().set_len(0).unwrap();
        for ch in '!'..='~' { assert!(font.rasterize(ch).is_some(), "{ch}"); }
    }

    #[test]
    fn packed_mono_glyph_expands_to_lcd_pixels() {
        let mut data = [0b10101010u8, 0, 0b01010101, 0];
        let mut raw: freetype::ffi::FT_Bitmap = unsafe { std::mem::zeroed() };
        raw.rows = 2;
        raw.width = 8;
        raw.pitch = 2;
        raw.buffer = data.as_mut_ptr();
        raw.pixel_mode = freetype::ffi::FT_PIXEL_MODE_MONO as _;
        let bitmap = unsafe { freetype::Bitmap::from_raw(&raw) };
        let (width, height, pixels) = unpack_bitmap(&bitmap, LcdMode::LcdHorizontal).unwrap();
        assert_eq!((width, height), (8, 2));
        for (i, rgb) in pixels.chunks_exact(3).enumerate() {
            assert_eq!(rgb, &[if (i % 8 + i / 8) % 2 == 0 { 255 } else { 0 }; 3]);
        }
    }
}

#[test]
#[ignore = "requires DejaVu Sans Mono"]
fn small_gray_text_uses_the_same_tone_for_characters_and_glyph_ids() {
    let finder = super::fontconfig::FontFinder::new().unwrap();
    for (size, mode, hinting, expected) in [
        (11, LcdMode::Grayscale, HintingMode::Light, false),
        (12, LcdMode::Grayscale, HintingMode::Light, true),
        (13, LcdMode::Grayscale, HintingMode::Light, true),
        (14, LcdMode::Grayscale, HintingMode::Light, true),
        (16, LcdMode::Grayscale, HintingMode::Light, true),
        (18, LcdMode::Grayscale, HintingMode::Light, true),
        (19, LcdMode::Grayscale, HintingMode::Light, true),
        (32, LcdMode::Grayscale, HintingMode::Light, true),
        (33, LcdMode::Grayscale, HintingMode::Light, false),
        (16, LcdMode::Grayscale, HintingMode::Normal, false),
        (16, LcdMode::LcdHorizontal, HintingMode::Light, false),
    ] {
        let mut font = FtFont::load(
            FaceSource::File(finder.find_font("DejaVu Sans Mono").unwrap()),
            size, mode, LcdFilterMode::Default, None, hinting,
        ).unwrap();
        for ch in ['4', '8', 'r', 'L', '=', 'é', 'Ω', 'Ж', 'ї'] {
            let id = font.get_glyph_index(ch).unwrap();
            let shaped = font.rasterize_glyph_id(id).unwrap();
            let regular = font.rasterize(ch).unwrap();
            assert_eq!(shaped.curve_tone, expected);
            assert_eq!(regular.curve_tone, expected);
            assert_eq!(shaped.bitmap, regular.bitmap);
            if mode == LcdMode::Grayscale {
                font.face.load_glyph(id, hinting.to_load_flag()).unwrap();
                let slot = font.face.glyph();
                slot.render_glyph(RenderMode::Normal).unwrap();
                let native = slot.bitmap();
                assert_eq!((regular.width, regular.height),
                    (native.width() as u32, native.rows() as u32));
                assert_eq!((regular.bearing_x, regular.bearing_y),
                    (slot.bitmap_left(), slot.bitmap_top()));
                assert_eq!(regular.advance, (slot.metrics().horiAdvance >> 6) as f32);
                if !expected || !(14..=18).contains(&size) || matches!(ch, 'L' | '=') {
                    assert_eq!(regular.bitmap, native.buffer());
                } else if ch == '8' {
                    assert_ne!(regular.bitmap, native.buffer());
                }
            }
            for phase in [SubpixelPhase::Phase1, SubpixelPhase::Phase2] {
                assert_eq!(font.rasterize_with_phase(ch, phase).unwrap().curve_tone, expected);
            }
            assert_eq!(font.rasterize_bold(ch).unwrap().curve_tone, expected);
            assert_eq!(font.rasterize_italic(ch).unwrap().curve_tone, expected);
        }
    }
}

#[test]
#[ignore = "requires the regular, bold, oblique and bold oblique DejaVu Sans Mono faces"]
fn real_styles_match_regular_metrics() {
    let finder = super::fontconfig::FontFinder::new().unwrap();
    let regular = FtFont::load(
        FaceSource::File(finder.find_font("DejaVu Sans Mono").unwrap()),
        16, LcdMode::LcdHorizontal, LcdFilterMode::Default, None, HintingMode::Light,
    ).unwrap();
    for (bold, italic) in [(true, false), (false, true), (true, true)] {
        let (mut styled, _) = regular.styled_face(bold, italic, LcdFilterMode::Default, None).unwrap();
        for phase in [SubpixelPhase::Phase0, SubpixelPhase::Phase1, SubpixelPhase::Phase2] {
            let glyph = styled.rasterize_with_phase('a', phase).unwrap();
            let base = regular.rasterize('a').unwrap();
            assert_eq!(glyph.advance, base.advance);
            assert_ne!(glyph.bitmap, base.bitmap);
        }
    }
}

#[test]
#[ignore = "requires variable Cascadia Code, Noto Sans JP and Noto Serif JP"]
fn named_weights_match_between_shaping_and_rasterization() {
    let finder = super::fontconfig::FontFinder::new().unwrap();
    let load = |source| FtFont::load(source, 16, LcdMode::Grayscale,
        LcdFilterMode::Default, None, HintingMode::Light).unwrap();
    for (family, text) in [
        ("Noto Sans JP", "警察警報ヴぼひつら"),
        ("Noto Serif JP", "警察警報ヴぼひつら"),
        ("Cascadia Code", "Mi0=><+!"),
    ] {
        let regular = finder.find_font(family).unwrap().load().unwrap();
        let mut font = load(FaceSource::Memory(regular.clone()));
        let mut bold = font.sibling_face(true, false, LcdFilterMode::Default, None).unwrap();
        let matched = finder.find_style(family, true, false).unwrap().load().unwrap();
        assert!(bold.style_flags().contains(StyleFlag::BOLD));
        for (source, data, expected) in [(&font, &regular, 400.), (&bold, &matched, 700.)] {
            let shape = source.shaping_face(data).unwrap();
            let mut reference = rustybuzz::Face::from_slice(&data.bytes, 0).unwrap();
            reference.set_variation(rustybuzz::ttf_parser::Tag::from_bytes(b"wght"), expected).unwrap();
            assert_eq!(shape.variation_coordinates(), reference.variation_coordinates());
        }
        for size in [12, 16, 20] {
            font.set_size(size).unwrap();
            bold.set_size(size).unwrap();
            for ch in text.chars() {
                let base = font.rasterize(ch).unwrap();
                let styled = bold.rasterize(ch).unwrap();
                assert_eq!(base.advance, styled.advance, "{family} {ch} at {size}px");
                assert_ne!(base.bitmap, styled.bitmap, "{family} {ch} at {size}px");
            }
        }
        if family == "Cascadia Code" {
            let (styled, data) = font.styled_face(true, false, LcdFilterMode::Default, None).unwrap();
            let data = data.unwrap();
            let shape = styled.shaping_face(&data).unwrap();
            assert!(shape.has_non_default_variation_coordinates());
        }
    }
}

#[test]
#[ignore = "requires variable Roboto with weight and width axes"]
fn multi_axis_main_keeps_shaping() {
    let finder = super::fontconfig::FontFinder::new().unwrap();
    let data = finder.find_style("Roboto", true, false).unwrap().load().unwrap();
    assert!(data.index > 0xffff);
    let mut font = FtFont::load(FaceSource::Memory(data.clone()), 16, LcdMode::Grayscale,
        LcdFilterMode::Default, None, HintingMode::Light).unwrap();
    let face = font.shaping_face(&data).unwrap();
    assert_eq!(face.variation_axes().len(), 2);
    assert!(font.style_flags().contains(StyleFlag::BOLD));
    // Applying an avar mapping twice would move the weight towards black.
    let mut reference = rustybuzz::Face::from_slice(&data.bytes, 0).unwrap();
    reference.set_variation(rustybuzz::ttf_parser::Tag::from_bytes(b"wght"), 700.).unwrap();
    assert_eq!(face.variation_coordinates(), reference.variation_coordinates());
    let mut buffer = rustybuzz::UnicodeBuffer::new();
    buffer.push_str("ffi");
    assert!(rustybuzz::shape(&face, &[], buffer).len() < 3);

    font.instance = None;
    assert!(font.exact_shaping_face(&data).is_none());
    assert!(!font.shaping_face(&data).unwrap().has_non_default_variation_coordinates());
}

#[test]
#[ignore = "requires the multi-axis variable fonts Noto Sans Mono, Inconsolata and Recursive"]
fn multi_axis_styles_keep_the_grid() {
    let finder = super::fontconfig::FontFinder::new().unwrap();
    for family in ["Noto Sans Mono", "Inconsolata", "Recursive"] {
        let data = finder.find_font(family).unwrap().load().unwrap();
        let regular = FtFont::load(FaceSource::Memory(data.clone()), 16, LcdMode::Grayscale,
            LcdFilterMode::Default, None, HintingMode::Light).unwrap();
        let shape = regular.shaping_face(&data).unwrap();
        let width = shape.glyph_hor_advance(shape.glyph_index('M').unwrap()).unwrap();
        let advance = regular.advance_px('M').unwrap();
        for (bold, italic) in [(true, false), (false, true), (true, true)] {
            if italic && family != "Recursive" { continue; }
            let (styled, source) = regular.styled_face(
                bold, italic, LcdFilterMode::Default, None,
            ).unwrap_or_else(|| panic!("missing {family} style {bold} {italic}"));
            let source = source.unwrap();
            assert!(source.index > 0xffff);
            let shape = styled.exact_shaping_face(&source).unwrap();
            assert!(shape.has_non_default_variation_coordinates());
            for ch in "Mi0+=>".chars() {
                assert_eq!(shape.glyph_hor_advance(shape.glyph_index(ch).unwrap()), Some(width));
                assert_eq!(styled.rasterize(ch).unwrap().advance, advance);
            }
            assert_ne!(regular.rasterize('M').unwrap().bitmap, styled.rasterize('M').unwrap().bitmap);
        }
    }
}

#[test]
#[ignore = "requires Noto Sans CJK JP regular and bold"]
fn cjk_bold_preserves_wide_advances() {
    let finder = super::fontconfig::FontFinder::new().unwrap();
    let mut regular = FtFont::load(
        FaceSource::File(finder.find_font("Noto Sans CJK JP").unwrap()),
        16, LcdMode::LcdHorizontal, LcdFilterMode::Default, None, HintingMode::Light,
    ).unwrap();
    for size in [12, 13, 16, 19, 20] {
        regular.set_size(size).unwrap();
        let mut bold = regular.sibling_face(true, false, LcdFilterMode::Default, None).unwrap();
        for ch in ['｡', '｢', 'ｱ', 'A'] {
            assert_eq!(regular.cjk_advance_px(ch), regular.advance_px(ch));
        }
        for ch in "編集警告認識構築日本語あカ。、（）Ａ".chars() {
            assert_eq!(regular.cjk_advance_px(ch), regular.advance_px(ch));
            let advance = regular.advance_px(ch).unwrap();
            for phase in [SubpixelPhase::Phase0, SubpixelPhase::Phase1, SubpixelPhase::Phase2] {
                let glyph = bold.rasterize_with_phase(ch, phase).unwrap();
                assert_eq!(glyph.advance, advance);
                assert_ne!(glyph.bitmap, regular.rasterize_with_phase(ch, phase).unwrap().bitmap);
                assert_eq!(bold.rasterize_italic_with_phase(ch, phase).unwrap().advance, advance);
            }
        }
    }
}

#[test]
#[ignore = "requires Noto Sans CJK JP regular"]
fn dense_han_compact_sizes_preserve_the_lower_edge() {
    let face = super::fontconfig::FontFinder::new().unwrap().find_font("Noto Sans CJK JP").unwrap();
    for (size, cell, ch) in [(12, (7., 12., 16.), '書'), (13, (8., 13., 18.), '費')] {
        let mut font = FtFont::load(FaceSource::File(face.clone()), size, LcdMode::Grayscale,
            LcdFilterMode::Default, None, HintingMode::Light).unwrap();
        for phase in [SubpixelPhase::Phase0, SubpixelPhase::Phase1, SubpixelPhase::Phase2] {
            let raw = font.rasterize_with_phase(ch, phase).unwrap();
            let g = font.rasterize_phased_in_cell(ch, phase, Some(cell)).unwrap();
            assert_eq!(g.advance, raw.advance);
            assert_eq!(g.height, raw.height + 1);
            assert_eq!(g.bearing_y, raw.bearing_y + 1);
            let contrast = |glyph: &FtGlyph| {
                let w = glyph.width as usize;
                glyph.bitmap.iter().zip(glyph.bitmap.iter().skip(w))
                    .map(|(&a, &b)| u32::from(a.abs_diff(b))).sum::<u32>()
            };
            assert!(contrast(&g) > contrast(&raw), "{ch} at {phase:?}");
            // The left stack in 罰 has room for an extra opening
            // only at 13 px. The lower edge stays on the original row.
            for sample in ['罰', 'ひ', '7'] {
                let raw = font.rasterize_with_phase(sample, phase).unwrap();
                let fitted = font.rasterize_phased_in_cell(sample, phase, Some(cell)).unwrap();
                if sample == '罰' && size == 13 {
                    assert_eq!(fitted.advance, raw.advance);
                    assert_eq!(fitted.bearing_y, raw.bearing_y + 1);
                    assert_eq!(fitted.height, raw.height + 1);
                    assert!(contrast(&fitted) > contrast(&raw));
                } else {
                    assert_eq!(raw.bitmap, fitted.bitmap);
                    assert_eq!(raw.bearing_y, fitted.bearing_y);
                }
            }
        }
    }
}

#[test]
#[ignore = "requires Noto Sans CJK JP regular"]
fn dense_han_stems_are_separate_at_all_horizontal_phases() {
    let face = super::fontconfig::FontFinder::new().unwrap().find_font("Noto Sans CJK JP").unwrap();
    let mut font = FtFont::load(FaceSource::File(face), 16, LcdMode::Grayscale,
        LcdFilterMode::Default, None, HintingMode::Light).unwrap();
    let cell = Some((10., 15., 20.));
    for phase in [SubpixelPhase::Phase0, SubpixelPhase::Phase1, SubpixelPhase::Phase2] {
        let original = font.rasterize_with_phase('警', phase).unwrap();
        let g = font.rasterize_phased_in_cell('警', phase, cell).unwrap();
        assert!(!g.curve_tone);
        let narrow = font.rasterize_phased_in_cell('警', phase, Some((8., 15., 20.))).unwrap();
        assert_eq!((g.height, g.bearing_y), (narrow.height, narrow.bearing_y));
        assert_eq!(g.bearing_y, original.bearing_y + 1);
        assert_eq!(g.height, original.height + 1);
        let visible_bottom = |glyph: &FtGlyph| {
            let mut rows = glyph.bitmap.chunks_exact(glyph.width as usize);
            let last = rows.rposition(|row| row.iter().any(|&v| v >= 10)).unwrap();
            last as i32 - glyph.bearing_y
        };
        let report = font.rasterize_phased_in_cell('報', phase, cell).unwrap();
        assert_eq!(visible_bottom(&g), visible_bottom(&report), "警報 {phase:?}");
        assert!((narrow.width..=narrow.width + 1).contains(&g.width));
        assert_ne!(g.bitmap, narrow.bitmap);
        assert_eq!(g.advance, original.advance);
        assert!(g.bearing_y <= 15 && g.height as i32 - g.bearing_y <= 4);
        // Check the mask independently of the one-pixel placement change.
        let ink_at = |x: i32, y: i32| {
            let row = (original.bearing_y - 1 - y) as usize;
            g.bitmap[row * g.width as usize + (x - g.bearing_x) as usize]
        };
        // Four strokes above the bottom box, plus both sides of its opening.
        for y in -3..=7 {
            let ink = ink_at(8, y);
            assert!(if y % 2 != 0 { ink >= 145 } else { ink <= 30 }, "{phase:?} y={y} ink={ink}");
        }
        // The smaller opening in the upper left also survives the fit.
        assert!(ink_at(3, 9).min(ink_at(4, 9)) <= 30);
        if matches!(phase, SubpixelPhase::Phase0) {
            // The gap below the crossing on the right should be distinctly
            // lighter in coverage than either of the two diagonals.
            assert!(ink_at(11, 9) < ink_at(10, 9).min(ink_at(12, 9)) / 2);
        }
        assert_eq!(font.rasterize_with_phase('警', phase).unwrap().bitmap, original.bitmap);
        for ch in ['あ', '報', '察', '告', '日', 'A'] {
            let in_cell = font.rasterize_phased_in_cell(ch, phase, cell).unwrap();
            let base = font.rasterize_with_phase(ch, phase).unwrap();
            assert_eq!(in_cell.bearing_y, base.bearing_y);
            assert_eq!(in_cell.bearing_x, base.bearing_x);
            assert_eq!((in_cell.width, in_cell.height), (base.width, base.height));
            assert_eq!(in_cell.advance, base.advance);
            if matches!(ch, '日' | 'A') {
                assert_eq!(in_cell.bitmap, base.bitmap);
            }
        }
    }
}

#[test]
#[ignore = "requires Noto Sans CJK JP regular"]
fn dense_han_stems_keep_both_boxes_open_at_intermediate_sizes() {
    let finder = super::fontconfig::FontFinder::new().unwrap();
    for (size, width, ascent, height, bottom, gap_y) in [
        (14, 8., 13., 18., -3, 9), (15, 9., 14., 19., -3, 9), (17, 10., 16., 22., -2, 11),
    ] {
        let face = finder.find_font("Noto Sans CJK JP").unwrap();
        let mut font = FtFont::load(FaceSource::File(face), size, LcdMode::Grayscale,
            LcdFilterMode::Default, None, HintingMode::Light).unwrap();
        for phase in [SubpixelPhase::Phase0, SubpixelPhase::Phase1, SubpixelPhase::Phase2] {
            let original = font.rasterize_with_phase('警', phase).unwrap();
            let cell = Some((width, ascent, height));
            let g = font.rasterize_phased_in_cell('警', phase, cell).unwrap();
            assert_eq!(g.advance, original.advance);
            assert_eq!(g.bearing_y, original.bearing_y + 1);
            assert_eq!(g.bearing_y - g.height as i32, bottom);
            let ink = |x: i32, y: i32| {
                let row = (g.bearing_y - 1 - y) as usize;
                g.bitmap[row * g.width as usize + (x - g.bearing_x) as usize]
            };
            for i in 0..11 {
                let v = ink(size as i32 / 2, bottom + i);
                assert!(if i % 2 == 0 { v >= 130 } else { v <= 30 }, "{size} {phase:?} {i} {v}");
            }
            // Preserve a distinct opening between the sides of the small box in 敬.
            let gap = ink(3, gap_y).min(ink(4, gap_y));
            assert!(gap <= 55, "{size} {phase:?} {gap}");
        }
    }
}

#[test]
#[ignore = "requires Noto Sans CJK JP regular with cubic outlines"]
fn small_curves_separate_detached_dakuten_without_shifting_the_base() {
    let face = super::fontconfig::FontFinder::new().unwrap().find_font("Noto Sans CJK JP").unwrap();
    let mut font = FtFont::load(FaceSource::File(face), 16, LcdMode::Grayscale,
        LcdFilterMode::Default, None, HintingMode::Light).unwrap();
    for phase in [SubpixelPhase::Phase0, SubpixelPhase::Phase1, SubpixelPhase::Phase2] {
        for ch in ['が', 'ぎ', 'ご', 'ず', 'ガ', 'グ', 'デ', 'ヅ', 'ぱ', 'ぴ', 'ピ',
                   'か', 'ぐ', 'で', 'ぼ', 'ぷ', 'ぺ', 'ぽ', 'ダ', 'ブ', 'プ'] {
            // With no headroom we should get the same cubic mask without the lift.
            let tight = font.rasterize_phased_in_cell(ch, phase, Some((10., 10., 20.))).unwrap();
            let g = font.rasterize_phased_in_cell(ch, phase, Some((10., 15., 20.))).unwrap();
            // Proportional kana must keep their own mark placement even with headroom.
            let cjk = super::curves::Cjk { ch, ascent: 15, full_em: false };
            let proportional = super::curves::rasterize(font.face.glyph(), Some(cjk)).unwrap();
            assert_eq!(proportional.bitmap, tight.bitmap);
            assert_eq!(proportional.bearing_y, tight.bearing_y);
            assert_eq!((g.width, g.bearing_x, g.advance), (tight.width, tight.bearing_x, tight.advance));
            if matches!(ch, 'か' | 'ぐ' | 'で' | 'ぷ' | 'ぺ' | 'ぽ' | 'プ') {
                assert_eq!(g.bearing_y, tight.bearing_y);
                assert_eq!(g.bitmap, tight.bitmap, "{ch} {phase:?}");
                continue;
            }
            assert!(g.curve_tone && g.bearing_y <= 15);
            // デ and ブ already occupy the top row. The half-pixel lift
            // of the outer dot in ぼ also fits inside the original mask.
            let extra = i32::from(!matches!(ch, 'デ' | 'ブ' | 'ぼ'));
            assert_eq!(g.bearing_y, tight.bearing_y + extra, "{ch} {phase:?}");
            assert_eq!(g.height, tight.height + extra as u32);
            let w = g.width as usize;
            let aligned = &g.bitmap[extra as usize * w..];
            assert_ne!(aligned, tight.bitmap, "{ch} {phase:?}");
            for (y, (a, b)) in aligned.chunks_exact(w).zip(tight.bitmap.chunks_exact(w)).enumerate() {
                let end = if y < 5 { w / 2 } else { w };
                assert_eq!(a[..end], b[..end], "{ch} {phase:?} {y}");
            }
            if ch == 'ぼ' && matches!(phase, SubpixelPhase::Phase0) {
                // The exposed tip of the joined stroke stays put. The
                // detached dot now leaves a gap beside it.
                let i = 2 * w + w - 3;
                assert_eq!(g.bitmap[i], tight.bitmap[i]);
                assert!(g.bitmap[i] > 130 && g.bitmap[i + 1] < 24 && g.bitmap[i + 2] > 160);
            }
            if ch == 'ぱ' && matches!(phase, SubpixelPhase::Phase0) {
                // A clear opening in the ring, surrounded by a visible rim.
                let x = w - 2;
                assert!(g.bitmap[w + x] < 24 && g.bitmap[2 * w + x] < 24);
                for i in [x, w + x - 1, w + x + 1, 3 * w + x] {
                    assert!(g.bitmap[i] > 100);
                }
            }
            if ch == 'ご' && matches!(phase, SubpixelPhase::Phase0) {
                let row = &g.bitmap[w..2 * w];
                assert!(row[w - 4] >= 150 && row[w - 3] < 20 && row[w - 2] >= 100);
                assert!(g.bitmap[3 * w..4 * w].iter().all(|&v| v < 90));
            }
        }
    }
}

#[test]
#[ignore = "requires Noto Sans CJK JP regular with cubic outlines"]
fn small_curves_follow_the_hinted_outline_at_native_size() {
    let face = super::fontconfig::FontFinder::new().unwrap().find_font("Noto Sans CJK JP").unwrap();
    check_small_curves(FaceSource::File(face), "かの人永");
}

#[test]
#[ignore = "requires BCON_FONT pointing to a Japanese TrueType face"]
fn quadratic_curves_follow_the_hinted_outline_at_native_size() {
    let path = std::env::var_os("BCON_FONT").unwrap();
    let data = FontData { bytes: std::fs::read(path).unwrap().into(), index: 0 };
    // The loops in す and ぱ have implicit starting points in Droid Sans Fallback.
    check_small_curves(FaceSource::Memory(data), "すぱヴのつ永");
}

#[cfg(test)]
fn check_small_curves(source: FaceSource, sample: &str) {
    let font = FtFont::load(source, 16, LcdMode::Grayscale,
        LcdFilterMode::Default, None, HintingMode::Light).unwrap();
    for ch in sample.chars() {
        let native = font.rasterize(ch).unwrap();
        let refined = font.rasterize_in_cell(ch, Some((10., 15., 20.)), SubpixelPhase::Phase0).unwrap();
        assert!(refined.curve_tone && !native.curve_tone);
        let metrics = |g: &FtGlyph| (g.width, g.height, g.bearing_x, g.bearing_y, g.advance);
        assert_eq!(metrics(&native), metrics(&refined));

        // Enlarge a copy after hinting. Account for the subpixel margins
        // cropped from the high-resolution bitmap before averaging.
        font.face.load_char(ch as usize, LoadFlag::TARGET_LIGHT).unwrap();
        let glyph = font.face.glyph().get_glyph().unwrap();
        let scale = 16 << 16;
        glyph.transform(Some(freetype::Matrix { xx: scale, xy: 0, yx: 0, yy: scale }), None).unwrap();
        let high = glyph.to_bitmap(RenderMode::Normal, None).unwrap();
        let bitmap = high.bitmap();
        let dx = (high.left() - native.bearing_x * 16) as usize;
        let dy = (native.bearing_y * 16 - high.top()) as usize;
        let mut sums = vec![0u32; native.bitmap.len()];
        for (y, row) in bitmap.buffer().chunks_exact(bitmap.pitch() as usize).enumerate() {
            for (x, &v) in row[..bitmap.width() as usize].iter().enumerate() {
                sums[(dy + y) / 16 * native.width as usize + (dx + x) / 16] += u32::from(v);
            }
        }
        let error = |g: &FtGlyph| g.bitmap.iter().zip(&sums)
            .map(|(&a, &sum)| u32::from(a).abs_diff((sum + 128) / 256)).sum::<u32>();
        assert!(error(&refined) < error(&native), "{ch}");
    }
}
