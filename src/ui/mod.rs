//! Operation with the keyboard, the mouse and the touchpad.

pub mod bindings;
pub mod keys;

use crate::input::{compose::Compose, glide::Glide, pointer::{HistorySlide, MouseModifiers, PointerState}};
use crate::{drm, hints, overlay, pane, terminal, utils::background::Background};
use std::collections::HashMap;
use std::time::Instant;

/// A search has an input context of its own, named by its generation
pub type ImeTarget = (pane::PaneId, Option<u64>);

/// Takes the keyboard until a label on screen is typed
pub struct HintPicker {
    pub owner: pane::PaneId,
    pub hints: hints::Hints,
}

/// The question before a tab with several panes closes
pub struct PendingClose {
    pub active: pane::PaneId,
    pub panes: Vec<pane::PaneId>,
    pub deadline: Instant,
    pub key: u32,
    pub released: bool,
}

/// What the user is doing. The panes themselves are in `TabManager`.
pub struct Ui {
    pub redraw: bool,
    /// Set when input will likely be echoed: render once the echo is in, or
    /// at this deadline, rather than present a frame without it first.
    pub echo_wait_until: Option<Instant>,

    // Keyboard
    /// The pane that got the press of a held key
    pub key_owners: HashMap<u32, pane::PaneId>,
    /// Held keys that were typed into a search bar
    pub search_keys: HashMap<u32, ImeTarget>,
    /// Held modifiers were used by a local shortcut or the pointer.
    pub modifier_used: bool,
    /// The active key table, and whether its one action was used
    pub key_mode: Option<(usize, bool)>,
    pub compose: Compose,
    pub compose_target: Option<ImeTarget>,
    pub cursor_blink_visible: bool,
    pub last_blink_toggle: Instant,

    // Pointer
    pub pointer: PointerState,
    /// Ctrl opens links, Shift keeps a selection away from the application
    pub mouse_mods: MouseModifiers,
    pub mouse_x: f64,
    pub mouse_y: f64,
    pub hw_cursor: Option<drm::HardwareCursor>,
    pub mouse_hidden: bool,
    /// Hidden because nothing moved it, not because of typing
    pub idle_hidden: bool,
    pub last_pointer_activity: Instant,

    // Scrolling by pixels
    pub history_slide: Option<HistorySlide>,
    /// Motion after the fingers left
    pub glide: Option<Glide>,
    pub glide_next: Instant,
    /// The speed of a motion that the fingers just caught
    pub caught: Option<(f64, Instant)>,

    // Questions that the next key answers
    pub pending_close: Option<PendingClose>,
    pub pending_paste: Option<(pane::PaneId, Instant, terminal::PendingPaste)>,
    pub pending_swap: Option<(pane::PaneId, Instant)>,
    pub toasts: Vec<overlay::Toast>,

    // Things drawn over the panes
    pub url_menu: Option<HintPicker>,
    pub notification_panel_open: bool,
    pub notification_panel_scroll: usize,
    /// IDs correspond to the last displayed rows, never to mutable tab indices.
    pub panel_targets: Vec<(pane::PaneId, Instant)>,
    pub notification_muted: bool,
    pub bell_flash_until: Option<Instant>,

    // Work for the main loop
    /// The pane to save as a picture after the next frame
    pub screenshot_request: Option<pane::PaneId>,
    pub history_job: Option<(pane::PaneId, Background<anyhow::Result<String>>)>,
    /// The last pane of a login console was closed
    pub close_login: bool,
}

impl Ui {
    pub fn new((mouse_x, mouse_y): (u32, u32)) -> Self {
        let now = Instant::now();
        Self {
            redraw: true, echo_wait_until: None,
            key_owners: HashMap::new(), search_keys: HashMap::new(), modifier_used: false, key_mode: None,
            compose: Compose::default(), compose_target: None,
            cursor_blink_visible: true, last_blink_toggle: now,
            pointer: PointerState::default(), mouse_mods: MouseModifiers::default(),
            mouse_x: mouse_x.into(), mouse_y: mouse_y.into(), hw_cursor: None,
            mouse_hidden: false, idle_hidden: false, last_pointer_activity: now,
            history_slide: None, glide: None, glide_next: now, caught: None,
            pending_close: None, pending_paste: None, pending_swap: None, toasts: Vec::new(),
            url_menu: None, notification_panel_open: false, notification_panel_scroll: 0,
            panel_targets: Vec::new(), notification_muted: false, bell_flash_until: None,
            screenshot_request: None, history_job: None, close_login: false,
        }
    }
}
