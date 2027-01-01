//! Global constants for bcon
//!
//! Consolidates timing, rendering, and Unicode range constants
//! to eliminate magic numbers throughout the codebase.

#![allow(dead_code)]

// ============================================================================
// Timing Constants
// ============================================================================

/// Double-click detection threshold in milliseconds
pub const DOUBLE_CLICK_THRESHOLD_MS: u128 = 400;

/// Visual bell flash duration in milliseconds
pub const BELL_FLASH_DURATION_MS: u64 = 100;

/// Cursor blink interval in milliseconds (~530ms is standard)
pub const CURSOR_BLINK_INTERVAL_MS: u64 = 530;

/// How long a frame caused by input waits for the program's echo, so the
/// echo is not held back a whole refresh behind an echo-less frame.
pub const ECHO_GRACE_MS: u64 = 4;

// ============================================================================
// XKB Modifier Bits
// ============================================================================

/// Shift modifier bit
pub const XKB_MOD_SHIFT: u32 = 0x1;

/// Control modifier bit
pub const XKB_MOD_CONTROL: u32 = 0x4;

/// Alt (Mod1) modifier bit
pub const XKB_MOD_ALT: u32 = 0x8;
/// NumLock (Mod2) modifier bit
pub const XKB_MOD_NUM: u32 = 0x10;
pub const XKB_MOD_SUPER: u32 = 0x40;

// ============================================================================
// Rendering Constants
// ============================================================================

/// Box drawing line thickness scale relative to cell height
pub const LINE_THICKNESS_SCALE: f32 = 0.12;

/// Anti-aliasing width for outline shapes
pub const AA_WIDTH_OUTLINE: f32 = 0.7;

/// Half-width of outline strokes
pub const OUTLINE_STROKE_HALF: f32 = 0.35;

/// Alpha threshold for rendering pixels (below this = skip)
pub const ALPHA_THRESHOLD: f32 = 0.01;

/// Alpha threshold for outline rendering
pub const ALPHA_THRESHOLD_OUTLINE: f32 = 0.02;

/// Font size on displays up to 1440p when none is configured (pixels)
pub const DEFAULT_FONT_SIZE: f32 = 16.0;

/// Minimum font size (pixels)
pub const MIN_FONT_SIZE: f32 = 8.0;

/// Maximum font size (pixels)
pub const MAX_FONT_SIZE: f32 = 72.0;

/// Minimum display scale factor
pub const MIN_DISPLAY_SCALE: f32 = 0.5;

/// Maximum display scale factor
pub const MAX_DISPLAY_SCALE: f32 = 4.0;

// ============================================================================
// Underline Style Constants
// ============================================================================

/// Dotted underline: dot size in pixels
pub const DOTTED_LINE_DOT_SIZE: f32 = 1.0;

/// Dotted underline: gap between dots in pixels
pub const DOTTED_LINE_GAP: f32 = 2.0;

/// Dashed underline: dash length in pixels
pub const DASHED_LINE_DASH_SIZE: f32 = 4.0;

/// Dashed underline: gap between dashes in pixels
pub const DASHED_LINE_GAP: f32 = 2.0;

// ============================================================================
// Unicode Ranges for Special Character Rendering
// ============================================================================

/// Powerline symbols range (U+E0B0 - U+E0D4)
/// Includes arrows, rounded separators, and other powerline glyphs
pub const POWERLINE_RANGE_START: u32 = 0xE0B0;
pub const POWERLINE_RANGE_END: u32 = 0xE0D4;

/// Block elements range (U+2580 - U+259F)
/// Full block, half blocks, eighth blocks, quarter blocks, shade characters
pub const BLOCK_ELEMENT_RANGE_START: u32 = 0x2580;
pub const BLOCK_ELEMENT_RANGE_END: u32 = 0x259F;

/// Sextants in Symbols for Legacy Computing
pub const SEXTANT_START: u32 = 0x1FB00;
pub const SEXTANT_END: u32 = 0x1FB3B;

/// Diagonal blocks in Symbols for Legacy Computing
pub const WEDGE_START: u32 = 0x1FB3C;
pub const WEDGE_END: u32 = 0x1FB67;

/// Box drawing characters range (U+2500 - U+257F)
/// Light and heavy lines, corners, T-junctions, crosses
pub const BOX_DRAWING_RANGE_START: u32 = 0x2500;
pub const BOX_DRAWING_RANGE_END: u32 = 0x257F;

/// Braille patterns range (U+2800 - U+28FF)
pub const BRAILLE_RANGE_START: u32 = 0x2800;
pub const BRAILLE_RANGE_END: u32 = 0x28FF;

// ============================================================================
// Helper Functions for Unicode Range Checks
// ============================================================================

/// Check if a code point is in the Powerline symbols range
#[inline]
pub const fn is_powerline(cp: u32) -> bool {
    cp >= POWERLINE_RANGE_START && cp <= POWERLINE_RANGE_END
}

/// Check if a code point is a block element
#[inline]
pub fn is_block_element(cp: u32) -> bool {
    crate::drawing::blocks::is_rects(cp) || crate::drawing::blocks::is_shape(cp)
        || (WEDGE_START..=WEDGE_END).contains(&cp)
        || (crate::drawing::branch::START..=crate::drawing::branch::END).contains(&cp)
}

/// Check if a code point is a box drawing character
#[inline]
pub const fn is_box_drawing(cp: u32) -> bool {
    cp >= BOX_DRAWING_RANGE_START && cp <= BOX_DRAWING_RANGE_END
}

/// Check if a code point is a Braille pattern
#[inline]
pub const fn is_braille(cp: u32) -> bool {
    cp >= BRAILLE_RANGE_START && cp <= BRAILLE_RANGE_END
}

/// Check if character is a Powerline, block, or transition glyph
/// These glyphs create visual transitions between background colors
#[inline]
pub fn is_transition_char(cp: u32) -> bool {
    is_powerline(cp) || is_block_element(cp)
}

// ============================================================================
// LCD Subpixel Rendering Defaults
// ============================================================================

/// Default LCD gamma (thinner/tighter appearance, iTerm2-like)
pub const LCD_DEFAULT_GAMMA: f32 = 1.15;

/// Default LCD contrast enhancement
pub const LCD_DEFAULT_CONTRAST: f32 = 1.15;

// ============================================================================
// UI Layout Constants
// ============================================================================

/// Shadow offset for drop shadows (IME window, progress, toast)
pub const UI_SHADOW_OFFSET: f32 = 3.0;

/// Corner radius for UI panels (IME window, tabs, toast, progress)
pub const UI_CORNER_RADIUS: f32 = 6.0;

/// Corner radius for selection highlights
pub const UI_HIGHLIGHT_RADIUS: f32 = 4.0;

// ============================================================================
// UI Color Palette (RGBA)
// ============================================================================

/// Drop shadow color
pub const UI_SHADOW_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 0.4];

/// Panel body background (notification panel)
pub const UI_PANEL_BG: [f32; 4] = [0.1, 0.1, 0.14, 0.95];

/// Header/footer background (search bar, notification header/footer)
pub const UI_HEADER_BG: [f32; 4] = [0.15, 0.15, 0.2, 0.98];

/// Pane divider line color
pub const UI_DIVIDER_COLOR: [f32; 4] = [0.3, 0.3, 0.35, 1.0];

/// Tab bar background
pub const UI_TAB_BAR_BG: [f32; 4] = [0.12, 0.12, 0.15, 1.0];

/// Active tab background
pub const UI_TAB_ACTIVE_BG: [f32; 4] = [0.2, 0.3, 0.5, 1.0];

/// Active tab indicator line
pub const UI_TAB_INDICATOR: [f32; 4] = [0.4, 0.6, 1.0, 1.0];
pub const UI_TAB_BELL: [f32; 4] = [1.0, 0.7, 0.2, 1.0];

/// Toast notification background
pub const UI_TOAST_BG: [f32; 4] = [0.15, 0.18, 0.25, 0.92];

/// Error/critical toast background
pub const UI_TOAST_ERROR_BG: [f32; 4] = [0.5, 0.1, 0.1, 0.92];

/// Progress bar background
pub const UI_PROGRESS_BG: [f32; 4] = [0.12, 0.14, 0.20, 0.92];

/// Copy mode status bar background
pub const UI_COPY_MODE_BG: [f32; 4] = [0.2, 0.15, 0.1, 0.95];

/// IME candidate window background
pub const UI_CANDIDATE_BG: [f32; 4] = [0.15, 0.15, 0.18, 0.95];

/// IME candidate selection highlight
pub const UI_CANDIDATE_SEL: [f32; 4] = [0.3, 0.45, 0.7, 0.9];

// ============================================================================
// Progress State Colors
// ============================================================================

/// Progress bar: success (green)
pub const PROGRESS_SUCCESS: [f32; 4] = [0.2, 0.7, 0.3, 1.0];

/// Progress bar: error (red)
pub const PROGRESS_ERROR: [f32; 4] = [0.8, 0.2, 0.2, 1.0];

/// Progress bar: default/info (blue)
pub const PROGRESS_DEFAULT: [f32; 4] = [0.4, 0.4, 0.8, 1.0];

/// Progress bar: warning (yellow)
pub const PROGRESS_WARNING: [f32; 4] = [0.8, 0.6, 0.1, 1.0];

// ============================================================================
// Color Helper Functions
// ============================================================================

/// Extract RGB from RGBA color (for LCD subpixel compositing)
#[inline]
pub const fn rgb(rgba: [f32; 4]) -> [f32; 3] {
    [rgba[0], rgba[1], rgba[2]]
}
