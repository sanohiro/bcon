//! Configuration file management
//!
//! Loads TOML configuration files and provides application settings.
//! Default config path: ~/.config/bcon/config.toml

#![allow(dead_code)]

mod diagnostics;
use diagnostics::Diagnostics;

use anyhow::Result;
use log::{info, warn};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::constants::{
    DEFAULT_FONT_SIZE, LCD_DEFAULT_CONTRAST, LCD_DEFAULT_GAMMA, MAX_DISPLAY_SCALE, MAX_FONT_SIZE,
    MIN_DISPLAY_SCALE, MIN_FONT_SIZE,
};

#[cfg(target_os = "linux")]
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(target_os = "linux")]
use std::os::unix::net::UnixDatagram;

/// Application settings
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Font settings
    pub font: FontConfig,
    /// Path settings
    pub paths: PathConfig,
    /// Keybind settings
    pub keybinds: KeybindConfig,
    /// Keys that apply after a prefix
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub key_tables: BTreeMap<String, KeyTable>,
    /// Appearance settings
    pub appearance: AppearanceConfig,
    /// Color scheme settings (ANSI 16 colors)
    pub colors: ColorsConfig,
    /// Terminal settings
    pub terminal: TerminalConfig,
    /// Keyboard settings
    pub keyboard: KeyboardInputConfig,
    /// Mouse settings
    pub mouse: MouseConfig,
    /// Touchpad settings
    pub touchpad: TouchpadConfig,
    /// DRM settings
    pub drm: DrmConfig,
    /// Display settings
    pub display: DisplayOutputConfig,
    /// Notification settings
    pub notifications: NotificationConfig,
    /// Security settings
    pub security: SecurityConfig,
}

/// Font settings
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FontConfig {
    /// Main font: family name or file path (searches system fonts if empty)
    pub main: String,
    /// Symbol/icon font: family name or file path (searches system fonts if empty)
    pub symbols: String,
    /// CJK font: family name or file path (searches system fonts if empty)
    pub cjk: String,
    /// Emoji font: family name or file path (searches system fonts if empty)
    pub emoji: String,
    /// Font size in pixels. Follows the display resolution when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    /// Rendering mode: "grayscale" (default) or "lcd" for subpixel rendering.
    pub render_mode: String,
    /// LCD filter: "none" | "default" | "light" | "legacy" | "custom"
    /// Adjusts sharpness vs fringe tradeoff
    pub lcd_filter: String,
    /// LCD custom weights (5-tap FIR filter)
    /// Only used when lcd_filter = "custom"
    /// Example: [0x10, 0x40, 0x60, 0x40, 0x10] (balanced)
    pub lcd_weights: Option<[u8; 5]>,
    /// LCD subpixel order: "rgb" | "bgr" | "vrgb" | "vbgr" | "auto"
    /// Match panel's subpixel arrangement (mismatch causes color fringe)
    pub lcd_subpixel: String,
    /// LCD gamma correction (1.0 = standard, 1.1-1.25 = thinner/tighter)
    /// Higher values make text thinner/sharper
    pub lcd_gamma: f32,
    /// LCD stem darkening (0.0 = disabled, 0.05-0.15 = enabled)
    /// Makes thin strokes thicker. 0.0 recommended (iTerm2-like sharpness)
    pub lcd_stem_darkening: f32,
    /// Subpixel phase rendering (true = enabled)
    /// Places characters with 1/3 pixel precision for more natural spacing
    /// Increases memory usage but significantly improves quality
    pub lcd_subpixel_positioning: bool,
    /// Hinting mode: "normal" | "light" | "none"
    /// normal: crisp, slightly bold (Windows-like)
    /// light: natural curves, slightly thin (recommended)
    /// none: no hinting (macOS-like, most natural)
    pub lcd_hinting: String,
    /// Contrast enhancement (1.0 = standard, 1.1-1.3 = sharp)
    /// Makes edges crisper. Too high looks unnatural
    pub lcd_contrast: f32,
    /// Color fringe reduction (0.0 = disabled, 0.1-0.3 = enabled)
    /// Useful when rainbow colors are visible at text edges
    pub lcd_fringe_reduction: f32,
}

/// Path settings
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PathConfig {
    /// Screenshot save directory
    pub screenshot_dir: String,
    /// Optional private clipboard file for unprivileged sessions (empty uses memory)
    pub clipboard_file: String,
}

/// Appearance settings
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    /// Background color (RRGGBB)
    pub background: String,
    /// Foreground color (RRGGBB)
    pub foreground: String,
    /// Cursor color (RRGGBB)
    pub cursor: String,
    /// Selection color (RRGGBB)
    pub selection: String,
    /// Cursor opacity (0.0-1.0)
    pub cursor_opacity: f32,
    /// Opacity of the panes without keyboard focus (0.1-1.0). Default: 1.0
    pub inactive_pane_opacity: f32,
    /// Show the position at the right edge while viewing scrollback. Default: true
    pub scrollbar: bool,
    /// Display scale factor (1.0, 1.25, 1.5, 1.75, 2.0)
    /// Font size is multiplied by this value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
}

/// Color scheme settings (ANSI 16 colors)
/// Colors are specified as RRGGBB hex strings
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorsConfig {
    /// Color 0: Black
    pub black: String,
    /// Color 1: Red
    pub red: String,
    /// Color 2: Green
    pub green: String,
    /// Color 3: Yellow
    pub yellow: String,
    /// Color 4: Blue
    pub blue: String,
    /// Color 5: Magenta
    pub magenta: String,
    /// Color 6: Cyan
    pub cyan: String,
    /// Color 7: White
    pub white: String,
    /// Color 8: Bright Black (Gray)
    pub bright_black: String,
    /// Color 9: Bright Red
    pub bright_red: String,
    /// Color 10: Bright Green
    pub bright_green: String,
    /// Color 11: Bright Yellow
    pub bright_yellow: String,
    /// Color 12: Bright Blue
    pub bright_blue: String,
    /// Color 13: Bright Magenta
    pub bright_magenta: String,
    /// Color 14: Bright Cyan
    pub bright_cyan: String,
    /// Color 15: Bright White
    pub bright_white: String,
}

/// Terminal settings
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalConfig {
    /// Scrollback line count
    pub scrollback_lines: usize,
    /// Show the way between half-page scroll steps (default: true)
    pub smooth_scroll: bool,
    /// Open new rootless panes in the foreground login shell's directory.
    pub inherit_cwd: bool,
    /// Return to live output on keyboard, IME and paste input.
    pub scroll_on_input: bool,
    /// Confirm line breaks before sending unbracketed clipboard text.
    pub confirm_multiline_paste: bool,
    /// Require a second close-tab shortcut when it would close multiple panes.
    pub confirm_close_tab: bool,
    /// Bell type ("visual", "none")
    pub bell: String,
    /// TERM environment variable
    pub term_env: String,
    /// Enable fcitx5 IME (Japanese input)
    /// When true, bcon will auto-start D-Bus session and fcitx5 if needed
    pub ime: bool,
    /// Accepted for older config files. It has no effect.
    pub ime_disabled_apps: Vec<String>,
}

/// Keyboard input settings
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyboardInputConfig {
    /// Key repeat delay in milliseconds (default: 400)
    pub repeat_delay: u64,
    /// Key repeat interval in milliseconds (default 30, zero disables repeat)
    pub repeat_rate: u64,
    /// Num Lock state at startup. Unset keeps the state of the console.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub numlock: Option<bool>,
    /// XKB keyboard model (empty = default)
    pub xkb_model: String,
    /// XKB keyboard layout (e.g., "us", "jp", empty = default)
    pub xkb_layout: String,
    /// XKB keyboard variant (empty = default)
    pub xkb_variant: String,
    /// XKB keyboard options (e.g., "ctrl:nocaps", empty = default)
    pub xkb_options: String,
}

impl Default for KeyboardInputConfig {
    fn default() -> Self {
        Self {
            repeat_delay: 400,
            repeat_rate: 30,
            numlock: None,
            xkb_model: String::new(),
            xkb_layout: String::new(),
            xkb_variant: String::new(),
            xkb_options: String::new(),
        }
    }
}

/// How pointer motion maps to cursor motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccelProfile { Adaptive, Flat }

/// What makes a pointing device scroll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollMethod { None, TwoFinger, Edge, OnButtonDown }

/// Mouse button held for `scroll_method = "on_button_down"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollButton { Left, Right, Middle, Side, Extra }

/// How pressing a touchpad without separate buttons selects a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickMethod { ButtonAreas, Clickfinger }

/// Buttons for taps with one, two and three fingers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TapButtonMap { LeftRightMiddle, LeftMiddleRight }

/// Touchpad settings. Unset options keep the default libinput has for the device.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TouchpadConfig {
    /// Pointer acceleration from -1.0 (slowest) to 1.0 (fastest)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accel_speed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accel_profile: Option<AccelProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_handed: Option<bool>,
    /// Pressing the left and right buttons together acts as the middle button
    #[serde(skip_serializing_if = "Option::is_none")]
    pub middle_emulation: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click_method: Option<ClickMethod>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tap_button_map: Option<TapButtonMap>,
    /// Tap, then touch again and move to drag
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tap_and_drag: Option<bool>,
    /// Continue a tap-and-drag after briefly lifting the finger
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drag_lock: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_method: Option<ScrollMethod>,
    /// Multiplies the scrolling distance
    pub scroll_factor: f64,
    /// Ignore the touchpad while a mouse is connected
    pub disabled_on_external_mouse: bool,
}

impl Default for TouchpadConfig {
    fn default() -> Self {
        Self {
            accel_speed: None,
            accel_profile: None,
            left_handed: None,
            middle_emulation: None,
            click_method: None,
            tap_button_map: None,
            tap_and_drag: None,
            drag_lock: None,
            scroll_method: None,
            scroll_factor: 1.0,
            disabled_on_external_mouse: false,
        }
    }
}

/// Mouse settings
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MouseConfig {
    /// Mouse cursor speed multiplier (default: 1.0)
    /// Values > 1.0 make the cursor faster, < 1.0 slower.
    /// Recommended: 1.5–2.0 for 4K displays.
    pub speed: f64,
    /// Enable tap-to-click on touchpads (default: true)
    pub tap_to_click: bool,
    /// Enable natural (reverse) scrolling on touchpads (default: false)
    pub natural_scroll: bool,
    /// Reverse the wheel of mice and other pointing devices (default: false)
    pub wheel_natural_scroll: bool,
    /// Keep scrolling history after a flick on a touchpad (default: true)
    pub kinetic_scroll: bool,
    /// Disable touchpad while typing (default: true)
    pub disable_while_typing: bool,
    pub hide_when_typing: bool,
    /// Hide a stationary pointer after this many milliseconds. Zero disables it.
    pub hide_after_ms: u32,
    pub word_delimiters: String,
    pub select_quoted: bool,
    pub paste_on_middle_click: bool,
    /// Move the cursor of a shell to a click in its command line (OSC 133)
    pub click_to_move: bool,
    // The settings below apply to everything except touchpads. Unset options
    // keep the default libinput has for the device.
    /// Pointer acceleration from -1.0 (slowest) to 1.0 (fastest)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accel_speed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accel_profile: Option<AccelProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_handed: Option<bool>,
    /// Pressing the left and right buttons together acts as the middle button
    #[serde(skip_serializing_if = "Option::is_none")]
    pub middle_emulation: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_method: Option<ScrollMethod>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_button: Option<ScrollButton>,
    /// Press the scroll button once to start scrolling and again to stop
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_button_lock: Option<bool>,
    /// Multiplies the scrolling distance
    pub scroll_factor: f64,
}

impl Default for MouseConfig {
    fn default() -> Self {
        Self {
            speed: 1.0,
            tap_to_click: true,
            natural_scroll: false,
            wheel_natural_scroll: false,
            kinetic_scroll: true,
            disable_while_typing: true,
            hide_when_typing: false,
            hide_after_ms: 0,
            word_delimiters: String::new(),
            select_quoted: false,
            paste_on_middle_click: true,
            click_to_move: true,
            accel_speed: None,
            accel_profile: None,
            left_handed: None,
            middle_emulation: None,
            scroll_method: None,
            scroll_button: None,
            scroll_button_lock: None,
            scroll_factor: 1.0,
        }
    }
}

/// DRM device settings
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DrmConfig {
    /// DRM device path: "auto" (default) or explicit path like "/dev/dri/card1"
    /// On Optimus laptops, set this to the Intel iGPU device
    pub device: String,
}

impl Default for DrmConfig {
    fn default() -> Self {
        Self {
            device: "auto".to_string(),
        }
    }
}

/// Omitted fields inherit independently from the connector or common profile.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputProfile {
    pub resolution: Option<String>,
    pub rotation: Option<i64>,
}

/// Display output settings
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplayOutputConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary: Option<String>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub outputs: std::collections::BTreeMap<String, OutputProfile>,
    /// Prefer external monitors over internal (eDP) display
    /// When true, external monitors (HDMI, DisplayPort, DVI, VGA) take priority
    /// When false, use first connected display (default behavior)
    pub prefer_external: bool,
    /// Auto-switch to external monitor when connected
    /// When true, automatically switch display on hotplug connect
    pub auto_switch: bool,
    /// Physical DRM mode: auto, current, preferred, WIDTHxHEIGHT or WIDTHxHEIGHT@HZ.
    /// Leave unset until we know whether this is a login console.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    /// Display rotation in clockwise degrees: 0, 90, 180, or 270
    /// Useful for tablets and portrait monitors where the panel reports
    /// a fixed native orientation different from how the user holds it.
    /// Implemented via a GL projection-matrix transform (no hardware dependency).
    pub rotation: u32,
}

impl Default for DisplayOutputConfig {
    fn default() -> Self {
        Self {
            primary: None,
            outputs: Default::default(),
            prefer_external: true,
            auto_switch: true,
            resolution: None,
            rotation: 0,
        }
    }
}

impl DisplayOutputConfig {
    /// Returns the rotation clamped to one of the valid values (0/90/180/270).
    /// Logs a warning for invalid input and falls back to 0.
    pub fn normalized_rotation(&self) -> u32 {
        match self.rotation {
            0 | 90 | 180 | 270 => self.rotation,
            other => {
                warn!(
                    "Invalid display.rotation = {} (must be 0, 90, 180, or 270). Using 0.",
                    other
                );
                0
            }
        }
    }
}

/// Keybind settings
/// Each keybind can be a single key ("ctrl+c") or multiple keys (["ctrl+c", "alt+w"])
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct KeybindConfig {
    /// Copy (default: "ctrl+shift+c")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub copy: Vec<String>,
    /// Copy the last completed OSC 133 output. Unbound by default.
    #[serde(deserialize_with = "deserialize_keybind")]
    pub copy_last_output: Vec<String>,
    /// Show a numbered list of visible URLs for copying.
    #[serde(deserialize_with = "deserialize_keybind")]
    pub copy_url: Vec<String>,
    #[serde(deserialize_with = "deserialize_keybind")]
    pub copy_path: Vec<String>,
    /// Label the paths, links, hashes and numbers on screen for copying
    /// (default: "ctrl+shift+o")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub hints: Vec<String>,
    /// Paste (default: "ctrl+shift+v")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub paste: Vec<String>,
    #[serde(deserialize_with = "deserialize_keybind")]
    pub paste_single_line: Vec<String>,
    /// Screenshot (default: "ctrl+shift+s")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub screenshot: Vec<String>,
    /// Display controls require a continuous two-second hold.
    #[serde(deserialize_with = "deserialize_keybind")]
    pub display_next: Vec<String>,
    #[serde(deserialize_with = "deserialize_keybind")]
    pub display_restore: Vec<String>,
    #[serde(deserialize_with = "deserialize_keybind")]
    pub display_safe: Vec<String>,
    /// Search (default: "ctrl+shift+f")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub search: Vec<String>,
    /// Copy mode (default: "ctrl+shift+space")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub copy_mode: Vec<String>,
    /// Font increase (default: "ctrl+plus")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub font_increase: Vec<String>,
    /// Font decrease (default: "ctrl+minus")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub font_decrease: Vec<String>,
    /// Font reset (default: "ctrl+0")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub font_reset: Vec<String>,
    /// Scroll up (default: "shift+pageup")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub scroll_up: Vec<String>,
    /// Scroll down (default: "shift+pagedown")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub scroll_down: Vec<String>,
    /// Scroll to OSC 133 prompts. Unbound so applications keep their keys.
    #[serde(default, deserialize_with = "deserialize_keybind")]
    pub previous_prompt: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_keybind")]
    pub next_prompt: Vec<String>,

    // === Text selection (scrollback) ===
    /// Extend selection left (default: "shift+left")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub select_left: Vec<String>,
    /// Extend selection right (default: "shift+right")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub select_right: Vec<String>,
    /// Extend selection up (default: "shift+up")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub select_up: Vec<String>,
    /// Extend selection down (default: "shift+down")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub select_down: Vec<String>,
    /// Extend selection to start of line (default: "shift+home")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub select_home: Vec<String>,
    /// Extend selection to end of line (default: "shift+end")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub select_end: Vec<String>,

    /// IME toggle (default: "ctrl+shift+j") - enable/disable IME at bcon level
    #[serde(deserialize_with = "deserialize_keybind")]
    pub ime_toggle: Vec<String>,
    /// Reset terminal modes (default: "ctrl+shift+escape") - reset enhanced input modes
    #[serde(deserialize_with = "deserialize_keybind")]
    pub reset_terminal: Vec<String>,
    /// Notification panel toggle (default: "ctrl+shift+n")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub notification_panel: Vec<String>,
    /// Notification mute toggle (default: "ctrl+shift+m")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub notification_mute: Vec<String>,

    // === Pane management ===

    /// Split pane right (default: "ctrl+shift+enter")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub split_right: Vec<String>,
    /// Split pane down (default: "ctrl+shift+d")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub split_down: Vec<String>,
    /// Close pane (default: "ctrl+shift+w")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub close_pane: Vec<String>,
    /// Navigate pane left
    #[serde(deserialize_with = "deserialize_keybind")]
    pub pane_left: Vec<String>,
    /// Navigate pane right
    #[serde(deserialize_with = "deserialize_keybind")]
    pub pane_right: Vec<String>,
    /// Navigate pane up
    #[serde(deserialize_with = "deserialize_keybind")]
    pub pane_up: Vec<String>,
    /// Navigate pane down
    #[serde(deserialize_with = "deserialize_keybind")]
    pub pane_down: Vec<String>,
    /// Start a pane swap and wait for an arrow key.
    #[serde(deserialize_with = "deserialize_keybind")]
    pub swap_pane: Vec<String>,
    /// Exchange positions with the pane to the left.
    #[serde(deserialize_with = "deserialize_keybind")]
    pub swap_left: Vec<String>,
    /// Exchange positions with the pane to the right.
    #[serde(deserialize_with = "deserialize_keybind")]
    pub swap_right: Vec<String>,
    /// Exchange positions with the pane above.
    #[serde(deserialize_with = "deserialize_keybind")]
    pub swap_up: Vec<String>,
    /// Exchange positions with the pane below.
    #[serde(deserialize_with = "deserialize_keybind")]
    pub swap_down: Vec<String>,
    /// Resize pane left
    #[serde(deserialize_with = "deserialize_keybind")]
    pub resize_left: Vec<String>,
    /// Resize pane right
    #[serde(deserialize_with = "deserialize_keybind")]
    pub resize_right: Vec<String>,
    /// Resize pane up
    #[serde(deserialize_with = "deserialize_keybind")]
    pub resize_up: Vec<String>,
    /// Resize pane down
    #[serde(deserialize_with = "deserialize_keybind")]
    pub resize_down: Vec<String>,
    /// Zoom toggle (default: "ctrl+shift+z")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub zoom_pane: Vec<String>,

    // === Tab management ===

    /// New tab (default: "ctrl+shift+t")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub new_tab: Vec<String>,
    /// Close tab (default: "ctrl+shift+q")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub close_tab: Vec<String>,
    /// Next tab (default: "ctrl+pagedown")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub next_tab: Vec<String>,
    /// Previous tab (default: "ctrl+pageup")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub prev_tab: Vec<String>,
    /// Select a tab by its number. The first entry selects tab 1, the
    /// second tab 2 and so on (default: "alt+1" to "alt+9").
    #[serde(deserialize_with = "deserialize_keybind")]
    pub select_tab: Vec<String>,
    /// Name the tab (default: "ctrl+shift+alt+t")
    #[serde(deserialize_with = "deserialize_keybind")]
    pub rename_tab: Vec<String>,
    #[serde(deserialize_with = "deserialize_keybind")]
    pub toggle_last_tab: Vec<String>,
    #[serde(deserialize_with = "deserialize_keybind")]
    pub toggle_last_pane: Vec<String>,
    #[serde(deserialize_with = "deserialize_keybind")]
    pub move_tab_left: Vec<String>,
    #[serde(deserialize_with = "deserialize_keybind")]
    pub move_tab_right: Vec<String>,
    #[serde(deserialize_with = "deserialize_keybind")]
    pub toggle_split_orientation: Vec<String>,
    /// Give the panes of this tab equal sizes
    #[serde(deserialize_with = "deserialize_keybind")]
    pub equalize_splits: Vec<String>,
    /// Erase the scrollback of the focused pane, keeping the screen
    #[serde(deserialize_with = "deserialize_keybind")]
    pub clear_history: Vec<String>,
    /// Save the scrollback to a file and insert its path
    #[serde(deserialize_with = "deserialize_keybind")]
    pub history_file: Vec<String>,
    #[serde(deserialize_with = "deserialize_keybind")]
    pub detach_pane: Vec<String>,
    #[serde(deserialize_with = "deserialize_keybind")]
    pub join_tab_right: Vec<String>,
    #[serde(deserialize_with = "deserialize_keybind")]
    pub join_tab_down: Vec<String>,
}

/// A set of keys that applies after one of its prefix keys
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyTable {
    #[serde(deserialize_with = "deserialize_keybind")]
    pub enter: Vec<String>,
    /// Leave after one action
    pub once: bool,
    #[serde(flatten)]
    actions: toml::Table,
}

impl KeyTable {
    /// The keys of this table alone, without any default.
    pub fn keybinds(&self) -> Result<KeybindConfig> {
        let mut keys: toml::Table = KeybindConfig::default().entries().into_keys()
            .map(|action| (action, toml::Value::Array(Vec::new()))).collect();
        for (action, value) in &self.actions {
            // The display keys work without a table, to recover from a dark screen.
            anyhow::ensure!(keys.contains_key(action) && !action.starts_with("display_"), "unknown action {action:?}");
            keys.insert(action.clone(), value.clone());
        }
        Ok(toml::Value::Table(keys).try_into()?)
    }
}

/// `keybinds.clear_defaults` unbinds every action that its file does not
/// set, except the keys that recover the display.
fn clear_keybinds(layer: &mut toml::Value) {
    let Some(keys) = layer.get_mut("keybinds").and_then(toml::Value::as_table_mut) else { return };
    let Some(&toml::Value::Boolean(clear)) = keys.get("clear_defaults") else { return };
    keys.remove("clear_defaults");
    if !clear { return; }
    for action in KeybindConfig::default().entries().into_keys() {
        if !action.starts_with("display_") {
            keys.entry(action).or_insert(toml::Value::Array(Vec::new()));
        }
    }
}

/// Keybind deserializer: accepts string or array
fn deserialize_keybind<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{self, Visitor};

    struct KeybindVisitor;

    impl<'de> Visitor<'de> for KeybindVisitor {
        type Value = Vec<String>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a string or array of strings")
        }

        fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
        where
            E: de::Error,
        {
            Ok(vec![value.to_string()])
        }

        fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
        where
            A: de::SeqAccess<'de>,
        {
            let mut keys = Vec::new();
            while let Some(key) = seq.next_element::<String>()? {
                keys.push(key);
            }
            Ok(keys)
        }
    }

    deserializer.deserialize_any(KeybindVisitor)
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font: FontConfig::default(),
            paths: PathConfig::default(),
            keybinds: KeybindConfig::default(),
            appearance: AppearanceConfig::default(),
            colors: ColorsConfig::default(),
            terminal: TerminalConfig::default(),
            keyboard: KeyboardInputConfig::default(),
            mouse: MouseConfig::default(),
            touchpad: TouchpadConfig::default(),
            drm: DrmConfig::default(),
            display: DisplayOutputConfig::default(),
            notifications: NotificationConfig::default(),
            security: SecurityConfig::default(),
            key_tables: BTreeMap::new(),
        }
    }
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            main: String::new(),
            symbols: String::new(),
            cjk: String::new(),
            emoji: String::new(),
            size: None,
            render_mode: "grayscale".to_string(),
            lcd_filter: "default".to_string(), // Balanced five-tap filter
            lcd_weights: None,
            lcd_subpixel: "rgb".to_string(),  // For common panels
            lcd_gamma: LCD_DEFAULT_GAMMA,      // Thinner/tighter look (iTerm2-like)
            lcd_stem_darkening: 0.0,          // Disabled (sharpness priority)
            lcd_subpixel_positioning: true,   // 1/3px phase rendering (highest quality)
            lcd_hinting: "light".to_string(), // Natural curves, thin (recommended)
            lcd_contrast: LCD_DEFAULT_CONTRAST, // Contrast enhancement
            lcd_fringe_reduction: 0.1,        // Light fringe reduction
        }
    }
}

impl Default for PathConfig {
    fn default() -> Self {
        Self {
            // Use ~ to be expanded at runtime based on the logged-in user
            screenshot_dir: "~".to_string(),
            clipboard_file: String::new(),
        }
    }
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            background: "000000".to_string(),
            foreground: "ffffff".to_string(),
            cursor: "ffffff".to_string(),
            selection: "4d7aa8".to_string(),
            cursor_opacity: 0.5,
            inactive_pane_opacity: 1.0,
            scrollbar: true,
            scale: None,
        }
    }
}

impl AppearanceConfig {
    /// Parse hex color string (RGB or RRGGBB) to normalized RGB tuple (0.0-1.0)
    pub fn parse_hex_color(hex: &str) -> (f32, f32, f32) {
        crate::utils::color::parse_hex_color_to_f32(color_digits(hex))
    }

    /// Get background color as normalized RGB
    pub fn background_rgb(&self) -> (f32, f32, f32) {
        Self::parse_hex_color(&self.background)
    }

    /// Get foreground color as normalized RGB
    pub fn foreground_rgb(&self) -> (f32, f32, f32) {
        Self::parse_hex_color(&self.foreground)
    }

    /// Get cursor color as normalized RGB
    pub fn cursor_rgb(&self) -> (f32, f32, f32) {
        Self::parse_hex_color(&self.cursor)
    }

    /// Get selection color as normalized RGB
    pub fn selection_rgb(&self) -> (f32, f32, f32) {
        Self::parse_hex_color(&self.selection)
    }
}

/// Modern color scheme defaults (inspired by One Dark / Catppuccin)
/// Muted, pleasant colors that are easy on the eyes
impl Default for ColorsConfig {
    fn default() -> Self {
        Self {
            // Normal colors (muted)
            black: "282c34".to_string(),   // Soft black
            red: "e06c75".to_string(),     // Muted red
            green: "98c379".to_string(),   // Soft green
            yellow: "e5c07b".to_string(),  // Warm yellow
            blue: "61afef".to_string(),    // Soft blue
            magenta: "c678dd".to_string(), // Soft purple
            cyan: "56b6c2".to_string(),    // Soft cyan
            white: "abb2bf".to_string(),   // Light gray

            // Bright colors (slightly more vibrant)
            bright_black: "5c6370".to_string(),   // Gray
            bright_red: "e06c75".to_string(),     // Same red (already vibrant)
            bright_green: "98c379".to_string(),   // Same green
            bright_yellow: "e5c07b".to_string(),  // Same yellow
            bright_blue: "61afef".to_string(),    // Same blue
            bright_magenta: "c678dd".to_string(), // Same magenta
            bright_cyan: "56b6c2".to_string(),    // Same cyan
            bright_white: "ffffff".to_string(),   // Pure white
        }
    }
}

// Preserve the existing RGB prefix when a longer color includes alpha.
fn color_digits(hex: &str) -> &str {
    let digits = hex.trim_start_matches('#');
    digits.get(..6).unwrap_or(digits)
}

impl ColorsConfig {
    /// Parse hex color string to [f32; 4] RGBA
    fn parse_color(hex: &str) -> [f32; 4] {
        crate::utils::color::parse_hex_color_to_rgba(color_digits(hex))
    }

    /// Get ANSI 16 colors as array of [f32; 4] for shader use
    pub fn to_palette(&self) -> [[f32; 4]; 16] {
        [
            Self::parse_color(&self.black),
            Self::parse_color(&self.red),
            Self::parse_color(&self.green),
            Self::parse_color(&self.yellow),
            Self::parse_color(&self.blue),
            Self::parse_color(&self.magenta),
            Self::parse_color(&self.cyan),
            Self::parse_color(&self.white),
            Self::parse_color(&self.bright_black),
            Self::parse_color(&self.bright_red),
            Self::parse_color(&self.bright_green),
            Self::parse_color(&self.bright_yellow),
            Self::parse_color(&self.bright_blue),
            Self::parse_color(&self.bright_magenta),
            Self::parse_color(&self.bright_cyan),
            Self::parse_color(&self.bright_white),
        ]
    }
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            scrollback_lines: 10000,
            smooth_scroll: true,
            inherit_cwd: false,
            scroll_on_input: true,
            confirm_multiline_paste: false,
            confirm_close_tab: false,
            bell: "visual".to_string(),
            term_env: "xterm-256color".to_string(),
            ime: false,
            // Empty by default - uncomment in config for CJK/IME users
            ime_disabled_apps: vec![],
        }
    }
}

/// Notification settings
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationConfig {
    /// Enable notification system (OSC 9/99/777). Default: true
    pub enabled: bool,
    /// When to report that a long command finished (OSC 133). Default: never
    pub command_finish: CommandFinish,
    /// Seconds a command must run to be reported. Default: 5
    pub command_finish_after: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandFinish {
    #[default]
    Never,
    /// Only for panes without keyboard focus or while another console is shown
    Unfocused,
    Always,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self { enabled: true, command_finish: CommandFinish::Never, command_finish_after: 5 }
    }
}

/// Security settings
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SecurityConfig {
    /// Allow Kitty file, temporary file and shared memory transfers as the login user.
    /// Disable to limit transfers to direct data and private staged files.
    pub allow_kitty_remote: bool,
    /// Allow OSC 52 reads without a Ctrl+V keypress in the requesting pane.
    pub allow_clipboard_read: bool,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            allow_kitty_remote: true,
            allow_clipboard_read: false,
        }
    }
}

impl Default for KeybindConfig {
    fn default() -> Self {
        Self::default_preset()
    }
}

impl KeybindConfig {
    /// Default pane/tab keybinds (shared across all presets)
    fn default_pane_keybinds() -> PaneTabKeybinds {
        PaneTabKeybinds {
            split_right: vec!["ctrl+shift+enter".to_string()],
            split_down: vec!["ctrl+shift+d".to_string()],
            close_pane: vec!["ctrl+shift+w".to_string()],
            pane_left: vec!["ctrl+shift+left".to_string()],
            pane_right: vec!["ctrl+shift+right".to_string()],
            pane_up: vec!["ctrl+shift+up".to_string()],
            pane_down: vec!["ctrl+shift+down".to_string()],
            swap_pane: vec!["ctrl+shift+p".to_string()],
            swap_left: Vec::new(),
            swap_right: Vec::new(),
            swap_up: Vec::new(),
            swap_down: Vec::new(),
            resize_left: vec!["ctrl+shift+alt+left".to_string()],
            resize_right: vec!["ctrl+shift+alt+right".to_string()],
            resize_up: vec!["ctrl+shift+alt+up".to_string()],
            resize_down: vec!["ctrl+shift+alt+down".to_string()],
            zoom_pane: vec!["ctrl+shift+z".to_string()],
            new_tab: vec!["ctrl+shift+t".to_string()],
            close_tab: vec!["ctrl+shift+q".to_string()],
            next_tab: vec!["ctrl+pagedown".to_string()],
            prev_tab: vec!["ctrl+pageup".to_string()],
        }
    }

    /// Vim preset pane navigation (hjkl)
    fn vim_pane_keybinds() -> PaneTabKeybinds {
        let mut kb = Self::default_pane_keybinds();
        kb.pane_left = vec!["ctrl+shift+h".to_string(), "ctrl+shift+left".to_string()];
        kb.pane_right = vec!["ctrl+shift+l".to_string(), "ctrl+shift+right".to_string()];
        kb.pane_up = vec!["ctrl+shift+k".to_string(), "ctrl+shift+up".to_string()];
        kb.pane_down = vec!["ctrl+shift+j".to_string(), "ctrl+shift+down".to_string()];
        kb.resize_left = vec!["ctrl+shift+alt+h".to_string(), "ctrl+shift+alt+left".to_string()];
        kb.resize_right = vec!["ctrl+shift+alt+l".to_string(), "ctrl+shift+alt+right".to_string()];
        kb.resize_up = vec!["ctrl+shift+alt+k".to_string(), "ctrl+shift+alt+up".to_string()];
        kb.resize_down = vec!["ctrl+shift+alt+j".to_string(), "ctrl+shift+alt+down".to_string()];
        // Vim preset uses Ctrl+Shift+D for scroll down, so use Ctrl+Shift+Backslash for split down
        kb.split_down = vec!["ctrl+shift+\\".to_string()];
        kb
    }

    /// Default preset (standard terminal keybindings)
    pub fn default_preset() -> Self {
        let pane = Self::default_pane_keybinds();
        Self {
            copy: vec!["ctrl+shift+c".to_string()],
            copy_last_output: Vec::new(),
            copy_url: Vec::new(),
            copy_path: Vec::new(),
            hints: vec!["ctrl+shift+o".to_string()],
            paste: vec!["ctrl+shift+v".to_string()],
            paste_single_line: Vec::new(),
            display_next: vec!["ctrl+alt+shift+p".into()],
            display_restore: vec!["ctrl+alt+shift+r".into()],
            display_safe: vec!["ctrl+alt+shift+s".into()],
            screenshot: vec!["ctrl+shift+s".to_string(), "printscreen".to_string()],
            search: vec!["ctrl+shift+f".to_string()],
            copy_mode: vec!["ctrl+shift+space".to_string()],
            font_increase: vec!["ctrl+=".to_string(), "ctrl+shift+=".to_string()],
            font_decrease: vec!["ctrl+minus".to_string(), "ctrl+shift+minus".to_string()],
            font_reset: vec!["ctrl+0".to_string()],
            previous_prompt: Vec::new(),
            next_prompt: Vec::new(),
            scroll_up: vec!["shift+pageup".to_string()],
            scroll_down: vec!["shift+pagedown".to_string()],
            select_left: vec!["shift+left".to_string()],
            select_right: vec!["shift+right".to_string()],
            select_up: vec!["shift+up".to_string()],
            select_down: vec!["shift+down".to_string()],
            select_home: vec!["shift+home".to_string()],
            select_end: vec!["shift+end".to_string()],
            ime_toggle: vec!["ctrl+shift+j".to_string()],
            reset_terminal: vec!["ctrl+shift+escape".to_string()],
            notification_panel: vec!["ctrl+shift+n".to_string()],
            notification_mute: vec!["ctrl+shift+m".to_string()],
            split_right: pane.split_right,
            split_down: pane.split_down,
            close_pane: pane.close_pane,
            pane_left: pane.pane_left,
            pane_right: pane.pane_right,
            pane_up: pane.pane_up,
            pane_down: pane.pane_down,
            swap_pane: pane.swap_pane,
            swap_left: pane.swap_left,
            swap_right: pane.swap_right,
            swap_up: pane.swap_up,
            swap_down: pane.swap_down,
            resize_left: pane.resize_left,
            resize_right: pane.resize_right,
            resize_up: pane.resize_up,
            resize_down: pane.resize_down,
            zoom_pane: pane.zoom_pane,
            new_tab: pane.new_tab,
            close_tab: pane.close_tab,
            next_tab: pane.next_tab,
            prev_tab: pane.prev_tab,
            select_tab: (1..10).map(|n| format!("alt+{n}")).collect(),
            rename_tab: vec!["ctrl+shift+alt+t".to_string()],
            toggle_last_tab: Vec::new(),
            toggle_last_pane: Vec::new(),
            move_tab_left: Vec::new(),
            move_tab_right: Vec::new(),
            toggle_split_orientation: Vec::new(),
            equalize_splits: Vec::new(),
            clear_history: Vec::new(),
            history_file: Vec::new(),
            detach_pane: Vec::new(),
            join_tab_right: Vec::new(),
            join_tab_down: Vec::new(),
        }
    }

    /// Emacs preset (Emacs-like scroll)
    pub fn emacs_preset() -> Self {
        let mut pane = Self::default_pane_keybinds();
        // Default close_pane (ctrl+shift+w) conflicts with Emacs copy
        pane.close_pane = vec!["alt+shift+w".to_string()];
        Self {
            copy: vec!["ctrl+shift+w".to_string()],
            copy_last_output: Vec::new(),
            copy_url: Vec::new(),
            copy_path: Vec::new(),
            hints: vec!["ctrl+shift+o".to_string()],
            paste: vec!["ctrl+shift+y".to_string()],
            paste_single_line: Vec::new(),
            display_next: vec!["ctrl+alt+shift+p".into()],
            display_restore: vec!["ctrl+alt+shift+r".into()],
            display_safe: vec!["ctrl+alt+shift+s".into()],
            screenshot: vec!["printscreen".to_string()],
            search: vec!["ctrl+shift+s".to_string()],
            copy_mode: vec!["ctrl+shift+m".to_string()],
            font_increase: vec!["ctrl+=".to_string(), "ctrl+shift+=".to_string()],
            font_decrease: vec!["ctrl+minus".to_string(), "ctrl+shift+minus".to_string()],
            font_reset: vec!["ctrl+0".to_string()],
            previous_prompt: Vec::new(),
            next_prompt: Vec::new(),
            scroll_up: vec!["alt+shift+v".to_string()],
            scroll_down: vec!["alt+shift+n".to_string()],
            select_left: vec!["shift+left".to_string()],
            select_right: vec!["shift+right".to_string()],
            select_up: vec!["shift+up".to_string()],
            select_down: vec!["shift+down".to_string()],
            select_home: vec!["shift+home".to_string()],
            select_end: vec!["shift+end".to_string()],
            ime_toggle: vec!["ctrl+shift+j".to_string()],
            reset_terminal: vec!["ctrl+shift+escape".to_string()],
            notification_panel: vec!["ctrl+shift+n".to_string()],
            notification_mute: vec!["alt+shift+m".to_string()],
            split_right: pane.split_right,
            split_down: pane.split_down,
            close_pane: pane.close_pane,
            pane_left: pane.pane_left,
            pane_right: pane.pane_right,
            pane_up: pane.pane_up,
            pane_down: pane.pane_down,
            swap_pane: pane.swap_pane,
            swap_left: pane.swap_left,
            swap_right: pane.swap_right,
            swap_up: pane.swap_up,
            swap_down: pane.swap_down,
            resize_left: pane.resize_left,
            resize_right: pane.resize_right,
            resize_up: pane.resize_up,
            resize_down: pane.resize_down,
            zoom_pane: pane.zoom_pane,
            new_tab: pane.new_tab,
            close_tab: pane.close_tab,
            next_tab: pane.next_tab,
            prev_tab: pane.prev_tab,
            select_tab: Vec::new(),
            rename_tab: vec!["ctrl+shift+alt+t".to_string()],
            toggle_last_tab: Vec::new(),
            toggle_last_pane: Vec::new(),
            move_tab_left: Vec::new(),
            move_tab_right: Vec::new(),
            toggle_split_orientation: Vec::new(),
            equalize_splits: Vec::new(),
            clear_history: Vec::new(),
            history_file: Vec::new(),
            detach_pane: Vec::new(),
            join_tab_right: Vec::new(),
            join_tab_down: Vec::new(),
        }
    }

    /// Vim preset (Vim-like scroll + hjkl pane navigation)
    pub fn vim_preset() -> Self {
        let pane = Self::vim_pane_keybinds();
        Self {
            copy: vec!["ctrl+shift+c".to_string()],
            copy_last_output: Vec::new(),
            copy_url: Vec::new(),
            copy_path: Vec::new(),
            hints: vec!["ctrl+shift+o".to_string()],
            paste: vec!["ctrl+shift+v".to_string()],
            paste_single_line: Vec::new(),
            display_next: vec!["ctrl+alt+shift+p".into()],
            display_restore: vec!["ctrl+alt+shift+r".into()],
            display_safe: vec!["ctrl+alt+shift+s".into()],
            screenshot: vec!["ctrl+shift+s".to_string(), "printscreen".to_string()],
            search: vec!["ctrl+shift+f".to_string()],
            copy_mode: vec!["ctrl+shift+space".to_string()],
            font_increase: vec!["ctrl+=".to_string(), "ctrl+shift+=".to_string()],
            font_decrease: vec!["ctrl+minus".to_string(), "ctrl+shift+minus".to_string()],
            font_reset: vec!["ctrl+0".to_string()],
            previous_prompt: Vec::new(),
            next_prompt: Vec::new(),
            scroll_up: vec!["ctrl+shift+u".to_string()],
            scroll_down: vec!["ctrl+shift+d".to_string()],
            select_left: vec!["shift+left".to_string()],
            select_right: vec!["shift+right".to_string()],
            select_up: vec!["shift+up".to_string()],
            select_down: vec!["shift+down".to_string()],
            select_home: vec!["shift+home".to_string()],
            select_end: vec!["shift+end".to_string()],
            ime_toggle: vec!["ctrl+shift+i".to_string()],
            reset_terminal: vec!["ctrl+shift+escape".to_string()],
            notification_panel: vec!["ctrl+shift+n".to_string()],
            notification_mute: vec!["ctrl+shift+m".to_string()],
            split_right: pane.split_right,
            split_down: pane.split_down,
            close_pane: pane.close_pane,
            pane_left: pane.pane_left,
            pane_right: pane.pane_right,
            pane_up: pane.pane_up,
            pane_down: pane.pane_down,
            swap_pane: pane.swap_pane,
            swap_left: pane.swap_left,
            swap_right: pane.swap_right,
            swap_up: pane.swap_up,
            swap_down: pane.swap_down,
            resize_left: pane.resize_left,
            resize_right: pane.resize_right,
            resize_up: pane.resize_up,
            resize_down: pane.resize_down,
            zoom_pane: pane.zoom_pane,
            new_tab: pane.new_tab,
            close_tab: pane.close_tab,
            next_tab: pane.next_tab,
            prev_tab: pane.prev_tab,
            select_tab: (1..10).map(|n| format!("alt+{n}")).collect(),
            rename_tab: vec!["ctrl+shift+alt+t".to_string()],
            toggle_last_tab: Vec::new(),
            toggle_last_pane: Vec::new(),
            move_tab_left: Vec::new(),
            move_tab_right: Vec::new(),
            toggle_split_orientation: Vec::new(),
            equalize_splits: Vec::new(),
            clear_history: Vec::new(),
            history_file: Vec::new(),
            detach_pane: Vec::new(),
            join_tab_right: Vec::new(),
            join_tab_down: Vec::new(),
        }
    }
}

/// Internal helper for pane/tab keybind defaults
struct PaneTabKeybinds {
    split_right: Vec<String>,
    split_down: Vec<String>,
    close_pane: Vec<String>,
    pane_left: Vec<String>,
    pane_right: Vec<String>,
    pane_up: Vec<String>,
    pane_down: Vec<String>,
    swap_pane: Vec<String>,
    swap_left: Vec<String>,
    swap_right: Vec<String>,
    swap_up: Vec<String>,
    swap_down: Vec<String>,
    resize_left: Vec<String>,
    resize_right: Vec<String>,
    resize_up: Vec<String>,
    resize_down: Vec<String>,
    zoom_pane: Vec<String>,
    new_tab: Vec<String>,
    close_tab: Vec<String>,
    next_tab: Vec<String>,
    prev_tab: Vec<String>,
}

/// Merge `overlay` into `base` as a TOML value tree.
///
/// Tables are merged recursively, so that keys present only in `base` are
/// preserved while keys present in `overlay` override (or add to) `base`.
/// Any non-table slot — scalars, arrays, and missing-vs-present options —
/// is replaced wholesale by the overlay value (no array append, no scalar mix).
fn merge_value(base: &mut toml::Value, overlay: toml::Value) {
    use toml::Value;
    match (base, overlay) {
        (Value::Table(b), Value::Table(o)) => {
            for (k, v) in o {
                match b.get_mut(&k) {
                    Some(existing) => merge_value(existing, v),
                    None => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (slot, overlay_val) => {
            *slot = overlay_val;
        }
    }
}

/// Read a TOML file from disk and parse it into a generic `toml::Value`.
///
/// Returned as `toml::Value` (not `Config`) so the caller can feed it into
/// [`merge_value`] before coercing the merged tree back into [`Config`] —
/// this preserves field-level missing-vs-present semantics across layers.
fn parse_layer(path: &std::path::Path) -> Result<toml::Value> {
    use std::io::Read;
    use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};

    // Reload runs on the display thread. Opening a FIFO can block before fstat.
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    let meta = file.metadata()?;
    // BCON_CONFIG=/dev/null selects built-in defaults, including via symlink.
    if meta.file_type().is_char_device() && meta.rdev() == libc::makedev(1, 3) {
        return Ok(toml::Value::Table(Default::default()));
    }
    anyhow::ensure!(meta.is_file(), "expected a regular configuration file or /dev/null");
    let mut content = String::new();
    file.read_to_string(&mut content)?;
    let mut layer = toml::from_str(&content)?;
    clear_keybinds(&mut layer);
    Ok(layer)
}

/// Where `Config::write_config_with_preset` should write the generated file.
///
/// Decoupled from the preset list (`vim`/`emacs`/`jp`) so that the caller
/// must declare the destination explicitly and cannot accidentally route a
/// `sudo bcon --init-config=vim` invocation to `/root/.config/bcon/`. The
/// previous string-based dispatch silently routed by `dirs::config_dir()`
/// of the calling user, which produced the root-shadow trap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteTarget {
    /// User config: `dirs::config_dir().join("bcon/config.toml")`.
    User,
    /// System config: `/etc/bcon/config.toml`.
    System,
    /// An explicit absolute path (debug / test / unusual deployments).
    Path(std::path::PathBuf),
}

/// Expand a leading `~/` to the current user's home directory.
///
/// Anything else (including bare `~` without a slash) is returned as-is.
fn expand_tilde(s: &str) -> std::path::PathBuf {
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    std::path::PathBuf::from(s)
}

/// Parse the value of `--init-config[=ARG]` into a `(target, presets)` pair.
///
/// `arg` is the raw text after `=` (or the empty string for the bare
/// `--init-config` form). The first comma-separated token is interpreted
/// as a destination target if and only if it is exactly `"system"`,
/// exactly `"user"`, or starts with `/` (absolute path) or `~/` (home
/// expansion). All remaining tokens are treated as preset names
/// (`default`, `vim`, `emacs`, `japanese`/`jp`). When the first token is
/// not a target token, the destination defaults to `User` so that the
/// legacy form `--init-config=vim,jp` keeps writing to
/// `~/.config/bcon/config.toml`.
/// Preset names accepted by `--init-config`
pub const INIT_PRESETS: &[&str] = &["default", "vim", "emacs", "japanese", "jp"];

pub fn parse_init_config_arg(arg: &str) -> (WriteTarget, Vec<String>) {
    let tokens: Vec<&str> = arg
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();

    let (target, preset_tokens): (WriteTarget, &[&str]) = match tokens.first() {
        Some(&"system") => (WriteTarget::System, &tokens[1..]),
        Some(&"user") => (WriteTarget::User, &tokens[1..]),
        Some(t) if t.starts_with('/') || t.starts_with("~/") => {
            (WriteTarget::Path(expand_tilde(t)), &tokens[1..])
        }
        _ => (WriteTarget::User, &tokens[..]),
    };

    let presets = preset_tokens.iter().map(|s| s.to_string()).collect();
    (target, presets)
}

impl Config {
    /// Font size in pixels for a display mode of the given size.
    ///
    /// Without a configured size or scale, text grows with the shorter side
    /// beyond 1440 pixels: 24 on 4K, 32 on 5K. Steps of two match the zoom keys.
    pub fn font_size(&self, width: u32, height: u32) -> u32 {
        if self.font.size.is_none() && self.appearance.scale.is_none() {
            let size = (width.min(height) / 180 * 2) as f32;
            return size.clamp(DEFAULT_FONT_SIZE, MAX_FONT_SIZE) as u32;
        }
        let scale = self.appearance.scale.unwrap_or(1.0).clamp(MIN_DISPLAY_SCALE, MAX_DISPLAY_SCALE);
        let size = self.font.size.unwrap_or(DEFAULT_FONT_SIZE) * scale;
        if size.is_finite() {
            size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE) as u32
        } else {
            DEFAULT_FONT_SIZE as u32
        }
    }

    /// System-wide config path
    const SYSTEM_CONFIG_PATH: &'static str = "/etc/bcon/config.toml";

    /// Load configuration file
    ///
    /// Get the path that would be used for loading config
    /// Returns None if using built-in defaults
    pub fn config_path() -> Option<std::path::PathBuf> {
        // 1. BCON_CONFIG environment variable
        if let Ok(path) = std::env::var("BCON_CONFIG") {
            let p = std::path::Path::new(&path);
            if p.exists() {
                return Some(p.to_path_buf());
            }
        }

        // 2. User config: ~/.config/bcon/config.toml
        if let Some(config_dir) = dirs::config_dir() {
            let config_path = config_dir.join("bcon").join("config.toml");
            if config_path.exists() {
                return Some(config_path);
            }
        }

        // 3. System config: /etc/bcon/config.toml
        let system_config = std::path::Path::new(Self::SYSTEM_CONFIG_PATH);
        if system_config.exists() {
            return Some(system_config.to_path_buf());
        }

        None
    }

    /// Load configuration using the layered XDG model.
    ///
    /// Resolution order:
    /// 1. `BCON_CONFIG` environment variable, if set and the file exists,
    ///    is loaded as a single-file bypass (no merge with other layers).
    ///    Intended for debugging and testing — the override is exclusive.
    /// 2. Otherwise the layered merge applies: built-in defaults are
    ///    overlaid first by `/etc/bcon/config.toml` (site default,
    ///    typically installed by the package manager) and then by
    ///    `~/.config/bcon/config.toml` (per-user override). Tables merge
    ///    recursively; scalars and arrays are replaced wholesale by the
    ///    later layer. See [`Config::load_layers`] for the
    ///    pure form used by tests.
    pub fn load() -> Self {
        let (cfg, diagnostics) = Self::load_checked(true);
        diagnostics.log();
        cfg
    }

    pub fn reload() -> Result<(Self, usize), ()> {
        let (cfg, diagnostics) = Self::load_checked(false);
        diagnostics.log();
        if diagnostics.errors.is_empty() {
            Ok((cfg, diagnostics.warnings.len()))
        } else {
            Err(())
        }
    }

    fn load_checked(fallback_on_override_error: bool) -> (Self, Diagnostics) {
        let mut diagnostics = Diagnostics::default();
        if let Some(p) = std::env::var_os("BCON_CONFIG") {
            let path = PathBuf::from(p);
            match parse_layer(&path).and_then(|value| {
                let cfg = value.clone().try_into::<Config>()?;
                diagnostics.check_fields(&path, &value, &cfg);
                Ok(cfg)
            }) {
                Ok(cfg) => {
                    info!("BCON_CONFIG override (bypassing layered merge): {}", path.display());
                    return diagnostics.finish(cfg);
                }
                Err(e) => {
                    diagnostics.errors.push(format!("BCON_CONFIG {}: {e:#}", path.display()));
                    if !fallback_on_override_error {
                        return diagnostics.finish(Self::default());
                    }
                }
            }
        }

        let user_path = dirs::config_dir().map(|d| d.join("bcon").join("config.toml"));
        Self::load_layers(
            std::path::Path::new(Self::SYSTEM_CONFIG_PATH),
            user_path.as_deref(),
            diagnostics,
        )
    }

    #[cfg(test)]
    fn load_layered_from_paths(system: &std::path::Path, user: Option<&std::path::Path>) -> Self {
        Self::load_layers(system, user, Diagnostics::default()).0
    }

    // Keep valid lower layers on startup, but never grant additional access
    // because a configured layer failed. Reject a failed reload as a whole.
    fn load_layers(
        system: &std::path::Path,
        user: Option<&std::path::Path>,
        mut diagnostics: Diagnostics,
    ) -> (Self, Diagnostics) {
        let mut result = Self::default();
        let mut merged = toml::Value::try_from(&result)
            .expect("Config::default must serialize cleanly");
        for path in Some(system).into_iter().chain(user) {
            if matches!(path.try_exists(), Ok(false)) { continue; }
            let layer = parse_layer(path).and_then(|value| {
                let mut candidate = merged.clone();
                merge_value(&mut candidate, value.clone());
                let config = candidate.clone().try_into::<Config>()?;
                diagnostics.check_fields(path, &value, &config);
                Ok((candidate, config))
            });
            match layer {
                Ok((value, config)) => { merged = value; result = config; }
                Err(e) => diagnostics.errors.push(format!("{}: {e:#}", path.display())),
            }
        }
        diagnostics.finish(result)
    }

    /// Serialize `Config::default()` to a TOML string suitable for installation
    /// at `/etc/bcon/config.toml` by package distributors.
    ///
    /// Maintainers should use this output as the byte-identical content of
    /// the package-shipped site-default config so that the runtime merge
    /// floor (`Config::default()`) and the distributed template never drift.
    /// CI in distribution repositories should assert
    /// `Config::default_template()` round-trips through `toml::from_str`
    /// back into the committed template file.
    pub fn default_template() -> String {
        toml::to_string_pretty(&Self::default())
            .expect("Config::default must serialize")
    }

    /// Write a config template to disk for the given target and preset list.
    ///
    /// `target` decides where the file is written (`User` =
    /// `~/.config/bcon/config.toml`, `System` = `/etc/bcon/config.toml`,
    /// or an explicit `Path`). `presets` are the keybind/font preset
    /// names (`default`, `vim`, `emacs`, `japanese`/`jp`). The target is
    /// no longer mixed into the preset list; callers obtain a parsed
    /// `WriteTarget` via `parse_init_config_arg`.
    pub fn write_config_with_preset(
        target: &WriteTarget,
        presets: &[&str],
        overwrite: bool,
    ) -> Result<PathBuf> {
        let config_path = match target {
            WriteTarget::System => {
                let system_dir = std::path::Path::new("/etc/bcon");
                std::fs::create_dir_all(system_dir)?;
                system_dir.join("config.toml")
            }
            WriteTarget::User => {
                if nix::unistd::Uid::effective().is_root()
                    && std::env::var("SUDO_UID").is_ok_and(|uid| uid != "0") {
                    anyhow::bail!("Run --init-config=user without sudo to keep user ownership");
                }
                let config_dir = dirs::config_dir()
                    .ok_or_else(|| anyhow::anyhow!("Config directory not found"))?;
                let bcon_dir = config_dir.join("bcon");
                std::fs::create_dir_all(&bcon_dir)?;
                bcon_dir.join("config.toml")
            }
            WriteTarget::Path(p) => {
                if let Some(parent) = p.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                p.clone()
            }
        };

        let mut keybinds = KeybindConfig::default_preset();
        let mut include_japanese = false;

        for p in presets {
            match *p {
                "japanese" | "jp" => {
                    include_japanese = true;
                }
                "emacs" => {
                    keybinds = KeybindConfig::emacs_preset();
                }
                "vim" => {
                    keybinds = KeybindConfig::vim_preset();
                }
                _ => {
                    // "default" or unknown - use default keybinds
                }
            }
        }

        let preset_name = if presets.is_empty() {
            "default".to_string()
        } else {
            presets.join(" + ")
        };

        let config_path_display = match target {
            WriteTarget::System => "/etc/bcon/config.toml".to_string(),
            WriteTarget::User => "~/.config/bcon/config.toml".to_string(),
            WriteTarget::Path(p) => p.display().to_string(),
        };

        // Serialize only keybinds (font settings use system defaults)
        let keybinds_toml = toml::to_string_pretty(&keybinds)?;

        // Build font section with auto-detected font names via fontconfig
        // Detected fonts are active, undetected ones are commented out with hints
        let font_section = {
            let finder = crate::font::fontconfig::FontFinder::new().ok();
            let mut lines = vec!["[font]".to_string()];

            // Main monospace font
            match finder.as_ref().and_then(|f| f.find_monospace()) {
                Some(m) => lines.push(format!("main = {}", toml::Value::String(m.family))),
                None => lines.push("# main = \"\"                    # Monospace font name or path (e.g. \"FiraCode\")".to_string()),
            }

            // Symbols / Nerd Font
            let nerd_font = finder
                .as_ref()
                .and_then(|f| f.find_nerd_font())
                .map(|m| m.family)
                .or_else(detect_nerd_font_path);
            match nerd_font {
                Some(name) => lines.push(format!("symbols = {}", toml::Value::String(name))),
                None => lines.push("# symbols = \"\"                 # Nerd Font for icons (e.g. \"Hack Nerd Font\")".to_string()),
            }

            // CJK font
            match finder.as_ref().and_then(|f| f.find_cjk()) {
                Some(m) => lines.push(format!("cjk = {}", toml::Value::String(m.family))),
                None => lines.push("# cjk = \"\"                     # CJK font for Japanese/Chinese/Korean (e.g. \"Noto Sans CJK JP\")".to_string()),
            }

            // Emoji font
            match finder.as_ref().and_then(|f| f.find_emoji()) {
                Some(m) => lines.push(format!("emoji = {}", toml::Value::String(m.family))),
                None => lines.push("# emoji = \"\"                   # Color emoji font (e.g. \"Noto Color Emoji\")".to_string()),
            }

            lines.join("\n") + "\n"
        };

        // Japanese/CJK terminal settings
        let terminal_section = if include_japanese {
            "[terminal]\nime = true"
        } else {
            "# [terminal]"
        };

        let config_path_display = config_path_display.replace(['\n', '\r'], " ");
        let preset_name = preset_name.replace(['\n', '\r'], " ");
        let template = format!(
            r#"# bcon configuration file
# Config path: {config_path_display}
# Keybind preset: {preset_name}
#
# Detected fonts are listed below. Edit their values in the font section.
# You can specify fonts by family name (e.g. "FiraCode") or file path.

[keybinds]
# Hold display shortcuts for two seconds. Set a binding to [] to disable it.
{keybinds_toml}
{font_section}
# =============================================================================
# Font Configuration (Optional)
# =============================================================================
# By default, bcon automatically finds fonts via fontconfig.
# Edit the font names above or uncomment missing entries there.
#
# You can specify fonts by family name OR file path:
#   main = "FiraCode"                    # by name (resolved via fontconfig)
#   main = "/usr/share/fonts/.../X.ttf"  # by path (direct)
#
# Recommended monospace fonts:
#   1. FiraCode - ligature support, great for coding
#   2. JetBrains Mono - designed for developers
#   3. Hack - clean and readable
#   4. DejaVu Sans Mono - widely available
#
# size = 16.0              # Default: 16 up to 1440p, larger above (24 on 4K)
#
# Install on Ubuntu/Debian:
#   sudo apt install fonts-firacode fonts-noto-color-emoji fonts-noto-cjk

# =============================================================================
# Text rendering
# =============================================================================
# Grayscale avoids colored edges on scaled or rotated displays.
# These are the built-in defaults - only uncomment if you need to change them.
#
# render_mode = "grayscale"     # Use "lcd" for LCD subpixel rendering
# lcd_filter = "default"        # Balanced five-tap filter, or "light" for a sharper three-tap filter
# lcd_subpixel = "rgb"          # Adjust to match your panel
# lcd_gamma = 1.15              # Thinner/tighter appearance (1.0-1.25)
# lcd_stem_darkening = 0.0      # Disabled recommended (for sharpness)
# lcd_contrast = 1.15           # Contrast boost
# lcd_fringe_reduction = 0.1    # Light fringe reduction
# lcd_subpixel_positioning = true  # 1/3px precision (highest quality)
# lcd_hinting = "light"         # Natural curves (recommended)
#
# Troubleshooting:
#   Color fringe in LCD mode -> Check lcd_subpixel or use grayscale
#   Blurry text          -> lcd_gamma = 1.2
#   Text too thick       -> lcd_gamma = 1.15
#   Vertical monitor in LCD mode -> lcd_subpixel = "vrgb" or "vbgr"

# =============================================================================
# Appearance (Optional)
# =============================================================================
# [appearance]
# background = "000000"
# foreground = "ffffff"
# cursor = "ffffff"
# selection = "4d7aa8"
# scale = 1.0               # Multiplies font.size (16 if unset). Turns off the automatic size

# =============================================================================
# Color Scheme (Optional - ANSI 16 colors)
# =============================================================================
# Default: One Dark inspired (modern, muted colors)
#
# [colors]
# black = "282c34"
# red = "e06c75"
# green = "98c379"
# yellow = "e5c07b"
# blue = "61afef"
# magenta = "c678dd"
# cyan = "56b6c2"
# white = "abb2bf"
# bright_black = "5c6370"
# bright_red = "e06c75"
# bright_green = "98c379"
# bright_yellow = "e5c07b"
# bright_blue = "61afef"
# bright_magenta = "c678dd"
# bright_cyan = "56b6c2"
# bright_white = "ffffff"
#
# Popular color schemes:
#
# --- Dracula ---
# black = "21222c", red = "ff5555", green = "50fa7b", yellow = "f1fa8c"
# blue = "bd93f9", magenta = "ff79c6", cyan = "8be9fd", white = "f8f8f2"
# bright_black = "6272a4", bright_red = "ff6e6e", bright_green = "69ff94"
# bright_yellow = "ffffa5", bright_blue = "d6acff", bright_magenta = "ff92df"
# bright_cyan = "a4ffff", bright_white = "ffffff"
#
# --- Nord ---
# black = "3b4252", red = "bf616a", green = "a3be8c", yellow = "ebcb8b"
# blue = "81a1c1", magenta = "b48ead", cyan = "88c0d0", white = "e5e9f0"
# bright_black = "4c566a", bright_red = "bf616a", bright_green = "a3be8c"
# bright_yellow = "ebcb8b", bright_blue = "81a1c1", bright_magenta = "b48ead"
# bright_cyan = "8fbcbb", bright_white = "eceff4"
#
# --- Gruvbox Dark ---
# black = "282828", red = "cc241d", green = "98971a", yellow = "d79921"
# blue = "458588", magenta = "b16286", cyan = "689d6a", white = "a89984"
# bright_black = "928374", bright_red = "fb4934", bright_green = "b8bb26"
# bright_yellow = "fabd2f", bright_blue = "83a598", bright_magenta = "d3869b"
# bright_cyan = "8ec07c", bright_white = "ebdbb2"

# =============================================================================
# Terminal Settings (Optional)
# =============================================================================
{terminal_section}
# scrollback_lines = 10000
# smooth_scroll = true      # Animate half-page scrolling through history
# inherit_cwd = false
# confirm_close_tab = false

# =============================================================================
# Keyboard Settings (Optional)
# =============================================================================
# [keyboard]
# repeat_delay = 400        # Key repeat delay in milliseconds
# repeat_rate = 30          # Key repeat interval in ms, 0 disables repeat
# numlock = true            # Num Lock at startup. Unset keeps the console's state
# xkb_layout = "us"         # XKB keyboard layout (e.g., "us", "jp", "de")
# xkb_variant = ""          # XKB layout variant (e.g., "dvorak", "nodeadkeys")
# xkb_options = ""          # XKB options (e.g., "ctrl:nocaps", "compose:ralt")

# =============================================================================
# Mouse Settings (Optional)
# =============================================================================
# [mouse]
# speed = 1.0                # Cursor speed multiplier (default: 1.0)
#                            # Recommended: 1.5-2.0 for 4K displays
# tap_to_click = true        # Enable tap-to-click on touchpads
# natural_scroll = false     # Reverse two-finger scrolling on touchpads
# wheel_natural_scroll = false # Reverse the mouse wheel
# kinetic_scroll = true      # Coast through history after a touchpad flick
# disable_while_typing = true # Disable touchpad while typing
# hide_after_ms = 0          # Hide an idle pointer after N ms, 0 disables
# The rest applies to mice, trackpoints and trackballs. Unset options keep the device default.
# accel_speed = 0.0          # Pointer acceleration, -1.0 (slowest) to 1.0 (fastest)
# accel_profile = "adaptive" # "flat" moves the same distance at any speed
# left_handed = false        # Swap the left and right buttons
# middle_emulation = false   # Left and right together act as the middle button
# scroll_factor = 1.0        # Scrolling distance, 2.0 doubles it
# scroll_method = "on_button_down" # Hold scroll_button and move to scroll, "none" disables this
# scroll_button = "middle"   # "left", "right", "middle", "side" or "extra"
# scroll_button_lock = false # Press once to start scrolling and again to stop

# [touchpad]
# Unset options keep the device default.
# accel_speed = 0.0          # Pointer acceleration, -1.0 (slowest) to 1.0 (fastest)
# accel_profile = "adaptive" # "flat" moves the same distance at any speed
# left_handed = false        # Swap the left and right buttons
# middle_emulation = false   # Left and right together act as the middle button
# click_method = "button_areas" # "clickfinger": press with two fingers for a right click
# tap_button_map = "left_right_middle" # Or "left_middle_right" for one, two and three fingers
# tap_and_drag = true        # Tap, touch again and move to drag
# drag_lock = false          # Keep dragging after briefly lifting the finger
# scroll_factor = 1.0        # Scrolling distance, 2.0 doubles it
# scroll_method = "two_finger" # Or "edge" or "none"
# disabled_on_external_mouse = false # Ignore the touchpad while a mouse is connected

# =============================================================================
# Display Settings (Optional)
# =============================================================================
# [drm]
# device = "auto"           # "auto" (default) or explicit path: "/dev/dri/card1"
#                            # Optimus laptops: set to Intel iGPU device
#                            #   ls -l /dev/dri/card* to find available devices
#                            #   udevadm info -a /dev/dri/card1 | grep -i vendor

# [display]
# prefer_external = true    # Prefer external monitors (HDMI/DP) over internal (eDP)
# auto_switch = true        # Auto-switch to external monitor on hotplug connect
# Manual launches default to "current". The bcon@.service login console defaults to "auto".
# resolution = "auto"       # Use the preferred mode if it has more pixels than the current mode.
#                           # Or "current", "preferred", "1920x1080", "1920x1080@60".
#                           # Use physical dimensions before rotation. Restart to apply.
# rotation = 0              # Display rotation in clockwise degrees: 0, 90, 180, 270
#                           # For tablets / portrait monitors whose panel ships
#                           # in a different physical orientation than expected.
#                           # 0 = no rotation (default). Applied via GL projection
#                           # transform (no hardware dependency).
#                           # Caveat: LCD subpixel rendering assumes the panel's
#                           # physical subpixel layout, so when rotation is 90/270
#                           # switch font.render_mode to "grayscale" or set
#                           # font.lcd_subpixel = "vrgb"/"vbgr" to match.
#                           # Changing this at runtime requires a restart.
#
# primary = "HDMI-A-1"  # Optional. Or use a monitor ID from bcon --list-modes.
# Set primary inside [display]. Put these optional tables after its settings.
# [display.outputs."HDMI-A-1"]
# resolution = "1920x1080@60"
# rotation = 90
# Connector priority (when prefer_external = true):
#   HDMI > DisplayPort > DVI > VGA > eDP (internal)
#
# Use case: Laptop with external monitor
#   - Connect external: F12 keeps the new output, Esc or 15s reverts.
#   - Disconnect: recover on another display even with auto_switch = false.
"#
        );

        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let parent = config_path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
        let existing = match std::fs::symlink_metadata(&config_path) {
            Ok(meta) => {
                anyhow::ensure!(overwrite && meta.is_file(), "Target exists or is not a regular file");
                Some(meta.permissions().mode() & 0o777)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(template.as_bytes())?;
        let mode = existing.unwrap_or(if matches!(target, WriteTarget::System) { 0o644 } else { 0o600 });
        file.as_file().set_permissions(std::fs::Permissions::from_mode(mode))?;
        if overwrite { file.persist(&config_path)?; } else { file.persist_noclobber(&config_path)?; }
        Ok(config_path)
    }

    /// Write default config to file
    #[allow(dead_code)]
    pub fn write_default_config() -> Result<PathBuf> {
        Self::write_config_with_preset(&WriteTarget::User, &[], false)
    }

    /// Get the config file path for a given write target (without writing).
    pub fn path_for_target(target: &WriteTarget) -> Result<PathBuf> {
        match target {
            WriteTarget::System => Ok(std::path::Path::new("/etc/bcon").join("config.toml")),
            WriteTarget::User => {
                let config_dir = dirs::config_dir()
                    .ok_or_else(|| anyhow::anyhow!("Config directory not found"))?;
                Ok(config_dir.join("bcon").join("config.toml"))
            }
            WriteTarget::Path(p) => Ok(p.clone()),
        }
    }
}

/// Fix f32 serialization precision issues
/// Round floating point in TOML output to 2 decimal places
fn fix_float_precision(content: &str) -> String {
    let mut result = content.to_string();

    // Simple replacement without regex
    // Replace common f32 imprecise values with correct values
    let replacements = [
        // 1.15 variants
        ("1.149999976158142", "1.15"),
        ("1.1499999761581421", "1.15"),
        // 1.1 variants
        ("1.100000023841858", "1.1"),
        ("1.1000000238418579", "1.1"),
        // 0.15 variants
        ("0.15000000596046448", "0.15"),
        ("0.1500000059604645", "0.15"),
        // 0.1 variants
        ("0.10000000149011612", "0.1"),
        ("0.1000000014901161", "0.1"),
        // 0.5 variants
        ("0.5", "0.5"),
        // 18.0 variants
        ("18.0", "18.0"),
    ];

    for (from, to) in replacements {
        result = result.replace(from, to);
    }

    result
}

/// Convert color string (RGB or RRGGBB) to [f32; 4]
#[allow(dead_code)]
pub fn parse_color(hex: &str) -> [f32; 4] {
    crate::utils::color::parse_hex_color_to_rgba(color_digits(hex))
}

/// Parse multiple keybindings
#[derive(Debug, Clone, Default)]
pub struct ParsedKeybinds {
    pub bindings: Vec<ParsedKeybind>,
}

impl ParsedKeybinds {
    /// Parse from string array
    pub fn parse(keys: &[String]) -> Self {
        Self {
            bindings: keys.iter().map(|s| ParsedKeybind::parse(s)).collect(),
        }
    }

    /// Check if any keybind matches
    pub fn matches(&self, ctrl: bool, shift: bool, alt: bool, keycode: u32, keysym: u32) -> bool {
        self.bindings
            .iter()
            .any(|kb| kb.matches(ctrl, shift, alt, keycode, keysym))
    }

    /// Check the key alone, whichever modifiers the binding names.
    pub fn matches_key(&self, keycode: u32, keysym: u32) -> bool {
        self.bindings.iter().any(|kb| match kb.target() {
            Some(KeyTarget::Code(code)) => keycode == code,
            Some(KeyTarget::Sym(sym)) => keysym == sym,
            None => false,
        })
    }
}

/// Parse keybind string
/// Example: "ctrl+shift+c" -> (ctrl: true, shift: true, key: "c")
#[derive(Debug, Clone, Default)]
pub struct ParsedKeybind {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: String,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
enum KeyTarget {
    Code(u32),
    Sym(u32),
}

impl ParsedKeybind {
    /// Whether both stand for the same keys, however they are spelled.
    pub fn same_keys(&self, other: &Self) -> bool {
        self.target().is_some() && self.target() == other.target()
            && (self.ctrl, self.shift, self.alt) == (other.ctrl, other.shift, other.alt)
    }

    pub fn parse(s: &str) -> Self {
        let mut lowercase = s.to_lowercase();
        // A literal "+" key ("ctrl++") would split into empty parts.
        if lowercase.trim() == "+" || lowercase.trim_end().ends_with("++") {
            lowercase = format!("{}plus", lowercase.trim_end().strip_suffix('+').unwrap());
        }
        let parts = lowercase.split('+').map(str::trim);
        let mut result = Self::default();

        for part in parts {
            match part {
                "ctrl" | "control" if !result.ctrl => result.ctrl = true,
                "shift" if !result.shift => result.shift = true,
                "alt" if !result.alt => result.alt = true,
                other if !other.is_empty() && result.key.is_empty() => result.key = other.to_owned(),
                _ => return Self::default(),
            }
        }

        result
    }

    /// Check if matches evdev keycode and modifiers
    pub fn matches(&self, ctrl: bool, shift: bool, alt: bool, keycode: u32, keysym: u32) -> bool {
        if self.ctrl != ctrl || self.shift != shift || self.alt != alt {
            return false;
        }

        match self.target() {
            Some(KeyTarget::Code(code)) => keycode == code,
            Some(KeyTarget::Sym(sym)) => keysym == sym,
            None => false,
        }
    }

    fn target(&self) -> Option<KeyTarget> {
        use KeyTarget::*;
        Some(match self.key.as_str() {
            // Alphabet (evdev keycode)
            "a" => Code(30),
            "b" => Code(48),
            "c" => Code(46),
            "d" => Code(32),
            "e" => Code(18),
            "f" => Code(33),
            "g" => Code(34),
            "h" => Code(35),
            "i" => Code(23),
            "j" => Code(36),
            "k" => Code(37),
            "l" => Code(38),
            "m" => Code(50),
            "n" => Code(49),
            "o" => Code(24),
            "p" => Code(25),
            "q" => Code(16),
            "r" => Code(19),
            "s" => Code(31),
            "t" => Code(20),
            "u" => Code(22),
            "v" => Code(47),
            "w" => Code(17),
            "x" => Code(45),
            "y" => Code(21),
            "z" => Code(44),
            // Numbers
            "0" => Code(11),
            "1" => Code(2),
            "2" => Code(3),
            "3" => Code(4),
            "4" => Code(5),
            "5" => Code(6),
            "6" => Code(7),
            "7" => Code(8),
            "8" => Code(9),
            "9" => Code(10),
            // Punctuation (evdev keycode, not keysym: Shift changes the keysym but not the key)
            "bracketleft" | "[" => Code(26),
            "bracketright" | "]" => Code(27),
            "backslash" | "\\" => Code(43),
            // Special keys (evdev keycode)
            "space" => Code(57),
            "plus" | "=" => Code(13),
            "minus" | "-" => Code(12),
            "enter" | "return" => Code(28),
            "tab" => Code(15),
            "escape" | "esc" => Code(1),
            "backspace" => Code(14),
            "insert" | "ins" => Code(110),
            "delete" | "del" => Code(111),
            "printscreen" | "print" | "prtsc" | "sysrq" => Code(99),
            "scrolllock" => Code(70),
            "pause" | "break" => Code(119),
            // Function keys
            "f1" => Code(59),
            "f2" => Code(60),
            "f3" => Code(61),
            "f4" => Code(62),
            "f5" => Code(63),
            "f6" => Code(64),
            "f7" => Code(65),
            "f8" => Code(66),
            "f9" => Code(67),
            "f10" => Code(68),
            "f11" => Code(87),
            "f12" => Code(88),
            // Navigation keys (use keysym)
            "pageup" => Sym(0xff55),   // XK_Page_Up
            "pagedown" => Sym(0xff56), // XK_Page_Down
            "home" => Sym(0xff50),     // XK_Home
            "end" => Sym(0xff57),      // XK_End
            "up" => Sym(0xff52),       // XK_Up
            "down" => Sym(0xff54),     // XK_Down
            "left" => Sym(0xff51),     // XK_Left
            "right" => Sym(0xff53),    // XK_Right
            _ => return None,
        })
    }
}

/// Config file change watcher (Linux only)
#[cfg(target_os = "linux")]
pub struct ConfigWatcher {
    _watcher: RecommendedWatcher,
    rx: UnixDatagram,
}

#[cfg(target_os = "linux")]
impl ConfigWatcher {
    pub fn loaded_layers() -> Vec<Self> {
        let mut paths = vec![PathBuf::from(Config::SYSTEM_CONFIG_PATH)];
        paths.extend(default_config_path());
        if let Some(path) = std::env::var_os("BCON_CONFIG") { paths.push(path.into()); }
        paths.into_iter().filter_map(|path| Self::new(&path).ok()).collect()
    }

    /// Start watching config file
    pub fn new(config_path: &Path) -> Result<Self> {
        let (tx, rx) = UnixDatagram::pair()?;
        tx.set_nonblocking(true)?;
        rx.set_nonblocking(true)?;
        // notify emits absolute paths, including when BCON_CONFIG was relative.
        // Preserve symlink names so atomic replacement still matches this path.
        let config_path = if config_path.is_absolute() {
            config_path.to_path_buf()
        } else {
            std::env::current_dir()?.join(config_path)
        };
        // Track the link name and every hop in its symlink chain (e.g.
        // Home Manager / NixOS profiles). Editors or profile switches can
        // replace any link or the final file atomically.
        let mut paths = vec![config_path.clone()];
        let mut current = config_path.clone();
        for _ in 0..40 {
            let Ok(link) = current.read_link() else { break };
            let next = current.parent().unwrap_or(&current).join(link);
            if paths.iter().any(|p| p == &next) { break; }
            paths.push(next.clone());
            current = next;
        }
        if let Ok(canon) = current.canonicalize() {
            if !paths.iter().any(|p| p == &canon) {
                paths.push(canon);
            }
        }

        // Deduplicate watched directories by (dev, ino) so a symlinked parent
        // directory (e.g. Stow/Home Manager) does not register two watches on
        // the same inode and overwrite notify's wd -> PathBuf prefix.
        use std::os::unix::fs::MetadataExt;
        let mut watch_dirs: Vec<(PathBuf, Option<(u64, u64)>)> = Vec::new();
        let mut watched: Vec<PathBuf> = Vec::new();
        for path in &paths {
            let parent = path.parent().unwrap_or(path);
            let existing = parent.ancestors().find(|p| p.is_dir())
                .ok_or_else(|| anyhow::anyhow!("No config parent directory"))?;
            let dir_id = std::fs::metadata(existing).ok().map(|m| (m.dev(), m.ino()));
            if let Some((watched_dir, _)) = watch_dirs.iter().find(|(dir, id)| {
                dir == existing || (dir_id.is_some() && *id == dir_id)
            }) {
                if let Ok(rel) = path.strip_prefix(existing) {
                    watched.push(watched_dir.join(rel));
                } else {
                    watched.push(path.clone());
                }
            } else {
                watch_dirs.push((existing.to_path_buf(), dir_id));
                watched.push(path.clone());
            }
        }

        let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            if let Ok(event) = res {
                if watched.iter().any(|path| Self::reload_event(path, &event)) {
                    let _ = tx.send(&[1]);
                }
            }
        })?;

        for (index, (existing, _)) in watch_dirs.iter().enumerate() {
            if let Err(err) = watcher.watch(existing, RecursiveMode::NonRecursive) {
                if index == 0 { return Err(err.into()); }
                log::warn!("Cannot watch config target {}: {err}", existing.display());
            }
        }

        Ok(Self {
            _watcher: watcher,
            rx,
        })
    }

    fn reload_event(config: &Path, event: &Event) -> bool {
        use notify::event::{AccessKind, AccessMode, CreateKind, ModifyKind};
        use notify::EventKind;
        use std::os::unix::fs::MetadataExt;

        // Queue overflow can hide our save and has no path.
        if event.need_rescan() { return true; }
        // Ignore siblings (especially logs) while watching the parent for
        // atomic replacements and the creation of missing directories.
        if !event.paths.iter().any(|path| config.starts_with(path)) { return false; }
        match event.kind {
            EventKind::Access(AccessKind::Close(AccessMode::Write))
            | EventKind::Modify(ModifyKind::Name(_))
            | EventKind::Remove(_)
            | EventKind::Create(CreateKind::Folder) => true,
            // A regular save can contain a valid but incomplete TOML prefix.
            // Wait for CLOSE_WRITE. Creating a link (including a symlinked
            // parent directory) needs no subsequent write.
            EventKind::Create(_) => event.paths.iter().any(|p| {
                config.starts_with(p)
                    && p.symlink_metadata().is_ok_and(|m| m.is_symlink() || m.nlink() > 1)
            }),
            _ => false,
        }
    }

    pub fn fd(&self) -> std::os::fd::RawFd {
        std::os::fd::AsRawFd::as_raw_fd(&self.rx)
    }

    /// Check if config file was modified (non-blocking)
    pub fn check_reload(&self) -> bool {
        let mut changed = false;
        while self.rx.recv(&mut [0]).is_ok() {
            changed = true;
        }
        changed
    }
}

/// Get default config file path
pub fn default_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("bcon").join("config.toml"))
}

/// Detect Nerd Font path by checking common installation locations
pub fn detect_nerd_font_path() -> Option<String> {
    // Common Nerd Font paths on Debian/Ubuntu
    let candidates = [
        // Hack Nerd Font (apt: fonts-hack-nerd)
        "/usr/share/fonts/truetype/hack-nerd/HackNerdFontMono-Regular.ttf",
        "/usr/share/fonts/truetype/hack-nerd/HackNerdFont-Regular.ttf",
        "/usr/share/fonts/truetype/hack/HackNerdFontMono-Regular.ttf",
        // FiraCode Nerd Font
        "/usr/share/fonts/truetype/firacode-nerd/FiraCodeNerdFontMono-Regular.ttf",
        "/usr/share/fonts/truetype/firacode-nerd/FiraCodeNerdFont-Regular.ttf",
        // JetBrainsMono Nerd Font
        "/usr/share/fonts/truetype/jetbrains-mono-nerd/JetBrainsMonoNerdFontMono-Regular.ttf",
        "/usr/share/fonts/truetype/jetbrains-mono-nerd/JetBrainsMonoNerdFont-Regular.ttf",
    ];

    for path in candidates {
        if std::path::Path::new(path).exists() {
            info!("Detected Nerd Font: {}", path);
            return Some(path.to_string());
        }
    }

    // Check system-wide and user font directories for manually installed Nerd Fonts
    let nerd_font_patterns = [
        "HackNerdFont",
        "FiraCodeNerdFont",
        "JetBrainsMonoNerdFont",
        "DejaVuSansMNerdFont",
    ];

    let mut font_dirs: Vec<std::path::PathBuf> = vec![
        // System-wide (README recommends installing here)
        std::path::PathBuf::from("/usr/local/share/fonts"),
    ];

    // User fonts directory (~/.local/share/fonts)
    if let Some(data_dir) = dirs::data_dir() {
        font_dirs.push(data_dir.join("fonts"));
    }

    for font_dir in &font_dirs {
        if let Ok(entries) = std::fs::read_dir(font_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                for pattern in nerd_font_patterns {
                    if name.contains(pattern) && name.ends_with(".ttf") {
                        let path = entry.path().to_string_lossy().to_string();
                        info!("Detected Nerd Font: {}", path);
                        return Some(path);
                    }
                }
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_requires_a_regular_file_but_allows_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::os::unix::fs::symlink("target", &path).unwrap();
        std::fs::write(dir.path().join("target"), "value = 42").unwrap();
        assert_eq!(parse_layer(&path).unwrap()["value"].as_integer(), Some(42));
        assert!(parse_layer(std::path::Path::new("/dev/null")).unwrap().as_table().unwrap().is_empty());
        assert!(parse_layer(dir.path()).is_err());
    }

    #[test]
    fn keybind_plus_key_can_be_written_literally() {
        for spec in ["ctrl++", "ctrl+shift++", "+"] {
            let bind = ParsedKeybind::parse(spec);
            assert_eq!(bind.key, "plus", "{spec}");
            assert_eq!(bind.ctrl, spec.starts_with("ctrl"));
            assert_eq!(bind.shift, spec.contains("shift"));
        }
        assert!(ParsedKeybind::parse("ctrl++").matches(true, false, false, 13, 0));
        assert!(ParsedKeybind::parse("ctrl+").key.is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn config_watcher_handles_overflow_and_links() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let overflow = Event::new(notify::EventKind::Other).set_flag(notify::event::Flag::Rescan);
        assert!(ConfigWatcher::reload_event(&path, &overflow));
        let link = Event::new(notify::EventKind::Create(notify::event::CreateKind::File))
            .add_path(path.clone());
        let target = dir.path().join("target");
        std::fs::write(&target, "").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(ConfigWatcher::reload_event(&path, &link));
        std::fs::remove_file(&path).unwrap();
        std::fs::hard_link(&target, &path).unwrap();
        assert!(ConfigWatcher::reload_event(&path, &link));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn config_watcher_waits_for_close_before_applying_partial_toml() {
        use std::io::Write;
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let watcher = ConfigWatcher::new(&path).unwrap();
        let wait = |ms| {
            let mut fd = [crate::read_pollfd(watcher.fd())];
            crate::wait_for_activity(&mut fd, Instant::now() + Duration::from_millis(ms));
            watcher.check_reload()
        };
        for rotation in [90, 180] {
            let mut file = std::fs::File::create(&path).unwrap();
            writeln!(file, "[display]").unwrap();
            assert!(!wait(150), "valid but incomplete config triggered reload");
            writeln!(file, "rotation = {rotation}").unwrap();
            drop(file);
            assert!(wait(2000), "completed save was missed");
            let _ = std::fs::read(&path).unwrap();
            assert!(!wait(100), "reading the config retriggered reload");
        }
        std::fs::remove_file(&path).unwrap();
        assert!(wait(2000), "deletion was missed");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn config_watcher_tracks_link_and_target_replacement() {
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("config.toml");
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let target = real.join("target");
        std::fs::write(&target, "").unwrap();
        std::os::unix::fs::symlink("real/target", &link).unwrap();
        let check = |save: &dyn Fn()| {
            let watcher = ConfigWatcher::new(&link).unwrap();
            save();
            let mut fd = [crate::read_pollfd(watcher.fd())];
            crate::wait_for_activity(&mut fd, Instant::now() + Duration::from_secs(2));
            assert!(watcher.check_reload());
        };
        check(&|| std::fs::write(&link, "[terminal]").unwrap());
        let tmp = real.join("replacement");
        std::fs::write(&tmp, "").unwrap();
        check(&|| std::fs::rename(&tmp, &target).unwrap());
        std::fs::write(&tmp, "").unwrap();
        check(&|| std::fs::rename(&tmp, &link).unwrap());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn config_watcher_tracks_symlinked_dir_and_link_in_same_dir() {
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("dotfiles");
        let linked_dir = dir.path().join("bcon");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &linked_dir).unwrap();
        let target = real.join("active.toml");
        let link = linked_dir.join("config.toml");
        std::fs::write(&target, "").unwrap();
        std::os::unix::fs::symlink("active.toml", &link).unwrap();
        let check = |save: &dyn Fn()| {
            let watcher = ConfigWatcher::new(&link).unwrap();
            save();
            let mut fd = [crate::read_pollfd(watcher.fd())];
            crate::wait_for_activity(&mut fd, Instant::now() + Duration::from_secs(2));
            assert!(watcher.check_reload());
        };
        let tmp = real.join("replacement");
        std::fs::write(&tmp, "").unwrap();
        check(&|| std::fs::rename(&tmp, &target).unwrap());
        std::fs::write(&tmp, "").unwrap();
        check(&|| std::fs::rename(&tmp, &link).unwrap());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn config_watcher_tracks_symlinked_parent_creation_and_multihop_links() {
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let dotfiles = dir.path().join("dotfiles");
        std::fs::create_dir(&dotfiles).unwrap();
        std::fs::write(dotfiles.join("config.toml"), "[display]\nrotation = 0\n").unwrap();

        // Start watching before ~/.config/bcon exists, then symlink the directory.
        let linked_dir = dir.path().join("bcon");
        let config_path = linked_dir.join("config.toml");
        let watcher = ConfigWatcher::new(&config_path).unwrap();
        std::os::unix::fs::symlink(&dotfiles, &linked_dir).unwrap();
        let mut fd = [crate::read_pollfd(watcher.fd())];
        crate::wait_for_activity(&mut fd, Instant::now() + Duration::from_secs(2));
        assert!(watcher.check_reload(), "symlinked config dir creation was missed");

        // Multi-hop symlink: config.toml -> mid/current.toml -> store/v1.toml
        let mid_dir = dir.path().join("mid");
        let store_dir = dir.path().join("store");
        std::fs::create_dir(&mid_dir).unwrap();
        std::fs::create_dir(&store_dir).unwrap();
        let v1 = store_dir.join("v1.toml");
        let v2 = store_dir.join("v2.toml");
        std::fs::write(&v1, "").unwrap();
        std::fs::write(&v2, "").unwrap();
        let mid = mid_dir.join("current.toml");
        std::os::unix::fs::symlink(&v1, &mid).unwrap();
        let hop_link = dir.path().join("hop-config.toml");
        std::os::unix::fs::symlink(&mid, &hop_link).unwrap();

        let watcher = ConfigWatcher::new(&hop_link).unwrap();
        let mid_tmp = mid_dir.join("next.toml");
        std::os::unix::fs::symlink(&v2, &mid_tmp).unwrap();
        std::fs::rename(&mid_tmp, &mid).unwrap();
        let mut fd = [crate::read_pollfd(watcher.fd())];
        crate::wait_for_activity(&mut fd, Instant::now() + Duration::from_secs(2));
        assert!(watcher.check_reload(), "intermediate symlink replacement was missed");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn config_watcher_detects_relative_path_and_atomic_replace() {
        let cwd = std::env::current_dir().unwrap();
        let dir = tempfile::tempdir_in(&cwd).unwrap();
        let config_path = dir.path().join("config.toml");
        std::fs::write(&config_path, "[display]\nrotation = 0\n").unwrap();
        let watcher = ConfigWatcher::new(config_path.strip_prefix(&cwd).unwrap()).unwrap();

        let replacement = dir.path().join("replacement.toml");
        std::fs::write(&replacement, "[display]\nrotation = 90\n").unwrap();
        std::fs::rename(&replacement, &config_path).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !watcher.check_reload() {
            assert!(
                std::time::Instant::now() < deadline,
                "atomic save of relative config was not detected"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn config_watcher_ignores_sibling_log_updates() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        let log_path = dir.path().join("bcon.log");
        std::fs::write(&config_path, "[display]\nrotation = 0\n").unwrap();
        let watcher = ConfigWatcher::new(&config_path).unwrap();

        std::fs::write(&log_path, "first log line\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(!watcher.check_reload(), "a sibling log triggered config reload");

        std::fs::write(&config_path, "[display]\nrotation = 90\n").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut detected = watcher.check_reload();
        while !detected && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
            detected = watcher.check_reload();
        }
        assert!(detected, "config edit was not detected");
    }

    #[test]
    fn test_parse_color() {
        let color = parse_color("ff0000");
        assert!((color[0] - 1.0).abs() < 0.01);
        assert!(color[1].abs() < 0.01);
        assert!(color[2].abs() < 0.01);
    }

    #[test]
    fn test_parse_keybind() {
        let kb = ParsedKeybind::parse("ctrl+shift+c");
        assert!(kb.ctrl);
        assert!(kb.shift);
        assert_eq!(kb.key, "c");
    }

    #[test]
    fn test_punctuation_keybind_matching() {
        let cases = [
            ("bracketleft", 26),
            ("[", 26),
            ("bracketright", 27),
            ("]", 27),
            ("backslash", 43),
            ("\\", 43),
        ];

        for (name, keycode) in cases {
            let kb = ParsedKeybind::parse(&format!("ctrl+shift+{name}"));
            assert!(
                kb.matches(true, true, false, keycode, 0),
                "{name} should match its evdev keycode"
            );
            assert!(
                !kb.matches(true, true, false, keycode + 1, 0),
                "{name} should not match a different keycode"
            );
        }

        // Shift changes the keysym of [ and ] to { and }, but matching is by
        // physical key so ctrl+shift+bracketleft still matches.
        let kb = ParsedKeybind::parse("ctrl+shift+bracketleft");
        assert!(kb.matches(true, true, false, 26, 0x7b));
    }

    #[test]
    fn test_merge_recursive_table() {
        // Tables are merged recursively: overlay's nested fields override base's
        // matching fields, while sibling keys not present in overlay are preserved.
        let mut base: toml::Value = toml::from_str(
            r#"
[font]
size = 14

[keybinds]
copy = "x"
"#,
        )
        .unwrap();

        let overlay: toml::Value = toml::from_str(
            r#"
[font]
size = 18
"#,
        )
        .unwrap();

        merge_value(&mut base, overlay);

        let font = base.get("font").and_then(|v| v.as_table()).unwrap();
        assert_eq!(font.get("size").and_then(|v| v.as_integer()), Some(18));

        let keybinds = base.get("keybinds").and_then(|v| v.as_table()).unwrap();
        assert_eq!(
            keybinds.get("copy").and_then(|v| v.as_str()),
            Some("x"),
            "sibling key absent in overlay must be preserved"
        );
    }

    #[test]
    fn test_merge_array_replaces() {
        // Arrays replace wholesale (no append/dedup). Keys missing in base
        // are inserted from overlay.
        let mut base: toml::Value = toml::from_str(
            r#"
items = ["a", "b"]
"#,
        )
        .unwrap();

        let overlay: toml::Value = toml::from_str(
            r#"
items = ["foo"]
lcd_weights = [10, 20, 30, 40, 50]
"#,
        )
        .unwrap();

        merge_value(&mut base, overlay);

        let items = base.get("items").and_then(|v| v.as_array()).unwrap();
        assert_eq!(items.len(), 1, "array must be replaced, not appended");
        assert_eq!(items[0].as_str(), Some("foo"));

        let weights = base.get("lcd_weights").and_then(|v| v.as_array()).unwrap();
        assert_eq!(weights.len(), 5);
        assert_eq!(weights[0].as_integer(), Some(10));
        assert_eq!(weights[4].as_integer(), Some(50));
    }

    #[test]
    fn layered_resolution_distinguishes_omission_from_explicit_auto() {
        let dir = tempfile::tempdir().unwrap();
        let system = dir.path().join("system.toml");
        let user = dir.path().join("user.toml");
        let load = || Config::load_layered_from_paths(&system, Some(&user)).display.resolution;
        std::fs::write(&system, Config::default_template()).unwrap();
        std::fs::write(&user, "[display]\nrotation = 90").unwrap();
        assert_eq!(load(), None);
        std::fs::write(&system, "[display]\nresolution = \"auto\"").unwrap();
        assert_eq!(load().as_deref(), Some("auto"));
        std::fs::write(&user, "[display]\nresolution = \"current\"").unwrap();
        assert_eq!(load().as_deref(), Some("current"));
    }

    #[test]
    fn display_profiles_merge_individual_fields() {
        let dir = tempfile::tempdir().unwrap();
        let system = dir.path().join("system.toml");
        let user = dir.path().join("user.toml");
        std::fs::write(&system, r#"
[display]
primary = "DP-2"
[display.outputs."DP-2"]
resolution = "1920x1080"
rotation = 90
"#).unwrap();
        std::fs::write(&user, r#"
[display.outputs."DP-2"]
rotation = 0
[display.outputs."HDMI-A-1"]
resolution = "auto"
"#).unwrap();
        let cfg = Config::load_layered_from_paths(&system, Some(&user));
        assert_eq!(cfg.display.primary.as_deref(), Some("DP-2"));
        let dp = &cfg.display.outputs["DP-2"];
        assert_eq!(dp.resolution.as_deref(), Some("1920x1080"));
        assert_eq!(dp.rotation, Some(0));
        assert_eq!(cfg.display.outputs["HDMI-A-1"].rotation, None);
    }

    #[test]
    fn test_load_multi_layer_merge() {
        // Multi-layer merge: builtin defaults <- system layer <- user layer.
        // The user layer must win on overlapping keys, while keys absent from
        // both files must fall back to Config::default() values transparently.
        use std::fs;

        let tmp = tempfile::tempdir().expect("tempdir must succeed");
        let system_path = tmp.path().join("etc-bcon-config.toml");
        let user_path = tmp.path().join("user-bcon-config.toml");

        fs::write(&system_path, "[font]\nsize = 20\n").unwrap();
        fs::write(&user_path, "[font]\nsize = 24\n").unwrap();

        let cfg = Config::load_layered_from_paths(&system_path, Some(&user_path));

        // User layer wins for the overlapping key.
        assert!(
            cfg.font.size == Some(24.0),
            "user layer must win on font.size, got {:?}",
            cfg.font.size
        );

        // Builtin transparency: an unrelated field equals Default::default().
        let default_terminal = TerminalConfig::default();
        assert_eq!(
            cfg.terminal.scrollback_lines, default_terminal.scrollback_lines,
            "fields absent from both layers must fall back to builtin default"
        );
    }

    #[test]
    fn test_load_no_system_layer() {
        // When the system layer file does not exist (and no user layer is
        // provided), the loader must degrade gracefully to builtin defaults.
        // No panic, no error return — just `Config::default()` equivalents.
        let tmp = tempfile::tempdir().expect("tempdir must succeed");
        let system_path = tmp.path().join("nonexistent-etc-bcon-config.toml");
        assert!(!system_path.exists(), "precondition: system path must not exist");

        let cfg = Config::load_layered_from_paths(&system_path, None);

        // Representative leaf fields should match Config::default() values.
        let default_font = FontConfig::default();
        assert!(
            cfg.font.size == default_font.size,
            "font.size must fall back to builtin default, got {:?}",
            cfg.font.size
        );

        let default_terminal = TerminalConfig::default();
        assert_eq!(
            cfg.terminal.scrollback_lines, default_terminal.scrollback_lines,
            "terminal.scrollback_lines must fall back to builtin default"
        );
    }

    #[test]
    fn a_valid_toml_layer_with_wrong_types_preserves_system_settings() {
        let dir = tempfile::tempdir().unwrap();
        let system = dir.path().join("system.toml");
        let user = dir.path().join("user.toml");
        std::fs::write(&system, "[font]\nsize = 20").unwrap();
        std::fs::write(&user, "[font]\nsize = false").unwrap();
        assert_eq!(Config::load_layered_from_paths(&system, Some(&user)).font.size, Some(20.0));
    }

    #[test]
    fn config_generation_respects_existing_contents_and_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let target = WriteTarget::Path(path.clone());
        std::fs::write(&path, "existing").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(Config::write_config_with_preset(&target, &[], false).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "existing");
        Config::write_config_with_preset(&target, &[], true).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
        for presets in [&[][..], &["jp"][..]] {
            Config::write_config_with_preset(&target, presets, true).unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            assert_eq!(text.matches("[font]").count(), 1);
            let enabled = text.replace("# size = 16.0", "size = 19.0")
                .replace("# lcd_gamma =", "lcd_gamma =");
            let cfg: Config = toml::from_str(&enabled).unwrap();
            assert_eq!(cfg.font.size, Some(19.0));
            assert_eq!(cfg.font.lcd_gamma, 1.15);
            assert!(cfg.terminal.ime || presets.is_empty());
            // Every offered table must survive being uncommented.
            let table = if text.contains("\n# [terminal]") { "# [terminal]" } else { "[terminal]" };
            let edited = text.replace(table, "[terminal]")
                .replace("# scrollback_lines = 10000", "scrollback_lines = 5000");
            let parsed = toml::from_str::<Config>(&edited);
            assert!(parsed.is_ok(), "{presets:?}: {}", parsed.err().unwrap());
            assert_eq!(parsed.unwrap().terminal.scrollback_lines, 5000);
        }
        assert_eq!(AppearanceConfig::parse_hex_color("#fff"), (1.0, 1.0, 1.0));
        assert_eq!(ColorsConfig::parse_color("#abc"), ColorsConfig::parse_color("aabbcc"));
    }

    #[test]
    fn test_load_malformed_user_layer() {
        // A malformed user layer must be skipped (with a warn log) so that the
        // effective config remains builtin + system. The system value must win
        // on the overlapping key, and the call must not panic.
        use std::fs;

        let tmp = tempfile::tempdir().expect("tempdir must succeed");
        let system_path = tmp.path().join("system.toml");
        let user_path = tmp.path().join("user.toml");

        fs::write(&system_path, "[font]\nsize = 20\n").unwrap();
        // Invalid TOML: bare punctuation cannot be parsed as a key/value or table.
        fs::write(&user_path, "!@#\n").unwrap();

        let cfg = Config::load_layered_from_paths(&system_path, Some(&user_path));

        assert!(!cfg.security.allow_kitty_remote);
        let (_, report) = Config::load_layers(&system_path, Some(&user_path), Diagnostics::default());
        assert!(!report.errors.is_empty());
        // System layer's font.size must win because the user layer was skipped.
        assert!(
            cfg.font.size == Some(20.0),
            "system layer must win when user layer is malformed, got {:?}",
            cfg.font.size
        );
    }

    #[test]
    fn test_load_bcon_config_env_bypasses_layers() {
        // BCON_CONFIG, when set and pointing to an existing file, must bypass
        // the layered merge entirely and load that single file. Other layers
        // (system /etc, user ~/.config) are deliberately ignored even if they
        // exist. This is the debug/test override semantics.
        //
        // env::set_var/remove_var pollute the process; serialize against any
        // future env-touching tests using a static Mutex. Save and restore the
        // previous value so we do not leak test state into other tests or the
        // surrounding cargo invocation.
        use std::fs;
        use std::sync::Mutex;
        static ENV_LOCK: Mutex<()> = Mutex::new(());
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());

        let tmp = tempfile::tempdir().expect("tempdir must succeed");
        let bcon_config = tmp.path().join("override.toml");
        fs::write(&bcon_config, "[font]\nsize = 99\n").unwrap();

        let prev = std::env::var_os("BCON_CONFIG");
        std::env::set_var("BCON_CONFIG", &bcon_config);

        let cfg = Config::load();

        if let Some(p) = prev {
            std::env::set_var("BCON_CONFIG", p);
        } else {
            std::env::remove_var("BCON_CONFIG");
        }

        // BCON_CONFIG file's font.size = 99 must win even though no system or
        // user layer was set up; default for everything else stays builtin.
        assert!(
            cfg.font.size == Some(99.0),
            "BCON_CONFIG must bypass layers and override font.size, got {:?}",
            cfg.font.size
        );
    }

    #[test]
    fn test_default_template_round_trips() {
        // Config::default_template() must produce a TOML string that parses
        // cleanly back into a Config equivalent to Config::default(). This
        // is the upstream-side check that protects distributors against
        // silent drift between the Default impl and any package-shipped
        // /etc/bcon/config.toml template.
        let rendered = Config::default_template();
        let parsed: Config = toml::from_str(&rendered)
            .expect("default_template output must round-trip through toml::from_str");
        let default = Config::default();

        // Spot-check representative leaf fields across multiple sections.
        assert_eq!(parsed.font.size, None);
        assert_eq!(parsed.appearance.scale, None);
        assert_eq!(
            parsed.terminal.scrollback_lines,
            default.terminal.scrollback_lines
        );
        assert_eq!(parsed.keybinds.copy, default.keybinds.copy);
        assert_eq!(parsed.display.resolution, None);
    }

    #[test]
    fn pointing_device_examples_parse_and_bad_values_are_reported() {
        // Uncomment every example of the two tables in the template.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        Config::write_config_with_preset(&WriteTarget::Path(path.clone()), &[], true).unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        let start = text.find("# [mouse]").unwrap();
        let end = start + text[start..].find("# ====").unwrap();
        let enabled: String = text[start..end].lines()
            .map(|line| line.strip_prefix("# ").unwrap_or(line))
            .filter(|line| line.starts_with('[') || line.split_once(" = ").is_some_and(|(key, _)|
                key.chars().all(|c| c.is_ascii_lowercase() || c == '_')))
            .map(|line| format!("{line}\n")).collect();
        let config: Config = toml::from_str(&enabled).unwrap();
        assert_eq!(config.mouse.scroll_method, Some(ScrollMethod::OnButtonDown));
        assert_eq!(config.mouse.scroll_button, Some(ScrollButton::Middle));
        assert_eq!(config.touchpad.accel_profile, Some(AccelProfile::Adaptive));
        assert_eq!(config.touchpad.click_method, Some(ClickMethod::ButtonAreas));
        assert_eq!(config.touchpad.tap_button_map, Some(TapButtonMap::LeftRightMiddle));
        assert_eq!(config.touchpad.scroll_method, Some(ScrollMethod::TwoFinger));

        let errors = |text: &str| {
            let input: toml::Value = toml::from_str(text).unwrap();
            let config: Config = toml::from_str(text).unwrap();
            let mut report = Diagnostics::default();
            report.check_fields(std::path::Path::new("test"), &input, &config);
            report.finish(config).1.errors
        };
        assert!(errors(&enabled).is_empty(), "{:?}", errors(&enabled));
        for bad in ["[mouse]\naccel_speed = 1.5", "[touchpad]\naccel_speed = nan",
            "[touchpad]\nscroll_factor = 0", "[mouse]\nscroll_factor = inf", "[touchpad]\nscroll_button = 'left'"] {
            assert_eq!(errors(bad).len(), 1, "{bad}");
        }
        assert!(toml::from_str::<Config>("[mouse]\naccel_profile = 'fast'").is_err());
    }

    #[test]
    fn font_size_follows_the_display_only_when_unset() {
        let size = |text: &str, w, h| toml::from_str::<Config>(text).unwrap().font_size(w, h);
        for (w, h, expected) in [
            (640, 480, 16), (1920, 1080, 16), (2560, 1440, 16), (3440, 1440, 16), (2560, 1600, 16),
            (2880, 1800, 20), (3840, 2160, 24), (2160, 3840, 24), (5120, 2160, 24), (5120, 2880, 32),
            (7680, 4320, 48), (20000, 20000, 72),
        ] {
            assert_eq!(size("", w, h), expected, "{w}x{h}");
            assert_eq!(size(&Config::default_template(), w, h), expected, "template at {w}x{h}");
            assert_eq!(size("[font]\nsize = 16", w, h), 16);
            assert_eq!(size("[font]\nsize = 18.5", w, h), 18);
            assert_eq!(size("[appearance]\nscale = 1.0", w, h), 16);
            assert_eq!(size("[appearance]\nscale = 1.5", w, h), 24);
            assert_eq!(size("[font]\nsize = 20\n[appearance]\nscale = 2.0", w, h), 40);
            assert_eq!(size("[font]\nsize = nan", w, h), 16);
            assert_eq!(size("[font]\nsize = 500", w, h), 72);
        }
    }

    #[test]
    fn grayscale_is_default_and_explicit_lcd_is_preserved() {
        for text in ["", "[font]", "[font]\nsize = 18.0", &Config::default_template()] {
            let config: Config = toml::from_str(text).unwrap();
            assert_eq!(config.font.render_mode, "grayscale");
        }
        let config: Config = toml::from_str("[font]\nrender_mode = \"lcd\"").unwrap();
        assert_eq!(config.font.render_mode, "lcd");
        assert_eq!(config.font.size, None);
        assert_eq!(config.display.resolution, None);
    }

    #[test]
    fn kitty_transfers_default_on_and_respect_explicit_restrictions() {
        for text in ["", "[security]", "[security]\nallow_clipboard_read = false", &Config::default_template()] {
            let config: Config = toml::from_str(text).unwrap();
            assert!(config.security.allow_kitty_remote);
            assert!(!config.security.allow_clipboard_read);
        }
        let config: Config = toml::from_str(
            "[security]\nallow_kitty_remote = false\nallow_clipboard_read = true"
        ).unwrap();
        assert!(!config.security.allow_kitty_remote);
        assert!(config.security.allow_clipboard_read);
    }

    #[test]
    fn display_resolution_is_optional_and_independent_of_rotation() {
        let old: Config = toml::from_str("[display]\nrotation = 90").unwrap();
        assert_eq!(old.display.resolution, None);
        let new: Config =
            toml::from_str("[display]\nrotation = 90\nresolution = \"1920x1080@60\"").unwrap();
        assert_eq!(new.display.resolution.as_deref(), Some("1920x1080@60"));
        assert_eq!(new.display.normalized_rotation(), 90);
    }

    #[test]
    fn presets_distinguish_swap_and_display_keys_and_preserve_application_shortcuts() {
        use xkbcommon::xkb::keysyms;
        for preset in [KeybindConfig::default_preset(), KeybindConfig::vim_preset(),
                       KeybindConfig::emacs_preset()] {
            assert_eq!(preset.swap_pane, ["ctrl+shift+p"]);
            assert!([&preset.swap_left, &preset.swap_right, &preset.swap_up, &preset.swap_down]
                .iter().all(|keys| keys.is_empty()));
            let table = toml::Value::try_from(preset).unwrap();
            for (action, keys) in table.as_table().unwrap() {
                for key in keys.as_array().unwrap() {
                    let binding = ParsedKeybind::parse(key.as_str().unwrap());
                    assert_eq!(binding.matches(true, true, false, 25, keysyms::KEY_P),
                               action == "swap_pane", "Ctrl+Shift+P conflict with {action}");
                    assert_eq!(binding.matches(true, true, true, 25, keysyms::KEY_P),
                               action == "display_next", "Ctrl+Alt+Shift+P conflict with {action}");
                    assert!(!binding.matches(true, true, false, 45, keysyms::KEY_X),
                            "{action} took Ctrl+Shift+X");
                    for (code, sym) in [(105, keysyms::KEY_Left), (106, keysyms::KEY_Right),
                                        (103, keysyms::KEY_Up), (108, keysyms::KEY_Down)] {
                        assert!(!binding.matches(false, true, true, code, sym), "{action} took {sym}");
                    }
                }
            }
        }
    }

    #[test]
    fn test_selection_keybind_defaults_are_shift_only() {
        let presets = [
            KeybindConfig::default_preset(),
            KeybindConfig::emacs_preset(),
            KeybindConfig::vim_preset(),
        ];

        for preset in &presets {
            assert_eq!(preset.select_left, vec!["shift+left".to_string()]);
            assert_eq!(preset.select_right, vec!["shift+right".to_string()]);
            assert_eq!(preset.select_up, vec!["shift+up".to_string()]);
            assert_eq!(preset.select_down, vec!["shift+down".to_string()]);
            assert_eq!(preset.select_home, vec!["shift+home".to_string()]);
            assert_eq!(preset.select_end, vec!["shift+end".to_string()]);

            for (bind, configured) in [
                ("shift+left", &preset.select_left),
                ("shift+right", &preset.select_right),
                ("shift+up", &preset.select_up),
                ("shift+down", &preset.select_down),
                ("shift+home", &preset.select_home),
                ("shift+end", &preset.select_end),
            ] {
                let parsed = ParsedKeybinds::parse(configured);
                assert_eq!(
                    parsed.bindings.len(),
                    1,
                    "default for {bind} must be a single binding"
                );
                assert!(!parsed.bindings[0].ctrl, "{bind} must not include ctrl");
                assert!(parsed.bindings[0].shift, "{bind} must include shift");
                assert!(!parsed.bindings[0].alt, "{bind} must not include alt");
            }
        }
    }

    #[test]
    fn test_empty_selection_keybind_overrides_default() {
        let mut merged = toml::Value::try_from(&Config::default()).unwrap();
        let overlay: toml::Value =
            toml::from_str("[keybinds]\nselect_left = []\nselect_right = \"alt+shift+right\"\n")
                .unwrap();
        merge_value(&mut merged, overlay);
        let cfg: Config = merged.try_into().unwrap();

        assert!(cfg.keybinds.select_left.is_empty());
        assert_eq!(
            cfg.keybinds.select_right,
            vec!["alt+shift+right".to_string()]
        );
        assert_eq!(cfg.keybinds.select_up, vec!["shift+up".to_string()]);
    }

    #[test]
    fn test_parse_init_config_arg_cases() {
        // Empty arg defaults to user with no presets (legacy bare --init-config).
        assert_eq!(
            parse_init_config_arg(""),
            (WriteTarget::User, Vec::<String>::new())
        );

        // Legacy backward-compat: tokens without a recognized target keyword
        // route to user (this is the form documented in README pre-Cycle 6).
        assert_eq!(
            parse_init_config_arg("vim,jp"),
            (
                WriteTarget::User,
                vec!["vim".to_string(), "jp".to_string()]
            )
        );

        // Explicit "system" target with no presets.
        assert_eq!(
            parse_init_config_arg("system"),
            (WriteTarget::System, Vec::<String>::new())
        );

        // Explicit "system" target plus presets — backward compat with the
        // original --init-config=system,vim,jp form.
        assert_eq!(
            parse_init_config_arg("system,vim,jp"),
            (
                WriteTarget::System,
                vec!["vim".to_string(), "jp".to_string()]
            )
        );

        // Explicit "user" token (Cycle 6 addition for unambiguous root use).
        assert_eq!(
            parse_init_config_arg("user,emacs"),
            (WriteTarget::User, vec!["emacs".to_string()])
        );

        // Absolute path token.
        assert_eq!(
            parse_init_config_arg("/tmp/x.toml,vim"),
            (
                WriteTarget::Path(std::path::PathBuf::from("/tmp/x.toml")),
                vec!["vim".to_string()]
            )
        );

        // Path token without trailing presets.
        assert_eq!(
            parse_init_config_arg("/tmp/x.toml"),
            (
                WriteTarget::Path(std::path::PathBuf::from("/tmp/x.toml")),
                Vec::<String>::new()
            )
        );

        // Whitespace-tolerant tokens: parse_init_config_arg trims each split.
        assert_eq!(
            parse_init_config_arg(" system , vim , jp "),
            (
                WriteTarget::System,
                vec!["vim".to_string(), "jp".to_string()]
            )
        );
    }

    #[test]
    fn test_expand_tilde_basics() {
        // Bare absolute path passes through.
        assert_eq!(
            expand_tilde("/etc/bcon/config.toml"),
            std::path::PathBuf::from("/etc/bcon/config.toml")
        );

        // ~/foo gets the home directory prepended (when one is detectable).
        if let Some(home) = dirs::home_dir() {
            assert_eq!(expand_tilde("~/.config/bcon/config.toml"),
                       home.join(".config/bcon/config.toml"));
        }
    }
}
