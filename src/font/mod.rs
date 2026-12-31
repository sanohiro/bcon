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
mod curves;
pub mod emoji;
pub mod fontconfig;
pub mod freetype;
mod han;
mod helpers;
pub mod lcd_atlas;
mod progress;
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

/// Whether an open font file can stay mapped. Package managers replace fonts
/// atomically and users cannot modify the mapped inode. Any other font can be
/// overwritten in place, and reading past its new end would raise SIGBUS.
fn can_map(file: &std::fs::File, path: &std::path::Path) -> bool {
    use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
    const PACKAGED: &str = "/usr/share/fonts";
    path.starts_with(PACKAGED)
        && file.metadata().is_ok_and(|meta| meta.uid() == 0 && meta.mode() & 0o022 == 0)
        && std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
            .is_ok_and(|actual| actual.starts_with(PACKAGED))
}

/// Map a packaged font file, or read one that could change while in use.
fn map_font(mut file: &std::fs::File, path: &std::path::Path) -> std::io::Result<memmap2::Mmap> {
    use std::io::{Error, ErrorKind, Read};

    let meta = file.metadata()?;
    if !meta.is_file() { return Err(Error::new(ErrorKind::InvalidData, "expected a font file")); }
    if can_map(file, path) {
        // SAFETY: nobody can truncate or modify the mapped inode.
        return unsafe { memmap2::Mmap::map(file) };
    }

    let len = usize::try_from(meta.len())
        .map_err(|_| Error::new(ErrorKind::InvalidData, "font too large"))?;
    let mut data = memmap2::MmapMut::map_anon(len)?;
    file.read_exact(&mut data)?;
    data.make_read_only()
}

// Glyph UVs refer to a square logical atlas. Back only occupied shelves
// with texture storage, growing in powers of two to keep UV scaling exact.
fn texture_rows(used: u32, limit: u32) -> u32 {
    used.max(64).next_power_of_two().min(limit)
}

/// Bounding rectangle of new glyphs since the last upload. The CPU copy
/// retains its full row stride even when only a few columns are dirty.
#[derive(Default, Debug, PartialEq)]
struct AtlasRect {
    cols: std::ops::Range<u32>,
    rows: std::ops::Range<u32>,
}

impl AtlasRect {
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

    fn area(&self) -> usize {
        self.cols.len() * self.rows.len()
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

/// Glyphs are packed left to right. A wrap can leave two small patches
/// at opposite edges of the atlas. Bound the number of uploads to two.
#[derive(Default)]
struct AtlasDamage {
    first: AtlasRect,
    rest: AtlasRect,
}

impl AtlasDamage {
    fn full(width: u32, rows: u32) -> Self {
        Self { first: AtlasRect { cols: 0..width, rows: 0..rows }, rest: AtlasRect::default() }
    }

    fn end(&self) -> u32 {
        self.first.rows.end.max(self.rest.rows.end)
    }

    fn add(&mut self, cols: std::ops::Range<u32>, rows: std::ops::Range<u32>) {
        if !self.first.rows.is_empty() && rows.start > self.first.rows.start {
            self.rest.add(cols, rows);
        } else {
            self.first.add(cols, rows);
        }
    }

    fn regions(self) -> [AtlasRect; 2] {
        let Self { first, rest } = self;
        if rest.rows.is_empty() { return [first, rest]; }
        let mut bounds = AtlasRect::default();
        bounds.add(first.cols.clone(), first.rows.clone());
        bounds.add(rest.cols.clone(), rest.rows.clone());
        if (first.area() + rest.area()) * 2 <= bounds.area() {
            [first, rest]
        } else {
            [bounds, AtlasRect::default()]
        }
    }

    fn upload(self, gl: &glow::Context, width: u32, format: u32, data: &[u8]) {
        for rect in self.regions() {
            rect.upload(gl, width, format, data);
        }
    }
}

#[test]
fn atlas_wrap_splits_sparse_updates_but_keeps_dense_and_full_uploads_together() {
    let mut damage = AtlasDamage::default();
    damage.add(2028..2048, 4..24);
    damage.add(0..20, 28..48);
    damage.add(20..40, 28..44);
    assert_eq!(damage.end(), 48);
    let [tail, head] = damage.regions();
    assert_eq!(tail, AtlasRect { cols: 2028..2048, rows: 4..24 });
    assert_eq!(head, AtlasRect { cols: 0..40, rows: 28..48 });

    let mut dense = AtlasDamage::default();
    dense.add(12..2048, 4..25);
    dense.add(0..2040, 24..45);
    dense.add(0..30, 44..65);
    assert_eq!(dense.regions(), [AtlasRect { cols: 0..2048, rows: 4..65 }, AtlasRect::default()]);
    let mut full = AtlasDamage::full(2048, 65);
    full.add(10..30, 64..84);
    assert_eq!(full.regions(), [AtlasRect { cols: 0..2048, rows: 0..84 }, AtlasRect::default()]);
}
