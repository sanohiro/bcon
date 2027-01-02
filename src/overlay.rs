//! Everything drawn over the finished panes: bars, text being composed,
//! notifications, tabs and the cursor.

use crate::constants::{
    rgb, PROGRESS_DEFAULT, PROGRESS_ERROR, PROGRESS_SUCCESS, PROGRESS_WARNING, UI_CANDIDATE_BG, UI_CANDIDATE_SEL,
    UI_COPY_MODE_BG, UI_CORNER_RADIUS, UI_HEADER_BG, UI_HIGHLIGHT_RADIUS, UI_PANEL_BG, UI_PROGRESS_BG,
    UI_SHADOW_COLOR, UI_SHADOW_OFFSET, UI_TAB_ACTIVE_BG, UI_TAB_BAR_BG, UI_TAB_BELL, UI_TAB_INDICATOR, UI_TOAST_BG,
    UI_TOAST_ERROR_BG,
};
use crate::font::{emoji, emoji::EmojiAtlas, fontconfig::FontData, lcd_atlas::is_selector, shaper::TextShaper, LcdGlyphAtlas};
use crate::input::ime::{CandidateState, PreeditState};
use crate::pane::{tab_bar::TabBar, PaneId, PaneRect};
use crate::terminal::grid::{CellAttrs, Color, CursorStyle, Grid};
use crate::terminal::{pointer_shape::PointerShape, CopyModeState, Notification, SearchState, Terminal};
use crate::cell_ink::{draw_block_text, ink_visible, uses_emoji_font, BlockText};
use crate::{gpu, hints::Hints, rgb_f32, truncate_to_width};
use glow::HasContext;
use std::time::Instant;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

type Rgba = [f32; 4];
type Rgb = [f32; 3];

const WHITE: Rgba = [1.0; 4];
const CARET: Rgba = [1.0, 1.0, 1.0, 0.8];

/// A message in the lower right corner
pub struct Toast {
    pub live: Option<std::sync::Weak<()>>,
    pub owner: Option<u32>,
    pub title: String,
    pub body: String,
    pub urgency: u8,
    pub show_until: Instant,
}

/// The cursor as it stands after composition and blinking
pub struct Cursor {
    pub row: usize,
    pub col: usize,
    /// Column of the caret in composed text, and whether it is inside the text
    pub preedit: Option<(usize, bool)>,
    /// Columns of the pane that are in view
    pub cols: usize,
    pub opacity: f32,
    pub text_blink_visible: bool,
}

/// Place and size of the notification panel
pub struct Panel {
    pub width: f32,
    pub height: f32,
    pub header: f32,
    pub footer: f32,
    pub item: f32,
    pub rows: usize,
}

/// The tools that draw over the panes, for one frame
pub struct Painter<'a> {
    pub gl: &'a glow::Context,
    pub text: &'a mut gpu::LcdTextRendererInstanced,
    pub glyphs: &'a mut LcdGlyphAtlas,
    pub emoji: &'a mut gpu::EmojiRenderer,
    pub emoji_atlas: &'a mut EmojiAtlas,
    pub ui: &'a mut gpu::UiRenderer,
    pub screen: (u32, u32),
    /// Rotation, width and height of the display
    pub display: (u32, u32, u32),
    pub cell: (f32, f32),
}

/// Whether a bar belongs to the top edge, to keep `target` (top and bottom
/// in pixels) in view. It stays where it is as long as it does not cover it.
pub fn bar_goes_on_top(on_top: bool, height: f32, screen_h: f32, target: Option<(f32, f32)>) -> bool {
    let Some((top, bottom)) = target else { return on_top };
    let (covered_on_top, covered_below) = (top < height, bottom > screen_h - height);
    if on_top { !covered_on_top || covered_below } else { covered_below && !covered_on_top }
}

pub fn copy_mode_help(copy: &CopyModeState) -> &'static str {
    match (copy.selecting, copy.block, copy.lines) {
        (false, ..) => "[COPY] v:select  V:lines  ^V:block  y:yank  hjkl:move  /:search  Esc:exit",
        (_, true, _) => "[VISUAL BLOCK] v:text  V:lines  ^V:end  y:yank  hjkl:move  /:search  Esc:exit",
        (_, _, true) => "[VISUAL LINE] v:text  V:end  ^V:block  y:yank  hjkl:move  /:search  Esc:exit",
        _ => "[VISUAL] v:end  V:lines  ^V:block  y:yank  hjkl:move  /:search  Esc:exit",
    }
}

fn blend(over: Rgb, alpha: f32, under: Rgb) -> Rgb {
    std::array::from_fn(|i| over[i] * alpha + under[i] * (1.0 - alpha))
}

fn luma(c: Rgb) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

fn cell_color(grid: &Grid, color: &Color, foreground: bool) -> Rgb {
    let (fg, bg) = grid.display_colors();
    if matches!(color, Color::Default) {
        let (r, g, b) = if foreground { fg } else { bg };
        [r, g, b]
    } else {
        rgb(grid.color_to_rgba(color, foreground))
    }
}

impl Painter<'_> {
    fn begin(&mut self) {
        self.text.begin();
        self.emoji.begin();
    }

    fn finish(&mut self) {
        self.glyphs.upload_if_dirty(self.gl);
        self.text.flush(self.gl, self.glyphs, self.screen.0, self.screen.1);
        self.emoji_atlas.upload_if_dirty(self.gl);
        self.emoji.flush(self.gl, self.emoji_atlas, self.screen.0, self.screen.1);
    }

    /// Rounded boxes, drawn at once
    fn boxes(&mut self, draw: impl FnOnce(&mut gpu::UiRenderer)) {
        self.ui.begin();
        draw(self.ui);
        self.ui.flush(self.gl, self.screen.0, self.screen.1);
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Rgba) {
        self.text.push_rect(x, y, w, h, color, self.glyphs);
    }

    /// Plain rectangles in a batch of their own
    pub fn rects(&mut self, rects: impl IntoIterator<Item = (PaneRect, Rgba)>) {
        self.text.begin();
        for (r, color) in rects { self.rect(r.x, r.y, r.width, r.height, color); }
        self.text.flush(self.gl, self.glyphs, self.screen.0, self.screen.1);
    }

    /// Short plain text. `bg` has to match what lies below, for LCD compositing.
    fn label(&mut self, text: &str, x: f32, top: f32, fg: Rgba, bg: Rgb) {
        for ch in text.chars() { self.glyphs.ensure_glyph(ch); }
        let baseline = (top + self.glyphs.ascent).round();
        self.text.push_text_with_bg(text, x, baseline, fg, bg, self.glyphs);
    }

    /// One grapheme, as an emoji if it has to look like one. Composed text,
    /// candidates and tab labels must all render the same.
    fn cluster(&mut self, text: &str, x: f32, top: f32, span: f32, fg: Rgba, bg: Rgb, lcd_off: f32) {
        if self.emoji(text, x, top, span) { return; }
        let baseline = (top + self.glyphs.ascent).round();
        for ch in text.nfc().filter(|&ch| !is_selector(ch)) {
            self.glyphs.ensure_glyph(ch);
            self.text.push_char_with_bg(ch, x, baseline, fg, bg, lcd_off, self.glyphs);
        }
    }

    fn emoji(&mut self, text: &str, x: f32, y: f32, span: f32) -> bool {
        let wanted = text.chars().next().is_some_and(|c| {
            emoji::is_emoji_presentation(c as u32) || text.contains('\u{fe0f}') || text.contains('\u{20e3}')
        });
        if !wanted || text.contains('\u{fe0e}') || !self.emoji_atlas.is_available() { return false; }
        self.push_emoji(text, x, y, span)
    }

    fn push_emoji(&mut self, text: &str, x: f32, y: f32, span: f32) -> bool {
        let cell_h = self.cell.1;
        let Some(info) = self.emoji_atlas.ensure_grapheme(text, cell_h as u32) else { return false };
        let size = cell_h.min(span);
        self.emoji.push_emoji(x + (span - size) / 2.0, y + (cell_h - size) / 2.0, size, size,
            info.uv_x, info.uv_y, info.uv_w, info.uv_h);
        true
    }

    /// One line of text, by grapheme, up to the pixel `end`
    fn line(&mut self, text: &str, mut x: f32, top: f32, end: f32, fg: Rgba, bg: Rgb) {
        for cluster in text.graphemes(true) {
            let span = cluster.width() as f32 * self.cell.0;
            if x + span > end { break; }
            self.cluster(cluster, x, top, span, fg, bg, 0.0);
            x += span;
        }
    }

    /// The search bar. Returns the column where composed text goes.
    pub fn search_bar(&mut self, search: &SearchState, preedit: &PreeditState, y: f32) -> usize {
        const PADDING: f32 = 8.0;
        let ((cell_w, cell_h), screen_w) = (self.cell, self.screen.0 as f32);
        self.boxes(|ui| ui.push_rounded_rect(0.0, y, screen_w, cell_h + 8.0, 0.0, UI_HEADER_BG));
        self.begin();
        let (bg, top) = (rgb(UI_HEADER_BG), y + 4.0);

        let prompt = if search.naming { "Tab name: " } else { "/" };
        self.label(prompt, PADDING, top, [0.6, 0.6, 0.6, 1.0], bg);

        // Fit the tail of a long paste, leaving room for the caret,
        // composition and result count. Never split a grapheme cluster.
        let prompt_cols = prompt.width();
        let query_x = PADDING + prompt_cols as f32 * cell_w;
        let cols = ((screen_w - PADDING * 2.0) / cell_w) as usize;
        let mut status = Vec::new();
        if search.ignore_case { status.push("Ignore case".to_string()); }
        if search.regex { status.push("Regex".to_string()); }
        if search.whole_word { status.push("Whole word".to_string()); }
        if search.pending() {
            status.push("Searching…".to_string());
        } else if let Some(error) = search.error {
            status.push(error.to_string());
        } else if !search.matches.is_empty() {
            status.push(format!("{}/{}", search.current_match + 1, search.matches.len()));
        }
        let preedit_cols = preedit.text().width();
        let status = (!status.is_empty()).then(|| status.join("  ")).filter(|s| s.width() + preedit_cols + 3 <= cols);
        let reserved = status.as_ref().map_or(0, |s| s.width() + 1) + preedit_cols;
        let budget = cols.saturating_sub(reserved + prompt_cols + 1);
        let (mut query_cols, mut start) = (0, search.query.len());
        for (index, cluster) in search.query.grapheme_indices(true).rev() {
            if query_cols + cluster.width() > budget { break; }
            start = index;
            query_cols += cluster.width();
        }
        self.line(&search.query[start..], query_x, top, f32::INFINITY, WHITE, bg);
        if preedit.is_empty() { self.rect(query_x + query_cols as f32 * cell_w, top, 2.0, cell_h, CARET); }
        if let Some(status) = status {
            let x = screen_w - PADDING - status.width() as f32 * cell_w;
            self.label(&status, x, top, [0.7, 0.7, 0.7, 1.0], bg);
        }
        self.finish();
        query_cols + prompt_cols
    }

    /// Text being composed at `column` of a line of `cols`. Returns its first
    /// column and the caret, with whether that is inside the text.
    pub fn preedit(&mut self, preedit: &PreeditState, (left, top): (f32, f32), column: usize, cols: usize,
                   (fg, bg): (Rgb, Rgb), caret: bool) -> (usize, (usize, bool)) {
        let (cell_w, cell_h) = self.cell;
        let (fg, text) = ([fg[0], fg[1], fg[2], 1.0], preedit.text());
        let line = preedit.layout(&text, column, cols);
        self.begin();
        // Paint all backgrounds before glyphs so overhangs survive.
        let start = left + line.start as f32 * cell_w;
        let mut x = start;
        for glyph in &line.glyphs {
            let width = glyph.width as f32 * cell_w;
            self.rect(x, top, width, cell_h, if glyph.highlighted { [0.7, 0.7, 0.7, 1.0] } else { [bg[0], bg[1], bg[2], 1.0] });
            if !glyph.highlighted { self.rect(x, top + cell_h - 2.0, width, 2.0, fg); }
            x += width;
        }
        x = start;
        for glyph in &line.glyphs {
            let span = glyph.width as f32 * cell_w;
            let (fg, bg, lcd_off) = if glyph.highlighted { ([0.0, 0.0, 0.0, 1.0], [0.7; 3], 1.0) } else { (fg, bg, 0.0) };
            self.cluster(glyph.text, x, top, span, fg, bg, lcd_off);
            x += span;
        }
        if caret { self.rect(left + line.caret as f32 * cell_w, top, 2.0, cell_h, CARET); }
        self.finish();
        (line.start, (line.caret, line.caret < line.start + line.width))
    }

    /// Candidates of the input method next to the line at `top`
    pub fn candidates(&mut self, state: &CandidateState, left: f32, top: f32, bottom: f32) {
        const PADDING: f32 = CandidateState::PADDING;
        let ((cell_w, cell_h), screen_w) = (self.cell, self.screen.0 as f32);
        let Some(window) = state.window(top, cell_h, bottom) else { return };
        let label_cols = |label: &str| label.chars().map(|ch| ch.width().unwrap_or(0)).sum::<usize>();
        let widest = |cols: &dyn Fn(&(String, String)) -> usize| {
            state.candidates.iter().map(cols).max().unwrap_or(0) as f32 * cell_w
        };
        let (label_w, text_w) = (widest(&|c| label_cols(&c.0)), widest(&|c| c.1.width()));
        let width = (PADDING * 2.0 + label_w + cell_w + text_w).min(screen_w);
        let (x, y) = (left.min(screen_w - width), window.top);
        let (rows, selected) = (window.rows, state.selected_index as usize);
        let row_y = |i: usize| y + PADDING + (i - rows.start) as f32 * (cell_h + CandidateState::GAP);

        self.boxes(|ui| {
            ui.push_shadow_rounded_rect(x, y, width, window.height, UI_CORNER_RADIUS, UI_CANDIDATE_BG,
                UI_SHADOW_OFFSET, UI_SHADOW_COLOR);
            if rows.contains(&selected) {
                ui.push_rounded_rect(x + PADDING * 0.5, row_y(selected), width - PADDING, cell_h,
                    UI_HIGHLIGHT_RADIUS, UI_CANDIDATE_SEL);
            }
        });

        self.begin();
        for i in rows.clone() {
            let (label, text) = &state.candidates[i];
            let (bg, label_color, text_color) = if i == selected {
                (rgb(UI_CANDIDATE_SEL), [0.8, 0.85, 0.9, 1.0], WHITE)
            } else {
                (rgb(UI_CANDIDATE_BG), [0.5, 0.55, 0.6, 1.0], [0.92, 0.92, 0.95, 1.0])
            };
            self.label(label, x + PADDING, row_y(i), label_color, bg);
            self.line(text, x + PADDING + label_w + cell_w, row_y(i), x + width - PADDING, text_color, bg);
        }
        if window.indicator {
            let pages = match (state.has_prev, state.has_next) {
                (true, true) => "< >",
                (true, false) => "<",
                (false, true) => ">",
                _ => "",
            };
            self.label(pages, x + width - PADDING - pages.len() as f32 * cell_w, row_y(rows.end),
                [0.5, 0.55, 0.6, 1.0], rgb(UI_CANDIDATE_BG));
        }
        self.finish();
    }

    /// Help of copy mode or of a key table
    pub fn status_bar(&mut self, lines: &[String], y: f32, height: f32) {
        let screen_w = self.screen.0 as f32;
        self.boxes(|ui| ui.push_rounded_rect(0.0, y, screen_w, height, 0.0, UI_COPY_MODE_BG));
        self.begin();
        for (i, line) in lines.iter().enumerate() {
            self.label(line, 8.0, y + 4.0 + i as f32 * self.cell.1, [1.0, 0.9, 0.7, 1.0], rgb(UI_COPY_MODE_BG));
        }
        self.finish();
    }

    /// The notification panel at the right edge, from the entry `first` on
    pub fn notifications(&mut self, panel: &Panel, list: &[(PaneId, &Notification)], first: usize) {
        const PADDING: f32 = 8.0;
        let (cell_w, cell_h) = self.cell;
        let &Panel { width, height, header, footer, item, rows } = panel;
        let x = self.screen.0 as f32 - width;
        self.boxes(|ui| {
            ui.push_rounded_rect(x, 0.0, width, height, 0.0, UI_PANEL_BG);
            ui.push_rounded_rect(x, 0.0, width, header, 0.0, UI_HEADER_BG);
            ui.push_rounded_rect(x, height - footer, width, footer, 0.0, UI_HEADER_BG);
        });
        self.begin();
        let (bg, header_bg) = (rgb(UI_PANEL_BG), rgb(UI_HEADER_BG));
        self.label("Notifications", x + PADDING, PADDING, WHITE, header_bg);
        let count = list.len().to_string();
        self.label(&count, x + width - PADDING - count.len() as f32 * cell_w, PADDING, [0.6, 0.6, 0.65, 1.0], header_bg);

        let mut y = header;
        for (drawn, (id, notif)) in list.iter().skip(first).take(rows).enumerate() {
            let age = match notif.timestamp.elapsed().as_secs() {
                s @ ..60 => format!("{s}s"),
                s @ ..3600 => format!("{}m", s / 60),
                s => format!("{}h", s / 3600),
            };
            let (marker, color) = if drawn == 0 { (">", [0.46, 0.78, 1.0, 1.0]) } else { (" ", [0.65, 0.65, 0.7, 1.0]) };
            let source = format!("{marker} P{} {age}", id.0);
            self.label(&source, x + PADDING, y, color, bg);

            let indent = (source.len() as f32 + 1.0) * cell_w;
            let title = truncate_to_width(&notif.title, ((width - PADDING * 2.0 - indent) / cell_w) as usize);
            let color = if notif.urgency == 2 { [1.0, 0.4, 0.4, 1.0] } else { [0.95, 0.95, 1.0, 1.0] };
            self.line(&title, x + PADDING + indent, y, f32::INFINITY, color, bg);
            if !notif.body.is_empty() {
                let body = truncate_to_width(&notif.body, ((width - PADDING * 3.0) / cell_w) as usize);
                self.line(&body, x + PADDING * 2.0, y + cell_h, f32::INFINITY, [0.65, 0.65, 0.7, 1.0], bg);
            }
            y += item;
        }
        self.label("Enter go  c clear  Esc", x + PADDING, height - footer + PADDING * 0.5, [0.5, 0.5, 0.55, 1.0], header_bg);
        self.finish();
    }

    /// The tab bar. The tab at `drop_slot` is the target of a drag.
    pub fn tab_bar(&mut self, bar: &TabBar, y: f32, drop_slot: Option<usize>) {
        const INSET: f32 = 4.0;
        const INDICATOR: f32 = 2.0;
        let height = self.cell.1 + 6.0;
        self.rects([(PaneRect::new(0.0, y, self.screen.0 as f32, height), UI_TAB_BAR_BG)]);
        self.boxes(|ui| for (_, _, start, end) in bar.items.iter().filter(|(_, active, ..)| *active) {
            ui.push_rounded_rect(start + 2.0, y + INSET, end - start - 4.0, height - INSET, UI_CORNER_RADIUS, UI_TAB_ACTIVE_BG);
        });
        self.begin();
        for (slot, &(_, active, start, end)) in bar.items.iter().enumerate() {
            // The drop target gets a second underline until release.
            let selected = active || drop_slot == Some(slot);
            if selected || bar.bells[slot] {
                self.rect(start + 2.0, y + height - INDICATOR, end - start - 4.0, INDICATOR,
                    if selected { UI_TAB_INDICATOR } else { UI_TAB_BELL });
            }
        }
        for &(ref title, active, start, _) in &bar.items {
            let (fg, bg) = if active { (WHITE, UI_TAB_ACTIVE_BG) } else { ([0.6, 0.6, 0.6, 1.0], UI_TAB_BAR_BG) };
            self.line(title, start + self.cell.0, y + 3.0, f32::INFINITY, fg, rgb(bg));
        }
        self.finish();
    }

    /// Outline of the copy mode cursor
    pub fn copy_cursor(&mut self, x: f32, y: f32) {
        const BORDER: f32 = 2.0;
        let (w, h) = self.cell;
        self.rects([
            (x, y, w, BORDER), (x, y + h - BORDER, w, BORDER), (x, y, BORDER, h), (x + w - BORDER, y, BORDER, h),
        ].map(|(x, y, w, h)| (PaneRect::new(x, y, w, h), [1.0, 0.8, 0.0, 0.9])));
    }

    /// The text cursor of a pane whose grid starts at `left`, `top`. Drawn
    /// over the finished frame, so that it leaves no trail in it.
    pub fn cursor(&mut self, term: &Terminal, (left, top): (f32, f32), cursor: Cursor,
                  shaper: Option<&mut TextShaper>, font: &FontData) {
        let (cell_w, cell_h) = self.cell;
        let (grid, row) = (&term.grid, cursor.row);
        let (col, inside_preedit) = cursor.preedit.unwrap_or_else(|| (match grid.cursor.style {
            CursorStyle::Block => grid.block_cursor_col(row, cursor.col),
            _ => cursor.col,
        }, false));
        let col = col.min(cursor.cols - 1);
        let (x, y) = (left + col as f32 * cell_w, top + row as f32 * cell_h);
        let cell = grid.cell(row, col);
        let inverse = cell.attrs.contains(CellAttrs::INVERSE);

        // The background under the cursor, with selection and matches
        let mut cell_bg = if inverse { cell_color(grid, &cell.fg, true) } else { cell_color(grid, &cell.bg, false) };
        let selected = term.selection_cols(row).is_some_and(|(start, end)| (start..end).contains(&col));
        if selected {
            let (color, alpha) = grid.colors.selection_bg.map_or(
                (rgb_f32(grid.default_colors.selection_bg), 0.35), |color| (rgb_f32(color), 1.0));
            cell_bg = blend(color, alpha, cell_bg);
        }
        if term.search.is_some() {
            let hit = term.get_search_matches_for_display_row(row).into_iter()
                .find(|&(start, end, _)| (start..end.min(grid.cols())).contains(&col));
            if let Some((.., index)) = hit {
                let (color, alpha) = if term.current_search_match() == Some(index) {
                    ([1.0, 0.6, 0.0], 0.5)
                } else {
                    ([1.0, 1.0, 0.0], 0.3)
                };
                cell_bg = blend(color, alpha, cell_bg);
            }
        }

        // Keep the default color visible on any background. A color that the
        // program chose stays as it is.
        let color = match grid.colors.cursor {
            Some(color) => rgb_f32(color),
            None => {
                let (color, bg_luma) = (rgb_f32(grid.default_colors.cursor), luma(cell_bg));
                if (luma(color) - bg_luma).abs() >= 0.25 { color } else if bg_luma > 0.5 { [0.0; 3] } else { [1.0; 3] }
            }
        };
        let rgba = [color[0], color[1], color[2], cursor.opacity];

        // A block cursor covers both cells of a wide character.
        let wide = cursor.preedit.is_none() && cell.width == 2 && col + 1 < cursor.cols;
        let width = if wide { cell_w * 2.0 } else { cell_w };
        self.text.begin();
        // A block would obscure the character being edited.
        match if inside_preedit { CursorStyle::Bar } else { grid.cursor.style } {
            CursorStyle::Underline => self.rect(x, y + cell_h - 2.0, width, 2.0, rgba),
            CursorStyle::Bar => self.rect(x, y, 2.0, cell_h, rgba),
            CursorStyle::Block => {
                let bg = blend(color, cursor.opacity, cell_bg);
                self.rect(x, y, width, cell_h, [bg[0], bg[1], bg[2], 1.0]);
                // The block has to lie below its character.
                self.text.flush(self.gl, self.glyphs, self.screen.0, self.screen.1);
                self.text.begin();
                // Hidden text stays hidden under the cursor too.
                if cursor.preedit.is_some() || !ink_visible(cell.attrs, cursor.text_blink_visible) { return; }

                // Color emoji keep their colors on top of the block.
                self.emoji.begin();
                if uses_emoji_font(cell) && self.emoji_atlas.is_available() && self.push_emoji(&cell.grapheme, x, y, width) {
                    self.emoji_atlas.upload_if_dirty(self.gl);
                    self.emoji.flush(self.gl, self.emoji_atlas, self.screen.0, self.screen.1);
                    return;
                }
                let italic = |col| grid.cell(row, col).attrs.contains(CellAttrs::ITALIC);
                if cell.grapheme == " " && !(col > 0 && italic(col - 1)) && !(col + 1 < grid.cols() && italic(col + 1)) {
                    return;
                }

                // Prefer the color of the text. Without enough contrast, use its background.
                let fg = match grid.colors.selection_fg.filter(|_| selected) {
                    Some((r, g, b)) => cell_color(grid, &Color::Rgb(r, g, b), true),
                    None if inverse => cell_color(grid, &cell.bg, false),
                    None => cell_color(grid, &cell.fg, true),
                };
                let fg = if (luma(fg) - luma(bg)).abs() < 0.35 { cell_bg } else { fg };
                // Replay the masks used by the text pass, including a
                // contextual glyph anchored in another column. The
                // scissor below clips the result to the cursor block.
                let shaped = shaper.filter(|_| cell.width == 1 && cell.ch() != ' ').map(|shaper| shaper.shape_render_row(
                    grid.display_row(row, 0).unwrap().without_trailing_blanks(), Some(col), term.selection_cols(row),
                    &term.get_search_matches_for_display_row(row), Some(self.glyphs),
                ));
                let baseline = (y + self.glyphs.ascent).round();
                draw_block_text(self.text, self.glyphs, grid, shaped, Some(font), BlockText {
                    row, cursor: col, x, y, baseline, width, fg: [fg[0], fg[1], fg[2], 1.0], bg,
                    blink_visible: cursor.text_blink_visible,
                });
                self.glyphs.upload_if_dirty(self.gl);
                let (rotation, display_w, display_h) = self.display;
                gpu::fbo::scissor_logical(self.gl, (x.floor(), y.floor(), width.ceil(), cell_h.ceil()), rotation, display_w, display_h);
                self.text.flush(self.gl, self.glyphs, self.screen.0, self.screen.1);
                // SAFETY: the caller owns the current GL context.
                unsafe { self.gl.disable(glow::SCISSOR_TEST); }
                return;
            }
        }
        self.text.flush(self.gl, self.glyphs, self.screen.0, self.screen.1);
    }

    /// Progress of a program and messages, from `bottom` upwards
    pub fn toasts(&mut self, toasts: &[&Toast], progress: Option<(u8, u8)>, bottom: f32) {
        const GAP: f32 = 6.0;
        let ((cell_w, cell_h), screen_w) = (self.cell, self.screen.0 as f32);
        // Prompts need 28 columns.
        let width = (screen_w * 0.30).min(400.0).max(28.0 * cell_w + 16.0).min(screen_w - 24.0);
        let (toast_h, progress_h) = (cell_h * 2.0 + 12.0, cell_h.max(24.0));
        let x = screen_w - width - 12.0;
        let background = |toast: &Toast| if toast.urgency == 2 { UI_TOAST_ERROR_BG } else { UI_TOAST_BG };
        let first = bottom - if progress.is_some() { progress_h + GAP } else { 0.0 };
        self.boxes(|ui| {
            let mut push = |y, height, color| ui.push_shadow_rounded_rect(x, y, width, height, UI_CORNER_RADIUS, color,
                UI_SHADOW_OFFSET, UI_SHADOW_COLOR);
            if progress.is_some() { push(first, progress_h, UI_PROGRESS_BG); }
            let mut y = first;
            for toast in toasts {
                y -= toast_h + GAP;
                push(y, toast_h, background(toast));
            }
        });

        self.begin();
        if let Some((state, percent)) = progress {
            let color = match state {
                1 => PROGRESS_SUCCESS,
                2 => PROGRESS_ERROR,
                4 => PROGRESS_WARNING,
                _ => PROGRESS_DEFAULT,
            };
            let label = if state == 3 { "...".to_owned() } else { format!("{percent}%") };
            self.label(&label, x + 8.0, first + (progress_h - cell_h) / 2.0, [0.8, 0.8, 0.85, 1.0], rgb(UI_PROGRESS_BG));
            let label_w = cell_w * 5.0;
            let (bar_x, bar_w) = (x + 8.0 + label_w, width - 16.0 - label_w);
            let bar_y = first + (progress_h - 6.0) / 2.0;
            self.rect(bar_x, bar_y, bar_w, 6.0, [0.25, 0.25, 0.3, 0.6]);
            if state == 3 {
                // Static segments indicate unknown progress without a frame timer.
                let step = bar_w / 12.0;
                for i in 0..12 { self.rect(bar_x + i as f32 * step, bar_y, step * 0.6, 6.0, color); }
            } else {
                self.rect(bar_x, bar_y, bar_w * (percent as f32 / 100.0), 6.0, color);
            }
        }
        let cols = ((width - 16.0) / cell_w).floor() as usize;
        let mut y = first;
        for toast in toasts {
            y -= toast_h + GAP;
            let bg = rgb(background(toast));
            self.line(&truncate_to_width(&toast.title, cols), x + 8.0, y + 4.0, f32::INFINITY, WHITE, bg);
            self.line(&truncate_to_width(&toast.body, cols), x + 8.0, y + 4.0 + cell_h, f32::INFINITY, [0.7, 0.7, 0.75, 1.0], bg);
        }
        self.finish();
    }

    /// Labels of the links, paths and numbers in a pane of `cols` columns
    pub fn hints(&mut self, hints: &Hints, (left, top): (f32, f32), cols: usize) {
        let (mark, ink) = ([1.0, 0.8, 0.2, 1.0], [0.08, 0.07, 0.04, 1.0]);
        let (cell_w, cell_h) = self.cell;
        let line = (cell_h / 12.0).round().max(1.0);
        let at = |row: usize, col: usize| (left + col as f32 * cell_w, top + row as f32 * cell_h);
        self.begin();
        for (target, label) in hints.visible() {
            for &(row, start, end) in &target.spans {
                let (x, y) = at(row, start);
                self.rect(x, y + cell_h - line, (end - start) as f32 * cell_w, line, mark);
            }
            let Some(&(row, start, _)) = target.spans.first() else { continue };
            // The letters still to type cover the start of the target.
            let rest = &label[hints.typed()..];
            let (x, y) = at(row, start.min(cols.saturating_sub(rest.len())));
            self.rect(x, y, rest.len() as f32 * cell_w, cell_h, mark);
            self.label(rest, x, y, ink, rgb(mark));
        }
        self.finish();
    }

    /// The mouse pointer, for displays without a hardware cursor
    pub fn pointer(&mut self, shape: &PointerShape, x: f64, y: f64) {
        let (x0, y0) = (x.round() as f32, y.round() as f32);
        self.text.begin();
        shape.draw(|x, y, w, h, white| {
            self.rect(x0 + x as f32, y0 + y as f32, w as f32, h as f32, if white { WHITE } else { [0.0, 0.0, 0.0, 1.0] });
        });
        self.text.flush(self.gl, self.glyphs, self.screen.0, self.screen.1);
    }

    /// Light up the edges of the screen
    pub fn bell(&mut self) {
        const BORDER: f32 = 4.0;
        let (w, h) = (self.screen.0 as f32, self.screen.1 as f32);
        self.rects([
            (0.0, 0.0, w, BORDER), (0.0, h - BORDER, w, BORDER),
            (0.0, BORDER, BORDER, h - BORDER * 2.0), (w - BORDER, BORDER, BORDER, h - BORDER * 2.0),
        ].map(|(x, y, w, h)| (PaneRect::new(x, y, w, h), [1.0, 0.6, 0.2, 0.8])));
    }
}

#[test]
fn bars_move_only_when_they_cover_the_target() {
    let at = |on_top, target| bar_goes_on_top(on_top, 28.0, 480.0, target);
    let (first, middle, last) = (Some((8.0, 28.0)), Some((200.0, 220.0)), Some((448.0, 468.0)));
    assert!(!at(false, first) && !at(false, middle) && at(false, last));
    assert!(!at(true, first) && at(true, middle) && at(true, last));
    // Nothing found, as while a longer search is running
    assert!(at(true, None) && !at(false, None));
    // A match over the whole screen cannot be avoided.
    assert!(!at(false, Some((8.0, 468.0))) && at(true, Some((8.0, 468.0))));
}
