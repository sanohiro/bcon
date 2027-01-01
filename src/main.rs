//! bcon - GPU-accelerated terminal for Linux console
//!
//! # Architecture
//!
//! ```text
//! ┌──────────────────────────────────────────┐
//! │              Event Loop                  │
//! ├──────────────────────────────────────────┤
//! │  Input (evdev)  →  Terminal (VT/PTY)    │
//! │                          ↓               │
//! │              GPU Renderer (OpenGL ES)    │
//! │                          ↓               │
//! │              DRM/KMS Output              │
//! └──────────────────────────────────────────┘
//! ```

mod config;
mod constants;
mod drawing;
mod drm;
mod font;
mod gpu;
mod hints;
mod history_file;
#[cfg(test)]
mod gpu_bench;
mod input;
mod latency;
#[cfg(target_arch = "aarch64")]
mod neon;
mod pane;
mod session;
mod terminal;
mod screenshot;
mod utils;
use utils::background::Background;

use anyhow::{anyhow, Context, Result};
use drm::profiles::DisplayStartup;
use glow::HasContext;
use log::{info, trace, warn};
use std::time::{Duration, Instant};

#[cfg(all(target_os = "linux", feature = "seatd"))]
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackendMode {
    Auto,
    Seatd,
    Vt,
}

fn backend_mode_from_str(s: &str) -> Option<BackendMode> {
    match s.trim().to_lowercase().as_str() {
        "auto" => Some(BackendMode::Auto),
        "seatd" => Some(BackendMode::Seatd),
        "vt" | "vt_process" | "vt-process" => Some(BackendMode::Vt),
        _ => {
            warn!("Unknown backend {s:?}, using auto");
            None
        }
    }
}

fn parse_backend_mode(args: &[String]) -> Option<BackendMode> {
    // Support: --backend=auto|seatd|vt
    for arg in args {
        if let Some(value) = arg.strip_prefix("--backend=") {
            return backend_mode_from_str(value);
        }
    }
    // Environment fallback
    if let Ok(env) = std::env::var("BCON_BACKEND") {
        return backend_mode_from_str(&env);
    }
    None
}

fn read_pollfd(fd: i32) -> libc::pollfd {
    libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }
}

fn poll_terminals(fds: &mut Vec<libc::pollfd>, tabs: &pane::tab::TabManager, preserve_frames: bool) {
    for (index, tab) in tabs.tabs.iter().enumerate() {
        for pane in tab.panes.values() {
            if let Some(fd) = pane.terminal.session_poll() {
                fds.push(fd);
            }
            let mut fd = read_pollfd(pane.terminal.output_fd());
            let master = pane.terminal.pty_fd();
            if fd.fd != master { fd.events |= libc::POLLRDHUP; }
            if pane.terminal.file_pending() || (preserve_frames && tabs.awaiting_present(index, pane)) {
                fd.events = 0;
            }
            if pane.terminal.wants_write() {
                if fd.fd == master {
                    fd.events |= libc::POLLOUT;
                } else {
                    fds.push(libc::pollfd { fd: master, events: libc::POLLOUT, revents: 0 });
                }
            }
            if fd.events != 0 { fds.push(fd); }
        }
    }
}

fn refresh_period(display: &drm::DisplayConfig) -> Duration {
    // Some virtual modes report 0.
    let hz = match display.mode.vrefresh() { 0 => 60, hz => hz };
    Duration::from_micros(1_000_000 / u64::from(hz))
}

fn wait_for_activity(fds: &mut [libc::pollfd], deadline: Instant) {
    wait_unless_live(fds, deadline, |_| false);
}

/// Wait for any descriptor, including the PTYs from `poll_terminals`. A
/// finished pane ends the wait so it can be reaped.
fn wait_for_terminals(fds: &mut [libc::pollfd], deadline: Instant, tabs: &pane::tab::TabManager) {
    wait_unless_live(fds, deadline, |fd| {
        tabs.tabs.iter().flat_map(|tab| tab.panes.values()).any(|pane| {
            (pane.terminal.output_fd() == fd || pane.terminal.pty_fd() == fd) && !pane.terminal.finished()
        })
    });
}

/// Only suppress repeated hangups from a PTY whose child is still running.
fn wait_unless_live(fds: &mut [libc::pollfd], deadline: Instant, live_pty: impl Fn(i32) -> bool) {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return;
        }
        // The owners of all descriptors live on this thread throughout the wait.
        #[cfg(target_os = "linux")]
        let ready = unsafe {
            let timeout = libc::timespec {
                tv_sec: remaining.as_secs() as _,
                tv_nsec: remaining.subsec_nanos() as _,
            };
            libc::ppoll(fds.as_mut_ptr(), fds.len() as _, &timeout, std::ptr::null())
        };
        #[cfg(not(target_os = "linux"))]
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, remaining.as_micros().div_ceil(1000) as i32) };
        if ready <= 0
            || fds.iter().any(|p| {
                if p.revents & libc::POLLRDHUP != 0 { return true; }
                if p.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) == 0 {
                    return p.revents & (libc::POLLIN | libc::POLLOUT) != 0;
                }
                // A closing PTY can report readable final output together with HUP.
                p.revents & libc::POLLIN != 0 && terminal::pty::fd_has_unread_bytes(p.fd)
            })
        {
            return;
        }
        if fds.iter().any(|p| p.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 && !live_pty(p.fd)) {
            return;
        }
        // A background PTY with no slave can report HUP on every poll. Ignore
        // it for this wait so it cannot spin the loop or mask fresh input.
        for p in fds.iter_mut().filter(|p| p.revents != 0) {
            p.fd = -1;
        }
    }
}

#[test]
fn requires_pty_hangup_ends_the_wait_only_after_the_child_exits() {
    use std::os::fd::{AsRawFd, FromRawFd};
    // Put a master without a slave behind the pane, as if its running child
    // had closed the terminal. Keep the original so the child gets no SIGHUP.
    let term = terminal::Terminal::new(20, 5).unwrap();
    let fd = term.pty_fd();
    let hung = nix::pty::openpty(None, None).unwrap();
    drop(hung.slave);
    // SAFETY: `fd` stays open and owned by the pane. The copy is owned here.
    let _original = unsafe {
        let copy = libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0);
        assert!(copy >= 0 && libc::dup2(hung.master.as_raw_fd(), fd) == fd);
        std::os::fd::OwnedFd::from_raw_fd(copy)
    };
    let tabs = pane::tab::TabManager::new(term, pane::PaneRect { x: 0., y: 0., width: 160., height: 80. });
    let wait = Duration::from_millis(60);
    let start = Instant::now();
    wait_for_terminals(&mut [read_pollfd(fd)], start + wait, &tabs);
    assert!(start.elapsed() >= wait);
    let start = Instant::now();
    wait_for_activity(&mut [read_pollfd(fd)], start + Duration::from_secs(5));
    assert!(start.elapsed() < Duration::from_secs(1));
}

// A broken login child can keep exiting while the renderer stays healthy.
// Only consecutive, short-lived failures count toward service recovery.
fn login_failures(previous: u8, failed: bool, lifetime: Duration) -> u8 {
    if failed && lifetime < Duration::from_secs(2) { previous.saturating_add(1) } else { 0 }
}

#[test]
fn successful_or_long_lived_logins_break_the_failure_streak() {
    let short = Duration::from_millis(100);
    assert_eq!(login_failures(4, true, short), 5);
    assert_eq!(login_failures(4, false, short), 0);
    assert_eq!(login_failures(4, true, Duration::from_secs(2)), 0);
}

fn has_user_session() -> bool {
    std::env::var("XDG_SESSION_ID").is_ok() || std::env::var("DBUS_SESSION_BUS_ADDRESS").is_ok()
}

// Import constants from the dedicated module
use constants::{
    rgb, ALPHA_THRESHOLD,
    BELL_FLASH_DURATION_MS, CURSOR_BLINK_INTERVAL_MS, ECHO_GRACE_MS,
    LINE_THICKNESS_SCALE, MAX_FONT_SIZE, MIN_FONT_SIZE,
    PROGRESS_DEFAULT, PROGRESS_ERROR, PROGRESS_SUCCESS, PROGRESS_WARNING,
    UI_CANDIDATE_BG, UI_CANDIDATE_SEL, UI_COPY_MODE_BG, UI_CORNER_RADIUS, UI_DIVIDER_COLOR,
    UI_HEADER_BG, UI_HIGHLIGHT_RADIUS, UI_PANEL_BG, UI_PROGRESS_BG, UI_SHADOW_COLOR,
    UI_SHADOW_OFFSET, UI_TAB_ACTIVE_BG, UI_TAB_BAR_BG, UI_TAB_INDICATOR, UI_TOAST_BG,
    UI_TOAST_ERROR_BG, XKB_MOD_ALT, XKB_MOD_CONTROL, XKB_MOD_SHIFT,
};

// ============================================================================
// Graphics Helper Functions
// ============================================================================

/// sRGB to linear conversion (same calculation as shader)
#[allow(dead_code)]
fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear value of a color channel. Terminal colors are 8-bit levels, so
/// only blended colors need the power function.
fn srgb_level(c: f32) -> f32 {
    static LEVELS: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    let level = (c * 255.0).round() as u8;
    if f32::from(level) / 255.0 != c { return srgb_to_linear(c); }
    LEVELS.get_or_init(|| std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)))[usize::from(level)]
}

/// Linear to sRGB conversion (same calculation as shader)
#[allow(dead_code)]
fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Check if character is a Powerline, block, or rounded corner transition glyph
/// These glyphs create visual transitions between background colors
#[inline]
fn is_transition_char(ch: char) -> bool {
    constants::is_transition_char(ch as u32)
}

// Pass 1 must paint the background when Pass 2 skips the foreground.
fn ink_visible(attrs: terminal::grid::CellAttrs, blink_visible: bool) -> bool {
    use terminal::grid::CellAttrs;
    !attrs.contains(CellAttrs::HIDDEN) && (blink_visible || !attrs.contains(CellAttrs::BLINK))
}

fn cell_font_style(attrs: terminal::grid::CellAttrs) -> font::lcd_atlas::FontStyle {
    use font::lcd_atlas::FontStyle;
    use terminal::grid::CellAttrs;
    match (attrs.contains(CellAttrs::BOLD), attrs.contains(CellAttrs::ITALIC)) {
        (true, true) => FontStyle::BoldItalic,
        (true, false) => FontStyle::Bold,
        (false, true) => FontStyle::Italic,
        (false, false) => FontStyle::Regular,
    }
}

/// Undercurl geometry relative to the cell top. The quad ends at the cell
/// bottom, so no ink leaves the row and partial repaints erase the wave.
struct CurlyWave { top: f32, center: f32, amplitude: f32, wavelength: f32, thickness: f32 }

impl CurlyWave {
    fn new(cell_w: f32, cell_h: f32, ascent: f32) -> Self {
        let desc = (cell_h - ascent).max(2.0);
        let amplitude = (desc * 0.3).clamp(1.0, 3.0);
        let thickness = (desc * 0.12).clamp(1.0, 1.5);
        let half = amplitude + thickness * 0.5 + 0.5;
        Self { top: cell_h - 2.0 * half, center: cell_h - half, amplitude, thickness,
               wavelength: (cell_w * 1.3).max(6.0) }
    }
}

/// Thickness of underlines and strikethrough. One pixel at common sizes,
/// growing with large and high density text.
fn decoration_height(cell_h: f32) -> f32 {
    (cell_h * 0.05).round().max(1.0)
}

/// Parts of a line outside the marked glyph columns and a margin around them.
/// Leave out pieces up to `sliver` wide, such as the inside of a descender.
fn clear_spans(ink: &[bool], margin: usize, sliver: usize) -> impl Iterator<Item = (f32, f32)> + '_ {
    let mut next = 0;
    std::iter::from_fn(move || loop {
        let start = next;
        if start >= ink.len() { return None; }
        let hit = ink[start..].iter().position(|&i| i).map(|i| start + i);
        let end = hit.map_or(ink.len(), |hit| hit.saturating_sub(margin).max(start));
        next = hit.map_or(ink.len(), |hit| {
            hit + ink[hit..].iter().take_while(|&&i| i).count() + margin
        });
        if end - start > sliver || (start == 0 && end == ink.len()) {
            return Some((start as f32, end as f32));
        }
    })
}

/// A short run can consist of nothing but descenders. Its line may carry a
/// diagnostic, so draw it across them instead of dropping it.
fn keep_line(ink: &mut [bool], margin: usize, sliver: usize) {
    if clear_spans(ink, margin, sliver).next().is_none() {
        ink.fill(false);
    }
}

#[test]
fn underlines_leave_room_around_descenders() {
    let spans = |ink: &str, margin| {
        clear_spans(&ink.bytes().map(|b| b == b'#').collect::<Vec<_>>(), margin, 2 * margin).collect::<Vec<_>>()
    };
    assert_eq!(spans("..", 1), [(0., 2.)]);
    assert_eq!(spans("....#.....", 1), [(0., 3.), (6., 10.)]);
    assert_eq!(spans(".....#..#.....", 1), [(0., 4.), (10., 14.)]);
    assert_eq!(spans("#........#", 2), []);
    assert_eq!(spans("#.........#", 2), [(3., 8.)]);
    assert_eq!(spans("###", 1), []);
    let mut ink = [false, true, true, true, false];
    keep_line(&mut ink, 1, 2);
    assert_eq!(ink, [false; 5]);
    let mut ink = [true, false, false, false, false, false];
    keep_line(&mut ink, 1, 2);
    assert!(ink[0]);
}

#[test]
fn decorations_scale_with_large_cells() {
    assert_eq!([16., 20., 28., 38., 60.].map(decoration_height), [1., 1., 1., 2., 3.]);
}

/// Faint text (SGR 2) moves a third of the way to its background, so it stays
/// weaker than normal text on light themes too. Halfway was hard to read on black.
fn faint(fg: [f32; 4], bg: [f32; 4]) -> [f32; 4] {
    let mix = |i: usize| (2. * fg[i] + bg[i]) / 3.;
    [mix(0), mix(1), mix(2), fg[3]]
}

#[test]
fn faint_text_loses_contrast_on_dark_and_light_backgrounds() {
    let (black, white) = ([0., 0., 0., 1.], [1.; 4]);
    assert_eq!(faint(white, black), [2. / 3., 2. / 3., 2. / 3., 1.]);
    assert_eq!(faint(black, white), [1. / 3., 1. / 3., 1. / 3., 1.]);
}

struct BlockText {
    row: usize,
    cursor: usize,
    x: f32,
    y: f32,
    baseline: f32,
    width: f32,
    fg: [f32; 4],
    bg: [f32; 3],
    blink_visible: bool,
}

fn draw_block_text(
    renderer: &mut gpu::LcdTextRendererInstanced,
    atlas: &mut font::LcdGlyphAtlas,
    grid: &terminal::grid::Grid,
    shaped: Option<&[Option<font::shaper::ShapedGlyph>]>,
    font_data: Option<&font::fontconfig::FontData>,
    block: BlockText,
) {
    let BlockText { row, cursor, x, y, baseline, width, fg, bg, blink_visible } = block;
    use terminal::grid::CellAttrs;
    // Shaping stops at spaces. Include immediate neighbors for italic
    // overhangs even when the cursor itself is on a space.
    let mut first = cursor.saturating_sub(1);
    let mut end = (cursor + 2).min(grid.cols());
    while shaped.is_some() && first > 0 && grid.cell(row, first).ch() != ' ' {
        first -= 1;
    }
    while shaped.is_some() && end < grid.cols() && grid.cell(row, end - 1).ch() != ' ' {
        end += 1;
    }
    let mut skip = first;
    for col in first..end {
        let cell = grid.cell(row, col);
        if col < skip || cell.width == 0 || cell.grapheme == " "
            || !ink_visible(cell.attrs, blink_visible)
            || (col != cursor && cell.attrs.contains(CellAttrs::IS_EMOJI))
        {
            continue;
        }
        let origin = x + (col as f32 - cursor as f32) * atlas.cell_width;
        let start = renderer.instance_count();
        let cell_w = atlas.cell_width;
        let fit = |renderer: &mut gpu::LcdTextRendererInstanced| {
            if cell.attrs.contains(CellAttrs::SIZED_TEXT) {
                renderer.fit_text_width(start, origin, cell_w * cell.width as f32);
            }
        };
        // The text pass draws these without a font glyph.
        if let Some(shape) = drawing::cell_mask::Shape::for_char(cell.ch()) {
            if col == cursor {
                renderer.push_cell_mask(shape, [x, y, width, atlas.cell_height], fg, bg, atlas);
            }
            continue;
        }
        if constants::is_block_element(cell.ch() as u32) {
            if col == cursor {
                draw_block_element(cell.ch() as u32, [x, y, width, atlas.cell_height], fg, bg, atlas, renderer);
            }
            continue;
        }
        if col == cursor && ('─'..='╿').contains(&cell.ch())
            && draw_box_drawing(cell.ch(), x, y, width, atlas.cell_height, fg, bg, atlas, renderer)
        {
            continue;
        }
        if let Some(bar) = progress_bar(cell, atlas) {
            if col == cursor {
                renderer.push_glyph_with_info(&bar, origin, baseline, fg, bg, 1.0);
            }
            continue;
        }
        let style = rendered_style(cell, atlas);
        if is_narrow_icon(cell, style) {
            let spare = col + 1 < grid.cols() && icon_has_space(cell, grid.cell(row, col + 1))
                && !(col > 0 && is_narrow_icon(grid.cell(row, col - 1), style));
            if let Some(icon) = if spare { atlas.wide_icon(cell.ch()) } else { atlas.fitted_icon(cell.ch()) } {
                renderer.push_glyph_with_info(&icon, origin, baseline, fg, bg, 1.0);
                continue;
            }
        }
        if col.abs_diff(cursor) <= 1 && cell.grapheme.len() > cell.ch().len_utf8() {
            // A later pane may have evicted the layout. Resolve neighboring
            // marks too, so their ink cannot move into the cursor column.
            if let Some(glyphs) = font_data.and_then(|data| atlas.resolve_cluster(&cell.grapheme, style, data)) {
                for glyph in glyphs {
                    renderer.push_glyph_with_info(glyph, origin, baseline, fg, bg, 1.0);
                }
                fit(renderer);
                continue;
            }
        }
        if let Some(sg) = shaped.and_then(|map| *map.get(col)?).filter(|g| g.glyph_id != 0) {
            let key = sg.key(style);
            if let Some(info) = atlas.get_glyph_by_id(&key) {
                let info = sg.placed(*info);
                let left = (origin + info.bearing_x).round();
                if left < x + width && left + info.width as f32 > x {
                    renderer.push_glyph_with_info(&info, origin, baseline, fg, bg, 1.0);
                }
                skip = col + sg.cell_span as usize;
                continue;
            }
        }
        if col.abs_diff(cursor) <= 1 {
            // Block elements and Powerline symbols have no cached glyph yet.
            for ch in cell.grapheme.chars().filter(|&ch| !font::lcd_atlas::is_selector(ch)) {
                atlas.ensure_glyph_styled(ch, style, origin.fract());
            }
            renderer.push_text_with_bg_lcd_styled(
                &cell.grapheme, origin, baseline, fg, bg, 1.0, style, atlas,
            );
            fit(renderer);
        }
    }
}

/// Shades mix the encoded colors, so the three steps look evenly spaced on
/// dark and light backgrounds. Linear light made ░ too bright on black.
fn draw_block_element(
    cp: u32, [x, y, w, h]: [f32; 4], fg: [f32; 4], bg: [f32; 3],
    atlas: &font::LcdGlyphAtlas, renderer: &mut gpu::LcdTextRendererInstanced,
) {
    drawing::blocks::rects(cp, w, h, |dx, dy, w, h, shade| {
        if shade == 1. {
            renderer.push_rect(x + dx, y + dy, w, h, fg, atlas);
        } else {
            let [r, g, b] = std::array::from_fn(|i| bg[i] + (fg[i] - bg[i]) * shade);
            renderer.push_rect_with_bg(x + dx, y + dy, w, h, [r, g, b, fg[3]], bg, atlas);
        }
    });
}

fn progress_bar(cell: &terminal::grid::Cell, atlas: &mut font::LcdGlyphAtlas) -> Option<font::lcd_atlas::GlyphInfo> {
    if !('\u{ee00}'..='\u{ee05}').contains(&cell.ch())
        || cell.width != 1 || cell.grapheme.len() != cell.ch().len_utf8()
    {
        return None;
    }
    atlas.progress_bar(cell.ch())
}

// Use the upright icon in both text passes. Bold and italic outlines can
// extend into an occupied neighbor even in a Mono Nerd Font.
fn rendered_style(cell: &terminal::grid::Cell, atlas: &mut font::LcdGlyphAtlas) -> font::lcd_atlas::FontStyle {
    use font::lcd_atlas::FontStyle;
    let style = cell_font_style(cell.attrs);
    if style != FontStyle::Regular && font::freetype::is_icon_pua(cell.ch())
        && is_narrow_icon(cell, FontStyle::Regular)
    {
        atlas.ensure_glyph(cell.ch());
        if atlas.get_glyph(cell.ch()).is_some_and(|g| g.nerd == font::freetype::NerdSymbol::Icon) {
            return FontStyle::Regular;
        }
    }
    style
}

fn is_narrow_icon(cell: &terminal::grid::Cell, style: font::lcd_atlas::FontStyle) -> bool {
    // Japanese fonts draw one-cell symbols such as ① and ※ two cells wide.
    let symbol = match cell.ch() as u32 {
        0x2500..=0x259f | 0x2800..=0x28ff => false,
        0x2000..=0x2bff => true,
        _ if font::freetype::is_icon_pua(cell.ch()) => style == font::lcd_atlas::FontStyle::Regular,
        _ => false,
    };
    symbol && cell.width == 1 && cell.grapheme.len() == cell.ch().len_utf8()
        && !is_transition_char(cell.ch())
}

/// Text-default pictographs outside the BMP are one cell wide and rarely in
/// text fonts, so they also try the emoji font, fitted into their cell.
fn uses_emoji_font(cell: &terminal::grid::Cell) -> bool {
    cell.attrs.contains(terminal::grid::CellAttrs::IS_EMOJI)
        || (cell.ch() as u32 >= 0x1F000 && font::emoji::is_emoji(cell.ch()))
}

// Private-use icons can have a one-cell advance and a two-cell outline.
// Only borrow space from a plain blank with the same background.
fn icon_has_space(cell: &terminal::grid::Cell, next: &terminal::grid::Cell) -> bool {
    next.width == 1 && next.grapheme == " " && next.bg == cell.bg
        && !cell.attrs.contains(terminal::grid::CellAttrs::INVERSE)
        && next.attrs.is_empty()
}

#[test]
fn icon_space_requires_an_undecorated_matching_blank() {
    use terminal::grid::{Cell, CellAttrs};
    let icon = Cell::empty();
    let mut next = Cell::empty();
    assert!(icon_has_space(&icon, &next));
    next.grapheme = "x".into();
    assert!(!icon_has_space(&icon, &next));
    next.grapheme = " ".into();
    next.attrs = CellAttrs::INVERSE;
    assert!(!icon_has_space(&icon, &next));
    next.attrs = CellAttrs::empty();
    next.width = 0;
    assert!(!icon_has_space(&icon, &next));
}

/// Draw box-drawing characters programmatically for pixel-perfect alignment.
/// Uses procedural rendering to ensure exact pixel alignment regardless of font.
fn draw_box_drawing(
    ch: char,
    x: f32,
    y: f32,
    cell_w: f32,
    cell_h: f32,
    fg: [f32; 4],
    bg: [f32; 3],
    atlas: &crate::font::lcd_atlas::LcdGlyphAtlas,
    tr: &mut crate::gpu::LcdTextRendererInstanced,
) -> bool {
    // Line thickness: proportional to cell height, clamped for visibility
    let t = (cell_h * LINE_THICKNESS_SCALE).clamp(1.0, 2.0).round();
    // Line centers - where the middle of the line stroke sits
    let line_cx = (x + (cell_w - t) * 0.5).round() + t * 0.5;
    let line_cy = (y + (cell_h - t) * 0.5).round() + t * 0.5;
    if matches!(ch, '╭' | '╮' | '╰' | '╯') {
        let sx = if matches!(ch, '╭' | '╰') { 1.0 } else { -1.0 };
        let sy = if matches!(ch, '╭' | '╮') { 1.0 } else { -1.0 };
        // Leave room for a straight join at the cell edge, even on odd grids.
        let radius = ((cell_w.min(cell_h) - 2.0) * 0.5).max(0.5);
        for row in 0..cell_h as i32 {
            let v = sy * (y + row as f32 + 0.5 - line_cy);
            if v < -t {
                continue;
            }
            draw_coverage_row(x, y + row as f32, cell_w as i32, fg, bg, atlas, tr, |col| {
                let u = sx * (x + col as f32 + 0.5 - line_cx);
                corner_coverage(u, v, radius, t)
            });
        }
        return true;
    }

    drawing::box_lines::draw(ch, cell_w, cell_h, atlas.cell_width, t, |dx, dy, w, h| {
        tr.push_rect(x + dx, y + dy, w, h, fg, atlas);
    })
}

fn draw_coverage_row(
    x: f32, y: f32, width: i32, fg: [f32; 4], bg: [f32; 3],
    atlas: &font::lcd_atlas::LcdGlyphAtlas, tr: &mut gpu::LcdTextRendererInstanced,
    coverage: impl Fn(i32) -> f32,
) {
    let mut start = 0;
    let mut alpha = coverage(0);
    for end in 1..=width {
        let next = if end < width { coverage(end) } else { 0.0 };
        if next != alpha {
            if alpha > ALPHA_THRESHOLD {
                let color = [fg[0], fg[1], fg[2], fg[3] * alpha];
                tr.push_rect_with_bg(x + start as f32, y, (end - start) as f32, 1.0, color, bg, atlas);
            }
            start = end;
            alpha = next;
        }
    }
}

// Measure distance to a quarter circle and its two tangent rays.
// Local axes point along the two arms of the corner.
fn corner_coverage(u: f32, v: f32, radius: f32, thickness: f32) -> f32 {
    let dx = (radius - u).max(0.0);
    let dy = (radius - v).max(0.0);
    let distance = ((dx * dx + dy * dy).sqrt() - radius).abs();
    (0.5 * thickness + 0.5 - distance).clamp(0.0, 1.0)
}

#[test]
fn rounded_corner_has_straight_joins_and_an_open_elbow() {
    for width in 7..=14 {
        for t in [1.0_f32, 2.0] {
            let w = width as f32;
            let center = ((w - t) * 0.5).round() + t * 0.5;
            let radius = (w - 2.0) * 0.5;
            // The geometric center can be partially covered on small cells.
            assert!(corner_coverage(0.0, 0.0, radius, t) < 0.5);
            assert_eq!(corner_coverage(-0.5, -0.5, radius, t), 0.0);
            for edge in [center - 0.5, w - center - 0.5] {
                for pixel in 0..width {
                    let d = pixel as f32 + 0.5 - center;
                    let expected = if d.abs() < t * 0.5 { 1.0 } else { 0.0 };
                    assert_eq!(corner_coverage(edge, d, radius, t), expected);
                    assert_eq!(corner_coverage(d, edge, radius, t), expected);
                }
            }
        }
    }
}

/// Compute pane-relative pixel coordinates for SGR-Pixels mode (1016).
/// Returns `Some((px, py))` when the mode is active, `None` otherwise.
fn sgr_pixel_coords(
    term: &terminal::Terminal,
    x: f64,
    y: f64,
    offset_x: f64,
    offset_y: f64,
) -> Option<(u32, u32)> {
    if term.mouse_sgr_pixels() {
        let px = (x - offset_x).max(0.0) as u32;
        let py = (y - offset_y).max(0.0) as u32;
        Some((px, py))
    } else {
        None
    }
}

/// Match the physical seat assigned by udev. Untagged devices belong to seat0.
fn on_seat(path: &str, seat: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::metadata(path) else { return false };
    let device = udev::Device::from_devnum(udev::DeviceType::Character, meta.rdev()).ok();
    device.as_ref().and_then(|d| d.property_value("ID_SEAT"))
        .unwrap_or_else(|| std::ffi::OsStr::new("seat0")) == seat
}

/// Prefer connected outputs on the same seat as the input devices.
fn find_drm_device(prefer_active: bool, seat: &str) -> Result<String> {
    let mut cards: Vec<_> = std::fs::read_dir("/dev/dri")?.flatten().filter_map(|entry| {
        entry.file_name().to_str()?.strip_prefix("card")?.parse::<u32>().ok()
    }).collect();
    cards.sort_unstable();
    let available: Vec<_> = cards.into_iter().map(|i| format!("/dev/dri/card{i}"))
        .filter(|path| on_seat(path, seat)).collect();
    if available.is_empty() {
        return Err(anyhow!("No DRM device found on {seat}"));
    }

    // If only one device exists, use it directly
    if available.len() == 1 {
        return Ok(available.into_iter().next().unwrap());
    }

    // Probe each device for connected connectors
    let mut usable = None;
    for path in &available {
        match drm::Device::open(path) {
            Ok(device) => {
                use drm::device::DisplayAvailability;
                match device.display_availability(prefer_active) {
                    Ok(DisplayAvailability::Ready) => {
                        info!("DRM auto-detect: selected {path} with a connected monitor");
                        return Ok(path.clone());
                    }
                    Ok(DisplayAvailability::Fallback) => {
                        usable.get_or_insert_with(|| path.clone());
                    }
                    Ok(DisplayAvailability::Missing) => info!("DRM auto-detect: no monitor on {path}"),
                    Err(e) => info!("DRM auto-detect: cannot probe {path}: {e}"),
                }
            }
            Err(e) => {
                info!("DRM auto-detect: {} failed to open ({}), skipping", path, e);
            }
        }
    }

    if let Some(path) = usable { return Ok(path); }

    // Fallback: return first available device (will fail later with a clear error)
    warn!(
        "DRM auto-detect: no device with connected connectors found, using {}",
        available[0]
    );
    Ok(available[0].clone())
}

/// Load font for testing: BCON_FONT env var -> ligature font -> system font
fn load_test_font() -> Result<Vec<u8>> {
    // Use environment variable if specified
    if let Ok(path) = std::env::var("BCON_FONT") {
        let data = std::fs::read(&path)
            .with_context(|| format!("Cannot read font specified by BCON_FONT: {}", path))?;
        eprintln!("Font: {} (BCON_FONT)", path);
        return Ok(data);
    }

    // Search for ligature-capable fonts first
    let ligature_fonts = [
        "/usr/share/fonts/truetype/firacode/FiraCode-Regular.ttf",
        "/usr/share/fonts/truetype/firacode/FiraCode-Retina.ttf",
        "/usr/share/fonts/opentype/firacode/FiraCode-Regular.otf",
        "/Library/Fonts/FiraCode-Regular.ttf",
        "/usr/share/fonts/JetBrainsMono-Regular.ttf",
        "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf",
    ];

    for path in &ligature_fonts {
        if let Ok(data) = std::fs::read(path) {
            eprintln!("Font: {} (ligature-capable)", path);
            return Ok(data);
        }
    }

    // Fallback: system font
    eprintln!("Ligature font not found - falling back to system font");
    font::atlas::load_system_font().map(|data| data.bytes.to_vec())
}

/// Return freed heap pages to the system without holding up input.
fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    let _ = std::thread::Builder::new().name("bcon-trim".into()).spawn(utils::priority::trim_heap);
}

/// Print help message
fn print_help() {
    println!(
        r#"bcon {} - GPU-accelerated terminal emulator for Linux console

USAGE:
    bcon [OPTIONS]

OPTIONS:
    -h, --help              Print this help message
    -V, --version           Print version information
    -t, --test              Test mode (verify build without DRM)
    --safe-mode             Keep the console mode and disable optional KMS planes
    --list-modes            List connected DRM outputs and modes, then exit
    --backend=MODE          Backend selection: auto | seatd | vt
    --check-config          Validate configuration without starting bcon
    --list-keybinds         List effective shortcut assignments
    --init-config[=ARG]     Generate config file (see below)
    -f, --force             Overwrite config file without confirmation
    --test-shaper           Test font shaping (debug mode)

CONFIG FILES:
    ~/.config/bcon/config.toml    User settings (the bundled service runs as root)
    /etc/bcon/config.toml         System settings

    User settings take priority over system settings, then built-in defaults.
    To try a separate file, set BCON_CONFIG to its path.

CONFIG INITIALIZATION:
    --init-config[=TARGET[,PRESET...]]
    TARGET is user (default), system, or a path starting with / or ~/.

    Presets:
      default      Standard shortcuts (Ctrl+Shift+C/V for copy and paste)
      vim          Scroll with Ctrl+Shift+U/D
      emacs        Scroll with Alt+Shift+V/N
      none         No shortcuts except those for monitors
      japanese     Enable Japanese input with Fcitx5 (alias: jp)

EXAMPLES:
    bcon                                     Start on a text console
    sudo bcon --init-config=system           Create the system config
    sudo bcon --init-config=system,vim,jp    Use Vim shortcuts and Japanese input
    bcon --init-config=user                  Create your user config
    bcon --init-config=user,vim --force      Replace your config without prompting
    bcon --init-config=~/test.toml,vim       Create a separate config
    BCON_CONFIG="$HOME/test.toml" bcon       Start with that file only

For more information, see: https://github.com/sanohiro/bcon
"#,
        env!("CARGO_PKG_VERSION")
    );
}

/// Shaper test mode: verify text shaping without GPU
fn test_shaper_mode() -> Result<()> {
    eprintln!("=== Text Shaper Test ===\n");

    // Use BCON_FONT env var or prioritize ligature fonts
    let font_data = load_test_font().context("Failed to load font")?;
    let font_main = rustybuzz::Face::from_slice(&font_data, 0).context("Invalid font")?;
    eprintln!("Font loaded");

    // Create shaper
    let mut shaper = match font::shaper::TextShaper::new(&font_data, 0) {
        Some(s) => s,
        None => {
            eprintln!("Failed to create shaper");
            return Ok(());
        }
    };
    eprintln!("Shaper initialized\n");

    // Test strings
    let test_strings = [
        "val == 0",
        "a != b",
        "fn -> bool",
        "x <= y",
        "a => b",
        "<=>",
        "hello world",
        "abc 日本語 xyz",
        "// comment",
        "www",
        "|> >>= <|>",
    ];

    let cols = 80;
    let rows = 1;
    let mut grid = terminal::grid::Grid::new(cols, rows);

    for test in &test_strings {
        // Clear grid
        grid.erase_in_display(2);
        grid.move_cursor_to(1, 1);

        // Write characters to grid
        for ch in test.chars() {
            grid.put_char(ch);
        }

        // Execute shaping
        let shaped = shaper.shape_line(&grid, 0);

        eprintln!("Input: \"{}\"", test);
        eprintln!("  Shaping result ({} glyphs):", shaped.iter().flatten().count());

        let mut has_ligature = false;
        let mut has_calt = false;
        for (col, slot) in shaped.iter().enumerate() {
            let Some(sg) = slot else { continue };
            let ch = grid.cell(0, col).ch();
            // Compare with default glyph ID (without shaping)
            let default_gid = font_main.glyph_index(ch).map_or(0, |id| id.0);
            let is_substituted =
                sg.glyph_id != 0 && default_gid != 0 && sg.glyph_id != default_gid;
            let is_merged = sg.cell_span > 1;

            let marker = if is_merged {
                has_ligature = true;
                " <- ligature (merged)"
            } else if is_substituted {
                has_calt = true;
                " <- calt substitution!"
            } else {
                ""
            };
            eprintln!(
                "    col={:<3} glyph_id={:<5} (default={:<5}) span={} ch='{}'{}",
                col, sg.glyph_id, default_gid, sg.cell_span, ch, marker
            );
        }
        if has_ligature || has_calt {
            let kind = if has_ligature && has_calt {
                "merged ligature + calt substitution"
            } else if has_ligature {
                "merged ligature"
            } else {
                "calt context substitution"
            };
            eprintln!("  => Shaping effect detected ({})", kind);
        } else {
            eprintln!("  (No shaping effect)");
        }
        eprintln!();
    }

    eprintln!("=== Test complete ===");
    Ok(())
}

fn rgb_f32((r, g, b): (u8, u8, u8)) -> [f32; 3] {
    [r, g, b].map(|c| f32::from(c) / 255.0)
}

fn configure_terminal(term: &mut terminal::Terminal, cfg: &config::Config, cell_w: f32, cell_h: f32) {
    term.set_cell_size(cell_w as u32, cell_h as u32);
    term.set_clipboard_path(&cfg.paths.clipboard_file);
    term.grid.set_ansi_palette(cfg.colors.to_palette());
    term.grid.default_colors = terminal::grid::DefaultColors::new(
        cfg.appearance.foreground_rgb(), cfg.appearance.background_rgb(), cfg.appearance.cursor_rgb(),
    );
    let (r, g, b) = cfg.appearance.selection_rgb();
    term.grid.default_colors.selection_bg = [r, g, b].map(|c| (c * 255.0).round() as u8).into();
    // A pane can stay idle indefinitely after a live palette change.
    term.refresh_indexed_images();
    term.grid.scroll_on_input = cfg.terminal.scroll_on_input;
    term.set_notifications_enabled(cfg.notifications.enabled);
    term.grid.report_commands = cfg.notifications.command_finish
        .then(|| Duration::from_secs(cfg.notifications.command_finish_after));
    term.allow_kitty_remote = cfg.security.allow_kitty_remote;
    term.allow_clipboard_read = cfg.security.allow_clipboard_read;
}

/// Setup and split a new terminal into the active tab
fn new_term_setup(
    cfg: &config::Config,
    tab_mgr: &mut pane::tab::TabManager,
    mut new_term: terminal::Terminal,
    direction: pane::Direction,
    share_clipboard: bool,
    available_rect: pane::PaneRect,
    cell_w: f32,
    cell_h: f32,
) {
    if share_clipboard {
        new_term.clipboard = tab_mgr.active_terminal().clipboard.clone();
    }
    configure_terminal(&mut new_term, cfg, cell_w, cell_h);
    tab_mgr.split(direction, new_term, available_rect);
    tab_mgr.resize_terminals_to_rects(cell_w, cell_h);
}

// Both startup and live reload build a complete binding set before installing it.
macro_rules! bindings {
    ($($action:ident),* $(,)?) => {
        struct Bindings {
            $($action: config::ParsedKeybinds,)*
            swap: [(pane::NavDirection, config::ParsedKeybinds); 4],
        }

        impl Bindings {
            /// Whether any action has this key
            fn matches(&self, key: &input::evdev::RawKeyEvent) -> bool {
                $(key.matches_binding(&self.$action))||* || self.swap.iter().any(|(_, keys)| key.matches_binding(keys))
            }

            fn new(keys: &config::KeybindConfig) -> Self {
                use config::ParsedKeybinds;
                use pane::NavDirection::*;
                // Exhaustive so new config actions cannot be silently omitted.
                // DisplayKeys handles hold durations and pending releases.
                let config::KeybindConfig {
                    $($action,)*
                    swap_left, swap_right, swap_up, swap_down,
                    display_next: _, display_restore: _, display_safe: _,
                } = keys;
                Self {
                    $($action: ParsedKeybinds::parse($action),)*
                    swap: [
                        (Left, ParsedKeybinds::parse(swap_left)),
                        (Right, ParsedKeybinds::parse(swap_right)),
                        (Up, ParsedKeybinds::parse(swap_up)),
                        (Down, ParsedKeybinds::parse(swap_down)),
                    ],
                }
            }
        }
    };
}

bindings! {
    copy, copy_last_output, copy_path, hints, paste, paste_single_line, screenshot, search,
    copy_mode, font_increase, font_decrease, font_reset, previous_prompt,
    next_prompt, scroll_up, scroll_down, select_left, select_right,
    select_up, select_down, select_home, select_end, reset_terminal,
    ime_toggle, notification_panel, notification_mute, split_right, split_down,
    detach_pane, join_tab_right, join_tab_down,
    close_pane, swap_pane, toggle_split_orientation, equalize_splits, clear_history, history_file, pane_left, pane_right, pane_up,
    pane_down, resize_left, resize_right, resize_up, resize_down,
    zoom_pane, new_tab, close_tab, next_tab, prev_tab, select_tab, rename_tab, toggle_last_tab, toggle_last_pane, move_tab_left, move_tab_right,
}

/// The keys of `[key_tables.NAME]`, which replace the others after a prefix
struct KeyTable {
    enter: config::ParsedKeybinds,
    once: bool,
    keys: Bindings,
    /// The plain arrows swap panes, so the pane navigation keys do too
    arrows_swap: bool,
    /// Shown while the table is active, in the order of the file
    help: Vec<String>,
}

impl KeyTable {
    fn load(cfg: &config::Config) -> Vec<Self> {
        cfg.key_tables.iter().filter_map(|(name, table)| {
            let keys = table.keybinds().ok()?;
            let entries = keys.entries();
            let help = table.actions().filter_map(|action| {
                let keys: Vec<_> = entries[action].iter().map(String::as_str).filter(|key| !key.is_empty()).collect();
                let digits = keys.len() > 2 && keys.iter().zip('1'..='9').filter(|(key, digit)| key.starts_with(*digit) && key.len() == 1).count() == keys.len();
                let keys = if digits { format!("1-{}", keys.len()) } else { keys.join("/") };
                (!keys.is_empty()).then(|| format!("{keys}:{}", action.replace('_', " ")))
            });
            Some(Self {
                enter: config::ParsedKeybinds::parse(&table.enter),
                once: table.once, keys: Bindings::new(&keys),
                arrows_swap: ["left", "right", "up", "down"].iter().all(|arrow|
                    entries[&format!("swap_{arrow}")].iter().any(|key| key.eq_ignore_ascii_case(arrow))),
                help: std::iter::once(format!("[{name}] Esc:exit")).chain(help).collect(),
            })
        }).collect()
    }

    /// Direction to swap panes for a key that the table itself does not list.
    fn swap_choice(&self, key: &input::evdev::RawKeyEvent, shortcuts: &Bindings) -> Option<pane::NavDirection> {
        (self.arrows_swap && !self.keys.matches(key) && !key.matches_binding(&self.enter))
            .then(|| shortcuts.swap_choice(key)).flatten()
    }

    /// Accept the keys of the table while the modifiers of the prefix are
    /// still held, so that a quick hand need not wait.
    fn forget_held_prefix(&self, key: &mut input::evdev::RawKeyEvent) {
        let held = self.enter.bindings.iter()
            .any(|enter| (enter.ctrl, enter.shift, enter.alt) == (key.mods_ctrl, key.mods_shift, key.mods_alt));
        if !held || key.matches_binding(&self.enter) || self.keys.matches(key)
            || input::evdev::check_vt_switch(key).is_some() { return; }
        let plain = input::evdev::RawKeyEvent { mods_ctrl: false, mods_shift: false, mods_alt: false, ..key.clone() };
        if self.keys.matches(&plain) { *key = plain; }
    }
}

#[test]
fn a_key_table_accepts_keys_while_the_prefix_is_held() {
    let tables = KeyTable::load(&config::Config::default());
    let press = |keycode, (mods_ctrl, mods_shift, mods_alt)| {
        let mut key = input::evdev::RawKeyEvent {
            alternate: None, keypad: None, num_lock: false, mods_super: false, repeat_chord_changed: false,
            keycode, action: input::KeyAction::Press, time_usec: 0, keysym: 0, xkb_state: 0, utf8: "".into(),
            is_press: true, mods_ctrl, mods_shift, mods_alt,
        };
        tables[0].forget_held_prefix(&mut key);
        (tables[0].keys.matches(&key), key.matches_binding(&tables[0].enter))
    };
    let held = (true, true, false);
    assert_eq!(press(19, (false, false, false)), (true, false));
    assert_eq!(press(19, held), (true, false), "r");
    assert_eq!(press(25, held), (false, true), "the prefix again, not p");
    assert_eq!(press(19, (true, false, false)), (false, false), "Ctrl+R");
    assert_eq!(press(16, held), (false, false), "q is not in the table");
    assert_eq!(press(6, held), (true, false), "5 selects a tab");
    assert!(tables[0].help.iter().any(|entry| entry == "1-9:select tab"));
}

/// `Ctrl+Shift+P` and a direction swap panes as in 1.x.
#[test]
fn the_built_in_key_table_keeps_the_directions_for_swapping() {
    use pane::NavDirection::*;
    use xkbcommon::xkb::keysyms;
    let table = &KeyTable::load(&config::Config::default())[0];
    let choice = |keys: &config::KeybindConfig, keycode, keysym, held| {
        let key = input::evdev::RawKeyEvent {
            alternate: None, keypad: None, num_lock: false, mods_super: false, repeat_chord_changed: false,
            keycode, action: input::KeyAction::Press, time_usec: 0, keysym, xkb_state: 0, utf8: "".into(),
            is_press: true, mods_ctrl: held, mods_shift: held, mods_alt: false,
        };
        table.swap_choice(&key, &Bindings::new(keys)).or_else(||
            table.keys.swap.iter().find(|(_, keys)| key.matches_binding(keys)).map(|(direction, _)| *direction))
    };
    let (default, vim) = (config::KeybindConfig::default(), config::KeybindConfig::vim_preset());
    for held in [false, true] {
        for (code, sym, direction) in [(105, keysyms::KEY_Left, Left), (106, keysyms::KEY_Right, Right),
                                       (103, keysyms::KEY_Up, Up), (108, keysyms::KEY_Down, Down)] {
            assert_eq!(choice(&default, code, sym, held), Some(direction));
        }
        for (code, sym, direction) in [(35, keysyms::KEY_h, Left), (38, keysyms::KEY_l, Right),
                                       (37, keysyms::KEY_k, Up), (36, keysyms::KEY_j, Down)] {
            assert_eq!(choice(&vim, code, sym, held), Some(direction));
            assert_eq!(choice(&default, code, sym, held), None);
        }
        assert_eq!(choice(&vim, 19, keysyms::KEY_r, held), None);
    }
    // The chord for moving between panes wins over the plain key of the table.
    let keys = config::KeybindConfig { pane_down: vec!["ctrl+shift+n".into()], ..default };
    assert_eq!(choice(&keys, 49, keysyms::KEY_N, true), Some(Down));
    assert_eq!(choice(&keys, 49, keysyms::KEY_n, false), None);
}

/// Arrange the help of a key table: on one line if it fits, otherwise in columns.
fn help_lines(help: &[String], cols: usize, max_lines: usize) -> Vec<String> {
    use unicode_width::UnicodeWidthStr;
    let line = help.join("  ");
    if line.width() <= cols { return vec![line]; }
    let width = help.iter().map(|entry| entry.width()).max().unwrap_or(0) + 2;
    let mut lines: Vec<String> = help.chunks(((cols + 2) / width).max(1)).map(|entries| {
        let mut line = String::new();
        for entry in entries {
            line += entry;
            line.extend(std::iter::repeat_n(' ', width - entry.width()));
        }
        truncate_to_width(line.trim_end(), cols)
    }).collect();
    if lines.len() > max_lines.max(1) {
        lines.truncate(max_lines.max(1));
        if let Some(last) = lines.last_mut() { *last = truncate_to_width(&format!("{last}  …"), cols); }
    }
    lines
}

#[test]
fn key_table_help_wraps_into_columns() {
    let help: Vec<String> = ["[panes] Esc:exit", "h/left:pane left", "日:new tab", "x:close tab"].map(Into::into).into();
    assert_eq!(help_lines(&help, 80, 9), ["[panes] Esc:exit  h/left:pane left  日:new tab  x:close tab"]);
    assert_eq!(help_lines(&help, 40, 9), ["[panes] Esc:exit  h/left:pane left", "日:new tab        x:close tab"]);
    assert_eq!(help_lines(&help, 12, 2), ["[panes] Esc…", "h/left:pane…"]);
    assert_eq!(help_lines(&help, 30, 2), ["[panes] Esc:exit", "h/left:pane left  …"]);
}

impl Bindings {
    /// Direction chosen at the swap prompt. Arrows always work. The pane
    /// navigation keys work too, with or without their modifiers, so a
    /// preset keeps one set of direction keys.
    fn swap_choice(&self, key: &input::evdev::RawKeyEvent) -> Option<pane::NavDirection> {
        use pane::NavDirection::*;
        use xkbcommon::xkb::keysyms;
        if !key.mods_alt && !key.mods_super {
            match key.keysym {
                keysyms::KEY_Left => return Some(Left),
                keysyms::KEY_Right => return Some(Right),
                keysyms::KEY_Up => return Some(Up),
                keysyms::KEY_Down => return Some(Down),
                _ => {}
            }
        }
        let panes = [(Left, &self.pane_left), (Right, &self.pane_right),
                     (Up, &self.pane_up), (Down, &self.pane_down)];
        panes.iter().find(|(_, keys)| key.matches_binding(keys))
            .or_else(|| (!key.mods_alt && !key.mods_super).then(|| {
                panes.iter().find(|(_, keys)| key.binding_codes().any(|code| keys.matches_key(code, key.keysym)))
            }).flatten())
            .map(|(direction, _)| *direction)
    }
}

#[test]
fn swap_prompt_accepts_arrows_and_pane_navigation_keys() {
    use pane::NavDirection::*;
    use xkbcommon::xkb::keysyms;
    let key = |keycode, keysym, held| input::evdev::RawKeyEvent {
        alternate: None, keypad: None, num_lock: false, mods_super: false,
        repeat_chord_changed: false, keycode, action: input::KeyAction::Press, time_usec: 0,
        keysym, xkb_state: 0, utf8: "".into(), is_press: true,
        mods_ctrl: held, mods_shift: held, mods_alt: false,
    };
    let arrows = [(105, keysyms::KEY_Left, Left), (106, keysyms::KEY_Right, Right),
                  (103, keysyms::KEY_Up, Up), (108, keysyms::KEY_Down, Down)];
    let letters = [(35, keysyms::KEY_h, Left), (38, keysyms::KEY_l, Right),
                   (37, keysyms::KEY_k, Up), (36, keysyms::KEY_j, Down)];
    for held in [false, true] {
        for keys in [config::KeybindConfig::default(), config::KeybindConfig::vim_preset(),
                     config::KeybindConfig::emacs_preset()] {
            let bindings = Bindings::new(&keys);
            for (code, sym, direction) in arrows {
                assert!(bindings.swap_choice(&key(code, sym, held)) == Some(direction));
            }
        }
        let vim = Bindings::new(&config::KeybindConfig::vim_preset());
        let default = Bindings::new(&config::KeybindConfig::default());
        for (code, sym, direction) in letters {
            assert!(vim.swap_choice(&key(code, sym, held)) == Some(direction));
            assert!(default.swap_choice(&key(code, sym, held)).is_none());
        }
    }
    // An exact chord wins when two directions share a key.
    let mut keys = config::KeybindConfig::default();
    keys.pane_left = vec!["ctrl+a".into()];
    keys.pane_right = vec!["ctrl+shift+a".into()];
    let bindings = Bindings::new(&keys);
    assert!(bindings.swap_choice(&key(30, keysyms::KEY_a, true)) == Some(Right));
    assert!(bindings.swap_choice(&key(30, keysyms::KEY_a, false)) == Some(Left));

    // Alt-bound pane navigation chords still work at the swap prompt.
    let mut alt_keys = config::KeybindConfig::default();
    alt_keys.pane_left = vec!["alt+h".into()];
    let alt_bindings = Bindings::new(&alt_keys);
    let mut alt_h = key(35, keysyms::KEY_h, false);
    alt_h.mods_alt = true;
    assert_eq!(alt_bindings.swap_choice(&alt_h), Some(Left));
    let mut alt_left = key(105, keysyms::KEY_Left, false);
    alt_left.mods_alt = true;
    assert_eq!(alt_bindings.swap_choice(&alt_left), None);
}

#[test]
fn rebuilding_bindings_replaces_overrides_and_clears_unbound_actions() {
    for mut keys in [
        config::KeybindConfig::default(),
        config::KeybindConfig::vim_preset(),
        config::KeybindConfig::emacs_preset(),
    ] {
        assert!(Bindings::new(&keys).copy_last_output.bindings.is_empty());
        let defaults = Bindings::new(&keys);
        assert!(defaults.copy_path.bindings.is_empty());
        assert!(defaults.paste_single_line.bindings.is_empty());
        assert!(defaults.toggle_last_tab.bindings.is_empty());
        assert!(defaults.toggle_last_pane.bindings.is_empty());
        assert!(defaults.move_tab_left.bindings.is_empty());
        assert!(defaults.move_tab_right.bindings.is_empty());
        assert!(defaults.toggle_split_orientation.bindings.is_empty());
        assert!(defaults.equalize_splits.bindings.is_empty());
        assert!(defaults.clear_history.bindings.is_empty());
        assert!(defaults.history_file.bindings.is_empty());
        assert!(defaults.detach_pane.bindings.is_empty());
        assert!(defaults.join_tab_right.bindings.is_empty());
        assert!(defaults.join_tab_down.bindings.is_empty());
        keys.copy_last_output = vec!["ctrl+shift+o".into(), "alt+y".into()];
        keys.copy.clear();
        let bindings = Bindings::new(&keys);
        assert!(bindings.copy.bindings.is_empty());
        assert!(bindings.copy_last_output.matches(true, true, false, 24, b'o' as u32));
        assert!(bindings.copy_last_output.matches(false, false, true, 21, b'y' as u32));
    }
}

fn write_raw_key(term: &mut terminal::Terminal, raw: &input::evdev::RawKeyEvent) {
    match raw.action {
        input::KeyAction::Press => term.grid.keyboard.note_press(raw.keycode),
        input::KeyAction::Release if !term.grid.keyboard.take_release(raw.keycode) => return,
        input::KeyAction::Repeat if !term.allows_repeat() => return,
        _ => {}
    }
    write_key(term, raw.keypad.unwrap_or(raw.keysym), &raw.utf8, raw.mods_ctrl,
        raw.mods_alt, raw.mods_shift, raw.action, raw.alternate, raw.mods_super,
        raw.num_lock);
    if raw.action != input::KeyAction::Release { term.note_key(raw.action == input::KeyAction::Repeat); }
}

fn write_key(
    term: &mut terminal::Terminal,
    keysym: u32,
    utf8: &str,
    ctrl: bool,
    alt: bool,
    shift: bool,
    action: input::KeyAction,
    alternate: Option<input::evdev::AlternateKeys>,
    mods_super: bool,
    num_lock: bool,
) {
    let config = input::KeyboardConfig {
        application_keypad: term.grid.modes.application_keypad && !num_lock,
        mods_super,
        application_cursor_keys: term.grid.modes.application_cursor_keys,
        delete_sends_del: term.grid.modes.delete_sends_del,
        backarrow_sends_bs: term.grid.modes.backarrow_sends_bs,
        linefeed_newline: term.grid.modes.linefeed_newline,
        modify_other_keys: term.grid.keyboard.modify_other_keys,
        kitty_flags: term.grid.keyboard.kitty_flags,
        key_action: action,
        alternate,
    };
    let bytes = input::keysym_to_bytes_with_mods(
        xkbcommon::xkb::Keysym::new(keysym),
        utf8,
        ctrl,
        alt,
        shift,
        &config,
    );
    if !bytes.is_empty() {
        if action != input::KeyAction::Release && !input::is_modifier_keysym(keysym) {
            term.follow_input();
        }
        if term.write_to_pty(&bytes).is_ok() && action != input::KeyAction::Release {
            latency::sent();
        }
    }
}

fn search_key(term: &mut terminal::Terminal, keysym: u32, utf8: &str, ctrl: bool, shift: bool) {
    if let Some(ref mut search) = term.search {
        let submitted = search.submitted;

        match keysym {
            xkbcommon::xkb::keysyms::KEY_Return | xkbcommon::xkb::keysyms::KEY_KP_Enter if search.naming => {
                term.tab_name = term.search.take().map(|search| search.query);
            }
            xkbcommon::xkb::keysyms::KEY_u | xkbcommon::xkb::keysyms::KEY_U if ctrl && search.naming => search.query.clear(),
            xkbcommon::xkb::keysyms::KEY_BackSpace if search.naming => { search.query.pop(); }
            _ if search.naming && (ctrl || keysym != xkbcommon::xkb::keysyms::KEY_Escape) => {
                if !ctrl { term.append_search_text(utf8); }
            }
            // Escape: End search
            xkbcommon::xkb::keysyms::KEY_Escape => {
                term.end_search();
                info!("Search mode ended");
            }
            // Enter: Execute search
            xkbcommon::xkb::keysyms::KEY_Return
            | xkbcommon::xkb::keysyms::KEY_KP_Enter => {
                term.submit_search();
            }
            xkbcommon::xkb::keysyms::KEY_Up => term.recall_search(true),
            xkbcommon::xkb::keysyms::KEY_Down => term.recall_search(false),
            xkbcommon::xkb::keysyms::KEY_i | xkbcommon::xkb::keysyms::KEY_I if ctrl => {
                search.ignore_case = !search.ignore_case;
                search.clear_matches();
            }
            xkbcommon::xkb::keysyms::KEY_r | xkbcommon::xkb::keysyms::KEY_R if ctrl => {
                search.regex = !search.regex;
                search.clear_matches();
            }
            xkbcommon::xkb::keysyms::KEY_w | xkbcommon::xkb::keysyms::KEY_W if ctrl => {
                search.whole_word = !search.whole_word;
                search.clear_matches();
            }
            // Backspace: Delete one character
            xkbcommon::xkb::keysyms::KEY_BackSpace => {
                search.query.pop();
                // Clear matches when query changes
                search.clear_matches();
            }
            // n / N: Move between matches (only after search executed)
            xkbcommon::xkb::keysyms::KEY_n | xkbcommon::xkb::keysyms::KEY_N
                if submitted =>
            {
                term.navigate_search(shift);
            }
            // Normal character: Add to query
            _ => {
                if !utf8.is_empty() && !ctrl {
                    term.append_search_text(utf8);
                }
            }
        }
    }
}

#[test]
fn tab_names_are_edited_in_the_search_bar() {
    use xkbcommon::xkb::keysyms;
    let mut term = terminal::Terminal::for_test(20, 3);
    term.start_naming("old");
    search_key(&mut term, keysyms::KEY_BackSpace, "", false, false);
    search_key(&mut term, keysyms::KEY_n, "n", false, false);
    // Search shortcuts do nothing here.
    for key in [keysyms::KEY_r, keysyms::KEY_i, keysyms::KEY_w] { search_key(&mut term, key, "", true, false); }
    for key in [keysyms::KEY_Up, keysyms::KEY_Down] { search_key(&mut term, key, "", false, false); }
    assert_eq!(term.search.as_ref().unwrap().query, "oln");
    search_key(&mut term, keysyms::KEY_U, "", true, false);
    term.append_search_text("作業");
    search_key(&mut term, keysyms::KEY_Return, "\r", false, false);
    assert!(term.search.is_none());
    assert_eq!(term.tab_name.take().as_deref(), Some("作業"));
    term.start_naming("作業");
    search_key(&mut term, keysyms::KEY_Escape, "\x1b", false, false);
    assert!(term.search.is_none() && term.tab_name.is_none());
}

fn dispatch_key(
    term: &mut terminal::Terminal,
    ime: Option<&input::ime::ImeClient>,
    raw: &input::evdev::RawKeyEvent,
) -> bool {
    // Only physical input dispatched to this pane can authorize an OSC 52 reply.
    // Forward Ctrl+V normally so programs with their own binding still receive it.
    let paste_key = raw.action != input::KeyAction::Release && raw.mods_ctrl
        && !raw.mods_alt && !raw.mods_shift
        && matches!(raw.keysym, xkbcommon::xkb::keysyms::KEY_v | xkbcommon::xkb::keysyms::KEY_V);
    if let Some(ime) = ime {
        if !ime.send_key(raw) { return false; }
    } else {
        write_raw_key(term, raw);
    }
    if paste_key { term.note_paste_key(); }
    true
}

/// Drop a pane's IME session when its foreground may no longer use it.
/// Keys fcitx5 already returned unhandled are the user's own keystrokes and
/// still go to the terminal; text produced by the input method does not.
fn reset_pane_ime(term: &mut terminal::Terminal, state: &mut input::ime::PaneIme, search: bool) {
    if search {
        *state = input::ime::PaneIme::default();
        return;
    }
    if let Some(client) = &state.client {
        for event in client.poll_events() {
            if let input::ime::ImeEvent::UnhandledKey(raw) = event {
                write_raw_key(term, &raw);
            }
        }
    }
    *state = input::ime::PaneIme::default();
}

/// Deliver delayed IME results to the pane that owns the input context.
/// Returns whether to redraw, and whether committed text was sent to the
/// program (its echo is then worth waiting for).
fn apply_ime_events(term: &mut terminal::Terminal, state: &mut input::ime::PaneIme, focused: bool, is_root: bool, search: bool) -> (bool, bool) {
    let Some(client) = &state.client else { return (false, false) };
    client.set_focus(focused);
    let disconnected = client.disconnected();
    let owner = state.uid.unwrap_or_else(|| nix::unistd::Uid::effective().as_raw());
    let allowed = |term: &terminal::Terminal| {
        (!is_root || state.uid.is_some() && state.uid == term.logged_in_uid())
            && term.ime_foreground_allowed(owner)
    };
    let mut checked = false;
    if !state.preedit.is_empty() || state.candidates.is_some() {
        // Detect password prompts and foreground switches on every tick.
        // Only idle repaint checks may skip a fresh process enumeration.
        let group = term.ime_group();
        if !state.overlay_checked.is_some_and(|(previous, at)|
            Some(previous) == group && at.elapsed() < Duration::from_millis(100))
        {
            if !allowed(term) {
                reset_pane_ime(term, state, search);
                return (true, false);
            }
            checked = true;
            state.overlay_checked = group.map(|id| (id, Instant::now()));
        }
    } else {
        state.overlay_checked = None;
    }
    let mut redraw = false;
    let mut wrote = false;
    let previous_offset = term.scroll_offset;
    for event in client.poll_events() {
        if search && term.search.is_none() { break; }
        // UnhandledKey contains the physical event we checked before dispatch.
        // Even a reset forwards it. Recheck the entire foreground group before
        // accepting the first IME-generated event, including ForwardKey.
        if !checked && !matches!(event, input::ime::ImeEvent::UnhandledKey(_)) {
            if !allowed(term) {
                reset_pane_ime(term, state, search);
                return (true, false);
            }
            checked = true;
        }
        match event {
            input::ime::ImeEvent::Commit(text) => {
                trace!("IME commit received");
                // Mark cursor row dirty before clearing preedit (for FBO cache)
                term.grid.mark_dirty(term.grid.cursor_row);
                if search {
                    term.append_search_text(&text);
                    state.preedit.clear();
                    state.candidates = None;
                    redraw = true;
                    continue;
                }
                if !text.is_empty() { term.follow_input(); }
                wrote |= !text.is_empty() && term.write_to_pty(text.as_bytes()).is_ok();
                if wrote { latency::sent(); }
                state.preedit.clear();
                state.candidates = None;
                redraw = true;
            }
            input::ime::ImeEvent::Preedit { segments, cursor } => {
                if !search && !segments.is_empty() { term.follow_input(); }
                if !state.preedit.update(segments, cursor) { continue; }
                // The preedit is the echo of a composing key: the time to
                // here is the fcitx5 round trip.
                latency::sent();
                latency::output();
                redraw = true;
            }
            input::ime::ImeEvent::PreeditClear => {
                trace!("IME PreeditClear");
                // fcitx5 can clear an already empty overlay on an ordinary key.
                // An unnecessary swap here delays reading the application's echo.
                if state.preedit.is_empty() { continue; }
                term.grid.mark_dirty(term.grid.cursor_row);
                state.preedit.clear();
                redraw = true;
            }
            input::ime::ImeEvent::UnhandledKey(raw) if search => {
                if raw.is_press {
                    search_key(term, raw.keysym, &raw.utf8, raw.mods_ctrl, raw.mods_shift);
                    redraw = true;
                }
            }
            input::ime::ImeEvent::UnhandledKey(raw) => {
                write_raw_key(term, &raw);
            }
            input::ime::ImeEvent::ForwardKey { keysym, state, is_release } => {
                let utf8 = xkbcommon::xkb::keysym_to_utf8(xkbcommon::xkb::Keysym::new(keysym));
                if search {
                    if !is_release {
                        search_key(term, keysym, utf8.trim_end_matches('\0'), state & XKB_MOD_CONTROL != 0,
                            state & XKB_MOD_SHIFT != 0);
                        redraw = true;
                    }
                    continue;
                }
                let action = if is_release { input::KeyAction::Release } else { input::KeyAction::Press };
                write_key(term, keysym, utf8.trim_end_matches('\0'), state & XKB_MOD_CONTROL != 0,
                    state & XKB_MOD_ALT != 0, state & XKB_MOD_SHIFT != 0, action, None, state & constants::XKB_MOD_SUPER != 0,
                    state & constants::XKB_MOD_NUM != 0);
            }
            input::ime::ImeEvent::UpdateCandidates(candidates) => {
                trace!(
                    "IME Candidates: {} items, selected={}",
                    candidates.candidates.len(),
                    candidates.selected_index
                );
                if state.candidates.as_ref() == Some(&candidates) { continue; }
                state.candidates = Some(candidates);
                redraw = true;
            }
            input::ime::ImeEvent::ClearCandidates => {
                trace!("IME ClearCandidates");
                redraw |= state.candidates.take().is_some();
            }
        }
    }
    if disconnected {
        *state = input::ime::PaneIme::default();
        return (true, false);
    }
    (redraw || previous_offset != term.scroll_offset, wrote)
}

/// In the cached frame only search highlights (tracked per pane) and the
/// stacking of panes, which matters when an image overflows into a
/// neighbor, depend on the focused pane. Re-render every pane only then.
fn redraw_for_focus_change(tab: &mut pane::tab::Tab) {
    if tab.panes.values().any(|pane| !pane.terminal.grid.image_placements.is_empty()) {
        for pane in tab.panes.values_mut() {
            pane.terminal.mark_all_dirty();
        }
    }
}

/// Takes the keyboard until a label on screen is typed
struct HintPicker {
    owner: pane::PaneId,
    hints: hints::Hints,
}

/// Direction for a configurable text-selection keybind.
enum SelectionMove {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

/// Bit for a button in `pointer.forced_local` (0 for buttons never forced).
fn forced_local_bit(button: input::MouseButton) -> u8 {
    match button {
        input::MouseButton::Left => 1,
        input::MouseButton::Middle => 2,
        _ => 0,
    }
}

/// Update text selection range for a configured selection keybind.
/// Returns whether the highlight changed.
fn handle_selection_key(term: &mut terminal::Terminal, movement: SelectionMove) -> bool {
    let previous = term.selection;
    let cols = term.grid.cols();
    let rows = term.grid.rows();
    let cur_row = term.grid.cursor_row.saturating_add(term.scroll_offset).min(rows - 1);
    let cur_col = term.grid.cursor_col.min(cols - 1);

    // Start selection with cursor position as anchor if no selection exists
    let sel = term.selection.get_or_insert(terminal::Selection {
        anchor_row: cur_row,
        anchor_col: cur_col,
        end_row: cur_row,
        end_col: cur_col,
        block: false,
    });

    match movement {
        SelectionMove::Left => {
            if sel.end_col > 0 {
                sel.end_col -= 1;
            } else if sel.end_row > 0 && !sel.block {
                sel.end_row -= 1;
                sel.end_col = cols.saturating_sub(1);
            }
        }
        SelectionMove::Right => {
            if sel.end_col < cols - 1 {
                sel.end_col += 1;
            } else if sel.end_row < rows - 1 && !sel.block {
                sel.end_row += 1;
                sel.end_col = 0;
            }
        }
        SelectionMove::Up => {
            sel.end_row = sel.end_row.saturating_sub(1);
        }
        SelectionMove::Down => {
            sel.end_row = (sel.end_row + 1).min(rows - 1);
        }
        SelectionMove::Home => {
            sel.end_col = 0;
        }
        SelectionMove::End => {
            sel.end_col = cols.saturating_sub(1);
        }
    }
    // At the edge of the view the selection may continue off screen.
    let moved = term.selection != previous;
    if moved { term.selection_end_moved(); }
    moved
}

/// Truncate a string to fit within `max_cols` display columns.
/// CJK characters count as 2 columns. Appends "…" if truncated.
fn truncate_to_width(s: &str, max_cols: usize) -> String {
    let mut result = s.to_owned();
    ellipsize(&mut result, max_cols);
    result
}

fn ellipsize(text: &mut String, max_cols: usize) {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;
    if max_cols == 0 { text.clear(); return; }
    if text.width() <= max_cols { return; }
    let mut remaining = max_cols - 1;
    for (offset, cluster) in text.grapheme_indices(true) {
        let Some(rest) = remaining.checked_sub(cluster.width()) else {
            text.truncate(offset);
            text.push('…');
            return;
        };
        remaining = rest;
    }
}

#[test]
fn selection_and_titles_use_visible_columns() {
    assert_eq!(truncate_to_width("ab日", 4), "ab日");
    assert_eq!(truncate_to_width("ab日", 3), "ab…");
    assert_eq!(truncate_to_width("abc", 0), "");
    assert_eq!(truncate_to_width("a👩‍💻bc", 4), "a👩‍💻…");
    assert_eq!(truncate_to_width("a🇯🇵bc", 3), "a…");
    assert_eq!(truncate_to_width("aか\u{3099}bc", 4), "aか\u{3099}…");
    let mut term = terminal::Terminal::for_test(6, 5);
    term.scroll_offset = 2;
    handle_selection_key(&mut term, SelectionMove::End);
    let sel = term.selection.unwrap();
    assert_eq!((sel.anchor_row, sel.end_col), (2, 5));
}

#[test]
fn selection_keys_keep_text_outside_the_view() {
    let mut term = terminal::Terminal::test_with_scrollback(5, 2, 10);
    for line in ["one", "two", "three", "four"] {
        for ch in line.chars() { term.grid.put_char(ch); }
        if line != "four" { term.grid.carriage_return(); term.grid.linefeed(); }
    }
    term.scroll_back(1);
    term.selection = Some(terminal::Selection { anchor_row: 0, anchor_col: 0, end_row: 1, end_col: 4, block: false });
    term.scroll_back(1);
    assert_eq!(term.get_selection_text(), "two\nthree");
    // The highlight already reaches the last visible cell.
    assert!(!handle_selection_key(&mut term, SelectionMove::End));
    assert_eq!(term.get_selection_text(), "two\nthree");
    assert!(handle_selection_key(&mut term, SelectionMove::Up));
    // The end is now the last cell of the first row, before the anchor.
    assert_eq!(term.get_selection_text(), "\nt");
}

/// Consecutive successful swaps with the same scene and edit band.
/// A buffer of age N contains that scene only after N matching swaps.
struct EditHistory<K> {
    key: K,
    frames: usize,
}

impl<K: PartialEq> EditHistory<K> {
    fn next(previous: Option<Self>, key: K, age: usize) -> (Self, bool) {
        let prior = previous.filter(|p| p.key == key).map_or(0, |p| p.frames);
        let reuse = age != 0 && age <= prior;
        (Self { key, frames: prior.saturating_add(1) }, reuse)
    }
}

#[test]
fn edit_needs_an_unbroken_history_covering_the_back_buffer() {
    let (one, reuse) = EditHistory::next(None, 7, 1);
    assert!(!reuse);
    let (two, reuse) = EditHistory::next(Some(one), 7, 2);
    assert!(!reuse);
    let (three, reuse) = EditHistory::next(Some(two), 7, 2);
    assert!(reuse);
    let (four, reuse) = EditHistory::next(Some(three), 7, 0);
    assert!(!reuse);
    let (_, reuse) = EditHistory::next(Some(four), 8, 1);
    assert!(!reuse);
}

/// Return whether navigation changed the highlighted item.
fn move_in_list(index: &mut usize, count: usize, steps: isize) -> bool {
    let next = index.saturating_add_signed(steps).min(count.saturating_sub(1));
    let changed = next != *index;
    *index = next;
    changed
}

#[test]
fn list_endpoints_do_not_request_a_frame() {
    let mut row = 0;
    assert!(!move_in_list(&mut row, 0, 1));
    assert!(!move_in_list(&mut row, 3, -1));
    assert!(move_in_list(&mut row, 3, 10));
    assert_eq!(row, 2);
    assert!(!move_in_list(&mut row, 3, 1));
    assert!(move_in_list(&mut row, 3, -10));
    assert_eq!(row, 0);
}

fn main() -> Result<()> {
    let mut service = utils::service::Service::from_env();
    let mut startup = latency::Startup::new();
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).format_timestamp_millis().init();

    // Check command line arguments
    let args: Vec<String> = std::env::args().collect();

    if args.first().is_some_and(|arg| arg == "-bcon") {
        return terminal::pty::session::run();
    }
    if args.get(1).is_some_and(|arg| arg == "--console-prompt") {
        return terminal::pty::console_prompt();
    }
    if args.get(1).is_some_and(|arg| arg == "--open-session-images") {
        return terminal::session_image::run();
    }
    if args.get(1).is_some_and(|arg| arg == "--write-screenshot") {
        return screenshot::write_png(&args[2..]);
    }
    if args.get(1).is_some_and(|arg| arg == "--write-history") {
        return history_file::write();
    }

    // --help
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return Ok(());
    }

    // --version
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("bcon {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let list_keys = args.iter().any(|a| a == "--list-keybinds");
    if list_keys || args.iter().any(|a| a == "--check-config") {
        return config::Config::inspect(list_keys);
    }

    info!("bcon starting...");

    let test_mode = args.iter().any(|a| a == "--test" || a == "-t");

    if test_mode {
        info!("Test mode: skipping DRM initialization");
        eprintln!("[OK] bcon build verification complete");
        return Ok(());
    }

    // Backend selection: auto (default), seatd, or vt
    let backend_mode = parse_backend_mode(&args).unwrap_or(BackendMode::Auto);
    #[cfg(all(target_os = "linux", feature = "seatd"))]
    let seatd_available = true;
    #[cfg(not(all(target_os = "linux", feature = "seatd")))]
    let seatd_available = false;
    let is_root = unsafe { libc::getuid() } == 0;

    let use_seatd = match backend_mode {
        BackendMode::Seatd => {
            if !seatd_available {
                return Err(anyhow!(
                    "seatd backend requested but not available in this build"
                ));
            }
            true
        }
        BackendMode::Vt => false,
        BackendMode::Auto => {
            // Prefer seatd for unprivileged users or when inside a user session.
            // VT_PROCESS requires root, so auto should avoid VT when not root.
            seatd_available && (!is_root || has_user_session())
        }
    };

    info!(
        "Backend selection: mode={:?}, is_root={}, seatd_available={}, use_seatd={}",
        backend_mode, is_root, seatd_available, use_seatd
    );

    // Config file generation mode.
    // --init-config or --init-config=ARG, where ARG is a comma-separated list
    // whose first token may be a target ("system", "user", or a path starting
    // with '/' or '~/'); remaining tokens are preset names. The legacy form
    // --init-config=vim,jp is preserved (target defaults to user).
    let init_config_arg = args.iter().find(|a| a.starts_with("--init-config"));
    if let Some(arg) = init_config_arg {
        let arg_value: &str = if arg.contains('=') {
            arg.split_once('=').map(|(_, v)| v).unwrap_or("")
        } else {
            ""
        };

        let (target, preset_owned) = config::parse_init_config_arg(arg_value);
        let preset_strs: Vec<&str> = preset_owned.iter().map(|s| s.as_str()).collect();
        // A mistyped target (e.g. a relative path) would otherwise be taken
        // for an unknown preset and the user config overwritten.
        if let Some(unknown) = preset_strs.iter().find(|p| !config::INIT_PRESETS.contains(p)) {
            anyhow::bail!("Unknown --init-config preset or target `{unknown}`. Presets: {}; \
                targets: user, system, or a path starting with / or ~/", config::INIT_PRESETS.join(", "));
        }

        let preset_display = if preset_strs.is_empty() {
            "default".to_string()
        } else {
            preset_strs.join(",")
        };

        let mut force = args.iter().any(|a| a == "--force" || a == "-f");

        // Check if config file already exists at the resolved target path.
        if let Ok(config_path) = config::Config::path_for_target(&target) {
            if config_path.exists() && !force {
                println!("Config file already exists: {}", config_path.display());
                print!("Overwrite? [y/N]: ");
                std::io::Write::flush(&mut std::io::stdout())?;

                let mut input = String::new();
                std::io::stdin().read_line(&mut input)?;
                let input = input.trim().to_lowercase();

                if input != "y" && input != "yes" {
                    println!("Aborted.");
                    return Ok(());
                }
                force = true;
            }
        }

        match config::Config::write_config_with_preset(&target, &preset_strs, force) {
            Ok(path) => {
                println!("Config file generated: {}", path.display());
                println!("Presets: {preset_display}");
                if config::detect_nerd_font_path().is_none() {
                    println!("Tip: If icons are missing, install a Nerd Font.");
                }
                if matches!(target, config::WriteTarget::Path(_)) {
                    println!("To use this file, set BCON_CONFIG to its path before starting bcon.");
                }
                return Ok(());
            }
            Err(e) => {
                eprintln!("Failed to generate config: {}", e);
                return Err(e);
            }
        }
    }

    // Load config file
    let mut cfg = config::Config::load();

    let persistent_login = is_root && std::env::var_os("BCON_LOGIN_CONSOLE").as_deref() == Some("1".as_ref());
    let safe_start = args.iter().any(|a| a == "--safe-mode");
    let display_startup = if safe_start {
        DisplayStartup::Safe
    } else if persistent_login {
        DisplayStartup::LoginConsole
    } else {
        DisplayStartup::Manual
    };
    if args.iter().any(|a| a == "--list-modes") {
        let path = if cfg.drm.device.is_empty() || cfg.drm.device == "auto" {
            find_drm_device(safe_start, "seat0")?
        } else {
            cfg.drm.device.clone()
        };
        let device = drm::Device::open(path)?;
        let snapshot = drm::hotplug::snapshot_connectors(&device)?;
        drm::profiles::Profiles::new(&cfg.display, display_startup, &snapshot).list(&device, &snapshot);
        return Ok(());
    }

    // Parse keybinds (multiple keys per action supported)
    let mut bindings = Bindings::new(&cfg.keybinds);
    let mut key_tables = KeyTable::load(&cfg);
    // The active table, and whether its one action was used
    let mut key_mode: Option<(usize, bool)> = None;

    // Shaper test mode: log font shaping results
    let test_shaper = args.iter().any(|a| a == "--test-shaper");
    if test_shaper {
        return test_shaper_mode();
    }

    // Set up signal handlers for graceful shutdown (SIGTERM/SIGINT/SIGHUP)
    drm::setup_signal_handlers();
    // Set up panic hook to restore KD_TEXT on panic (prevents frozen console)
    drm::setup_panic_hook();

    info!("Signal handlers ready");

    // Phase 0: Session management
    // - seatd: Use libseat for rootless operation (user session)
    // - vt: Use VtSwitcher (system service / console)

    // Determine target VT from systemd metadata or stdin (TTYPath sets this).
    let target_vt = drm::get_target_vt();
    if let Some(vt) = target_vt {
        info!("Target VT: tty{}", vt);
    } else {
        info!("Could not determine target VT");
    }

    #[cfg(all(target_os = "linux", feature = "seatd"))]
    let mut seat_session: Option<Rc<RefCell<session::SeatSession>>> = None;
    #[cfg(all(target_os = "linux", feature = "seatd"))]
    if use_seatd {
        // Note: With libseat, we don't manually wait for VT.
        // libseat handles session management - it will send Enable event
        // when the session becomes active.
        info!("Opening libseat session...");
        match session::SeatSession::open() {
            Ok(s) => {
                info!("libseat session opened successfully");
                seat_session = Some(Rc::new(RefCell::new(s)));
            }
            Err(e) => {
                warn!("libseat session failed: {}", e);
                if backend_mode == BackendMode::Seatd {
                    return Err(anyhow!("libseat unavailable: {}", e));
                }
                if !is_root {
                    return Err(anyhow!(
                        "libseat unavailable and running unprivileged; cannot use VT backend. \
Install seatd/logind or run as root (or set BCON_BACKEND=vt when root). Error: {}",
                        e
                    ));
                }
                warn!("libseat unavailable, falling back to VT backend: {}", e);
            }
        }
    }

    #[cfg(all(target_os = "linux", feature = "seatd"))]
    let use_seatd = seat_session.is_some();
    #[cfg(all(target_os = "linux", feature = "seatd"))]
    let seat_name = seat_session.as_ref().map(|seat| seat.borrow_mut().name().to_owned())
        .unwrap_or_else(|| "seat0".to_owned());
    #[cfg(not(all(target_os = "linux", feature = "seatd")))]
    let seat_name = "seat0".to_owned();
    if seat_name != "seat0" && target_vt.is_some() {
        anyhow::bail!("A numbered Linux VT cannot be assigned to {seat_name}");
    }
    #[cfg(all(target_os = "linux", feature = "seatd"))]
    if use_seatd {
        if let Some(ref seat_session) = seat_session {
            let fd = seat_session.borrow_mut().get_fd()?;
            while !seat_session.borrow().is_active() {
                if drm::shutdown_requested() {
                    return Ok(());
                }
                seat_session.borrow_mut().dispatch()?;
                if !seat_session.borrow().is_active() {
                    wait_for_activity(&mut [read_pollfd(fd)], Instant::now() + Duration::from_millis(250));
                }
            }
        }
    }

    info!("Backend: use_seatd={}", use_seatd);
    // A login service can start before a monitor is connected. Wait in
    // text mode, before claiming the VT or starting a login process.
    if persistent_login && !use_seatd {
        let mut delay = Duration::from_millis(250);
        loop {
            let path = if cfg.drm.device.is_empty() || cfg.drm.device == "auto" {
                find_drm_device(safe_start, "seat0")?
            } else {
                cfg.drm.device.clone()
            };
            if !on_seat(&path, "seat0") { anyhow::bail!("Display device is not on seat0"); }
            let device = drm::Device::open(path)?;
            if device.display_availability(false)? == drm::device::DisplayAvailability::Ready {
                break;
            }
            drop(device);
            if delay == Duration::from_millis(250) { warn!("Waiting for a monitor before taking the VT"); }
            std::thread::sleep(delay);
            if drm::shutdown_requested() { return Ok(()); }
            delay = (delay * 2).min(Duration::from_secs(2));
        }
    }
    info!("VT switcher setup...");
    #[cfg(target_os = "linux")]
    let mut vt_switcher = if !use_seatd {
        // VtSwitcher sets up process-controlled VT switching via VT_SETMODE
        // The kernel sends SIGUSR1/SIGUSR2 signals for VT switch requests
        let Some(switcher) =
            drm::VtSwitcher::wait_for_activation().context("Failed to initialize VT switcher")?
        else {
            return Ok(());
        };
        Some(switcher)
    } else {
        None
    };
    info!("VT switcher ready");

    // Phase 1: DRM/KMS initialization
    startup.mark("drm_start");
    info!("Phase 1: DRM/KMS initialization...");
    let drm_path = if cfg.drm.device == "auto" || cfg.drm.device.is_empty() {
        let path = find_drm_device(safe_start, &seat_name)?;
        info!("DRM device: {} (auto-detected)", path);
        path
    } else {
        let path = cfg.drm.device.clone();
        if !std::path::Path::new(&path).exists() {
            anyhow::bail!("Configured DRM device not found: {}", path);
        }
        if !on_seat(&path, &seat_name) { anyhow::bail!("Display device is not on {seat_name}"); }
        info!("DRM device: {} (configured)", path);
        path
    };

    startup.mark("drm_path");
    // Keep the consumer FD alive across the whole DRM session.
    #[cfg(all(target_os = "linux", feature = "seatd"))]
    let seat_drm_device = seat_session.as_ref()
        .map(|seat| seat.borrow_mut().open_device(&drm_path)).transpose()
        .context("Cannot open DRM device via libseat")?;
    let drm_device = {
        #[cfg(all(target_os = "linux", feature = "seatd"))]
        if let Some(ref seat_drm_device) = seat_drm_device {
            use std::os::fd::AsRawFd;
            drm::Device::from_fd(seat_drm_device.as_raw_fd())
                .context("Cannot create DRM device from libseat fd")?
        } else {
            drm::Device::open(&drm_path)
                .context("Cannot open DRM device. Root privileges may be required.")?
        }
        #[cfg(not(all(target_os = "linux", feature = "seatd")))]
        {
            drm::Device::open(&drm_path)
                .context("Cannot open DRM device. Root privileges may be required.")?
        }
    };

    startup.mark("drm_device");
    // Acquire DRM master only if the active backend is actually in the foreground.
    // This prevents bcon from stealing the visible console at boot.
    let mut initial_drm_master = false;

    #[cfg(all(target_os = "linux", feature = "seatd"))]
    if let Some(ref seat_session) = seat_session {
        // With libseat, the session is already confirmed active by the 3s wait above.
        // Use is_active() which reflects the actual state after dispatch.


        // Drain any pending events so they don't pile up.
        seat_session.borrow_mut().dispatch()?;
        while let Some(_event) = seat_session.borrow().try_recv_event() {}

        let libseat_active = seat_session.borrow().is_active();
        // Also verify the VT is actually active.
        let vt_active = match target_vt {
            Some(vt) => {
                let active = drm::is_vt_active(vt);
                if !active {
                    info!(
                        "VT{} is not active (current: {:?})",
                        vt,
                        drm::get_active_vt()
                    );
                }
                active
            }
            None => libseat_active,
        };

        let active = libseat_active && vt_active;
        info!(
            "libseat initial state: session_active={}, vt_active={}, initial_drm_master={}",
            libseat_active, vt_active, active
        );
        if active {
            info!("libseat: session active and VT is foreground");
        } else {
            info!(
                "libseat: deferring (session_active={}, vt_active={})",
                libseat_active, vt_active
            );
        }
        initial_drm_master = active;
    }

    #[cfg(target_os = "linux")]
    if !initial_drm_master {
        if let Some(ref vt_switcher) = vt_switcher {
            if vt_switcher.is_focused() {
                match drm_device.set_master() {
                    Ok(()) => {
                        info!("VT is active, DRM master acquired");
                        initial_drm_master = true;
                    }
                    Err(e) => {
                        warn!("VT is active but failed to acquire DRM master: {}", e);
                    }
                }
            } else {
                // Opening an unowned DRM device can grant master implicitly.
                let _ = drm_device.drop_master();
                info!("VT is not active, deferring DRM master acquisition");
            }
        }
    }

    // Config file change watcher (Linux only)
    // Watch the actual loaded config path, not just the default path
    #[cfg(target_os = "linux")]
    let mut config_watchers = config::ConfigWatcher::loaded_layers();
    #[cfg(target_os = "linux")]
    if !config_watchers.is_empty() {
        info!("Config hot-reload enabled");
    }

    // Initialize DRM hotplug monitor (Linux only)
    #[cfg(target_os = "linux")]
    let mut hotplug_monitor = match drm::HotplugMonitor::new(&drm_device) {
        Ok(m) => Some(m),
        Err(e) => {
            info!("Hotplug monitor unavailable: {}", e);
            None
        }
    };
    startup.mark("connectors_start");
    #[cfg(target_os = "linux")]
    let mut last_connector_snapshot =
        drm::hotplug::snapshot_connectors(&drm_device).unwrap_or_default();

    startup.mark("connectors");
    // Detect display configuration (prefer external monitors if configured)
    let mut profiles = drm::profiles::Profiles::new(&cfg.display, display_startup, &last_connector_snapshot);
    let mut display_config = profiles.startup(&drm_device)
        .context("Failed to detect display configuration")?;

    info!(
        "Display: {}x{} (external: {}, rotation: {}°)",
        display_config.width,
        display_config.height,
        display_config.is_external(&drm_device),
        display_config.rotation,
    );

    startup.mark("display");
    // Load font (supports both file paths and font family names via fontconfig)
    // Falls back to system monospace if the configured font cannot be resolved
    let mut font_data: font::fontconfig::FontData = if cfg.font.main.is_empty() {
        font::atlas::load_system_font()?
    } else {
        font::fontconfig::resolve_font(&cfg.font.main).or_else(|e| {
            warn!("Cannot load configured font {}: {e}", cfg.font.main);
            font::atlas::load_system_font()
        })?
    };

    startup.mark("font_data");
    let mut font_size = cfg.font_size(display_config.width, display_config.height);

    // LCD filter settings (from config)
    let lcd_filter = font::freetype::LcdFilterMode::from_str(&cfg.font.lcd_filter);
    let lcd_subpixel = font::freetype::LcdSubpixel::from_str(&cfg.font.lcd_subpixel);
    let lcd_mode = if cfg.font.render_mode.eq_ignore_ascii_case("grayscale") {
        font::freetype::LcdMode::Grayscale
    } else {
        lcd_subpixel.to_lcd_mode()
    };
    let subpixel_bgr = lcd_subpixel.is_bgr();
    let hinting_mode = font::freetype::HintingMode::from_str(&cfg.font.lcd_hinting);

    let load_main = |data| font::freetype::FtFont::load(
        font::freetype::FaceSource::Memory(data), font_size, lcd_mode,
        lcd_filter, cfg.font.lcd_weights, hinting_mode,
    );
    let font_main = load_main(font_data.clone()).or_else(|error| {
        if cfg.font.main.is_empty() { return Err(error); }
        warn!("Cannot rasterize configured font: {error}");
        font_data = font::atlas::load_system_font()?;
        load_main(font_data.clone())
    })?;

    startup.mark("ft_face");
    // Logical screen dimensions used by the renderer/grid/layout/input layers.
    // When `display.rotation` is 90/270, these are the physical dims swapped.
    // The framebuffer, DRM mode, and GL viewport keep the *physical* values.
    let mut screen_w = display_config.logical_width();
    let mut screen_h = display_config.logical_height();
    // Cell dimensions from font metrics (always positive, but guard against edge cases)
    let (width, height, _) = font::lcd_atlas::LcdGlyphAtlas::metrics(&font_main, font_size as f32);
    let mut cell_w = width.max(1.0);
    let mut cell_h = height.max(1.0);

    // Terminal margin (padding from screen edges)
    let margin_x = 8.0_f32;
    let margin_y = 8.0_f32;

    // Calculate grid size (accounting for margins)
    // Ensure at least 1x1 grid to prevent underflow in Grid::with_scrollback
    let mut grid_cols = ((screen_w as f32 - margin_x * 2.0) / cell_w).max(1.0) as usize;
    let mut grid_rows = ((screen_h as f32 - margin_y * 2.0) / cell_h).max(1.0) as usize;
    info!(
        "Grid size: {}x{} (cell: {:.0}x{:.0}px)",
        grid_cols, grid_rows, cell_w, cell_h
    );

    startup.mark("main_font");
    // Prepare the desktop session bus before starting a non-root shell.
    let dbus_addr = input::ime::ensure_ime_environment();
    let extra_env: Vec<(&str, &str)> = if let Some(ref addr) = dbus_addr {
        vec![("DBUS_SESSION_BUS_ADDRESS", addr.as_str())]
    } else {
        vec![]
    };

    // login sees a PTY, so pam_systemd cannot infer its seat from PAM_TTY.
    // Only the primary login may register this VT. Additional panes run
    // independent login processes and must not claim the same seat position.
    let login_vt = vt_switcher.as_ref()
        .filter(|vt| persistent_login && drm::device::stdin_vt() == Some(vt.target_vt()))
        .map(|vt| vt.target_vt().to_string());
    let seat_env = login_vt.as_deref().map(|nr| [("XDG_SEAT", "seat0"), ("XDG_VTNR", nr)]);
    let primary_env = seat_env.as_ref().map_or(extra_env.as_slice(), |vars| vars.as_slice());

    // Shell startup can overlap driver setup once the final grid is known.
    // Keep privileged login behind display and input initialization.
    let start_terminal = |grid_cols, grid_rows, cell_w: f32, cell_h: f32| {
        info!("Starting PTY...");
        terminal::Terminal::spawn(
            (grid_cols, grid_rows), (cell_w as u32, cell_h as u32),
            cfg.terminal.scrollback_lines,
            &cfg.terminal.term_env,
            primary_env, None,
        )
        .context("Failed to initialize terminal")
    };
    let early_terminal = if !is_root && initial_drm_master {
        let term = start_terminal(grid_cols, grid_rows, cell_w, cell_h)?;
        startup.mark("pty");
        Some(term)
    } else {
        None
    };

    let (compile_keymap, keymap) = input::layout::prepare(&cfg.keyboard);
    let setup_input = || -> Result<_> {
        info!("Initializing keyboard and evdev...");
        // Auto-scale mouse speed for high-resolution displays
        // libinput's relative deltas are calibrated for ~1080p; scale up for higher resolutions
        // Mouse speed: if explicitly set in config, use that value directly.
        // If default (1.0), auto-scale for high-resolution displays.
        let mouse_config = {
            let mut mc = cfg.mouse.clone();
            if (mc.speed - 1.0).abs() > f64::EPSILON {
                // Explicitly configured — use as-is
                info!("Mouse speed: {:.1} (configured)", mc.speed);
            } else {
                // Default — auto-scale by resolution
                let scale = (screen_h as f64 / 1080.0).max(1.0);
                mc.speed = scale;
                if scale > 1.0 {
                    info!("Mouse speed: {:.1} (auto-scaled for {}p)", scale, screen_h);
                }
            }
            mc
        };

        let evdev_keyboard = match input::EvdevKeyboard::new(
            display_config.width,
            display_config.height,
            &cfg.keyboard,
            &mouse_config,
            &cfg.touchpad,
            #[cfg(all(target_os = "linux", feature = "seatd"))]
            seat_session.clone(),
            keymap,
        ) {
            Ok(kb) => {
                info!("evdev input initialized (keyboard + mouse)");
                Some(kb)
            }
            Err(e) => {
                info!("evdev input unavailable, trying terminal input: {}", e);
                None
            }
        };

        // With libseat and evdev the input loop never reads stdin. Raw
        // mode and O_NONBLOCK would also affect the launching shell if
        // SIGKILL prevents Keyboard::drop from restoring them. The direct
        // VT backend still needs stdin for keyboard hotplug fallback.
        let keyboard = if use_seatd && evdev_keyboard.is_some() {
            None
        } else {
            Some(input::Keyboard::new().context("Failed to initialize keyboard")?)
        };
        startup.mark("tty_keyboard");
        Ok((keyboard, evdev_keyboard))
    };

    // Font lookup sends only paths and face indices. FreeType and the
    // seat session remain on the main thread.
    let resolve_faces = || {
        // Load CJK font (supports file paths and font names, continue on failure)
        let cjk_font_data: Option<font::fontconfig::FontMatch> = if !cfg.font.cjk.is_empty() {
            match font::fontconfig::resolve_face(&cfg.font.cjk) {
                Ok(d) => Some(d),
                Err(e) => {
                    warn!("CJK font \"{}\" not found ({}), disabled", cfg.font.cjk, e);
                    None
                }
            }
        } else {
            font::atlas::find_cjk_font()
        };

        latency::startup_mark("cjk_lookup");
        // Create emoji atlas (resolve font name to path if needed)
        let emoji_resolved_path: Option<(String, u32)> = if !cfg.font.emoji.is_empty() {
            let p = std::path::Path::new(&cfg.font.emoji);
            if p.is_file() {
                Some((cfg.font.emoji.clone(), 0))
            } else {
                // Try resolving as font family name via fontconfig
                let finder = font::fontconfig::FontFinder::new().ok();
                finder
                    .and_then(|f| f.find_font(&cfg.font.emoji))
                    .map(|m| (m.path.to_string_lossy().to_string(), m.index))
                    .or_else(|| {
                        warn!("Emoji font not found: {}", cfg.font.emoji);
                        None
                    })
            }
        } else {
            None
        }.or_else(|| {
            font::fontconfig::FontFinder::new().ok()?.find_emoji()
                .map(|m| (m.path.to_string_lossy().into_owned(), m.index))
        });
        latency::startup_mark("emoji_lookup");
        // Load symbols/Nerd Font (supports file paths and font names, continue on failure)
        let symbols_font_data: Option<font::fontconfig::FontMatch> = if !cfg.font.symbols.is_empty() {
            match font::fontconfig::resolve_face(&cfg.font.symbols) {
                Ok(d) => Some(d),
                Err(e) => {
                    warn!(
                        "Symbols font \"{}\" not found ({}), disabled",
                        cfg.font.symbols, e
                    );
                    None
                }
            }
        } else {
            // Auto-detect Nerd Font via fontconfig
            font::fontconfig::find_nerd_font_fc()
        };

        (cjk_font_data, emoji_resolved_path, symbols_font_data)
    };

    // Join both workers even on input setup errors.
    let gbm_file = drm_device.dup_fd()?;
    let clock = startup.clock();
    let input_pending = std::sync::atomic::AtomicBool::new(true);
    let (mut gbm_device, (keyboard, mut evdev_keyboard), fallback) = std::thread::scope(|scope| -> Result<_> {
        info!("Creating GBM device...");
        // Start lookup before the driver can hold the dynamic loader lock
        // during thread startup. Join it first so face loading can overlap EGL.
        let faces = std::thread::Builder::new().name("font-lookup".into())
            .spawn_scoped(scope, move || latency::timed(clock, "lookup_start", "fallback_fonts", || {
                compile_keymap();
                latency::startup_mark("fonts_start");
                resolve_faces()
            }));
        let input_pending = &input_pending;
        let worker = std::thread::Builder::new().name("gbm-init".into())
            .spawn_scoped(scope, move || {
                latency::timed(clock, "gbm_start", "gpu_ready", || {
                    gpu::GbmDevice::prepare(gbm_file, input_pending, lcd_mode)
                })
            })?;
        startup.mark("input_start");
        let input = setup_input();
        input_pending.store(false, std::sync::atomic::Ordering::Relaxed);
        startup.mark("input");
        let (resolved, fonts_done) = match faces {
            Ok(worker) => worker.join().map_err(|_| anyhow::anyhow!("font lookup panicked"))?,
            Err(_) => {
                startup.mark("fonts_start");
                let faces = resolve_faces();
                startup.mark("fallback_fonts");
                (faces, Vec::new())
            }
        };
        // Open fallback faces on the main thread while the GPU worker
        // finishes driver and context setup. Keep FreeType objects local.
        let (cjk, emoji, symbols) = resolved;
        let open = |face, name| {
            font::freetype::FtFont::load(
                font::freetype::FaceSource::File(face), font_size, lcd_mode,
                lcd_filter, cfg.font.lcd_weights, hinting_mode,
            ).map_err(|e| warn!("Failed to load {name} font: {e}")).ok()
        };
        startup.mark("faces_start");
        let symbols = symbols.and_then(|face| open(face, "symbols"));
        startup.mark("symbols_face");
        let cjk = cjk.and_then(|face| open(face, "CJK"));
        startup.mark("cjk_face");
        let (device, gbm_done) = worker.join().map_err(|_| anyhow::anyhow!("GBM initialization panicked"))?;
        startup.merge(gbm_done);
        startup.merge(fonts_done);
        Ok((device?, input?, (cjk, emoji, symbols)))
    })?;

    let (font_cjk, emoji_resolved_path, font_symbols) = fallback;
    startup.mark("devices_and_fonts");
    let mut create_window = |config: &drm::DisplayConfig| -> Result<_> {
        startup.mark("surface_start");
        let surface = gpu::GbmSurface::new(gbm_device.device(), config.width, config.height)?;
        startup.mark("gbm_surface");
        let (context, renderers) = gbm_device.window(&surface)?;
        Ok((surface, context, renderers))
    };
    let (mut gbm_surface, mut egl_context, early_renderers) = match create_window(&display_config) {
        Ok(window) => window,
        Err(error) => {
            warn!("Initial rendering surface unavailable: {error:#}");
            let candidates = drm::output::candidates(&drm_device, &display_config, None,
                drm::output::Request::Recover, &profiles, &Default::default());
            let (next, window) = candidates.into_iter().find_map(|next| {
                create_window(&next).ok().map(|window| (next, window))
            }).ok_or(error)?;
            display_config = next;
            window
        }
    };

    // Create OpenGL ES renderer
    info!("Creating OpenGL ES renderer...");
    startup.mark("gles_start");
    let mut renderer = gpu::GlRenderer::new(&egl_context)?;
    startup.mark("gles_symbols");
    renderer.set_viewport(
        0,
        0,
        display_config.width as i32,
        display_config.height as i32,
    );

    // Save original CRTC settings (restore on exit)
    // Capture each route only once, after acquiring DRM master.
    struct DisplayRestore<'a> {
        device: &'a drm::Device,
        saved: Vec<drm::SavedCrtc>,
        scanout: drm::scanout::Scanout,
        master: bool,
    }
    impl Drop for DisplayRestore<'_> {
        fn drop(&mut self) {
            if self.master {
                self.scanout.reset(self.device);
                for crtc in self.saved.iter().rev() {
                    if let Err(e) = crtc.restore(self.device) { warn!("{e}"); }
                }
            }
        }
    }
    let mut restore = DisplayRestore {
        device: &drm_device,
        saved: Vec::new(),
        scanout: drm::scanout::Scanout::new(),
        master: false,
    };
    let saved_crtcs = &mut restore.saved;

    startup.mark("egl");
    // An unprivileged PTY can supply the first scanout buffer. Keep login
    // and safe mode behind a successful neutral modeset as before.
    let scanout = &mut restore.scanout;

    // With libseat, DRM master is managed by the seat daemon - skip set_master()/drop_master().
    let seatd_manages_drm = use_seatd;

    // Allocate the retained frame only when a partial repaint can use it.
    let mut fbo: Option<gpu::Fbo> = None;

    let mut virtual_repaint = None;
    let mut pending_initial_modeset = false;
    if initial_drm_master {
        // Ensure we actually hold DRM master before the first modeset.
        if !seatd_manages_drm {
            if let Err(e) = drm_device.set_master() {
                warn!("Failed to acquire DRM master for initial modeset: {}", e);
                initial_drm_master = false;
            }
        }
        if initial_drm_master && early_terminal.is_some() && !safe_start {
            restore.master = true;
            pending_initial_modeset = true;
            startup.mark("modeset_deferred");
        } else if initial_drm_master {
            info!("First swap_buffers + set_crtc...");
            startup.mark("initial_clear_start");
            let init_bg = cfg.appearance.background_rgb();
            renderer.clear(init_bg.0, init_bg.1, init_bg.2, 1.0);
            restore.master = true;
            let initial = (|| -> Result<()> {
                startup.mark("initial_clear");
                let saved = drm::SavedCrtc::save(&drm_device, &display_config)?;
                startup.mark("initial_swap_start");
                egl_context.swap_buffers()?;
                startup.mark("initial_swap");
                let bo = gbm_surface.lock_front_buffer()?;
                startup.mark("initial_lock");
                let frame = drm::scanout::Frame::new(&drm_device, bo)?;
                scanout.switch(&drm_device, None, &display_config, frame, safe_start)?;
                saved_crtcs.push(saved);
                Ok(())
            })();
            if let Err(error) = initial {
                warn!("Initial display mode rejected: {error:#}");
                let mut output = drm::output::Output {
                    device: &drm_device, gbm: &gbm_device, surface: &mut gbm_surface,
                    egl: &mut egl_context, renderer: &renderer, scanout, saved: saved_crtcs, retained: &mut fbo,
                };
                let candidates = drm::output::candidates(&drm_device, &display_config, None,
                    drm::output::Request::Recover, &profiles, &Default::default());
                let selected = candidates.into_iter()
                    .find(|next| output.activate(None, next, true, None, || {}).is_ok());
                egl_context.check_window()?;
                display_config = selected.ok_or(error)?;
            }
            // Include a successful fallback mode if the first request failed.
            virtual_repaint = drm::hotplug::virtual_repaint_deadline(
                saved_crtcs.last().is_some_and(|saved| saved.changes_resolution(&display_config)),
                display_config.connector_handle, &last_connector_snapshot);
            info!("Phase 1 initialization complete");
            info!("Phase 1 complete (display active)");
        }
    } else {
        info!("Phase 1 initialization complete (VT not active, mode set deferred)");
        info!("Phase 1 complete (mode set deferred)");
    }

    screen_w = display_config.logical_width();
    screen_h = display_config.logical_height();
    if !pending_initial_modeset { startup.mark("modeset"); }
    // Phase 2: Text rendering initialization (FreeType + LCD subpixel)
    info!("Phase 2: fonts & shaders...");
    let gl = renderer.gl();

    let mut text_shaper = font_main.shaping_face(&font_data).map(font::shaper::TextShaper::from_face);

    // Create FreeType + LCD subpixel rendering atlas
    info!("Creating FreeType LCD atlas...");
    let mut glyph_atlas = font::lcd_atlas::LcdGlyphAtlas::new(
        gl, font_main, font_size, font_symbols, font_cjk,
        lcd_mode, lcd_filter, cfg.font.lcd_weights, cfg.font.lcd_subpixel_positioning, hinting_mode,
    ).context("Failed to create LCD glyph atlas")?;
    // A rejected first mode can leave a display with another resolution.
    let fallback_size = cfg.font_size(display_config.width, display_config.height);
    if fallback_size != font_size {
        font_size = fallback_size;
        let (width, height) = glyph_atlas.resize(font_size as f32);
        (cell_w, cell_h) = (width.max(1.0), height.max(1.0));
    }
    // Base font size (for reset)
    let mut base_font_size = font_size;
    grid_cols = ((screen_w as f32 - margin_x * 2.0) / cell_w).max(1.0) as usize;
    grid_rows = ((screen_h as f32 - margin_y * 2.0) / cell_h).max(1.0) as usize;

    info!(
        "FreeType LCD atlas initialized: cell={}x{:.0}, subpixel_pos={}, hinting={:?}",
        glyph_atlas.cell_width,
        glyph_atlas.cell_height,
        glyph_atlas.is_subpixel_positioning_enabled(),
        hinting_mode
    );

    startup.mark("glyph_atlas");
    // Text shaper for ligature support (rustybuzz)
    let mut last_shaping_cursor = None;
    if text_shaper.is_some() {
        info!("Text shaper initialized (ligatures enabled)");
    }

    let emoji_font_path = emoji_resolved_path.as_ref().map(|(path, index)| (path.as_str(), *index));
    let mut emoji_atlas =
        font::emoji::EmojiAtlas::new(emoji_font_path);
    if emoji_atlas.is_available() {
        info!("Emoji font candidate: {:?}", emoji_font_path);
    } else {
        info!("No emoji font (monochrome fallback)");
    }

    startup.mark("emoji_atlas");
    let configure_text = |text: &mut gpu::LcdTextRendererInstanced, cfg: &config::Config| {
        text.set_subpixel_bgr(subpixel_bgr);
        text.set_gamma(cfg.font.lcd_gamma);
        text.set_stem_darkening(cfg.font.lcd_stem_darkening);
        text.set_contrast(cfg.font.lcd_contrast);
        text.set_fringe_reduction(cfg.font.lcd_fringe_reduction);
    };
    let configure_renderers = |mut r: gpu::Renderers, cfg: &config::Config, rot| {
        configure_text(&mut r.text, cfg);
        r.text.set_rotation(rot);
        r.ui.set_rotation(rot);
        r.image.set_rotation(rot);
        r.emoji.set_rotation(rot);
        r.curly.set_rotation(rot);
        r
    };
    let gpu::Renderers {
        text: mut text_renderer, ui: mut ui_renderer, image: mut image_renderer,
        emoji: mut emoji_renderer, curly: mut curly_renderer,
    } = configure_renderers(match early_renderers {
        Some(ready) => ready,
        None => gpu::Renderers::new(gl, lcd_mode)?,
    }, &cfg, display_config.rotation);
    info!(
        "LCD subpixel settings: {:?} (BGR={}, gamma={:.2}, contrast={:.2}, fringe={:.2})",
        lcd_subpixel,
        subpixel_bgr,
        cfg.font.lcd_gamma,
        cfg.font.lcd_contrast,
        cfg.font.lcd_fringe_reduction
    );

    startup.mark("shaders");
    info!("Phase 2 initialization complete");
    info!("Phase 2 complete");

    #[cfg(target_os = "linux")]
    if evdev_keyboard.is_some() || login_vt.is_some() {
        if let Some(vt) = &mut vt_switcher {
            vt.use_evdev_keyboard().context("Cannot disable VT keyboard")?;
            if evdev_keyboard.is_none() { vt.select_kernel_input(true)?; }
            if login_vt.is_some() {
                if let (Some(kb), Some(flags)) = (&mut evdev_keyboard, vt.keyboard_flags()) {
                    kb.init_keyboard_locks(flags);
                }
            }
        }
    }
    #[cfg(all(target_os = "linux", feature = "seatd"))]
    if let Some(seat) = &seat_session {
        seat.borrow_mut().defer_disable_until_suspended();
    }

    // Propagate display rotation to evdev so mouse coords land in logical space.
    if let Some(ref mut kb) = evdev_keyboard {
        kb.set_rotation(display_config.rotation);
        kb.resize_display(display_config.width, display_config.height, cfg.mouse.speed);
        kb.display_keys.configure(&cfg.keybinds);
        if !initial_drm_master { kb.suspend(); }
    }

    startup.mark("fbo");
    info!("Input initialization complete");

    let init_term = match early_terminal {
        Some(mut term) => {
            // The cells can change size while the grid stays the same.
            term.resize_with_cells(grid_cols, grid_rows, cell_w as u32, cell_h as u32);
            term
        }
        None => {
            let term = start_terminal(grid_cols, grid_rows, cell_w, cell_h)?;
            startup.mark("pty");
            term
        }
    };

    // Wrap terminal in TabManager (pane/tab abstraction)
    let mut available_rect = pane::PaneRect::new(
        margin_x,
        margin_y,
        screen_w as f32 - margin_x * 2.0,
        screen_h as f32 - margin_y * 2.0,
    );
    let mut tab_mgr = pane::tab::TabManager::new(init_term, available_rect);
    let mut prev_tab_bar_visible = false;

    configure_terminal(tab_mgr.active_terminal_mut(), &cfg, cell_w, cell_h);
    let mut login_started = Instant::now();
    let mut next_login = login_started;
    let mut rapid_failures = 0;
    let mut login_anchor: Option<terminal::pty::Pty> = None;
    let mut next_session_input = Instant::now();

    let issue_vt = vt_switcher.as_ref().filter(|_| is_root).map(|vt| format!("tty{}", vt.target_vt()));
    let show_issue = |term: &mut terminal::Terminal| {
        if let Some(issue) = issue_vt.as_deref().and_then(terminal::pty::read_issue) {
            term.show_issue(&issue);
        }
    };
    show_issue(tab_mgr.active_terminal_mut());

    // Phase 5d: fcitx5 IME initialization (optional, requires terminal.ime = true)
    info!("Phase 5: IME (fcitx5)...");
    info!("Terminal loop started");
    info!("All phases complete, entering main loop");

    // Preserve the readiness boundary when the first frame sets the mode.
    if !pending_initial_modeset { service.ready(); }

    let mut key_buf = [0u8; 256];
    let mut needs_redraw = true;
    // Set when input will likely be echoed: render once the echo is in, or
    // at this deadline, rather than present a frame without it first.
    let mut echo_wait_until: Option<Instant> = None;
    let mut scroll_batch: Option<(Instant, u8)> = None;
    let mut key_owners = std::collections::HashMap::new();
    let mut pending_input = std::collections::VecDeque::new();
    let mut idle_fds = Vec::new();

    // Mouse state
    use input::{glide::Glide, pointer::{HistorySlide, WheelTarget}};
    let mut history_slide: Option<HistorySlide> = None;
    // Motion after the fingers left, and the speed of one they just caught.
    let mut glide: Option<Glide> = None;
    let mut glide_next = Instant::now();
    let mut caught: Option<(f64, Instant)> = None;
    let mut pointer = input::pointer::PointerState::default();
    let mut mouse_x: f64 = (screen_w / 2) as f64;
    let mut mouse_y: f64 = (screen_h / 2) as f64;
    // Pane that owns the mouse state above. A drag ends where it started.
    let mut mouse_pane: Option<pane::PaneId> = None;

    // Hardware cursor (DRM cursor plane — zero-latency, display controller composited)
    // A modeset can disable the cursor plane. Install it after the commit.
    let create_cursor = |config: &drm::DisplayConfig| {
        let cursor = drm::HardwareCursor::new(&drm_device, config.crtc_handle, config.rotation);
        if cursor.is_none() {
            warn!("Hardware cursor unavailable, falling back to software cursor");
        }
        cursor
    };
    let mut software_shape = terminal::pointer_shape::PointerShape::default();
    let mut hw_cursor = if pending_initial_modeset { None } else { create_cursor(&display_config) };

    // Bell flash
    let mut bell_flash_until: Option<std::time::Instant> = None;

    // Cursor blink
    let mut text_blink_visible = true;
    let mut last_text_blink = Instant::now();
    let mut cursor_blink_visible = true;
    let mut last_blink_toggle = std::time::Instant::now();

    // Font size change request (currently log output only)
    let mut font_size_delta: i32 = 0;

    // Modifier state tracking (Ctrl: URL click, Shift: forced local selection)
    let mut mouse_mods = input::pointer::MouseModifiers::default();


    // Screenshot flag
    let mut screenshot_request = None;
    let mut screenshot_job: Option<Background<Result<()>>> = None;
    let mut history_job: Option<(pane::PaneId, Background<Result<String>>)> = None;

    let mut mouse_hidden = false;
    let mut idle_hidden = false;
    let mut last_pointer_activity = Instant::now();
    let mut pointer_present = false;
    let mut url_menu: Option<HintPicker> = None;
    // Notification panel state
    let mut notification_panel_open = false;
    let mut notification_panel_scroll: usize = 0;
    // IDs correspond to the last displayed rows, never to mutable tab indices.
    let mut panel_targets = Vec::new();
    let mut notification_muted = false;

    // Toast notification entries
    struct ToastEntry {
        live: Option<std::sync::Weak<()>>,
        owner: Option<u32>,
        title: String,
        body: String,
        urgency: u8,
        show_until: std::time::Instant,
    }
    let mut toast_notifications: Vec<ToastEntry> = Vec::new();
    let mut reload_deadline = None;
    struct PendingClose {
        active: pane::PaneId,
        panes: Vec<pane::PaneId>,
        deadline: Instant,
        key: u32,
        released: bool,
    }
    let mut pending_close: Option<PendingClose> = None;
    let mut pending_paste: Option<(pane::PaneId, Instant, terminal::PendingPaste)> = None;
    let mut pending_swap: Option<(pane::PaneId, Instant)> = None;

    // Track previous overlay state to force full FBO clear when overlays disappear
    let mut pane_hit_rects = Vec::new();
    let mut tab_bar = pane::tab_bar::TabBar::default();
    let mut previous_layout = Vec::new();
    let mut edit_history = None;
    // Allocate lazily and cap the automatic RGBA8 cache at 8 MiB.
    let mut reuse_scroll =
        u64::from(display_config.width) * u64::from(display_config.height) <= 2 * 1024 * 1024;
    let mut spare_fbo: Option<gpu::Fbo> = None;
    let mut spare_expiry = None;
    // What the retained frame shows of a pane's history, and where.
    let mut drawn_view = None;
    // llvmpipe compiles the text pipeline on first use. Return unused
    // compiler pages once, off the input thread, after the first draw.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: the renderer's GL context is current on this thread.
    let mut reclaim_compiler_heap = unsafe { gl.get_parameter_string(glow::RENDERER) }
        .starts_with("llvmpipe");
    // Release the shader compiler once the first screens are up. The copy
    // pipeline is otherwise compiled at the first partial repaint.
    let mut compiler_release = Some(Instant::now() + Duration::from_secs(2));
    let mut blitter = None;
    let mut blit_history = gpu::fbo::BlitHistory::default();
    #[derive(Clone, Copy)]
    struct RowPaint {
        mixed_bg: bool,
        first_underline: usize,
    }
    let mut row_paint = Vec::new();
    let mut ink = Vec::new();
    let mut previous_background = None;

    // A search has its own Fcitx context and receiver. Delayed commits
    // have no key ID, so sharing the PTY receiver would leak late text.
    type ImeTarget = (pane::PaneId, Option<u64>);
    let mut compose = input::compose::Compose::default();
    let mut compose_target = None;
    let mut search_keys = std::collections::HashMap::<u32, ImeTarget>::new();
    // Held modifiers were used by a local shortcut or the pointer.
    let mut modifier_used = false;
    let mut ime_states = std::collections::HashMap::<ImeTarget, input::ime::PaneIme>::new();
    let mut ime_buses = std::collections::HashMap::<Option<u32>, input::ime::UserBus>::new();
    let mut next_ime_cleanup = Instant::now();
    let mut pending_ime: Option<(ImeTarget, Option<u32>, Background<input::ime::ImeAttempt>)> = None;

    // DRM master state (for VT switching)
    let mut next_master_retry = Instant::now();
    let mut cursor_restore_pending = !initial_drm_master;
    let mut present_retry = None;
    let mut last_present_warning = None;
    use drm::output::Request;
    let mut display_request = None;
    let mut previous_output: Option<drm::output::RestoreTarget> = None;
    // A trial shows only a bcon prompt. Keep the old terminal layout until
    // confirmation, including scrollback, selections and every PTY size.
    let mut trial_until: Option<Instant> = None;
    let mut trial_seconds = 0;
    let mut trial_origin: Option<drm::output::RestoreTarget> = None;
    let mut input_since = 0;
    #[cfg(all(target_os = "linux", feature = "seatd"))]
    let (mut next_activity, mut activity_error) = (Instant::now(), false);
    let mut probe_retry = None;
    let mut confirmed_outputs = Vec::new();
    let mut output_retry = None;
    let mut output_delay = Duration::from_millis(250);
    let mut failed_frames = 0u8;
    let mut failed_modes = drm::output::FailedModes::default();

    // Appearance colors (from config, may be overridden by OSC 10/11)
    let mut config_bg = cfg.appearance.background_rgb();
    let mut ime_enabled = cfg.terminal.ime;
    let cursor_opacity = |value: f32| if value.is_finite() { value.clamp(0., 1.) } else { 1. };

    let mut resume_detector = session::ResumeDetector::default();
    let mut close_login = false;
    #[cfg(all(target_os = "linux", feature = "seatd"))]
    let mut verify_seat = None;
    let mut recovery_at = None;
    let mut recovery_delay = Duration::from_millis(100);

    // logind can revoke DRM master between the event poll and the flip.
    // Only a confirmed disable should bypass display recovery. Leave the
    // event queued for the normal suspend, acknowledgement and resume path.
    #[cfg(all(target_os = "linux", feature = "seatd"))]
    let seat_disabled_during_present = |error: &anyhow::Error| -> Result<bool> {
        let Some(seat) = &seat_session else { return Ok(false) };
        if error.downcast_ref::<std::io::Error>().and_then(|e| e.raw_os_error()) != Some(libc::EACCES) {
            return Ok(false);
        }
        let mut seat = seat.borrow_mut();
        seat.dispatch()?;
        Ok(!seat.is_active())
    };

    let mut pacing = drm::pacing::Pacing::default();
    let mut image_changed: Option<Instant> = None;
    let mut in_memory = false;
    // The helpers of the startup above keep normal priority.
    utils::priority::raise_thread("main");
    'main_loop: loop {
        let gl = renderer.gl();
        // Adjust available rect for tab bar (when 2+ tabs, reserve space at bottom)
        let tab_bar_visible = tab_mgr.tab_count() > 1;
        available_rect = pane::PaneRect::new(
            margin_x,
            margin_y,
            screen_w as f32 - margin_x * 2.0,
            screen_h as f32 - margin_y * 2.0 - if tab_bar_visible { cell_h + 6.0 } else { 0.0 },
        );

        // When tab bar visibility changes, relayout all tabs to fit the new available area
        if tab_bar_visible != prev_tab_bar_visible {
            prev_tab_bar_visible = tab_bar_visible;
            tab_mgr.relayout_all(available_rect);
            tab_mgr.resize_all_terminals_to_rects(cell_w, cell_h);
        }

        // Compute pane-aware mouse offsets before borrowing term
        let (mouse_offset_x, mouse_offset_y) = if tab_mgr.active_tab().pane_count() > 1
            && tab_mgr.active_tab().zoomed_pane.is_none()
        {
            let ap = tab_mgr.active_tab().active_pane();
            (ap.rect.x as f64, ap.rect.y as f64)
        } else {
            (margin_x as f64, margin_y as f64)
        };
        // Capture pane hit-test data for mouse routing (before borrowing term)
        let multi_pane_mouse = tab_mgr.active_tab().pane_count() > 1
            && tab_mgr.active_tab().zoomed_pane.is_none();
        pane_hit_rects.clear();
        if multi_pane_mouse {
            pane_hit_rects.extend_from_slice(&tab_mgr.active_tab().layout.tiles);
        }
        let current_active_pid = tab_mgr.active_pane_id();
        if url_menu.as_ref().is_some_and(|menu| menu.owner != current_active_pid) {
            url_menu = None;
            needs_redraw = true;
        }
        if let Some((_, deadline, _)) = pending_paste.take_if(|(pane, until, _)| {
            *pane != current_active_pid || *until <= Instant::now() || !restore.master
                || trial_until.is_some() || !cfg.terminal.confirm_multiline_paste
        }) {
            toast_notifications.retain(|t| t.show_until != deadline);
            needs_redraw = true;
        }
        if let Some(close) = pending_close.take_if(|c| {
            let tab = tab_mgr.active_tab();
            !restore.master || trial_until.is_some() || !cfg.terminal.confirm_close_tab
                || c.active != current_active_pid || c.deadline <= Instant::now()
                || tab_mgr.tabs.len() < 2 || c.panes.len() != tab.panes.len()
                || !c.panes.iter().all(|id| tab.panes.contains_key(id))
        }) {
            toast_notifications.retain(|t| t.show_until != close.deadline);
            needs_redraw = true;
        }
        let interrupted = |id: pane::PaneId| {
            !restore.master || mouse_pane != Some(current_active_pid)
                || trial_until.is_some() || notification_panel_open
                || tab_mgr.active_tab().panes.get(&id).is_none_or(|p| {
                    p.terminal.scroll_offset == 0 || p.terminal.mouse_mode_enabled()
                        || p.terminal.grid.is_alternate_screen()
                })
        };
        glide.take_if(|g| interrupted(g.pane));
        if let Some(slide) = history_slide.take_if(|s| interrupted(s.pane)) {
            slide.finish(&mut tab_mgr);
            needs_redraw = true;
        }
        if mouse_pane != Some(current_active_pid) {
            let changed = mouse_pane.is_some() && restore.master;
            // Focus moved during a drag (keybind, swipe, pane exit). Give the
            // old pane's app the releases it is waiting for and start fresh,
            // so the new pane neither extends a selection nor gets a release.
            let old = mouse_pane.and_then(|id| {
                tab_mgr.tabs.iter().flat_map(|tab| tab.panes.values()).find(|pane| pane.id == id)
            });
            if let Some(old) = old {
                pointer.focus_changed(&old.terminal);
            } else {
                pointer = Default::default();
            }
            if let Some(kb) = &mut evdev_keyboard { kb.cancel_gesture(); }
            if changed {
                if let Some(pane) = old { let _ = pane.terminal.send_focus_event(false); }
                let _ = tab_mgr.active_terminal().send_focus_event(true);
            }
            pending_input.retain(|event| !matches!(event,
                input::evdev::InputEvent::Mouse(input::MouseEvent::Gesture(..))));
            mouse_pane = Some(current_active_pid);
        }

        // Borrow the active terminal for this iteration.
        // The borrow is released at the end of each iteration (or via `continue 'main_loop`).
        let term = tab_mgr.active_terminal_mut();

        // Poll for session events (VT switching)
        #[cfg(all(target_os = "linux", feature = "seatd"))]
        if let Some(ref seat_session) = seat_session {
            // Dispatch libseat events (drop borrow before processing events).
            seat_session.borrow_mut().dispatch()?;

            // Drain events first to avoid holding a RefCell borrow while handling them.
            let mut seat_events = Vec::new();
            loop {
                let event = { seat_session.borrow().try_recv_event() };
                if let Some(event) = event {
                    seat_events.push(event);
                } else {
                    break;
                }
            }

            // Enable can precede the kernel VT update. The seat need not
            // generate another event when the target VT becomes visible.
            if seat_events.is_empty() && !restore.master && Instant::now() >= next_master_retry
                && seat_session.borrow().is_active() && target_vt.is_none_or(drm::is_vt_active)
            {
                seat_events.push(session::SessionEvent::Enable);
            }
            for event in seat_events {
                match event {
                    session::SessionEvent::Disable { needs_ack } => {
                        // Session disabled (VT switched away).
                        info!("libseat: session disabled");

                        pointer.cancel(term);
                        // Send focus out event to terminal applications.
                        if let Err(e) = term.send_focus_event(false) {
                            log::debug!("Failed to send FocusOut event: {}", e);
                        }

                        mouse_mods = Default::default();
                        // Suspend input devices.
                        if let Some(ref mut evdev) = evdev_keyboard {
                            pending_input.clear();
                            key_owners.clear();
                            search_keys.clear();
                            compose.reset();
                            evdev.suspend();
                        }

                        // Drop DRM master on Disable so other VTs (e.g., getty@tty1) can render.
                        // With libseat, master is managed by the seat daemon automatically.
                        if restore.master { scanout.reset(&drm_device); }
                        if restore.master && !seatd_manages_drm {
                            if let Err(e) = drm_device.drop_master() {
                                log::warn!("Failed to drop DRM master: {}", e);
                            }
                        }
                        restore.master = false;
                        if needs_ack { seat_session.borrow_mut().ack_disable(); }
                    }
                    session::SessionEvent::Enable => {
                        // Session enabled (VT acquired, or resume from suspend).
                        info!("libseat: session enabled");

                        // Ensure our target VT is actually active before taking DRM master.
                        // If not active, defer to avoid stealing the visible console.
                        let vt_active = match target_vt {
                            Some(vt) => {
                                let active = drm::is_vt_active(vt);
                                if !active {
                                    info!(
                                        "VT{} is not active (current: {:?}), deferring",
                                        vt,
                                        drm::get_active_vt()
                                    );
                                }
                                active
                            }
                            None => seat_session.borrow().is_active(),
                        };

                        if !vt_active {
                            // Keep input suspended until we're actually active.
                            // Do not hold DRM master or modeset while inactive.
                            restore.master = false;
                            if !seatd_manages_drm {
                                if let Err(e) = drm_device.drop_master() {
                                    log::debug!("Failed to drop DRM master: {}", e);
                                }
                            }
                            continue;
                        }

                        // Resume input devices (only when active).
                        if let Some(ref mut evdev) = evdev_keyboard {
                            evdev.resume();
                        }

                        if !restore.master {
                            if seatd_manages_drm {
                                // libseat manages DRM master - just mark as held.
                                info!("libseat: session active, DRM master assumed");
                            } else {
                                // Acquire DRM master only when VT is foreground.
                                if let Err(e) = drm_device.set_master() {
                                    log::warn!("Failed to acquire DRM master: {}", e);
                                    restore.master = false;
                                    continue;
                                }
                            }
                        }
                        restore.master = true;
                        cursor_restore_pending = true;
                        needs_redraw = true;

                        scanout.require_modeset();

                        // Invalidate GPU textures (may have been lost during suspend).
                        glyph_atlas.invalidate();
                        emoji_atlas.invalidate();
                        if !egl_context.context_lost() { image_renderer.invalidate_all(gl); }
                        info!("GPU textures invalidated for re-upload");

                        // Send focus in event to terminal applications.
                        if let Err(e) = term.send_focus_event(true) {
                            log::debug!("Failed to send FocusIn event: {}", e);
                        }
                    }
                }
            }
            // A logind restart can revoke both input and DRM without a
            // libseat disconnect. Never fall back to privileged direct access.
            // Give a concurrent VT switch time to deliver its disable event.
            let failed = seat_session.borrow_mut().take_release_failure();
            let foreground = || restore.master && seat_session.borrow().is_active()
                && target_vt.is_some_and(drm::is_vt_active);
            if let Some(deadline) = verify_seat {
                if !restore.master {
                    verify_seat = None;
                } else if Instant::now() >= deadline {
                    verify_seat = None;
                    if foreground() && drm_device.master_denied() {
                        warn!("Seat control lost, returning to the login terminal");
                        restore.master = false;
                        break 'main_loop;
                    }
                }
            } else if failed && foreground() && drm_device.master_denied() {
                verify_seat = Some(Instant::now() + Duration::from_secs(1));
            }
        }

        #[cfg(target_os = "linux")]
        if let Some(ref mut vt_switcher) = vt_switcher {
            // Poll for VT switch signals (SIGUSR1/SIGUSR2 via signalfd).
            while let Some(event) = vt_switcher.poll() {
                match event {
                    drm::VtEvent::Release => {
                        // Kernel requests us to release the VT.
                        info!("VT release requested");

                        pointer.cancel(term);
                        // Send focus out event to terminal applications.
                        if let Err(e) = term.send_focus_event(false) {
                            log::debug!("Failed to send FocusOut event: {}", e);
                        }

                        mouse_mods = Default::default();
                        // Suspend input devices before releasing VT.
                        if let Some(ref mut evdev) = evdev_keyboard {
                            pending_input.clear();
                            key_owners.clear();
                            search_keys.clear();
                            compose.reset();
                            evdev.suspend();
                        }

                        if restore.master { scanout.reset(&drm_device); }
                        if restore.master {
                            if let Err(e) = drm_device.drop_master() {
                                warn!("Cannot release DRM master: {e}");
                                vt_switcher.refuse_release();
                                if let Some(evdev) = &mut evdev_keyboard { evdev.resume(); }
                                let _ = term.send_focus_event(true);
                                continue;
                            }
                            restore.master = false;
                        }
                        // Acknowledge release - this allows the VT switch to proceed.
                        if let Err(e) = vt_switcher.ack_release() {
                            log::warn!("Failed to acknowledge VT release: {}", e);
                        }
                    }
                    drm::VtEvent::Acquire => {
                        // Kernel grants us the VT (or resume from suspend).
                        // A queued signal is not proof of VT ownership.
                        if !vt_switcher.is_focused() {
                            warn!("Ignoring VT acquire while inactive");
                            continue;
                        }
                        vt_switcher.enable_graphics()?;
                        info!("VT acquire");

                        // Resume input devices.
                        if let Some(ref mut evdev) = evdev_keyboard {
                            evdev.resume();
                        }

                        if !restore.master {
                            if let Err(e) = drm_device.set_master() {
                                log::warn!("Failed to acquire DRM master: {}", e);
                            } else {
                                restore.master = true;
                                cursor_restore_pending = true;
                                needs_redraw = true;
                            }
                        }
                        vt_switcher.acquired();

                        scanout.require_modeset();

                        // Invalidate GPU textures (may have been lost during suspend).
                        glyph_atlas.invalidate();
                        emoji_atlas.invalidate();
                        if !egl_context.context_lost() { image_renderer.invalidate_all(gl); }
                        info!("GPU textures invalidated for re-upload");

                        // Send focus in event to terminal applications.
                        if let Err(e) = term.send_focus_event(true) {
                            log::debug!("Failed to send FocusIn event: {}", e);
                        }
                    }
                }
            }
        }

        // Check for shutdown signal (SIGTERM/SIGINT/SIGHUP)
        if drm::shutdown_requested() {
            info!("Received shutdown signal, shutting down gracefully...");
            break;
        }

        let _ = term;
        // Drain system messages still addressed to the original login PTY
        // so writers cannot block after the shell moved to its own PTY.
        if let Some(anchor) = &mut login_anchor {
            let mut bytes = [0; 4096];
            if let Ok(n) = anchor.read(&mut bytes) {
                // A write to the login terminal is text, never commands for
                // the pane's escape parser or input for its foreground job.
                if n > 0 && !notification_muted && toast_notifications.len() < 50 {
                    let body: String = String::from_utf8_lossy(&bytes[..n]).chars()
                        .map(|c| if c.is_control() { ' ' } else { c }).take(512).collect();
                    if !body.trim().is_empty() {
                        toast_notifications.push(ToastEntry {
                            live: None,
                            owner: anchor.logged_in_uid(),
                            title: "Login terminal".into(),
                            body,
                            urgency: 1,
                            show_until: Instant::now() + Duration::from_secs(5),
                        });
                        needs_redraw = true;
                    }
                }
            }
        }
        if login_anchor.as_ref().is_some_and(|pty| !pty.is_alive()) {
            close_login = true;
        } else if persistent_login && login_anchor.is_none() && tab_mgr.tabs.len() == 1
            && tab_mgr.active_tab().pane_count() == 1 && !close_login
        {
            match tab_mgr.active_terminal_mut().start_session() {
                Ok(Some(anchor)) => {
                    login_anchor = Some(anchor);
                    info!("Started shared login session");
                }
                Ok(None) => {}
                Err(e) => warn!("Cannot start shared login: {e}"),
            }
        }
        if std::mem::take(&mut close_login) {
            // Explicit close of the last service pane has the same lifetime
            // as logout. Release its PTY and let login close PAM before reuse.
            tab_mgr.close_all();
            drop(login_anchor.take());
            terminal::pty::finish_reaping();
        }
        let reaped = tab_mgr.reap_finished(available_rect);
        if tab_mgr.tabs.is_empty() || reaped.changed {
            if tab_mgr.tabs.is_empty() {
                if !persistent_login { break 'main_loop; }
                rapid_failures = login_failures(rapid_failures,
                    reaped.failed && login_anchor.is_none(), login_started.elapsed());
                anyhow::ensure!(rapid_failures < 5, "Login child failed five times in rapid succession");
                if login_anchor.take().is_some() { terminal::pty::finish_reaping(); }
                // Administrators may set LOGIN_TIMEOUT in login.defs. Replace the
                // last login PTY without tearing down the VT and scanout.
                if let Some(delay) = next_login.checked_duration_since(Instant::now()) { std::thread::sleep(delay); }
                login_started = Instant::now();
                next_login = login_started + Duration::from_secs(1);
                if drm::shutdown_requested() { break 'main_loop; }
                let mut login = terminal::Terminal::spawn((grid_cols, grid_rows),
                    (cell_w as u32, cell_h as u32), cfg.terminal.scrollback_lines, &cfg.terminal.term_env, primary_env, None)?;
                show_issue(&mut login);
                configure_terminal(&mut login, &cfg, cell_w, cell_h);
                available_rect.height = (screen_h as f32 - margin_y * 2.0).max(0.);
                prev_tab_bar_visible = false;
                if let Some(buffer) = spare_fbo.take() {
                    if !egl_context.context_lost() { buffer.destroy(gl); }
                }
                spare_expiry = None;
                tab_mgr.new_tab(login, available_rect);
                profiles.history.clear();
                confirmed_outputs.clear();
                previous_output = None;
                if trial_until.is_some() { display_request = Some(Request::Restore); }
                pending_input.clear();
                key_owners.clear();
                search_keys.clear();
                compose.reset();
                toast_notifications.clear();
                pending_paste = None;
                pending_close = None;
                pending_swap = None;
                key_mode = None;
                ime_states.clear();
                // A quick relogin (even by the same UID) must get a fresh
                // input method. Drop the private launchers and discard any
                // in-flight connection without blocking the login prompt.
                ime_buses.clear();
                pending_ime = None;
                mouse_mods = Default::default();
                input_since = latency::monotonic_usec().unwrap_or(0);
                if let Some(kb) = &mut evdev_keyboard {
                    kb.reset_transient_input();
                }
                if let Some(kb) = &keyboard {
                    kb.discard_input();
                }
                notification_muted = false;
                cfg.terminal.ime = ime_enabled;
                notification_panel_scroll = 0;
                panel_targets.clear();
                notification_panel_open = false;
                pointer = Default::default();
                screenshot_request = None;
            }
            tab_mgr.resize_all_terminals_to_rects(cell_w, cell_h);
            for pane in tab_mgr.active_tab_mut().panes.values_mut() { pane.terminal.mark_all_dirty(); }
            needs_redraw = true;
            continue 'main_loop;
        }
        // System suspend can lose scanout without ever changing VT or
        // emitting a seat event. Reuse the monitor re-probe on VT return.
        // While away, only the normal acquisition path can restore output.
        if resume_detector.resumed() && restore.master
            && vt_switcher.as_ref().map_or_else(|| target_vt.is_none_or(drm::is_vt_active), |vt| vt.is_focused())
        {
            info!("System resumed, refreshing active console");
            if let Some(kb) = &mut evdev_keyboard { kb.reset_transient_input(); }
            mouse_mods = Default::default();
            let term = tab_mgr.active_terminal_mut();
            pointer.cancel(term);
            pending_input.clear();
            key_owners.clear();
            search_keys.clear();
            compose.reset();
            if let Some((_, deadline)) = pending_swap.take() {
                toast_notifications.retain(|t| t.show_until != deadline);
            }
            if let Some((_, deadline, _)) = pending_paste.take() {
                toast_notifications.retain(|t| t.show_until != deadline);
            }
            if let Some(close) = pending_close.take() {
                toast_notifications.retain(|t| t.show_until != close.deadline);
            }
            scanout.require_modeset();
            cursor_restore_pending = true;
            glyph_atlas.invalidate();
            emoji_atlas.invalidate();
            if !egl_context.context_lost() { image_renderer.invalidate_all(gl); }
            for pane in tab_mgr.active_tab_mut().panes.values_mut() {
                pane.terminal.mark_all_dirty();
            }
            needs_redraw = true;
        }
        // Skip most processing if we don't have DRM master (VT switched away)
        if !restore.master {
            virtual_repaint = None;
            if Instant::now() >= next_master_retry {
                next_master_retry = Instant::now() + Duration::from_millis(250);
                if let Some(vt) = vt_switcher.as_ref().filter(|vt| vt.is_focused()) {
                    vt.enable_graphics()?;
                    if drm_device.set_master().is_ok() {
                        restore.master = true;
                        scanout.require_modeset();
                        cursor_restore_pending = true;
                        if let Some(evdev) = &mut evdev_keyboard { evdev.resume(); }
                        glyph_atlas.invalidate();
                        emoji_atlas.invalidate();
                        if !egl_context.context_lost() { image_renderer.invalidate_all(gl); }
                        tab_mgr.active_terminal_mut().mark_all_dirty();
                        needs_redraw = true;
                        continue;
                    }
                }
            }
        } else if egl_context.context_lost() {
            pointer.cancel(tab_mgr.active_terminal());
            // Input already queued behind a blocked key bypasses input_since.
            // Do not restart an interrupted drag after rebuilding the display.
            pending_input.retain(|event| !matches!(event, input::evdev::InputEvent::Mouse(_)));
            if let Some(kb) = &mut evdev_keyboard { kb.cancel_gesture(); }
        }
        // A blocked display must not block PTY writers. Drain output and
        // service VT events between attempts without shortening the backoff.
        let display_wait = if !restore.master {
            Some(next_master_retry)
        } else if egl_context.context_lost() {
            recovery_at.filter(|at| *at > Instant::now())
        } else {
            None
        };
        if let Some(mut until) = display_wait {
            tab_mgr.update_visibility(false);
            tab_mgr.process_all_pty(false, glyph_atlas.ascent.round() as u32);
            idle_fds.clear();
            if let Some(vt) = &vt_switcher { idle_fds.push(read_pollfd(vt.as_raw_fd())); }
            #[cfg(all(target_os = "linux", feature = "seatd"))]
            if let Some(seat) = &seat_session {
                if let Ok(fd) = seat.borrow_mut().get_fd() { idle_fds.push(read_pollfd(fd)); }
            }
            if let Some(anchor) = &login_anchor { idle_fds.push(read_pollfd(anchor.output_fd())); }
            poll_terminals(&mut idle_fds, &tab_mgr, false);
            let now = Instant::now();
            for pane in tab_mgr.tabs.iter().flat_map(|t| t.panes.values()) {
                if let Some(at) = pane.terminal.file_wait(&mut idle_fds, now) {
                    until = until.min(at);
                } else if pane.terminal.has_buffered_output() {
                    until = now;
                }
            }
            wait_for_terminals(&mut idle_fds, until, &tab_mgr);
            if drm::shutdown_requested() {
                info!("Shutdown signal received while display unavailable, exiting...");
                break;
            }
            continue;
        }
        if egl_context.context_lost() {
            let rebuilt = egl_context.rebuild(|egl| {
                let fresh = gpu::GlRenderer::new(egl)?;
                fresh.set_viewport(0, 0, display_config.width as i32, display_config.height as i32);
                let programs = gpu::Renderers::new(fresh.gl(), lcd_mode)?;
                glyph_atlas.restore_texture(fresh.gl())?;
                Ok((fresh, programs))
            });
            recovery_at = Some(Instant::now() + recovery_delay);
            recovery_delay = (recovery_delay * 2).min(Duration::from_secs(2));
            let (fresh, programs) = match rebuilt {
                Ok(ready) => ready,
                Err(e) => {
                    let now = Instant::now();
                    if last_present_warning.is_none_or(|last| now.duration_since(last) >= Duration::from_secs(5)) {
                        warn!("EGL recovery failed, keeping sessions active: {e:#}");
                        last_present_warning = Some(now);
                    }
                    continue;
                }
            };
            renderer = fresh;
            gpu::Renderers {
                text: text_renderer, ui: ui_renderer, image: image_renderer,
                emoji: emoji_renderer, curly: curly_renderer,
            } = configure_renderers(programs, &cfg, display_config.rotation);
            emoji_atlas.forget_texture();
            fbo = None;
            blitter = None;
            compiler_release = Some(Instant::now() + Duration::from_secs(2));
            spare_fbo = None;
            spare_expiry = None;
            blit_history = Default::default();
            previous_layout.clear();
            previous_background = None;
            edit_history = None;
            for tab in &mut tab_mgr.tabs {
                for pane in tab.panes.values_mut() {
                    pane.terminal.mark_all_dirty();
                    pane.terminal.grid.mark_images_dirty();
                }
            }
            present_retry = None;
            failed_frames = 0;
            needs_redraw = true;
            // Never replay typing from a blind interval into a newly visible prompt.
            input_since = latency::monotonic_usec().unwrap_or(0);
            if let Some(kb) = &mut evdev_keyboard { kb.cancel_repeat(); }
            if let Some(kb) = &keyboard { kb.discard_input(); }
            info!("Restored EGL context and invalidated all panes");
            continue;
        }
        if cursor_restore_pending {
            // A monitor may have been replaced while another VT owned DRM.
            confirmed_outputs.clear();
            profiles.history.clear();
            scanout.invalidate_route();
            if let Some(old) = &mut trial_origin { old.forget_mode(); }
            if let Some(old) = &mut previous_output { old.forget_mode(); }
            display_request = Some(Request::Resume);
            cursor_restore_pending = false;
            mouse_hidden = !pointer_present;
            idle_hidden = false;
            last_pointer_activity = Instant::now();
            if hw_cursor.is_none() { hw_cursor = drm::HardwareCursor::new(&drm_device, display_config.crtc_handle, display_config.rotation); }
            if pointer_present {
                let pos = display_config.cursor_position(mouse_x, mouse_y);
                if !drm::HardwareCursor::position(&mut hw_cursor, pos, true) { needs_redraw = true; }
            } else if let Some(cursor) = &hw_cursor {
                cursor.hide();
            }
        }
        // Cursor blink update
        let now = std::time::Instant::now();
        if now.duration_since(last_blink_toggle).as_millis() >= CURSOR_BLINK_INTERVAL_MS as u128 {
            cursor_blink_visible = !cursor_blink_visible;
            last_blink_toggle = now;
            needs_redraw |= tab_mgr.active_terminal().cursor_blinks_in_view();
        }
        if now.duration_since(last_text_blink) >= Duration::from_millis(CURSOR_BLINK_INTERVAL_MS) {
            text_blink_visible = !text_blink_visible;
            last_text_blink = now;
            let tab = tab_mgr.active_tab_mut();
            for pane in tab.panes.values_mut() {
                if tab.zoomed_pane.is_none_or(|id| pane.id == id) {
                    needs_redraw |= pane.terminal.mark_visible_blinking_rows();
                }
            }
        }

        let tab_count = tab_mgr.tab_count();
        let has_tabs = tab_count > 1;
        let tab_name = tab_mgr.active_tab().name.clone();
        if pointer.tab.take_if(|drag| !drag.valid(&tab_mgr)).is_some() {
            needs_redraw = true;
        }
        let has_split = tab_mgr.active_tab().pane_count() > 1;
        let can_join = !has_split && tab_mgr.active_tab > 0;
        let can_swap = has_split && !tab_mgr.is_zoomed();
        if pointer.divider.take_if(|drag| !can_swap || !drag.valid(&tab_mgr.active_tab().layout)).is_some() {
            pointer.clicks = Default::default();
            needs_redraw = true;
        }
        if let Some((_, deadline)) = pending_swap.take_if(|(id, until)| {
            !can_swap || *id != tab_mgr.active_pane_id() || *until <= Instant::now()
                || !restore.master || trial_until.is_some()
        }) {
            toast_notifications.retain(|t| t.show_until != deadline);
            needs_redraw = true;
        }
        let mut term = tab_mgr.active_terminal_mut();
        // Config hot-reload (Linux only)
        #[cfg(target_os = "linux")]
        {
            if config_watchers.iter().any(|watcher| watcher.check_reload()) {
                config_watchers = config::ConfigWatcher::loaded_layers();
                info!("Config file change detected, reloading...");
                let owner = if is_root { term.logged_in_uid() } else { None };
                let mut notify_reload = |title: &str, body: &str, urgency| {
                    let deadline = Instant::now() + Duration::from_secs(4);
                    if let Some(previous) = reload_deadline.replace(deadline) {
                        toast_notifications.retain(|entry| entry.show_until != previous);
                    }
                    toast_notifications.push(ToastEntry {
                        live: None,
                        owner, title: title.into(), body: body.into(), urgency,
                        show_until: deadline,
                    });
                };
                needs_redraw = true;
                let Ok((mut new_cfg, warnings)) = config::Config::reload() else {
                    notify_reload("Config not applied", "Run bcon --check-config", 2);
                    warn!("Keeping previous configuration after reload failure");
                    continue 'main_loop;
                };

                // The font size takes effect at startup. A changed value must not
                // appear at the next console switch, on top of the zoom.
                new_cfg.font.size = cfg.font.size;
                new_cfg.appearance.scale = cfg.appearance.scale;

                bindings = Bindings::new(&new_cfg.keybinds);
                key_tables = KeyTable::load(&new_cfg);
                key_mode = None;
                if let Some(kb) = &mut evdev_keyboard {
                    kb.display_keys.configure(&new_cfg.keybinds);
                    kb.reload(&new_cfg.keyboard, &new_cfg.mouse, &new_cfg.touchpad);
                }
                for tab in &mut tab_mgr.tabs {
                    for pane in tab.panes.values_mut() {
                        configure_terminal(&mut pane.terminal, &new_cfg, cell_w, cell_h);
                        pane.terminal.grid.mark_all_dirty();
                    }
                }

                let restart_display = new_cfg.display.rotation != cfg.display.rotation
                    || new_cfg.display.resolution != cfg.display.resolution
                    || new_cfg.display.outputs != cfg.display.outputs
                    || new_cfg.display.primary != cfg.display.primary;
                if restart_display {
                    warn!("Display profiles changed. Restart bcon to apply.");
                }
                profiles.settings.prefer_external = new_cfg.display.prefer_external;
                configure_text(&mut text_renderer, &new_cfg);
                config_bg = new_cfg.appearance.background_rgb();
                previous_background = None;
                cfg = new_cfg;
                ime_enabled = cfg.terminal.ime;

                let title = if warnings > 0 { "Config reloaded with warnings" } else { "Config reloaded" };
                let body = if restart_display { "Restart for display changes" }
                    else if warnings > 0 { "Run bcon --check-config" }
                    else { "Live settings updated" };
                notify_reload(title, body, u8::from(warnings > 0));
                info!("Config reload complete");
                continue 'main_loop;
            }
        }

        // A missing probe is inconclusive. Never tear down a working output
        // because a single enumeration failed.
        let hotplug = hotplug_monitor.as_mut().is_some_and(|m| m.poll().is_some());
        if let Some(deadline) = trial_until {
            if Instant::now() >= deadline || (trial_seconds > 0 && scanout.recovering()) || display_request == Some(Request::Resume) {
                display_request = Some(Request::Restore);
            }
        }
        let manual_probe = scanout.deadline().is_none()
            && matches!(display_request, Some(Request::Next | Request::Restore | Request::Safe));
        let accepting = display_request == Some(Request::Confirm);
        let mut verified = false;
        let mut uncertain = Vec::new();
        if hotplug || (display_request.is_some() && scanout.deadline().is_none())
            || probe_retry.is_some_and(|when| Instant::now() >= when)
            || output_retry.is_some_and(|when| Instant::now() >= when)
        {
            // A change notification already reflects the kernel probe. Keep
            // explicit requests and recovery retries able to refresh stale modes.
            let probe = |force| drm::hotplug::probe(&drm_device, &last_connector_snapshot, force);
            if let Ok((mut snapshot, mut unreadable)) = probe(!hotplug).or_else(|_| probe(true)) {
                if snapshot.iter().any(|s| s.connected && !s.has_edid()
                    && last_connector_snapshot.iter().any(|old| old.handle == s.handle && old.has_edid()))
                {
                    if let Ok(fresh) = probe(true) { (snapshot, unreadable) = fresh; }
                }
                verified = true;
                uncertain = unreadable;
                probe_retry = (!uncertain.is_empty()).then(|| Instant::now() + Duration::from_secs(1));
                let active = snapshot.iter().find(|s| s.handle == display_config.connector_handle);
                let disconnected = !uncertain.contains(&display_config.connector_handle)
                    && active.is_none_or(|s| !s.connected);
                if accepting && uncertain.contains(&display_config.connector_handle) {
                    display_request = Some(Request::Restore);
                }
                // Consume concurrent device removals before deciding whether the
                // user can approve a newly preferred display.
                if hotplug && trial_until.is_none() {
                    if let Some(kb) = &mut evdev_keyboard {
                        kb.process_raw_events(&mut pending_input, input_since, false, || {
                            vt_switcher.as_ref().filter(|vt| vt.kernel_input()).and_then(|vt| vt.keyboard_flags())
                        });
                    }
                }
                let changes = drm::hotplug::detect_changes(&last_connector_snapshot, &snapshot);
                if changes.has_changes() {
                    changes.log();
                    let invalidated = profiles.update(&snapshot, &changes);
                    confirmed_outputs.retain(|(h, _, _, _)| !invalidated.contains(h));
                    failed_modes.forget(&invalidated);
                    if invalidated.contains(&display_config.connector_handle) {
                        scanout.invalidate_route();
                        display_request = Some(if trial_until.is_some() { Request::Restore } else { Request::Reconfigure });
                    }
                    if let Some(old) = &mut trial_origin { old.disconnected(&changes, &invalidated); }
                    if previous_output.as_mut().is_some_and(|old| old.disconnected(&changes, &invalidated)) {
                        previous_output = None;
                    }
                }
                let bad_link = drm::atomic::bad_link(&drm_device, &display_config);
                if bad_link && output_retry.is_none() {
                    failed_modes.record(display_config.connector_handle.into(), display_config.mode, Instant::now());
                }
                if disconnected
                    || (bad_link && !manual_probe)
                    || (output_retry.is_some() && !manual_probe)
                {
                    display_request = Some(if trial_until.is_some() { Request::Restore } else { Request::Recover });
                } else if !safe_start && display_request.is_none() && evdev_keyboard.as_ref().is_some_and(|kb| kb.can_confirm_display())
                    && trial_until.is_none() && cfg.display.auto_switch
                {
                    display_request = profiles.newly_preferred(display_config.connector_handle, &snapshot, &last_connector_snapshot, &changes)
                        .map(Request::Prefer);
                }
                last_connector_snapshot = snapshot;
            } else {
                probe_retry = Some(Instant::now() + Duration::from_secs(1));
                if accepting { display_request = Some(Request::Restore); }
                if output_retry.is_some() { display_request = Some(Request::Recover); }
            }
        }
        if scanout.deadline().is_none() {
            if matches!(display_request, Some(Request::Prefer(_)))
                && !evdev_keyboard.as_ref().is_some_and(|kb| kb.can_confirm_display()) {
                display_request = None;
            }
            let prior_rotation = display_config.rotation;
            let mut draw_trial = |next: &drm::DisplayConfig, seconds: u64| {
                let w = next.logical_width();
                let h = next.logical_height();
                text_renderer.set_rotation(next.rotation);
                let port = last_connector_snapshot.iter().find(|c|c.handle==next.connector_handle)
                    .map_or("",|c|c.port.as_str());
                let label = format!("{port}  {}x{}  {} Hz  {} deg", next.width, next.height, next.mode.vrefresh(), next.rotation);
                let countdown = format!("Reverting in {seconds}s");
                text_renderer.begin();
                for (line, msg) in [label.as_str(), "F12  Keep", "Esc  Revert", &countdown].iter().enumerate() {
                    for ch in msg.chars() { glyph_atlas.ensure_glyph(ch); }
                    let x = (w as f32 - msg.len() as f32 * cell_w).max(0.) / 2.;
                    let y = h as f32 / 2. + (line as f32 - 1.) * cell_h * 1.4;
                    text_renderer.push_text_with_bg(msg, x, y, [1.;4], [0.;3], &glyph_atlas);
                }
                glyph_atlas.upload_if_dirty(gl);
                text_renderer.flush(gl, &glyph_atlas, w, h);
                text_renderer.set_rotation(prior_rotation);
            };
            if let Some(deadline) = trial_until.filter(|_| display_request.is_none()) {
                let seconds = deadline.saturating_duration_since(Instant::now()).as_secs() + 1;
                // A Bochs retry can clear the confirmation prompt. Repaint
                // without waiting for the next tick or extending the deadline.
                if trial_seconds > 0 && (scanout.take_repaint() || seconds < trial_seconds) {
                    trial_seconds = seconds;
                    let update = (|| -> Result<()> {
                        gpu::Fbo::unbind(gl);
                        renderer.set_viewport(0, 0, display_config.width as i32, display_config.height as i32);
                        renderer.clear(0., 0., 0., 1.);
                        draw_trial(&display_config, seconds);
                        egl_context.swap_buffers()?;
                        let frame = drm::scanout::Frame::new(&drm_device, gbm_surface.lock_front_buffer()?)?;
                        scanout.present(&drm_device, &display_config, frame)
                    })();
                    if let Err(err) = update {
                        warn!("Display preview failed: {err}");
                        display_request = Some(Request::Restore);
                        continue 'main_loop;
                    }
                    if scanout.deadline().is_none() {
                        continue 'main_loop;
                    }
                }
            }
            if let Some(request) = display_request.take() {
                let confirming = request == Request::Confirm;
                // A probe on VT return can turn Resume into Reconfigure or Recover.
                let restoring_output = matches!(request, Request::Resume | Request::Reconfigure | Request::Recover);
                let reverting = trial_until.is_some() && request == Request::Restore;
                let target = if reverting { trial_origin.as_ref() } else { previous_output.as_ref() };
                let avoid_failed = request == Request::Recover && failed_modes.active(Instant::now());
                let options = if !verified { Vec::new() } else if confirming { vec![display_config.clone()] } else {
                    drm::output::candidates(&drm_device, &display_config, target,
                        request, &profiles, &failed_modes)
                };
                let safe = safe_start || matches!(request, Request::Safe | Request::Recover)
                    || (matches!(request, Request::Resume | Request::Reconfigure) && scanout.safe_mode())
                    || (request == Request::Restore && target.map_or(scanout.safe_mode(), |old| old.safe));
                let was_safe = scanout.safe_mode();
                let old = (!saved_crtcs.is_empty()).then_some(&display_config);
                let mut output = drm::output::Output {
                    device: &drm_device, gbm: &gbm_device, surface: &mut gbm_surface,
                    egl: &mut egl_context, renderer: &renderer, scanout, saved: saved_crtcs, retained: &mut fbo,
                };
                let mut preview = false;
                let mut activated = options.into_iter().find(|next| {
                    if uncertain.contains(&next.connector_handle)
                        || !last_connector_snapshot.iter().any(|s| s.connected && s.handle == next.connector_handle) {
                        return false;
                    }
                    if confirming { return true; }
                    if avoid_failed && failed_modes.contains(next.connector_handle.into(), next.mode) {
                        return false;
                    }
                    preview = evdev_keyboard.is_some() && output_retry.is_none()
                        && (matches!(request, Request::Next | Request::Prefer(_))
                            || (request == Request::Restore && !reverting && target.is_some_and(|t| !t.matches(next))))
                        && !confirmed_outputs.iter().any(|&(h, mode, rotation, features)| {
                            h == next.connector_handle && drm::hotplug::same_timing(&mode, &next.mode)
                                && rotation == next.rotation && features == safe
                        });
                    output.activate(old, next, safe, blitter.as_ref(), || {
                        if preview {
                            draw_trial(next, 15);
                        }
                        // Otherwise keep the neutral clear until a fresh frame.
                        // The retained FBO may belong to a previous login.
                    }).is_ok()
                });
                egl_context.check_window()?;
                if egl_context.context_lost() {
                    display_request = Some(request);
                    continue;
                }
                if reverting && activated.is_none() {
                    // Keep the origin while the probe is inconclusive. Suppress
                    // countdown frames and F12 once rollback has started.
                    if !verified || target.is_some_and(|old| old.unverified(&uncertain)) {
                        trial_seconds = 0;
                        trial_until = Some(Instant::now() + Duration::from_secs(1));
                        continue 'main_loop;
                    }
                    // The return cable may have been unplugged during the trial.
                    trial_until = None;
                    trial_origin = None;
                    display_request = Some(Request::Recover);
                    continue 'main_loop;
                }
                if let Some(next) = activated.take() {
                    // Recovery, VT resume or hotplug may win the first commit.
                    if pending_initial_modeset {
                        pending_initial_modeset = false;
                        startup.mark("modeset");
                        service.ready();
                    }
                    if confirming {
                        previous_output = trial_origin.take();
                        confirmed_outputs.push((next.connector_handle, next.mode, next.rotation, was_safe));
                        info!("Display confirmed");
                    } else if reverting {
                        info!("Display reverted");
                    } else if trial_until.is_none() && !matches!(request, Request::Recover | Request::Reconfigure)
                        && (safe != was_safe || next.connector_handle != display_config.connector_handle || !drm::hotplug::same_timing(&next.mode, &display_config.mode) || next.rotation != display_config.rotation) {
                        let old = drm::output::RestoreTarget::new(&display_config, was_safe);
                        if preview { trial_origin = Some(old); } else { previous_output = Some(old); }
                    }
                    pointer.cancel(term);
                    if let Some(kb) = &mut evdev_keyboard { kb.cancel_gesture(); }
                    display_config = next;
                    virtual_repaint = drm::hotplug::virtual_repaint_deadline(restoring_output,
                        display_config.connector_handle, &last_connector_snapshot);
                    if preview || trial_until.is_some() || output_retry.is_some() || restoring_output {
                        input_since = latency::monotonic_usec().unwrap_or(0);
                        pending_input.retain(|event| matches!(event, input::evdev::InputEvent::Key(k)
                            if input::evdev::check_vt_switch(k).is_some()
                                || (k.action == input::KeyAction::Release && key_owners.contains_key(&k.keycode))));
                        if let Some(kb) = &mut evdev_keyboard { kb.cancel_repeat(); }
                        if let Some(kb) = &keyboard {
                            kb.discard_input();
                        }
                    }
                    if preview {
                        trial_seconds = 15;
                        trial_until = Some(Instant::now() + Duration::from_secs(15));
                        info!("Waiting for display confirmation");
                        continue 'main_loop;
                    }
                    trial_until = None;
                    trial_origin = None;
                    let _ = term;
                    let rot = display_config.rotation;
                    text_renderer.set_rotation(rot);
                    ui_renderer.set_rotation(rot);
                    image_renderer.set_rotation(rot);
                    emoji_renderer.set_rotation(rot);
                    curly_renderer.set_rotation(rot);
                    screen_w = display_config.logical_width();
                    screen_h = display_config.logical_height();
                    let new_base = cfg.font_size(display_config.width, display_config.height);
                    if new_base != base_font_size {
                        // Keep the steps the user zoomed by.
                        base_font_size = new_base;
                        font_size_delta = font_size_delta.clamp(MIN_FONT_SIZE as i32 - base_font_size as i32, MAX_FONT_SIZE as i32 - base_font_size as i32);
                        let (new_cell_w, new_cell_h) = glyph_atlas.resize((base_font_size as i32 + font_size_delta) as f32);
                        cell_w = new_cell_w.max(1.0);
                        cell_h = new_cell_h.max(1.0);
                        emoji_atlas.resize(cell_h as u32);
                    }
                    grid_cols = ((screen_w as f32 - margin_x * 2.0) / cell_w).max(1.0) as usize;
                    grid_rows = ((screen_h as f32 - margin_y * 2.0) / cell_h).max(1.0) as usize;
                    available_rect.width = screen_w as f32 - margin_x * 2.0;
                    available_rect.height = screen_h as f32 - margin_y * 2.0
                        - if tab_bar_visible { cell_h + 6.0 } else { 0.0 };
                    tab_mgr.relayout_all(available_rect);
                    tab_mgr.resize_all_terminals_to_rects(cell_w, cell_h);
                    for tab in &mut tab_mgr.tabs {
                        for pane in tab.panes.values_mut() { pane.terminal.mark_all_dirty(); }
                    }
                    // Activation kept or replaced the attachment. Reset all
                    // content history so its first use clears every pixel.
                    debug_assert!(fbo.as_ref().is_none_or(|buffer|
                        buffer.size() == (display_config.width, display_config.height)));
                    if let Some(buffer) = spare_fbo.take() { buffer.destroy(gl); }
                    reuse_scroll = u64::from(display_config.width) * u64::from(display_config.height) <= 2 * 1024 * 1024;
                    spare_expiry = None;
                    blit_history = Default::default();
                    previous_layout.clear();
                    previous_background = None;
                    edit_history = None;
                    if let Some(kb) = &mut evdev_keyboard {
                        kb.set_rotation(display_config.rotation);
                        (mouse_x,mouse_y) = kb.resize_display(display_config.width, display_config.height, cfg.mouse.speed);
                    }
                    drop(hw_cursor.take());
                    mouse_hidden = !pointer_present;
                    idle_hidden = false;
                    last_pointer_activity = Instant::now();
                    hw_cursor = drm::HardwareCursor::new(&drm_device, display_config.crtc_handle, display_config.rotation);
                    if pointer_present {
                        let pos = display_config.cursor_position(mouse_x, mouse_y);
                        drm::HardwareCursor::position(&mut hw_cursor, pos, false);
                    } else if let Some(cursor) = &hw_cursor {
                        cursor.hide();
                    }
                    output_retry = None;
                    present_retry = None;
                    failed_frames = 0;
                    output_delay = Duration::from_millis(250);
                    needs_redraw = true;
                    continue 'main_loop;
                } else if restoring_output {
                    trial_until = None;
                    trial_origin = None;
                    if output_retry.is_none() { warn!("No usable display, waiting for reconnection"); }
                    output_retry = Some(Instant::now() + output_delay);
                    output_delay = (output_delay * 2).min(Duration::from_secs(5));
                } else {
                    info!("Display request {request:?} unavailable, retaining current output");
                }
            }
        }

        let blind = output_retry.is_some() || display_request == Some(Request::Recover);
        let mut had_input = false;
        // Use the same post-modeset bounds for overlay drawing and input.
        let tab_bar_y = screen_h as f32 - (cell_h + 6.0);
        let content_bottom = if tab_bar_visible { tab_bar_y.max(0.0) } else { screen_h as f32 };
        let panel_header = cell_h + 16.0;
        let panel_footer = cell_h + 8.0;
        let panel_item = cell_h * 2.0 + 4.0;
        let panel_rows = ((content_bottom - panel_header - panel_footer) / panel_item) as usize;
        let mut cursor_only = false;
        let queued = pending_input.len();
        if let Some(kb) = &mut evdev_keyboard {
            kb.process_raw_events(&mut pending_input, input_since, trial_until.is_some(), || {
                vt_switcher.as_ref().filter(|vt| vt.kernel_input()).and_then(|vt| vt.keyboard_flags())
            });
            if let Some(vt) = &mut vt_switcher {
                let need_kernel = !kb.typing_available();
                if login_vt.is_some() && vt.kernel_input() != need_kernel {
                    if need_kernel { vt.set_keyboard_locks(kb.keyboard_locks()); }
                    vt.select_kernel_input(need_kernel)?;
                    compose.reset();
                    if vt.kernel_input() {
                        mouse_mods = Default::default();
                        key_owners.clear();
                        search_keys.clear();
                        pending_input.retain(|event| !matches!(event, input::evdev::InputEvent::Key(_)));
                    }
                }
            }
        }
        // Check the whole batch. Replacing one pointer while another is
        // attached must not reveal a cursor hidden by keyboard input.
        let had_pointer = pointer_present;
        pointer_present = evdev_keyboard.as_ref().is_some_and(|kb| kb.has_pointer());
        if !pointer_present && !mouse_hidden {
            mouse_hidden = true;
            if let Some(cursor) = &hw_cursor { cursor.hide(); } else { needs_redraw = true; }
        } else if pointer_present && !had_pointer && mouse_hidden {
            last_pointer_activity = Instant::now();
            idle_hidden = false;
            mouse_hidden = false;
            let pos = display_config.cursor_position(mouse_x, mouse_y);
            if !drm::HardwareCursor::position(&mut hw_cursor, pos, true) { needs_redraw = true; }
        }
        // Drain libinput first so hotplug can flush duplicate kernel bytes
        // before any input is forwarded to a PTY.
        let read_tty = evdev_keyboard.is_none()
            || vt_switcher.as_ref().is_some_and(|vt| vt.kernel_input());
        if read_tty {
            if let Some(ref kb) = keyboard {
                match kb.read(&mut key_buf) {
                    Ok(0) => {}
                    Ok(_) if blind || trial_until.is_some() => (),
                    // Never send overlay input to the underlying shell.
                    Ok(n) if term.search.is_some() || term.copy_mode.is_some()
                        || notification_panel_open || url_menu.is_some() =>
                    {
                        if key_buf[..n].contains(&0x1b) {
                            if term.search.is_some() { term.end_search(); }
                            if term.copy_mode.is_some() { term.exit_copy_mode(); }
                            notification_panel_open = false;
                            url_menu = None;
                            needs_redraw = true;
                        }
                    }
                    Ok(n) => {
                        had_input = true;
                        term.follow_input();
                        if term.write_to_pty(&key_buf[..n]).is_ok() && key_buf[..n].contains(&0x16) {
                            term.note_paste_key();
                        }
                        needs_redraw = true;
                    }
                    Err(e) => {
                        log::warn!("Keyboard read error: {}", e);
                    }
                }
            }
        }

        let physical_input = evdev_keyboard.as_mut().is_some_and(|kb| std::mem::take(&mut kb.user_activity));
        if login_anchor.is_some() && (physical_input || had_input) && restore.master
            && Instant::now() >= next_session_input && vt_switcher.as_ref().is_some_and(|vt| vt.is_focused())
        {
            term.note_session_input();
            next_session_input = Instant::now() + Duration::from_secs(1);
        }

        if let Some(ref mut evdev_kb) = evdev_keyboard {
            // libinput bypasses the original login tty. logind uses that tty's
            // atime for idle accounting, even though the shell reads a PTY.
            #[cfg(all(target_os = "linux", feature = "seatd"))]
            if physical_input && !is_root
                && Instant::now() >= next_activity
                && seat_session.as_ref().is_some_and(|seat| seat.borrow().is_active())
            {
                next_activity = Instant::now() + Duration::from_secs(1);
                if let Err(e) = drm::device::record_console_input() {
                    if !activity_error { warn!("Cannot record console input: {e}"); }
                    activity_error = true;
                }
            }
            if let Some(action) = evdev_kb.display_keys.take(Instant::now()) {
                use input::display_keys::Action;
                info!("Display shortcut {action:?}");
                display_request = Some(match action {
                    Action::Next => Request::Next,
                    Action::Restore => Request::Restore,
                    Action::Safe => Request::Safe,
                });
            }
            if notification_panel_open || url_menu.is_some() || pointer.captured() {
                // A gesture begun during a grab or over an overlay must not
                // finish in a terminal after the owner releases the pointer.
                evdev_kb.cancel_gesture();
                pending_input.retain(|event| !matches!(event,
                    input::evdev::InputEvent::Mouse(input::MouseEvent::Gesture(..))));
            }
            if trial_until.is_some() || blind {
                mouse_mods = evdev_kb.mouse_modifiers();
                // Never replay a held confirmation key (or invisible input)
                // into the foreground process when the screen comes back.
                evdev_kb.cancel_repeat();
                // The physical button-up can arrive while input is suppressed.
                // Finish application drags at the last visible pointer position.
                pointer.cancel(term);
                evdev_kb.cancel_gesture();
            }
            if trial_until.is_some() {
                if display_request.is_some_and(|r| r != Request::Confirm) { display_request = Some(Request::Restore); }
                pending_input.retain(|event| {
                    let input::evdev::InputEvent::Key(k) = event else { return false };
                    if input::evdev::check_vt_switch(k).is_some() { return true; }
                    if k.action == input::KeyAction::Press && !k.mods_ctrl && !k.mods_shift && !k.mods_alt {
                        match k.keycode {
                            1 => display_request = Some(Request::Restore),
                            88 if trial_seconds > 0 && display_request.is_none() => display_request = Some(Request::Confirm),
                            _ => {}
                        }
                    }
                    // Balance modifier events already forwarded before switching.
                    k.action == input::KeyAction::Release && key_owners.contains_key(&k.keycode)
                });
            }
            if blind {
                pending_input.retain(|event| matches!(event, input::evdev::InputEvent::Key(k)
                    if input::evdev::check_vt_switch(k).is_some()
                        || (k.action == input::KeyAction::Release && key_owners.contains_key(&k.keycode))));
            }
            if queued != 0 {
                if let Some(index) = pending_input.iter().enumerate()
                    .find_map(|(i, event)| match event {
                        input::evdev::InputEvent::Key(raw)
                            if input::evdev::check_vt_switch(raw).is_some() => Some(i),
                        _ => None,
                    })
                {
                    if let Some(event) = pending_input.remove(index) {
                        pending_input.push_front(event);
                    }
                }
            }
            let ime_target = (current_active_pid, term.search_generation());
            let search = ime_target.1.is_some();
            if !pending_input.is_empty() {
                // A hardware-only cursor move needs no terminal frame. Keep
                // batching PTY bursts while the cursor moves independently.
                cursor_only = !had_input && hw_cursor.is_some() && !pointer.captured()
                    && !term.mouse_mode_enabled() && url_menu.is_none() && !notification_panel_open
                    && pending_input.iter().all(|event| matches!(event,
                        input::evdev::InputEvent::Mouse(input::MouseEvent::Move { .. })));
                had_input = true;
                if let Some(state) = ime_states.get_mut(&ime_target) {
                    let owner = state.uid.unwrap_or_else(|| nix::unistd::Uid::effective().as_raw());
                    if state.client.is_some() && pending_input.iter().any(|e| matches!(e, input::evdev::InputEvent::Key(_)))
                        && ((is_root && state.uid != term.logged_in_uid()) || !term.ime_foreground_allowed(owner)) {
                        reset_pane_ime(term, state, search);
                        term.grid.mark_all_dirty();
                        needs_redraw = true;
                    }
                }
            }
            let pane_ime = ime_states.get(&ime_target).and_then(|state| {
                // A disconnected client rejects the key. It then waits until
                // the keys returned by the input method have been applied.
                state.client.as_ref().filter(|_| !is_root || state.uid.is_some())
            });
            if let Some(client) = pane_ime { client.set_focus(true); }
            let local_composition = pane_ime.is_none();
            if compose_target != Some(ime_target) || !local_composition || trial_until.is_some() || blind {
                compose.reset();
            }
            compose_target = Some(ime_target);
            let paste = |term: &mut terminal::Terminal, single_line: bool,
                             pending: &mut Option<(pane::PaneId, Instant, terminal::PendingPaste)>,
                             toasts: &mut Vec<ToastEntry>| {
                let offset = term.scroll_offset;
                let previous = pending.take();
                if let Some((_, until, _)) = &previous {
                    toasts.retain(|t| t.show_until != *until);
                }
                let confirmed = previous.as_ref().filter(|(pane, until, _)|
                    *pane == current_active_pid && *until > Instant::now()).map(|(_, _, text)| text);
                match term.paste_clipboard(single_line, cfg.terminal.confirm_multiline_paste, confirmed) {
                    Ok(Some(text)) => {
                        let deadline = Instant::now() + Duration::from_secs(5);
                        *pending = Some((current_active_pid, deadline, text));
                        toasts.push(ToastEntry {
                            live: None,
                            owner: if is_root { term.logged_in_uid() } else { None },
                            title: if confirmed.is_some() {
                                "Paste changed. Confirm?"
                            } else {
                                "Paste multiple lines?"
                            }.into(),
                            body: "Paste again or Esc to cancel".into(),
                            urgency: 2, show_until: deadline,
                        });
                        true
                    }
                    Ok(None) => previous.is_some() || term.search.is_some() || offset != term.scroll_offset,
                    Err(e) => {
                        warn!("Paste failed: {e}");
                        previous.is_some() || offset != term.scroll_offset
                    }
                }
            };
            // A key table ends when something else takes the keyboard, and a
            // one-shot table also once its action asks for no confirmation.
            macro_rules! end_key_mode {
                () => {
                    needs_redraw |= key_mode.take_if(|(_, used)| url_menu.is_some() || notification_panel_open
                        || term.search.is_some() || term.copy_mode.is_some() || !restore.master
                        || (*used && pending_close.is_none() && pending_paste.is_none() && pending_swap.is_none())).is_some();
                };
            }
            end_key_mode!();
            // Keep undelivered events across a focus change and preserve dispatch order.
            while let Some(mut event) = pending_input.pop_front() {
                end_key_mode!();
                let table = key_mode.map(|(index, _)| &key_tables[index]);
                let shortcuts = &bindings;
                let mut swap_direction = None;
                if let (Some(table), input::evdev::InputEvent::Key(raw)) = (table, &mut event) {
                    if raw.action == input::KeyAction::Press && pending_swap.is_none() {
                        swap_direction = table.swap_choice(raw, shortcuts);
                    }
                    if swap_direction.is_some() {
                        key_mode = key_mode.map(|(index, used)| (index, used || table.once));
                    } else if raw.is_press {
                        table.forget_held_prefix(raw);
                    }
                }
                let bindings = table.map_or(shortcuts, |table| &table.keys);
                if let input::evdev::InputEvent::Mouse(input::MouseEvent::Hold(resting)) = event {
                    // A touch stops the motion where it is. Lifting without
                    // another scroll lets the clipped row settle.
                    let now = Instant::now();
                    if resting {
                        // A hand resting on the pad does not cut a page step short.
                        caught = glide.take_if(|g| g.coasts()).and_then(|g| g.caught(now)).or(caught);
                    } else if glide.is_none() {
                        glide = history_slide.as_ref()
                            .and_then(|s| Glide::new(s.pane, s.stream, s.pointer, 0.0, s.clipped, now));
                    }
                    continue;
                }
                // Settle before hit testing, switching devices or handing input
                // to an application. The finger stop carries no wheel motion.
                let same_scroll = |pane: pane::PaneId, from: u64| matches!(&event,
                    input::evdev::InputEvent::Mouse(input::MouseEvent::Scroll { stream, x, y, .. })
                        if *stream == from && (!tab_bar_visible || (*y as f32) < tab_bar_y)
                            && (!multi_pane_mouse || pane_hit_rects.iter().any(|(id, r)|
                                *id == pane && r.contains(*x as f32, *y as f32))));
                // Lifting the fingers can nudge the pointer, and keys held
                // before the flick are released during it.
                let keeps_going = |g: &Glide| match &event {
                    input::evdev::InputEvent::Mouse(input::MouseEvent::Move { x, y }) =>
                        g.left().is_some() || (x - g.pointer.0).hypot(y - g.pointer.1) <= 8.0,
                    input::evdev::InputEvent::Key(raw) => !raw.is_press || input::is_modifier_keysym(raw.keysym)
                        || (g.left().is_some() && (raw.matches_binding(&bindings.scroll_up)
                            || raw.matches_binding(&bindings.scroll_down))),
                    _ => same_scroll(g.pane, g.stream),
                };
                if let Some(g) = glide.take_if(|g| !keeps_going(g)) {
                    caught = None;
                    // Another key finishes a page step at once.
                    let pane = tab_mgr.active_tab_mut().panes.get_mut(&g.pane);
                    if let (Some(pane), Some(left), input::evdev::InputEvent::Key(_)) = (pane, g.left(), &event) {
                        needs_redraw |= HistorySlide::scroll(&mut history_slide, &mut pane.terminal, g.pane, g.stream,
                            g.pointer, left, cell_h as f64).0;
                    }
                    term = tab_mgr.active_terminal_mut();
                }
                if let Some(slide) = history_slide.take_if(|s| glide.is_none() && !same_scroll(s.pane, s.stream)) {
                    slide.finish(&mut tab_mgr);
                    term = tab_mgr.active_terminal_mut();
                    needs_redraw = true;
                }
                // Keep modifier releases paired with the original key presses.
                // Unrelated input cancels the prompt and follows normal dispatch.
                if let Some((_, deadline)) = pending_swap {
                    use input::evdev::InputEvent;
                    use xkbcommon::xkb::keysyms;
                    let cancel = match &event {
                        InputEvent::Key(k) => k.is_press && !input::is_modifier_keysym(k.keysym),
                        InputEvent::Mouse(input::MouseEvent::Move { .. }) => false,
                        _ => true,
                    };
                    if cancel {
                        pending_swap = None;
                        toast_notifications.retain(|t| t.show_until != deadline);
                        needs_redraw = true;
                        if let InputEvent::Key(k) = &event {
                            if k.action == input::KeyAction::Press && Instant::now() < deadline {
                                if !k.mods_alt && !k.mods_super && k.keysym == keysyms::KEY_Escape {
                                    evdev_kb.cancel_repeat();
                                    continue;
                                }
                                // A preset may have its own direction keys outside the table.
                                swap_direction = bindings.swap_choice(k).or_else(|| shortcuts.swap_choice(k));
                            }
                        }
                    }
                }
                if pending_paste.is_some() {
                    use input::evdev::InputEvent;
                    match &event {
                        InputEvent::Key(k) if !k.is_press || input::is_modifier_keysym(k.keysym)
                            || k.matches_binding(&bindings.paste) => {}
                        InputEvent::Mouse(input::MouseEvent::ButtonRelease { .. }
                            | input::MouseEvent::Move { .. }
                            | input::MouseEvent::ButtonPress { button: input::MouseButton::Middle, .. }) => {}
                        _ => {
                            if let Some((_, deadline, _)) = pending_paste.take() {
                                toast_notifications.retain(|t| t.show_until != deadline);
                                needs_redraw = true;
                            }
                            if matches!(&event, InputEvent::Key(k) if k.keysym == xkbcommon::xkb::keysyms::KEY_Escape) {
                                evdev_kb.cancel_repeat();
                                continue;
                            }
                        }
                    }
                }
                if let Some(close) = &mut pending_close {
                    use input::evdev::InputEvent;
                    match &event {
                        InputEvent::Key(k) if !k.is_press => {
                            if k.keycode == close.key { close.released = true; }
                        }
                        InputEvent::Key(k) if input::is_modifier_keysym(k.keysym)
                            || k.matches_binding(&bindings.close_tab) => {}
                        InputEvent::Mouse(input::MouseEvent::Move { .. }
                            | input::MouseEvent::ButtonRelease { .. }) => {}
                        _ => {
                            toast_notifications.retain(|t| t.show_until != close.deadline);
                            pending_close = None;
                            needs_redraw = true;
                            if matches!(&event, InputEvent::Key(k) if k.keysym == xkbcommon::xkb::keysyms::KEY_Escape) {
                                evdev_kb.cancel_repeat();
                                continue;
                            }
                        }
                    }
                }
                match &event {
                    input::evdev::InputEvent::Key(raw) if !input::is_modifier_keysym(raw.keysym) =>
                        modifier_used |= raw.is_press,
                    input::evdev::InputEvent::Key(raw) if raw.action == input::KeyAction::Press =>
                        modifier_used = false,
                    // Fcitx takes a modifier press and release with nothing in
                    // between for a tap, and Shift alone toggles the input method.
                    input::evdev::InputEvent::Key(raw) if modifier_used && !raw.is_press => {
                        if pane_ime.is_some_and(|ic| !ic.send_key(&raw.other_release())) {
                            pending_input.push_front(event);
                            break;
                        }
                        modifier_used = false;
                    }
                    input::evdev::InputEvent::Mouse(input::MouseEvent::ButtonPress { .. }
                        | input::MouseEvent::Scroll { .. }) => modifier_used = true,
                    _ => {}
                }
                if let input::evdev::InputEvent::Key(ref raw) = event {
                    if raw.action == input::KeyAction::Press {
                        key_owners.remove(&raw.keycode);
                        search_keys.remove(&raw.keycode);
                        if !input::is_modifier_keysym(raw.keysym)
                            && (pointer.divider.take().is_some() || pointer.tab.take().is_some())
                        {
                            pointer.clicks = Default::default();
                            needs_redraw = true;
                            if raw.keysym == xkbcommon::xkb::keysyms::KEY_Escape {
                                evdev_kb.cancel_repeat();
                                continue;
                            }
                        }
                    }
                    // Check for VT switch key combination (Ctrl+Alt+Fn)
                    // In KD_GRAPHICS mode, kernel doesn't see keypresses, so we must handle this
                    if let Some(target) = input::evdev::check_vt_switch(raw) {
                        // The modifier releases go to the other VT; don't let the
                        // held Ctrl/Shift copies outlive the switch (a later plain
                        // click would act as Ctrl+click or a forced selection).
                        mouse_mods = Default::default();
                        let mut handled = false;

                        #[cfg(all(target_os = "linux", feature = "seatd"))]
                        if let Some(ref seat_session) = seat_session {
                            if seat_name != "seat0" { continue; }
                            if let Err(e) = seat_session.borrow_mut().switch_session(target as i32) {
                                warn!("Failed to switch to VT{}: {}", target, e);
                            }
                            handled = true;
                        }

                        #[cfg(target_os = "linux")]
                        if !handled {
                            if let Some(ref mut vt_switcher) = vt_switcher {
                                if target != vt_switcher.target_vt() {
                                    if let Err(e) = vt_switcher.switch_to(target) {
                                        warn!("Failed to switch to VT{}: {}", target, e);
                                    }
                                }
                                handled = true;
                            }
                        }

                        if handled {
                            display_request = None;
                            continue;
                        }
                    }

                    // Update modifier state for mouse handling
                    mouse_mods = input::pointer::MouseModifiers {
                        ctrl: raw.mods_ctrl, shift: raw.mods_shift, alt: raw.mods_alt,
                    };

                    if !raw.is_press {
                        if let Some(owner) = search_keys.get(&raw.keycode) {
                            if *owner == ime_target && pane_ime.is_some_and(|ic| !ic.send_key(raw)) {
                                pending_input.push_front(event);
                                break;
                            }
                            search_keys.remove(&raw.keycode);
                            continue;
                        }
                        if let Some(&owner) = key_owners.get(&raw.keycode).filter(|&&id| id != current_active_pid) {
                            if let Some(pane) = tab_mgr.tabs.iter_mut().find_map(|tab| tab.panes.get_mut(&owner)) {
                                // Never route a background release through the focused IME.
                                dispatch_key(&mut pane.terminal, None, raw);
                            }
                            key_owners.remove(&raw.keycode);
                            term = tab_mgr.active_terminal_mut();
                            continue;
                        }
                        if key_owners.contains_key(&raw.keycode) && !dispatch_key(term, pane_ime.filter(|_| !search), raw) {
                            pending_input.push_front(event);
                            break;
                        }
                        key_owners.remove(&raw.keycode);
                        continue;
                    }

                    if cfg.mouse.hide_when_typing && !pointer.captured() && raw.is_typing()
                        && (!mouse_hidden || idle_hidden)
                    {
                        idle_hidden = false;
                        if !mouse_hidden {
                            mouse_hidden = true;
                            if let Some(cursor) = &hw_cursor { cursor.hide(); } else { needs_redraw = true; }
                        }
                    }
                    if let Some(HintPicker { owner, hints }) = &mut url_menu {
                        if *owner != current_active_pid {
                            url_menu = None;
                        } else {
                            if input::is_modifier_keysym(raw.keysym) || raw.action == input::KeyAction::Repeat {
                                continue;
                            }
                            needs_redraw = true;
                            let letter = raw.latin_letter().filter(|_| !raw.mods_ctrl && !raw.mods_alt && !raw.mods_super);
                            if let Some(text) = letter.and_then(|letter| hints.press(letter)) {
                                term.copy_url_to_clipboard(text);
                                url_menu = None;
                                if raw.mods_shift { needs_redraw |= paste(term, false, &mut pending_paste, &mut toast_notifications); }
                            } else if raw.keysym == xkbcommon::xkb::keysyms::KEY_BackSpace {
                                hints.erase();
                            } else if letter.is_none() {
                                url_menu = None;
                            }
                            continue;
                        }
                    }
                    // A direction for swapping needs no key in the table.
                    if let Some(table) = table.filter(|_| swap_direction.is_none()) {
                        use input::KeyAction::Repeat;
                        if input::is_modifier_keysym(raw.keysym) { continue; }
                        let escape = raw.keysym == xkbcommon::xkb::keysyms::KEY_Escape && !raw.mods_alt && !raw.mods_super;
                        if !escape && table.keys.matches(raw) {
                            if table.once {
                                evdev_kb.cancel_repeat();
                                key_mode = key_mode.map(|(index, _)| (index, true));
                            }
                        } else {
                            // A second prefix leaves the table and goes to the application.
                            let prefix = raw.matches_binding(&table.enter);
                            let other = key_tables.iter().position(|table| raw.matches_binding(&table.enter));
                            if let Some(index) = other.filter(|_| raw.action == input::KeyAction::Press && !escape && !prefix) {
                                evdev_kb.cancel_repeat();
                                key_mode = Some((index, false));
                                needs_redraw = true;
                                continue;
                            }
                            if raw.action != Repeat && (escape || prefix || table.once) {
                                key_mode = None;
                                needs_redraw = true;
                            }
                            if raw.action == Repeat || !prefix {
                                evdev_kb.cancel_repeat();
                                continue;
                            }
                        }
                    } else if table.is_none() && raw.action == input::KeyAction::Press && !notification_panel_open
                        && term.search.is_none() && term.copy_mode.is_none()
                    {
                        if let Some(index) = key_tables.iter().position(|table| raw.matches_binding(&table.enter)) {
                            evdev_kb.cancel_repeat();
                            compose.reset();
                            key_mode = Some((index, false));
                            needs_redraw = true;
                            continue;
                        }
                    }
                    if raw.mods_ctrl || raw.mods_alt {
                        compose.reset();
                    } else if local_composition && (search || term.copy_mode.is_none()) && url_menu.is_none() && !notification_panel_open {
                        if let Some(text) = compose.feed(raw.keysym, raw.action == input::KeyAction::Repeat) {
                            if !text.is_empty() {
                                if search {
                                    term.append_search_text(&text);
                                } else {
                                    term.follow_input();
                                    let _ = term.write_to_pty(text.as_bytes());
                                }
                                needs_redraw = true;
                            }
                            continue;
                        }
                    }

                    if !cursor_blink_visible && term.cursor_blinks_in_view() {
                        echo_wait_until.get_or_insert_with(|| Instant::now() + Duration::from_millis(ECHO_GRACE_MS));
                    }
                    last_blink_toggle = Instant::now();
                    cursor_blink_visible = true;
                    let shift = raw.mods_shift;

                    let ctrl = raw.mods_ctrl;
                    let keysym = raw.keysym;

                    // Notification panel toggle (configurable)
                    // Modal overlay — opens even during copy mode (higher z-order)
                    if raw.matches_binding(&bindings.notification_panel) {
                        if raw.action == input::KeyAction::Repeat { continue; }
                        pointer.cancel(term);
                        evdev_kb.cancel_gesture();
                        notification_panel_open = !notification_panel_open;
                        panel_targets.clear();
                        notification_panel_scroll = 0;
                        needs_redraw = true;
                        continue;
                    }

                    // Notification panel key handling (modal)
                    // Recognized keys are consumed; unrecognized keys close the panel and fall through
                    if notification_panel_open {
                        use xkbcommon::xkb::keysyms as key;
                        let page = panel_rows.max(1) as isize;
                        let steps = match raw.keysym {
                            key::KEY_Down => 1,
                            key::KEY_Up => -1,
                            key::KEY_Page_Down => page,
                            key::KEY_Page_Up => -page,
                            _ => 0,
                        };
                        if steps != 0 {
                            needs_redraw |= move_in_list(&mut notification_panel_scroll, panel_targets.len(), steps);
                            continue;
                        }
                        let consumed = match raw.keysym {
                            xkbcommon::xkb::keysyms::KEY_Escape => {
                                notification_panel_open = false;
                                true
                            }
                            xkbcommon::xkb::keysyms::KEY_Return
                            | xkbcommon::xkb::keysyms::KEY_KP_Enter => {
                                if raw.action != input::KeyAction::Press { continue; }
                                if let Some(&key) = panel_targets.get(notification_panel_scroll) {
                                    evdev_kb.cancel_repeat();
                                    if tab_mgr.visit_notification(key, is_root, available_rect) {
                                        tab_mgr.resize_terminals_to_rects(cell_w, cell_h);
                                        notification_panel_open = false;
                                    }
                                    needs_redraw = true;
                                    continue 'main_loop;
                                }
                                true
                            }
                            xkbcommon::xkb::keysyms::KEY_c => {
                                let active_uid = term.logged_in_uid();
                                tab_mgr.clear_notifications(is_root);
                                toast_notifications.retain(|t| {
                                    is_root && t.owner.is_some_and(|uid| Some(uid) != active_uid)
                                });
                                panel_targets.clear();
                                notification_panel_scroll = 0;
                                needs_redraw = true;
                                continue 'main_loop;
                            }
                            _ => {
                                if input::is_modifier_keysym(keysym) { continue; }
                                // Unrecognized key: close panel and fall through
                                notification_panel_open = false;
                                false
                            }
                        };
                        needs_redraw = true;
                        if consumed {
                            continue;
                        }
                        // Fall through to normal key handling
                    }

                    // Without a prompt or mark to go to, the application gets the key.
                    let previous = raw.matches_binding(&bindings.previous_prompt);
                    if (previous || raw.matches_binding(&bindings.next_prompt)) && term.grid.has_prompt_history() {
                        let offset = term.grid.prompt_offset(term.scroll_offset, previous);
                        if offset != term.scroll_offset {
                            term.move_view(offset);
                            term.clear_selection();
                            needs_redraw = true;
                        }
                        continue;
                    }
                    // Scroll by half a page (configurable)
                    let back = raw.matches_binding(&bindings.scroll_up);
                    if back || raw.matches_binding(&bindings.scroll_down) {
                        let rows = (term.grid.rows() / 2).max(1);
                        if cfg.terminal.smooth_scroll && !term.grid.is_alternate_screen() && !term.mouse_mode_enabled()
                            && term.search.is_none() && term.copy_mode.is_none() && term.selection.is_none()
                        {
                            let now = Instant::now();
                            let left = glide.take().and_then(|g| g.left()).unwrap_or(0.0);
                            let rows = if back { -(rows as f64) } else { rows as f64 };
                            let at = evdev_kb.logical_mouse();
                            // Show the first part of the way in this frame.
                            let interval = refresh_period(&display_config);
                            let mut step = Glide::page(current_active_pid, at, rows, left, now.checked_sub(interval).unwrap_or(now));
                            let (changed, stuck) = HistorySlide::scroll(&mut history_slide, term, step.pane, step.stream,
                                at, step.advance(now), cell_h as f64);
                            needs_redraw |= changed;
                            glide = (!stuck).then_some(step);
                            glide_next = now + interval * 3 / 4;
                        } else {
                            needs_redraw |= if back { term.scroll_back(rows) } else { term.scroll_forward(rows) };
                            if let Some(drag) = &pointer.drag { term.project_drag(&drag.selection); }
                        }
                        continue;
                    }

                    // Copy (configurable)
                    if raw.matches_binding(&bindings.copy) {
                        if raw.action == input::KeyAction::Repeat { continue; }
                        term.copy_selection();
                        continue;
                    }

                    if raw.matches_binding(&bindings.copy_path) {
                        if raw.action == input::KeyAction::Press && !term.copy_path() {
                            term.grid.bell_triggered = true;
                        }
                        continue;
                    }
                    if raw.matches_binding(&bindings.copy_last_output) {
                        if raw.action == input::KeyAction::Repeat { continue; }
                        if let Some(text) = term.last_output_text() {
                            term.set_clipboard(text);
                        }
                        continue;
                    }

                    // Paste (configurable)
                    let single_line = raw.matches_binding(&bindings.paste_single_line);
                    if single_line || raw.matches_binding(&bindings.paste) {
                        if raw.action == input::KeyAction::Press {
                            needs_redraw |= paste(term, single_line, &mut pending_paste, &mut toast_notifications);
                        }
                        continue;
                    }

                    // Screenshot (configurable)
                    if raw.matches_binding(&bindings.screenshot) {
                        if raw.action == input::KeyAction::Repeat { continue; }
                        // Set screenshot flag (execute after rendering)
                        screenshot_request = Some(current_active_pid);
                        needs_redraw = true;
                        continue;
                    }

                    // Reset terminal modes (configurable)
                    if raw.matches_binding(&bindings.reset_terminal) {
                        if raw.action == input::KeyAction::Repeat { continue; }
                        term.reset_enhanced_modes();
                        info!("Terminal modes reset by user");
                        needs_redraw = true;
                        continue;
                    }

                    if raw.matches_binding(&bindings.clear_history) {
                        if raw.action == input::KeyAction::Press { needs_redraw |= term.clear_history(); }
                        continue;
                    }

                    if raw.matches_binding(&bindings.history_file) {
                        // The path belongs to the application, not to an open search bar.
                        if raw.action == input::KeyAction::Press && history_job.is_none() && term.search.is_none() {
                            let uid = if is_root { term.logged_in_uid() } else { None };
                            match history_file::save(term.history_text(), uid) {
                                Ok(job) => history_job = Some((current_active_pid, job)),
                                Err(e) => warn!("Cannot save the history: {e}"),
                            }
                        }
                        continue;
                    }

                    // Notification mute toggle
                    if raw.matches_binding(&bindings.notification_mute) {
                        if raw.action == input::KeyAction::Repeat { continue; }
                        notification_muted = !notification_muted;
                        info!(
                            "Notifications {}",
                            if notification_muted {
                                "muted"
                            } else {
                                "unmuted"
                            }
                        );
                        needs_redraw = true;
                        continue;
                    }

                    // === Pane management keybinds ===
                    // A service pane without an identified user would spawn
                    // an independent login prompt without a verified VT.
                    // These drop `term` before accessing tab_mgr, then `continue 'main_loop`

                    let split = if raw.matches_binding(&bindings.split_right) {
                        Some(pane::Direction::Horizontal)
                    } else if raw.matches_binding(&bindings.split_down) {
                        Some(pane::Direction::Vertical)
                    } else {
                        None
                    };
                    if let Some(direction) = split {
                        if raw.action == input::KeyAction::Repeat { continue; }
                        let user = term.pane_user(cfg.terminal.inherit_cwd);
                        if persistent_login && user.is_none() { continue; }
                        let share = user.is_some() || !is_root;
                        let _ = term;
                        let Some(rect) = tab_mgr.active_tab().split_rect(direction, cell_w, cell_h) else {
                            continue 'main_loop;
                        };
                        let size = ((rect.width / cell_w).floor().max(1.) as usize,
                                    (rect.height / cell_h).floor().max(1.) as usize);
                        let new_term = terminal::Terminal::spawn(size, (cell_w as u32, cell_h as u32),
                            cfg.terminal.scrollback_lines, &cfg.terminal.term_env, &extra_env, user);
                        if let Ok(new_term) = new_term.inspect_err(|e| warn!("Cannot open pane: {e:#}")) {
                            new_term_setup(&cfg, &mut tab_mgr, new_term,
                                direction, share, available_rect, cell_w, cell_h);
                        }
                        for pane in tab_mgr.active_tab_mut().panes.values_mut() {
                            pane.terminal.mark_all_dirty();
                        }
                        needs_redraw = true;
                        continue 'main_loop;
                    }
                    if raw.matches_binding(&bindings.close_pane) {
                        if raw.action != input::KeyAction::Press { continue; }
                        let _ = term;
                        if !tab_mgr.close_active_pane(available_rect) {
                            if persistent_login {
                                close_login = true;
                                continue 'main_loop;
                            }
                            info!("Last pane closed, exiting");
                            break 'main_loop;
                        }
                        tab_mgr.resize_terminals_to_rects(cell_w, cell_h);
                        for pane in tab_mgr.active_tab_mut().panes.values_mut() {
                            pane.terminal.mark_all_dirty();
                        }
                        needs_redraw = true;
                        continue 'main_loop;
                    }
                    if can_swap && raw.matches_binding(&bindings.swap_pane) {
                        if raw.action != input::KeyAction::Press { continue; }
                        evdev_kb.cancel_repeat();
                        let deadline = Instant::now() + Duration::from_secs(4);
                        pending_swap = Some((current_active_pid, deadline));
                        toast_notifications.push(ToastEntry {
                            live: None,
                            owner: if is_root { term.logged_in_uid() } else { None },
                            title: "Swap pane".into(),
                            body: "Choose an arrow or press Esc".into(),
                            urgency: 0, show_until: deadline,
                        });
                        needs_redraw = true;
                        continue;
                    }
                    if let Some(direction) = swap_direction.or_else(|| {
                        bindings.swap.iter().find(|(_, keys)| raw.matches_binding(keys))
                            .map(|(direction, _)| *direction)
                    }) {
                        if raw.action != input::KeyAction::Press { continue; }
                        evdev_kb.cancel_repeat();
                        pointer.cancel(term);
                        if tab_mgr.active_tab_mut().swap_active(direction, available_rect) {
                            tab_mgr.resize_terminals_to_rects(cell_w, cell_h);
                            for pane in tab_mgr.active_tab_mut().panes.values_mut() {
                                pane.terminal.mark_all_dirty();
                            }
                            needs_redraw = true;
                        }
                        continue 'main_loop;
                    }
                    let navigation = [
                        (&bindings.pane_left, pane::NavDirection::Left),
                        (&bindings.pane_right, pane::NavDirection::Right),
                        (&bindings.pane_up, pane::NavDirection::Up),
                        (&bindings.pane_down, pane::NavDirection::Down),
                    ];
                    let direction = navigation.into_iter().find(|(keys, _)| raw.matches_binding(keys));
                    if direction.is_some() || (has_split && raw.matches_binding(&bindings.toggle_last_pane)) {
                        let _ = term;
                        let moved = match direction {
                            Some((_, dir)) => tab_mgr.active_tab_mut().navigate(dir, available_rect),
                            None if raw.action == input::KeyAction::Press => {
                                evdev_kb.cancel_repeat();
                                tab_mgr.active_tab_mut().toggle_last_pane(available_rect)
                            }
                            None => continue,
                        };
                        if moved {
                            if tab_mgr.is_zoomed() { tab_mgr.resize_terminals_to_rects(cell_w, cell_h); }
                            redraw_for_focus_change(tab_mgr.active_tab_mut());
                            needs_redraw = true;
                        }
                        continue 'main_loop;
                    }
                    let resize = [
                        (&bindings.resize_left, -0.05, pane::Direction::Horizontal),
                        (&bindings.resize_right, 0.05, pane::Direction::Horizontal),
                        (&bindings.resize_up, -0.05, pane::Direction::Vertical),
                        (&bindings.resize_down, 0.05, pane::Direction::Vertical),
                    ];
                    let adjustment = resize.into_iter().find(|(keys, ..)| raw.matches_binding(keys));
                    let equalize = has_split && raw.matches_binding(&bindings.equalize_splits);
                    if adjustment.is_some() || equalize || (has_split && raw.matches_binding(&bindings.toggle_split_orientation)) {
                        let _ = term;
                        let changed = match adjustment {
                            Some((_, delta, direction)) => tab_mgr.active_tab_mut()
                                .resize_active(delta, direction, available_rect, cell_w, cell_h),
                            None if raw.action == input::KeyAction::Press => {
                                evdev_kb.cancel_repeat();
                                let tab = tab_mgr.active_tab_mut();
                                if equalize {
                                    tab.equalize(available_rect, cell_w, cell_h)
                                } else {
                                    tab.toggle_split_orientation(available_rect, cell_w, cell_h)
                                }
                            }
                            None => continue,
                        };
                        if changed {
                            tab_mgr.resize_terminals_to_rects(cell_w, cell_h);
                            for pane in tab_mgr.active_tab_mut().panes.values_mut() {
                                pane.terminal.mark_all_dirty();
                            }
                            needs_redraw = true;
                        }
                        continue 'main_loop;
                    }
                    if raw.matches_binding(&bindings.zoom_pane) {
                        if raw.action == input::KeyAction::Repeat { continue; }
                        let _ = term;
                        if !tab_mgr.active_tab_mut().toggle_zoom() { continue 'main_loop; }
                        tab_mgr.relayout_active(available_rect);
                        if tab_mgr.is_zoomed() {
                            let cols = (available_rect.width / cell_w).floor() as usize;
                            let rows = (available_rect.height / cell_h).floor() as usize;
                            let t = tab_mgr.active_terminal_mut();
                            t.resize(cols.max(1), rows.max(1));
                        } else {
                            tab_mgr.resize_terminals_to_rects(cell_w, cell_h);
                        }
                        for pane in tab_mgr.active_tab_mut().panes.values_mut() {
                            pane.terminal.mark_all_dirty();
                        }
                        needs_redraw = true;
                        continue 'main_loop;
                    }
                    let join = if can_join && raw.matches_binding(&bindings.join_tab_right) {
                        Some(pane::Direction::Horizontal)
                    } else if can_join && raw.matches_binding(&bindings.join_tab_down) {
                        Some(pane::Direction::Vertical)
                    } else {
                        None
                    };
                    if join.is_some() || (has_split && raw.matches_binding(&bindings.detach_pane)) {
                        if raw.action != input::KeyAction::Press { continue; }
                        evdev_kb.cancel_repeat();
                        let _ = term;
                        let mut area = available_rect;
                        let moved = if let Some(direction) = join {
                            if tab_mgr.tab_count() == 2 { area.height += cell_h + 6.0; }
                            tab_mgr.join_tab(direction, area, cell_w, cell_h, is_root)
                        } else {
                            if !has_tabs { area.height -= cell_h + 6.0; }
                            tab_mgr.detach_pane(area, cell_w, cell_h)
                        };
                        if moved {
                            pointer.cancel(tab_mgr.active_terminal());
                            evdev_kb.cancel_gesture();
                            needs_redraw = true;
                        }
                        continue 'main_loop;
                    }
                    if raw.matches_binding(&bindings.new_tab) {
                        if raw.action == input::KeyAction::Repeat { continue; }
                        let user = term.pane_user(cfg.terminal.inherit_cwd);
                        if persistent_login && user.is_none() { continue; }
                        let share = user.is_some() || !is_root;
                        let _ = term;
                        let mut rect = available_rect;
                        if !tab_bar_visible { rect.height -= cell_h + 6.0; }
                        let size = ((rect.width / cell_w).floor().max(1.) as usize,
                                    (rect.height / cell_h).floor().max(1.) as usize);
                        let new_term = terminal::Terminal::spawn(size, (cell_w as u32, cell_h as u32),
                            cfg.terminal.scrollback_lines, &cfg.terminal.term_env, &extra_env, user);
                        if let Ok(mut new_term) = new_term.inspect_err(|e| warn!("Cannot open tab: {e:#}")) {
                            if share {
                                new_term.clipboard = tab_mgr.active_terminal().clipboard.clone();
                            }
                            configure_terminal(&mut new_term, &cfg, cell_w, cell_h);
                            tab_mgr.new_tab(new_term, available_rect);
                        }
                        needs_redraw = true;
                        continue 'main_loop;
                    }
                    if raw.matches_binding(&bindings.close_tab) {
                        if raw.action != input::KeyAction::Press { continue; }
                        let _ = term;
                        let tab = tab_mgr.active_tab();
                        if cfg.terminal.confirm_close_tab && tab_mgr.tabs.len() > 1 && tab.panes.len() > 1 {
                            let confirmed = pending_close.take().is_some_and(|c| {
                                toast_notifications.retain(|t| t.show_until != c.deadline);
                                c.released && c.deadline > Instant::now() && c.key == raw.keycode
                            });
                            if !confirmed {
                                let deadline = Instant::now() + Duration::from_secs(4);
                                pending_close = Some(PendingClose {
                                    active: current_active_pid, panes: tab.panes.keys().copied().collect(),
                                    deadline, key: raw.keycode, released: false,
                                });
                                toast_notifications.push(ToastEntry {
                                    live: None,
                                    owner: if is_root { tab_mgr.active_terminal().logged_in_uid() } else { None },
                                    title: format!("Close {} panes?", tab.panes.len()),
                                    body: "Repeat to close, Esc cancels".into(),
                                    urgency: 2, show_until: deadline,
                                });
                                needs_redraw = true;
                                continue 'main_loop;
                            }
                        }
                        if !tab_mgr.close_active_tab() {
                            if !tab_mgr.close_active_pane(available_rect) {
                                if persistent_login {
                                    close_login = true;
                                    continue 'main_loop;
                                }
                                info!("Last tab closed, exiting");
                                break 'main_loop;
                            }
                            // The remaining panes grew into the closed one's space.
                            tab_mgr.resize_terminals_to_rects(cell_w, cell_h);
                        }
                        // Mark all panes dirty so FBO is fully re-rendered with new active tab
                        for pane in tab_mgr.active_tab_mut().panes.values_mut() {
                            pane.terminal.mark_all_dirty();
                        }
                        needs_redraw = true;
                        continue 'main_loop;
                    }
                    let left = has_tabs && raw.matches_binding(&bindings.move_tab_left);
                    if left || (has_tabs && raw.matches_binding(&bindings.move_tab_right)) {
                        let index = tab_mgr.active_tab;
                        let target = if left { index.saturating_sub(1) } else { index + 1 };
                        needs_redraw |= tab_mgr.move_active_tab(target);
                        continue 'main_loop;
                    }
                    if raw.matches_binding(&bindings.toggle_last_tab) {
                        if raw.action != input::KeyAction::Press { continue; }
                        let _ = term;
                        needs_redraw |= tab_mgr.toggle_last_tab();
                        continue 'main_loop;
                    }
                    // Without that tab the application receives the key.
                    if let Some(index) = raw.binding_index(&bindings.select_tab)
                        .filter(|&index| has_tabs && index < tab_count)
                    {
                        let _ = term;
                        needs_redraw |= tab_mgr.select_tab(index);
                        continue 'main_loop;
                    }
                    if raw.matches_binding(&bindings.rename_tab) {
                        if raw.action == input::KeyAction::Press {
                            term.start_naming(tab_name.as_deref().unwrap_or_default());
                            needs_redraw = true;
                            break;
                        }
                        continue;
                    }
                    if raw.matches_binding(&bindings.next_tab) {
                        let _ = term;
                        needs_redraw |= tab_mgr.next_tab(raw.action == input::KeyAction::Press);
                        continue 'main_loop;
                    }
                    if raw.matches_binding(&bindings.prev_tab) {
                        let _ = term;
                        needs_redraw |= tab_mgr.prev_tab(raw.action == input::KeyAction::Press);
                        continue 'main_loop;
                    }

                    // Copy mode start (configurable)
                    // Pane bindings take priority (Vim uses Ctrl+Shift+J for down).
                    if raw.matches_binding(&bindings.ime_toggle) {
                        if raw.action == input::KeyAction::Press {
                            cfg.terminal.ime = !cfg.terminal.ime;
                            needs_redraw = true;
                            break;
                        }
                        continue;
                    }
                    if raw.matches_binding(&bindings.copy_mode) {
                        if raw.action == input::KeyAction::Repeat { continue; }
                        if term.copy_mode.is_none() {
                            term.enter_copy_mode();
                            needs_redraw = true;
                        }
                        continue;
                    }

                    // Key input processing in copy mode
                    if term.copy_mode.is_some() && term.search.is_none() {
                        let before = (term.copy_mode, term.selection, term.scroll_offset);
                        if let Some((forward, till)) = term.copy_mode.and_then(|cm| cm.pending_find) {
                            if raw.action == input::KeyAction::Repeat || input::is_modifier_keysym(raw.keysym) { continue; }
                            match raw.utf8.chars().next().filter(|ch| !ch.is_control()) {
                                Some(ch) => term.copy_mode_find(terminal::CopyFind { ch, forward, till }, false),
                                // Any other key gives up the search.
                                None => term.copy_mode.as_mut().unwrap().pending_find = None,
                            }
                            needs_redraw = true;
                            continue;
                        }
                        match raw.keysym {
                            // Escape: Exit copy mode
                            xkbcommon::xkb::keysyms::KEY_Escape => {
                                term.exit_copy_mode();
                            }
                            // h / Left arrow: Move left
                            xkbcommon::xkb::keysyms::KEY_h | xkbcommon::xkb::keysyms::KEY_Left => {
                                term.copy_mode_glyph(false);
                            }
                            // j / Down arrow: Move down
                            xkbcommon::xkb::keysyms::KEY_j | xkbcommon::xkb::keysyms::KEY_Down => {
                                term.copy_mode_move(1, 0);
                            }
                            // k / Up arrow: Move up
                            xkbcommon::xkb::keysyms::KEY_k | xkbcommon::xkb::keysyms::KEY_Up => {
                                term.copy_mode_move(-1, 0);
                            }
                            // l / Right arrow: Move right
                            xkbcommon::xkb::keysyms::KEY_l | xkbcommon::xkb::keysyms::KEY_Right => {
                                term.copy_mode_glyph(true);
                            }
                            // f, F, t, T: Find a character in the line, then ; and ,
                            key @ (xkbcommon::xkb::keysyms::KEY_f | xkbcommon::xkb::keysyms::KEY_F
                                | xkbcommon::xkb::keysyms::KEY_t | xkbcommon::xkb::keysyms::KEY_T)
                                if !ctrl && !raw.mods_alt && !raw.mods_super =>
                            {
                                let letter = key as u8;
                                if let Some(cm) = &mut term.copy_mode {
                                    cm.pending_find = Some((letter.is_ascii_lowercase(), letter.eq_ignore_ascii_case(&b't')));
                                }
                            }
                            xkbcommon::xkb::keysyms::KEY_semicolon => term.copy_mode_find_again(false),
                            xkbcommon::xkb::keysyms::KEY_comma => term.copy_mode_find_again(true),
                            // v: Toggle selection, V: of lines, Ctrl+v: of a rectangle
                            xkbcommon::xkb::keysyms::KEY_V if !ctrl => term.copy_mode_toggle_lines(),
                            xkbcommon::xkb::keysyms::KEY_v | xkbcommon::xkb::keysyms::KEY_V => {
                                term.copy_mode_toggle_selection(ctrl);
                            }
                            // y: Yank (copy and exit)
                            xkbcommon::xkb::keysyms::KEY_y => {
                                term.copy_mode_yank();
                            }
                            // g: Go to top
                            xkbcommon::xkb::keysyms::KEY_g => {
                                term.copy_mode_goto_top();
                            }
                            // G: Go to bottom
                            xkbcommon::xkb::keysyms::KEY_G => {
                                term.copy_mode_goto_bottom();
                            }
                            // 0 / Home: Line start
                            xkbcommon::xkb::keysyms::KEY_0 | xkbcommon::xkb::keysyms::KEY_Home => {
                                term.copy_mode_goto_line_start();
                            }
                            // $ / End: Line end
                            xkbcommon::xkb::keysyms::KEY_dollar | xkbcommon::xkb::keysyms::KEY_End => {
                                term.copy_mode_goto_line_end();
                            }
                            xkbcommon::xkb::keysyms::KEY_percent if !ctrl && !raw.mods_alt && !raw.mods_super => {
                                term.copy_mode_matching_bracket();
                            }
                            // w: Word forward
                            xkbcommon::xkb::keysyms::KEY_w => {
                                term.copy_mode_word(true);
                            }
                            // b: Word backward
                            xkbcommon::xkb::keysyms::KEY_b => {
                                term.copy_mode_word(false);
                            }
                            // Ctrl+u: Half page up
                            xkbcommon::xkb::keysyms::KEY_u if ctrl => {
                                term.copy_mode_page_up();
                            }
                            // Ctrl+d: Half page down
                            xkbcommon::xkb::keysyms::KEY_d if ctrl => {
                                term.copy_mode_page_down();
                            }
                            // /: Enter search mode
                            xkbcommon::xkb::keysyms::KEY_slash => {
                                term.start_search();
                                needs_redraw = true;
                                break;
                            }
                            _ => {}
                        }
                        needs_redraw |= before != (term.copy_mode, term.selection, term.scroll_offset);
                        continue;
                    }

                    // Search mode start (configurable)
                    if raw.matches_binding(&bindings.search) {
                        if raw.action == input::KeyAction::Repeat { continue; }
                        if term.search.is_none() {
                            term.start_search();
                            info!("Search mode started");
                            needs_redraw = true;
                            break;
                        }
                        continue;
                    }

                    if term.search.is_some() {
                        if raw.action == input::KeyAction::Repeat && search_keys.get(&raw.keycode) != Some(&ime_target) {
                            continue;
                        }
                        if let Some(client) = pane_ime {
                            if !client.send_key(raw) {
                                pending_input.push_front(event);
                                break;
                            }
                        } else {
                            search_key(term, keysym, &raw.utf8, ctrl, shift);
                        }
                        search_keys.insert(raw.keycode, ime_target);
                        needs_redraw = true;
                        if term.search.is_none() { break; }
                        continue;
                    }

                    // Font size increase (configurable)
                    // Font size change (increase / decrease / reset)
                    let font_size_change = if raw.matches_binding(&bindings.font_increase) {
                        Some(font_size_delta + 2)
                    } else if raw.matches_binding(&bindings.font_decrease) {
                        Some(font_size_delta - 2)
                    } else if raw.matches_binding(&bindings.font_reset) {
                        Some(0)
                    } else {
                        None
                    };
                    if let Some(new_delta) = font_size_change {
                        let bounded_delta = new_delta.clamp(MIN_FONT_SIZE as i32 - base_font_size as i32, MAX_FONT_SIZE as i32 - base_font_size as i32);
                        if font_size_delta == bounded_delta { continue; }
                        pointer.cancel(term);
                        evdev_kb.cancel_gesture();
                        font_size_delta = bounded_delta;
                        let new_size = (base_font_size as f32 + font_size_delta as f32)
                            .clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
                        let (new_cell_w, new_cell_h) = glyph_atlas.resize(new_size);
                        cell_w = new_cell_w.max(1.0);
                        cell_h = new_cell_h.max(1.0);
                        grid_cols = ((screen_w as f32 - margin_x * 2.0) / cell_w).max(1.0) as usize;
                        grid_rows = ((screen_h as f32 - margin_y * 2.0) / cell_h).max(1.0) as usize;
                        // Resize all panes in all tabs
                        let _ = term;
                        available_rect.height = screen_h as f32 - 2.0 * margin_y - if tab_bar_visible { cell_h + 6.0 } else { 0.0 };
                        tab_mgr.relayout_all(available_rect);
                        tab_mgr.resize_all_terminals_to_rects(cell_w, cell_h);
                        emoji_atlas.resize(cell_h as u32);
                        needs_redraw = true;
                        continue 'main_loop;
                    }

                    if raw.matches_binding(&bindings.hints) {
                        if raw.action == input::KeyAction::Repeat { continue; }
                        if let Some(hints) = hints::Hints::new(term.visible_targets()) {
                            pointer.cancel(term);
                            evdev_kb.cancel_gesture();
                            url_menu = Some(HintPicker { owner: current_active_pid, hints });
                            needs_redraw = true;
                        }
                        continue;
                    }

                    // Text selection keybinds (configurable, default: Shift+Arrow/Home/End).
                    // Full-screen apps (Neovim, Emacs, less, ...) run on the
                    // alternate screen and use these keys for their own selection,
                    // so pass them through there; copy mode still works.
                    let selection_move = if term.grid.is_alternate_screen() {
                        None
                    } else {
                        [
                            (&bindings.select_left, SelectionMove::Left),
                            (&bindings.select_right, SelectionMove::Right),
                            (&bindings.select_up, SelectionMove::Up),
                            (&bindings.select_down, SelectionMove::Down),
                            (&bindings.select_home, SelectionMove::Home),
                            (&bindings.select_end, SelectionMove::End),
                        ]
                        .into_iter()
                        .find(|(kb, _)| raw.matches_binding(kb))
                        .map(|(_, movement)| movement)
                    };

                    if let Some(movement) = selection_move {
                        needs_redraw |= handle_selection_key(term, movement);
                        continue;
                    }

                    // An action that cannot run now, such as resizing without a
                    // split, must not type its key into the application.
                    if key_mode.is_some() { continue; }

                    // DECARM controls keys sent to this application. Local shortcuts
                    // and the release belonging to the original press still work.
                    if !term.grid.modes.auto_repeat {
                        evdev_kb.cancel_key_repeat(raw.keycode);
                        if raw.action == input::KeyAction::Repeat { continue; }
                    }

                    // Clear selection on non-modified key input. A modifier
                    // pressed alone (e.g. Ctrl before Shift when typing the copy
                    // chord) is not input and must keep the selection.
                    if term.selection.is_some() && !shift && !input::is_modifier_keysym(keysym) {
                        term.clear_selection();
                        echo_wait_until.get_or_insert_with(|| Instant::now() + Duration::from_millis(ECHO_GRACE_MS));
                    }

                    if raw.action == input::KeyAction::Repeat
                        && key_owners.get(&raw.keycode) != Some(&current_active_pid) {
                        continue;
                    }
                    let previous_offset = term.scroll_offset;
                    if raw.action == input::KeyAction::Press && !input::is_modifier_keysym(keysym) {
                        latency::key(raw.time_usec);
                    }
                    if !dispatch_key(term, pane_ime, raw) {
                        pending_input.push_front(event);
                        break;
                    }
                    if previous_offset != term.scroll_offset {
                        echo_wait_until.get_or_insert_with(|| Instant::now() + Duration::from_millis(ECHO_GRACE_MS));
                    }
                    key_owners.insert(raw.keycode, current_active_pid);
                    modifier_used = false;
                    continue;
                }

                let input::evdev::InputEvent::Mouse(ref mouse) = event else { continue };
                // Display only the last position in a motion burst. Keep all
                // samples below for selection, hit testing and PTY reports.
                let more_motion = matches!(pending_input.front(),
                    Some(input::evdev::InputEvent::Mouse(input::MouseEvent::Move { .. })));
                // Only pointer activity restarts the timer. A finger stop or
                // a keyboard repeat should not bring the cursor back.
                if matches!(mouse, input::MouseEvent::Move { .. } if !more_motion)
                    || matches!(mouse, input::MouseEvent::ButtonPress { .. } | input::MouseEvent::ButtonRelease { .. })
                    || matches!(mouse, input::MouseEvent::Scroll { notches, .. } if *notches != 0.)
                {
                    last_pointer_activity = Instant::now();
                }
                let destination = match mouse {
                    input::MouseEvent::Move { x, y } if !more_motion => Some((*x, *y)),
                    input::MouseEvent::ButtonPress { x, y, .. } if mouse_hidden => Some((*x, *y)),
                    // A zero axis event only ends a finger scroll.
                    input::MouseEvent::Scroll { x, y, notches, .. }
                        if mouse_hidden && *notches != 0.0 => Some((*x, *y)),
                    _ => None,
                };
                if let Some((x, y)) = destination.filter(|_| pointer_present) {
                    let pos = display_config.cursor_position(x, y);
                    // KMS rounds after rotation. The software overlay rounds
                    // in logical coordinates, which differs at half pixels.
                    let (old, new) = if hw_cursor.is_some() {
                        (display_config.cursor_position(mouse_x, mouse_y), pos)
                    } else {
                        ((mouse_x, mouse_y), (x, y))
                    };
                    if mouse_hidden || old.0.round() != new.0.round() || old.1.round() != new.1.round() {
                        if !drm::HardwareCursor::position(&mut hw_cursor, pos, mouse_hidden) {
                            needs_redraw = true;
                        }
                    }
                    mouse_hidden = false;
                    idle_hidden = false;
                    (mouse_x, mouse_y) = (x, y);
                }
                if let Some(mut drag) = pointer.tab.take() {
                    match mouse {
                        input::MouseEvent::ButtonRelease { button: input::MouseButton::Left, x, y } => {
                            needs_redraw |= drag.target.is_some();
                            drag.motion(&tab_bar, *x as f32, *y as f32 >= tab_bar_y);
                            if let Some(target) = drag.target {
                                needs_redraw |= tab_mgr.move_active_tab(target);
                                continue 'main_loop;
                            }
                        }
                        input::MouseEvent::Move { x, y } => {
                            needs_redraw |= drag.motion(&tab_bar, *x as f32, *y as f32 >= tab_bar_y);
                            pointer.tab = Some(drag);
                        }
                        input::MouseEvent::Cancel => needs_redraw = true,
                        _ => pointer.tab = Some(drag),
                    }
                    continue;
                }
                // A divider owns the pointer until release. Only the guide
                // moves during the drag, avoiding PTY reflow on each sample.
                if let Some(mut drag) = pointer.divider.take() {
                    match mouse {
                        input::MouseEvent::Cancel => {
                            pointer.cancel(term);
                            needs_redraw = true;
                        }
                        input::MouseEvent::ButtonRelease { button: input::MouseButton::Left, x, y } => {
                            if drag.motion(*x as f32, *y as f32) { pointer.clicks = Default::default(); }
                            if tab_mgr.active_tab_mut().resize_divider(drag, available_rect, cell_w, cell_h) {
                                tab_mgr.resize_terminals_to_rects(cell_w, cell_h);
                                for pane in tab_mgr.active_tab_mut().panes.values_mut() {
                                    pane.terminal.mark_all_dirty();
                                }
                            }
                            needs_redraw = true;
                            continue 'main_loop;
                        }
                        _ => {
                            if let input::MouseEvent::Move { x, y } = mouse {
                                if drag.motion(*x as f32, *y as f32) {
                                    pointer.clicks = Default::default();
                                    needs_redraw = true;
                                }
                            } else if matches!(mouse, input::MouseEvent::ButtonPress { .. }) {
                                pointer.clicks = Default::default();
                                drag.center_on_click = false;
                            }
                            pointer.divider = Some(drag);
                        }
                    }
                    continue;
                }
                // Only a local selection press can continue a click sequence.
                // Buttons consumed by a divider, tab, link or PTY interrupt it.
                let previous_clicks = if matches!(mouse, input::MouseEvent::ButtonPress { .. }) {
                    std::mem::take(&mut pointer.clicks)
                } else {
                    Default::default()
                };
                // Keep motion, wheel reports and gestures out of the application
                // while the labels own input. A click still dismisses them.
                if url_menu.is_some() {
                    if matches!(mouse, input::MouseEvent::ButtonPress { .. }) {
                        url_menu = None;
                        needs_redraw = true;
                    }
                    continue;
                }
                // Notification panel mouse handling (modal)
                if notification_panel_open {
                    let panel_w = (screen_w as f32 * 0.25).max(250.0).min(450.0);
                    let panel_x = screen_w as f32 - panel_w;
                    match mouse {
                        input::MouseEvent::ButtonPress { button, x, y, .. } => {
                            if *button == input::MouseButton::Left {
                                if (*x as f32) < panel_x {
                                    notification_panel_open = false;
                                    needs_redraw = true;
                                } else {
                                    let row = ((*y as f32 - panel_header) / panel_item) as usize;
                                    if *y as f32 >= panel_header && row < panel_rows {
                                        if let Some(&key) = panel_targets.get(notification_panel_scroll + row) {
                                            if tab_mgr.visit_notification(key, is_root, available_rect) {
                                                tab_mgr.resize_terminals_to_rects(cell_w, cell_h);
                                                notification_panel_open = false;
                                            }
                                            needs_redraw = true;
                                            continue 'main_loop;
                                        }
                                    }
                                }
                            }
                            continue;
                        }
                        input::MouseEvent::Scroll { axis: input::ScrollAxis::Vertical, notches, x, stream, .. } => {
                            let steps = pointer.wheel(WheelTarget::Notifications, *stream).menu_steps(*notches);
                            if *notches == 0.0 { continue; }
                            if (*x as f32) >= panel_x {
                                needs_redraw |= move_in_list(&mut notification_panel_scroll, panel_targets.len(), steps as isize);
                            } else {
                                // Scroll outside panel: close panel
                                notification_panel_open = false;
                                needs_redraw = true;
                            }
                            continue;
                        }
                        // Other events, including horizontal scrolling, are consumed by the panel.
                        _ => {
                            continue;
                        }
                    }
                }

                // Additional presses and wheel events belong to an existing
                // drag too, even over another pane, a divider or the tab strip.
                let captured = pointer.captured();
                if tab_bar_visible && !captured {
                    match mouse {
                        input::MouseEvent::ButtonPress { button, x, y, .. } if *y as f32 >= tab_bar_y => {
                            if *button == input::MouseButton::Left {
                                if let Some(idx) = tab_bar.hit(*x as f32) {
                                    needs_redraw |= tab_mgr.select_tab(idx);
                                    pointer.tab = Some(pane::tab_bar::TabDrag::new(&tab_mgr, *x as f32));
                                    continue 'main_loop;
                                }
                            }
                            continue;
                        }
                        input::MouseEvent::Move { y, .. } if *y as f32 >= tab_bar_y => continue,
                        input::MouseEvent::Scroll { axis, notches, y, stream, .. } if *y as f32 >= tab_bar_y => {
                            let steps = pointer.tab_steps(*axis, *stream, *notches);
                            if steps != 0 {
                                let idx = tab_mgr.active_tab.saturating_add_signed(steps as isize)
                                    .min(tab_mgr.tab_count() - 1);
                                needs_redraw |= tab_mgr.select_tab(idx);
                                continue 'main_loop;
                            }
                            continue;
                        }
                        _ => {}
                    }
                }

                // The divider belongs to neither pane. Hover and wheel follow
                // the pointer, while click alone changes keyboard focus.
                let pane_at = |x: f64, y: f64| pane_hit_rects.iter()
                    .find(|(_, r)| r.contains(x as f32, y as f32));
                if let input::MouseEvent::ButtonPress { button, x, y, stream, time } = mouse {
                    if multi_pane_mouse && !captured {
                        let Some(&(pid, _)) = pane_at(*x, *y) else {
                            if *button == input::MouseButton::Left {
                                pointer.divider = tab_mgr.active_tab().grab_divider(*x as f32, *y as f32, cell_w, cell_h);
                                if let Some(drag) = &mut pointer.divider {
                                    pointer.clicks = previous_clicks;
                                    pointer.clicks.press_divider(*stream, *time, drag);
                                    needs_redraw = true;
                                }
                                term = tab_mgr.active_terminal_mut();
                            }
                            continue;
                        };
                        if pid != current_active_pid {
                            tab_mgr.active_tab_mut().focus(pid);
                            redraw_for_focus_change(tab_mgr.active_tab_mut());
                            needs_redraw = true;
                            continue 'main_loop;
                        }
                    }
                }

                let last_col = term.grid.cols().saturating_sub(1);
                let last_row = term.grid.rows().saturating_sub(1);
                match mouse {
                    input::MouseEvent::Cancel => pointer.cancel(term),
                    // Handled before routing.
                    input::MouseEvent::Hold(_) => {}
                    input::MouseEvent::ButtonPress { button, x, y, stream, time } => {
                        // Account for terminal margin when converting to cell coordinates
                        let col = ((*x - mouse_offset_x).max(0.0) / cell_w as f64) as usize;
                        let row = ((*y - mouse_offset_y).max(0.0) / cell_h as f64) as usize;

                        // Ctrl+Alt+drag selects a rectangle
                        let block = mouse_mods.ctrl && mouse_mods.alt;
                        // Ctrl+Left click: Copy URL to clipboard
                        if mouse_mods.ctrl && !block && *button == input::MouseButton::Left {
                            let clamped_row = row.min(last_row);
                            let clamped_col = col.min(last_col);
                            if let Some(url) = term.detect_url_at(clamped_row, clamped_col) {
                                term.copy_url_to_clipboard(&url);
                                // Visual feedback with bell flash
                                bell_flash_until = Some(
                                    std::time::Instant::now()
                                        + Duration::from_millis(BELL_FLASH_DURATION_MS),
                                );
                                needs_redraw = true;
                                continue;
                            }
                            // Outside a link let a tracking application handle Ctrl+click.
                            if !term.mouse_mode_enabled() { continue; }
                        }

                        // Shift+Left/Middle overrides the app's mouse reporting
                        // so text can still be selected and pasted.
                        let position = term.live_mouse_position(col.min(last_col), row.min(last_row),
                            sgr_pixel_coords(term, *x, *y, mouse_offset_x, mouse_offset_y));
                        let mouse_mode = term.mouse_mode_enabled() && position.is_some();
                        let bit = forced_local_bit(*button);
                        if !mouse_mode || mouse_mods.shift {
                            pointer.forced_local |= bit;
                        } else {
                            pointer.forced_local &= !bit;
                        }
                        let report_to_app = mouse_mode && pointer.forced_local & bit == 0;
                        if let Some((col, row, pixels)) = position.filter(|_| report_to_app) {
                            if *button == input::MouseButton::Left {
                                pointer.drag = None;
                            }
                            pointer.position = (col, row, pixels);
                            if term.send_mouse_press(
                                *button as u8 | mouse_mods.bits(), col, row, pixels,
                            ).is_ok() && term.grid.modes.mouse_mode != terminal::grid::MouseMode::X10 {
                                pointer.held.retain(|held| held != button);
                                pointer.held.push(*button);
                            }
                        } else if *button == input::MouseButton::Left {
                            pointer.clicks = previous_clicks;
                            let (click_count, (clamped_col, clamped_row)) = pointer.clicks.press(*stream, *time,
                                (*x, *y), (col.min(last_col), row.min(last_row)), cell_h as f64 / 2.0);

                            // A click that only removes a selection does nothing else.
                            pointer.plain_click = click_count == 1 && term.selection.is_none()
                                && !mouse_mods.ctrl && !mouse_mods.shift && !mouse_mods.alt;
                            term.clear_selection();
                            match click_count {
                                2 if !block => {
                                    // Double click: Word selection
                                    term.select_word(clamped_row, clamped_col,
                                        &cfg.mouse.word_delimiters, cfg.mouse.select_quoted);
                                    pointer.drag = None;
                                }
                                3 if !block => {
                                    // Triple click: Line selection
                                    term.select_line(clamped_row);
                                    pointer.drag = None;
                                }
                                _ => {
                                    // Single click: Start normal selection
                                    term.start_selection(clamped_row, clamped_col, block);
                                    pointer.drag = Some(input::pointer::Drag::new(term, clamped_row, clamped_col, block));
                                }
                            }
                        }

                        if *button == input::MouseButton::Middle && !report_to_app && cfg.mouse.paste_on_middle_click {
                            // Middle button: Paste (mouse mode off, or Shift held)
                            needs_redraw |= paste(term, false, &mut pending_paste, &mut toast_notifications);
                        }
                        // Only local selection always changes pixels. Paste
                        // schedules its own redraw when it changes the view.
                        needs_redraw |= !report_to_app && *button == input::MouseButton::Left;
                    }
                    input::MouseEvent::Move { x, y } => {
                        // A local selection drag (including Shift-forced) takes
                        // precedence over reporting motion to the app.
                        if let Some(drag) = &mut pointer.drag {
                            let col = ((*x - mouse_offset_x).max(0.0) / cell_w as f64) as usize;
                            let row = ((*y - mouse_offset_y).max(0.0) / cell_h as f64) as usize;
                            pointer.clicks.motion((*x, *y), cell_h as f64 / 2.0);
                            // A horizontal selection in the first/last row must not
                            // scroll. Arm only in the outer quarter of a cell.
                            let y = *y - mouse_offset_y;
                            let bottom = (last_row + 1) as f64 * cell_h as f64;
                            let band = (cell_h as f64 * 0.25).max(1.0);
                            let in_pane = !multi_pane_mouse || (*x >= mouse_offset_x && col <= last_col
                                && y >= 0.0 && y < bottom);
                            let inside = in_pane && (y < band || y >= bottom - band);
                            let now = Instant::now();
                            if drag.valid(term) {
                                drag.motion(row.min(last_row), col.min(last_col), inside, now);
                                needs_redraw |= drag.update(term, now);
                            }
                        } else if pointer.forced_local == 0 {
                            let report = |target: &terminal::Terminal, ox: f64, oy: f64| {
                                let col = (((*x - ox).max(0.0) / cell_w as f64) as usize)
                                    .min(target.grid.cols().saturating_sub(1));
                                let row = (((*y - oy).max(0.0) / cell_h as f64) as usize)
                                    .min(target.grid.rows().saturating_sub(1));
                                let pixels = sgr_pixel_coords(target, *x, *y, ox, oy);
                                let (col, row, pixels) = target.live_mouse_position(col, row, pixels)?;
                                let _ = target.send_mouse_move(col, row,
                                    pointer.held.last().map(|b| *b as u8), mouse_mods.bits(), pixels);
                                Some((col, row, pixels))
                            };
                            if multi_pane_mouse && !captured {
                                let Some((pid, rect)) = pane_at(*x, *y) else { continue };
                                let target = &tab_mgr.active_tab().panes[pid].terminal;
                                if target.mouse_mode_enabled() {
                                    let _ = report(target, rect.x as f64, rect.y as f64);
                                }
                                term = tab_mgr.active_terminal_mut();
                            } else if term.mouse_mode_enabled() {
                                if let Some(point) = report(term, mouse_offset_x, mouse_offset_y) {
                                    pointer.position = point;
                                }
                            }
                        }
                    }
                    input::MouseEvent::ButtonRelease { button, x, y } => {
                        // Account for terminal margin when converting to cell coordinates
                        let col = ((*x - mouse_offset_x).max(0.0) / cell_w as f64) as usize;
                        let row = ((*y - mouse_offset_y).max(0.0) / cell_h as f64) as usize;

                        // Send to PTY if mouse mode is enabled, unless the press
                        // was handled locally (the app never saw it)
                        let bit = forced_local_bit(*button);
                        let forced_local = pointer.forced_local & bit != 0;
                        pointer.forced_local &= !bit;
                        // Focus changes already released the old pane's buttons.
                        // Ignore unmatched releases, including clicks consumed by the UI.
                        if !forced_local && !pointer.held.contains(button) {
                            continue;
                        }
                        if !forced_local {
                            let pixel_coords = sgr_pixel_coords(term, *x, *y, mouse_offset_x, mouse_offset_y);
                            // A captured drag may end over history. Balance the press
                            // at the last live point, as on focus loss.
                            let (col, row, pixels) = term.live_mouse_position(
                                col.min(last_col), row.min(last_row), pixel_coords,
                            ).unwrap_or(pointer.position);
                            pointer.position = (col, row, pixels);
                            let _ = term.send_mouse_release(*button as u8 | mouse_mods.bits(), col, row, pixels);
                        } else if *button == input::MouseButton::Left {
                            // Left button release: Confirm selection + auto copy
                            if let Some(drag) = pointer.drag.take() {
                                if drag.valid(term) {
                                    let cm = &drag.selection;
                                    let end = term.grid.scrollback_total().saturating_sub(term.scroll_offset as u64)
                                        + cm.cursor_row as u64;
                                    if (cm.anchor_row, cm.anchor_col) == (end, cm.cursor_col) {
                                        term.clear_selection();
                                        needs_redraw = true;
                                        if pointer.plain_click && cfg.mouse.click_to_move {
                                            term.click_prompt(cm.cursor_row, cm.cursor_col);
                                        }
                                    } else {
                                        term.copy_selection();
                                    }
                                }
                            } else if let Some(sel) = &term.selection {
                                if sel.anchor_row == sel.end_row && sel.anchor_col == sel.end_col {
                                    // Clear even if the press was already displayed.
                                    term.clear_selection();
                                    needs_redraw = true;
                                } else {
                                    term.copy_selection();
                                }
                            }
                        }
                        // A left release also ends a local selection drag.
                        if *button == input::MouseButton::Left {
                            pointer.drag = None;
                        }
                        pointer.held.retain(|held| held != button);
                    }
                    input::MouseEvent::Scroll { axis, finger, lines, notches, release, x, y, stream, at } => {
                        let (mouse_offset_x, mouse_offset_y, target) = if multi_pane_mouse && !captured {
                            let Some((pid, rect)) = pane_at(*x, *y) else { continue };
                            term = &mut tab_mgr.active_tab_mut().panes.get_mut(pid).unwrap().terminal;
                            (rect.x as f64, rect.y as f64, *pid)
                        } else { (mouse_offset_x, mouse_offset_y, current_active_pid) };
                        let last_col = term.grid.cols().saturating_sub(1);
                        let last_row = term.grid.rows().saturating_sub(1);
                        // Account for terminal margin when converting to cell coordinates
                        let col = ((*x - mouse_offset_x).max(0.0) / cell_w as f64) as usize;
                        let row = ((*y - mouse_offset_y).max(0.0) / cell_h as f64) as usize;

                        // Keep scrolling local until the live screen is restored.
                        let use_mouse_wheel = term.mouse_mode_enabled() && term.scroll_offset == 0;

                        // Some wheels report parts of a notch. Follow them by pixels too.
                        let smooth = *finger || notches.fract() != 0.0
                            || history_slide.as_ref().is_some_and(|s| s.stream == *stream);
                        if smooth && *axis == input::ScrollAxis::Vertical && !use_mouse_wheel
                            && !term.grid.is_alternate_screen() && term.search.is_none()
                            && term.copy_mode.is_none() && term.selection.is_none()
                            && pointer.drag.is_none()
                        {
                            let now = Instant::now();
                            if *lines == 0.0 {
                                if *finger {
                                    let unshown = glide.take().map_or(0.0, |g| g.unshown());
                                    needs_redraw |= HistorySlide::scroll(&mut history_slide, term, target, *stream,
                                        (*x, *y), unshown, cell_h as f64).0;
                                    let clipped = history_slide.as_ref().map_or(0.0, |s| s.clipped);
                                    let (speed, rest) = release.filter(|_| cfg.touchpad.kinetic_scroll).unwrap_or_default();
                                    // The fingers last moved one report ago. Cover that time too, so
                                    // that no frame stands still, but do not jump after a longer rest.
                                    let rest = rest.min(Duration::from_millis(16));
                                    glide = Glide::new(target, *stream, (*x, *y), input::glide::boost(speed, caught.take(), now),
                                        clipped, now.checked_sub(rest).unwrap_or(now));
                                    glide_next = now;
                                }
                                term = tab_mgr.active_terminal_mut();
                                continue;
                            }
                            if *finger && glide.as_mut().is_some_and(|g| g.report(*lines, *at)) {
                                term = tab_mgr.active_terminal_mut();
                                continue;
                            }
                            caught = glide.take().and_then(|g| g.caught(now)).or(caught);
                            if *finger {
                                glide = Some(Glide::follow(target, *stream, (*x, *y), *lines, *at));
                                glide_next = now;
                                term = tab_mgr.active_terminal_mut();
                                continue;
                            }
                            needs_redraw |= HistorySlide::scroll(&mut history_slide, term, target, *stream,
                                (*x, *y), *lines, cell_h as f64).0;
                            if let Some(slide) = &history_slide {
                                glide_next = now + Duration::from_millis(300);
                                glide = Some(Glide::align(target, *stream, (*x, *y), *lines, slide.clipped, glide_next));
                            }
                            term = tab_mgr.active_terminal_mut();
                            continue;
                        }
                        let alternate = !use_mouse_wheel && term.grid.is_alternate_screen()
                            && term.grid.modes.alternate_scroll && *axis == input::ScrollAxis::Vertical
                            && term.search.is_none() && term.copy_mode.is_none() && pointer.drag.is_none();
                        let report = use_mouse_wheel || alternate;
                        let amount = if report { *notches } else { *lines };
                        let wheel = pointer.wheel(WheelTarget::Pane(target), *stream);
                        let steps = if *finger && report && *axis == input::ScrollAxis::Vertical {
                            wheel.finger_steps(amount)
                        } else {
                            wheel.steps(*axis, amount, report)
                        };
                        if steps != 0 && use_mouse_wheel {
                            let pixel = sgr_pixel_coords(term, *x, *y, mouse_offset_x, mouse_offset_y);
                            let button = match (axis, steps > 0) {
                                (input::ScrollAxis::Vertical, false) => 64,
                                (input::ScrollAxis::Vertical, true) => 65,
                                (input::ScrollAxis::Horizontal, false) => 66,
                                (input::ScrollAxis::Horizontal, true) => 67,
                            };
                            for _ in 0..steps.unsigned_abs() {
                                let _ = term.send_mouse_press(button | mouse_mods.bits(), col.min(last_col), row.min(last_row), pixel);
                            }
                        } else if steps != 0 && alternate {
                            let prefix = if term.grid.application_cursor_keys() { b'O' } else { b'[' };
                            let arrow = if steps > 0 { b'B' } else { b'A' };
                            for _ in 0..steps.unsigned_abs() {
                                let _ = term.write_to_pty(&[0x1b, prefix, arrow]);
                            }
                        } else if steps != 0 {
                            needs_redraw |= if steps > 0 { term.scroll_forward(steps as usize) }
                                else { term.scroll_back(steps.unsigned_abs() as usize) };
                            // A drag keeps its anchor even after it leaves the view.
                            if let Some(drag) = &pointer.drag { term.project_drag(&drag.selection); }
                        }
                        term = tab_mgr.active_terminal_mut();
                    }
                    input::MouseEvent::Gesture(action, _) => {
                        // A button press can precede this gesture in the same batch.
                        if captured { continue; }
                        match action {
                            input::GestureAction::SwipeNextTab => {
                                let _ = term;
                                needs_redraw |= tab_mgr.next_tab(true);
                                continue 'main_loop;
                            }
                            input::GestureAction::SwipePrevTab => {
                                let _ = term;
                                needs_redraw |= tab_mgr.prev_tab(true);
                                continue 'main_loop;
                            }
                            input::GestureAction::PinchZoom(scale) => {
                                let new_delta = if *scale > 1.0 {
                                    font_size_delta + 2
                                } else {
                                    font_size_delta - 2
                                };
                                let bounded_delta = new_delta.clamp(MIN_FONT_SIZE as i32 - base_font_size as i32, MAX_FONT_SIZE as i32 - base_font_size as i32);
                                if font_size_delta == bounded_delta { continue; }
                                pointer.cancel(term);
                                evdev_kb.cancel_gesture();
                                font_size_delta = bounded_delta;
                                let new_size = (base_font_size as f32 + font_size_delta as f32)
                                    .clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
                                let (new_cell_w, new_cell_h) = glyph_atlas.resize(new_size);
                                cell_w = new_cell_w.max(1.0);
                                cell_h = new_cell_h.max(1.0);
                                grid_cols = ((screen_w as f32 - margin_x * 2.0) / cell_w).max(1.0) as usize;
                                grid_rows = ((screen_h as f32 - margin_y * 2.0) / cell_h).max(1.0) as usize;
                                let _ = term;
                                available_rect.height = screen_h as f32 - 2.0 * margin_y - if tab_bar_visible { cell_h + 6.0 } else { 0.0 };
                                tab_mgr.relayout_all(available_rect);
                                tab_mgr.resize_all_terminals_to_rects(cell_w, cell_h);
                                emoji_atlas.resize(cell_h as u32);
                                needs_redraw = true;
                                continue 'main_loop;
                            }
                        }
                    }
                }
            }
        }

        if let Some(done) = pending_ime.as_ref().and_then(|(_, _, job)| job.completion()) {
            let (id, uid, _) = pending_ime.take().unwrap();
            if let Ok(result) = done {
                if let Some(bus) = result.bus {
                    ime_buses.insert(uid, bus);
                } else if result.client.is_err() && !ime_states.values().any(|s| s.uid == uid && s.client.as_ref().is_some_and(|ic| !ic.disconnected())) {
                    ime_buses.remove(&uid);
                }
                if let Some(state) = ime_states.get_mut(&id) {
                    match result.client {
                        Ok(client) => { state.uid = uid; state.client = Some(client); }
                        Err(e) => { info!("IME connection deferred: {e}"); }
                    }
                }
            }
        }
        let ime_target = (current_active_pid, term.search_generation());
        if let Some(state) = cfg.terminal.ime.then(|| ime_states.entry(ime_target).or_default()).filter(|state|
            state.client.is_none() && pending_ime.is_none()
            && state.next_attempt.is_none_or(|t| Instant::now() >= t)) {
            let uid = if is_root { term.logged_in_uid() } else { None };
            let retry = state.next_attempt.is_some();
            state.next_attempt = Some(Instant::now() + Duration::from_secs(if is_root && uid.is_none() { 1 } else { 5 }));
            if (!is_root || uid.is_some()) && term.ime_foreground_allowed(uid.unwrap_or_else(|| nix::unistd::Uid::effective().as_raw())) {
                let address = ime_buses.get(&uid).map(|bus| bus.address.clone()).or_else(|| dbus_addr.clone());
                match input::ime::connect_in_background(uid, address, retry && !ime_buses.contains_key(&uid)) {
                    Ok(job) => pending_ime = Some((ime_target, uid, job)),
                    Err(e) => warn!("Cannot start IME connection: {e}"),
                }
            }
        }
        let _ = term;
        ime_states.retain(|&(id, generation), state| {
            let Some(pane) = tab_mgr.tabs.iter_mut().find_map(|tab| tab.panes.get_mut(&id)) else { return false };
            let search = generation.is_some();
            if search && generation != pane.terminal.search_generation() { return false; }
            if !cfg.terminal.ime {
                reset_pane_ime(&mut pane.terminal, state, search);
                return false;
            }
            let focused = (id, generation) == ime_target && restore.master;
            match apply_ime_events(&mut pane.terminal, state, focused, is_root, search) {
                (true, true) if focused => {
                    echo_wait_until.get_or_insert_with(|| Instant::now() + Duration::from_millis(ECHO_GRACE_MS));
                }
                (true, false) if focused => needs_redraw = true,
                _ => {}
            }
            true
        });
        if !cfg.terminal.ime {
            ime_buses.clear();
        } else if is_root && !ime_buses.is_empty() && Instant::now() >= next_ime_cleanup {
            next_ime_cleanup = Instant::now() + Duration::from_secs(5);
            let owners: std::collections::HashSet<_> = tab_mgr.tabs.iter().flat_map(|t| t.panes.values())
                .filter_map(|p| p.terminal.logged_in_uid()).collect();
            ime_buses.retain(|uid,_| uid.is_some_and(|u| owners.contains(&u)));
        }
        let empty_overlay = input::ime::PaneIme::default();
        let overlay = ime_states.get(&(current_active_pid, tab_mgr.active_terminal().search_generation()))
            .unwrap_or(&empty_overlay);
        let preedit = &overlay.preedit;
        let candidate_state = &overlay.candidates;

        // Process PTY output for all panes in all tabs (prevents buffer overflow)
        let previous_scroll = tab_mgr.active_terminal().grid.scrollback_total();
        let previous_region = tab_mgr.active_terminal().grid.scroll_region();
        let previous_region_scroll = tab_mgr.active_terminal().grid.region_scrolled;
        let display_paused = output_retry.is_some() || trial_until.is_some();
        tab_mgr.update_visibility(restore.master && !display_paused);
        // A hidden terminal cursor can still anchor IME overlays.
        let ime_anchor = (!preedit.is_empty() || candidate_state.is_some()).then(|| {
            let grid = &tab_mgr.active_terminal().grid;
            (grid.cursor_row, grid.cursor_col)
        });
        let (focused_changed, visible_changed) = tab_mgr.process_all_pty(
            present_retry.is_none() && !display_paused, glyph_atlas.ascent.round() as u32,
        );
        if visible_changed { startup.mark("pty_change"); }
        if tab_mgr.take_visual_bell(cfg.terminal.bell == "visual") {
            needs_redraw = true;
            bell_flash_until = Some(Instant::now() + Duration::from_millis(BELL_FLASH_DURATION_MS));
        }
        tab_mgr.take_names();
        needs_redraw |= tab_bar.update(&tab_mgr, screen_w, cell_w);
        let same_pane = tab_mgr.active_pane_id() == current_active_pid;
        let term = tab_mgr.active_terminal_mut();

        needs_redraw |= visible_changed;
        if ime_anchor.is_some_and(|pos| pos != (term.grid.cursor_row, term.grid.cursor_col)) {
            if term.is_synchronized_update() {
                term.grid.defer_sync_redraw();
            } else {
                needs_redraw = true;
            }
        }

        if focused_changed {
            latency::output();
            if term.scroll_offset == 0 && pointer.drag.is_none() {
                term.clear_selection();
            }
        }
        if let Some(drag) = &mut pointer.drag {
            if same_pane && drag.valid(term) && restore.master && !display_paused {
                needs_redraw |= drag.update(term, Instant::now());
            } else {
                pointer.drag = None;
            }
        }

        let focused_pane = (restore.master && !display_paused).then(|| tab_mgr.active_pane_id());
        for pane in tab_mgr.tabs.iter_mut().flat_map(|tab| tab.panes.values_mut()) {
            let term = &mut pane.terminal;
            needs_redraw |= term.advance_search();
            for done in std::mem::take(&mut term.grid.shell.finished) {
                if focused_pane != Some(pane.id) { term.notify_command(done); }
            }
            // Detect new notifications and create toast entries (skip when muted)
            let current_seq = term.notification_seq;
            needs_redraw |= notification_panel_open && current_seq > term.last_notification_seq;
            if current_seq > term.last_notification_seq && !notification_muted {
                let new_count = (current_seq - term.last_notification_seq) as usize;
                let now = std::time::Instant::now();
                // New notifications are at the tail of the deque
                let len = term.notifications.len();
                let start = len.saturating_sub(new_count);
                for i in start..len {
                    if let Some(notif) = term.notifications.get(i) {
                        if notif.id.is_some() && notif.live.is_none() { continue; }
                        toast_notifications.push(ToastEntry {
                            live: notif.live.as_ref().map(std::sync::Arc::downgrade),
                            owner: if is_root { term.logged_in_uid() } else { None },
                            title: notif.title.clone(),
                            body: notif.body.clone(),
                            urgency: notif.urgency,
                            show_until: now + Duration::from_secs(5),
                        });
                    }
                }
                // Cap toast notifications to prevent unbounded growth
                const MAX_TOAST_NOTIFICATIONS: usize = 50;
                while toast_notifications.len() > MAX_TOAST_NOTIFICATIONS {
                    toast_notifications.remove(0);
                }
                needs_redraw = true;
            }
            term.last_notification_seq = current_seq;
        }
        if let Some(done) = screenshot_job.as_ref().and_then(Background::completion) {
            screenshot_job = None;
            match done {
                Ok(Ok(())) => {
                    bell_flash_until = Some(Instant::now() + Duration::from_millis(BELL_FLASH_DURATION_MS));
                    needs_redraw = true;
                }
                Ok(Err(e)) => warn!("Screenshot save failed: {e}"),
                Err(_) => warn!("Screenshot worker exited unexpectedly"),
            }
            needs_redraw |= screenshot_request.is_some();
        }

        if let Some((id, done)) = history_job.as_ref().and_then(|(id, job)| Some((*id, job.completion()?))) {
            history_job = None;
            match done {
                Ok(Ok(path)) => {
                    let pane = tab_mgr.tabs.iter_mut().find_map(|tab| tab.panes.get_mut(&id));
                    if let Some(Err(e)) = pane.map(|pane| pane.terminal.insert_text(&path)) {
                        warn!("Cannot insert {path}: {e}");
                    }
                }
                Ok(Err(e)) => warn!("Cannot save the history: {e}"),
                Err(_) => warn!("History worker exited unexpectedly"),
            }
        }
        let term = tab_mgr.active_terminal_mut();

        // Expire old toast notifications
        {
            let now = std::time::Instant::now();
            let previous_count = toast_notifications.len();
            toast_notifications.retain(|t| now < t.show_until
                && t.live.as_ref().is_none_or(|token| token.strong_count() != 0));
            if toast_notifications.len() != previous_count {
                needs_redraw = true; // Redraw to clear expired toasts
            }
        }

        if bell_flash_until.is_some_and(|until| Instant::now() >= until) {
            bell_flash_until = None;
            needs_redraw = true;
        }

        // Focus events are sent when VT switch signals are processed above
        // (VtSwitcher handles SIGUSR1/SIGUSR2 for acquire/release)

        // IME auto-switch removed - user controls via fcitx5's Ctrl+Space

        let _ = term;
        // Keep the idle deadline in the normal poll set. After expiry there
        // is no timer until activity resumes. A live config change may undo
        // an idle hide, but must not undo a hide caused by typing.
        let mut pointer_deadline = None;
        if restore.master && !pending_initial_modeset && pointer_present && (!mouse_hidden || idle_hidden) {
            if cfg.mouse.hide_after_ms > 0 && !pointer.captured() && pointer.forced_local == 0 {
                pointer_deadline = Some(last_pointer_activity + Duration::from_millis(cfg.mouse.hide_after_ms.into()));
            }
            let expired = pointer_deadline.take_if(|at| Instant::now() >= *at).is_some();
            if expired != idle_hidden {
                idle_hidden = expired;
                mouse_hidden = expired;
                if expired {
                    if let Some(cursor) = &hw_cursor { cursor.hide(); } else { needs_redraw = true; }
                } else {
                    let pos = display_config.cursor_position(mouse_x, mouse_y);
                    if !drm::HardwareCursor::position(&mut hw_cursor, pos, true) { needs_redraw = true; }
                }
            }
        }
        if restore.master && !pending_initial_modeset && !mouse_hidden {
            let tab = tab_mgr.active_tab();
            // Match the owner of pointer events, even if the mouse hasn't
            // moved since an overlay opened or an application drag ended.
            let owner = if url_menu.is_some() || notification_panel_open || pointer.tab.is_some() {
                None
            } else if pointer.captured() {
                Some(tab.active_pane)
            } else if tab_bar_visible && mouse_y as f32 >= tab_bar_y {
                None
            } else {
                tab.zoomed_pane.or_else(|| tab.pane_at(mouse_x as f32, mouse_y as f32))
            };
            use terminal::pointer_shape::PointerShape;
            let divider = pointer.divider.as_ref().map(|drag| &drag.divider).or_else(|| {
                if owner.is_some() || url_menu.is_some() || notification_panel_open || pointer.tab.is_some() || tab.zoomed_pane.is_some() {
                    return None;
                }
                tab.layout.divider_at(mouse_x as f32, mouse_y as f32)
            });
            let shape = match divider.map(|d| d.direction) {
                Some(pane::Direction::Horizontal) => PointerShape::EwResize,
                Some(pane::Direction::Vertical) => PointerShape::NsResize,
                None => owner.and_then(|id| tab.panes.get(&id))
                    .map(|pane| pane.terminal.grid.pointer_shape()).unwrap_or_default(),
            };
            if hw_cursor.as_mut().is_some_and(|cursor| cursor.shape != shape && !cursor.set_shape(shape)) {
                hw_cursor = None;
                needs_redraw = true;
            }
            if hw_cursor.is_none() && software_shape != shape {
                software_shape = shape;
                needs_redraw = true;
            }
        }
        // === Advance image animations ===
        {
            let now = std::time::Instant::now();
            let tab = tab_mgr.active_tab_mut();
            for pane in tab.panes.values_mut() {
                if tab.zoomed_pane.is_none_or(|id| pane.id == id) {
                    needs_redraw |= pane.terminal.advance_animations(now);
                }
            }
        }

        // Keep the existing timer cadence for IME events, key repeats and overlays.
        if virtual_repaint.is_some_and(|at| Instant::now() >= at) {
            virtual_repaint = None;
            // An unchanged video overlay can otherwise skip the flip entirely.
            tab_mgr.active_terminal_mut().mark_all_dirty();
            needs_redraw = true;
        }
        if present_retry.is_some_and(|at| Instant::now() >= at) {
            present_retry = None;
            needs_redraw = true;
        }
        scanout.release_idle_video();
        if scanout.deadline().is_some() {
            scanout.dispatch(&drm_device, &display_config, || {
                #[cfg(all(target_os = "linux", feature = "seatd"))]
                if let Some(seat) = &seat_session { return seat.borrow().is_active(); }
                vt_switcher.as_ref().is_none_or(|vt| vt.is_focused())
            });
            if scanout.deadline().is_none() {
                needs_redraw |= scanout.recovering();
                if !display_paused && scanout.normal_route()
                    && profiles.history.get(&display_config.connector_handle) != Some(&display_config.mode)
                {
                    profiles.remember(&display_config);
                }
                startup.finish();
                if !std::mem::replace(&mut in_memory, true) { utils::priority::keep_in_memory(); }
                latency::flip_done();
                if let Some(at) = scanout.take_flip() { pacing.flipped(at, refresh_period(&display_config)); }
            }
        }
        // Move with the frames. A display without a real refresh would
        // otherwise draw far more of them than anyone can see. Look for a
        // finished flip first, or input since then would draw a frame
        // without the motion.
        let can_draw = scanout.deadline().is_none() && present_retry.is_none();
        if let Some(motion) = glide.as_mut().filter(|_| can_draw && Instant::now() >= glide_next) {
            let now = Instant::now();
            let period = refresh_period(&display_config);
            glide_next = now + period * 3 / 4;
            let now = motion.frame_time(now, pacing.refresh(now, period));
            let pane = tab_mgr.active_tab_mut().panes.get_mut(&motion.pane);
            if let Some(term) = pane.map(|p| &mut p.terminal).filter(|t| !t.is_synchronized_update()) {
                let (changed, stuck) = HistorySlide::scroll(&mut history_slide, term, motion.pane, motion.stream,
                    motion.pointer, motion.advance(now), cell_h as f64);
                needs_redraw |= changed;
                if stuck || motion.finished(now) { glide = None; }
            }
        }
        let awaiting_echo = echo_wait_until.is_some();
        // Another reason to draw, or the echo itself, ends the wait for it.
        if echo_wait_until.is_some_and(|at| needs_redraw || Instant::now() >= at) {
            echo_wait_until = None;
            needs_redraw = true;
        }
        // A single synchronized pane cannot be presented. Preserve the
        // request before touching the GPU, including for an empty update.
        if needs_redraw && (tab_mgr.is_zoomed() || tab_mgr.active_tab().pane_count() == 1)
            && tab_mgr.active_terminal().is_synchronized_update()
        {
            tab_mgr.active_terminal_mut().grid.defer_sync_redraw();
            needs_redraw = false;
            scroll_batch = None;
        }
        let focused = tab_mgr.active_terminal_mut();
        let paste_poll = if needs_redraw && !focused.grid.image_placements.is_empty() {
            focused.clipboard.reply_poll_deadline()
        } else {
            None
        };
        // A producer can briefly drain the PTY between writes. Batch multi-line
        // bursts and keep the original deadline even across short trailing reads.
        // A lone line or pair of lines stays immediate on an idle terminal.
        // Poll input and display events too, and never defer a user action.
        let scrolled = focused.grid.scrollback_total().saturating_sub(previous_scroll);
        let mut scroll_poll = None;
        let mut prefetch_scroll = false;
        if visible_changed && (!had_input || (cursor_only && hw_cursor.is_some()))
            && !awaiting_echo && (scrolled > 0 || focused.grid.region_scrolled > previous_region_scroll)
            && !focused.grid.frame_complete && !focused.is_synchronized_update()
            && focused.grid.image_placements.is_empty()
        {
            // Leave isolated region edits immediate. A sustained backlog can
            // briefly drain mid-write, including when a header is fixed.
            let filled = focused.grid.region_scrolled.saturating_sub(previous_region_scroll) >= focused.grid.rows();
            let burst = scrolled >= 3 || (scrolled > 0 && scroll_batch.is_some()) || filled
                || scroll_batch.is_some_and(|(_, backlog)| backlog >= 4);
            let queued = focused.has_buffered_output()
                || terminal::pty::fd_has_unread_bytes(focused.output_fd());
            prefetch_scroll = (scrolled > 0 || queued || burst) && tab_mgr.active_tab().pane_count() == 1;
            if (queued || burst) && prefetch_scroll {
                tab_mgr.active_terminal_mut().start_scroll_reader();
                let now = Instant::now();
                let (until, backlog) = scroll_batch.get_or_insert_with(|| {
                    let hz = display_config.mode.vrefresh().max(1) as u64;
                    (now + Duration::from_micros((1_000_000 / hz).min(12_000)), 0)
                });
                if now < *until {
                    scroll_poll = Some(if queued {
                        *backlog = backlog.saturating_add(1);
                        now
                    } else {
                        // Allow spaced buffered writes to join the batch. Once
                        // four PTY passes have left more data waiting, favor
                        // presenting the tail of the continuous stream sooner.
                        let grace = if filled || *backlog >= 4 { 1 } else { 2 };
                        (*until).min(now + Duration::from_millis(grace))
                    });
                }
            }
        }
        if tab_mgr.active_tab().panes.values().any(|p| !p.terminal.dirty_image_ids.is_empty()) {
            image_changed = Some(Instant::now());
        }
        // Overlap a large image upload with the previous flip. Only a
        // complete, single-image frame is stable until the next draw.
        if scanout.deadline().is_some() && restore.master && visible_changed
            && !had_input && present_retry.is_none() && tab_mgr.active_tab().pane_count() == 1
        {
            let pane = tab_mgr.active_tab_mut().active_pane_mut();
            let term = &mut pane.terminal;
            if term.grid.frame_complete && !term.is_synchronized_update() && !scanout.showing_video() {
                image_renderer.stage_replacement(gl, pane.id.0, term);
            }
        }
        if display_request.is_some() && scanout.deadline().is_none() { continue 'main_loop; }
        let now = Instant::now();
        let mut pace = None;
        if needs_redraw && scanout.deadline().is_none() && present_retry.is_none() && glide.is_none()
            && tab_mgr.active_tab().panes.values().all(|p| p.terminal.scroll_offset == 0)
            // Uploads need the whole period, images at rest do not. One that
            // arrives halfway misses the refresh, so expect more for a second.
            && image_changed.is_none_or(|at| now - at > Duration::from_secs(1))
        {
            pace = pacing.start(now, refresh_period(&display_config));
            // Joining more output must not cost the refresh.
            if let Some(at) = pace { scroll_poll = scroll_poll.map(|poll| poll.min(at)).filter(|_| now < at); }
            pace = pace.filter(|at| now < *at);
        }
        if display_paused || !needs_redraw || present_retry.is_some() || scanout.deadline().is_some()
            || paste_poll.is_some() || scroll_poll.is_some() || pace.is_some()
        {
            if drm::shutdown_requested() {
                info!("Shutdown signal received, exiting...");
                break;
            }
            // Only the spare can be discarded. The retained target still
            // supplies unchanged rows and must survive an idle period.
            if !needs_redraw && scanout.deadline().is_none()
                && spare_expiry.is_some_and(|at| Instant::now() >= at)
            {
                if let Some(buffer) = spare_fbo.take() {
                    buffer.destroy(gl);
                    info!("Released idle scroll framebuffer");
                }
                spare_expiry = None;
            }
            if !needs_redraw && !display_paused && restore.master && scanout.deadline().is_none()
                && present_retry.is_none() && compiler_release.is_some_and(|at| Instant::now() >= at)
            {
                compiler_release = None;
                blitter = fbo.as_ref().map(|buffer| Rc::clone(buffer.blitter()))
                    .or_else(|| gpu::Blitter::new(gl).inspect_err(|e| warn!("Screen copy unavailable: {e:#}")).ok());
                egl_context.release_shader_compiler();
                trim_heap();
            }
            idle_fds.clear();
            if scanout.deadline().is_some() {
                idle_fds.push(read_pollfd(drm_device.as_raw_fd()));
            }
            #[cfg(target_os = "linux")]
            {
                idle_fds.extend(config_watchers.iter().map(|watcher| read_pollfd(watcher.fd())));
                if restore.master {
                    if let Some(monitor) = &hotplug_monitor { idle_fds.push(read_pollfd(monitor.as_raw_fd())); }
                }
            }
            #[cfg(all(target_os = "linux", feature = "seatd"))]
            if let Some(seat) = &seat_session {
                if let Ok(fd) = seat.borrow_mut().get_fd() { idle_fds.push(read_pollfd(fd)); }
            }
            idle_fds.extend(ime_states.values().filter_map(|state| state.client.as_ref())
                .map(|ime| read_pollfd(ime.wake_fd())));
            if let Some(kb) = &evdev_keyboard {
                if kb.resume_deadline().is_none() { idle_fds.push(read_pollfd(kb.fd())); }
            }
            if read_tty && keyboard.is_some() {
                idle_fds.push(read_pollfd(libc::STDIN_FILENO));
            }
            #[cfg(target_os = "linux")]
            if let Some(vt) = &vt_switcher {
                idle_fds.push(read_pollfd(vt.as_raw_fd()));
            }
            if let Some(anchor) = &login_anchor { idle_fds.push(read_pollfd(anchor.output_fd())); }
            poll_terminals(&mut idle_fds, &tab_mgr, present_retry.is_none() && !display_paused);
            let now = Instant::now();
            // Keep the existing upper bound for housekeeping even if no
            // visible pane needs a blink timer after a keystroke.
            let blink_interval = Duration::from_millis(CURSOR_BLINK_INTERVAL_MS);
            let mut deadline = now + blink_interval;
            #[cfg(all(target_os = "linux", feature = "seatd"))]
            if let Some(at) = verify_seat { deadline = deadline.min(at); }
            for when in [evdev_keyboard.as_ref().and_then(|kb| kb.resume_deadline()),
                         evdev_keyboard.as_ref().and_then(|kb| kb.display_keys.deadline()),
                         trial_until, output_retry, probe_retry, scanout.deadline(), present_retry, virtual_repaint,
                         pointer_deadline, pointer.drag.as_ref().and_then(|d| d.deadline()),
                         glide.as_ref().filter(|_| scanout.deadline().is_none() && present_retry.is_none()).map(|_| glide_next),
                         pace,
                         scroll_poll, paste_poll, bell_flash_until, echo_wait_until, evdev_keyboard.as_ref().and_then(|kb| kb.next_repeat()),
                         toast_notifications.iter().map(|t| t.show_until).min()].into_iter().flatten() {
                deadline = deadline.min(when);
            }
            for (index, tab) in tab_mgr.tabs.iter().enumerate() {
                for pane in tab.panes.values() {
                    if pane.terminal.search_pending() { deadline = now; }
                    if let Some(at) = pane.terminal.file_wait(&mut idle_fds, now) {
                        deadline = deadline.min(at);
                    } else if pane.terminal.has_buffered_output() && (display_paused || present_retry.is_some() || !tab_mgr.awaiting_present(index, pane)) { deadline = now; }
                    if let Some(at) = pane.terminal.grid.sync_deadline { deadline = deadline.min(at); }
                    if index == tab_mgr.active_tab && tab.zoomed_pane.is_none_or(|id| pane.id == id) {
                        let cursor = (pane.id == tab.active_pane).then_some(last_blink_toggle + blink_interval);
                        if let Some(at) = pane.terminal.blink_deadline(cursor, last_text_blink + blink_interval) {
                            deadline = deadline.min(at);
                        }
                        if let Some(at) = pane.terminal.animation_deadline() { deadline = deadline.min(at); }
                    }
                }
            }
            let ime_timer = pending_ime.as_ref().is_some_and(|(_, _, job)| !job.register(&mut idle_fds));
            let screenshot_timer = screenshot_job.as_ref().is_some_and(|job| !job.register(&mut idle_fds));
            let history_timer = history_job.as_ref().is_some_and(|(_, job)| !job.register(&mut idle_fds));
            if ime_timer || screenshot_timer || history_timer || !pending_input.is_empty() {
                deadline = deadline.min(now + Duration::from_millis(8));
            }
            wait_for_terminals(&mut idle_fds, deadline, &tab_mgr);
            continue;
        }
        // A full PTY can stall the writer while the driver is busy. Drain
        // between rendering stages without changing this frame's grid.
        if prefetch_scroll { tab_mgr.active_terminal_mut().prefetch_pty(); }
        scroll_batch = None;
        needs_redraw = false;
        startup.mark("frame_start");
        latency::frame_start();
        pacing.started(Instant::now(), refresh_period(&display_config));
        let recycled_atlas = glyph_atlas.recycle_if_full() | emoji_atlas.recycle_if_full();
        if recycled_atlas {
            for pane in tab_mgr.active_tab_mut().panes.values_mut() { pane.terminal.mark_all_dirty(); }
        }

        // A cursor move normally only updates the overlay. If the cursor
        // breaks a shaping run, also refresh its old and new cached text.
        if text_shaper.is_some() {
            let tab = tab_mgr.active_tab_mut();
            let term = &tab.active_pane().terminal;
            let grid = &term.grid;
            let col = grid.cursor_col;
            let row = grid.cursor_row;
            let current = (term.scroll_offset == 0 && grid.cursor_visible() && term.copy_mode.is_none()
                && col < grid.cols() && grid.cell(row, col).ch() != ' ')
                .then(|| (tab.active_pane, grid.scrollback_total() + row as u64, col));
            if current != last_shaping_cursor {
                for (id, line, _) in last_shaping_cursor.into_iter().chain(current) {
                    if let Some(pane) = tab.panes.get_mut(&id) {
                        let grid = &mut pane.terminal.grid;
                        if let Some(row) = line.checked_sub(grid.scrollback_total()) {
                            grid.mark_dirty(row as usize);
                        }
                    }
                }
                last_shaping_cursor = current;
            }
        }

        for pane in tab_mgr.active_tab_mut().panes.values_mut() {
            let term = &mut pane.terminal;
            if term.is_synchronized_update() { continue; }
            let plain = term.scroll_offset == 0 && term.selection.is_none() && term.search.is_none()
                && term.copy_mode.is_none();
            term.grid.skip_unchanged_rows(plain);
        }

        // Drop the active terminal borrow before rendering
        // (We'll re-borrow per-pane for multi-pane rendering)
        image_renderer.sync_textures(gl, |pane, id| {
            tab_mgr.tabs.iter().find_map(|tab| tab.panes.get(&pane::PaneId(pane)))
                .filter(|pane| pane.terminal.images.contains(id))
                .map(|pane| pane.terminal.dirty_image_ids.contains(&id))
        });
        // Choose the render target
        let multi_pane = tab_mgr.active_tab().pane_count() > 1
            && tab_mgr.active_tab().zoomed_pane.is_none();
        let canvas_bg = if multi_pane { config_bg } else {
            tab_mgr.active_terminal().grid.display_colors().1
        };
        // For short prompts and large bursts a complete draw can be
        // cheaper than sampling the retained frame. Keep small scrolls
        // cached so the next frame can reuse the unchanged rows.
        let term = tab_mgr.active_terminal();
        let grid = &term.grid;
        let owner = tab_mgr.active_pane_id();
        // A skipped swap or a transition to a hardware plane breaks the
        // sequence. Publish a new history only after a successful flip.
        let prior_edit = edit_history.take();
        let mut reuse_video = None;
        let mut video = if tab_mgr.active_tab().pane_count() == 1 && tab_mgr.tab_count() == 1
            && hw_cursor.is_some() && url_menu.is_none() && key_mode.is_none() && !notification_panel_open
            && restore.master && screenshot_request.is_none() && preedit.is_empty()
            && candidate_state.is_none() && toast_notifications.is_empty() && bell_flash_until.is_none()
        {
            drm::video::candidate(term, &display_config, (margin_x, margin_y), (cell_w, cell_h))
                .and_then(|(region, image)| {
                    let key = image.scanout_key();
                    if scanout.can_reuse_video(owner, region, key) {
                        reuse_video = Some((region, key));
                        return None;
                    }
                    if !grid.has_dirty_rows() { return None; }
                    scanout.prepare(&drm_device, &display_config, region, image)
                })
        } else { None };
        // A synchronized update can end without changing either plane.
        // Retire the PTY boundary even when no flip is needed, otherwise
        // a client such as Yazi cannot send the following frame.
        if reuse_video.is_some() && !grid.text_dirty() {
            let term = tab_mgr.active_terminal_mut();
            term.dirty_image_ids.clear();
            term.clear_dirty();
            term.grid.frame_complete = false;
            continue;
        }
        use drm::atomic::Layout;
        if video.as_ref().is_some_and(|v| v.region.layout == Layout::Direct
            || (!grid.text_dirty() && scanout.can_reuse_terminal(owner, v.region)))
        {
            if vt_switcher.as_ref().is_some_and(|vt| !vt.is_focused()) { continue; }
            let v = video.take().unwrap();
            let region = v.region;
            startup.mark("rendered");
            latency::rendered();
            let result = if region.layout == Layout::Direct {
                scanout.present(&drm_device, &display_config, drm::scanout::Frame::direct(v))
            } else {
                scanout.update_video(&drm_device, &display_config, v, owner)
            };
            match result {
                Ok(()) => {
                    // No EGL swap or GL work on a video-only frame. Force a
                    // complete repaint when returning to the retained image.
                    previous_background = None;
                    let term = tab_mgr.active_terminal_mut();
                    term.dirty_image_ids.clear();
                    term.clear_dirty();
                    term.grid.frame_complete = false;
                    if scanout.deadline().is_none() && scanout.normal_route() && profiles.history.get(&display_config.connector_handle) != Some(&display_config.mode) {
                        profiles.remember(&display_config);
                    }
                    startup.mark("submitted");
                    latency::presented(false);
                    failed_frames = 0;
                    recovery_at = None;
                    recovery_delay = Duration::from_millis(100);
                    last_present_warning = None;
                    continue;
                }
                Err(e) => {
                    #[cfg(all(target_os = "linux", feature = "seatd"))]
                    if seat_disabled_during_present(&e)? { continue 'main_loop; }
                    log::debug!("KMS video update rejected: {e}");
                    scanout.reject(region);
                }
            }
        }
        let promoted = video.as_ref().map(|v| v.region).or(reuse_video.map(|v| v.0));
        let direct_frame = !multi_pane && !term.is_synchronized_update()
            && ((grid.has_dirty_rows()
                    && grid.image_placements.iter().any(|p| term.placement_in_view(p)))
                || (term.scroll_offset == 0 && grid.image_placements.is_empty()
                    && (previous_layout.is_empty()
                        || (grid.is_all_dirty() && (scrolled == 0 || scrolled > grid.rows() as u64 / 4))
                        // A scrolling region can replace nearly every row without
                        // advancing history. Avoid building a retained target just
                        // to draw it in full and copy it to the scanout buffer.
                        || grid.large_region_update()
                        // Resetting margins can move the cursor without changing
                        // text. Avoid creating a target just for that transition.
                        || (previous_background.is_none() && previous_region != grid.scroll_region()
                            && !grid.has_dirty_rows())
                        || (hw_cursor.is_some() && grid.is_sparse_screen()))
                    && !grid.has_color_symbols()));
        // Reuse the actual back buffer only while a contiguous edit band
        // (including its cursor) is the sole changing part of the scene.
        // Every buffer in the age interval must have this same signature.
        let text_only = grid.image_placements.is_empty();
        let edit = if direct_frame && promoted.is_none() && display_config.rotation == 0
            && hw_cursor.is_some() && restore.master
            && tab_mgr.tab_count() == 1 && tab_mgr.active_tab().pane_count() == 1
            && term.selection.is_none() && term.copy_mode.is_none() && term.search.is_none()
            && url_menu.is_none() && key_mode.is_none() && !notification_panel_open && toast_notifications.is_empty() && bell_flash_until.is_none()
            && preedit.is_empty() && candidate_state.is_none() && term.progress.visible().is_none()
            && term.scroll_offset == 0 && cell_h.fract() == 0. && margin_y.fract() == 0. && !grid.is_all_dirty()
        {
            grid.cursor_edit_band().and_then(|band| {
                // Sparse text still uses the single-row path. With previews,
                // isolation checks every dirty row plus the guard on each side.
                if text_only && band.1 - band.0 != 1 { return None; }
                let images = if text_only { None } else { Some(term.isolated_images(cell_w, cell_h)?) };
                let key = (owner, images, band, canvas_bg, margin_x, margin_y, cell_w, cell_h);
                let (history, reuse) = EditHistory::next(prior_edit, key, egl_context.buffer_age());
                Some((history, reuse.then_some(band)))
            })
        } else { None };
        let edit_band = edit.as_ref().and_then(|(_, band)| *band);
        let reuse_edit = edit_band.is_some();
        // Keep the existing narrow scissor for one-line preview edits.
        let single_preview_row = !text_only && edit_band.is_some_and(|(first, end)| end == first + 1);
        let mut retained = if direct_frame {
            gpu::Fbo::unbind(gl);
            unsafe {
                gl.viewport(0, 0, display_config.width as i32, display_config.height as i32);
                gl.clear_color(canvas_bg.0, canvas_bg.1, canvas_bg.2, 1.0);
                if let Some((first, end)) = edit_band {
                    let top = (margin_y + first as f32 * cell_h) as i32;
                    let bottom = (margin_y + end as f32 * cell_h) as i32;
                    gl.enable(glow::SCISSOR_TEST);
                    // Include a guard row at both edges for overhanging ink.
                    let guard = if single_preview_row { 0 } else { cell_h as i32 };
                    gl.scissor(0, display_config.height as i32 - bottom - guard,
                        display_config.width as i32, bottom - top + 2 * guard);
                }
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            None
        } else {
            let buffer = match &mut fbo {
                Some(buffer) => buffer,
                None => match gpu::Fbo::new_with(gl, display_config.width, display_config.height, blitter.as_ref()) {
                    Ok(buffer) => fbo.insert(buffer),
                    Err(e) => {
                        warn!("Display buffer unavailable, retrying with a tested surface: {e:#}");
                        failed_modes.record(display_config.connector_handle.into(), display_config.mode, Instant::now());
                        display_request = Some(Request::Recover);
                        continue 'main_loop;
                    }
                },
            };
            buffer.bind(gl);
            Some(buffer)
        };

        for (id, pane) in &mut tab_mgr.active_tab_mut().panes {
            pane.terminal.invalidate_highlights(*id == current_active_pid);
        }
        // Check if any pane has dirty content requiring FBO re-render
        let any_content_dirty = if multi_pane {
            tab_mgr.active_tab().panes.values()
                .any(|p| p.terminal.grid.has_dirty_rows())
        } else {
            true // single-pane handles its own dirty tracking
        };

        // === Full rendering pipeline for all panes ===
        let tab_bar_info = &tab_bar.items;
        let tab = tab_mgr.active_tab();
        let single = [(current_active_pid, tab.active_pane().rect)];
        let frame_layout = if multi_pane { tab.layout.tiles.as_slice() } else { &single };
        let layout_changed = previous_layout != frame_layout;
        let full_clear = direct_frame || layout_changed || previous_background != Some(canvas_bg);
        previous_background = (!direct_frame).then_some(canvas_bg);
        if layout_changed {
            previous_layout.clear();
            previous_layout.extend_from_slice(frame_layout);
        }
        if let Some(buffer) = retained.as_deref().filter(|_| full_clear) {
            buffer.clear(gl, canvas_bg.0, canvas_bg.1, canvas_bg.2, 1.0);
        }
        // A pane inside a synchronized update is not drawn now. Its rows
        // were just cleared, so draw all of them when the update ends.
        if full_clear {
            for pane in tab_mgr.active_tab_mut().panes.values_mut() {
                if pane.terminal.is_synchronized_update() {
                    pane.terminal.grid.mark_all_dirty();
                }
            }
        }

        // Reuse only a stable, unrotated live text pane.
        // Both frames must qualify. A declined copy retains full damage.
        let term = tab_mgr.active_terminal_mut();
        let track_scroll = reuse_scroll && !multi_pane && display_config.rotation == 0
            && tab_bar_info.is_empty() && cell_h.fract() == 0.0
            && margin_y + cell_h * term.grid.rows() as f32 <= screen_h as f32
            && term.scroll_offset == 0 && !term.is_synchronized_update()
            && term.selection.is_none() && term.search.is_none() && term.copy_mode.is_none()
            && term.grid.image_placements.is_empty();
        let shift = if track_scroll && !full_clear { term.grid.plan_scroll_copy() } else { 0 };
        // A slide over history moves the same picture by a few pixels. Reuse
        // it between whole rows, where the grid clips the ink of its rows.
        let clipped = history_slide.as_ref().map_or(0.0, |s| (s.clipped * cell_h as f64).round() as f32);
        let view_pane = history_slide.as_ref().map_or(current_active_pid, |s| s.pane);
        let view = tab_mgr.active_tab().panes.get(&view_pane).filter(|pane| {
            let term = &pane.terminal;
            !direct_frame && display_config.rotation == 0
                && term.scroll_offset > 0 && !term.is_synchronized_update()
                && term.selection.is_none() && term.search.is_none() && term.copy_mode.is_none()
                && term.grid.image_placements.is_empty()
        }).and_then(|pane| {
            let rect = if multi_pane { pane.rect } else {
                pane::PaneRect::new(0.0, margin_y, screen_w as f32, screen_h as f32 - margin_y)
            };
            let height = pane.terminal.grid.rows() as f32 * cell_h;
            let area = (rect.x, rect.y, rect.width, height);
            let whole = [area.0, area.1, area.2, cell_h].iter().all(|v| v.fract() == 0.0);
            let position = pane.terminal.scroll_offset as i64 * cell_h as i64 - clipped as i64;
            (whole && height <= rect.height).then_some((position, (view_pane, area, cell_h)))
        });
        let slide = view.zip(drawn_view).filter(|((_, key), (_, drawn))| {
            reuse_scroll && !full_clear && clipped > 0.0 && key == drawn
                && tab_mgr.active_tab().panes[&view_pane].terminal.grid.only_view_moved()
        }).map(|((new, (_, area, _)), (old, _))| ((new - old) as f32, area))
            .filter(|(moved, area)| *moved != 0.0 && moved.abs() <= area.3 * 0.75);
        drawn_view = view;
        let mut exposed = None;
        if shift > 0 || slide.is_some() {
            let cached = retained.as_deref_mut().expect("scroll copy requires a retained frame");
            if spare_fbo.is_none() {
                match cached.spare(gl) {
                    Ok(buffer) => spare_fbo = Some(buffer),
                    Err(e) => {
                        warn!("Scroll buffer unavailable: {e}");
                        reuse_scroll = false;
                        cached.bind(gl);
                    }
                }
            }
            if let Some(dst) = &mut spare_fbo {
                let rows = tab_mgr.active_terminal().grid.rows() as f32;
                let (up, (x, y, w, h)) = slide.map_or(
                    (shift as f32 * cell_h, (0.0, margin_y, screen_w as f32, rows * cell_h)),
                    |(moved, area)| (-moved, area));
                dst.copy_rows(gl, cached, (x as i32, y as i32, w as i32, h as i32), up as i32,
                              (!multi_pane).then_some(canvas_bg));
                std::mem::swap(dst, cached);
                if slide.is_some() {
                    // Ink reaching in from the row beyond the old edge was not
                    // drawn. Repeat that row's height too.
                    let height = (up.abs() + cell_h).min(h);
                    let top = if up < 0.0 { y } else { y + h - height };
                    exposed = Some((view_pane, top, height));
                } else {
                    tab_mgr.active_terminal_mut().grid.scroll_copied(shift);
                }
                spare_expiry = Some(Instant::now() + Duration::from_secs(30));
            }
        }

        if !direct_frame {
            for pane in tab_mgr.active_tab_mut().panes.values_mut() { pane.terminal.grid.spread_overhang(); }
        }
        let term = tab_mgr.active_terminal();

        // Restrict the final retained texture copy only on a stable text
        // surface. Scroll copies move the whole grid, not just the new rows.
        // If VT loss defers the swap, the next frame must be a full copy.
        let mut next_history = std::mem::take(&mut blit_history);
        let blit_rows = if !full_clear && shift == 0 && !multi_pane && display_config.rotation == 0
            && !term.grid.is_all_dirty() && term.grid.image_placements.is_empty()
            && !term.is_synchronized_update() && term.scroll_offset == 0
            && term.selection.is_none() && term.copy_mode.is_none() && term.search.is_none()
            && tab_bar_info.is_empty() && url_menu.is_none() && key_mode.is_none() && !notification_panel_open
            && preedit.is_empty() && candidate_state.is_none() && toast_notifications.is_empty()
            && bell_flash_until.is_none() && term.progress.visible().is_none()
        {
            let grid = &term.grid;
            let tiles = grid.rows().div_ceil(64).max(1);
            let bit = |row: usize| 1u64 << (row / tiles).min(63);
            let dirty = grid.dirty_row_indices().fold(0, |mask, row| mask | bit(row));
            let pointer = (hw_cursor.is_none() && !mouse_hidden && !pending_initial_modeset)
                .then(|| software_shape.bounds(mouse_x.round() as i32, mouse_y.round() as i32));
            let cursor = if grid.cursor_visible() { bit(grid.cursor_row) } else { 0 };
            next_history.record(egl_context.buffer_age(), dirty, cursor, pointer)
                .map(|damage| (damage, margin_y, tiles as f32 * cell_h))
        } else {
            next_history = Default::default();
            None
        };

        // Build pane render list: inactive panes first, active pane last
        // (active pane is rendered last so its overlays are on top)
        let pane_render_list: Vec<(pane::PaneId, bool)> = if multi_pane {
            let tab = tab_mgr.active_tab();
            let active_pid = tab.active_pane;
            let mut list: Vec<_> = tab.panes.keys()
                .map(|&pid| (pid, pid == active_pid))
                .collect();
            list.sort_by_key(|&(_, is_active)| is_active);
            list
        } else {
            vec![(current_active_pid, true)]
        };

        let ascent = glyph_atlas.ascent;


        for &(render_pane_id, is_active) in &pane_render_list {
        // --- Per-pane variable setup ---
        // Shadow margin_x/margin_y with per-pane values so existing code works unchanged
        #[allow(unused_variables)]
        let (margin_x, margin_y) = if multi_pane {
            let tab = tab_mgr.active_tab();
            let pane = &tab.panes[&render_pane_id];
            (pane.rect.x, pane.rect.y)
        } else {
            (margin_x, margin_y)
        };

        let tab = tab_mgr.active_tab();
        let pane = &tab.panes[&render_pane_id];
        let term = &pane.terminal;
        let mut placeholder_tiles = Vec::new();
        let grid = &term.grid;
        if term.is_synchronized_update() { continue; }
        let pane_dirty = grid.has_dirty_rows();
        if !full_clear && !pane_dirty { continue; }
        // A placement can blend over multiple rows. Redraw that pane together
        // while one is in view; placements scrolled out of view do not count.
        let images_in_view = grid.image_placements.iter().any(|p| term.placement_in_view(p));
        let shift = history_slide.as_ref()
            .filter(|s| s.pane == render_pane_id && term.scroll_offset != 0)
            .map_or(0.0, |s| (s.clipped * cell_h as f64).round() as f32);
        let view_top = margin_y;
        let margin_y = view_top - shift;
        let exposed = exposed.filter(|e| e.0 == render_pane_id).map(|(_, top, height)| (top, height));
        let view_rows = grid.rows() + usize::from(shift > 0.0);
        let partial_render = (reuse_edit && !text_only)
            || (shift == 0.0 && !full_clear && !grid.is_all_dirty() && !images_in_view);
        // Replay neighbours of both guard rows as well. The scissor
        // clips their ink and leaves all isolated image pixels untouched.
        let repaint_row = |row| match (edit_band, exposed) {
            (Some(_), _) if single_preview_row => grid.is_row_dirty(row),
            (Some((first, end)), _) => text_only || (first.saturating_sub(2)..end + 2).contains(&row),
            (None, Some((top, height))) => {
                let y = margin_y + row as f32 * cell_h;
                y + 2.0 * cell_h > top && y - cell_h < top + height
            }
            (None, None) => !partial_render || grid.is_row_dirty(row),
        };
        // A virtual placement can outlive the last placeholder on screen.
        // Full pane draws rebuild visibility while emitting the actual tiles.
        if !partial_render {
            for p in grid.image_placements.iter().filter(|p| p.is_virtual) {
                if let Some(image) = term.images.get(p.id) {
                    image.placeholder_visible.set(false);
                }
            }
        }
        let (fg_color, bg_color) = grid.display_colors();
        if let Some(fbo) = retained.as_deref().filter(|_| !full_clear || bg_color != canvas_bg) {
            let mut rect = pane.rect;
            // LCD filtering and italic bearings can extend past the first
            // and last columns. Erase those fringes with the affected rows.
            // A split pane must never clear its neighbour's pixels.
            // Accents and descenders do the same above and below the grid.
            let (mut above, mut below) = (0.0, 0.0);
            if !multi_pane {
                above = rect.y;
                below = screen_h as f32 - rect.y - grid.rows() as f32 * cell_h;
                rect = pane::PaneRect::new(0.0, 0.0, screen_w as f32, screen_h as f32);
            }
            if let Some((top, height)) = exposed {
                // A frame at a whole row may have left ink below the grid.
                let end = view_top + grid.rows() as f32 * cell_h;
                let rest = (rect.x, end, rect.width, rect.y + rect.height - end);
                fbo.clear_regions(gl, [(rect.x, top, rect.width, height), rest], 0, bg_color);
            } else if partial_render {
                let mut rows = grid.dirty_row_indices().peekable();
                let bands = std::iter::from_fn(|| {
                    let first = rows.next()?;
                    let mut end = first + 1;
                    while rows.next_if_eq(&end).is_some() { end += 1; }
                    let mut top = pane.rect.y + first as f32 * cell_h;
                    let mut height = (end - first) as f32 * cell_h;
                    if first == 0 { top -= above; height += above; }
                    if end == grid.rows() { height += below; }
                    Some((rect.x, top, rect.width, height))
                });
                fbo.clear_regions(gl, bands, display_config.rotation, bg_color);
            } else {
                fbo.clear_regions(gl, [(rect.x, rect.y, rect.width, rect.height)], display_config.rotation, bg_color);
            }
        }

        text_renderer.begin();
        text_renderer.set_bg_color(bg_color.0, bg_color.1, bg_color.2);
        emoji_renderer.begin();
        curly_renderer.begin();
        let line_h = decoration_height(cell_h);

        // Effective foreground color: OSC 10 > config > hardcoded white
        let default_fg = [fg_color.0, fg_color.1, fg_color.2, 1.0];
        let default_bg = [bg_color.0, bg_color.1, bg_color.2, 1.0];

        // Helper to get foreground color, using default_fg for Color::Default
        // Uses grid.color_to_rgba for custom ANSI palette support
        let effective_fg = |color: &terminal::grid::Color| -> [f32; 4] {
            if matches!(color, terminal::grid::Color::Default) {
                default_fg
            } else {
                grid.color_to_rgba(color, true)
            }
        };

        // Helper to get background color, using default_bg for Color::Default
        // Uses grid.color_to_rgba for custom ANSI palette support
        let effective_bg = |color: &terminal::grid::Color| -> [f32; 4] {
            if matches!(color, terminal::grid::Color::Default) {
                default_bg
            } else {
                grid.color_to_rgba(color, false)
            }
        };

        let mut last_luma = [([f32::NAN; 3], 0.0); 2];
        let mut luma = |slot: usize, color: &[f32]| {
            let rgb = [color[0], color[1], color[2]];
            if last_luma[slot].0 != rgb {
                last_luma[slot] = (rgb, 0.2126 * srgb_level(rgb[0])
                    + 0.7152 * srgb_level(rgb[1]) + 0.0722 * srgb_level(rgb[2]));
            }
            last_luma[slot].1
        };
        let lcd_mix_for = |fg_luma: f32, bg_luma: f32, bg: [f32; 3]| {
            let chroma = bg[0].max(bg[1]).max(bg[2]) - bg[0].min(bg[1]).min(bg[2]);
            let mix = ((chroma - 0.06) / 0.14).clamp(0.0, 1.0);
            let contrast = (fg_luma - bg_luma).abs();
            let factor = 1.0 - ((contrast - 0.30) / 0.30).clamp(0.0, 1.0);
            // Bright backgrounds need some suppression even at high contrast.
            let bright = ((bg_luma - 0.70) / 0.20).clamp(0.0, 1.0);
            (mix * factor).max(bright * 0.75).clamp(0.0, 0.85)
        };
        let plain_bg = [default_bg[0], default_bg[1], default_bg[2]];
        let plain_mix = lcd_mix_for(luma(0, &default_fg), luma(1, &plain_bg), plain_bg);

        // === Pass 1: Background color (run-length encoded) ===
        // Selection is blended into background here (not in separate pass)
        // This ensures LCD compositing uses exact same color as rendered background
        let (selection_color, selection_alpha) = grid.colors.selection_bg.map_or(
            (rgb_f32(grid.default_colors.selection_bg), 0.35_f32),
            |(r, g, b)| ([r, g, b].map(|c| c as f32 / 255.0), 1.0),
        );

        // Pre-compute z<0 image coverage for background skip
        // Background rects are not drawn over z<0 images (they'd cover them)
        let has_z_neg_images = grid.image_placements.iter().any(|p| p.z < 0 && !p.is_virtual);
        // Kitty spec: images with z < INT32_MIN/2 go under cells with a
        // non-default background; other negative z-index images go above
        // all backgrounds (but below text). The flag marks the former.
        let z_neg_placements: Vec<(usize, usize, usize, usize, bool)> = if has_z_neg_images {
            let scrollback_total = grid.scrollback_total();
            let scroll_offset = term.scroll_offset as u64;
            grid.image_placements.iter().filter(|p| p.z < 0 && !p.is_virtual).filter_map(|p| {
                let display_row = if p.screen_fixed {
                    p.row as isize
                } else {
                    (p.row as i64 - scrollback_total as i64 + scroll_offset as i64) as isize
                };
                let end = display_row + p.covered_rows() as isize;
                if end <= 0 || display_row >= view_rows as isize {
                    return None;
                }
                Some((
                    display_row.max(0) as usize,
                    p.col,
                    end as usize,
                    p.col + p.width_cells,
                    p.z < i32::MIN / 2,
                ))
            }).collect()
        } else {
            Vec::new()
        };

        // Reuse the background pass to gate glyph splitting on rows with
        // actual color changes, including ANSI colors and inverse video.
        // The wave pass normally precedes the background batch. Preserve
        // that order when any cell uses a curly underline.
        let mut has_curly = false;
        row_paint.clear();
        row_paint.resize(view_rows, RowPaint { mixed_bg: false, first_underline: grid.cols() });
        // Combine consecutive cells with same background into single rectangles
        for row in 0..view_rows {
            // Skip non-dirty rows when partial rendering is enabled
            if !repaint_row(row) {
                continue;
            }
            let y = margin_y + row as f32 * cell_h;
            let mut run_start: Option<(usize, [f32; 4])> = None;

            // Get selection range for this row
            let row_selection = term.selection_cols(row);

            if row_selection.is_none() && grid.display_row(row, term.scroll_offset)
                .is_some_and(|line| line.foreground_only())
            {
                continue;
            }
            let cells = grid.display_row(row, term.scroll_offset).map_or(&[][..], |line| line.cells());
            // The last cell that joined the current run. Selections and
            // images can change the color between cells of the same style.
            let mut previous: Option<&terminal::grid::Cell> = None;
            let uniform = row_selection.is_none() && !has_z_neg_images;
            for col in 0..grid.cols() {
                let cell = cells.get(col).unwrap_or_else(|| terminal::grid::Cell::empty_ref());

                // Skip continuation cells (width==0)
                if cell.width == 0 {
                    continue;
                }

                if previous.is_some_and(|p| cell.grapheme.len() == 1 && cell.bg == p.bg && cell.fg == p.fg
                    && cell.attrs == p.attrs && cell.hyperlink.is_none()
                    && cell.underline_style == terminal::grid::UnderlineStyle::None)
                {
                    continue;
                }
                previous = uniform.then_some(cell);

                if cell.underline_style != terminal::grid::UnderlineStyle::None || cell.hyperlink.is_some() {
                    row_paint[row].first_underline = row_paint[row].first_underline.min(col);
                    has_curly |= cell.underline_style == terminal::grid::UnderlineStyle::Curly;
                }

                // Check if this cell contains a transition character (Powerline, rounded corners, etc.)
                // These characters have transparent/curved regions where rectangular backgrounds
                // would show through, causing visual artifacts (vertical lines)
                let first_ch = cell.grapheme.chars().next().unwrap_or(' ');
                let is_transition = is_transition_char(first_ch)
                    && ink_visible(cell.attrs, text_blink_visible);

                // For transition characters: flush current run and skip this cell
                // The background will be handled specially in Pass 2
                // Use floor() for x2 to avoid overlap with transition cell
                if is_transition {
                    previous = None;
                    if let Some((start, run_color)) = run_start.take() {
                        if run_color[3] > 0.0 {
                            let x1 = (margin_x + start as f32 * cell_w).floor();
                            let x2 = (margin_x + col as f32 * cell_w).floor();
                            if x2 > x1 {
                                text_renderer.push_rect(
                                    x1,
                                    y,
                                    x2 - x1,
                                    cell_h,
                                    run_color,
                                    &glyph_atlas,
                                );
                            }
                        }
                    }
                    continue;
                }

                // Handle INVERSE attribute (SGR 7): swap fg and bg
                let mut bg = if cell.attrs.contains(terminal::grid::CellAttrs::INVERSE) {
                    effective_fg(&cell.fg)
                } else {
                    effective_bg(&cell.bg)
                };

                // Blend selection color into background if cell is selected
                if let Some((sel_start, sel_end)) = row_selection {
                    if col >= sel_start && col < sel_end {
                        let a = selection_alpha;
                        bg[0] = selection_color[0] * a + bg[0] * (1.0 - a);
                        bg[1] = selection_color[1] * a + bg[1] * (1.0 - a);
                        bg[2] = selection_color[2] * a + bg[2] * (1.0 - a);
                        bg[3] = 1.0; // Ensure opaque after blending
                    }
                }

                // Cells covered by z<0 images: the default background never
                // hides the image. A non-default background hides images
                // below INT32_MIN/2 and is covered by the others; a selection
                // stays visible as a translucent tint over them.
                if has_z_neg_images {
                    let covering = z_neg_placements.iter().filter(|&&(r0, c0, r1, c1, _)| {
                        row >= r0 && row < r1 && col >= c0 && col < c1
                    });
                    let mut covered = false;
                    let mut above_bg = false;
                    for &(.., below_bg) in covering {
                        covered = true;
                        above_bg |= !below_bg;
                    }
                    if covered {
                        let default_bg = matches!(cell.bg, terminal::grid::Color::Default)
                            && !cell.attrs.contains(terminal::grid::CellAttrs::INVERSE);
                        let selected = row_selection.is_some_and(|(s, e)| col >= s && col < e);
                        if selected {
                            bg[3] = 0.5;
                        } else if default_bg || above_bg {
                            bg[3] = 0.0;
                        }
                    }
                }

                if let Some((start, run_color)) = run_start {
                    if bg == run_color {
                        // Continue the run
                        continue;
                    } else {
                        row_paint[row].mixed_bg = true;
                        // Flush previous run
                        if run_color[3] > 0.0 {
                            // Use floor/ceil to ensure pixel-aligned rectangles without gaps
                            let x1 = (margin_x + start as f32 * cell_w).floor();
                            let x2 = (margin_x + col as f32 * cell_w).ceil();
                            text_renderer.push_rect(
                                x1,
                                y,
                                x2 - x1,
                                cell_h,
                                run_color,
                                &glyph_atlas,
                            );
                        }
                        // Start new run
                        run_start = Some((col, bg));
                    }
                } else {
                    // Start first run
                    run_start = Some((col, bg));
                }
            }

            // Flush final run
            if let Some((start, run_color)) = run_start {
                if run_color[3] > 0.0 {
                    let x1 = (margin_x + start as f32 * cell_w).floor();
                    let x2 = (margin_x + grid.cols() as f32 * cell_w).ceil();
                    text_renderer.push_rect(x1, y, x2 - x1, cell_h, run_color, &glyph_atlas);
                }
            }
        }

        if !partial_render && !multi_pane && shift == 0. && !images_in_view && !has_curly
            && promoted.is_none() && term.selection.is_none()
        {
            text_renderer.draw_dense_background(gl, retained.as_deref(), screen_h,
                (grid.cols(), view_rows), [margin_x, margin_y, cell_w, cell_h]);
        }

        // === Pass 1.6: Search match highlight (one rect per match) ===
        // Only show search highlights on the active pane
        if is_active && term.search.is_some() {
            let current_match = term.current_search_match();
            for row in 0..view_rows {
                if !repaint_row(row) { continue; }
                let matches = term.get_search_matches_for_display_row(row);
                for (start_col, end_col, match_idx) in matches {
                    let clamped_end = end_col.min(grid.cols());
                    if start_col >= clamped_end {
                        continue;
                    }
                    let y = margin_y + row as f32 * cell_h;
                    let hl = if current_match == Some(match_idx) {
                        [1.0, 0.6, 0.0, 0.5] // Current match: orange
                    } else {
                        [1.0, 1.0, 0.0, 0.3] // Others: yellow
                    };
                    let row_selection = term.selection_cols(row);
                    // Text quads are drawn opaque over their own background,
                    // so paint each cell with the same blend Pass 2 uses.
                    for col in start_col..clamped_end {
                        let cell = if term.scroll_offset > 0 { term.display_cell(row, col) } else { grid.cell(row, col) };
                        if cell.width == 0 { continue; }
                        let x = margin_x + col as f32 * cell_w;
                        let w = cell.width.max(1) as f32 * cell_w;
                        // Over an image below the text keep a translucent
                        // tint, as Pass 1 keeps those cells see-through.
                        if has_z_neg_images && z_neg_placements.iter()
                            .any(|&(r0, c0, r1, c1, _)| row >= r0 && row < r1 && col >= c0 && col < c1)
                        {
                            text_renderer.push_rect(x, y, w, cell_h, hl, &glyph_atlas);
                            continue;
                        }
                        let mut bg = if cell.attrs.contains(terminal::grid::CellAttrs::INVERSE) {
                            effective_fg(&cell.fg)
                        } else {
                            effective_bg(&cell.bg)
                        };
                        if row_selection.is_some_and(|(s, e)| col >= s && col < e) {
                            for i in 0..3 {
                                bg[i] = selection_color[i] * selection_alpha + bg[i] * (1.0 - selection_alpha);
                            }
                        }
                        for i in 0..3 {
                            bg[i] = hl[i] * hl[3] + bg[i] * (1.0 - hl[3]);
                        }
                        bg[3] = 1.0;
                        text_renderer.push_rect(x, y, w, cell_h, bg, &glyph_atlas);
                    }
                }
            }
        }

        // === Pass 2: Text rendering (FreeType LCD mode) ===
        let max_cols = grid.cols();
        let (mut emoji_prepared, mut glyphs_prepared) = (false, false);

        for row in 0..view_rows {
            // Skip non-dirty rows when partial rendering is enabled
            if !repaint_row(row) {
                continue;
            }
            grid.note_overhang(row, false);
            let row_start = text_renderer.instance_count();

            // A plain row has no decorations or image placeholders. Background,
            // selection and search highlights were drawn in earlier passes.
            // Keep shaping the complete line for ligatures, but skip trailing
            // spaces in the glyph loop and skip blank lines entirely.
            let Some(source) = grid.display_row(row, term.scroll_offset) else { continue };
            let source = source.clipped(max_cols).without_trailing_blanks();
            let plain = source.ascii();
            let glyph_cols = source.len();
            // Other blank rows may still have underlines.
            if glyph_cols == 0 && plain.is_some() { continue; }

            // Pre-compute selection range for this row (avoids per-cell normalized() call)
            let row_selection = term.selection_cols(row);

            // Pre-compute search matches for this row (active pane only)
            let row_search_matches = if is_active && term.search.is_some() {
                term.get_search_matches_for_display_row(row)
            } else {
                Vec::new()
            };
            let current_match_idx = if is_active { term.current_search_match() } else { None };

            let split_backgrounds = row_paint[row].mixed_bg || !row_search_matches.is_empty();

            let cursor_col = (is_active && term.scroll_offset == 0 && grid.cursor_visible()
                && term.copy_mode.is_none() && grid.cursor_row == row)
                .then_some(grid.cursor_col);
            let shaped_map = text_shaper.as_mut().map(|shaper| {
                shaper.shape_render_row(source, cursor_col, row_selection, &row_search_matches, Some(&mut glyph_atlas))
            });
            // Compact ASCII has uniform colors and no decorations. Submit
            // shaped glyphs directly until a font fallback is required.
            let mut first_col = 0;
            if row_selection.is_none() && row_search_matches.is_empty() {
                if let (Some(bytes), Some(glyphs)) = (plain, shaped_map) {
                    let baseline = (margin_y + row as f32 * cell_h + ascent).round();
                    while first_col < glyph_cols {
                        if bytes[first_col] == b' ' {
                            first_col += 1;
                            continue;
                        }
                        let Some(sg) = glyphs[first_col].filter(|sg| sg.glyph_id != 0) else { break };
                        let key = sg.key(font::lcd_atlas::FontStyle::Regular);
                        let Some(info) = glyph_atlas.resolve_glyph_id(key).map(|info| sg.placed(info)) else { break };
                        let x = margin_x + first_col as f32 * cell_w;
                        text_renderer.push_glyph_with_info(&info, x, baseline, default_fg, plain_bg, plain_mix);
                        first_col += sg.cell_span as usize;
                    }
                    // A fully shaped ASCII row skips both loops below but
                    // still needs overhang tracking (e.g. the Consolas pipe).
                }
            }

            // An underline without its own color takes the drawn text color,
            // as overline and strikethrough do. Hidden text hides it too.
            let foreground_at = |cell: &terminal::grid::Cell, col: usize| {
                if let Some((r, g, b)) = grid.colors.selection_fg
                    .filter(|_| row_selection.is_some_and(|(s, e)| (s..e).contains(&col)))
                {
                    effective_fg(&terminal::grid::Color::Rgb(r, g, b))
                } else if cell.attrs.contains(terminal::grid::CellAttrs::INVERSE) {
                    effective_bg(&cell.bg)
                } else {
                    effective_fg(&cell.fg)
                }
            };
            // Match the selection and search colors already painted behind the text.
            let highlighted_bg = |col: usize, mut bg_rgba: [f32; 4]| {
                // Selection highlight - LCD compositing uses same blend as Pass 1
                if let Some((sel_start, sel_end)) = row_selection {
                    if col >= sel_start && col < sel_end {
                        let a = selection_alpha;
                        bg_rgba[0] = selection_color[0] * a + bg_rgba[0] * (1.0 - a);
                        bg_rgba[1] = selection_color[1] * a + bg_rgba[1] * (1.0 - a);
                        bg_rgba[2] = selection_color[2] * a + bg_rgba[2] * (1.0 - a);
                    }
                }
                // Search highlight - blend in sRGB space to match GPU blending
                if !row_search_matches.is_empty() {
                    for &(start_col, end_col, match_idx) in &row_search_matches {
                        if col >= start_col && col < end_col.min(grid.cols()) {
                            let is_current = current_match_idx == Some(match_idx);
                            let hl_color = if is_current {
                                [1.0, 0.6, 0.0, 0.5] // Orange
                            } else {
                                [1.0, 1.0, 0.0, 0.3] // Yellow
                            };
                            let a = hl_color[3];
                            // Blend in sRGB space (matches GPU's default blend mode)
                            bg_rgba[0] = hl_color[0] * a + bg_rgba[0] * (1.0 - a);
                            bg_rgba[1] = hl_color[1] * a + bg_rgba[1] * (1.0 - a);
                            bg_rgba[2] = hl_color[2] * a + bg_rgba[2] * (1.0 - a);
                            break;
                        }
                    }
                }
                [bg_rgba[0], bg_rgba[1], bg_rgba[2]]
            };
            let dim = |cell: &terminal::grid::Cell, col: usize, fg: [f32; 4]| {
                if !cell.attrs.contains(terminal::grid::CellAttrs::DIM) { return fg; }
                let bg = if cell.attrs.contains(terminal::grid::CellAttrs::INVERSE) {
                    effective_fg(&cell.fg)
                } else {
                    effective_bg(&cell.bg)
                };
                let [r, g, b] = highlighted_bg(col, bg);
                faint(fg, [r, g, b, 1.0])
            };
            let underline_rgba = |cell: &terminal::grid::Cell, col: usize| -> Option<[f32; 4]> {
                use terminal::grid::CellAttrs;
                if cell.attrs.contains(CellAttrs::HIDDEN) {
                    return None;
                }
                let color = cell.underline_color.map(|c| grid.color_to_rgba(&c, true)).unwrap_or_else(|| {
                    foreground_at(cell, col)
                });
                Some(dim(cell, col, color))
            };

            // Combined into single loop to reduce grid traversals
            // Track ligature continuation columns to skip glyph drawing
            let mut ligature_skip_until: usize = 0;
            // The placeholder cell directly to the left, for inheritance
            let mut left_placeholder: Option<(usize, terminal::grid::PlaceholderCell)> = None;
            // Neighboring cells usually share a style. Reuse its colors
            // unless a highlight makes them depend on the column.
            let uniform = row_selection.is_none() && row_search_matches.is_empty();
            let mut last_colors: Option<(&terminal::grid::Cell, [f32; 4], [f32; 3], f32)> = None;
            let cells = if first_col < glyph_cols { source.cells() } else { &[] };
            for col in first_col..glyph_cols {
                let cell = &cells[col];
                if cell.width == 0 {
                    continue;
                }
                if cell.is_space() && !cell.attrs.intersects(
                    terminal::grid::CellAttrs::OVERLINE | terminal::grid::CellAttrs::STRIKE)
                {
                    continue;
                }

                // SGR 8 leaves only the background, including under a
                // selection or search tint. Do not paint a glyph mask.
                if !ink_visible(cell.attrs, text_blink_visible) {
                    continue;
                }

                // Skip glyph drawing for ligature continuation cells
                // (decorations like overline/strikethrough are still drawn below)
                let in_ligature_continuation = col < ligature_skip_until;

                let x = margin_x + col as f32 * cell_w;
                let y = margin_y + row as f32 * cell_h;

                // Width of cell in pixels (wide chars occupy 2 cells)
                let cell_pixel_w = cell.width as f32 * cell_w;

                // Check INVERSE for decorations
                let is_inverse = cell.attrs.contains(terminal::grid::CellAttrs::INVERSE);

                // Transition cells paint a background in the glyph pass.
                // Defer their overlines until after that background.
                let overline = cell.attrs.contains(terminal::grid::CellAttrs::OVERLINE);
                if overline && !is_transition_char(cell.ch()) {
                    let fg = dim(cell, col, foreground_at(cell, col));
                    text_renderer.push_rect(x, y, cell_pixel_w, line_h, fg, &glyph_atlas);
                }

                // Strikethrough: deferred to after glyph rendering (drawn on top of text)

                let grapheme = &cell.grapheme;
                let first_ch = cell.ch();
                // One byte is always a letter from a text font. Skip the
                // checks for drawn symbols, icons and emoji.
                let ascii = grapheme.len() == 1;

                // Unicode placeholder (U+10EEEE) — render image tile instead of glyph
                if first_ch == terminal::grid::IMAGE_PLACEHOLDER_CHAR {
                    let left = left_placeholder.filter(|&(c, _)| c + 1 == col).map(|(_, p)| p);
                    let placeholder = terminal::grid::PlaceholderCell::decode(cell, left);
                    left_placeholder = Some((col, placeholder));
                    let image_id = placeholder.image_id();
                    let placement_id = placeholder.placement_id();

                    // Find the image and draw the appropriate tile
                    if let Some(image) = term.images.get(image_id).filter(|_| image_id > 0) {
                        let key = gpu::image_key(render_pane_id.0, image_id);
                        let virtual_placement = grid.image_placements.iter().find(|p| {
                            p.id == image_id && p.is_virtual && (placement_id == 0 || p.placement_id == placement_id)
                        });
                        if let Some(p) = virtual_placement {
                            if let Some(([dx, dy, w, h], [u0, v0, u1, v1])) = terminal::grid::placeholder_tile(
                                (image.width, image.height),
                                (p.width_cells as u32, p.height_cells as u32),
                                (placeholder.row, placeholder.col),
                                (cell_w, cell_h),
                            ) {
                                image.placeholder_visible.set(true);
                                PlaceholderTile {
                                    key, placement: p.placement_id,
                                    rect: [x + dx, y + dy, w, h],
                                    uv: (u0, v0, u1, v1),
                                }.append_to(&mut placeholder_tiles);
                            }
                        }
                    }
                    continue;
                }

                'cell_ink: {
                    if grapheme.is_empty() || grapheme == " " || in_ligature_continuation {
                        break 'cell_ink;
                    }
                    // Handle INVERSE attribute (SGR 7): swap fg and bg (is_inverse defined above)
                    let (fg, bg, lcd_mix) = match last_colors {
                        Some((last, fg, bg, mix)) if last.fg == cell.fg && last.bg == cell.bg
                            && last.attrs == cell.attrs => (fg, bg, mix),
                        _ => {
                            let fg = dim(cell, col, foreground_at(cell, col));
                            let bg_rgba = if is_inverse {
                                effective_fg(&cell.fg)
                            } else {
                                effective_bg(&cell.bg)
                            };
                            let bg = highlighted_bg(col, bg_rgba);
                            let mix = lcd_mix_for(luma(0, &fg), luma(1, &bg), bg);
                            if uniform { last_colors = Some((cell, fg, bg, mix)); }
                            (fg, bg, mix)
                        }
                    };
                    let first_char = first_ch;

                    // Use the final cell background for antialiased corners.
                    if !ascii && ('─'..='╿').contains(&first_char)
                        && draw_box_drawing(
                            first_char, x, y, cell_pixel_w, cell_h, fg, bg,
                            &glyph_atlas, &mut text_renderer,
                        )
                    {
                        break 'cell_ink;
                    }

                    // Half-block and Powerline characters: draw as pixel-perfect rectangles
                    // This prevents visible lines caused by font glyph antialiasing
                    let cp = first_char as u32;
                    if !ascii && is_transition_char(first_char) {
                        let cell_pixel_w = cell.width as f32 * cell_w;
                        let is_powerline = constants::is_powerline(cp);
                        let is_block_element = constants::is_block_element(cp);

                        // Draw per-cell background for block elements (Pass1 skipped)
                        // Block elements need explicit background to fill the "empty" portion
                        if is_powerline || is_block_element {
                            text_renderer.push_rect(
                                x,
                                y,
                                cell_pixel_w,
                                cell_h,
                                [bg[0], bg[1], bg[2], 1.0],
                                &glyph_atlas,
                            );
                        }

                        // For transition characters: use programmatic draw or glyph fallback
                        match cp {
                            _ if drawing::blocks::is_rects(cp) => {
                                draw_block_element(cp, [x, y, cell_pixel_w, cell_h], fg, bg, &glyph_atlas, &mut text_renderer);
                            }
                            _ => if let Some(shape) = drawing::cell_mask::Shape::for_char(first_char) {
                                text_renderer.push_cell_mask(
                                    shape, [x, y, cell_pixel_w, cell_h], fg, bg, &mut glyph_atlas,
                                );
                            } else {
                                // Fallback for unhandled transition chars (powerline variants, etc.)
                                // Apply LCD compositing with actual cell background
                                glyph_atlas.ensure_glyph(first_char);
                                let baseline_y = (y + ascent).round();

                                text_renderer.push_text_with_bg_lcd(
                                    grapheme,
                                    x,
                                    baseline_y,
                                    fg,
                                    bg,
                                    lcd_mix,
                                    &glyph_atlas,
                                );
                            }
                        }
                        if overline {
                            text_renderer.push_rect(x, y, cell_pixel_w, line_h, fg, &glyph_atlas);
                        }
                        break 'cell_ink;
                    }

                    // Emoji check (use cached IS_EMOJI flag from Cell)
                    // Text-default pictographs outside the BMP (U+1F5A5, ...)
                    // are one cell wide and rarely in text fonts, so they
                    // also try the emoji font, fitted into their cell.
                    let is_emoji_grapheme = uses_emoji_font(cell);
                    let mut emoji_drawn = false;
                    if is_emoji_grapheme && emoji_atlas.is_available() {
                        // Search by entire grapheme (supports flags and ZWJ sequences)
                        // Fit the square bitmap into the cells the emoji
                        // occupies (one when it could not be widened).
                        let cell_span_w = cell_w * f32::from(cell.width.max(1));
                        let emoji_size = cell_h.min(cell_span_w);
                        let emoji_x = x + (cell_span_w - emoji_size) / 2.0;
                        let emoji_y = y + (cell_h - emoji_size) / 2.0;
                        if let Some(info) = emoji_atlas.ensure_grapheme(grapheme, cell_h as u32)
                        {
                            emoji_renderer.push_emoji(
                                emoji_x, emoji_y, emoji_size, emoji_size, info.uv_x, info.uv_y,
                                info.uv_w, info.uv_h,
                            );
                            emoji_drawn = true;
                        }
                        if emoji_atlas.take_missed() && !std::mem::replace(&mut emoji_prepared, true) {
                            let rows = (row..view_rows).filter(|&row| repaint_row(row))
                                .filter_map(|row| grid.display_row(row, term.scroll_offset));
                            emoji_atlas.prepare(rows.flat_map(|line| line.cells()).filter(|cell| uses_emoji_font(cell))
                                .map(|cell| &cell.grapheme[..]), cell_h as u32);
                        }
                    }
                    if !emoji_drawn { 'glyph: {
                        let baseline_y = (y + ascent).round();

                        if let Some(bar) = (!ascii).then(|| progress_bar(cell, &mut glyph_atlas)).flatten() {
                            text_renderer.push_glyph_with_info(&bar, x, baseline_y, fg, bg, lcd_mix);
                            break 'glyph;
                        }
                        let font_style = if ascii { cell_font_style(cell.attrs) }
                            else { rendered_style(cell, &mut glyph_atlas) };
                        if !ascii && is_narrow_icon(cell, font_style) {
                            let boundary = |start: usize, end: usize| {
                                start == col + 1 || end == col + 1
                            };
                            // Keep a run of symbols such as ①②③ at one size.
                            let spare = col + 1 < max_cols
                                && !(col > 0 && is_narrow_icon(term.display_cell(row, col - 1), font_style))
                                && icon_has_space(cell, term.display_cell(row, col + 1))
                                && !row_selection.is_some_and(|(s, e)| boundary(s, e))
                                && !row_search_matches.iter().any(|&(s, e, _)| boundary(s, e));
                            let icon = if spare { glyph_atlas.wide_icon(first_char) }
                                else { glyph_atlas.fitted_icon(first_char) };
                            if let Some(icon) = icon {
                                text_renderer.push_glyph_with_info(
                                    &icon, x, baseline_y, fg, bg, lcd_mix,
                                );
                                break 'glyph;
                            }
                        }

                        let glyph_start = text_renderer.instance_count();
                        // Try ligature rendering via shaped glyph map
                        let mut shaped_drawn = false;
                        if !ascii && grapheme.len() > first_char.len_utf8() {
                            if let Some(glyphs) = glyph_atlas.resolve_cluster(grapheme, font_style, &font_data) {
                                for glyph in glyphs {
                                    text_renderer.push_glyph_with_info(glyph, x, baseline_y, fg, bg, lcd_mix);
                                }
                                shaped_drawn = true;
                            }
                        } else if let Some(sg) = shaped_map
                            .and_then(|map| map[col])
                            .filter(|sg| sg.glyph_id != 0)
                        {
                            let key = sg.key(font_style);
                            if let Some(info) = glyph_atlas.resolve_glyph_id(key) {
                                let info = sg.placed(info);
                                text_renderer.push_glyph_with_info(&info, x, baseline_y, fg, bg, lcd_mix);
                                ligature_skip_until = col + sg.cell_span as usize;
                                shaped_drawn = true;
                            }
                        }

                        // Fallback: character-based rendering
                        if !shaped_drawn {
                            // Ensure all glyphs in grapheme are in atlas
                            for ch in grapheme.chars() {
                                if font::lcd_atlas::is_selector(ch) { continue; }
                                glyph_atlas.ensure_glyph_styled(ch, font_style, x.fract());
                            }

                            // Render full grapheme with style (bold/italic/regular)
                            if matches!(font_style, font::lcd_atlas::FontStyle::Regular) {
                                text_renderer.push_text_with_bg_lcd(
                                    grapheme,
                                    x,
                                    baseline_y,
                                    fg,
                                    bg,
                                    lcd_mix,
                                    &glyph_atlas,
                                );
                            } else {
                                text_renderer.push_text_with_bg_lcd_styled(
                                    grapheme,
                                    x,
                                    baseline_y,
                                    fg,
                                    bg,
                                    lcd_mix,
                                    font_style,
                                    &glyph_atlas,
                                );
                            }
                        }

                        if glyph_atlas.take_missed() && !std::mem::replace(&mut glyphs_prepared, true) {
                            let rows = (row..view_rows).filter(|&row| repaint_row(row))
                                .filter_map(|row| grid.display_row(row, term.scroll_offset));
                            glyph_atlas.prepare(rows.flat_map(|line| line.cells())
                                .filter(|cell| cell_font_style(cell.attrs) == font::lcd_atlas::FontStyle::Regular)
                                .map(|cell| cell.ch()));
                        }

                        // LCD quads include their own background. Follow the
                        // destination cell for ink crossing a highlight edge.
                        if cell.attrs.contains(terminal::grid::CellAttrs::SIZED_TEXT) {
                            text_renderer.fit_text_width(glyph_start, x, cell_pixel_w);
                        } else if split_backgrounds && cell.width == 1 {
                            text_renderer.split_cell_glyph(
                                glyph_start, margin_x, cell_w, max_cols, |dst| {
                                    if dst == col {
                                        return (bg, lcd_mix);
                                    }
                                    let other = term.display_cell(row, dst);
                                    let base = if other.attrs.contains(terminal::grid::CellAttrs::INVERSE) {
                                        effective_fg(&other.fg)
                                    } else {
                                        effective_bg(&other.bg)
                                    };
                                    let color = highlighted_bg(dst, base);
                                    let mix = lcd_mix_for(luma(0, &fg), luma(1, &color), color);
                                    (color, mix)
                                },
                            );
                        }
                    } }
                }

                // Strikethrough rendering (CSI 9 m) — drawn after glyphs so line is visible on top
                if cell.attrs.contains(terminal::grid::CellAttrs::STRIKE) {
                    let strike_fg = dim(cell, col, foreground_at(cell, col));
                    let strike_y = y + ((cell_h - line_h) / 2.0).ceil();
                    text_renderer.push_rect(
                        x,
                        strike_y,
                        cell_pixel_w,
                        line_h,
                        strike_fg,
                        &glyph_atlas,
                    );
                }
            }

            let row_glyphs = row_start..text_renderer.instance_count();
            // Glyph quads are opaque. Lines drawn first lost the pixels where
            // descenders and kanji touch them. The background pass already
            // located the first decorated cell.
            let mut col = row_paint[row].first_underline;
            while col < grid.cols() {
                let cell = if term.scroll_offset > 0 {
                    term.display_cell(row, col)
                } else {
                    grid.cell(row, col)
                };

                // Skip width=0 (continuation cells)
                if cell.width == 0 {
                    col += 1;
                    continue;
                }

                // Skip if no underline
                let has_underline = cell.underline_style != terminal::grid::UnderlineStyle::None
                    || cell.hyperlink.is_some();
                if !has_underline {
                    col += 1;
                    continue;
                }
                let Some(run_color) = underline_rgba(cell, col) else {
                    col += 1;
                    continue;
                };

                // Run start: group consecutive cells with same style and color
                let run_start = col;
                let run_style = cell.underline_style;
                let run_has_hyperlink = cell.hyperlink.is_some();

                // Find run end
                col += 1;
                while col < grid.cols() {
                    let next_cell = if term.scroll_offset > 0 {
                        term.display_cell(row, col)
                    } else {
                        grid.cell(row, col)
                    };
                    if next_cell.width == 0 {
                        col += 1;
                        continue;
                    }
                    let next_style = next_cell.underline_style;
                    let next_color = underline_rgba(next_cell, col);
                    let next_has_hyperlink = next_cell.hyperlink.is_some();

                    // Continue run while style, color, and hyperlink match
                    if next_style == run_style
                        && next_color == Some(run_color)
                        && next_has_hyperlink == run_has_hyperlink
                    {
                        col += 1;
                    } else {
                        break;
                    }
                }
                let run_end = col;
                let run_len = run_end - run_start;

                // Run coordinates (including margins)
                let run_x = margin_x + run_start as f32 * cell_w;
                let run_w = run_len as f32 * cell_w;
                let run_y = margin_y + row as f32 * cell_h;
                let underline_y = run_y + cell_h - 1.0 - line_h;

                // Leave gaps around descenders. Ideographs and drawn symbols
                // reach the line all the time, so it stays whole below them.
                let margin = line_h as usize;
                let mut mark = |renderer: &gpu::LcdTextRendererInstanced, top: f32, height: f32, sliver: usize| {
                    ink.clear();
                    ink.resize(run_w.round() as usize, false);
                    renderer.mark_ink(row_glyphs.clone(), [top, top + height], run_x, &mut ink, &glyph_atlas);
                    for col in run_start..run_end {
                        let cell = term.display_cell(row, col);
                        if cell.width != 1 || cell.ch() >= '\u{2500}' {
                            let x = |col: usize| ((col - run_start) as f32 * cell_w).round() as usize;
                            ink[x(col)..x(col + 1)].fill(false);
                        }
                    }
                    keep_line(&mut ink, margin, sliver);
                };

                // Draw according to underline style
                use terminal::grid::UnderlineStyle;
                match run_style {
                    // Single line for hyperlinks
                    UnderlineStyle::None | UnderlineStyle::Single => {
                        mark(&text_renderer, underline_y, line_h, 2 * margin);
                        for (start, end) in clear_spans(&ink, margin, 2 * margin) {
                            text_renderer.push_rect(run_x + start, underline_y, end - start, line_h, run_color, &glyph_atlas);
                        }
                    }
                    UnderlineStyle::Double => {
                        mark(&text_renderer, underline_y - 2.0 * line_h, 3.0 * line_h, 2 * margin);
                        for (start, end) in clear_spans(&ink, margin, 2 * margin) {
                            for y in [underline_y - 2.0 * line_h, underline_y] {
                                text_renderer.push_rect(run_x + start, y, end - start, line_h, run_color, &glyph_atlas);
                            }
                        }
                    }
                    UnderlineStyle::Curly => {
                        let wave = CurlyWave::new(cell_w, cell_h, ascent);
                        // Less than half a wave looks like a stray speck.
                        let sliver = (wave.wavelength / 2.) as usize - 1;
                        mark(&text_renderer, run_y + wave.top, cell_h - wave.top, sliver);
                        for span in clear_spans(&ink, margin, sliver) {
                            curly_renderer.push_curly(
                                run_x, run_y + wave.top, run_w, cell_h - wave.top, run_color,
                                wave.amplitude, wave.wavelength, wave.thickness, run_y + wave.center, span,
                            );
                        }
                    }
                    UnderlineStyle::Dotted | UnderlineStyle::Dashed => {
                        mark(&text_renderer, underline_y, line_h, 2 * margin);
                        let on = if run_style == UnderlineStyle::Dotted { 1 } else { 4 } * line_h as usize;
                        let blocked = |x: usize| ink[x.saturating_sub(margin)..(x + margin + 1).min(ink.len())].contains(&true);
                        for start in (0..ink.len()).step_by(on + 2 * line_h as usize) {
                            // Shorten dashes next to a glyph.
                            let Some(first) = (start..(start + on).min(ink.len())).find(|&x| !blocked(x)) else { continue };
                            let end = (first..(start + on).min(ink.len())).find(|&x| blocked(x)).unwrap_or((start + on).min(ink.len()));
                            text_renderer.push_rect(run_x + first as f32, underline_y, (end - first) as f32, line_h, run_color, &glyph_atlas);
                        }
                    }
                }
            }
            let row_y = (margin_y + row as f32 * cell_h).floor();
            grid.note_overhang(row, text_renderer.leaves_row(row_start, row_y, row_y + cell_h.ceil()));
        }

        startup.mark("grid_built");
        // Include both partially visible rows but keep their ink inside
        // the terminal grid, even for a rotated or split display.
        let r = pane.rect;
        let h = if shift > 0.0 { r.height.min(grid.rows() as f32 * cell_h) } else { r.height };
        let clip = exposed.map_or((r.x, r.y, r.width, h), |(top, height)| (r.x, top, r.width, height));
        // The narrowest grid can be wider than its pane.
        let clipped = shift > 0.0 || r.width < terminal::grid::MIN_COLUMNS as f32 * cell_w;
        let clip_view = || {
            gpu::fbo::scissor_logical(gl, clip, display_config.rotation,
                display_config.width, display_config.height);
        };
        if clipped { clip_view(); }

        // Text cursor and mouse cursor are drawn after FBO blit (outside FBO cache)
        // to avoid cursor trails in cached content

        let pane_num = render_pane_id.0;
        // === Z-order pass 1: Images with z < 0 (below text) ===
        // Kitty stacks placements by z; lower image IDs come first at equal z.
        let by_z = term.placements_by_z();
        let queue_placement = |image_renderer: &mut gpu::ImageRenderer, placement: &terminal::grid::ImagePlacement| {
            if reuse_edit || promoted.is_some() || placement.is_virtual { return; }
            if term.images.get(placement.id).is_none() {
                return;
            }
            let display_row = if placement.screen_fixed {
                placement.row as isize
            } else {
                let scrollback_total = grid.scrollback_total();
                let scroll_offset = term.scroll_offset as u64;
                (placement.row as i64 - scrollback_total as i64 + scroll_offset as i64) as isize
            };
            if display_row + (placement.covered_rows() as isize) <= 0 || display_row >= view_rows as isize {
                return;
            }
            let key = gpu::image_key(pane_num, placement.id);
            let x = margin_x + placement.col as f32 * cell_w + placement.offset_x as f32;
            let (offset, draw_w, draw_h, uv) = placement.visible_region(cell_w, cell_h);
            let y = if placement.screen_fixed { view_top } else { margin_y }
                + display_row as f32 * cell_h + offset;
            image_renderer.draw_uv(key, [x, y, draw_w, draw_h], uv, Some(placement.source_rect()));
        };
        // Smooth scrolling and edit reuse already have an active scissor.
        let flush_images = |renderer: &mut gpu::ImageRenderer| {
            if !renderer.retain_visible(clip) { return; }
            let set_clip = !reuse_edit && !clipped;
            if set_clip { clip_view(); }
            renderer.flush(gl, screen_w, screen_h, &term.images);
            if set_clip { unsafe { gl.disable(glow::SCISSOR_TEST); } }
        };
        image_renderer.begin();
        for placement in by_z.clone().filter(|p| p.z < 0) {
            queue_placement(&mut image_renderer, placement);
        }
        flush_images(&mut image_renderer);

        // === Flush text rendering (grid + preedit) ===
        glyph_atlas.upload_if_dirty(gl);
        if let Some(r) = promoted.filter(|r| r.layout == Layout::Below) {
            // Match the GL underlay pass. Clear before the foreground, so
            // text, including overhanging glyphs, survives the cutout.
            drm::video::cutout(gl, r, display_config.height);
            text_renderer.flush_over_video(gl, &glyph_atlas, screen_w, screen_h);
        } else {
            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
        }

        // Text quads carry opaque cell backgrounds, so waves go on top.
        curly_renderer.flush(gl, screen_w, screen_h);

        startup.mark("text_drawn");
        // === Emoji rendering (after text) ===
        emoji_atlas.upload_if_dirty(gl);
        emoji_renderer.flush(gl, &emoji_atlas, screen_w, screen_h);

        // === Z-order pass 2: Images with z >= 0 (above text) ===
        image_renderer.begin();
        for tile in placeholder_tiles {
            image_renderer.draw_uv(tile.key, tile.rect, tile.uv, None);
        }
        for placement in by_z.filter(|p| p.z >= 0) {
            queue_placement(&mut image_renderer, placement);
        }
        flush_images(&mut image_renderer);
        if !reuse_edit && clipped { unsafe { gl.disable(glow::SCISSOR_TEST); } }

        } // end of per-pane rendering loop

        if reuse_edit { unsafe { gl.disable(glow::SCISSOR_TEST); } }

        // Clear dirty flags for all panes after rendering
        {
            let tab = tab_mgr.active_tab_mut();
            for pane in tab.panes.values_mut() {
                if !pane.terminal.is_synchronized_update() {
                    pane.terminal.dirty_image_ids.clear();
                    pane.terminal.clear_dirty();
                } else if !multi_pane || pane.terminal.grid.has_dirty_rows() {
                    // An unrelated UI update (e.g. resize) skipped this pane.
                    pane.terminal.grid.defer_sync_redraw();
                }
            }
        }

        if track_scroll && reuse_scroll {
            tab_mgr.active_terminal_mut().grid.track_scroll();
        }

        if prefetch_scroll { tab_mgr.active_terminal_mut().prefetch_pty(); }

        // Re-bind active terminal for post-rendering overlays (candidate window, copy mode, etc.)
        let term = tab_mgr.active_terminal();
        let grid = &term.grid;
        // Restore active pane margin for overlay positioning
        #[allow(unused_variables)]
        let margin_x = if multi_pane {
            tab_mgr.active_tab().active_pane().rect.x
        } else {
            margin_x
        };
        #[allow(unused_variables)]
        let margin_y = if multi_pane {
            tab_mgr.active_tab().active_pane().rect.y
        } else {
            margin_y
        };

        // Re-define effective color helpers for post-loop overlay rendering
        let (fg_color, bg_color) = grid.display_colors();
        let default_fg = [fg_color.0, fg_color.1, fg_color.2, 1.0];
        let default_bg = [bg_color.0, bg_color.1, bg_color.2, 1.0];
        let effective_fg = |color: &terminal::grid::Color| -> [f32; 4] {
            if matches!(color, terminal::grid::Color::Default) {
                default_fg
            } else {
                grid.color_to_rgba(color, true)
            }
        };
        let effective_bg = |color: &terminal::grid::Color| -> [f32; 4] {
            if matches!(color, terminal::grid::Color::Default) {
                default_bg
            } else {
                grid.color_to_rgba(color, false)
            }
        };
        let (selection_color, selection_alpha) = grid.colors.selection_bg.map_or(
            (rgb_f32(grid.default_colors.selection_bg), 0.35_f32),
            |(r, g, b)| ([r, g, b].map(|c| c as f32 / 255.0), 1.0),
        );

        startup.mark("pane_rendered");
        // === Pane dividers (drawn in FBO, after all pane content) ===
        // Only draw divider lines between panes (not around outer edges)
        if multi_pane && (any_content_dirty || full_clear) {
            text_renderer.begin();
            let divider_color = UI_DIVIDER_COLOR;
            for div in &tab_mgr.active_tab().layout.dividers {
                text_renderer.push_rect(div.x, div.y, div.width, div.height, divider_color, &glyph_atlas);
            }
            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
        }

        if let Some(buffer) = retained {
            buffer.blit_to_screen(gl, display_config.width, display_config.height, blit_rows);
        } else {
            // Image draws can disable blending. Match the state left by the blit
            // for cursors, selections and input method overlays.
            unsafe { gl.enable(glow::BLEND); }
        }
        startup.mark("screen_blit");

        // Drawn over the finished frame, so that neither a focus change nor
        // scrolling has to draw the text of a pane again.
        let veil = 1.0 - cfg.appearance.inactive_pane_opacity;
        if (multi_pane && veil > 0.0) || cfg.appearance.scrollbar {
            text_renderer.begin();
            let tab = tab_mgr.active_tab();
            for (id, pane) in &tab.panes {
                if !multi_pane && *id != current_active_pid { continue; }
                let rect = if multi_pane { pane.rect } else {
                    let height = pane.terminal.grid.rows() as f32 * cell_h;
                    pane::PaneRect::new(0.0, margin_y, screen_w as f32, height)
                };
                if multi_pane && *id != current_active_pid && veil > 0.0 {
                    text_renderer.push_rect(rect.x, rect.y, rect.width, rect.height,
                        [config_bg.0, config_bg.1, config_bg.2, veil], &glyph_atlas);
                }
                if let Some((top, part)) = pane.terminal.scroll_position().filter(|_| cfg.appearance.scrollbar) {
                    let (r, g, b) = pane.terminal.grid.display_colors().0;
                    let width = (cell_w * 0.3).round().max(3.0);
                    let height = (rect.height * part).round().max(cell_h.min(rect.height));
                    // The shortest bar still reaches both ends.
                    let y = rect.y + ((rect.height - height) * top / (1.0 - part)).round();
                    text_renderer.push_rect(rect.x + rect.width - width, y, width, height, [r, g, b, 0.5], &glyph_atlas);
                }
            }
            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
        }

        if let Some(drag) = &pointer.divider {
            let guide = drag.guide();
            text_renderer.begin();
            text_renderer.push_rect(guide.x, guide.y, guide.width, guide.height, UI_TAB_INDICATOR, &glyph_atlas);
            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
        }

        // Inline composition, candidates and tab labels must render the
        // same grapheme, including variation selectors and joiners.
        let push_ui_emoji = |renderer: &mut gpu::EmojiRenderer,
                              atlas: &mut font::emoji::EmojiAtlas,
                              text: &str, x: f32, y: f32, span: f32| {
            let emoji = text.chars().next().is_some_and(|c| {
                font::emoji::is_emoji_presentation(c as u32)
                    || text.contains('\u{fe0f}') || text.contains('\u{20e3}')
            });
            if !emoji || text.contains('\u{fe0e}') || !atlas.is_available() {
                return false;
            }
            let Some(info) = atlas.ensure_grapheme(text, cell_h as u32) else {
                return false;
            };
            let size = cell_h.min(span);
            renderer.push_emoji(
                x + (span - size) / 2.0, y + (cell_h - size) / 2.0,
                size, size, info.uv_x, info.uv_y, info.uv_w, info.uv_h,
            );
            true
        };

        // One line of UI text, laid out by grapheme like the tab labels.
        let push_ui_text = |renderer: &mut gpu::LcdTextRendererInstanced, glyphs: &mut font::LcdGlyphAtlas,
                            emoji: &mut gpu::EmojiRenderer, emoji_atlas: &mut font::emoji::EmojiAtlas,
                            text: &str, mut x: f32, top: f32, fg: [f32; 4], bg: [f32; 3]| {
            use unicode_normalization::UnicodeNormalization;
            use unicode_segmentation::UnicodeSegmentation;
            use unicode_width::UnicodeWidthStr;
            for cluster in text.graphemes(true) {
                let span = cluster.width() as f32 * cell_w;
                if !push_ui_emoji(emoji, emoji_atlas, cluster, x, top, span) {
                    for ch in cluster.nfc().filter(|&ch| !font::lcd_atlas::is_selector(ch)) {
                        glyphs.ensure_glyph(ch);
                        renderer.push_char_with_bg(ch, x, (top + ascent).round(), fg, bg, 0.0, glyphs);
                    }
                }
                x += span;
            }
        };

        // === Search bar (screen bottom) ===
        let mut search_column = None;
        if let Some(ref search) = term.search {
            let bar_h = cell_h + 8.0;
            let bar_y = content_bottom - bar_h;
            let padding = 8.0_f32;

            // Background
            ui_renderer.begin();
            ui_renderer.push_rounded_rect(
                0.0,
                bar_y,
                screen_w as f32,
                bar_h,
                0.0,
                UI_HEADER_BG,
            );
            ui_renderer.flush(gl, screen_w, screen_h);

            // Text
            text_renderer.begin();

            // Background color for LCD compositing (matches ui_renderer bar)
            let search_bar_bg = rgb(UI_HEADER_BG);

            let prompt = if search.naming { "Tab name: " } else { "/" };
            for ch in prompt.chars() {
                glyph_atlas.ensure_glyph(ch);
            }
            text_renderer.push_text_with_bg(
                prompt,
                padding,
                bar_y + 4.0 + ascent,
                [0.6, 0.6, 0.6, 1.0],
                search_bar_bg,
                &glyph_atlas,
            );

            // Fit the tail of a long paste, leaving room for the caret,
            // composition and result count. Never split a grapheme cluster.
            use unicode_segmentation::UnicodeSegmentation;
            use unicode_width::UnicodeWidthStr;
            let prompt_cols = prompt.width();
            let query_x = padding + prompt_cols as f32 * cell_w;
            let cols = ((screen_w as f32 - padding * 2.0) / cell_w) as usize;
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
            let count = (!status.is_empty()).then(|| status.join("  "))
                .filter(|label| label.width() + preedit.text().width() + 3 <= cols);
            let reserved = count.as_ref().map_or(0, |text| text.width() + 1)
                + preedit.text().width();
            let budget = cols.saturating_sub(reserved + prompt_cols + 1);
            let mut query_cols = 0;
            let mut start = search.query.len();
            for (index, cluster) in search.query.grapheme_indices(true).rev() {
                if query_cols + cluster.width() > budget { break; }
                start = index;
                query_cols += cluster.width();
            }
            let query = &search.query[start..];
            emoji_renderer.begin();
            push_ui_text(&mut text_renderer, &mut glyph_atlas, &mut emoji_renderer, &mut emoji_atlas,
                query, query_x, bar_y + 4.0, [1.0, 1.0, 1.0, 1.0], search_bar_bg);

            search_column = Some(query_cols + prompt_cols);
            if preedit.is_empty() {
                text_renderer.push_rect(
                    query_x + query_cols as f32 * cell_w, bar_y + 4.0,
                    2.0, cell_h, [1.0, 1.0, 1.0, 0.8], &glyph_atlas,
                );
            }

            // Match count display
            if let Some(match_info) = count {
                for ch in match_info.chars() {
                    glyph_atlas.ensure_glyph(ch);
                }
                let info_cols = match_info.width();
                let info_x = screen_w as f32 - padding - info_cols as f32 * cell_w;
                text_renderer.push_text_with_bg(
                    &match_info,
                    info_x,
                    bar_y + 4.0 + ascent,
                    [0.7, 0.7, 0.7, 1.0],
                    search_bar_bg,
                    &glyph_atlas,
                );
            }

            glyph_atlas.upload_if_dirty(gl);
            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
            emoji_atlas.upload_if_dirty(gl);
            emoji_renderer.flush(gl, &emoji_atlas, screen_w, screen_h);
        }

        // === Preedit rendering (IME composition text) ===
        // Only render preedit on the active pane
        let (shown_row, shown_col, shown_visible) = grid.shown_cursor();
        let ime_column = search_column.unwrap_or(shown_col);
        let ime_left = if search_column.is_some() { 8.0 } else { margin_x };
        let ime_top = if search_column.is_some() {
            content_bottom - cell_h - 4.0
        } else {
            margin_y + shown_row as f32 * cell_h
        };
        let mut preedit_start = ime_column;
        let mut preedit_caret = None;
        if !preedit.is_empty() && (search_column.is_some() || term.scroll_offset == 0) {
            use unicode_normalization::UnicodeNormalization;
            let text = preedit.text();
            let cols = if search_column.is_some() {
                ((screen_w as f32 - 16.0) / cell_w) as usize
            } else { grid.cols() };
            let line = preedit.layout(&text, ime_column, cols);
            preedit_start = line.start;
            if search_column.is_none() {
                preedit_caret = Some((line.caret, line.caret < line.start + line.width));
            }
            let pe_y = ime_top;
            text_renderer.begin();
            // Paint all backgrounds before glyphs so overhangs survive.
            let mut x = ime_left + line.start as f32 * cell_w;
            for glyph in &line.glyphs {
                let bg = if glyph.highlighted { [0.7, 0.7, 0.7, 1.0] } else { default_bg };
                let width = glyph.width as f32 * cell_w;
                text_renderer.push_rect(x, pe_y, width, cell_h, bg, &glyph_atlas);
                if !glyph.highlighted {
                    text_renderer.push_rect(x, pe_y + cell_h - 2.0, width, 2.0, default_fg, &glyph_atlas);
                }
                x += width;
            }
            let mut x = ime_left + line.start as f32 * cell_w;
            emoji_renderer.begin();
            for glyph in line.glyphs {
                let span = glyph.width as f32 * cell_w;
                if push_ui_emoji(&mut emoji_renderer, &mut emoji_atlas, glyph.text, x, pe_y, span) {
                    x += span;
                    continue;
                }
                let (fg, bg, lcd_off) = if glyph.highlighted {
                    ([0.0, 0.0, 0.0, 1.0], [0.7; 3], 1.0)
                } else {
                    (default_fg, [bg_color.0, bg_color.1, bg_color.2], 0.0)
                };
                for ch in glyph.text.nfc().filter(|&ch| !font::lcd_atlas::is_selector(ch)) {
                    glyph_atlas.ensure_glyph(ch);
                    text_renderer.push_char_with_bg(
                        ch, x, (pe_y + ascent).round(), fg, bg, lcd_off, &glyph_atlas,
                    );
                }
                x += glyph.width as f32 * cell_w;
            }
            if search_column.is_some() {
                text_renderer.push_rect(
                    ime_left + line.caret as f32 * cell_w, pe_y, 2.0, cell_h,
                    [1.0, 1.0, 1.0, 0.8], &glyph_atlas,
                );
            }
            glyph_atlas.upload_if_dirty(gl);
            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
            emoji_atlas.upload_if_dirty(gl);
            emoji_renderer.flush(gl, &emoji_atlas, screen_w, screen_h);
        }

        // === Candidate window rendering (3 passes: UI background -> candidate text) ===
        if let Some(ref cands) = candidate_state {
            if let Some(window) = cands.window(ime_top, cell_h, content_bottom) {
                let padding = input::ime::CandidateState::PADDING;
                let item_h = cell_h + input::ime::CandidateState::GAP;
                let corner_radius = UI_CORNER_RADIUS;
                let highlight_radius = UI_HIGHLIGHT_RADIUS;

                use unicode_normalization::UnicodeNormalization;
                use unicode_segmentation::UnicodeSegmentation;
                use unicode_width::UnicodeWidthStr;
                let mut max_label_w = 0.0_f32;
                let mut max_text_w = 0.0_f32;
                for (label, text) in &cands.candidates {
                    let label_cols: usize = label
                        .chars()
                        .map(|ch| unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0))
                        .sum();
                    let text_cols = text.width();
                    max_label_w = max_label_w.max(label_cols as f32 * cell_w);
                    max_text_w = max_text_w.max(text_cols as f32 * cell_w);
                }
                let label_text_gap = cell_w;
                let win_w = (padding * 2.0 + max_label_w + label_text_gap + max_text_w)
                    .min(screen_w as f32);
                let win_x = (ime_left + preedit_start as f32 * cell_w).min(screen_w as f32 - win_w);
                let win_y = window.top;
                let win_h = window.height;
                let rows = window.rows;

                // Pass 2: UI background rendering (rounded rectangle)
                ui_renderer.begin();

                // Drop shadow + window background
                ui_renderer.push_shadow_rounded_rect(
                    win_x,
                    win_y,
                    win_w,
                    win_h,
                    corner_radius,
                    UI_CANDIDATE_BG,
                    UI_SHADOW_OFFSET,
                    UI_SHADOW_COLOR,
                );

                // Selection highlight
                let selected = cands.selected_index as usize;
                if rows.contains(&selected) {
                    let sel_y = win_y + padding + (selected - rows.start) as f32 * item_h;
                    ui_renderer.push_rounded_rect(
                        win_x + padding * 0.5,
                        sel_y,
                        win_w - padding,
                        cell_h,
                        highlight_radius,
                        UI_CANDIDATE_SEL,
                    );
                }

                ui_renderer.flush(gl, screen_w, screen_h);

                // Pass 3: Candidate text rendering
                text_renderer.begin();
                emoji_renderer.begin();

                // Background colors for LCD subpixel compositing
                let win_bg = rgb(UI_CANDIDATE_BG);
                let sel_bg = rgb(UI_CANDIDATE_SEL);

                for i in rows.clone() {
                    let (label, text) = &cands.candidates[i];
                    let is_selected = i == selected;
                    let item_y = win_y + padding + (i - rows.start) as f32 * item_h;
                    let baseline_y = (item_y + ascent).round();

                    // Background for LCD compositing
                    let item_bg = if is_selected { sel_bg } else { win_bg };

                    // Label color
                    let label_color = if is_selected {
                        [0.8, 0.85, 0.9, 1.0]
                    } else {
                        [0.5, 0.55, 0.6, 1.0]
                    };
                    // Text color
                    let text_color = if is_selected {
                        [1.0, 1.0, 1.0, 1.0]
                    } else {
                        [0.92, 0.92, 0.95, 1.0]
                    };

                    // Label rendering
                    let label_x = win_x + padding;
                    for ch in label.chars() {
                        glyph_atlas.ensure_glyph(ch);
                    }
                    text_renderer.push_text_with_bg(
                        label,
                        label_x,
                        baseline_y,
                        label_color,
                        item_bg,
                        &glyph_atlas,
                    );

                    let mut x = label_x + max_label_w + label_text_gap;
                    for cluster in text.graphemes(true) {
                        let span = cluster.width() as f32 * cell_w;
                        if x + span > win_x + win_w - padding { break; }
                        if !push_ui_emoji(&mut emoji_renderer, &mut emoji_atlas, cluster, x, item_y, span) {
                            for ch in cluster.nfc().filter(|&ch| !font::lcd_atlas::is_selector(ch)) {
                                glyph_atlas.ensure_glyph(ch);
                                text_renderer.push_char_with_bg(
                                    ch, x, baseline_y, text_color, item_bg, 0.0, &glyph_atlas,
                                );
                            }
                        }
                        x += span;
                    }
                }

                // Page indicator
                if window.indicator {
                    let ind_y = win_y + padding + rows.len() as f32 * item_h;
                    let baseline_y = (ind_y + ascent).round();
                    let indicator = match (cands.has_prev, cands.has_next) {
                        (true, true) => "< >",
                        (true, false) => "<",
                        (false, true) => ">",
                        _ => "",
                    };
                    if !indicator.is_empty() {
                        for ch in indicator.chars() {
                            glyph_atlas.ensure_glyph(ch);
                        }
                        // Right-align
                        let ind_cols: usize = indicator
                            .chars()
                            .map(|ch| unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0))
                            .sum();
                        let ind_x = win_x + win_w - padding - ind_cols as f32 * cell_w;
                        text_renderer.push_text_with_bg(
                            indicator,
                            ind_x,
                            baseline_y,
                            [0.5, 0.55, 0.6, 1.0],
                            win_bg, // Use window background for LCD compositing
                            &glyph_atlas,
                        );
                    }
                }

                glyph_atlas.upload_if_dirty(gl);
                text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
                emoji_atlas.upload_if_dirty(gl);
                emoji_renderer.flush(gl, &emoji_atlas, screen_w, screen_h);
            }
        }

        // === Copy mode or key table status (screen bottom) ===
        let bar_cols = ((screen_w as f32 - 16.0) / cell_w) as usize;
        let status: Vec<String> = match (term.copy_mode, key_mode) {
            _ if term.search.is_some() => Vec::new(),
            (Some(copy), _) => vec![truncate_to_width(match (copy.selecting, copy.block, copy.lines) {
                (false, ..) => "[COPY] v:select  V:lines  ^V:block  y:yank  hjkl:move  /:search  Esc:exit",
                (_, true, _) => "[VISUAL BLOCK] v:text  V:lines  ^V:end  y:yank  hjkl:move  /:search  Esc:exit",
                (_, _, true) => "[VISUAL LINE] v:text  V:end  ^V:block  y:yank  hjkl:move  /:search  Esc:exit",
                _ => "[VISUAL] v:end  V:lines  ^V:block  y:yank  hjkl:move  /:search  Esc:exit",
            }, bar_cols)],
            (None, Some((index, _))) => help_lines(&key_tables[index].help, bar_cols, (content_bottom / cell_h / 2.0) as usize),
            (None, None) => Vec::new(),
        };
        if !status.is_empty() {
            let bar_h = status.len() as f32 * cell_h + 8.0;
            let bar_y = content_bottom - bar_h;

            ui_renderer.begin();
            ui_renderer.push_rounded_rect(0.0, bar_y, screen_w as f32, bar_h, 0.0, UI_COPY_MODE_BG);
            ui_renderer.flush(gl, screen_w, screen_h);

            text_renderer.begin();
            for ch in status.iter().flat_map(|line| line.chars()) { glyph_atlas.ensure_glyph(ch); }
            for (i, line) in status.iter().enumerate() {
                // The background matches the bar for LCD compositing.
                text_renderer.push_text_with_bg(
                    line, 8.0, bar_y + 4.0 + i as f32 * cell_h + ascent,
                    [1.0, 0.9, 0.7, 1.0], rgb(UI_COPY_MODE_BG), &glyph_atlas,
                );
            }
            glyph_atlas.upload_if_dirty(gl);
            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
        }

        // === Toast notifications + progress bar ===
        // (Moved to after FBO blit + tab bar, so toasts draw on top of everything)

        // === Notification panel (right side) ===
        if notification_panel_open {
            let panel_w = (screen_w as f32 * 0.25).max(250.0).min(450.0);
            let panel_x = screen_w as f32 - panel_w;
            let panel_h = content_bottom;
            let padding = 8.0_f32;
            let header_h = panel_header;
            let footer_h = panel_footer;

            // Background
            ui_renderer.begin();
            // Panel body
            ui_renderer.push_rounded_rect(
                panel_x,
                0.0,
                panel_w,
                panel_h,
                0.0,
                UI_PANEL_BG,
            );
            // Header
            ui_renderer.push_rounded_rect(
                panel_x,
                0.0,
                panel_w,
                header_h,
                0.0,
                UI_HEADER_BG,
            );
            // Footer
            ui_renderer.push_rounded_rect(
                panel_x,
                panel_h - footer_h,
                panel_w,
                footer_h,
                0.0,
                UI_HEADER_BG,
            );
            ui_renderer.flush(gl, screen_w, screen_h);

            // Text
            text_renderer.begin();
            let panel_bg = rgb(UI_PANEL_BG);
            let header_bg = rgb(UI_HEADER_BG);

            emoji_renderer.begin();
            // Header: "Notifications"
            let header_text = "Notifications";
            for ch in header_text.chars() {
                glyph_atlas.ensure_glyph(ch);
            }
            text_renderer.push_text_with_bg(
                header_text,
                panel_x + padding,
                (padding + ascent).round(),
                [1.0, 1.0, 1.0, 1.0],
                header_bg,
                &glyph_atlas,
            );

            // Count badge
            let notifs = tab_mgr.notification_rows(is_root);
            let selected = panel_targets.get(notification_panel_scroll).copied();
            panel_targets.clear();
            panel_targets.extend(notifs.iter().map(|(id, n)| (*id, n.timestamp)));
            notification_panel_scroll = selected.and_then(|key| panel_targets.iter().position(|k| *k == key))
                .unwrap_or(0);
            let count_text = notifs.len().to_string();
            for ch in count_text.chars() {
                glyph_atlas.ensure_glyph(ch);
            }
            let count_cols: usize = count_text
                .chars()
                .map(|ch| unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0))
                .sum();
            let count_x = panel_x + panel_w - padding - count_cols as f32 * cell_w;
            text_renderer.push_text_with_bg(
                &count_text,
                count_x,
                (padding + ascent).round(),
                [0.6, 0.6, 0.65, 1.0],
                header_bg,
                &glyph_atlas,
            );

            // Notification list
            let item_h = panel_item;
            let max_visible = panel_rows;
            let mut y = header_h;
            for (drawn, (id, notif)) in notifs.iter().skip(notification_panel_scroll)
                .take(max_visible).enumerate()
            {
                let item_y = y;

                // Timestamp (seconds since notification)
                let elapsed = notif.timestamp.elapsed().as_secs();
                let age = if elapsed < 60 {
                    format!("{}s", elapsed)
                } else if elapsed < 3600 {
                    format!("{}m", elapsed / 60)
                } else {
                    format!("{}h", elapsed / 3600)
                };
                let marker = if drawn == 0 { ">" } else { " " };
                let time_str = format!("{marker} P{} {age}", id.0);
                for ch in time_str.chars() {
                    glyph_atlas.ensure_glyph(ch);
                }
                let time_color = if drawn == 0 { [0.46, 0.78, 1.0, 1.0] } else { [0.65, 0.65, 0.7, 1.0] };
                text_renderer.push_text_with_bg(
                    &time_str,
                    panel_x + padding,
                    (item_y + ascent).round(),
                    time_color,
                    panel_bg,
                    &glyph_atlas,
                );

                // Title (after timestamp)
                let time_cols: usize = time_str
                    .chars()
                    .map(|ch| unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0))
                    .sum();
                let title_x = panel_x + padding + (time_cols as f32 + 1.0) * cell_w;
                let max_title_cols = ((panel_w - padding * 2.0 - (time_cols as f32 + 1.0) * cell_w)
                    / cell_w) as usize;
                let title = truncate_to_width(&notif.title, max_title_cols);
                let title_color = match notif.urgency {
                    2 => [1.0, 0.4, 0.4, 1.0],
                    _ => [0.95, 0.95, 1.0, 1.0],
                };
                push_ui_text(&mut text_renderer, &mut glyph_atlas, &mut emoji_renderer, &mut emoji_atlas,
                    &title, title_x, item_y, title_color, panel_bg);

                // Body (second line, indented)
                if !notif.body.is_empty() {
                    let body_y = item_y + cell_h;
                    let max_body_cols = ((panel_w - padding * 3.0) / cell_w) as usize;
                    let body = truncate_to_width(&notif.body, max_body_cols);
                    push_ui_text(&mut text_renderer, &mut glyph_atlas, &mut emoji_renderer, &mut emoji_atlas,
                        &body, panel_x + padding * 2.0, body_y, [0.65, 0.65, 0.7, 1.0], panel_bg);
                }

                y += item_h;
            }

            let footer_text = "Enter go  c clear  Esc";
            for ch in footer_text.chars() {
                glyph_atlas.ensure_glyph(ch);
            }
            text_renderer.push_text_with_bg(
                footer_text,
                panel_x + padding,
                (panel_h - footer_h + padding * 0.5 + ascent).round(),
                [0.5, 0.5, 0.55, 1.0],
                header_bg,
                &glyph_atlas,
            );

            glyph_atlas.upload_if_dirty(gl);
            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
            emoji_atlas.upload_if_dirty(gl);
            emoji_renderer.flush(gl, &emoji_atlas, screen_w, screen_h);
        }

        // === Tab bar (drawn directly to screen, outside FBO) ===
        // Drawn every frame to avoid FBO caching artifacts
        if !tab_bar_info.is_empty() {
            let tab_bar_h = cell_h + 6.0; // slightly taller than one cell
            let tab_bar_bg = UI_TAB_BAR_BG;
            let indicator_h = 2.0_f32;
            let tab_radius = UI_CORNER_RADIUS;
            let tab_pad_v = 4.0_f32; // vertical padding for rounded tab background

            // Pass 1: Full-width opaque background strip
            text_renderer.begin();
            text_renderer.push_rect(0.0, tab_bar_y, screen_w as f32, tab_bar_h, tab_bar_bg, &glyph_atlas);
            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);

            // Pass 2: Rounded tab backgrounds via UiRenderer (SDF shader)
            ui_renderer.begin();
            for (_, is_active, x_start, x_end) in tab_bar_info {
                if *is_active {
                    let tab_w = x_end - x_start;
                    ui_renderer.push_rounded_rect(
                        *x_start + 2.0, tab_bar_y + tab_pad_v,
                        tab_w - 4.0, tab_bar_h - tab_pad_v,
                        tab_radius, UI_TAB_ACTIVE_BG,
                    );
                }
            }
            ui_renderer.flush(gl, screen_w, screen_h);

            // The drop target gets a second underline until release.
            let drop_slot = pointer.tab.as_ref().and_then(|drag| drag.target).and_then(|i| tab_bar.slot(i));
            text_renderer.begin();
            for (slot, (_, is_active, x_start, x_end)) in tab_bar_info.iter().enumerate() {
                let selected = *is_active || drop_slot == Some(slot);
                if selected || tab_bar.bells[slot] {
                    let tab_w = x_end - x_start;
                    text_renderer.push_rect(
                        *x_start + 2.0, tab_bar_y + tab_bar_h - indicator_h,
                        tab_w - 4.0, indicator_h,
                        if selected { UI_TAB_INDICATOR } else { constants::UI_TAB_BELL }, &glyph_atlas,
                    );
                }
            }
            // Use the same grapheme widths as the tab layout, including
            // joined emoji and combining characters in application titles.
            use unicode_normalization::UnicodeNormalization;
            use unicode_segmentation::UnicodeSegmentation;
            use unicode_width::UnicodeWidthStr;
            emoji_renderer.begin();
            let ascent = glyph_atlas.ascent;
            let text_baseline_y = tab_bar_y + (tab_bar_h + ascent) * 0.5;
            for (display_title, is_active, x_start, _) in tab_bar_info {
                let fg = if *is_active {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    [0.6, 0.6, 0.6, 1.0]
                };
                let char_bg = if *is_active {
                    rgb(UI_TAB_ACTIVE_BG)
                } else {
                    rgb(tab_bar_bg)
                };
                let mut x = x_start + cell_w;
                if display_title.is_ascii() {
                    for ch in display_title.chars() { glyph_atlas.ensure_glyph(ch); }
                    text_renderer.push_text_with_bg(display_title, x, text_baseline_y.round(), fg, char_bg, &glyph_atlas);
                    continue;
                }
                for cluster in display_title.graphemes(true) {
                    let span = cluster.width() as f32 * cell_w;
                    if !push_ui_emoji(&mut emoji_renderer, &mut emoji_atlas, cluster, x, tab_bar_y + 3., span) {
                        for ch in cluster.nfc().filter(|&ch| !font::lcd_atlas::is_selector(ch)) {
                            glyph_atlas.ensure_glyph(ch);
                            text_renderer.push_char_with_bg(ch, x, text_baseline_y.round(), fg, char_bg, 0., &glyph_atlas);
                        }
                    }
                    x += span;
                }
            }
            glyph_atlas.upload_if_dirty(gl);
            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
            emoji_atlas.upload_if_dirty(gl);
            emoji_renderer.flush(gl, &emoji_atlas, screen_w, screen_h);
        }

        // === Toast notifications + progress bar (drawn outside FBO, on top of tab bar) ===
        let active_uid = term.logged_in_uid();
        let visible_toasts: Vec<&ToastEntry> = toast_notifications
            .iter()
            .rev()
            .filter(|t| !is_root || t.owner.is_none() || t.owner == active_uid)
            .take(3)
            .collect();
        if !notification_panel_open && (!visible_toasts.is_empty() || term.progress.visible().is_some()) {
            let toast_w = (screen_w as f32 * 0.30).min(400.0);
            let toast_h = cell_h * 2.0 + 12.0;
            let progress_bar_h = 24.0_f32;
            let toast_x = screen_w as f32 - toast_w - 12.0;
            let status_h = match status.len() {
                0 if term.search.is_none() => 0.0,
                lines => lines.max(1) as f32 * cell_h + 8.0,
            };
            let toast_bottom = content_bottom - status_h - 12.0;
            let mut toast_y = toast_bottom;

            // Pass 1: Backgrounds
            ui_renderer.begin();

            if term.progress.visible().is_some() {
                toast_y -= progress_bar_h + 6.0;
                ui_renderer.push_shadow_rounded_rect(
                    toast_x,
                    toast_y,
                    toast_w,
                    progress_bar_h,
                    UI_CORNER_RADIUS,
                    UI_PROGRESS_BG,
                    UI_SHADOW_OFFSET,
                    UI_SHADOW_COLOR,
                );
            }

            for toast in &visible_toasts {
                toast_y -= toast_h + 6.0;
                let bg = match toast.urgency {
                    2 => UI_TOAST_ERROR_BG,
                    _ => UI_TOAST_BG,
                };
                ui_renderer.push_shadow_rounded_rect(
                    toast_x,
                    toast_y,
                    toast_w,
                    toast_h,
                    UI_CORNER_RADIUS,
                    bg,
                    UI_SHADOW_OFFSET,
                    UI_SHADOW_COLOR,
                );
            }
            ui_renderer.flush(gl, screen_w, screen_h);

            // Pass 2: Text
            text_renderer.begin();
            emoji_renderer.begin();
            let toast_bg = rgb(UI_TOAST_BG);

            // Reset toast_y for text pass
            toast_y = toast_bottom;

            // Standalone progress bar rendering
            if let Some((state, percent)) = term.progress.visible() {
                toast_y -= progress_bar_h + 6.0;
                let progress_bg = rgb(UI_PROGRESS_BG);
                let bar_color = match state {
                    1 => PROGRESS_SUCCESS,
                    2 => PROGRESS_ERROR,
                    3 => PROGRESS_DEFAULT,
                    4 => PROGRESS_WARNING,
                    _ => PROGRESS_DEFAULT,
                };
                let pct_text = if state == 3 { "...".to_owned() } else { format!("{percent}%") };
                for ch in pct_text.chars() {
                    glyph_atlas.ensure_glyph(ch);
                }
                let label_x = toast_x + 8.0;
                let label_baseline = (toast_y + (progress_bar_h + ascent) / 2.0).round();
                text_renderer.push_text_with_bg(
                    &pct_text,
                    label_x,
                    label_baseline,
                    [0.8, 0.8, 0.85, 1.0],
                    progress_bg,
                    &glyph_atlas,
                );
                let label_w = cell_w * 5.0;
                let bar_x = toast_x + 8.0 + label_w;
                let bar_w = toast_w - 16.0 - label_w;
                let bar_y = toast_y + (progress_bar_h - 6.0) / 2.0;
                text_renderer.push_rect(
                    bar_x,
                    bar_y,
                    bar_w,
                    6.0,
                    [0.25, 0.25, 0.3, 0.6],
                    &glyph_atlas,
                );
                if state == 3 {
                    // Static segments indicate unknown progress without a frame timer.
                    for i in 0..12 {
                        let step = bar_w / 12.0;
                        text_renderer.push_rect(bar_x + i as f32 * step, bar_y, step * 0.6, 6.0,
                            bar_color, &glyph_atlas);
                    }
                } else {
                    let fill_w = bar_w * (percent as f32 / 100.0);
                    text_renderer.push_rect(bar_x, bar_y, fill_w, 6.0, bar_color, &glyph_atlas);
                }
            }

            let toast_text_w = toast_w - 16.0;
            let max_chars = (toast_text_w / cell_w).floor() as usize;

            for toast in &visible_toasts {
                toast_y -= toast_h + 6.0;
                let item_bg = match toast.urgency {
                    2 => rgb(UI_TOAST_ERROR_BG),
                    _ => toast_bg,
                };
                let title_color = [1.0, 1.0, 1.0, 1.0];
                let body_color = [0.7, 0.7, 0.75, 1.0];

                let title_x = toast_x + 8.0;
                let title = truncate_to_width(&toast.title, max_chars);
                push_ui_text(&mut text_renderer, &mut glyph_atlas, &mut emoji_renderer, &mut emoji_atlas,
                    &title, title_x, toast_y + 4.0, title_color, item_bg);

                if !toast.body.is_empty() {
                    let body = truncate_to_width(&toast.body, max_chars);
                    push_ui_text(&mut text_renderer, &mut glyph_atlas, &mut emoji_renderer, &mut emoji_atlas,
                        &body, title_x, toast_y + 4.0 + cell_h, body_color, item_bg);
                }
            }
            glyph_atlas.upload_if_dirty(gl);
            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);

            emoji_atlas.upload_if_dirty(gl);
            emoji_renderer.flush(gl, &emoji_atlas, screen_w, screen_h);
        }

        // Draw text cursor directly to screen (outside FBO cache)
        // This prevents cursor trails in cached content
        if !notification_panel_open {
            text_renderer.begin();
            // The narrowest grid can be wider than its pane.
            let pane_cols = ((tab_mgr.active_tab().active_pane().rect.width / cell_w + 0.01) as usize).max(1);

            if let Some(ref cm) = term.copy_mode {
                // Copy mode cursor (yellow outline)
                let cursor_x = margin_x + cm.cursor_col.min(pane_cols - 1) as f32 * cell_w;
                let cursor_y = margin_y + cm.cursor_row as f32 * cell_h;
                let border = 2.0_f32;
                // Top edge
                text_renderer.push_rect(
                    cursor_x,
                    cursor_y,
                    cell_w,
                    border,
                    [1.0, 0.8, 0.0, 0.9],
                    &glyph_atlas,
                );
                // Bottom edge
                text_renderer.push_rect(
                    cursor_x,
                    cursor_y + cell_h - border,
                    cell_w,
                    border,
                    [1.0, 0.8, 0.0, 0.9],
                    &glyph_atlas,
                );
                // Left edge
                text_renderer.push_rect(
                    cursor_x,
                    cursor_y,
                    border,
                    cell_h,
                    [1.0, 0.8, 0.0, 0.9],
                    &glyph_atlas,
                );
                // Right edge
                text_renderer.push_rect(
                    cursor_x + cell_w - border,
                    cursor_y,
                    border,
                    cell_h,
                    [1.0, 0.8, 0.0, 0.9],
                    &glyph_atlas,
                );
            } else if term.scroll_offset == 0 && shown_visible
                // The search bar has its own caret and covers the last row.
                && (term.search.is_none() || margin_y + (shown_row + 1) as f32 * cell_h
                    <= content_bottom - cell_h - 8.0)
            {
                // Normal cursor (hidden during scrollback display)
                // In blink mode, toggle visibility with cursor_blink_visible
                let should_draw = !grid.cursor.blink || cursor_blink_visible;

                if should_draw {
                    let (cursor_col, inside_preedit) = preedit_caret.unwrap_or_else(|| {
                        let col = if grid.cursor.style == terminal::grid::CursorStyle::Block {
                            grid.block_cursor_col(shown_row, shown_col)
                        } else {
                            shown_col
                        };
                        (col, false)
                    });
                    let cursor_col = cursor_col.min(pane_cols - 1);
                    let cursor_x = margin_x + cursor_col as f32 * cell_w;
                    let cursor_y = margin_y + shown_row as f32 * cell_h;
                    let mut cursor_rgb = if let Some((r, g, b)) = grid.colors.cursor {
                        [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]
                    } else {
                        rgb_f32(grid.default_colors.cursor)
                    };
                    let cursor_row = shown_row;

                    // Draw according to cursor style
                    // Compute actual background under cursor (selection/search/inverse)
                    let cell = grid.cell(cursor_row, cursor_col);
                    let is_inverse = cell.attrs.contains(terminal::grid::CellAttrs::INVERSE);
                    let mut bg_rgba = if is_inverse {
                        effective_fg(&cell.fg)
                    } else {
                        effective_bg(&cell.bg)
                    };

                    if let Some((sel_start, sel_end)) = term.selection_cols(cursor_row) {
                        if cursor_col >= sel_start && cursor_col < sel_end {
                            let a = selection_alpha;
                            bg_rgba[0] = selection_color[0] * a + bg_rgba[0] * (1.0 - a);
                            bg_rgba[1] = selection_color[1] * a + bg_rgba[1] * (1.0 - a);
                            bg_rgba[2] = selection_color[2] * a + bg_rgba[2] * (1.0 - a);
                        }
                    }

                    if term.search.is_some() {
                        let current_match_idx = term.current_search_match();
                        for (start_col, end_col, match_idx) in
                            term.get_search_matches_for_display_row(cursor_row)
                        {
                            if cursor_col >= start_col && cursor_col < end_col.min(grid.cols()) {
                                let is_current = current_match_idx == Some(match_idx);
                                let hl_color = if is_current {
                                    [1.0, 0.6, 0.0, 0.5]
                                } else {
                                    [1.0, 1.0, 0.0, 0.3]
                                };
                                let a = hl_color[3];
                                bg_rgba[0] = hl_color[0] * a + bg_rgba[0] * (1.0 - a);
                                bg_rgba[1] = hl_color[1] * a + bg_rgba[1] * (1.0 - a);
                                bg_rgba[2] = hl_color[2] * a + bg_rgba[2] * (1.0 - a);
                                break;
                            }
                        }
                    }

                    let cell_bg = [bg_rgba[0], bg_rgba[1], bg_rgba[2]];

                    // Ensure cursor is visible against light/dark backgrounds
                    // Skip auto-contrast when cursor color is explicitly set via OSC 12
                    if grid.colors.cursor.is_none() {
                        let bg_luma =
                            0.2126 * cell_bg[0] + 0.7152 * cell_bg[1] + 0.0722 * cell_bg[2];
                        let cur_luma = 0.2126 * cursor_rgb[0]
                            + 0.7152 * cursor_rgb[1]
                            + 0.0722 * cursor_rgb[2];
                        if (cur_luma - bg_luma).abs() < 0.25 {
                            cursor_rgb = if bg_luma > 0.5 {
                                [0.0, 0.0, 0.0]
                            } else {
                                [1.0, 1.0, 1.0]
                            };
                        }
                    }
                    let cursor_color = [
                        cursor_rgb[0],
                        cursor_rgb[1],
                        cursor_rgb[2],
                        cursor_opacity(cfg.appearance.cursor_opacity),
                    ];

                    // A block cursor covers both cells of a wide character.
                    let cursor_cell = grid.cell(cursor_row, cursor_col);
                    let block_w = if preedit_caret.is_none() && cursor_cell.width == 2 && cursor_col + 1 < pane_cols {
                        cell_w * 2.0
                    } else {
                        cell_w
                    };
                    // A block would obscure the character being edited.
                    let style = if inside_preedit { terminal::grid::CursorStyle::Bar } else { grid.cursor.style };
                    match style {
                        terminal::grid::CursorStyle::Block => {
                            // First, draw cursor rectangle
                            let cursor_bg = [
                                cursor_color[0] * cursor_color[3]
                                    + cell_bg[0] * (1.0 - cursor_color[3]),
                                cursor_color[1] * cursor_color[3]
                                    + cell_bg[1] * (1.0 - cursor_color[3]),
                                cursor_color[2] * cursor_color[3]
                                    + cell_bg[2] * (1.0 - cursor_color[3]),
                            ];
                            text_renderer.push_rect(
                                cursor_x,
                                cursor_y,
                                block_w,
                                cell_h,
                                [cursor_bg[0], cursor_bg[1], cursor_bg[2], 1.0],
                                &glyph_atlas,
                            );
                            // Flush cursor rectangle first to ensure it's below the text
                            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
                            text_renderer.begin();

                            // Draw character under cursor in inverted color
                            // (only when not in preedit mode)
                            let cell = cursor_cell;
                            // Hidden text stays hidden under the cursor too.
                            let hidden = !ink_visible(cell.attrs, text_blink_visible);
                            let emoji_info = (preedit_caret.is_none() && !hidden
                                && uses_emoji_font(cell)
                                && emoji_atlas.is_available())
                            .then(|| emoji_atlas.ensure_grapheme(&cell.grapheme, cell_h as u32))
                            .flatten();
                            if let Some(info) = emoji_info {
                                // Color emoji keep their colors on top of the block.
                                let emoji_size = cell_h.min(block_w);
                                emoji_renderer.begin();
                                emoji_renderer.push_emoji(
                                    cursor_x + (block_w - emoji_size) / 2.0,
                                    cursor_y + (cell_h - emoji_size) / 2.0,
                                    emoji_size, emoji_size,
                                    info.uv_x, info.uv_y, info.uv_w, info.uv_h,
                                );
                                emoji_atlas.upload_if_dirty(gl);
                                emoji_renderer.flush(gl, &emoji_atlas, screen_w, screen_h);
                            } else if preedit_caret.is_none() && !hidden {
                                let neighbor_italic = |col| grid.cell(cursor_row, col).attrs
                                    .contains(terminal::grid::CellAttrs::ITALIC);
                                if cell.grapheme != " "
                                    || (cursor_col > 0 && neighbor_italic(cursor_col - 1))
                                    || (cursor_col + 1 < grid.cols() && neighbor_italic(cursor_col + 1))
                                {
                                    // Choose text color based on cursor luminance (black for light cursor, white for dark)
                                    // Prefer original cell foreground; if contrast is too low, invert to cell_bg
                                    let cell_fg = if let Some((r, g, b)) = grid.colors.selection_fg
                                        .filter(|_| term.selection_cols(cursor_row).is_some_and(|(s, e)| (s..e).contains(&cursor_col)))
                                    {
                                        effective_fg(&terminal::grid::Color::Rgb(r, g, b))
                                    } else if is_inverse {
                                        effective_bg(&cell.bg)
                                    } else {
                                        effective_fg(&cell.fg)
                                    };
                                    let fg_luma = 0.2126 * cell_fg[0]
                                        + 0.7152 * cell_fg[1]
                                        + 0.0722 * cell_fg[2];
                                    let bg_luma = 0.2126 * cursor_bg[0]
                                        + 0.7152 * cursor_bg[1]
                                        + 0.0722 * cursor_bg[2];
                                    let contrast = (fg_luma - bg_luma).abs();
                                    let text_color = if contrast < 0.35 {
                                        [cell_bg[0], cell_bg[1], cell_bg[2], 1.0]
                                    } else {
                                        [cell_fg[0], cell_fg[1], cell_fg[2], 1.0]
                                    };
                                    let baseline_y = (cursor_y + glyph_atlas.ascent).round();
                                    // Replay the masks used by the text pass, including a
                                    // contextual glyph anchored in another column. The
                                    // scissor below clips the result to the cursor block.
                                    let shaped = text_shaper.as_mut()
                                        .filter(|_| cell.width == 1 && cell.ch() != ' ')
                                        .map(|shaper| shaper.shape_render_row(
                                            grid.display_row(cursor_row, 0).unwrap().without_trailing_blanks(), Some(cursor_col),
                                            term.selection_cols(cursor_row),
                                            &term.get_search_matches_for_display_row(cursor_row),
                                            Some(&mut glyph_atlas),
                                        ));
                                    draw_block_text(
                                        &mut text_renderer, &mut glyph_atlas, grid, shaped, Some(&font_data),
                                        BlockText {
                                            row: cursor_row, cursor: cursor_col, x: cursor_x, y: cursor_y,
                                            baseline: baseline_y, width: block_w, fg: text_color,
                                            bg: cursor_bg, blink_visible: text_blink_visible,
                                        },
                                    );

                                    glyph_atlas.upload_if_dirty(gl);

                                    // Clip glyph to cursor cell to avoid bleeding outside the block
                                    unsafe {
                                        gl.enable(glow::SCISSOR_TEST);
                                        let sx = cursor_x.floor() as i32;
                                        let sy = cursor_y.floor() as i32;
                                        let sw = block_w.ceil() as i32;
                                        let sh = cell_h.ceil() as i32;
                                        match display_config.rotation {
                                            90 => gl.scissor(
                                                display_config.width as i32 - sy - sh,
                                                display_config.height as i32 - sx - sw,
                                                sh,
                                                sw,
                                            ),
                                            180 => gl.scissor(
                                                display_config.width as i32 - sx - sw,
                                                sy,
                                                sw,
                                                sh,
                                            ),
                                            270 => gl.scissor(sy, sx, sh, sw),
                                            _ => gl.scissor(
                                                sx,
                                                display_config.height as i32 - sy - sh,
                                                sw,
                                                sh,
                                            ),
                                        }
                                    }
                                    text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
                                    unsafe {
                                        gl.disable(glow::SCISSOR_TEST);
                                    }
                                    text_renderer.begin();
                                }
                            }
                        }
                        terminal::grid::CursorStyle::Underline => {
                            let underline_h = 2.0;
                            text_renderer.push_rect(
                                cursor_x,
                                cursor_y + cell_h - underline_h,
                                block_w,
                                underline_h,
                                cursor_color,
                                &glyph_atlas,
                            );
                        }
                        terminal::grid::CursorStyle::Bar => {
                            let bar_w = 2.0;
                            text_renderer.push_rect(
                                cursor_x,
                                cursor_y,
                                bar_w,
                                cell_h,
                                cursor_color,
                                &glyph_atlas,
                            );
                        }
                    }
                }
            }

            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
        }

        // Close the picker once nothing is left to choose.
        url_menu.take_if(|menu| !menu.hints.refresh(term.visible_targets()));
        if let Some(HintPicker { hints, .. }) = &url_menu {
            let (mark, ink) = ([1.0, 0.8, 0.2, 1.0], [0.08, 0.07, 0.04, 1.0]);
            let cell = |row: usize, col: usize| (margin_x + col as f32 * cell_w, margin_y + row as f32 * cell_h);
            text_renderer.begin();
            for (target, label) in hints.visible() {
                for &(row, start, end) in &target.spans {
                    let (x, y) = cell(row, start);
                    let line = (cell_h / 12.0).round().max(1.0);
                    text_renderer.push_rect(x, y + cell_h - line, (end - start) as f32 * cell_w, line, mark, &glyph_atlas);
                }
                let Some(&(row, start, _)) = target.spans.first() else { continue };
                // The letters still to type cover the start of the target.
                let rest = &label[hints.typed()..];
                let (x, y) = cell(row, start);
                for ch in rest.chars() { glyph_atlas.ensure_glyph(ch); }
                text_renderer.push_rect(x, y, rest.len() as f32 * cell_w, cell_h, mark, &glyph_atlas);
                text_renderer.push_text_with_bg(rest, x, y + ascent, ink, [mark[0], mark[1], mark[2]], &glyph_atlas);
            }
            glyph_atlas.upload_if_dirty(gl);
            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
        }

        // Draw software mouse cursor (only when hardware cursor is unavailable)
        if hw_cursor.is_none() && !pending_initial_modeset && !mouse_hidden {
            text_renderer.begin();
            software_shape.draw(|x, y, w, h, white| {
                let color = if white { [1.0; 4] } else { [0.0, 0.0, 0.0, 1.0] };
                text_renderer.push_rect(
                    mouse_x.round() as f32 + x as f32, mouse_y.round() as f32 + y as f32,
                    w as f32, h as f32, color, &glyph_atlas,
                );
            });
            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
        }

        // === Bell flash (visual bell) - outside FBO cache ===
        if bell_flash_until.is_some() {
            // Light up screen edges (border only)
            let border = 4.0;
            let color = [1.0, 0.6, 0.2, 0.8]; // Orange
            text_renderer.begin();
            // Top
            text_renderer.push_rect(0.0, 0.0, screen_w as f32, border, color, &glyph_atlas);
            // Bottom
            text_renderer.push_rect(
                0.0,
                screen_h as f32 - border,
                screen_w as f32,
                border,
                color,
                &glyph_atlas,
            );
            // Left
            text_renderer.push_rect(
                0.0,
                border,
                border,
                screen_h as f32 - border * 2.0,
                color,
                &glyph_atlas,
            );
            // Right
            text_renderer.push_rect(
                screen_w as f32 - border,
                border,
                border,
                screen_h as f32 - border * 2.0,
                color,
                &glyph_atlas,
            );
            text_renderer.flush(gl, &glyph_atlas, screen_w, screen_h);
        }

        image_renderer.discard_retired(gl);
        // Retry once on a fresh atlas even if the cursor is steady.
        if !recycled_atlas && (glyph_atlas.is_full() || emoji_atlas.is_full()) { needs_redraw = true; }

        // Buffer swap (skip during Synchronized Update mode or when VT switched away)
        // CSI ? 2026 h starts buffering, CSI ? 2026 l displays all at once
        if (multi_pane || !term.is_synchronized_update()) && restore.master {
            // Safety: avoid modesetting when our VT isn't actually active.
            // This prevents stealing the visible console (e.g., tty1 getty).
            if let Some(switcher) = &vt_switcher {
                if !switcher.is_focused() { continue; }
            }

            // Capture the composed default framebuffer, including the tab bar,
            // terminal cursor and overlays, before swapping it out. Keep the
            // request pending while synchronized updates or VT state defer
            // presentation. DRM hardware cursor planes are not part of this PNG.
            if screenshot_job.is_none() && screenshot_request.take() == Some(current_active_pid) {
                let uid = if is_root { term.logged_in_uid() } else { None };
                // Titles of background tabs and notifications can also appear in the frame.
                let same_account = !is_root || (uid.is_some()
                    && tab_mgr.tabs.iter().flat_map(|t| t.panes.values()).all(|p| p.terminal.logged_in_uid() == uid)
                    && toast_notifications.iter().all(|toast| toast.owner == uid));
                if same_account {
                    match screenshot::capture(gl, display_config.width, display_config.height, display_config.rotation,
                        &cfg.paths.screenshot_dir, uid) {
                        Ok(job) => screenshot_job = Some(job),
                        Err(e) => warn!("Screenshot capture failed: {e}"),
                    }
                } else {
                    warn!("Screenshot requires all open panes and visible notifications to belong to the login user");
                }
            }

            if prefetch_scroll { tab_mgr.active_terminal_mut().prefetch_pty(); }
            startup.mark("rendered");
            latency::rendered();
            let frame = (|| -> Result<_> {
                egl_context.swap_buffers()?;
                startup.mark("swap");
                let bo = gbm_surface.lock_front_buffer()?;
                startup.mark("lock");
                let mut frame = drm::scanout::Frame::new(&drm_device, bo)?;
                if pending_initial_modeset {
                    // No plane promotion is possible before switch discovers planes.
                    let saved = drm::SavedCrtc::save(&drm_device, &display_config)?;
                    startup.mark("initial_commit_start");
                    scanout.switch(&drm_device, None, &display_config, frame, safe_start)?;
                    // The first modeset already contains the PTY output. A virtual
                    // display can miss it during VT handoff even at the same mode.
                    // A hidden cursor and an idle PTY may never trigger another flip.
                    virtual_repaint = drm::hotplug::virtual_repaint_deadline(true,
                        display_config.connector_handle, &last_connector_snapshot);
                    saved_crtcs.push(saved);
                    pending_initial_modeset = false;
                    startup.mark("modeset");
                    info!("Phase 1 complete (display active)");
                    service.ready();
                    startup.mark("initial_cursor_start");
                    hw_cursor = create_cursor(&display_config);
                    startup.mark("initial_cursor_created");
                    if mouse_hidden {
                        if let Some(cursor) = &hw_cursor { cursor.hide(); }
                    } else {
                        let pos = display_config.cursor_position(mouse_x, mouse_y);
                        if !drm::HardwareCursor::position(&mut hw_cursor, pos, false) { needs_redraw = true; }
                    }
                    startup.mark("initial_cursor_done");
                    return Ok(());
                }
                if let Some((region, key)) = reuse_video {
                    return scanout.update_terminal(&drm_device, &display_config, frame, owner, region, key);
                }
                if let Some(v) = video { frame.attach(&drm_device, v, owner)?; }
                scanout.present(&drm_device, &display_config, frame)
            })();
            if scanout.take_repaint() {
                needs_redraw = true;
                for pane in tab_mgr.active_tab_mut().panes.values_mut() {
                    pane.terminal.mark_all_dirty();
                }
            } else if frame.is_ok() {
                blit_history = next_history;
                edit_history = edit.map(|(history, _)| history);
            }
            match frame {
                Ok(()) => {
                    if scanout.deadline().is_none() && scanout.normal_route() && profiles.history.get(&display_config.connector_handle) != Some(&display_config.mode) {
                        profiles.remember(&display_config);
                    }
                    startup.mark("submitted");
                    if scanout.deadline().is_none() { startup.finish(); }
                    #[cfg(all(target_os = "linux", target_env = "gnu"))]
                    if std::mem::take(&mut reclaim_compiler_heap) { trim_heap(); }
                    latency::presented(scanout.deadline().is_none());
                    pacing.submitted(Instant::now(), refresh_period(&display_config));
                    for pane in tab_mgr.active_tab_mut().panes.values_mut() {
                        pane.terminal.grid.frame_complete = false;
                    }
                    failed_frames = 0;
                    recovery_at = None;
                    recovery_delay = Duration::from_millis(100);
                    last_present_warning = None;
                }
                Err(e) => {
                    #[cfg(all(target_os = "linux", feature = "seatd"))]
                    if seat_disabled_during_present(&e)? { continue 'main_loop; }
                    let now = Instant::now();
                    if last_present_warning.is_none_or(|last| now.duration_since(last) >= Duration::from_secs(5)) {
                        warn!("Display presentation failed, keeping sessions active: {e}");
                        last_present_warning = Some(now);
                    }
                    if egl_context.context_lost() {
                        needs_redraw = true;
                        continue;
                    }
                    if pending_initial_modeset {
                        // A rejected first buffer has no previous route. Use
                        // the existing safe candidate and relayout path now.
                        display_request = Some(Request::Recover);
                        needs_redraw = true;
                    } else if let Some(region) = promoted {
                        scanout.reject(region);
                        needs_redraw = true;
                    } else {
                        failed_frames = failed_frames.saturating_add(1);
                        if failed_frames >= 3 {
                            failed_modes.record(display_config.connector_handle.into(), display_config.mode, now);
                            display_request = Some(Request::Recover);
                        }
                        let delay = drm::scanout::retry_delay(&e, failed_frames, display_config.mode.vrefresh());
                        present_retry = Some(now + delay);
                    }
                    for pane in tab_mgr.active_tab_mut().panes.values_mut() { pane.terminal.mark_all_dirty(); }
                }
            }

            // Dirty flags already cleared after rendering loop (all panes)
        }
    }

    drop(service);

    if let Some(job) = screenshot_job {
        let _ = job.result.recv();
    }
    if let Some((_, job)) = history_job {
        let _ = job.result.recv();
    }

    // Pre-shutdown: send SIGHUP to ALL child processes in parallel
    // (so they start exiting while we clean up GPU resources)
    for tab in &tab_mgr.tabs {
        for pane in tab.panes.values() {
            pane.terminal.send_sighup();
        }
    }

    // Keyboard restoration (automatic on drop)
    drop(keyboard);

    // Drop TabManager early (PTY Drop will waitpid with timeout + SIGKILL)
    drop(tab_mgr);
    drop(login_anchor);
    terminal::pty::finish_reaping();

    // Resource cleanup
    let gl = renderer.gl();
    if !egl_context.context_lost() {
        if let Some(buffer) = spare_fbo { buffer.destroy(gl); }
        if let Some(buffer) = fbo { buffer.destroy(gl); }
        if let Some(blit) = blitter { blit.destroy(gl); }
        emoji_renderer.destroy(gl);
        image_renderer.destroy(gl);
        ui_renderer.destroy(gl);
        curly_renderer.destroy(gl);
        text_renderer.destroy(gl);
        glyph_atlas.destroy(gl);
        emoji_atlas.destroy(gl);
    }

    // Restore previous mode
    drop(hw_cursor);
    if restore.master {
        if let Some(deadline) = scanout.deadline() {
            wait_for_activity(&mut [read_pollfd(drm_device.as_raw_fd())], deadline);
            scanout.dispatch(&drm_device, &display_config, || false);
        }
    }
    drop(restore);
    info!("bcon terminated");
    Ok(())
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
