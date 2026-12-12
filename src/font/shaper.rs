//! Text shaping
//!
//! Uses rustybuzz for text shaping to detect
//! programming font ligatures (`==`, `->`, `!=`, etc.).
//!
//! Since terminals use fixed-width grids, shaping only affects
//! **glyph selection** (positions are fixed to cell grid).

use crate::font::atlas::GlyphKey;
use crate::terminal::grid::Grid;
use log::debug;
use std::str::FromStr;

/// Shaped glyph
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct ShapedGlyph {
    /// Atlas lookup key (glyph_id=0 means char-based fallback)
    pub key: GlyphKey,
    /// Column position in original text
    pub cluster: u32,
    /// Occupied cell count (ligature: 2+)
    pub cell_span: u8,
    /// Original character for fallback
    pub ch: char,
}

/// Text shaper
pub struct TextShaper<'a> {
    face_main: rustybuzz::Face<'a>,
    buffer: Option<rustybuzz::UnicodeBuffer>,
    row_key: Vec<(char, u8)>,
    rows: std::collections::HashMap<Vec<(char, u8)>, Vec<(usize, ShapedGlyph)>>,
    /// Previous generation of `rows`: a full cache keeps recent rows here
    /// instead of reshaping the whole screen at once.
    old_rows: std::collections::HashMap<Vec<(char, u8)>, Vec<(usize, ShapedGlyph)>>,
    features: Vec<rustybuzz::Feature>,
    /// Reusable buffer: result list
    result_buf: Vec<(usize, ShapedGlyph)>,
    /// Reusable buffer: segment characters
    segment_chars_buf: Vec<char>,
    /// Reusable buffer: segment column positions
    segment_cols_buf: Vec<usize>,
}

impl<'a> TextShaper<'a> {
    /// Create shaper from font data
    pub fn new(font_data: &'a [u8], index: u32) -> Option<Self> {
        let face_main = rustybuzz::Face::from_slice(font_data, index & 0xffff)?;


        // Enable OTF features: calt, liga, clig
        let features = ["calt", "liga", "clig"]
            .iter()
            .filter_map(|s| rustybuzz::Feature::from_str(s).ok())
            .collect();

        debug!("TextShaper initialized");

        Some(Self {
            face_main,
            buffer: None,
            row_key: Vec::new(),
            rows: Default::default(),
            old_rows: Default::default(),
            features,
            result_buf: Vec::with_capacity(256),
            segment_chars_buf: Vec::with_capacity(128),
            segment_cols_buf: Vec::with_capacity(128),
        })
    }

    /// Shape one line
    ///
    /// Scans cells in line and shapes consecutive half-width character segments
    /// that exist in main font using rustybuzz. CJK/wide characters pass through without shaping.
    ///
    /// Returns: List of (column position, ShapedGlyph)
    pub fn shape_line(
        &mut self,
        grid: &Grid,
        row: usize,
    ) -> &[(usize, ShapedGlyph)] {
        let cols = grid.cols();

        // Grid attributes do not affect shaping. Key by the exact text and cell widths
        // so moving a line during scrolling or reflow cannot produce a stale hit.
        let cacheable = cols <= 1024;
        self.row_key.clear();
        if cacheable {
            if let Some(ascii) = grid.plain_row(row) {
                self.row_key.extend(ascii.iter().map(|&b| (b as char, 1)));
            } else {
                self.row_key.extend(grid.screen_row(row).iter().map(|cell| (cell.ch(), cell.width)));
            }
            if let Some(shaped) = self.rows.get(&self.row_key) {
                self.result_buf.clear();
                self.result_buf.extend_from_slice(shaped);
                return &self.result_buf;
            }
            if let Some(shaped) = self.old_rows.remove(&self.row_key) {
                self.result_buf.clear();
                self.result_buf.extend_from_slice(&shaped);
                self.cache_row(shaped);
                return &self.result_buf;
            }
        }
        // Clear and reuse internal buffers
        self.result_buf.clear();
        self.segment_chars_buf.clear();
        self.segment_cols_buf.clear();

        let mut col = 0;
        while col < cols {
            let cell = grid.cell(row, col);

            // Skip continuation cells (width=0), space, NUL
            if cell.width == 0 {
                // Flush if segment exists
                self.flush_segment_internal();
                col += 1;
                continue;
            }

            let ch = cell.ch();

            if ch == ' ' || ch == '\0' {
                // Flush if segment exists
                self.flush_segment_internal();
                col += 1;
                continue;
            }

            // Wide character (width=2) -> pass through without shaping
            if cell.width == 2 {
                self.flush_segment_internal();
                self.result_buf.push((
                    col,
                    ShapedGlyph {
                        key: GlyphKey {
                            font_idx: 0,
                            glyph_id: 0,
                        },
                        cluster: col as u32,
                        cell_span: 2,
                        ch,
                    },
                ));
                col += 2; // Wide character occupies 2 cells
                continue;
            }

            // No glyph in main font -> pass through
            if self.face_main.glyph_index(ch).is_none_or(|id| id.0 == 0) {
                self.flush_segment_internal();
                self.result_buf.push((
                    col,
                    ShapedGlyph {
                        key: GlyphKey {
                            font_idx: 0,
                            glyph_id: 0,
                        },
                        cluster: col as u32,
                        cell_span: 1,
                        ch,
                    },
                ));
                col += 1;
                continue;
            }

            // Half-width character in main font -> add to segment
            self.segment_chars_buf.push(ch);
            self.segment_cols_buf.push(col);
            col += 1;
        }

        // Flush remaining segment at end of line
        self.flush_segment_internal();

        if cacheable {
            self.cache_row(self.result_buf.clone());
        }
        &self.result_buf
    }

    fn cache_row(&mut self, shaped: Vec<(usize, ShapedGlyph)>) {
        if self.rows.len() >= 256 {
            self.old_rows = std::mem::take(&mut self.rows);
        }
        self.rows.insert(self.row_key.clone(), shaped);
    }

    /// Shape collected consecutive segment using internal buffers
    fn flush_segment_internal(&mut self) {
        if self.segment_chars_buf.is_empty() {
            return;
        }

        let mut buffer = self.buffer.take().unwrap_or_else(rustybuzz::UnicodeBuffer::new);

        // Add each character with cluster=column number
        for (i, &ch) in self.segment_chars_buf.iter().enumerate() {
            buffer.add(ch, self.segment_cols_buf[i] as u32);
        }

        // Execute shaping
        let glyph_buffer = rustybuzz::shape(&self.face_main, &self.features, buffer);

        let infos = glyph_buffer.glyph_infos();

        let segment_start = self.result_buf.len();
        let end = self.segment_cols_buf.last().copied().unwrap() as u32 + 1;
        let rtl = infos.first().zip(infos.last()).is_some_and(|(a, b)| a.cluster > b.cluster);
        let mut next = end;
        for index in 0..infos.len() {
            // Visit clusters in descending column order in either writing direction.
            let i = if rtl { index } else { infos.len() - 1 - index };
            let info = &infos[i];
            let glyph_id = info.glyph_id as u16;
            let cluster = info.cluster;
            let cell_span = next.saturating_sub(cluster).clamp(1, u8::MAX as u32) as u8;
            next = cluster;
            let ch = self.segment_cols_buf.binary_search(&(cluster as usize)).ok()
                .map(|i| self.segment_chars_buf[i]).unwrap_or(' ');

            self.result_buf.push((
                cluster as usize,
                ShapedGlyph {
                    key: GlyphKey {
                        font_idx: 0,
                        glyph_id,
                    },
                    cluster,
                    cell_span,
                    ch,
                },
            ));
        }

        self.buffer = Some(glyph_buffer.clear());
        if !rtl { self.result_buf[segment_start..].reverse(); }
        self.segment_chars_buf.clear();
        self.segment_cols_buf.clear();
    }
}
