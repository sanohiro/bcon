//! FreeType wrapper
//!
//! High-quality text rendering with LCD subpixel rendering

#![allow(dead_code)]

use anyhow::{anyhow, Result};
use freetype::face::LoadFlag;
use freetype::ffi::FT_Library;
use freetype::render_mode::RenderMode;
use freetype::{LcdFilter, Library};
use log::info;
use std::rc::Rc;
use std::sync::Arc;

// Directly declare functions not exported by freetype-sys
extern "C" {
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
        let phase = ((frac + 1.0 / 6.0) * 3.0) as u32 % 3;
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

/// FreeType font
#[allow(dead_code)]
pub struct FtFont {
    library: Arc<Library>,
    face: freetype::Face<Rc<[u8]>>,
    /// Current font size (pixels)
    size_px: u32,
    /// LCD rendering mode
    lcd_mode: LcdMode,
    /// Hinting mode
    hinting_mode: HintingMode,
}

#[allow(dead_code)]
impl FtFont {
    /// Load from font data
    pub fn from_bytes(
        data: super::fontconfig::FontData,
        size_px: u32,
        lcd_mode: LcdMode,
        lcd_filter: LcdFilterMode,
        lcd_weights: Option<[u8; 5]>,
        hinting_mode: HintingMode,
    ) -> Result<Self> {
        let library =
            Library::init().map_err(|e| anyhow!("FreeType initialization failed: {:?}", e))?;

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

        let face = library
            .new_memory_face2(data.bytes, data.index as isize)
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
            library: Arc::new(library),
            face,
            size_px,
            lcd_mode,
            hinting_mode,
        })
    }

    /// Change font size
    pub fn set_size(&mut self, size_px: u32) -> Result<()> {
        self.face
            .set_pixel_sizes(0, size_px)
            .map_err(|e| anyhow!("FreeType size setting failed: {:?}", e))?;
        self.size_px = size_px;
        Ok(())
    }

    /// Rasterize character
    pub fn rasterize(&self, ch: char) -> Option<FtGlyph> {
        // Check if glyph exists in font
        // get_char_index returns 0 if not found
        let glyph_index = self.face.get_char_index(ch as usize);
        if glyph_index.is_none() || glyph_index == Some(0) {
            return None;
        }

        // Load glyph (apply hinting mode)
        let load_flags = LoadFlag::DEFAULT | self.hinting_mode.to_load_flag();

        if self.face.load_char(ch as usize, load_flags).is_err() {
            return None;
        }

        let glyph = self.face.glyph();

        // Select rendering mode
        let render_mode = match self.lcd_mode {
            LcdMode::Grayscale => RenderMode::Normal,
            LcdMode::LcdHorizontal => RenderMode::Lcd,
            LcdMode::LcdVertical => RenderMode::LcdV,
        };

        if glyph.render_glyph(render_mode).is_err() {
            return None;
        }

        self.extract_glyph_data(glyph)
    }

    /// Rasterize with subpixel phase
    /// phase: 0, 1/3, 2/3 pixel horizontal offset
    pub fn rasterize_with_phase(&mut self, ch: char, phase: SubpixelPhase) -> Option<FtGlyph> {
        let glyph_index = self.face.get_char_index(ch as usize);
        if glyph_index.is_none() || glyph_index == Some(0) {
            return None;
        }

        // Apply subpixel offset
        let delta = freetype::ffi::FT_Vector {
            x: phase.fixed_offset(),
            y: 0,
        };
        unsafe {
            FT_Set_Transform(self.face.raw_mut() as *mut _, std::ptr::null(), &delta);
        }

        // Load glyph (apply hinting mode)
        let load_flags = LoadFlag::DEFAULT | self.hinting_mode.to_load_flag();
        if self.face.load_char(ch as usize, load_flags).is_err() {
            // Reset transform
            unsafe {
                FT_Set_Transform(
                    self.face.raw_mut() as *mut _,
                    std::ptr::null(),
                    std::ptr::null(),
                );
            }
            return None;
        }

        let glyph = self.face.glyph();

        let render_mode = match self.lcd_mode {
            LcdMode::Grayscale => RenderMode::Normal,
            LcdMode::LcdHorizontal => RenderMode::Lcd,
            LcdMode::LcdVertical => RenderMode::LcdV,
        };

        if glyph.render_glyph(render_mode).is_err() {
            unsafe {
                FT_Set_Transform(
                    self.face.raw_mut() as *mut _,
                    std::ptr::null(),
                    std::ptr::null(),
                );
            }
            return None;
        }

        let result = self.extract_glyph_data(glyph);
        unsafe {
            FT_Set_Transform(
                self.face.raw_mut() as *mut _,
                std::ptr::null(),
                std::ptr::null(),
            );
        }
        result
    }

    /// Rasterize directly from glyph ID
    pub fn rasterize_glyph_id(&self, glyph_id: u32) -> Option<FtGlyph> {
        let load_flags = LoadFlag::DEFAULT | LoadFlag::TARGET_LCD;

        if self.face.load_glyph(glyph_id, load_flags).is_err() {
            return None;
        }

        let glyph = self.face.glyph();

        let render_mode = match self.lcd_mode {
            LcdMode::Grayscale => RenderMode::Normal,
            LcdMode::LcdHorizontal => RenderMode::Lcd,
            LcdMode::LcdVertical => RenderMode::LcdV,
        };

        if glyph.render_glyph(render_mode).is_err() {
            return None;
        }

        self.extract_glyph_data(glyph)
    }

    /// Rasterize with synthetic bold (FT_GlyphSlot_Embolden)
    pub fn rasterize_bold(&self, ch: char) -> Option<FtGlyph> {
        self.rasterize_styled(ch, true, false)
    }

    /// Rasterize bold with subpixel phase
    pub fn rasterize_bold_with_phase(&mut self, ch: char, phase: SubpixelPhase) -> Option<FtGlyph> {
        self.rasterize_styled_with_phase(ch, phase, true, false)
    }

    /// Rasterize with synthetic italic (shear transform, tan(12°) ≈ 0.21)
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

    /// Internal: rasterize with optional bold/italic transforms
    /// Note: uses same &self as rasterize()/load_char() — FreeType's C API mutates face
    /// state through const-appearing pointers (same pattern as freetype-rs's load_char)
    pub fn rasterize_styled(&self, ch: char, bold: bool, italic: bool) -> Option<FtGlyph> {
        let glyph_index = self.face.get_char_index(ch as usize);
        if glyph_index.is_none() || glyph_index == Some(0) {
            return None;
        }

        // Get face pointer for FFI calls (const-to-mut cast matches freetype-rs pattern)
        let face_ptr =
            self.face.raw() as *const freetype::ffi::FT_FaceRec as *mut freetype::ffi::FT_FaceRec;

        // Apply italic shear matrix if needed (must be set before load_char)
        if italic {
            // tan(12°) ≈ 0.2126, use 0x3646 in 16.16 fixed-point
            let matrix = freetype::ffi::FT_Matrix {
                xx: 0x10000, // 1.0
                xy: 0x3646,  // tan(12°) ≈ 0.2126
                yx: 0,
                yy: 0x10000, // 1.0
            };
            unsafe {
                FT_Set_Transform(face_ptr, &matrix, std::ptr::null());
            }
        }

        let load_flags = LoadFlag::DEFAULT | self.hinting_mode.to_load_flag();
        if self.face.load_char(ch as usize, load_flags).is_err() {
            if italic {
                unsafe {
                    FT_Set_Transform(face_ptr, std::ptr::null(), std::ptr::null());
                }
            }
            return None;
        }

        // Apply embolden after loading but before rendering
        if bold {
            unsafe {
                let glyph_slot = (*face_ptr).glyph;
                FT_GlyphSlot_Embolden(glyph_slot);
            }
        }

        let glyph = self.face.glyph();
        let render_mode = match self.lcd_mode {
            LcdMode::Grayscale => RenderMode::Normal,
            LcdMode::LcdHorizontal => RenderMode::Lcd,
            LcdMode::LcdVertical => RenderMode::LcdV,
        };

        if glyph.render_glyph(render_mode).is_err() {
            if italic {
                unsafe {
                    FT_Set_Transform(face_ptr, std::ptr::null(), std::ptr::null());
                }
            }
            return None;
        }

        let result = self.extract_glyph_data(&glyph);

        // Reset transform
        if italic {
            unsafe {
                FT_Set_Transform(face_ptr, std::ptr::null(), std::ptr::null());
            }
        }

        result
    }

    /// Internal: rasterize with phase + optional bold/italic
    fn rasterize_styled_with_phase(
        &mut self,
        ch: char,
        phase: SubpixelPhase,
        bold: bool,
        italic: bool,
    ) -> Option<FtGlyph> {
        let glyph_index = self.face.get_char_index(ch as usize);
        if glyph_index.is_none() || glyph_index == Some(0) {
            return None;
        }

        // Build transform combining phase offset and optional italic shear
        let delta = freetype::ffi::FT_Vector {
            x: phase.fixed_offset(),
            y: 0,
        };

        if italic {
            let matrix = freetype::ffi::FT_Matrix {
                xx: 0x10000,
                xy: 0x3646, // tan(12°)
                yx: 0,
                yy: 0x10000,
            };
            unsafe {
                FT_Set_Transform(self.face.raw_mut() as *mut _, &matrix, &delta);
            }
        } else {
            unsafe {
                FT_Set_Transform(self.face.raw_mut() as *mut _, std::ptr::null(), &delta);
            }
        }

        let load_flags = LoadFlag::DEFAULT | self.hinting_mode.to_load_flag();
        if self.face.load_char(ch as usize, load_flags).is_err() {
            unsafe {
                FT_Set_Transform(
                    self.face.raw_mut() as *mut _,
                    std::ptr::null(),
                    std::ptr::null(),
                );
            }
            return None;
        }

        if bold {
            unsafe {
                FT_GlyphSlot_Embolden((*self.face.raw()).glyph);
            }
        }

        let glyph = self.face.glyph();
        let render_mode = match self.lcd_mode {
            LcdMode::Grayscale => RenderMode::Normal,
            LcdMode::LcdHorizontal => RenderMode::Lcd,
            LcdMode::LcdVertical => RenderMode::LcdV,
        };

        if glyph.render_glyph(render_mode).is_err() {
            unsafe {
                FT_Set_Transform(
                    self.face.raw_mut() as *mut _,
                    std::ptr::null(),
                    std::ptr::null(),
                );
            }
            return None;
        }

        let result = self.extract_glyph_data(&glyph);

        // Reset transform
        unsafe {
            FT_Set_Transform(
                self.face.raw_mut() as *mut _,
                std::ptr::null(),
                std::ptr::null(),
            );
        }

        result
    }

    /// Extract bitmap data from a rendered glyph slot
    fn extract_glyph_data(&self, glyph: &freetype::GlyphSlot) -> Option<FtGlyph> {
        let bitmap = glyph.bitmap();
        let metrics = glyph.metrics();

        let (width, height, data) = unpack_bitmap(&bitmap, self.lcd_mode)?;

        Some(FtGlyph {
            bitmap: data,
            width,
            height,
            bearing_x: (metrics.horiBearingX >> 6) as i32,
            bearing_y: (metrics.horiBearingY >> 6) as i32,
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
