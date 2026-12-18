//! Font loading and glyph atlas management
//!
//! Handles:
//! - TTF/OTF font loading (fontdue / freetype)
//! - Text shaping (rustybuzz)
//! - Glyph atlas texture generation
//! - Unicode width calculation
//! - Color emoji support (CBDT/CBLC)
//! - LCD subpixel rendering (freetype)

pub mod atlas;
pub(crate) mod braille;
pub mod emoji;
pub mod fontconfig;
pub mod freetype;
pub mod lcd_atlas;
pub mod shaper;

// Re-export for convenience (allow dead_code since these are library exports)
#[allow(unused_imports)]
pub use fontconfig::{
    find_cjk_font_fc, load_emoji_font_fc, load_system_font_fc, resolve_font, FontFinder,
};
#[allow(unused_imports)]
pub use freetype::{FtFont, FtGlyph, LcdMode};
#[allow(unused_imports)]
pub use lcd_atlas::LcdGlyphAtlas;

// Glyph UVs refer to a square logical atlas. Back only occupied shelves
// with texture storage, growing in powers of two to keep UV scaling exact.
fn texture_rows(used: u32, limit: u32) -> u32 {
    used.max(64).next_power_of_two().min(limit)
}

/// Bounding rectangle of new glyphs since the last upload. The CPU copy
/// retains its full row stride even when only a few columns are dirty.
#[derive(Default, Debug, PartialEq)]
struct AtlasDamage {
    cols: std::ops::Range<u32>,
    rows: std::ops::Range<u32>,
}

impl AtlasDamage {
    fn add(&mut self, cols: std::ops::Range<u32>, rows: std::ops::Range<u32>) {
        if self.rows.is_empty() {
            *self = Self { cols, rows };
        } else {
            self.cols.start = self.cols.start.min(cols.start);
            self.cols.end = self.cols.end.max(cols.end);
            self.rows.start = self.rows.start.min(rows.start);
            self.rows.end = self.rows.end.max(rows.end);
        }
    }

    fn upload(self, gl: &glow::Context, width: u32, format: u32, data: &[u8]) {
        use glow::HasContext;
        if self.rows.is_empty() { return; }
        let channels = match format {
            glow::RED => 1,
            glow::RGB => 3,
            glow::RGBA => 4,
            _ => unreachable!("invalid glyph texture format"),
        };
        let offset = ((self.rows.start * width + self.cols.start) * channels) as usize;
        // All atlas formats have a four-byte aligned full stride. GLES
        // row length is in pixels. Restore the default before image uploads.
        let strided = self.cols.len() != width as usize;
        unsafe {
            if strided { gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, width as i32); }
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D, 0, self.cols.start as i32, self.rows.start as i32,
                self.cols.len() as i32, self.rows.len() as i32, format, glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(&data[offset..]),
            );
            if strided { gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0); }
        }
    }
}
