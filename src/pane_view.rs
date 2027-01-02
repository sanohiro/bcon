//! Draws the contents of a pane: backgrounds, text, lines and images.

use crate::gpu::lcd_renderer_instanced::round_px;
use crate::cell_ink::*;
use crate::constants;
use crate::drm::{atomic::{Layout, Region}, video};
use crate::font::{self, fontconfig::FontData, lcd_atlas::FontStyle, shaper::{ShapedGlyph, TextShaper}};
use crate::pane::{layout::BORDER_PADDING, Pane, PaneRect};
use crate::terminal::grid::{placeholder_tile, Cell, CellAttrs, Color, Grid, ImagePlacement, PlaceholderCell, UnderlineStyle, IMAGE_PLACEHOLDER_CHAR};
use crate::terminal::Terminal;
use crate::{drawing, gpu, latency::Startup};
use glow::HasContext;

type Rgba = [f32; 4];
type Rgb = [f32; 3];

/// Rows redrawn in the back buffer of an earlier frame
#[derive(Clone, Copy)]
pub struct EditBand {
    pub first: usize,
    pub end: usize,
    /// No images on screen
    pub text_only: bool,
}

/// What all panes of a frame have in common
pub struct Frame<'a> {
    pub screen: (u32, u32),
    /// Rotation, width and height of the display
    pub display: (u32, u32, u32),
    pub cell: (f32, f32),
    pub canvas_bg: (f32, f32, f32),
    /// More than one pane is shown
    pub split: bool,
    /// The whole target was cleared
    pub full_clear: bool,
    pub edit: Option<EditBand>,
    /// Part of the screen with a video on a plane of its own
    pub video: Option<Region>,
    pub text_blink_visible: bool,
    /// The target, unless it is the back buffer
    pub retained: Option<&'a gpu::Fbo>,
}

/// How a pane is shown
pub struct View {
    pub active: bool,
    pub origin: (f32, f32),
    /// Pixels by which a sliding history is above whole rows
    pub shift: f32,
    /// Band a slide left open, top and height
    pub exposed: Option<(f32, f32)>,
}

/// Buffers kept between frames
#[derive(Default)]
pub struct Scratch {
    rows: Vec<RowPaint>,
    ink: Vec<bool>,
    /// Ink of a whole row where its single, double and curly underlines go
    row_ink: [Vec<bool>; 3],
}

/// What the background pass found out about a row
#[derive(Clone, Copy)]
struct RowPaint {
    mixed_bg: bool,
    first_underline: usize,
}

pub struct PanePainter<'a, 'f> {
    pub gl: &'a glow::Context,
    pub ink: Ink<'a>,
    pub curly: &'a mut gpu::CurlyRenderer,
    pub images: &'a mut gpu::ImageRenderer,
    pub shaper: Option<&'a mut TextShaper<'f>>,
    pub scratch: &'a mut Scratch,
    pub startup: &'a Startup,
    pub frame: Frame<'a>,
}

/// Renderers and atlases for text and emoji
pub struct Ink<'a> {
    pub text: &'a mut gpu::LcdTextRendererInstanced,
    pub glyphs: &'a mut font::LcdGlyphAtlas,
    pub emoji: &'a mut gpu::EmojiRenderer,
    pub emoji_atlas: &'a mut font::emoji::EmojiAtlas,
    pub font: &'a FontData,
}

/// Where the glyphs of a pane may leave ink: the screen, or the half of each
/// gap between panes that belongs to this one.
pub fn ink_area(pane: PaneRect, split: bool, screen_w: u32, screen_h: u32) -> PaneRect {
    if !split { return PaneRect::new(0.0, 0.0, screen_w as f32, screen_h as f32); }
    let pad = BORDER_PADDING;
    PaneRect::new(pane.x - pad, pane.y - pad, pane.width + 2.0 * pad, pane.height + 2.0 * pad)
}

/// How far to fade LCD fringes into grayscale, for a text and its background
struct LcdMix([(Rgb, f32); 2]);

impl LcdMix {
    fn new() -> Self { Self([([f32::NAN; 3], 0.0); 2]) }

    fn luma(&mut self, slot: usize, color: Rgb) -> f32 {
        let last = &mut self.0[slot];
        if last.0 != color {
            *last = (color, 0.2126 * srgb_level(color[0]) + 0.7152 * srgb_level(color[1]) + 0.0722 * srgb_level(color[2]));
        }
        last.1
    }

    fn of(&mut self, fg: Rgba, bg: Rgb) -> f32 {
        let (fg_luma, bg_luma) = (self.luma(0, [fg[0], fg[1], fg[2]]), self.luma(1, bg));
        let chroma = bg[0].max(bg[1]).max(bg[2]) - bg[0].min(bg[1]).min(bg[2]);
        let mix = ((chroma - 0.06) / 0.14).clamp(0.0, 1.0);
        let contrast = (fg_luma - bg_luma).abs();
        let factor = 1.0 - ((contrast - 0.30) / 0.30).clamp(0.0, 1.0);
        // Bright backgrounds need some suppression even at high contrast.
        let bright = ((bg_luma - 0.70) / 0.20).clamp(0.0, 1.0);
        (mix * factor).max(bright * 0.75).clamp(0.0, 0.85)
    }
}

/// Cells covered by an image below the text
struct Cover {
    rows: std::ops::Range<usize>,
    cols: std::ops::Range<usize>,
    below_background: bool,
}

/// One pane as it is drawn in this frame
struct Scene<'a> {
    pane: &'a Pane,
    term: &'a Terminal,
    grid: &'a Grid,
    active: bool,
    left: f32,
    /// Top of the first row, above `view_top` while the history slides
    top: f32,
    view_top: f32,
    shift: f32,
    exposed: Option<(f32, f32)>,
    rows: usize,
    cell: (f32, f32),
    edit: Option<EditBand>,
    /// Only some rows are drawn
    partial: bool,
    default_fg: Rgba,
    default_bg: Rgba,
    selection: (Rgb, f32),
    covers: Vec<Cover>,
    blink_visible: bool,
}

impl<'a> Scene<'a> {
    fn new(pane: &'a Pane, view: &View, frame: &Frame, images_in_view: bool) -> Self {
        let (term, grid) = (&pane.terminal, &pane.terminal.grid);
        let (fg, bg) = grid.display_colors();
        let mut scene = Self {
            pane, term, grid, active: view.active,
            left: view.origin.0, top: view.origin.1 - view.shift, view_top: view.origin.1,
            shift: view.shift, exposed: view.exposed,
            rows: grid.rows() + usize::from(view.shift > 0.0),
            cell: frame.cell, edit: frame.edit,
            partial: frame.edit.is_some_and(|edit| !edit.text_only)
                || (view.shift == 0.0 && !frame.full_clear && !grid.is_all_dirty() && !images_in_view),
            default_fg: [fg.0, fg.1, fg.2, 1.0], default_bg: [bg.0, bg.1, bg.2, 1.0],
            selection: selection_tint(grid),
            covers: Vec::new(), blink_visible: frame.text_blink_visible,
        };
        scene.covers = grid.image_placements.iter().filter(|p| p.z < 0 && !p.is_virtual).filter_map(|p| {
            let row = scene.image_row(p)?;
            Some(Cover {
                rows: row.max(0) as usize..(row + p.covered_rows() as isize) as usize,
                cols: p.col..p.col + p.width_cells,
                // Images with z < INT32_MIN/2 go under cells with a
                // non-default background. Others with a negative z-index go
                // above all backgrounds, but below the text.
                below_background: p.z < i32::MIN / 2,
            })
        }).collect();
        scene
    }

    /// First row of an image on screen, if any of it is in view
    fn image_row(&self, p: &ImagePlacement) -> Option<isize> {
        let row = if p.screen_fixed {
            p.row as isize
        } else {
            (p.row as i64 - self.grid.scrollback_total() as i64 + self.term.scroll_offset as i64) as isize
        };
        (row + p.covered_rows() as isize > 0 && row < self.rows as isize).then_some(row)
    }

    fn row_y(&self, row: usize) -> f32 { self.top + row as f32 * self.cell.1 }

    /// Whether a row has to be drawn. Neighbors of both guard rows are drawn
    /// as well. The scissor clips their ink and leaves all isolated image
    /// pixels untouched.
    fn repaints(&self, row: usize) -> bool {
        match (self.edit, self.exposed) {
            (Some(EditBand { first, end, text_only }), _) if !text_only && end == first + 1 => self.grid.is_row_dirty(row),
            (Some(EditBand { first, end, text_only }), _) => text_only || (first.saturating_sub(2)..end + 2).contains(&row),
            (None, Some((top, height))) => {
                let (y, cell_h) = (self.row_y(row), self.cell.1);
                y + 2.0 * cell_h > top && y - cell_h < top + height
            }
            (None, None) => !self.partial || self.grid.is_row_dirty(row),
        }
    }

    fn repainted_rows(&self, from: usize) -> impl Iterator<Item = usize> + '_ {
        (from..self.rows).filter(|&row| self.repaints(row))
    }

    /// Cells of the rows still to draw, to rasterize their glyphs together
    fn cells_from(&self, row: usize) -> impl Iterator<Item = &'a Cell> + '_ {
        self.repainted_rows(row).filter_map(|row| self.grid.display_row(row, self.term.scroll_offset))
            .flat_map(|line| line.cells())
    }

    fn fg(&self, color: &Color) -> Rgba {
        if matches!(color, Color::Default) { self.default_fg } else { self.grid.color_to_rgba(color, true) }
    }

    fn bg(&self, color: &Color) -> Rgba {
        if matches!(color, Color::Default) { self.default_bg } else { self.grid.color_to_rgba(color, false) }
    }

    /// Background of a cell without selection and matches
    fn plain_bg(&self, cell: &Cell) -> Rgba {
        if cell.attrs.contains(CellAttrs::INVERSE) { self.fg(&cell.fg) } else { self.bg(&cell.bg) }
    }

    fn covers_at(&self, row: usize, col: usize) -> impl Iterator<Item = &Cover> {
        self.covers.iter().filter(move |c| c.rows.contains(&row) && c.cols.contains(&col))
    }
}

/// Selection and search matches of a row
struct Highlights<'s, 'a> {
    scene: &'s Scene<'a>,
    selection: Option<(usize, usize)>,
    matches: Vec<(usize, usize, usize)>,
    current_match: Option<usize>,
}

impl<'s, 'a> Highlights<'s, 'a> {
    fn new(scene: &'s Scene<'a>, row: usize) -> Self {
        // Only the active pane shows matches.
        let searching = scene.active && scene.term.search.is_some();
        Self {
            scene, selection: scene.term.selection_cols(row),
            matches: if searching { scene.term.get_search_matches_for_display_row(row) } else { Vec::new() },
            current_match: if searching { scene.term.current_search_match() } else { None },
        }
    }

    fn is_empty(&self) -> bool { self.selection.is_none() && self.matches.is_empty() }

    fn selected(&self, col: usize) -> bool {
        self.selection.is_some_and(|(start, end)| (start..end).contains(&col))
    }

    /// The color behind a cell, as the background and search passes paint it
    fn bg(&self, cell: &Cell, col: usize) -> Rgb {
        let [r, g, b, _] = self.scene.plain_bg(cell);
        let mut color = [r, g, b];
        if self.selected(col) { color = blend(self.scene.selection.0, self.scene.selection.1, color); }
        let hit = self.matches.iter().find(|&&(start, end, _)| col >= start && col < end.min(self.scene.grid.cols()));
        if let Some(&(.., index)) = hit {
            let [r, g, b, a] = match_tint(self.current_match == Some(index));
            color = blend([r, g, b], a, color);
        }
        color
    }

    fn fg(&self, cell: &Cell, col: usize) -> Rgba {
        let scene = self.scene;
        let color = match scene.grid.colors.selection_fg.filter(|_| self.selected(col)) {
            Some((r, g, b)) => scene.fg(&Color::Rgb(r, g, b)),
            None if cell.attrs.contains(CellAttrs::INVERSE) => scene.bg(&cell.bg),
            None => scene.fg(&cell.fg),
        };
        self.dim(cell, col, color)
    }

    fn dim(&self, cell: &Cell, col: usize, fg: Rgba) -> Rgba {
        if !cell.attrs.contains(CellAttrs::DIM) { return fg; }
        let [r, g, b] = self.bg(cell, col);
        faint(fg, [r, g, b, 1.0])
    }

    /// An underline without its own color takes the drawn text color, as
    /// overline and strikethrough do. Hidden text hides it too.
    fn underline(&self, cell: &Cell, col: usize) -> Option<Rgba> {
        if cell.attrs.contains(CellAttrs::HIDDEN) { return None; }
        Some(match cell.underline_color {
            Some(color) => self.dim(cell, col, self.scene.grid.color_to_rgba(&color, true)),
            None => self.fg(cell, col),
        })
    }
}

/// One cell in the text pass
struct CellPaint<'c> {
    cell: &'c Cell,
    /// Its first character
    ch: char,
    row: usize,
    col: usize,
    x: f32,
    y: f32,
    width: f32,
    fg: Rgba,
    bg: Rgb,
    lcd_mix: f32,
    /// It always comes from a text font and needs no checks for drawn
    /// symbols, icons and emoji.
    letter: bool,
}

/// Cells from `col` on, in the style of the first one
struct TextRun<'c> {
    row: usize,
    col: usize,
    cells: &'c [Cell],
    y: f32,
    fg: Rgba,
    bg: Rgb,
    lcd_mix: f32,
}

/// Which atlases already got the glyphs of the remaining rows
#[derive(Default)]
struct Prepared {
    emoji: bool,
    glyphs: bool,
}

impl PanePainter<'_, '_> {
    pub fn draw(&mut self, pane: &Pane, view: &View) {
        let (term, grid) = (&pane.terminal, &pane.terminal.grid);
        if term.is_synchronized_update() { return; }
        if !self.frame.full_clear && !grid.has_dirty_rows() { return; }
        // A placement can blend over multiple rows. Redraw that pane together
        // while one is in view. Placements scrolled out of view do not count.
        let images_in_view = grid.image_placements.iter().any(|p| term.placement_in_view(p));
        let scene = Scene::new(pane, view, &self.frame, images_in_view);
        // A virtual placement can outlive the last placeholder on screen.
        // Full pane draws rebuild visibility while emitting the actual tiles.
        if !scene.partial {
            for p in grid.image_placements.iter().filter(|p| p.is_virtual) {
                if let Some(image) = term.images.get(p.id) { image.placeholder_visible.set(false); }
            }
        }
        self.erase(&scene);
        let tiles = self.build(&scene, images_in_view);
        self.startup.mark("grid_built");
        self.flush(&scene, tiles);
    }

    /// Collect the quads of all rows to repaint. Returns the image placeholders.
    fn build(&mut self, scene: &Scene, images_in_view: bool) -> Vec<PlaceholderTile> {
        let (term, grid) = (scene.term, scene.grid);
        let [r, g, b, _] = scene.default_bg;
        self.ink.text.begin();
        self.ink.text.set_bg_color(r, g, b);
        self.ink.emoji.begin();
        self.curly.begin();

        let has_curly = self.backgrounds(scene);
        if !scene.partial && !self.frame.split && scene.shift == 0. && !images_in_view && !has_curly
            && self.frame.video.is_none() && term.selection.is_none()
        {
            let (cell_w, cell_h) = scene.cell;
            self.ink.text.draw_dense_background(self.gl, self.frame.retained, self.frame.screen.1,
                (grid.cols(), scene.rows), [scene.left, scene.top, cell_w, cell_h]);
        }
        if scene.active && term.search.is_some() { self.matches(scene); }

        let mut tiles = Vec::new();
        let (mut mix, mut prepared) = (LcdMix::new(), Prepared::default());
        let plain = [r, g, b];
        let plain = (plain, mix.of(scene.default_fg, plain));
        for row in 0..scene.rows {
            if scene.repaints(row) { self.text_row(scene, row, plain, &mut mix, &mut prepared, &mut tiles); }
        }
        tiles
    }

    /// The CPU part of drawing a whole pane
    #[cfg(test)]
    pub fn bench_build(&mut self, pane: &Pane, view: &View) {
        self.build(&Scene::new(pane, view, &self.frame, false), false);
    }

    /// Clear the rows about to be drawn in the retained target
    fn erase(&self, scene: &Scene) {
        let bg = scene.grid.display_colors().1;
        let Some(target) = self.frame.retained.filter(|_| !self.frame.full_clear || bg != self.frame.canvas_bg) else { return };
        let (pane, rotation, cell_h) = (scene.pane.rect, self.frame.display.0, scene.cell.1);
        // LCD filtering and italic bearings can extend past the first
        // and last columns. Erase those fringes with the affected rows.
        // Accents and descenders do the same above and below the grid.
        let rect = ink_area(pane, self.frame.split, self.frame.screen.0, self.frame.screen.1);
        let above = pane.y - rect.y;
        let end = scene.view_top + scene.grid.rows() as f32 * cell_h;
        let below = rect.y + rect.height - end;
        if let Some((top, height)) = scene.exposed {
            // A frame at a whole row may have left ink outside the grid.
            target.clear_regions(self.gl, [(rect.x, top, rect.width, height), (rect.x, rect.y, rect.width, above),
                (rect.x, end, rect.width, below)], 0, bg);
        } else if scene.partial {
            let mut rows = scene.grid.dirty_row_indices().peekable();
            let bands = std::iter::from_fn(|| {
                let first = rows.next()?;
                let mut end = first + 1;
                while rows.next_if_eq(&end).is_some() { end += 1; }
                let mut top = pane.y + first as f32 * cell_h;
                let mut height = (end - first) as f32 * cell_h;
                if first == 0 { top -= above; height += above; }
                if end == scene.grid.rows() { height += below; }
                Some((rect.x, top, rect.width, height))
            });
            target.clear_regions(self.gl, bands, rotation, bg);
        } else {
            target.clear_regions(self.gl, [(rect.x, rect.y, rect.width, rect.height)], rotation, bg);
        }
    }

    /// Backgrounds as one rectangle for each run of cells with the same
    /// color, blended with the selection: LCD text needs exactly the color
    /// that is below it. Returns whether any cell has a curly underline.
    fn backgrounds(&mut self, scene: &Scene) -> bool {
        let (grid, (cell_w, cell_h)) = (scene.grid, scene.cell);
        let mut has_curly = false;
        self.scratch.rows.clear();
        self.scratch.rows.resize(scene.rows, RowPaint { mixed_bg: false, first_underline: grid.cols() });
        let Ink { text, glyphs, .. } = &mut self.ink;
        for row in scene.repainted_rows(0) {
            let line = grid.display_row(row, scene.term.scroll_offset);
            let selection = scene.term.selection_cols(row);
            if selection.is_none() && line.is_some_and(|line| line.foreground_only()) { continue; }
            let paint = &mut self.scratch.rows[row];
            let y = scene.row_y(row);
            // Whole pixels leave no gaps. Next to a transition character
            // the rectangle must not reach into its cell.
            let mut flush = |start: usize, end: usize, color: Rgba, round: fn(f32) -> f32| {
                if color[3] <= 0.0 { return; }
                let x1 = (scene.left + start as f32 * cell_w).floor();
                let x2 = round(scene.left + end as f32 * cell_w);
                if x2 > x1 { text.push_rect(x1, y, x2 - x1, cell_h, color, glyphs); }
            };
            let mut run: Option<(usize, Rgba)> = None;
            let cells = line.map_or(&[][..], |line| line.cells());
            // The last cell that joined the current run. Selections and
            // images can change the color between cells of the same style.
            let mut previous: Option<&Cell> = None;
            let uniform = selection.is_none() && scene.covers.is_empty();
            for col in 0..grid.cols() {
                let cell = cells.get(col).unwrap_or_else(|| Cell::empty_ref());
                if cell.width == 0 { continue; }
                let same = previous.is_some_and(|p| cell.bg == p.bg && cell.fg == p.fg
                    && cell.attrs == p.attrs && cell.hyperlink.is_none()
                    && cell.underline_style == UnderlineStyle::None);
                if same && cell.grapheme.len() == 1 { continue; }
                let ch = cell.ch();
                let letter = is_letter(ch);
                if same && letter { continue; }
                previous = uniform.then_some(cell);

                if cell.underline_style != UnderlineStyle::None || cell.hyperlink.is_some() {
                    paint.first_underline = paint.first_underline.min(col);
                    has_curly |= cell.underline_style == UnderlineStyle::Curly;
                }

                // Powerline symbols and block elements have empty
                // parts. The text pass paints the background of their cells.
                if !letter && is_transition_char(ch) && ink_visible(cell.attrs, scene.blink_visible) {
                    previous = None;
                    if let Some((start, color)) = run.take() { flush(start, col, color, f32::floor); }
                    continue;
                }

                let mut bg = scene.plain_bg(cell);
                let selected = selection.is_some_and(|(start, end)| (start..end).contains(&col));
                if selected {
                    let [r, g, b] = blend(scene.selection.0, scene.selection.1, [bg[0], bg[1], bg[2]]);
                    bg = [r, g, b, 1.0];
                }
                // The default background never hides an image below the text.
                // Others hide images below INT32_MIN/2 and are covered by the
                // rest. A selection stays visible as a translucent tint.
                let (mut covered, mut above_background) = (false, false);
                for cover in scene.covers_at(row, col) {
                    covered = true;
                    above_background |= !cover.below_background;
                }
                if covered {
                    let default = matches!(cell.bg, Color::Default) && !cell.attrs.contains(CellAttrs::INVERSE);
                    if selected {
                        bg[3] = 0.5;
                    } else if default || above_background {
                        bg[3] = 0.0;
                    }
                }

                match run {
                    Some((_, color)) if color == bg => {}
                    Some((start, color)) => {
                        paint.mixed_bg = true;
                        flush(start, col, color, f32::ceil);
                        run = Some((col, bg));
                    }
                    None => run = Some((col, bg)),
                }
            }
            if let Some((start, color)) = run { flush(start, grid.cols(), color, f32::ceil); }
        }
        has_curly
    }

    /// Search matches. Text quads are opaque over their own background, so
    /// each cell gets the same blend as in the text pass.
    fn matches(&mut self, scene: &Scene) {
        let (cell_w, cell_h) = scene.cell;
        for row in scene.repainted_rows(0) {
            let highlights = Highlights::new(scene, row);
            for &(start, end, index) in &highlights.matches {
                let tint = match_tint(highlights.current_match == Some(index));
                for col in start..end.min(scene.grid.cols()) {
                    let cell = scene.term.display_cell(row, col);
                    if cell.width == 0 { continue; }
                    let [r, g, b, _] = scene.plain_bg(cell);
                    let mut bg = [r, g, b];
                    if highlights.selected(col) { bg = blend(scene.selection.0, scene.selection.1, bg); }
                    let [r, g, b] = blend([tint[0], tint[1], tint[2]], tint[3], bg);
                    // An image below the text stays visible through the tint.
                    let color = if scene.covers_at(row, col).next().is_some() { tint } else { [r, g, b, 1.0] };
                    self.ink.text.push_rect(scene.left + col as f32 * cell_w, scene.row_y(row),
                        cell.width as f32 * cell_w, cell_h, color, self.ink.glyphs);
                }
            }
        }
    }

    // Inlined into its caller, the loop runs out of registers.
    #[inline(never)]
    fn text_row(&mut self, scene: &Scene, row: usize, (plain_bg, plain_mix): (Rgb, f32), mix: &mut LcdMix,
                prepared: &mut Prepared, tiles: &mut Vec<PlaceholderTile>) {
        let (term, grid, (cell_w, cell_h)) = (scene.term, scene.grid, scene.cell);
        grid.note_overhang(row, false);
        let row_start = self.ink.text.instance_count();

        // A plain row has no decorations or image placeholders. Background,
        // selection and search highlights were drawn in earlier passes.
        // Keep shaping the complete line for ligatures, but skip trailing
        // spaces in the glyph loop and skip blank lines entirely.
        let Some(source) = grid.display_row(row, term.scroll_offset) else { return };
        let source = source.clipped(grid.cols()).without_trailing_blanks();
        let plain = source.ascii();
        let cols = source.len();
        // Other blank rows may still have underlines.
        if cols == 0 && plain.is_some() { return; }

        let highlights = Highlights::new(scene, row);
        let paint = self.scratch.rows[row];
        let split_backgrounds = paint.mixed_bg || !highlights.matches.is_empty();
        let cursor_col = (scene.active && term.scroll_offset == 0 && grid.cursor_visible()
            && term.copy_mode.is_none() && grid.cursor_row == row).then_some(grid.cursor_col);
        let ink = &mut self.ink;
        let shaped = self.shaper.as_deref_mut().map(|shaper| {
            shaper.shape_render_row(source, cursor_col, highlights.selection, &highlights.matches, Some(ink.glyphs))
        });
        let y = scene.row_y(row);
        // Compact ASCII has uniform colors and no decorations. Submit
        // shaped glyphs directly until a font fallback is required.
        let mut first = 0;
        if let (true, Some(bytes), Some(glyphs)) = (highlights.is_empty(), plain, shaped) {
            let baseline = round_px(y + ink.glyphs.ascent);
            while first < cols {
                if bytes[first] == b' ' {
                    first += 1;
                    continue;
                }
                let Some(glyph) = glyphs[first].filter(|glyph| glyph.glyph_id != 0) else { break };
                let Some(info) = ink.glyphs.resolve_glyph_id(glyph.key(FontStyle::Regular)) else { break };
                ink.text.push_glyph_with_info(&glyph.placed(info), scene.left + first as f32 * cell_w, baseline,
                    scene.default_fg, plain_bg, plain_mix);
                first += glyph.cell_span as usize;
            }
        }

        // A ligature draws the cells up to here.
        let mut ligature_end = 0;
        // The placeholder cell directly to the left, for inheritance
        let mut left_placeholder: Option<(usize, PlaceholderCell)> = None;
        // Neighboring cells usually share a style. Reuse its colors
        // unless a highlight makes them depend on the column.
        let mut last_colors: Option<(&Cell, Rgba, Rgb, f32)> = None;
        // The cells up to here are drawn as part of a run.
        let mut run_end = 0;
        let cells = if first < cols { source.cells() } else { &[] };
        for col in first..cols {
            if col < run_end { continue; }
            let cell = &cells[col];
            if cell.width == 0 || (cell.is_space() && !cell.attrs.intersects(CellAttrs::OVERLINE | CellAttrs::STRIKE)) {
                continue;
            }
            // SGR 8 leaves only the background, including under a
            // selection or search tint. Do not paint a glyph mask.
            if !ink_visible(cell.attrs, scene.blink_visible) { continue; }

            let x = scene.left + col as f32 * cell_w;
            let width = cell.width as f32 * cell_w;
            let line_h = decoration_height(cell_h);
            // Transition cells paint a background with their glyph, so
            // their overline comes after it.
            let overline = cell.attrs.contains(CellAttrs::OVERLINE);
            let ch = cell.ch();
            let letter = is_letter(ch) && !cell.attrs.contains(CellAttrs::IS_EMOJI);
            let transition = !letter && is_transition_char(ch);
            if overline && !transition {
                ink.text.push_rect(x, y, width, line_h, highlights.fg(cell, col), ink.glyphs);
            }

            if ch == IMAGE_PLACEHOLDER_CHAR {
                let left = left_placeholder.filter(|&(c, _)| c + 1 == col).map(|(_, p)| p);
                let placeholder = PlaceholderCell::decode(cell, left);
                left_placeholder = Some((col, placeholder));
                scene.placeholder(placeholder, (x, y), tiles);
                continue;
            }

            if !cell.grapheme.is_empty() && cell.grapheme != " " && col >= ligature_end {
                let (fg, bg, lcd_mix) = match last_colors {
                    Some((last, fg, bg, mix)) if last.fg == cell.fg && last.bg == cell.bg
                        && last.attrs == cell.attrs => (fg, bg, mix),
                    _ => {
                        let (fg, bg) = (highlights.fg(cell, col), highlights.bg(cell, col));
                        let mix = mix.of(fg, bg);
                        if highlights.is_empty() { last_colors = Some((cell, fg, bg, mix)); }
                        (fg, bg, mix)
                    }
                };
                if letter && !split_backgrounds && highlights.is_empty()
                    && !cell.attrs.intersects(CellAttrs::OVERLINE | CellAttrs::STRIKE | CellAttrs::SIZED_TEXT)
                {
                    let run = TextRun { row, col, cells, y, fg, bg, lcd_mix };
                    run_end = ink.run(scene, &run, shaped, &mut ligature_end, prepared);
                    if run_end > col { continue; }
                }
                let paint = CellPaint { cell, ch, row, col, x, y, width, fg, bg, lcd_mix, letter };
                if !letter && ink.drawn_symbol(&paint, transition, cell_h) {
                    if overline && transition { ink.text.push_rect(x, y, width, line_h, fg, ink.glyphs); }
                } else if letter || !ink.color_emoji(scene, &paint, prepared) {
                    let start = ink.text.instance_count();
                    let (glyph, end) = (shaped.and_then(|glyphs| glyphs[col]), &mut ligature_end);
                    if ink.letter(scene, &highlights, &paint, glyph, end, prepared) {
                        // LCD quads include their own background. Follow the
                        // destination cell for ink crossing a highlight edge.
                        if cell.attrs.contains(CellAttrs::SIZED_TEXT) {
                            ink.text.fit_text_width(start, x, width);
                        } else if split_backgrounds && cell.width == 1 {
                            ink.text.split_cell_glyph(start, scene.left, cell_w, grid.cols(), col, |dst| {
                                if dst == col { return (bg, lcd_mix); }
                                let bg = highlights.bg(term.display_cell(row, dst), dst);
                                (bg, mix.of(fg, bg))
                            });
                        }
                    }
                }
            }

            // Drawn after the glyph, so that the line is visible on top
            if cell.attrs.contains(CellAttrs::STRIKE) {
                ink.text.push_rect(x, y + ((cell_h - line_h) / 2.0).ceil(), width, line_h, highlights.fg(cell, col), ink.glyphs);
            }
        }

        // Glyph quads are opaque. Lines drawn first lost the pixels where
        // descenders and kanji touch them.
        if paint.first_underline < grid.cols() {
            let glyphs = row_start..self.ink.text.instance_count();
            self.underlines(scene, &highlights, row, paint.first_underline, glyphs);
        }
        let top = y.floor();
        grid.note_overhang(row, self.ink.text.leaves_row(row_start, top, top + cell_h.ceil()));
    }

    /// Underlines from column `col` on, around the ink of the given glyphs
    fn underlines(&mut self, scene: &Scene, highlights: &Highlights, row: usize, mut col: usize, glyphs: std::ops::Range<usize>) {
        let (term, (cell_w, cell_h)) = (scene.term, scene.cell);
        let cols = scene.grid.cols();
        let Ink { text, glyphs: atlas, .. } = &mut self.ink;
        let Scratch { ink, row_ink, .. } = &mut *self.scratch;
        let screen_w = self.frame.screen.0 as usize;
        row_ink.iter_mut().for_each(Vec::clear);
        // Consecutive cells with the same style and color share a line.
        let style_of = |cell: &Cell, col: usize| {
            (cell.underline_style != UnderlineStyle::None || cell.hyperlink.is_some())
                .then(|| highlights.underline(cell, col)).flatten()
                .map(|color| (cell.underline_style, cell.hyperlink.is_some(), color))
        };
        while col < cols {
            let start = col;
            let cell = term.display_cell(row, col);
            col += 1;
            if cell.width == 0 { continue; }
            let Some(run @ (style, _, color)) = style_of(cell, start) else { continue };
            while col < cols {
                let next = term.display_cell(row, col);
                if next.width != 0 && style_of(next, col) != Some(run) { break; }
                col += 1;
            }
            let end = col;

            let x = scene.left + start as f32 * cell_w;
            let width = (end - start) as f32 * cell_w;
            let y = scene.row_y(row);
            let line_h = decoration_height(cell_h);
            let line_y = y + cell_h - 1.0 - line_h;

            // Leave gaps around descenders. Ideographs and drawn symbols
            // reach the line all the time, so it stays whole below them.
            let margin = line_h as usize;
            let mut mark = |renderer: &gpu::LcdTextRendererInstanced, top: f32, height: f32, sliver: usize| {
                let row_ink = &mut row_ink[match style { UnderlineStyle::Double => 1, UnderlineStyle::Curly => 2, _ => 0 }];
                if row_ink.is_empty() {
                    row_ink.resize(screen_w, false);
                    renderer.mark_ink(glyphs.clone(), [top, top + height], row_ink, atlas);
                }
                let (left, width) = (x.ceil() as usize, width.round() as usize);
                ink.clear();
                ink.extend_from_slice(&row_ink[left.min(screen_w)..(left + width).min(screen_w)]);
                ink.resize(width, false);
                if !ink.contains(&true) { return; }
                for col in start..end {
                    let cell = term.display_cell(row, col);
                    if cell.width != 1 || cell.ch() >= '\u{2500}' {
                        let x = |col: usize| ((col - start) as f32 * cell_w).round() as usize;
                        ink[x(col)..x(col + 1)].fill(false);
                    }
                }
                keep_line(ink, margin, sliver);
            };
            match style {
                // Links without a style of their own get a single line.
                UnderlineStyle::None | UnderlineStyle::Single => {
                    mark(text, line_y, line_h, 2 * margin);
                    for (start, end) in clear_spans(ink, margin, 2 * margin) {
                        text.push_rect(x + start, line_y, end - start, line_h, color, atlas);
                    }
                }
                UnderlineStyle::Double => {
                    mark(text, line_y - 2.0 * line_h, 3.0 * line_h, 2 * margin);
                    for (start, end) in clear_spans(ink, margin, 2 * margin) {
                        for y in [line_y - 2.0 * line_h, line_y] {
                            text.push_rect(x + start, y, end - start, line_h, color, atlas);
                        }
                    }
                }
                UnderlineStyle::Curly => {
                    let wave = CurlyWave::new(cell_w, cell_h, atlas.ascent);
                    // Less than half a wave looks like a stray speck.
                    let sliver = (wave.wavelength / 2.) as usize - 1;
                    mark(text, y + wave.top, cell_h - wave.top, sliver);
                    for span in clear_spans(ink, margin, sliver) {
                        self.curly.push_curly(x, y + wave.top, width, cell_h - wave.top, color,
                            wave.amplitude, wave.wavelength, wave.thickness, y + wave.center, span);
                    }
                }
                UnderlineStyle::Dotted | UnderlineStyle::Dashed => {
                    mark(text, line_y, line_h, 2 * margin);
                    let on = if style == UnderlineStyle::Dotted { 1 } else { 4 } * line_h as usize;
                    let blocked = |x: usize| ink[x.saturating_sub(margin)..(x + margin + 1).min(ink.len())].contains(&true);
                    for start in (0..ink.len()).step_by(on + 2 * line_h as usize) {
                        // Shorten dashes next to a glyph.
                        let stop = (start + on).min(ink.len());
                        let Some(first) = (start..stop).find(|&x| !blocked(x)) else { continue };
                        let end = (first..stop).find(|&x| blocked(x)).unwrap_or(stop);
                        text.push_rect(x + first as f32, line_y, (end - first) as f32, line_h, color, atlas);
                    }
                }
            }
        }
    }

    /// Send everything to the GPU, with the images below and above the text
    fn flush(&mut self, scene: &Scene, tiles: Vec<PlaceholderTile>) {
        let gl = self.gl;
        let (screen_w, screen_h) = self.frame.screen;
        let (rotation, display_w, display_h) = self.frame.display;
        // Include both partially visible rows but keep their ink inside
        // the terminal grid, even for a rotated or split display.
        let r = scene.pane.rect;
        let sliding = scene.shift > 0.0;
        let height = if sliding { r.height.min(scene.grid.rows() as f32 * scene.cell.1) } else { r.height };
        let clip = scene.exposed.map_or((r.x, r.y, r.width, height), |(top, height)| (r.x, top, r.width, height));
        let clip_to = |clip| gpu::fbo::scissor_logical(gl, clip, rotation, display_w, display_h);
        // Text may reach out of the grid as far as a partial redraw erases.
        let area = ink_area(r, self.frame.split, screen_w, screen_h);
        let text_clip = if sliding { (area.x, clip.1, area.width, clip.3) } else { (area.x, area.y, area.width, area.height) };
        let clipped = sliding || self.frame.split;
        // SAFETY: the caller owns the current GL context.
        let unclip = || unsafe { gl.disable(glow::SCISSOR_TEST) };
        if clipped { clip_to(text_clip); }

        // Kitty stacks placements by z. Lower image IDs come first at equal z.
        let editing = self.frame.edit.is_some();
        let placements = scene.term.placements_by_z()
            .filter(|p| !editing && self.frame.video.is_none() && !p.is_virtual);
        // Images stay inside the pane. Edit reuse already has a scissor.
        let flush_images = |images: &mut gpu::ImageRenderer| {
            if !images.retain_visible(clip) { return; }
            if !editing { clip_to(clip); }
            images.flush(gl, screen_w, screen_h, &scene.term.images);
            if clipped { clip_to(text_clip); } else if !editing { unclip(); }
        };
        self.images.begin();
        for placement in placements.clone().filter(|p| p.z < 0) { scene.image(placement, self.images); }
        flush_images(self.images);

        let Ink { text, glyphs, emoji, emoji_atlas, .. } = &mut self.ink;
        glyphs.upload_if_dirty(gl);
        if let Some(region) = self.frame.video.filter(|region| region.layout == Layout::Below) {
            // Match the GL underlay pass. Clear before the foreground, so
            // text, including overhanging glyphs, survives the cutout.
            video::cutout(gl, region, display_h);
            text.flush_over_video(gl, glyphs, screen_w, screen_h);
        } else {
            text.flush(gl, glyphs, screen_w, screen_h);
        }
        // Text quads carry opaque cell backgrounds, so waves go on top.
        self.curly.flush(gl, screen_w, screen_h);
        self.startup.mark("text_drawn");
        emoji_atlas.upload_if_dirty(gl);
        emoji.flush(gl, emoji_atlas, screen_w, screen_h);

        self.images.begin();
        for tile in tiles { self.images.draw_uv(tile.key, tile.rect, tile.uv, None); }
        for placement in placements.filter(|p| p.z >= 0) { scene.image(placement, self.images); }
        flush_images(self.images);
        if clipped { unclip(); }
    }
}

impl Ink<'_> {
    /// Symbols drawn to the pixel: a font leaves visible seams between them
    fn drawn_symbol(&mut self, paint: &CellPaint, transition: bool, cell_h: f32) -> bool {
        let &CellPaint { x, y, width, fg, bg, lcd_mix, .. } = paint;
        let ch = paint.ch;
        // Uses the final cell background for antialiased corners.
        if ('─'..='╿').contains(&ch) && draw_box_drawing(ch, x, y, width, cell_h, fg, bg, self.glyphs, self.text) {
            return true;
        }
        if !transition { return false; }
        // The background pass left these cells out.
        let (cp, rect) = (ch as u32, [x, y, width, cell_h]);
        if constants::is_powerline(cp) || constants::is_block_element(cp) {
            self.text.push_rect(x, y, width, cell_h, [bg[0], bg[1], bg[2], 1.0], self.glyphs);
        }
        if drawing::blocks::is_rects(cp) {
            draw_block_element(cp, rect, fg, bg, self.glyphs, self.text);
        } else if let Some(shape) = drawing::cell_mask::Shape::for_char(ch) {
            self.text.push_cell_mask(shape, rect, fg, bg, self.glyphs);
        } else {
            self.glyphs.ensure_glyph(ch);
            let baseline = round_px(y + self.glyphs.ascent);
            self.text.push_text_with_bg_lcd(&paint.cell.grapheme, x, baseline, fg, bg, lcd_mix, self.glyphs);
        }
        true
    }

    /// An emoji, fitted into its cells: one when it could not be widened
    fn color_emoji(&mut self, scene: &Scene, paint: &CellPaint, prepared: &mut Prepared) -> bool {
        if !uses_emoji_font(paint.cell) || !self.emoji_atlas.is_available() { return false; }
        let cell_h = scene.cell.1;
        let size = cell_h.min(paint.width);
        // The whole grapheme, for flags and ZWJ sequences
        let info = self.emoji_atlas.ensure_grapheme(&paint.cell.grapheme, cell_h as u32);
        if let Some(info) = &info {
            self.emoji.push_emoji(paint.x + (paint.width - size) / 2.0, paint.y + (cell_h - size) / 2.0, size, size,
                info.uv_x, info.uv_y, info.uv_w, info.uv_h);
        }
        let drawn = info.is_some();
        if self.emoji_atlas.take_missed() && !std::mem::replace(&mut prepared.emoji, true) {
            self.emoji_atlas.prepare(scene.cells_from(paint.row).filter(|cell| uses_emoji_font(cell))
                .map(|cell| &cell.grapheme[..]), cell_h as u32);
        }
        drawn
    }

    /// Letters of one style without the checks for each cell. Returns the
    /// column where the style changes or something else needs to be drawn.
    fn run(&mut self, scene: &Scene, run: &TextRun, shaped: Option<&[Option<ShapedGlyph>]>,
           ligature_end: &mut usize, prepared: &mut Prepared) -> usize {
        let &TextRun { row, col, cells, y, fg, bg, lcd_mix } = run;
        let first = &cells[col];
        let style = cell_font_style(first.attrs);
        let by_char = style == FontStyle::Regular && !self.glyphs.is_subpixel_positioning_enabled();
        let baseline = round_px(y + self.glyphs.ascent);
        for (col, cell) in cells.iter().enumerate().skip(col) {
            if cell.attrs != first.attrs || cell.fg != first.fg || cell.bg != first.bg { return col; }
            if cell.width == 0 || cell.is_space() || col < *ligature_end { continue; }
            let ch = cell.ch();
            if !is_letter(ch) || cell.grapheme.len() != ch.len_utf8() { return col; }
            let info = match shaped.and_then(|glyphs| glyphs[col]).filter(|glyph| glyph.glyph_id != 0) {
                Some(glyph) => self.glyphs.resolve_glyph_id(glyph.key(style)).map(|info| {
                    *ligature_end = col + glyph.cell_span as usize;
                    glyph.placed(info)
                }),
                None if by_char && ch != '_' => self.glyphs.resolve_glyph(ch),
                None => None,
            };
            let Some(info) = info else { return col };
            self.text.push_glyph_with_info(&info, scene.left + col as f32 * scene.cell.0, baseline, fg, bg, lcd_mix);
            self.prepare_missed(scene, row, prepared);
        }
        cells.len()
    }

    /// After the first missing glyph, get those of the remaining rows too.
    fn prepare_missed(&mut self, scene: &Scene, row: usize, prepared: &mut Prepared) {
        if self.glyphs.take_missed() && !std::mem::replace(&mut prepared.glyphs, true) {
            self.glyphs.prepare(scene.cells_from(row).filter(|cell| cell_font_style(cell.attrs) == FontStyle::Regular)
                .map(|cell| cell.ch()));
        }
    }

    /// Text from a font. Returns whether its ink may need to be fitted.
    fn letter(&mut self, scene: &Scene, highlights: &Highlights, paint: &CellPaint, shaped: Option<ShapedGlyph>,
              ligature_end: &mut usize, prepared: &mut Prepared) -> bool {
        let &CellPaint { cell, ch, row, col, x, fg, bg, lcd_mix, letter, .. } = paint;
        let baseline = round_px(paint.y + self.glyphs.ascent);
        if !letter {
            if let Some(bar) = progress_bar(cell, self.glyphs) {
                self.text.push_glyph_with_info(&bar, x, baseline, fg, bg, lcd_mix);
                return false;
            }
        }
        let style = if letter { cell_font_style(cell.attrs) } else { rendered_style(cell, self.glyphs) };
        if !letter && is_narrow_icon(cell, style) {
            let edge = |start: usize, end: usize| start == col + 1 || end == col + 1;
            // Keep a run of symbols such as ①②③ at one size.
            let spare = col + 1 < scene.grid.cols()
                && !(col > 0 && is_narrow_icon(scene.term.display_cell(row, col - 1), style))
                && icon_has_space(cell, scene.term.display_cell(row, col + 1))
                && !highlights.selection.is_some_and(|(start, end)| edge(start, end))
                && !highlights.matches.iter().any(|&(start, end, _)| edge(start, end));
            let icon = if spare { self.glyphs.wide_icon(ch) } else { self.glyphs.fitted_icon(ch) };
            if let Some(icon) = icon {
                self.text.push_glyph_with_info(&icon, x, baseline, fg, bg, lcd_mix);
                return false;
            }
        }

        if self.shaped(paint, style, baseline, shaped, ligature_end) {
        } else if style == FontStyle::Regular && cell.grapheme.len() == ch.len_utf8()
            && ch != '_' && !self.glyphs.is_subpixel_positioning_enabled()
        {
            if let Some(glyph) = self.glyphs.resolve_glyph(ch) {
                self.text.push_glyph_with_info(&glyph, x, baseline, fg, bg, lcd_mix);
            }
        } else {
            for ch in cell.grapheme.chars().filter(|&ch| !font::lcd_atlas::is_selector(ch)) {
                self.glyphs.ensure_glyph_styled(ch, style, x.fract());
            }
            if matches!(style, FontStyle::Regular) {
                self.text.push_text_with_bg_lcd(&cell.grapheme, x, baseline, fg, bg, lcd_mix, self.glyphs);
            } else {
                self.text.push_text_with_bg_lcd_styled(&cell.grapheme, x, baseline, fg, bg, lcd_mix, style, self.glyphs);
            }
        }
        self.prepare_missed(scene, row, prepared);
        true
    }

    /// Glyphs placed by the shaper, for ligatures and combining marks
    fn shaped(&mut self, paint: &CellPaint, style: FontStyle, baseline: f32, shaped: Option<ShapedGlyph>,
              ligature_end: &mut usize) -> bool {
        let &CellPaint { cell, ch, col, x, fg, bg, lcd_mix, .. } = paint;
        if cell.grapheme.len() > ch.len_utf8() {
            let Some(glyphs) = self.glyphs.resolve_cluster(&cell.grapheme, style, self.font) else { return false };
            for glyph in glyphs { self.text.push_glyph_with_info(glyph, x, baseline, fg, bg, lcd_mix); }
            return true;
        }
        let Some(glyph) = shaped.filter(|glyph| glyph.glyph_id != 0) else { return false };
        let Some(info) = self.glyphs.resolve_glyph_id(glyph.key(style)) else { return false };
        self.text.push_glyph_with_info(&glyph.placed(info), x, baseline, fg, bg, lcd_mix);
        *ligature_end = col + glyph.cell_span as usize;
        true
    }
}

impl Scene<'_> {
    fn image(&self, placement: &ImagePlacement, images: &mut gpu::ImageRenderer) {
        if self.term.images.get(placement.id).is_none() { return; }
        let Some(row) = self.image_row(placement) else { return };
        let (cell_w, cell_h) = self.cell;
        let (offset, width, height, uv) = placement.visible_region(cell_w, cell_h);
        let x = self.left + placement.col as f32 * cell_w + placement.offset_x as f32;
        let y = if placement.screen_fixed { self.view_top } else { self.top } + row as f32 * cell_h + offset;
        images.draw_uv(gpu::image_key(self.pane.id.0, placement.id), [x, y, width, height], uv, Some(placement.source_rect()));
    }

    /// The part of an image that a Unicode placeholder (U+10EEEE) stands for
    fn placeholder(&self, cell: PlaceholderCell, (x, y): (f32, f32), tiles: &mut Vec<PlaceholderTile>) {
        let (image_id, placement_id) = (cell.image_id(), cell.placement_id());
        let Some(image) = self.term.images.get(image_id).filter(|_| image_id > 0) else { return };
        let Some(p) = self.grid.image_placements.iter().find(|p| {
            p.id == image_id && p.is_virtual && (placement_id == 0 || p.placement_id == placement_id)
        }) else { return };
        let Some(([dx, dy, w, h], [u0, v0, u1, v1])) = placeholder_tile((image.width, image.height),
            (p.width_cells as u32, p.height_cells as u32), (cell.row, cell.col), self.cell) else { return };
        image.placeholder_visible.set(true);
        PlaceholderTile {
            key: gpu::image_key(self.pane.id.0, image_id), placement: p.placement_id,
            rect: [x + dx, y + dy, w, h], uv: (u0, v0, u1, v1),
        }.append_to(tiles);
    }
}

/// Merge adjacent cells while collecting them, before the above-text pass.
#[derive(Clone, Copy)]
struct PlaceholderTile {
    key: u64,
    placement: u32,
    rect: [f32; 4],
    uv: (f32, f32, f32, f32),
}

impl PlaceholderTile {
    fn append_to(self, tiles: &mut Vec<Self>) {
        if let Some(last) = tiles.last_mut() {
            let [x, y, w, h] = self.rect;
            let [rx, ry, rw, rh] = last.rect;
            let (u0, v0, u1, v1) = self.uv;
            if last.key == self.key && last.placement == self.placement
                && (ry - y).abs() < 0.01 && (rh - h).abs() < 0.01
                && (rx + rw - x).abs() < 0.01
                && (last.uv.2 - u0).abs() < 1e-6
                && (last.uv.1 - v0).abs() < 1e-6 && (last.uv.3 - v1).abs() < 1e-6
            {
                last.rect[2] += w;
                last.uv.2 = u1;
                return;
            }
        }
        tiles.push(self);
    }
}

#[test]
fn placeholder_merge_requires_contiguous_pixels_and_texture_coordinates() {
    let first = PlaceholderTile { key: 1, placement: 3, rect: [0., 0., 8., 16.], uv: (0., 0., 0.25, 1.) };
    let next = PlaceholderTile { rect: [8., 0., 8., 16.], uv: (0.25, 0., 0.5, 1.), ..first };
    for separate in [
        PlaceholderTile { key: 2, ..next },
        PlaceholderTile { placement: 4, ..next },
        PlaceholderTile { rect: [16., 0., 8., 16.], ..next },
        PlaceholderTile { uv: (0.5, 0., 0.75, 1.), ..next },
    ] {
        let mut tiles = vec![first];
        separate.append_to(&mut tiles);
        assert_eq!(tiles.len(), 2);
    }
    let mut tiles = vec![first];
    next.append_to(&mut tiles);
    assert_eq!(tiles.len(), 1);
    assert_eq!(tiles[0].rect, [0., 0., 16., 16.]);
    assert_eq!(tiles[0].uv, (0., 0., 0.5, 1.));
}
