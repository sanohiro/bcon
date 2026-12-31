//! Input handling
//!
//! Manage keyboard input.
//! - Raw input via TTY stdin (fallback for SSH development)
//! - Direct input via evdev + xkbcommon (for DRM console)
//! - fcitx5 D-Bus IME integration (Japanese input)

pub mod compose;
pub mod evdev;
pub mod display_keys;
pub mod glide;
pub mod ime;
pub mod keyboard;
pub mod pointer;
pub mod repeat;
pub(crate) mod layout;
pub mod keycodes;

pub use ::input::event::pointer::Axis as ScrollAxis;
pub use evdev::{
    is_modifier_keysym, keysym_to_bytes_with_mods, EvdevKeyboard, GestureAction, KeyAction, KeyboardConfig,
    MouseButton, MouseEvent,
};
pub use keyboard::Keyboard;
