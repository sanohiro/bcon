//! Operation with the keyboard, the mouse and the touchpad.

pub mod bindings;
pub mod keys;
mod mouse;
#[cfg(test)]
mod tests;

use crate::input::{self, compose::Compose, evdev::InputEvent, glide::Glide, KeyAction, MouseButton, MouseEvent};
use crate::input::pointer::{HistorySlide, MouseModifiers, PointerState};
use crate::pane::{self, tab::{Tab, TabManager}, NavDirection, PaneId, PaneRect};
use crate::terminal::{self, Terminal};
use crate::{config, drm, hints, overlay, utils::background::Background};
use bindings::{Bindings, KeyTable};
use log::warn;
use std::collections::HashMap;
use std::ops::ControlFlow::{self, Break, Continue};
use std::time::{Duration, Instant};
use xkbcommon::xkb::keysyms;
use Flow::*;

/// What the main loop does after an event
pub enum Flow {
    /// Take the next event
    Next,
    /// Leave the other events for the next turn
    Stop,
    /// The input method is busy: offer the event again in the next turn
    Retry,
    /// Panes or tabs changed: begin a new turn with the other events
    Restart,
    /// Use this difference from the configured font size
    FontSize(i32),
    ToggleIme,
    Exit,
}

/// `Break` once an event needs nothing more
type Step<T = ()> = ControlFlow<Flow, T>;

/// What stays the same while the events of a turn are handled
pub struct Turn<'a> {
    pub cfg: &'a config::Config,
    /// The keys outside tables
    pub shortcuts: &'a Bindings,
    pub tables: &'a [KeyTable],
    /// The active pane
    pub pane: PaneId,
    pub ime_target: ImeTarget,
    pub ime: Option<&'a input::ime::ImeClient>,
    pub cell_w: f32,
    pub cell_h: f32,
    pub screen_w: f32,
    /// Where the panes are
    pub area: PaneRect,
    /// The top left corner of the text in the active pane
    pub mouse_offset: (f64, f64),
    /// Every pane on screen, or none if there is only one
    pub tiles: &'a [(PaneId, PaneRect)],
    pub tab_bar: &'a pane::tab_bar::TabBar,
    pub tab_bar_y: f32,
    pub tab_bar_visible: bool,
    pub panel: &'a overlay::Panel,
    pub display: &'a drm::DisplayConfig,
    pub pointer_present: bool,
    /// Where the mouse is now, after all events of the turn
    pub pointer_at: (f64, f64),
    pub font_size_delta: i32,
    pub is_root: bool,
    pub persistent_login: bool,
    pub extra_env: &'a [(&'a str, &'a str)],
}

impl Turn<'_> {
    fn multi_pane(&self) -> bool { !self.tiles.is_empty() }

    fn pane_at(&self, x: f64, y: f64) -> Option<&(PaneId, PaneRect)> {
        self.tiles.iter().find(|(_, r)| r.contains(x as f32, y as f32))
    }
}

/// The keys that apply to an event
pub struct Keys<'a> {
    table: Option<&'a KeyTable>,
    /// Those of the table, or else the shortcuts
    bindings: &'a Bindings,
    /// Where the key swaps the pane to, without being in the table
    swap: Option<NavDirection>,
}

/// What no longer repeats or completes in the keyboard and touchpad reader
#[derive(Default)]
pub struct Cancel {
    pub repeat: bool,
    pub gesture: bool,
    /// Stop repeating this key only
    pub key: Option<u32>,
}

/// A search has an input context of its own, named by its generation
pub type ImeTarget = (PaneId, Option<u64>);

/// Takes the keyboard until a label on screen is typed
pub struct HintPicker {
    pub owner: PaneId,
    pub hints: hints::Hints,
}

/// The question before a tab with several panes closes
pub struct PendingClose {
    pub active: PaneId,
    pub panes: Vec<PaneId>,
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
    pub key_owners: HashMap<u32, PaneId>,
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
    pub pending_paste: Option<(PaneId, Instant, terminal::PendingPaste)>,
    pub pending_swap: Option<(PaneId, Instant)>,
    pub toasts: Vec<overlay::Toast>,

    // Things drawn over the panes
    pub url_menu: Option<HintPicker>,
    pub notification_panel_open: bool,
    pub notification_panel_scroll: usize,
    /// IDs correspond to the last displayed rows, never to mutable tab indices.
    pub panel_targets: Vec<(PaneId, Instant)>,
    pub notification_muted: bool,
    pub bell_flash_until: Option<Instant>,

    // Work for the main loop
    pub cancel: Cancel,
    /// The pane to save as a picture after the next frame
    pub screenshot_request: Option<PaneId>,
    pub history_job: Option<(PaneId, Background<anyhow::Result<String>>)>,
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
            cancel: Cancel::default(), screenshot_request: None, history_job: None, close_login: false,
        }
    }

    /// What comes before the shortcuts for consoles: stop motion, answer
    /// questions and keep track of held keys.
    pub fn prepare<'a>(&mut self, event: &mut InputEvent, tabs: &mut TabManager, turn: &Turn<'a>) -> Step<Keys<'a>> {
        self.end_key_mode(tabs.active_terminal());
        let table = self.key_mode.map(|(index, _)| &turn.tables[index]);
        let mut keys = Keys { table, bindings: table.map_or(turn.shortcuts, |table| &table.keys), swap: None };
        if let (Some(table), InputEvent::Key(raw)) = (table, &mut *event) {
            if raw.action == KeyAction::Press && self.pending_swap.is_none() {
                keys.swap = table.swap_choice(raw, turn.shortcuts);
            }
            if keys.swap.is_some() {
                self.key_mode = self.key_mode.map(|(index, used)| (index, used || table.once));
            } else if raw.is_press {
                table.forget_held_prefix(raw);
            }
        }
        self.settle(event, &keys, tabs, turn)?;
        self.answer(event, &mut keys, turn)?;
        self.note_modifier(event, turn)?;
        if let InputEvent::Key(raw) = event {
            if raw.action == KeyAction::Press {
                self.key_owners.remove(&raw.keycode);
                self.search_keys.remove(&raw.keycode);
                if !input::is_modifier_keysym(raw.keysym)
                    && (self.pointer.divider.take().is_some() || self.pointer.tab.take().is_some())
                {
                    self.pointer.clicks = Default::default();
                    self.redraw = true;
                    if raw.keysym == keysyms::KEY_Escape {
                        self.cancel.repeat = true;
                        return Break(Next);
                    }
                }
            }
        }
        Continue(keys)
    }

    /// The rest of an event. Another movement of the pointer may follow.
    pub fn handle(&mut self, event: &InputEvent, more_motion: bool, keys: &Keys, tabs: &mut TabManager, turn: &Turn) -> Step {
        match event {
            InputEvent::Key(raw) => self.key(raw, keys, tabs, turn),
            InputEvent::Mouse(mouse) => self.mouse(mouse, more_motion, tabs, turn),
        }
    }

    /// A key table ends when something else takes the keyboard, and a
    /// one-shot table also once its action asks for no confirmation.
    pub fn end_key_mode(&mut self, term: &Terminal) {
        self.redraw |= self.key_mode.take_if(|(_, used)| self.url_menu.is_some() || self.notification_panel_open
            || term.search.is_some() || term.copy_mode.is_some()
            || (*used && self.pending_close.is_none() && self.pending_paste.is_none() && self.pending_swap.is_none())).is_some();
    }

    /// Stop scrolling by pixels for an event that does not continue it.
    fn settle(&mut self, event: &InputEvent, keys: &Keys, tabs: &mut TabManager, turn: &Turn) -> Step {
        if let InputEvent::Mouse(MouseEvent::Hold(resting)) = *event {
            // A touch stops the motion where it is. Lifting without
            // another scroll lets the clipped row settle.
            let now = Instant::now();
            if resting {
                // A hand resting on the pad does not cut a page step short.
                self.caught = self.glide.take_if(|g| g.coasts()).and_then(|g| g.caught(now)).or(self.caught);
            } else if self.glide.is_none() {
                self.glide = self.history_slide.as_ref()
                    .and_then(|s| Glide::new(s.pane, s.stream, s.pointer, 0.0, s.clipped, now));
            }
            return Break(Next);
        }
        // Settle before hit testing, switching devices or handing input
        // to an application. The finger stop carries no wheel motion.
        let same_scroll = |pane: pane::PaneId, from: u64| matches!(event,
            InputEvent::Mouse(MouseEvent::Scroll { stream, x, y, .. })
                if *stream == from && (!turn.tab_bar_visible || (*y as f32) < turn.tab_bar_y)
                    && (!turn.multi_pane() || turn.tiles.iter().any(|(id, r)|
                        *id == pane && r.contains(*x as f32, *y as f32))));
        // Lifting the fingers can nudge the pointer, and keys held
        // before the flick are released during it.
        let keeps_going = |g: &Glide| match event {
            InputEvent::Mouse(MouseEvent::Move { x, y }) =>
                g.left().is_some() || (x - g.pointer.0).hypot(y - g.pointer.1) <= 8.0,
            InputEvent::Key(raw) => !raw.is_press || input::is_modifier_keysym(raw.keysym)
                || (g.left().is_some() && (raw.matches_binding(&keys.bindings.scroll_up)
                    || raw.matches_binding(&keys.bindings.scroll_down))),
            _ => same_scroll(g.pane, g.stream),
        };
        if let Some(g) = self.glide.take_if(|g| !keeps_going(g)) {
            self.caught = None;
            // Another key finishes a page step at once.
            let pane = tabs.active_tab_mut().panes.get_mut(&g.pane);
            if let (Some(pane), Some(left), InputEvent::Key(_)) = (pane, g.left(), event) {
                self.redraw |= HistorySlide::scroll(&mut self.history_slide, &mut pane.terminal, g.pane, g.stream,
                    g.pointer, left, turn.cell_h as f64).0;
            }
        }
        if let Some(slide) = self.history_slide.take_if(|s| self.glide.is_none() && !same_scroll(s.pane, s.stream)) {
            slide.finish(tabs);
            self.redraw = true;
        }
        Continue(())
    }

    /// Answer an open question, or withdraw it.
    fn answer(&mut self, event: &InputEvent, keys: &mut Keys, turn: &Turn) -> Step {
        // Keep modifier releases paired with the original key presses.
        // Unrelated input cancels the prompt and follows normal dispatch.
        if let Some((_, deadline)) = self.pending_swap {
            let cancel = match event {
                InputEvent::Key(k) => k.is_press && !input::is_modifier_keysym(k.keysym),
                InputEvent::Mouse(MouseEvent::Move { .. }) => false,
                _ => true,
            };
            if cancel {
                self.pending_swap = None;
                self.toasts.retain(|t| t.show_until != deadline);
                self.redraw = true;
                if let InputEvent::Key(k) = event {
                    if k.action == KeyAction::Press && Instant::now() < deadline {
                        if !k.mods_alt && !k.mods_super && k.keysym == keysyms::KEY_Escape {
                            self.cancel.repeat = true;
                            return Break(Next);
                        }
                        // A preset may have its own direction keys outside the table.
                        keys.swap = keys.bindings.swap_choice(k).or_else(|| turn.shortcuts.swap_choice(k));
                    }
                }
            }
        }
        if self.pending_paste.is_some() {
            match event {
                InputEvent::Key(k) if !k.is_press || input::is_modifier_keysym(k.keysym)
                    || k.matches_binding(&keys.bindings.paste) => {}
                InputEvent::Mouse(MouseEvent::ButtonRelease { .. }
                    | MouseEvent::Move { .. }
                    | MouseEvent::ButtonPress { button: MouseButton::Middle, .. }) => {}
                _ => {
                    if let Some((_, deadline, _)) = self.pending_paste.take() {
                        self.toasts.retain(|t| t.show_until != deadline);
                        self.redraw = true;
                    }
                    if matches!(event, InputEvent::Key(k) if k.keysym == keysyms::KEY_Escape) {
                        self.cancel.repeat = true;
                        return Break(Next);
                    }
                }
            }
        }
        if let Some(close) = &mut self.pending_close {
            match event {
                InputEvent::Key(k) if !k.is_press => {
                    if k.keycode == close.key { close.released = true; }
                }
                InputEvent::Key(k) if input::is_modifier_keysym(k.keysym)
                    || k.matches_binding(&keys.bindings.close_tab) => {}
                InputEvent::Mouse(MouseEvent::Move { .. }
                    | MouseEvent::ButtonRelease { .. }) => {}
                _ => {
                    self.toasts.retain(|t| t.show_until != close.deadline);
                    self.pending_close = None;
                    self.redraw = true;
                    if matches!(event, InputEvent::Key(k) if k.keysym == keysyms::KEY_Escape) {
                        self.cancel.repeat = true;
                        return Break(Next);
                    }
                }
            }
        }
        Continue(())
    }

    /// Tell a modifier pressed alone from one used with something else.
    fn note_modifier(&mut self, event: &InputEvent, turn: &Turn) -> Step {
        match event {
            InputEvent::Key(raw) if !input::is_modifier_keysym(raw.keysym) =>
                self.modifier_used |= raw.is_press,
            InputEvent::Key(raw) if raw.action == KeyAction::Press =>
                self.modifier_used = false,
            // Fcitx takes a modifier press and release with nothing in
            // between for a tap, and Shift alone toggles the input method.
            InputEvent::Key(raw) if self.modifier_used && !raw.is_press => {
                if turn.ime.is_some_and(|ic| !ic.send_key(&raw.other_release())) {
                    return Break(Retry);
                }
                self.modifier_used = false;
            }
            InputEvent::Mouse(MouseEvent::ButtonPress { .. }
                | MouseEvent::Scroll { .. }) => self.modifier_used = true,
            _ => {}
        }
        Continue(())
    }

    /// Paste into the terminal or its search bar, or ask first. Returns whether to redraw.
    fn paste(&mut self, term: &mut Terminal, single_line: bool, turn: &Turn) -> bool {
        let offset = term.scroll_offset;
        let previous = self.pending_paste.take();
        if let Some((_, until, _)) = &previous {
            self.toasts.retain(|t| t.show_until != *until);
        }
        let confirmed = previous.as_ref().filter(|(pane, until, _)|
            *pane == turn.pane && *until > Instant::now()).map(|(_, _, text)| text);
        match term.paste_clipboard(single_line, turn.cfg.terminal.confirm_multiline_paste, confirmed) {
            Ok(Some(text)) => {
                let deadline = Instant::now() + Duration::from_secs(5);
                self.pending_paste = Some((turn.pane, deadline, text));
                self.toasts.push(overlay::Toast {
                    live: None,
                    owner: if turn.is_root { term.logged_in_uid() } else { None },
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
    }
}

/// In the cached frame only search highlights (tracked per pane) and the
/// stacking of panes, which matters when an image overflows into a
/// neighbor, depend on the focused pane. Re-render every pane only then.
fn redraw_for_focus_change(tab: &mut Tab) {
    if tab.panes.values().any(|pane| !pane.terminal.grid.image_placements.is_empty()) {
        tab.mark_all_dirty();
    }
}
