//! Emoji processing
//!
//! Determines if a character is an emoji and extracts glyphs from the following tables:
//! - CBDT/CBLC: Bitmap format (Noto Color Emoji, etc.)
//! - COLR/CPAL: Vector format (layer compositing)

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use log::{info, trace, warn};

/// Determines if a character is an emoji
/// Emoji_Presentation=Yes: characters that default to emoji (color) presentation.
/// These get width=2 in the terminal grid without needing VS16 (U+FE0F).
/// This is the single source of truth — grid.rs imports this.
pub fn is_emoji_presentation(cp: u32) -> bool {
    matches!(cp,
        // === BMP: Emoji_Presentation=Yes ===
        0x231A..=0x231B |        // ⌚⌛ Watch, Hourglass done
        0x23E9..=0x23EC |        // ⏩⏪⏫⏬ Fast-forward/rewind buttons
        0x23F0 |                 // ⏰ Alarm clock
        0x23F3 |                 // ⏳ Hourglass not done
        0x25FD..=0x25FE |        // ◽◾ Medium-small squares
        0x2614..=0x2615 |        // ☔☕ Umbrella with rain, Hot beverage
        0x2648..=0x2653 |        // ♈..♓ Zodiac signs
        0x267F |                 // ♿ Wheelchair symbol
        0x2693 |                 // ⚓ Anchor
        0x26A1 |                 // ⚡ High voltage
        0x26AA..=0x26AB |        // ⚪⚫ White/Black circles
        0x26BD..=0x26BE |        // ⚽⚾ Soccer/Baseball
        0x26C4..=0x26C5 |        // ⛄⛅ Snowman, Sun behind cloud
        0x26CE |                 // ⛎ Ophiuchus
        0x26D4 |                 // ⛔ No entry
        0x26EA |                 // ⛪ Church
        0x26F2..=0x26F3 |        // ⛲⛳ Fountain, Flag in hole
        0x26F5 |                 // ⛵ Sailboat
        0x26FA |                 // ⛺ Tent
        0x26FD |                 // ⛽ Fuel pump
        0x2705 |                 // ✅ Check mark button
        0x270A..=0x270B |        // ✊✋ Raised fist/hand
        0x2728 |                 // ✨ Sparkles
        0x274C |                 // ❌ Cross mark
        0x274E |                 // ❎ Cross mark button
        0x2753..=0x2755 |        // ❓❔❕ Question/exclamation marks
        0x2757 |                 // ❗ Red exclamation
        0x2795..=0x2797 |        // ➕➖➗ Plus, Minus, Divide
        0x27B0 |                 // ➰ Curly loop
        0x27BF |                 // ➿ Double curly loop
        0x2B1B..=0x2B1C |        // ⬛⬜ Black/White large squares
        0x2B50 |                 // ⭐ Star
        0x2B55 |                 // ⭕ Hollow red circle
        // === SMP: Emoji_Presentation=Yes ===
        0x1F004 |                // 🀄 Mahjong Red Dragon
        0x1F0CF |                // 🃏 Playing Card Black Joker
        0x1F18E |                // 🆎 AB button
        0x1F191..=0x1F19A |      // 🆑..🆚 Squared Latin symbols
        0x1F1E0..=0x1F1FF |      // 🇦..🇿 Regional Indicator Symbols (flags)
        0x1F200..=0x1F202 |      // 🈀🈁🈂 Squared Katakana
        0x1F210..=0x1F23B |      // 🈐..🈻 Squared CJK Ideographs
        0x1F240..=0x1F248 |      // 🉀..🉈 Tortoise shell bracket CJK
        0x1F250..=0x1F251 |      // 🉐🉑 Circled Ideographs
        0x1F260..=0x1F265 |      // 🉠..🉥 Rounded symbols
        0x1F600..=0x1F64F        // Emoticons (😀😁...)
    ) || (is_pictograph_block(cp)
        // These blocks mix emoji with text-default symbols (🖥 U+1F5A5,
        // 🌡 U+1F321, chess symbols). UAX #11 gives Emoji_Presentation
        // characters width 2 and the rest width 1.
        && char::from_u32(cp).and_then(unicode_width::UnicodeWidthChar::width) == Some(2))
}

/// Blocks of pictographs, emoji and text-default symbols alike
fn is_pictograph_block(cp: u32) -> bool {
    matches!(cp,
        0x1F300..=0x1F5FF |      // Miscellaneous Symbols and Pictographs
        0x1F680..=0x1F6FF |      // Transport and Map Symbols
        0x1F7E0..=0x1F7FF |      // Geometric Shapes Extended (🟠🟡🟢🟣🟤)
        0x1F900..=0x1F9FF |      // Supplemental Symbols and Pictographs
        0x1FA00..=0x1FAFF        // Symbols and Pictographs Extended
    )
}

/// Checks if a character could be an emoji (for rendering decisions).
/// Superset of is_emoji_presentation — also includes text-default emoji
/// that may appear as emoji via VS16 (U+FE0F) or in emoji sequences.
pub fn is_emoji(c: char) -> bool {
    let cp = c as u32;
    if is_emoji_presentation(cp) || is_pictograph_block(cp) {
        return true;
    }
    matches!(cp,
        // Text-default emoji (Emoji_Presentation=No, rendered as emoji with VS16)
        0x203C | 0x2049 | 0x2122 | 0x2139 |
        0x2194..=0x2199 |
        0x21A9..=0x21AA |
        0x2328 | 0x23CF |
        0x23F8..=0x23FA |
        0x24C2 |
        0x25AA..=0x25AB |
        0x25B6 | 0x25C0 |
        0x25FB..=0x25FC |        // 25FD-FE are in is_emoji_presentation
        0x2600..=0x26FF |        // Miscellaneous Symbols (broad: ☀♥☠ etc.)
        0x2700..=0x27BF |        // Dingbats (broad: ❤✂✏ etc.)
        0x2934..=0x2935 |
        0x2B05..=0x2B07 |
        0x3030 | 0x303D | 0x3297 | 0x3299
    )
}

/// Checks if character is ZWJ (Zero Width Joiner)
#[allow(dead_code)]
pub fn is_zwj(c: char) -> bool {
    c == '\u{200D}'
}

/// Checks if character is Variation Selector-16 (emoji style selector)
#[allow(dead_code)]
pub fn is_emoji_variation_selector(c: char) -> bool {
    c == '\u{FE0F}'
}

/// Checks if character is a Regional Indicator Symbol (for flags)
#[allow(dead_code)]
pub fn is_regional_indicator(c: char) -> bool {
    let cp = c as u32;
    (0x1F1E6..=0x1F1FF).contains(&cp)
}

/// Color emoji bitmap
#[derive(Debug)]
pub struct EmojiGlyph {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>, // RGBA
}

/// COLR layer information
#[derive(Debug, Clone)]
struct ColrLayer {
    glyph_id: u16,
    palette_index: u16,
}

/// Loader for color emoji from CBDT/CBLC and COLR/CPAL tables
pub struct EmojiLoader {
    /// Glyph ID -> bitmap map (CBDT)
    glyphs: HashMap<u16, std::ops::Range<usize>>,
    data: Vec<u8>,
    /// cmap table (codepoint -> glyph ID)
    cmap: HashMap<u32, u16>,
    /// Font size (for strike index selection)
    target_size: u32,
    face_index: u32,
    /// COLR layer map (base_glyph_id -> layer list)
    colr_layers: HashMap<u16, Vec<ColrLayer>>,
    /// CPAL color palette (RGBA)
    cpal_colors: Vec<(u8, u8, u8, u8)>,
    /// fontdue Font (for COLR rasterization)
    fontdue_font: Option<fontdue::Font>,
}

impl EmojiLoader {
    /// Load emoji from font file
    pub fn load<P: AsRef<Path>>(path: P, face_index: u32, target_size: u32) -> Option<Self> {
        info!("EmojiLoader: loading from {:?}", path.as_ref());
        let mut file = match File::open(path.as_ref()) {
            Ok(f) => f,
            Err(e) => {
                warn!("EmojiLoader: cannot open file: {}", e);
                return None;
            }
        };
        let mut data = Vec::new();
        if let Err(e) = file.read_to_end(&mut data) {
            warn!("EmojiLoader: failed to read file: {}", e);
            return None;
        }
        info!("EmojiLoader: {} bytes read", data.len());

        // Parse OpenType header
        if data.len() < 12 {
            warn!("EmojiLoader: data too short");
            return None;
        }

        let sfnt_version = read_u32(&data, 0);
        info!("EmojiLoader: sfnt_version = 0x{:08X}", sfnt_version);

        // TrueType or OpenType
        if sfnt_version != 0x00010000 && sfnt_version != 0x4F54544F {
            // TTC (font collection) case
            if sfnt_version == 0x74746366 {
                info!("EmojiLoader: TTC font collection detected");
                let face_index = face_index & 0xffff;
                let num_fonts = read_u32(&data, 8);
                if face_index >= num_fonts || data.len() < 16 + 4 * face_index as usize {
                    warn!("EmojiLoader: TTC has no fonts");
                    return None;
                }
                let font_offset = read_u32(&data, 12 + 4 * face_index as usize) as usize;
                info!("EmojiLoader: TTC first font offset = {}", font_offset);
                return Self::parse_font_at_offset(
                    data,
                    font_offset,
                    face_index,
                    target_size,
                );
            }
            warn!("EmojiLoader: unknown font format: 0x{:08X}", sfnt_version);
            return None;
        }

        Self::parse_font_at_offset(data, 0, 0, target_size)
    }

    fn parse_font_at_offset(bytes: Vec<u8>, font_offset: usize, face_index: u32, target_size: u32) -> Option<Self> {
        let data = bytes.as_slice();
        let mut loader = Self {
            glyphs: HashMap::new(),
            data: Vec::new(),
            face_index,
            cmap: HashMap::new(),
            target_size,
            colr_layers: HashMap::new(),
            cpal_colors: Vec::new(),
            fontdue_font: None,
        };

        if font_offset + 12 > data.len() {
            warn!("EmojiLoader: font offset out of bounds");
            return None;
        }

        let num_tables = read_u16(data, font_offset + 4) as usize;
        info!("EmojiLoader: {} tables found", num_tables);

        let mut cmap_offset = 0usize;
        let mut cblc_offset = 0usize;
        let mut cbdt_offset = 0usize;
        let mut colr_offset = 0usize;
        let mut cpal_offset = 0usize;
        let mut sbix_offset = 0usize;
        let mut svg_offset = 0usize;

        // Parse table directory
        for i in 0..num_tables {
            let entry_offset = font_offset + 12 + i * 16;
            if entry_offset + 16 > data.len() {
                break;
            }

            let tag = &data[entry_offset..entry_offset + 4];
            let offset = read_u32(data, entry_offset + 8) as usize;

            let tag_str = std::str::from_utf8(tag).unwrap_or("????");
            trace!("EmojiLoader: table '{}' at offset {}", tag_str, offset);

            match tag {
                b"cmap" => cmap_offset = offset,
                b"CBLC" => cblc_offset = offset,
                b"CBDT" => cbdt_offset = offset,
                b"COLR" => colr_offset = offset,
                b"CPAL" => cpal_offset = offset,
                b"sbix" => sbix_offset = offset,
                b"SVG " => svg_offset = offset,
                _ => {}
            }
        }

        info!(
            "EmojiLoader: cmap={}, CBLC={}, CBDT={}, COLR={}, CPAL={}, sbix={}, SVG={}",
            cmap_offset,
            cblc_offset,
            cbdt_offset,
            colr_offset,
            cpal_offset,
            sbix_offset,
            svg_offset
        );

        // Parse cmap
        if cmap_offset > 0 {
            loader.parse_cmap(data, cmap_offset);
            info!("EmojiLoader: cmap parsed, {} entries", loader.cmap.len());
        } else {
            warn!("EmojiLoader: cmap table not found");
        }

        // Parse CBLC/CBDT (bitmap format)
        if cblc_offset > 0 && cbdt_offset > 0 {
            loader.parse_cblc_cbdt(data, cblc_offset, cbdt_offset);
            info!("EmojiLoader: CBDT parsed, {} glyphs", loader.glyphs.len());
        }

        // Parse COLR/CPAL (vector format)
        if colr_offset > 0 && cpal_offset > 0 {
            loader.parse_cpal(data, cpal_offset);
            loader.parse_colr(data, colr_offset);
            loader.fontdue_font = fontdue::Font::from_bytes(data, fontdue::FontSettings { collection_index: face_index, ..Default::default() }).ok();
            info!(
                "EmojiLoader: COLR/CPAL parsed, {} color glyphs, {} palette entries",
                loader.colr_layers.len(),
                loader.cpal_colors.len()
            );
        }

        // sbix/SVG not supported
        if sbix_offset > 0 && loader.glyphs.is_empty() && loader.colr_layers.is_empty() {
            warn!("EmojiLoader: this font uses sbix (Apple) format (not supported)");
        }
        if svg_offset > 0 && loader.glyphs.is_empty() && loader.colr_layers.is_empty() {
            warn!("EmojiLoader: this font uses SVG format (not supported)");
        }

        // Fail if both CBDT and COLR are empty
        if loader.glyphs.is_empty() && loader.colr_layers.is_empty() {
            warn!("EmojiLoader: no glyphs were loaded");
            return None;
        }

        info!(
            "EmojiLoader: {} glyphs loaded, {} cmap entries",
            loader.glyphs.len(),
            loader.cmap.len()
        );

        loader.data = bytes;
        Some(loader)
    }

    /// Parse cmap table
    fn parse_cmap(&mut self, data: &[u8], offset: usize) {
        if offset + 4 > data.len() {
            return;
        }

        let num_tables = read_u16(data, offset + 2) as usize;

        // Look for Format 12 (Unicode full) or Format 4 (BMP)
        for i in 0..num_tables {
            let record_offset = offset + 4 + i * 8;
            if record_offset + 8 > data.len() {
                break;
            }

            let platform_id = read_u16(data, record_offset);
            let encoding_id = read_u16(data, record_offset + 2);
            let subtable_offset = offset + read_u32(data, record_offset + 4) as usize;

            // Unicode platform
            if platform_id == 0 || (platform_id == 3 && encoding_id == 10) {
                if subtable_offset + 2 > data.len() {
                    continue;
                }
                let format = read_u16(data, subtable_offset);

                if format == 12 {
                    self.parse_cmap_format12(data, subtable_offset);
                    return;
                }
            }
        }
    }

    /// Parse cmap Format 12
    fn parse_cmap_format12(&mut self, data: &[u8], offset: usize) {
        if offset + 16 > data.len() {
            return;
        }

        let num_groups = read_u32(data, offset + 12) as usize;

        for i in 0..num_groups {
            let group_offset = offset + 16 + i * 12;
            if group_offset + 12 > data.len() {
                break;
            }

            let start_char = read_u32(data, group_offset);
            let end_char = read_u32(data, group_offset + 4);
            let start_glyph = read_u32(data, group_offset + 8);

            for (j, cp) in (start_char..=end_char.min(0x10ffff)).enumerate() {
                let glyph_id = u16::try_from(u64::from(start_glyph) + j as u64).unwrap_or(0);
                self.cmap.insert(cp, glyph_id);
            }
        }
    }

    /// Parse CBLC/CBDT tables
    fn parse_cblc_cbdt(&mut self, data: &[u8], cblc_offset: usize, cbdt_offset: usize) {
        if cblc_offset + 8 > data.len() {
            return;
        }

        let major_version = read_u16(data, cblc_offset);
        if major_version != 2 && major_version != 3 {
            warn!("CBLC: unsupported version {}", major_version);
            return;
        }

        let num_sizes = read_u32(data, cblc_offset + 4) as usize;
        info!("CBLC: version={}, num_sizes={}", major_version, num_sizes);

        // Select the optimal size strike
        // Choose the smallest one >= target size. If none, choose the largest
        let mut best_strike_offset = 0usize;
        let mut best_ppem = 0u8;
        let mut smallest_ppem = 255u8;
        let mut smallest_strike_offset = 0usize;

        for i in 0..num_sizes {
            let strike_offset = cblc_offset + 8 + i * 48;
            if strike_offset + 48 > data.len() {
                break;
            }

            let ppem_x = data[strike_offset + 44];
            let ppem_y = data[strike_offset + 45];
            info!("CBLC: strike {} ppem={}x{}", i, ppem_x, ppem_y);

            // Record the smallest strike
            if ppem_y < smallest_ppem {
                smallest_ppem = ppem_y;
                smallest_strike_offset = strike_offset;
            }

            // Choose the smallest one >= target size
            if ppem_y as u32 >= self.target_size {
                if best_ppem == 0 || ppem_y < best_ppem {
                    best_ppem = ppem_y;
                    best_strike_offset = strike_offset;
                }
            }
        }

        // If none >= target size, use the smallest one
        if best_strike_offset == 0 {
            best_strike_offset = smallest_strike_offset;
            best_ppem = smallest_ppem;
        }

        if best_strike_offset == 0 {
            warn!("CBLC: no suitable strike found");
            return;
        }

        info!("CBLC: using strike with ppem={}", best_ppem);

        // Parse BitmapSize table
        let index_subtable_array_offset_rel = read_u32(data, best_strike_offset) as usize;
        let index_subtable_array_offset = cblc_offset + index_subtable_array_offset_rel;
        let _index_tables_size = read_u32(data, best_strike_offset + 4) as usize;
        let num_index_subtables = read_u32(data, best_strike_offset + 8) as usize;

        info!(
            "CBLC: indexSubTableArrayOffset={} (rel {}), numIndexSubTables={}",
            index_subtable_array_offset, index_subtable_array_offset_rel, num_index_subtables
        );

        for i in 0..num_index_subtables {
            let subtable_offset = index_subtable_array_offset + i * 8;
            if subtable_offset + 8 > data.len() {
                warn!(
                    "CBLC: subtable {} offset {} out of bounds",
                    i, subtable_offset
                );
                break;
            }

            let first_glyph = read_u16(data, subtable_offset);
            let last_glyph = read_u16(data, subtable_offset + 2);
            let additional_offset = read_u32(data, subtable_offset + 4) as usize;

            let header_offset = index_subtable_array_offset + additional_offset;
            if header_offset + 8 > data.len() {
                warn!(
                    "CBLC: subtable {} header offset {} out of bounds",
                    i, header_offset
                );
                continue;
            }

            let index_format = read_u16(data, header_offset);
            let image_format = read_u16(data, header_offset + 2);
            let image_data_offset = cbdt_offset + read_u32(data, header_offset + 4) as usize;

            info!(
                "CBLC: subtable {} glyphs {}-{}, indexFormat={}, imageFormat={}, imageDataOffset={}",
                i, first_glyph, last_glyph, index_format, image_format, image_data_offset
            );

            self.parse_index_subtable(
                data,
                header_offset,
                index_format,
                image_format,
                image_data_offset,
                first_glyph,
                last_glyph,
                cbdt_offset,
            );
        }

        info!("CBLC: parsed {} glyphs total", self.glyphs.len());
    }

    fn parse_index_subtable(
        &mut self,
        data: &[u8],
        header_offset: usize,
        index_format: u16,
        image_format: u16,
        image_data_offset: usize,
        first_glyph: u16,
        last_glyph: u16,
        _cbdt_offset: usize,
    ) {
        let num_glyphs = (usize::from(last_glyph) + 1).saturating_sub(usize::from(first_glyph));
        let mut parsed_count = 0usize;

        match index_format {
            1 => {
                // Format 1: variable size images (4-byte offsets)
                for i in 0..num_glyphs {
                    let offset_entry = header_offset + 8 + i * 4;
                    if offset_entry + 4 > data.len() {
                        break;
                    }

                    let rel_offset = read_u32(data, offset_entry) as usize;
                    let sbit_offset = image_data_offset + rel_offset;
                    let glyph_id = first_glyph + i as u16;

                    if let Some(glyph) = self.parse_glyph(data, sbit_offset, image_format) {
                        self.glyphs.insert(glyph_id, glyph);
                        parsed_count += 1;
                    }
                }
                trace!(
                    "IndexSubtable format 1: parsed {}/{} glyphs",
                    parsed_count,
                    num_glyphs
                );
            }
            2 => {
                // Format 2: fixed size images
                let image_size = read_u32(data, header_offset + 8) as usize;
                let num_glyphs = (usize::from(last_glyph) + 1).saturating_sub(usize::from(first_glyph));

                for i in 0..num_glyphs {
                    let sbit_offset = image_data_offset + i * image_size;
                    let glyph_id = first_glyph + i as u16;

                    if let Some(glyph) = self.parse_glyph(data, sbit_offset, image_format) {
                        self.glyphs.insert(glyph_id, glyph);
                    }
                }
            }
            3 => {
                // Format 3: variable size images (16-bit offsets)
                let num_glyphs = (usize::from(last_glyph) + 1).saturating_sub(usize::from(first_glyph));
                for i in 0..num_glyphs {
                    let offset_entry = header_offset + 8 + i * 2;
                    if offset_entry + 2 > data.len() {
                        break;
                    }

                    let sbit_offset = image_data_offset + read_u16(data, offset_entry) as usize;
                    let glyph_id = first_glyph + i as u16;

                    if let Some(glyph) = self.parse_glyph(data, sbit_offset, image_format) {
                        self.glyphs.insert(glyph_id, glyph);
                    }
                }
            }
            _ => {
                trace!("CBLC: unsupported index format {}", index_format);
            }
        }
    }

    fn parse_glyph(&self, data: &[u8], offset: usize, format: u16) -> Option<std::ops::Range<usize>> {
        let metrics = match format { 17 => 5, 18 => 8, 19 => 0, _ => return None };
        let length = offset.checked_add(metrics)?;
        let start = length.checked_add(4)?;
        let size = u32::from_be_bytes(data.get(length..start)?.try_into().ok()?) as usize;
        let end = start.checked_add(size)?;
        (data.get(start..end)?.starts_with(b"\x89PNG\r\n\x1a\n")).then_some(start..end)
    }

    fn decode_png_auto_size(&self, png_data: &[u8]) -> Option<EmojiGlyph> {
        use image::io::Reader as ImageReader;
        use std::io::Cursor;

        let mut reader = ImageReader::with_format(Cursor::new(png_data), image::ImageFormat::Png);
        let mut limits = image::io::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits);

        let img = match reader.decode() {
            Ok(i) => i,
            Err(e) => {
                trace!("decode_png: decode failed: {}", e);
                return None;
            }
        };

        let rgba = img.to_rgba8();
        let width = rgba.width();
        let height = rgba.height();

        Some(EmojiGlyph {
            width,
            height,
            data: rgba.into_raw(),
        })
    }

    /// Parse CPAL table (color palette)
    fn parse_cpal(&mut self, data: &[u8], offset: usize) {
        if offset + 12 > data.len() {
            return;
        }

        let version = read_u16(data, offset);
        let num_palette_entries = read_u16(data, offset + 2) as usize;
        let num_palettes = read_u16(data, offset + 4) as usize;
        let num_color_records = read_u16(data, offset + 6) as usize;
        let color_records_offset = offset + read_u32(data, offset + 8) as usize;

        info!(
            "CPAL: version={}, {} palette entries, {} palettes, {} colors",
            version, num_palette_entries, num_palettes, num_color_records
        );

        // Read colors from the first palette
        // Each color record is 4 bytes BGRA
        for i in 0..num_palette_entries.min(num_color_records) {
            let color_offset = color_records_offset + i * 4;
            if color_offset + 4 > data.len() {
                break;
            }
            let b = data[color_offset];
            let g = data[color_offset + 1];
            let r = data[color_offset + 2];
            let a = data[color_offset + 3];
            self.cpal_colors.push((r, g, b, a));
        }

        trace!("CPAL: loaded {} colors", self.cpal_colors.len());
    }

    /// Parse COLR table (color layers)
    fn parse_colr(&mut self, data: &[u8], offset: usize) {
        if offset + 14 > data.len() {
            return;
        }

        let version = read_u16(data, offset);
        let num_base_glyphs = read_u16(data, offset + 2) as usize;
        let base_glyph_offset = offset + read_u32(data, offset + 4) as usize;
        let layer_records_offset = offset + read_u32(data, offset + 8) as usize;
        let num_layer_records = read_u16(data, offset + 12) as usize;

        info!(
            "COLR: version={}, {} base glyphs, {} layer records",
            version, num_base_glyphs, num_layer_records
        );

        // COLRv1 is more complex, only v0 is supported
        if version > 0 {
            warn!("COLR: version {} not supported (v0 only)", version);
        }

        // BaseGlyphRecord: glyph_id (u16), first_layer_idx (u16), num_layers (u16)
        for i in 0..num_base_glyphs {
            let record_offset = base_glyph_offset + i * 6;
            if record_offset + 6 > data.len() {
                break;
            }

            let glyph_id = read_u16(data, record_offset);
            let first_layer_idx = read_u16(data, record_offset + 2) as usize;
            let num_layers = read_u16(data, record_offset + 4) as usize;

            let mut layers = Vec::with_capacity(num_layers);

            // LayerRecord: glyph_id (u16), palette_index (u16)
            for j in 0..num_layers {
                let layer_offset = layer_records_offset + (first_layer_idx + j) * 4;
                if layer_offset + 4 > data.len() {
                    break;
                }

                let layer_glyph_id = read_u16(data, layer_offset);
                let palette_index = read_u16(data, layer_offset + 2);

                layers.push(ColrLayer {
                    glyph_id: layer_glyph_id,
                    palette_index,
                });
            }

            if !layers.is_empty() {
                self.colr_layers.insert(glyph_id, layers);
            }
        }

        trace!(
            "COLR: loaded {} base glyphs with layers",
            self.colr_layers.len()
        );
    }

    /// Rasterize COLR glyph (composite multiple layers)
    fn render_colr_glyph(&self, glyph_id: u16, size: f32) -> Option<EmojiGlyph> {
        let layers = self.colr_layers.get(&glyph_id)?;
        let font = self.fontdue_font.as_ref()?;

        if layers.is_empty() {
            return None;
        }

        // Determine size from the first layer
        let first_metrics = font.metrics_indexed(layers[0].glyph_id as u16, size);
        if first_metrics.width == 0 || first_metrics.height == 0 {
            return None;
        }

        // Calculate bounding box for all layers
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;

        for layer in layers {
            let metrics = font.metrics_indexed(layer.glyph_id as u16, size);
            let left = metrics.xmin;
            let top = -(metrics.ymin + metrics.height as i32);
            let right = left + metrics.width as i32;
            let bottom = top + metrics.height as i32;

            min_x = min_x.min(left);
            min_y = min_y.min(top);
            max_x = max_x.max(right);
            max_y = max_y.max(bottom);
        }

        let width = (max_x - min_x).max(1) as u32;
        let height = (max_y - min_y).max(1) as u32;

        // Initialize RGBA buffer (transparent)
        let mut rgba = vec![0u8; (width * height * 4) as usize];

        // Draw each layer from bottom to top
        for layer in layers {
            // rasterize_indexed returns (Metrics, Vec<u8>)
            let (metrics, coverage) = font.rasterize_indexed(layer.glyph_id as u16, size);

            // Get color from palette
            let (r, g, b, a) = if (layer.palette_index as usize) < self.cpal_colors.len() {
                self.cpal_colors[layer.palette_index as usize]
            } else {
                (0, 0, 0, 255) // Default: black
            };

            // Calculate layer offset
            let layer_x = metrics.xmin - min_x;
            let layer_y = -(metrics.ymin + metrics.height as i32) - min_y;

            // Composite with alpha blending
            for py in 0..metrics.height {
                for px in 0..metrics.width {
                    let cov_idx = py * metrics.width + px;
                    let cov = coverage.get(cov_idx).copied().unwrap_or(0);
                    if cov == 0 {
                        continue;
                    }

                    let dst_x = layer_x + px as i32;
                    let dst_y = layer_y + py as i32;

                    if dst_x < 0 || dst_y < 0 || dst_x >= width as i32 || dst_y >= height as i32 {
                        continue;
                    }

                    let dst_idx = ((dst_y as u32 * width + dst_x as u32) * 4) as usize;
                    if dst_idx + 3 >= rgba.len() {
                        continue;
                    }

                    // Source alpha = coverage * palette_alpha / 255
                    let src_alpha = (cov as u32 * a as u32 / 255) as u8;
                    if src_alpha == 0 {
                        continue;
                    }

                    // Alpha blend: dst = src * src_a + dst * (1 - src_a)
                    let dst_a = rgba[dst_idx + 3];
                    let inv_src_a = 255 - src_alpha;

                    rgba[dst_idx] = ((r as u32 * src_alpha as u32
                        + rgba[dst_idx] as u32 * inv_src_a as u32)
                        / 255) as u8;
                    rgba[dst_idx + 1] = ((g as u32 * src_alpha as u32
                        + rgba[dst_idx + 1] as u32 * inv_src_a as u32)
                        / 255) as u8;
                    rgba[dst_idx + 2] = ((b as u32 * src_alpha as u32
                        + rgba[dst_idx + 2] as u32 * inv_src_a as u32)
                        / 255) as u8;
                    rgba[dst_idx + 3] =
                        (src_alpha as u32 + dst_a as u32 * inv_src_a as u32 / 255) as u8;
                }
            }
        }

        Some(EmojiGlyph {
            width,
            height,
            data: rgba,
        })
    }

    fn bitmap(&self, glyph_id: u16) -> Option<EmojiGlyph> {
        self.decode_png_auto_size(&self.data[self.glyphs.get(&glyph_id)?.clone()])
    }

    /// Dynamically render and get COLR glyph
    pub fn get_colr_glyph(&self, glyph_id: u16, size: f32) -> Option<EmojiGlyph> {
        self.render_colr_glyph(glyph_id, size)
    }

    /// Shape grapheme and get glyph ID (flag/ZWJ support)
    pub fn shape_grapheme(&self, grapheme: &str) -> Option<u16> {
        let face = rustybuzz::Face::from_slice(&self.data, self.face_index)?;

        let mut buffer = rustybuzz::UnicodeBuffer::new();
        buffer.push_str(grapheme);

        let glyph_buffer = rustybuzz::shape(&face, &[], buffer);
        let infos = glyph_buffer.glyph_infos();

        // Debug: output shaping result
        trace!(
            "shape_grapheme: {:?} -> {} glyphs: {:?}",
            grapheme,
            infos.len(),
            infos.iter().map(|i| i.glyph_id).collect::<Vec<_>>()
        );

        // When ligature is applied, it becomes one glyph
        if infos.len() == 1 {
            let glyph_id = infos[0].glyph_id as u16;
            let in_cbdt = self.glyphs.contains_key(&glyph_id);
            let in_colr = self.colr_layers.contains_key(&glyph_id);
            trace!(
                "  glyph_id={}, in_cbdt={}, in_colr={}",
                glyph_id, in_cbdt, in_colr
            );
            // Return if exists in CBDT or COLR
            if in_cbdt || in_colr {
                return Some(glyph_id);
            }
        }

        None
    }

    /// Number of loaded glyphs
    #[allow(dead_code)]
    pub fn glyph_count(&self) -> usize {
        self.glyphs.len()
    }

    /// Get glyph ID from codepoint
    pub fn codepoint_to_glyph_id(&self, codepoint: u32) -> Option<u16> {
        self.cmap.get(&codepoint).copied()
    }
}

// Helper functions
fn read_u16(data: &[u8], offset: usize) -> u16 {
    if offset + 2 > data.len() {
        return 0;
    }
    u16::from_be_bytes([data[offset], data[offset + 1]])
}

fn read_u32(data: &[u8], offset: usize) -> u32 {
    if offset + 4 > data.len() {
        return 0;
    }
    u32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

/// Emoji atlas glyph information
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct EmojiGlyphInfo {
    /// Top-left U coordinate on texture (0.0-1.0)
    pub uv_x: f32,
    /// Top-left V coordinate on texture (0.0-1.0)
    pub uv_y: f32,
    /// Width on texture (0.0-1.0)
    pub uv_w: f32,
    /// Height on texture (0.0-1.0)
    pub uv_h: f32,
    /// Glyph pixel width
    pub width: u32,
    /// Glyph pixel height
    pub height: u32,
}

/// RGBA texture atlas for emoji
pub struct EmojiAtlas {
    /// OpenGL texture
    texture: Option<glow::Texture>,
    /// Codepoint -> glyph info map
    glyphs: HashMap<u16, EmojiGlyphInfo>,
    sequences: HashMap<smol_str::SmolStr, Option<u16>>,
    full: bool,
    dirty_rows: std::ops::Range<u32>,
    /// Texture width
    pub width: u32,
    /// Texture height
    pub height: u32,
    /// CPU-side texture data (RGBA)
    data: Vec<u8>,
    /// Shelf packing: current X position
    cursor_x: u32,
    /// Shelf packing: current Y position
    cursor_y: u32,
    /// Shelf packing: max height of current row
    row_height: u32,
    /// Emoji loader
    loader: Option<EmojiLoader>,
    /// GPU re-upload flag
    dirty: bool,
}

impl EmojiAtlas {
    /// Create a new emoji atlas
    pub fn new(emoji_font: Option<(&str, u32)>, target_size: u32) -> Self {
        let width = 2048u32;
        let height = 2048u32;
        let data = vec![0u8; (width * height * 4) as usize];

        // Candidate paths for emoji fonts
        let emoji_font_paths = [
            emoji_font.map_or("", |(path, _)| path),
            "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
            "/usr/share/fonts/noto-emoji/NotoColorEmoji.ttf",
            "/usr/share/fonts/google-noto-emoji/NotoColorEmoji.ttf",
            "/usr/share/fonts/truetype/ancient-scripts/Symbola_hint.ttf",
            "/usr/share/fonts/TTF/NotoColorEmoji.ttf",
        ];

        let mut loader = None;
        for path in &emoji_font_paths {
            if path.is_empty() {
                continue;
            }
            if !Path::new(path).exists() {
                trace!("EmojiAtlas: font not found: {}", path);
                continue;
            }
            info!("EmojiAtlas: trying font: {}", path);
            let index = emoji_font.filter(|(name, _)| name == path).map_or(0, |(_, index)| index);
            if let Some(l) = EmojiLoader::load(path, index, target_size) {
                info!("EmojiAtlas: emoji font loaded: {}", path);
                loader = Some(l);
                break;
            }
        }

        if loader.is_none() {
            warn!("EmojiAtlas: no available emoji font found");
        }

        Self {
            texture: None,
            sequences: HashMap::new(),
            full: false,
            dirty_rows: 0..0,
            glyphs: HashMap::new(),
            width,
            height,
            data,
            cursor_x: 0,
            cursor_y: 0,
            row_height: 0,
            loader,
            dirty: false,
        }
    }

    /// Get emoji glyph info for a character (rasterize and add to atlas if not present)
    pub fn ensure_glyph(&mut self, c: char, cell_height: u32) -> Option<EmojiGlyphInfo> {
        let id = self.loader.as_ref()?.codepoint_to_glyph_id(c as u32)?;
        self.ensure_id(id, cell_height)
    }

    pub fn ensure_grapheme(&mut self, _gl: &glow::Context, grapheme: &str, cell_height: u32) -> Option<EmojiGlyphInfo> {
        let mut chars = grapheme.chars();
        let first = chars.next()?;
        if chars.next().is_none() { return self.ensure_glyph(first, cell_height); }
        let id = if let Some(id) = self.sequences.get(grapheme) {
            *id
        } else {
            let loader = self.loader.as_ref()?;
            let id = loader.shape_grapheme(grapheme).or_else(|| {
                grapheme.chars().filter(|c| is_emoji(*c)).find_map(|c| loader.codepoint_to_glyph_id(c as u32))
            });
            if self.sequences.len() >= 4096 { self.sequences.clear(); }
            self.sequences.insert(grapheme.into(), id);
            id
        }?;
        self.ensure_id(id, cell_height)
    }

    fn ensure_id(&mut self, id: u16, cell_height: u32) -> Option<EmojiGlyphInfo> {
        if let Some(info) = self.glyphs.get(&id) { return Some(*info); }
        if self.full { return None; }
        let loader = self.loader.as_ref()?;
        let glyph = loader.bitmap(id).or_else(|| loader.get_colr_glyph(id, cell_height as f32 * 2.0))?;
        self.add_glyph(id, glyph, cell_height)
    }

    /// Add glyph to atlas (high-quality pre-scaling + 2x supersampling)
    fn add_glyph(
        &mut self,
        id: u16,
        glyph: EmojiGlyph,
        cell_height: u32,
    ) -> Option<EmojiGlyphInfo> {
        use image::{ImageBuffer, Rgba};

        // 2x supersampling: rasterize at 2x logical size
        const EMOJI_RENDER_SCALE: u32 = 2;
        let render_h = cell_height * EMOJI_RENDER_SCALE;
        let render_w = cell_height * EMOJI_RENDER_SCALE; // Keep square aspect ratio

        let (w, h) = (render_w, render_h);
        // Check if atlas has space
        if self.cursor_x + w > self.width {
            // Move to next row
            self.cursor_x = 0;
            self.cursor_y += self.row_height;
            self.row_height = 0;
        }

        if self.cursor_y + h > self.height {
            self.full = true;
            return None;
        }

        // Copy bitmap to atlas
        let x = self.cursor_x;
        let y = self.cursor_y;

        // Create ImageBuffer from source image
        let src_img: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_raw(glyph.width, glyph.height, glyph.data)?;

        // High-quality resize (Lanczos3 - sharp and high quality)
        let resized = image::imageops::resize(
            &src_img,
            render_w,
            render_h,
            image::imageops::FilterType::Lanczos3,
        );

        let scaled_data = resized.into_raw();
        for (row, pixels) in scaled_data.chunks_exact(w as usize * 4).enumerate() {
            let dst = ((y as usize + row) * self.width as usize + x as usize) * 4;
            self.data[dst..dst + pixels.len()].copy_from_slice(pixels);
        }
        if self.dirty_rows.is_empty() { self.dirty_rows = y..y+h; }
        else { self.dirty_rows.end = self.dirty_rows.end.max(y+h); }

        // Register glyph info (width/height is logical size = drawing size)
        let info = EmojiGlyphInfo {
            uv_x: x as f32 / self.width as f32,
            uv_y: y as f32 / self.height as f32,
            uv_w: w as f32 / self.width as f32,
            uv_h: h as f32 / self.height as f32,
            width: cell_height,  // Logical size (rendering size)
            height: cell_height, // Logical size (rendering size)
        };

        self.glyphs.insert(id, info);

        // Advance cursor
        self.cursor_x += w;
        self.row_height = self.row_height.max(h);
        self.dirty = true;

        Some(info)
    }

    /// Whether emoji is available
    pub fn is_available(&self) -> bool {
        self.loader.is_some()
    }

    /// Get emoji glyph info
    #[allow(dead_code)]
    pub fn get_glyph(&self, c: char) -> Option<&EmojiGlyphInfo> {
        self.glyphs.get(&self.loader.as_ref()?.codepoint_to_glyph_id(c as u32)?)
    }

    /// Upload texture to GPU
    pub fn upload(&mut self, gl: &glow::Context) {
        use glow::HasContext;

        unsafe {
            let new_texture = self.texture.is_none();
            // Create texture if not exists
            if self.texture.is_none() {
                if let Ok(tex) = gl.create_texture() {
                    gl.bind_texture(glow::TEXTURE_2D, Some(tex));

                    // LINEAR filter for sharp emoji
                    // (MIPMAP is too soft)
                    gl.tex_parameter_i32(
                        glow::TEXTURE_2D,
                        glow::TEXTURE_MIN_FILTER,
                        glow::LINEAR as i32,
                    );
                    gl.tex_parameter_i32(
                        glow::TEXTURE_2D,
                        glow::TEXTURE_MAG_FILTER,
                        glow::LINEAR as i32,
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

                    self.texture = Some(tex);
                }
            }

            if let Some(tex) = self.texture {
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));

                // SRGB8_ALPHA8: GPU automatically converts sRGB -> linear
                // (no need for manual conversion in shader)
                if new_texture {
                    gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::SRGB8_ALPHA8 as i32, self.width as i32,
                        self.height as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&self.data));
                } else {
                    let rows = self.dirty_rows.clone();
                    let stride = self.width as usize * 4;
                    gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, rows.start as i32, self.width as i32,
                        rows.len() as i32, glow::RGBA, glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(&self.data[rows.start as usize * stride..rows.end as usize * stride]));
                }
                self.dirty_rows = 0..0;
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
        }

        self.dirty = false;
    }

    /// Upload to GPU if dirty
    pub fn upload_if_dirty(&mut self, gl: &glow::Context) {
        if self.dirty {
            self.upload(gl);
        }
    }

    /// Get texture
    pub fn texture(&self) -> Option<glow::Texture> {
        self.texture
    }

    /// Release resources
    pub fn destroy(&self, gl: &glow::Context) {
        use glow::HasContext;

        if let Some(tex) = self.texture {
            unsafe {
                gl.delete_texture(tex);
            }
        }
    }

    /// Mark texture as needing re-upload (call after GPU state loss, e.g., suspend/resume)
    pub fn invalidate(&mut self) {
        self.dirty_rows = 0..self.height;
        self.dirty = true;
    }

    pub fn is_full(&self) -> bool { self.full }

    pub fn recycle_if_full(&mut self) -> bool {
        if !self.full { return false; }
        self.resize(0);
        true
    }

    /// Clear cache on font size change
    pub fn resize(&mut self, _new_cell_height: u32) {
        self.full = false;
        self.dirty_rows = 0..self.height;
        // Clear cached glyphs
        self.glyphs.clear();
        // Clear atlas data
        self.data.fill(0);
        // Reset packing cursor
        self.cursor_x = 0;
        self.cursor_y = 0;
        self.row_height = 0;
        self.dirty = true;
        info!("EmojiAtlas: cache cleared due to font size change");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_emoji() {
        assert!(is_emoji('😀'));
        assert!(is_emoji('🎉'));
        assert!(is_emoji('❤'));
        assert!(!is_emoji('A'));
        assert!(!is_emoji('あ'));
    }
}
