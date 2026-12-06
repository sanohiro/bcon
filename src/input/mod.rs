//! Input handling
//!
//! Manage keyboard input.
//! - Raw input via TTY stdin (fallback for SSH development)
//! - Direct input via evdev + xkbcommon (for DRM console)
//! - fcitx5 D-Bus IME integration (Japanese input)

pub mod evdev;
pub mod ime;
pub mod keyboard;
pub mod keycodes;

pub use evdev::{
    is_modifier_keysym, keysym_to_bytes_with_mods, EvdevKeyboard, GestureAction, KeyAction, KeyboardConfig,
    MouseEvent, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT,
};
pub use keyboard::Keyboard;
