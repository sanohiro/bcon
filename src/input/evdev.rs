//! evdev input handling
//!
//! Use libinput + xkbcommon to read keyboard/mouse events directly from /dev/input/eventN.
//! Handle physical input on DRM console.

use anyhow::{anyhow, Result};
use input::event::device::DeviceEvent;
use input::event::keyboard::{KeyState, KeyboardEventTrait};
use input::event::pointer::{Axis, ButtonState, PointerEventTrait, PointerScrollEvent};
use input::event::gesture::{
    GestureEndEvent, GestureEventCoordinates, GestureEventTrait, GesturePinchEventTrait, GestureSwipeEvent,
    GesturePinchEvent, GestureHoldEvent,
};
use input::event::{Event, EventTrait, GestureEvent, PointerEvent};
use input::{Device as LibinputDevice, Libinput, LibinputInterface};
use log::{debug, info, warn};
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::{AsRawFd, OwnedFd};
use std::path::Path;
use std::time::{Duration, Instant};
use xkbcommon::xkb;
use xkbcommon::xkb::keysyms;

#[cfg(all(target_os = "linux", feature = "seatd"))]
use crate::session::SeatSession;
use std::cell::RefCell;
use std::rc::Rc;

use super::glide::Trail;
use crate::config::{self, KeyboardInputConfig, MouseConfig, TouchpadConfig};

// Borrow the already authorized descriptors only between libinput's open and
// close callbacks on this thread. Never reopen a node or hold it across suspend.
#[derive(Default, Clone)]
struct DeviceFds(Rc<RefCell<std::collections::HashMap<std::ffi::OsString, i32>>>);

impl DeviceFds {
    fn add(&self, path: &Path, fd: i32) {
        if let Some(name) = path.file_name() {
            self.0.borrow_mut().insert(name.into(), fd);
        }
    }

    fn remove(&self, fd: i32) {
        self.0.borrow_mut().retain(|_, n| *n != fd);
    }

    // Linux synthesizes key releases before device removal. libinput can
    // deliver a non-cancelled end while the MT slots are still occupied.
    fn disconnected(&self, device: &LibinputDevice) -> bool {
        let devices = self.0.borrow();
        let Some(&fd) = devices.get(std::ffi::OsStr::new(device.sysname())) else { return false };
        const BTN_TOUCH: usize = 330;
        const BITS: usize = usize::BITS as usize;
        let mut slots = [-1i32; 17];
        slots[0] = 0x39; // ABS_MT_TRACKING_ID
        let mut keys = [0usize; BTN_TOUCH / BITS + 1];
        // SAFETY: EVIOCGMTSLOTS and EVIOCGKEY sizes match the live buffers.
        let mt = nix::request_code_read!(b'E', 0x0a, std::mem::size_of_val(&slots));
        let key = nix::request_code_read!(b'E', 0x18, std::mem::size_of_val(&keys));
        if unsafe { libc::ioctl(fd, mt as _, slots.as_mut_ptr()) } < 0 {
            return std::io::Error::last_os_error().raw_os_error() == Some(libc::ENODEV);
        }
        if slots[1..].iter().filter(|id| **id >= 0).nth(1).is_none() { return false; }
        if unsafe { libc::ioctl(fd, key as _, keys.as_mut_ptr()) } < 0 {
            return std::io::Error::last_os_error().raw_os_error() == Some(libc::ENODEV);
        }
        keys[BTN_TOUCH / BITS] & (1 << (BTN_TOUCH % BITS)) == 0
    }
}

/// Every close of an evdev node waits about 10 ms for an RCU grace period,
/// and libinput also closes the devices it has no use for.
fn close_later(files: Vec<OwnedFd>) {
    // The files are dropped here if no thread can start.
    let _ = std::thread::Builder::new().name("input-close".into()).spawn(move || drop(files));
}

/// Open all devices at once and keep them open while libinput opens them
/// again one after the other. The kernel sleeps for 50 ms in the first open
/// of each USB mouse.
fn with_open_devices<T>(work: impl FnOnce() -> T) -> T {
    let nodes: Vec<_> = std::fs::read_dir("/dev/input").into_iter().flatten().flatten()
        .filter(|node| node.file_name().as_encoded_bytes().starts_with(b"event")).collect();
    let held = std::thread::scope(|scope| {
        let opens: Vec<_> = nodes.iter().filter_map(|node| std::thread::Builder::new().spawn_scoped(scope, || {
            OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY).open(node.path()).ok()
        }).ok()).collect();
        opens.into_iter().filter_map(|open| open.join().ok().flatten()).map(OwnedFd::from).collect()
    });
    let result = work();
    close_later(held);
    result
}

/// LibinputInterface implementation for libinput
struct InputInterface(DeviceFds);

impl LibinputInterface for InputInterface {
    fn open_restricted(&mut self, path: &Path, flags: i32) -> std::result::Result<OwnedFd, i32> {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .write((flags & libc::O_WRONLY != 0) || (flags & libc::O_RDWR != 0))
            .custom_flags(flags & !libc::O_WRONLY & !libc::O_RDWR & !libc::O_RDONLY);
        let f = crate::latency::input_open(path, || options.open(path))
            .map_err(|e| {
                warn!("Cannot open device: {:?}: {}", path, e);
                e.raw_os_error().unwrap_or(-libc::ENOENT)
            })?;
        self.0.add(path, f.as_raw_fd());
        Ok(OwnedFd::from(f))
    }

    fn close_restricted(&mut self, fd: OwnedFd) {
        self.0.remove(fd.as_raw_fd());
        close_later(vec![fd]);
    }
}

/// LibinputInterface implementation using libseat for device access
#[cfg(all(target_os = "linux", feature = "seatd"))]
struct SeatInputInterface {
    devices: DeviceFds,
    closes: std::sync::mpsc::Sender<OwnedFd>,
    session: Rc<RefCell<SeatSession>>,
}

#[cfg(all(target_os = "linux", feature = "seatd"))]
impl LibinputInterface for SeatInputInterface {
    fn open_restricted(&mut self, path: &Path, _flags: i32) -> std::result::Result<OwnedFd, i32> {
        let mut session = match self.session.try_borrow_mut() {
            Ok(session) => session,
            Err(_) => {
                // Avoid panicking if another part of the program temporarily
                // holds a mutable borrow. libinput may retry later.
                warn!("libseat: SeatSession busy while opening {:?}", path);
                return Err(-libc::EBUSY);
            }
        };
        match crate::latency::input_open(path, || session.open_device(path)) {
            Ok(fd) => {
                self.devices.add(path, fd.as_raw_fd());
                Ok(fd)
            }
            Err(e) => {
                warn!("libseat: Cannot open device {:?}: {}", path, e);
                Err(-libc::EACCES)
            }
        }
    }

    fn close_restricted(&mut self, fd: OwnedFd) {
        self.devices.remove(fd.as_raw_fd());
        if let Ok(mut session) = self.session.try_borrow_mut() {
            session.close_device(fd);
        } else {
            // Keep the consumer FD alive until dispatch can release it.
            let _ = self.closes.send(fd);
        }
    }
}

pub enum InputEvent {
    Key(RawKeyEvent),
    Mouse(MouseEvent),
}

/// Raw key event to send to IME
#[derive(Clone)]
pub struct RawKeyEvent {
    /// Original keypad symbol, before normalizing for local shortcuts and IME.
    pub keypad: Option<u32>,
    pub num_lock: bool,
    pub mods_super: bool,
    pub repeat_chord_changed: bool,
    pub alternate: Option<AlternateKeys>,
    pub keysym: u32,
    /// evdev keycode (no xkb offset)
    pub keycode: u32,
    /// xkb modifier state (STATE_MODS_EFFECTIVE)
    pub xkb_state: u32,
    /// Kitty modifier bits of the lock keys after this event.
    pub locks: u8,
    /// xkbcommon UTF-8 output
    pub utf8: smol_str::SmolStr,
    /// true=press/repeat, false=release (for backward compatibility)
    pub is_press: bool,
    /// Key action (Press, Repeat, Release)
    pub action: KeyAction,
    /// Shift active in the XKB effective state (honors xkb_options swaps)
    pub mods_shift: bool,
    /// libinput event time (CLOCK_MONOTONIC, µs); 0 for generated repeats
    pub time_usec: u64,
    /// Control active in the XKB effective state (honors xkb_options swaps)
    pub mods_ctrl: bool,
    /// Mod1/Alt active in the XKB effective state (honors xkb_options swaps)
    pub mods_alt: bool,
}

impl RawKeyEvent {
    /// Release of no particular key, sent with this event's modifier state.
    pub fn other_release(&self) -> Self {
        Self { keysym: 0, keycode: 0, utf8: Default::default(), alternate: None, keypad: None,
            is_press: false, action: KeyAction::Release, ..self.clone() }
    }

    /// Configured bindings use Ctrl, Shift and Alt only. A repeat must
    /// still match the original press, even though PTY text follows XKB.
    pub fn matches_binding(&self, keys: &crate::config::ParsedKeybinds) -> bool {
        self.binding_index(keys).is_some()
    }

    /// Position of the matching key in the configured list
    pub fn binding_index(&self, keys: &crate::config::ParsedKeybinds) -> Option<usize> {
        if self.mods_super || self.repeat_chord_changed { return None; }
        keys.bindings.iter().position(|key| self.binding_codes().any(|code|
            key.matches(self.mods_ctrl, self.mods_shift, self.mods_alt, code, self.keysym)))
    }

    /// US positions this key stands for in a binding. Punctuation moves
    /// between layouts, so follow the symbol on the key. Keep the US position
    /// too unless the key is labelled with other bindable punctuation or, as
    /// on JIS, with @ or ^, which have control codes of their own.
    pub fn binding_codes(&self) -> impl Iterator<Item = u32> {
        let label = self.alternate.filter(|_| self.keypad.is_none())
            .and_then(|keys| char::from_u32(keys.unshifted));
        let named = match label {
            Some('[') => Some(26),
            Some(']') => Some(27),
            Some('\\') => Some(43),
            Some('-') => Some(12),
            Some('=' | '+') => Some(13),
            Some(';') => Some(39),
            Some('\'') => Some(40),
            Some('`') => Some(41),
            Some(',') => Some(51),
            Some('.') => Some(52),
            Some('/') => Some(53),
            _ => None,
        };
        let moved = matches!(self.keycode, 12 | 13 | 26 | 27 | 39..=41 | 43 | 51..=53)
            && matches!(label, Some('[' | ']' | '\\' | '-' | '=' | '@' | '^' | ';' | '\'' | '`' | ',' | '.' | '/'));
        // Plus may share its key with other punctuation, as with ; on JIS.
        let plus = (named != Some(13) && label.is_some() && self.keysym == u32::from(b'+')).then_some(13);
        named.into_iter().chain(plus)
            .chain((!moved && ![named, plus].contains(&Some(self.keycode))).then_some(self.keycode))
    }

    /// Lowercase Latin letter of this key. Other scripts use the US position.
    pub fn latin_letter(&self) -> Option<char> {
        let physical = self.alternate.and_then(|keys| keys.physical);
        [Some(self.keysym), physical].into_iter().flatten().filter_map(char::from_u32)
            .find(char::is_ascii_alphabetic).map(|c| c.to_ascii_lowercase())
    }

    /// Hide on printable input, including shifted text, while leaving
    /// navigation keys and modified shortcuts usable with the pointer.
    pub fn is_typing(&self) -> bool {
        self.action == KeyAction::Press && !self.mods_ctrl && !self.mods_alt && !self.mods_super
            && self.utf8.chars().any(|ch| !ch.is_control())
    }

    fn chord(&self) -> (u32, bool, bool, bool, bool) {
        (self.keysym, self.mods_ctrl, self.mods_shift, self.mods_alt, self.mods_super)
    }
}

/// XKB-derived modifier state.
///
/// bcon intentionally takes Shift/Ctrl/Alt from xkbcommon instead of the raw
/// evdev modifier keycodes. Otherwise an option such as
/// `ctrl:swap_lalt_lctl` (physical Left Ctrl becomes Alt, physical Left Alt
/// becomes Control) would be visible in keysyms/UTF-8 but not in the flags
/// used by keybinds and PTY escape sequences. Keeping one
/// authoritative state also keeps repeats and IME forwarding consistent.
struct ModifierState {
    keymap: xkb::Keymap,
    state: xkb::State,
    shift_mod: xkb::ModIndex,
    ctrl_mod: xkb::ModIndex,
    alt_mod: xkb::ModIndex,
}

impl ModifierState {
    fn new(keymap: xkb::Keymap) -> Self {
        let shift_mod = keymap.mod_get_index("Shift");
        let ctrl_mod = keymap.mod_get_index("Control");
        let alt_mod = keymap.mod_get_index("Mod1");
        let state = xkb::State::new(&keymap);
        Self {
            keymap,
            state,
            shift_mod,
            ctrl_mod,
            alt_mod,
        }
    }

    #[cfg(test)]
    fn update_key(&mut self, keycode: xkb::Keycode, direction: xkb::KeyDirection) {
        self.state.update_key(keycode, direction);
    }

    fn leds(&self) -> input::Led {
        let mut leds = input::Led::empty();
        for (name, led) in [
            (xkb::LED_NAME_CAPS, input::Led::CAPSLOCK),
            (xkb::LED_NAME_NUM, input::Led::NUMLOCK),
            (xkb::LED_NAME_SCROLL, input::Led::SCROLLLOCK),
        ] {
            if self.state.led_name_is_active(name) { leds.insert(led); }
        }
        leds
    }

    fn import_locks(&mut self, flags: u8) {
        let mut locked = self.state.serialize_mods(xkb::STATE_MODS_LOCKED);
        for (name, led, bit) in [(xkb::MOD_NAME_CAPS, xkb::LED_NAME_CAPS, 4),
                                 (xkb::MOD_NAME_NUM, xkb::LED_NAME_NUM, 2)] {
            let Some(mask) = 1u32.checked_shl(self.keymap.mod_get_index(name)) else { continue };
            if (locked & mask != 0) == (flags & bit != 0) { continue; }
            // A custom keymap can use Mod2 for something unrelated to Num Lock.
            let mut probe = xkb::State::new(&self.keymap);
            probe.update_mask(0, 0, mask, 0, 0, 0);
            if probe.led_name_is_active(led) { locked ^= mask; }
        }
        let layout = self.state.serialize_layout(xkb::STATE_LAYOUT_LOCKED);
        self.state.update_mask(0, 0, locked, 0, 0, layout);
    }

    /// Current effective (depressed + latched + locked) modifiers.
    fn current(&self) -> (bool, bool, bool) {
        let active = |idx| {
            self.state
                .mod_index_is_active(idx, xkb::STATE_MODS_EFFECTIVE)
        };
        (
            active(self.shift_mod),
            active(self.ctrl_mod),
            active(self.alt_mod),
        )
    }

    fn serialize(&self) -> u32 {
        self.state.serialize_mods(xkb::STATE_MODS_EFFECTIVE)
    }

    /// Drop held and latched state after device removal or VT suspension.
    /// Locks (CapsLock, NumLock, locked layout group) are kept, since the
    /// user did not release them and the keyboard LEDs still show them.
    fn reset(&mut self) {
        let locked_mods = self.state.serialize_mods(xkb::STATE_MODS_LOCKED);
        let locked_layout = self.state.serialize_layout(xkb::STATE_LAYOUT_LOCKED);
        self.state = xkb::State::new(&self.keymap);
        self.state
            .update_mask(0, 0, locked_mods, 0, 0, locked_layout);
    }
}

/// Printable key identities carried across asynchronous IME forwarding.
#[derive(Debug, Clone, Copy)]
pub struct AlternateKeys {
    unshifted: u32,
    shifted: Option<u32>,
    physical: Option<u32>,
}

impl AlternateKeys {
    fn from_layout(mods: &ModifierState, code: u32, shift: bool) -> Option<Self> {
        // evdev positions on the standard PC-101 layout.
        let physical = match code {
            2..=13 => Some(b"1234567890-="[(code - 2) as usize]),
            16..=27 => Some(b"qwertyuiop[]"[(code - 16) as usize]),
            30..=41 => Some(b"asdfghjkl;'`"[(code - 30) as usize]),
            43..=53 => Some(b"\\zxcvbnm,./"[(code - 43) as usize]),
            57 => Some(b' '),
            86 => Some(b'<'), // ISO key beside left Shift
            // JIS Ro and Yen, ABNT and others have no US position.
            _ => None,
        }.map(u32::from);
        let key = xkb::Keycode::new(code.checked_add(8)?);
        let group = mods.state.key_get_layout(key);
        let symbol = |level| {
            let [sym] = mods.keymap.key_get_syms_by_level(key, group, level) else { return None };
            let cp = xkb::keysym_to_utf32(*sym);
            char::from_u32(cp).filter(|c| !c.is_control()).map(|_| cp)
        };
        let unshifted = symbol(0)?;
        Some(Self {
            unshifted,
            shifted: if shift { symbol(1).filter(|&c| c != unshifted) } else { None },
            physical: physical.filter(|&p| p != unshifted),
        })
    }
}

/// Refresh a key event's modifier flags from the current XKB state.
///
/// Used for both the initial press and generated repeats so a repeat can
/// never carry a stale Ctrl/Alt value from when the key was first pressed.
fn apply_current_mods(event: &mut RawKeyEvent, mods: &ModifierState) {
    let (shift, ctrl, alt) = mods.current();
    event.alternate = AlternateKeys::from_layout(mods, event.keycode, shift);
    event.num_lock = event.keypad.is_some() && mods.state.led_name_is_active(xkb::LED_NAME_NUM);
    event.mods_super = mods.state.mod_name_is_active(xkb::MOD_NAME_LOGO, xkb::STATE_MODS_EFFECTIVE);
    event.locks = crate::constants::kitty_locks(mods.serialize());
    event.mods_shift = shift;
    event.mods_ctrl = ctrl;
    event.mods_alt = alt;
}

/// Rebuild a held key's repeat from the current XKB state.
///
/// Keysym and UTF-8 must follow the modifiers as well as the flags: holding
/// Ctrl+A and then releasing Ctrl has to repeat "a", not the stale "\x01"
/// computed at the initial press.
fn refresh_repeat(event: &mut RawKeyEvent, mods: &ModifierState) {
    let pressed = event.chord();
    let xkb_keycode = xkb::Keycode::new(event.keycode.saturating_add(8));
    let raw = mods.state.key_get_one_sym(xkb_keycode).raw();
    event.keypad = kitty_keypad(raw).map(|_| raw);
    event.keysym = normalize_keypad_navigation(raw);
    event.utf8 = super::layout::key_utf8(&mods.state, xkb_keycode).into();
    event.xkb_state = mods.serialize();
    apply_current_mods(event, mods);
    event.repeat_chord_changed = pressed != event.chord();
}

// A diagonal two-finger drag often includes sideways drift. Keep intentional
// horizontal movement and always deliver the per-axis stop to clear fractions.
fn suppress_horizontal(x: f64, y: f64) -> bool {
    x != 0.0 && x.abs() <= y.abs()
}

#[test]
fn horizontal_drift_preserves_stops_and_sideways_swipes() {
    assert!(suppress_horizontal(-0.2, 1.0));
    assert!(suppress_horizontal(1.0, -1.0));
    assert!(!suppress_horizontal(0.0, 1.0));
    assert!(!suppress_horizontal(1.0, 0.0));
    assert!(!suppress_horizontal(-2.0, 0.5));
}

#[derive(PartialEq)]
enum PointerSource { Button, Wheel, Finger, Continuous }

enum Gesture {
    Swipe(Swipe),
    Pinch(f64),
}

#[derive(Default)]
struct Swipe {
    dx: f64,
    dy: f64,
    horizontal: Option<bool>,
    /// Greatest distance from the start, to either side.
    farthest: f64,
    trail: Trail,
}

impl Swipe {
    fn update(&mut self, time: u64, dx: f64, dy: f64) {
        self.dx += dx;
        self.dy += dy;
        self.farthest = self.farthest.max(self.dx.abs());
        self.trail.push(time, dx);
        // Ignore initial jitter. Once a vertical swipe is established,
        // a sideways turn must not redirect typing to another tab.
        if self.horizontal.is_none() && self.dx.abs().max(self.dy.abs()) >= 5.0 {
            self.horizontal = Some(self.dx.abs() >= self.dy.abs());
        }
    }

    /// Where the swipe would come to rest if it slowed by 0.3% per
    /// millisecond, as in GNOME Shell and niri. A pause before lifting counts.
    fn target(&mut self, lifted: u64) -> f64 {
        self.dx - self.trail.average(lifted) / 1000.0 / 0.997f64.ln()
    }
}

#[test]
fn tab_swipe_requires_horizontal_intent_and_a_horizontal_finish() {
    // Each leg moves at a steady pace in 10 ms steps, then the fingers rest.
    let swipe = |legs: &[(f64, f64, u64)], rest: u64, cancelled| {
        let (mut motion, mut time) = (Swipe::default(), 1_000_000);
        for &(x, y, ms) in legs {
            for _ in 0..ms / 10 {
                time += 10_000;
                motion.update(time, x * 10. / ms as f64, y * 10. / ms as f64);
            }
        }
        Gesture::Swipe(motion).finish(time + rest * 1000, cancelled)
    };
    let next = Some(GestureAction::SwipeNextTab);
    let previous = Some(GestureAction::SwipePrevTab);
    assert_eq!(swipe(&[(0., -10., 50), (-90., 0., 200)], 0, false), None);
    assert_eq!(swipe(&[(-10., 0., 50), (-80., 120., 200)], 0, false), None);
    assert_eq!(swipe(&[(100., 0., 200)], 0, true), None);
    assert_eq!(swipe(&[(0., 1., 10), (-90., 0., 200)], 0, false), next);
    assert_eq!(swipe(&[(0., -1., 10), (90., 0., 200)], 0, false), previous);
    // A slow, long swipe still counts after the fingers stop.
    assert_eq!(swipe(&[(-60., 0., 600)], 300, false), next);
    // A quick flick needs less distance, but not after a pause or a nudge.
    assert_eq!(swipe(&[(-30., 0., 60)], 0, false), next);
    assert_eq!(swipe(&[(-30., 0., 60)], 200, false), None);
    assert_eq!(swipe(&[(-12., 0., 40)], 0, false), None);
    // Moving back cancels at any speed and never selects the other neighbour.
    for (back, ms) in [(60., 60), (60., 400), (140., 90), (170., 90), (140., 400)] {
        assert_eq!(swipe(&[(-140., 0., 300), (back, 0., ms)], 0, false), None, "{back} in {ms} ms");
    }
    // Fingers often slip back a little while lifting.
    assert_eq!(swipe(&[(-140., 0., 200), (10., 0., 20)], 0, false), next);
    assert_eq!(swipe(&[(-50., 0., 100), (8., 0., 20)], 0, false), next);
}

impl Gesture {
    fn finish(self, time: u64, cancelled: bool) -> Option<GestureAction> {
        if cancelled { return None; }
        match self {
            Self::Swipe(mut swipe) if swipe.horizontal == Some(true) => {
                let (dx, target) = (swipe.dx, swipe.target(time));
                let returned = dx.abs() < swipe.farthest * 0.7;
                (!returned && dx.abs() > swipe.dy.abs() && dx.abs() > 20.0 && target * dx.signum() > 50.0).then_some(
                    if dx > 0.0 { GestureAction::SwipePrevTab } else { GestureAction::SwipeNextTab })
            }
            Self::Pinch(scale) if scale.is_finite() && scale > 0.0 && (scale - 1.0).abs() > 0.2 =>
                Some(GestureAction::PinchZoom(scale)),
            _ => None,
        }
    }
}

/// Mouse event
#[derive(Debug, Clone)]
pub enum MouseEvent {
    /// Mouse move (absolute coordinates after accumulation)
    Move { x: f64, y: f64 },
    /// Button press
    ButtonPress { button: MouseButton, x: f64, y: f64, stream: u64, time: u64 },
    /// Button release
    ButtonRelease { button: MouseButton, x: f64, y: f64 },
    /// Negative values scroll up or left. Local history uses lines.
    /// `release` holds the lines per second of fingers that left in motion,
    /// and how long ago they last moved.
    Scroll { axis: Axis, finger: bool, lines: f64, notches: f64, release: Option<(f64, Duration)>, x: f64, y: f64, stream: u64, at: Instant },
    /// Fingers rest on the touchpad (true) or stopped resting (false).
    Hold(bool),
    /// libinput was suspended after a dispatch error.
    Cancel,
    /// Gesture action (resolved from swipe/pinch)
    Gesture(GestureAction, LibinputDevice),
}

/// High-level gesture actions
#[derive(Debug, Clone, PartialEq)]
pub enum GestureAction {
    /// Pinch zoom: scale > 1.0 = zoom in, < 1.0 = zoom out
    PinchZoom(f64),
    /// 3-finger swipe left → next tab
    SwipeNextTab,
    /// 3-finger swipe right → previous tab
    SwipePrevTab,
}

/// Xterm button codes for the Linux pointer buttons we handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MouseButton {
    Left = 0,
    Middle = 1,
    Right = 2,
    Side = 128,
    Extra = 129,
}

impl MouseButton {
    fn from_evdev(code: u32) -> Option<Self> {
        match code {
            0x110 => Some(Self::Left),
            0x111 => Some(Self::Right),
            0x112 => Some(Self::Middle),
            0x113 => Some(Self::Side),
            0x114 => Some(Self::Extra),
            _ => None,
        }
    }
}

/// Name for log messages. `Device::name` panics unless it is UTF-8, and
/// the kernel cuts long names at a byte limit, even inside a character.
fn device_name(device: &LibinputDevice) -> String {
    use input::AsRaw;
    // SAFETY: libinput returns a C string that lives as long as the device.
    unsafe { std::ffi::CStr::from_ptr(input::ffi::libinput_device_get_name(device.as_raw_mut())) }
        .to_string_lossy().into_owned()
}

/// Apply the user's libinput settings to a device
fn configure_pointer(device: &mut LibinputDevice, mouse_config: &MouseConfig, pad: &TouchpadConfig) {
    // Only touchpads can tap. libinput has no other test for them.
    let touchpad = device.config_tap_finger_count() > 0;

    // Tap-to-click
    if touchpad {
        let name = device_name(device);
        if let Err(e) = device.config_tap_set_enabled(pad.tap_to_click) {
            warn!("Failed to set tap-to-click on '{}': {:?}", name, e);
        } else {
            info!(
                "Touchpad '{}': tap_to_click={}",
                name, pad.tap_to_click
            );
        }
    }

    // Natural scrolling
    if device.config_scroll_has_natural_scroll() {
        let name = device_name(device);
        let natural = if touchpad { pad.natural_scroll } else { mouse_config.wheel_natural_scroll };
        if let Err(e) = device.config_scroll_set_natural_scroll_enabled(natural) {
            warn!("Failed to set natural scroll on '{}': {:?}", name, e);
        } else if natural {
            info!("Pointer '{}': natural scrolling", name);
        }
    }

    // Disable-while-typing
    if device.config_dwt_is_available() {
        let name = device_name(device);
        if let Err(e) = device.config_dwt_set_enabled(pad.disable_while_typing) {
            warn!("Failed to set dwt on '{}': {:?}", name, e);
        } else if pad.disable_while_typing {
            info!("Touchpad '{}': disable_while_typing=true", name);
        }
    }

    if device.has_capability(input::DeviceCapability::Pointer) {
        for (setting, error) in apply_pointer_settings(device, mouse_config, pad, touchpad) {
            let name = device_name(device);
            if matches!(error, input::DeviceConfigError::Unsupported) {
                info!("'{name}' has no setting for {setting}");
            } else {
                warn!("Cannot set {setting} on '{name}': {error:?}");
            }
        }
    }
}

/// Apply the options a user can leave unset. Those return to the default of
/// the device, so removing a line from the config file takes effect at once.
/// Returns the configured options the device rejects.
fn apply_pointer_settings(
    device: &mut LibinputDevice, mouse: &MouseConfig, pad: &TouchpadConfig, touchpad: bool,
) -> Vec<(&'static str, input::DeviceConfigError)> {
    use input::{AccelProfile, ClickMethod, ScrollButtonLockState, ScrollMethod, SendEventsMode, TapButtonMap};
    let mut failed = Vec::new();
    let mut check = |setting, configured: bool, result: input::DeviceConfigResult| {
        if let (true, Err(error)) = (configured, result) { failed.push((setting, error)); }
    };
    let (speed, profile, left_handed, middle, method) = if touchpad {
        (pad.accel_speed, pad.accel_profile, pad.left_handed, pad.middle_emulation, pad.scroll_method)
    } else {
        (mouse.accel_speed, mouse.accel_profile, mouse.left_handed, mouse.middle_emulation, mouse.scroll_method)
    };

    if device.config_accel_is_available() {
        let profile_set = profile.is_some();
        let profile = profile.map(|profile| match profile {
            config::AccelProfile::Adaptive => AccelProfile::Adaptive,
            config::AccelProfile::Flat => AccelProfile::Flat,
        }).or_else(|| device.config_accel_default_profile());
        if let Some(profile) = profile {
            check("accel_profile", profile_set, device.config_accel_set_profile(profile));
        }
        let wanted = speed.filter(|speed| speed.is_finite()).map(|speed| speed.clamp(-1.0, 1.0));
        check("accel_speed", speed.is_some(),
            device.config_accel_set_speed(wanted.unwrap_or_else(|| device.config_accel_default_speed())));
    }
    if device.config_left_handed_is_available() {
        check("left_handed", left_handed.is_some(),
            device.config_left_handed_set(left_handed.unwrap_or_else(|| device.config_left_handed_default())));
    }
    if device.config_middle_emulation_is_available() {
        check("middle_emulation", middle.is_some(), device.config_middle_emulation_set_enabled(
            middle.unwrap_or_else(|| device.config_middle_emulation_default_enabled())));
    }

    if !touchpad {
        // Set the button first. A new method starts with the button it finds.
        let button = mouse.scroll_button.map(|button| match button {
            config::ScrollButton::Left => 0x110,
            config::ScrollButton::Right => 0x111,
            config::ScrollButton::Middle => 0x112,
            config::ScrollButton::Side => 0x113,
            config::ScrollButton::Extra => 0x114,
        });
        check("scroll_button", button.is_some(),
            device.config_scroll_set_button(button.unwrap_or_else(|| device.config_scroll_default_button())));
        let lock = match mouse.scroll_button_lock {
            Some(true) => ScrollButtonLockState::Enabled,
            Some(false) => ScrollButtonLockState::Disabled,
            None => device.config_scroll_default_button_lock(),
        };
        check("scroll_button_lock", mouse.scroll_button_lock.is_some(), device.config_scroll_set_button_lock(lock));
    }
    let wanted = method.map(|method| match method {
        config::ScrollMethod::None => ScrollMethod::NoScroll,
        config::ScrollMethod::TwoFinger => ScrollMethod::TwoFinger,
        config::ScrollMethod::Edge => ScrollMethod::Edge,
        config::ScrollMethod::OnButtonDown => ScrollMethod::OnButtonDown,
    }).or_else(|| device.config_scroll_default_method());
    if let Some(wanted) = wanted {
        check("scroll_method", method.is_some(), device.config_scroll_set_method(wanted));
    }

    if touchpad {
        let click = pad.click_method.map(|method| match method {
            config::ClickMethod::ButtonAreas => ClickMethod::ButtonAreas,
            config::ClickMethod::Clickfinger => ClickMethod::Clickfinger,
        }).or_else(|| device.config_click_default_method());
        if let Some(click) = click {
            check("click_method", pad.click_method.is_some(), device.config_click_set_method(click));
        }
        let map = pad.tap_button_map.map(|map| match map {
            config::TapButtonMap::LeftRightMiddle => TapButtonMap::LeftRightMiddle,
            config::TapButtonMap::LeftMiddleRight => TapButtonMap::LeftMiddleRight,
        }).or_else(|| device.config_tap_default_button_map());
        if let Some(map) = map {
            check("tap_button_map", pad.tap_button_map.is_some(), device.config_tap_set_button_map(map));
        }
        let drag = pad.tap_and_drag.unwrap_or_else(|| device.config_tap_default_drag_enabled());
        check("tap_and_drag", pad.tap_and_drag.is_some(), device.config_tap_set_drag_enabled(drag));
        let lock = pad.drag_lock.unwrap_or_else(|| device.config_tap_default_drag_lock_enabled());
        check("drag_lock", pad.drag_lock.is_some(), device.config_tap_set_drag_lock_enabled(lock));
        check("disabled_on_external_mouse", pad.disabled_on_external_mouse,
            device.config_send_events_set_mode(if pad.disabled_on_external_mouse {
                SendEventsMode::DISABLED_ON_EXTERNAL_MOUSE
            } else {
                SendEventsMode::ENABLED
            }));
    }
    failed
}

/// Multiplier for scrolling distances. Broken values keep the normal speed.
fn scroll_factor(factor: f64) -> f64 {
    if factor.is_finite() { factor.clamp(0.1, 10.0) } else { 1.0 }
}

/// evdev input management (keyboard + mouse)
pub struct EvdevKeyboard {
    /// libinput context
    input: Libinput,
    /// Devices are opened here, not by a seat manager.
    direct_access: bool,
    devices: DeviceFds,
    /// xkbcommon keymap and effective modifier state
    mods: ModifierState,
    /// libinput raw fd (for future poll/epoll integration)
    fd: i32,
    /// Mouse X coordinate (pixels)
    mouse_x: f64,
    /// Mouse Y coordinate (pixels)
    mouse_y: f64,
    /// Screen width (for mouse coordinate clamping)
    screen_width: f64,
    /// Screen height (for mouse coordinate clamping)
    screen_height: f64,
    /// Mouse speed multiplier
    mouse_speed: f64,
    pointers: usize,
    confirm_keyboards: usize,
    keyboards: Vec<LibinputDevice>,
    typing_keyboard: bool,
    retry_resume: Option<Instant>,
    pub user_activity: bool,
    pub display_keys: super::display_keys::DisplayKeys,
    /// Only the most recently pressed repeatable key can repeat.
    repeating: Option<(Instant, RawKeyEvent)>,
    /// Key repeat delay (ms)
    repeat_delay_ms: u64,
    /// Key repeat rate (ms)
    repeat_rate_ms: u64,
    // A device switch must not carry fractional scroll or click counts.
    stream: u64,
    source: Option<(LibinputDevice, PointerSource)>,
    /// Time of the last wheel event and whether it was vertical
    last_wheel: Option<(u64, bool)>,
    /// Vertical finger motion of the current two-finger scroll.
    trail: Trail,
    gesture: Option<(LibinputDevice, Gesture)>,
    /// Mouse/touchpad configuration, retained to apply to hotplugged devices
    mouse_config: MouseConfig,
    touchpad_config: TouchpadConfig,
    /// Configured Num Lock state until the first keyboard appears
    initial_numlock: Option<bool>,
    pointing_devices: Vec<LibinputDevice>,
    /// Display rotation in clockwise degrees (0/90/180/270).
    /// `mouse_x`/`mouse_y` are kept in *physical* framebuffer coordinates
    /// (libinput delivers events that way), and are transformed to *logical*
    /// coordinates at the moment events are emitted.
    rotation: u32,
}

fn is_typing_keyboard(device: &input::Device) -> bool {
    device.keyboard_has_key(30) == Ok(true) && device.keyboard_has_key(28) == Ok(true)
}

fn seat_transition(pressed: bool, count: u32) -> bool {
    count == u32::from(pressed)
}

fn stale_display_press(key: &RawKeyEvent, since: u64) -> bool {
    key.is_press && key.time_usec < since && check_vt_switch(key).is_none()
}

impl EvdevKeyboard {
    /// Initialize evdev input
    ///
    /// Create a libinput context in udev mode so devices added after startup
    /// (USB hotplug, uinput virtual devices, etc.) are picked up automatically.
    /// Existing devices and any later hotplug events are delivered as
    /// `DeviceEvent::Added` / `Removed` through `process_raw_events`.
    /// Set up keymap with xkbcommon.
    /// screen_width/height used for mouse coordinate clamping.
    pub fn new(
        screen_width: u32,
        screen_height: u32,
        kb_config: &KeyboardInputConfig,
        mouse_config: &MouseConfig,
        touchpad_config: &TouchpadConfig,
        #[cfg(all(target_os = "linux", feature = "seatd"))]
        session: Option<Rc<RefCell<SeatSession>>>,
        keymap: impl FnOnce() -> Result<xkb::Keymap>,
    ) -> Result<Self> {
        // Register the seat exactly once, including hotplug monitoring.
        crate::latency::startup_mark("libinput_start");
        let devices = DeviceFds::default();
        let direct = || (Libinput::new_with_udev(InputInterface(devices.clone())), "seat0".to_owned(), true);
        #[cfg(all(target_os = "linux", feature = "seatd"))]
        let (mut input, seat, direct_access) = if let Some(session) = session {
            let seat = session.borrow_mut().name().to_owned();
            let interface = SeatInputInterface {
                devices: devices.clone(),
                closes: session.borrow().close_queue(),
                session: session.clone(),
            };
            (Libinput::new_with_udev(interface), seat, false)
        } else {
            direct()
        };
        #[cfg(not(all(target_os = "linux", feature = "seatd")))]
        let (mut input, seat, direct_access) = direct();

        crate::latency::startup_mark("libinput_assign");
        let mut assign = || input.udev_assign_seat(&seat);
        if direct_access { with_open_devices(assign) } else { assign() }
            .map_err(|_| anyhow!("Failed to assign udev {seat} to libinput"))?;
        crate::latency::startup_mark("libinput");
        info!("evdev: libinput udev context initialized ({seat})");
        let fd = input.as_raw_fd();
        let flags = nix::fcntl::fcntl(fd, nix::fcntl::FcntlArg::F_GETFL)
            .map_err(|e| anyhow!("F_GETFL failed: {}", e))?;
        let mut flags = nix::fcntl::OFlag::from_bits_truncate(flags);
        flags.insert(nix::fcntl::OFlag::O_NONBLOCK);
        nix::fcntl::fcntl(fd, nix::fcntl::FcntlArg::F_SETFL(flags))
            .map_err(|e| anyhow!("F_SETFL failed: {}", e))?;

        let mods = ModifierState::new(keymap()?);
        info!("evdev keyboard initialized (repeat_delay={}ms, repeat_rate={}ms)",
            kb_config.repeat_delay, kb_config.repeat_rate);

        Ok(Self {
            input,
            direct_access,
            devices,
            mods,
            fd,
            mouse_x: screen_width as f64 / 2.0,
            mouse_y: screen_height as f64 / 2.0,
            screen_width: screen_width as f64,
            screen_height: screen_height as f64,
            mouse_speed: mouse_config.speed.max(0.1),

            pointers: 0,
            confirm_keyboards: 0,
            keyboards: Vec::new(),
            typing_keyboard: false,
            retry_resume: None,
            user_activity: false,
            display_keys: Default::default(),
            repeating: None,
            repeat_delay_ms: kb_config.repeat_delay,
            repeat_rate_ms: kb_config.repeat_rate,
            mouse_config: mouse_config.clone(),
            touchpad_config: touchpad_config.clone(),
            initial_numlock: kb_config.numlock,
            pointing_devices: Vec::new(),
            stream: 0,
            source: None,
            last_wheel: None,
            trail: Trail::default(),
            gesture: None,
            rotation: 0,
        })
    }

    /// Return libinput fd (for poll)
    pub fn fd(&self) -> i32 {
        self.fd
    }

    pub fn resize_display(&mut self, w: u32, h: u32, speed: f64) -> (f64, f64) {
        let (w, h) = (w.max(1), h.max(1));
        let speed = if speed.is_finite() { speed } else { 1. };
        (self.mouse_x, self.mouse_y) = panel_position(
            self.mouse_x * w as f64 / self.screen_width.max(1.),
            self.mouse_y * h as f64 / self.screen_height.max(1.), w as f64, h as f64);
        self.screen_width = w as f64;
        self.screen_height = h as f64;
        self.mouse_speed = if (speed - 1.).abs() <= f64::EPSILON {
            let height = if matches!(self.rotation, 90 | 270) {
                w
            } else {
                h
            };
            (height as f64 / 1080.).max(1.)
        } else {
            speed.max(0.1)
        };
        self.logical_mouse()
    }

    pub fn reload(&mut self, keyboard: &KeyboardInputConfig, mouse: &MouseConfig, touchpad: &TouchpadConfig) {
        if self.repeat_delay_ms != keyboard.repeat_delay || self.repeat_rate_ms != keyboard.repeat_rate {
            self.cancel_repeat();
            self.repeat_delay_ms = keyboard.repeat_delay;
            self.repeat_rate_ms = keyboard.repeat_rate;
        }
        self.mouse_config = mouse.clone();
        self.touchpad_config = touchpad.clone();
        self.resize_display(self.screen_width as u32, self.screen_height as u32, mouse.speed);
        for device in &mut self.pointing_devices { configure_pointer(device, mouse, touchpad); }
    }

    pub fn has_pointer(&self) -> bool {
        self.pointers != 0
    }

    pub fn can_confirm_display(&self) -> bool {
        self.confirm_keyboards > 0
    }

    /// Update the display rotation (0/90/180/270 clockwise).
    /// Affects how internal physical mouse coords are transformed before they
    /// are exposed to consumers via `MouseEvent`.
    pub fn set_rotation(&mut self, rotation: u32) {
        self.rotation = rotation;
    }

    /// Transform a physical (framebuffer-space) point to logical
    /// (application-space) coordinates according to `self.rotation`.
    ///
    /// Inverse of the rotation applied by the projection matrix in
    /// `gpu::shader::ortho_projection_rotated`, so a click at physical (px, py)
    /// lands on the same logical cell that the renderer drew there.
    #[inline]
    fn physical_to_logical(&self, px: f64, py: f64) -> (f64, f64) {
        physical_to_logical_point(
            px,
            py,
            self.screen_width,
            self.screen_height,
            self.rotation,
        )
    }

    /// Convenience wrapper that returns the current mouse position in logical
    /// coordinates.
    #[inline]
    pub fn logical_mouse(&self) -> (f64, f64) {
        self.physical_to_logical(self.mouse_x, self.mouse_y)
    }

    /// Return raw key events and mouse events
    ///
    /// Keyboard: Return `RawKeyEvent` (for input via IME)
    /// Mouse: Return `MouseEvent` (for selection and scrolling)
    pub fn process_raw_events(
        &mut self,
        events: &mut std::collections::VecDeque<InputEvent>,
        since: u64,
        preview: bool,
        mut kernel_flags: impl FnMut() -> Option<u8>,
    ) {
        if let Some(deadline) = self.retry_resume {
            if Instant::now() < deadline { return; }
            self.resume();
            if self.retry_resume.is_some() { return; }
        }
        if let Err(e) = self.input.dispatch() {
            if e.kind() == std::io::ErrorKind::Interrupted { return; }
            warn!("libinput dispatch error: {e}");
            self.suspend();
            events.push_back(InputEvent::Mouse(MouseEvent::Cancel));
            self.retry_resume = Some(Instant::now() + Duration::from_secs(1));
            return;
        }

        let mut sync_leds = false;
        while let Some(event) = self.input.next() {
            match event {
                Event::Keyboard(kb_event) => {
                    if let input::event::KeyboardEvent::Key(key_event) = kb_event {
                        let evdev_code = key_event.key();
                        let xkb_keycode = xkb::Keycode::new(evdev_code.saturating_add(8));
                        let key_state = key_event.key_state();

                        // Only the first press and final release on this seat
                        // change the logical state of a key shared by keyboards.
                        if !seat_transition(key_state == KeyState::Pressed, key_event.seat_key_count()) { continue; }

                        // Get keysym and UTF-8 (before state update)
                        let sym = self.mods.state.key_get_one_sym(xkb_keycode);
                        let utf8 = super::layout::key_utf8(&self.mods.state, xkb_keycode);
                        // IME (fcitx5) expects the modifier state *before*
                        // this event, following the X11 convention. Shift-tap
                        // toggles rely on the release carrying Shift.
                        let ime_state = self.mods.serialize();

                        // Update xkb state, then read the effective modifier
                        // flags. Reading after the update means the modifier
                        // key's own event already carries its new state, and
                        // options such as `ctrl:swap_lalt_lctl` apply to
                        // keybinds and PTY bytes as well as to keysyms.
                        let direction = match key_state {
                            KeyState::Pressed => xkb::KeyDirection::Down,
                            KeyState::Released => xkb::KeyDirection::Up,
                        };
                        sync_leds |= self.mods.state.update_key(xkb_keycode, direction) & xkb::STATE_LEDS != 0;

                        let action = match key_state {
                            KeyState::Pressed => KeyAction::Press,
                            KeyState::Released => KeyAction::Release,
                        };
                        let mut raw_event = RawKeyEvent {
                            alternate: None,
                            keypad: kitty_keypad(sym.raw()).map(|_| sym.raw()),
                            num_lock: false,
                            mods_super: false, repeat_chord_changed: false,
                            time_usec: key_event.time_usec(),
                            keysym: normalize_keypad_navigation(sym.raw()),
                            keycode: evdev_code,
                            xkb_state: ime_state,
                            locks: 0,
                            utf8: utf8.into(),
                            is_press: key_state == KeyState::Pressed,
                            action,
                            mods_shift: false,
                            mods_ctrl: false,
                            mods_alt: false,
                        };
                        apply_current_mods(&mut raw_event, &self.mods);
                        // Update XKB even for discarded input. Never arm a repeat
                        // or a shortcut from an old press queued across a modeset.
                        if stale_display_press(&raw_event, since) {
                            continue;
                        }
                        self.user_activity |= raw_event.is_press;
                        let prompt_key = preview && raw_event.is_press
                            && matches!(evdev_code, 1 | 88)
                            && !raw_event.mods_ctrl && !raw_event.mods_shift && !raw_event.mods_alt;
                        if !prompt_key && self.display_keys.event(&raw_event, Instant::now()) {
                            self.repeating = None;
                            continue;
                        }
                        // Respect XKB locks, layout switches and remapped modifiers.
                        if key_state == KeyState::Pressed {
                            if self.repeat_rate_ms != 0 && self.mods.keymap.key_repeats(xkb_keycode) {
                                let now = Instant::now();
                                self.repeating = now.checked_add(Duration::from_millis(self.repeat_delay_ms))
                                    .map(|first| (first, raw_event.clone()));
                            }
                        } else if self.repeating.as_ref().is_some_and(|(_, e)| e.keycode == evdev_code) {
                            self.repeating = None;
                        }

                        events.push_back(InputEvent::Key(raw_event));
                    }
                }
                Event::Pointer(ptr_event) => {
                    if ptr_event.time_usec() < since { continue; }
                    match ptr_event {
                        PointerEvent::Motion(m) => {
                            // Accumulate relative movement with speed multiplier.
                            // The motion is in screen terms; the position is
                            // kept in panel (physical) coordinates.
                            let (dx, dy) = logical_to_physical_delta(m.dx(), m.dy(), self.rotation);
                            (self.mouse_x, self.mouse_y) = panel_position(
                                self.mouse_x + dx * self.mouse_speed,
                                self.mouse_y + dy * self.mouse_speed,
                                self.screen_width, self.screen_height,
                            );
                            let (x, y) = self.logical_mouse();
                            events.push_back(InputEvent::Mouse(MouseEvent::Move { x, y }));
                        }
                        PointerEvent::MotionAbsolute(m) => {
                            // Absolute coordinates (touchpad, tablet, etc.)
                            (self.mouse_x, self.mouse_y) = panel_position(
                                m.absolute_x_transformed(self.screen_width as u32),
                                m.absolute_y_transformed(self.screen_height as u32),
                                self.screen_width, self.screen_height,
                            );
                            let (x, y) = self.logical_mouse();
                            events.push_back(InputEvent::Mouse(MouseEvent::Move { x, y }));
                        }
                        PointerEvent::Button(b) => {
                            if !seat_transition(b.button_state() == ButtonState::Pressed, b.seat_button_count()) { continue; }
                            let Some(button) = MouseButton::from_evdev(b.button()) else { continue };
                            let (x, y) = self.logical_mouse();
                            match b.button_state() {
                                ButtonState::Pressed => {
                                    self.user_activity = true;
                                    events.push_back(InputEvent::Mouse(MouseEvent::ButtonPress {
                                        button, x, y, time: b.time_usec(),
                                        stream: self.pointer_stream(b.device(), PointerSource::Button),
                                    }));
                                }
                                ButtonState::Released => {
                                    events.push_back(InputEvent::Mouse(MouseEvent::ButtonRelease {
                                        button,
                                        x,
                                        y,
                                    }));
                                }
                            }
                        }
                        scroll @ (PointerEvent::ScrollWheel(_) | PointerEvent::ScrollFinger(_)
                            | PointerEvent::ScrollContinuous(_)) => {
                            let (x, y) = self.logical_mouse();
                            self.user_activity = true;
                            let source = match &scroll {
                                PointerEvent::ScrollWheel(_) => PointerSource::Wheel,
                                PointerEvent::ScrollFinger(_) => PointerSource::Finger,
                                _ => PointerSource::Continuous,
                            };
                            let finger = source == PointerSource::Finger;
                            // Only touchpads report fingers, edge scrolling included.
                            let factor = scroll_factor(if finger {
                                self.touchpad_config.scroll_factor
                            } else {
                                self.mouse_config.scroll_factor
                            });
                            // Unlike finger scrolling, a wheel has no stop event.
                            // Split bursts by device time, even in a delayed dispatch.
                            if let PointerEvent::ScrollWheel(wheel) = &scroll {
                                // With a scroll factor the rest of a notch is not a leftover:
                                // dropping it would lose slow scrolling altogether.
                                let (now, vertical) = (wheel.time_usec(), wheel.has_axis(Axis::Vertical));
                                if self.last_wheel.replace((now, vertical)).is_some_and(|(at, axis)|
                                    now.wrapping_sub(at) > 500_000 && (factor == 1.0 || axis != vertical))
                                {
                                    self.source = None;
                                }
                            }
                            let previous = self.stream;
                            let stream = self.pointer_stream(scroll.device(), source);
                            if stream != previous { self.trail = Trail::default(); }
                            let age = crate::latency::monotonic_usec()
                                .map_or(0, |now| now.saturating_sub(scroll.time_usec()));
                            let now = Instant::now();
                            let at = now.checked_sub(Duration::from_micros(age)).unwrap_or(now);
                            for axis in [Axis::Vertical, Axis::Horizontal] {
                                let (notches, lines_per_notch) = match &scroll {
                                    PointerEvent::ScrollWheel(s) if s.has_axis(axis) =>
                                        (s.scroll_value_v120(axis) / 120.0, 3.0),
                                    PointerEvent::ScrollFinger(s) if s.has_axis(axis) => {
                                        let value = s.scroll_value(axis);
                                        if axis == Axis::Horizontal && s.has_axis(Axis::Vertical)
                                            && suppress_horizontal(value, s.scroll_value(Axis::Vertical)) {
                                            continue;
                                        }
                                        (value / 15.0, 1.0)
                                    }
                                    PointerEvent::ScrollContinuous(s) if s.has_axis(axis) =>
                                        (s.scroll_value(axis) / 15.0, 1.0),
                                    _ => continue,
                                };
                                // Finger/continuous scrolls end with a zero-valued stop event.
                                if notches.is_finite() && (notches != 0.0 || !matches!(scroll, PointerEvent::ScrollWheel(_))) {
                                    let mut release = None;
                                    if finger && axis == Axis::Vertical {
                                        // Rest and distance limits apply to libinput units.
                                        if notches == 0.0 {
                                            release = std::mem::take(&mut self.trail).release(scroll.time_usec())
                                                .map(|(speed, rest)| (speed / 15.0 * factor, rest));
                                        } else {
                                            self.trail.push(scroll.time_usec(), notches * 15.0);
                                        }
                                    }
                                    let notches = notches * factor;
                                    events.push_back(InputEvent::Mouse(MouseEvent::Scroll {
                                        axis, finger, lines: notches * lines_per_notch, notches, release, x, y, stream, at,
                                    }));
                                }
                            }
                        }
                        other => {
                            debug!("Unhandled pointer event: {:?}", other);
                        }
                    }
                }
                Event::Gesture(gesture_event) => {
                    let time = gesture_event.time_usec();
                    if time < since { continue; }
                    let device = gesture_event.device();
                    // One gesture owns the seat. A new begin supersedes the old
                    // sequence. Orphan updates and ends cannot trigger actions.
                    let cancelled = match gesture_event {
                        GestureEvent::Swipe(GestureSwipeEvent::Begin(b)) => {
                            self.gesture = (b.finger_count() == 3)
                                .then_some((device, Gesture::Swipe(Swipe::default())));
                            continue;
                        }
                        GestureEvent::Pinch(GesturePinchEvent::Begin(_)) => {
                            self.gesture = Some((device, Gesture::Pinch(1.0)));
                            continue;
                        }
                        GestureEvent::Hold(hold) => {
                            let resting = matches!(hold, GestureHoldEvent::Begin(_));
                            events.push_back(InputEvent::Mouse(MouseEvent::Hold(resting)));
                            continue;
                        }
                        _ if self.gesture.as_ref().is_none_or(|(owner, _)| *owner != device) => continue,
                        GestureEvent::Swipe(GestureSwipeEvent::Update(u)) => {
                            if let Some((_, Gesture::Swipe(swipe))) = &mut self.gesture {
                                swipe.update(time, u.dx(), u.dy());
                            }
                            continue;
                        }
                        GestureEvent::Pinch(GesturePinchEvent::Update(u)) => {
                            if let Some((_, Gesture::Pinch(scale))) = &mut self.gesture { *scale = u.scale(); }
                            continue;
                        }
                        GestureEvent::Swipe(GestureSwipeEvent::End(e))
                            if matches!(self.gesture, Some((_, Gesture::Swipe(_)))) => e.cancelled(),
                        GestureEvent::Pinch(GesturePinchEvent::End(e))
                            if matches!(self.gesture, Some((_, Gesture::Pinch(_)))) => e.cancelled(),
                        _ => continue,
                    };
                    if let Some(action) = self.gesture.take().and_then(|(_, g)| g.finish(time, cancelled)) {
                        if self.devices.disconnected(&device) { continue; }
                        events.push_back(InputEvent::Mouse(MouseEvent::Gesture(action, device)));
                    }
                }
                Event::Device(dev_event) => match dev_event {
                    DeviceEvent::Added(ev) => {
                        let mut device = ev.device();
                        debug!("Input device added: {:?}", device_name(&device));
                        if device.has_capability(input::DeviceCapability::Pointer) {
                            self.pointers += 1;
                            self.pointing_devices.push(device.clone());
                        }
                        if device.has_capability(input::DeviceCapability::Keyboard)
                            && device.keyboard_has_key(88) == Ok(true) {
                            self.confirm_keyboards += 1;
                        }
                        configure_pointer(&mut device, &self.mouse_config, &self.touchpad_config);
                        if device.has_capability(input::DeviceCapability::Keyboard) {
                            // Import before translating the first key in this batch.
                            if is_typing_keyboard(&device) && !self.keyboards.iter().any(is_typing_keyboard) {
                                let mut flags = kernel_flags();
                                if let Some(on) = self.initial_numlock.take() {
                                    flags = Some(flags.unwrap_or_else(|| self.keyboard_locks()) & !2 | u8::from(on) * 2);
                                }
                                if let Some(flags) = flags { self.mods.import_locks(flags); }
                            }
                            sync_leds = true;
                            self.keyboards.push(device);
                        }
                    }
                    DeviceEvent::Removed(ev) => {
                        debug!("Input device removed: {:?}", device_name(&ev.device()));
                        let removed = ev.device();
                        if removed.has_capability(input::DeviceCapability::Pointer) {
                            self.pointers = self.pointers.saturating_sub(1);
                            self.pointing_devices.retain(|device| device != &removed);
                        }
                        // Some backends emit a normal gesture end immediately
                        // before removal, even with fingers still down.
                        events.retain(|event| !matches!(event,
                            InputEvent::Mouse(MouseEvent::Gesture(_, owner)) if *owner == removed));
                        self.gesture.take_if(|(owner, _)| *owner == removed);
                        if let Some((_, PointerSource::Finger)) =
                            self.source.take_if(|(owner, _)| *owner == removed)
                        {
                            // A disappearing pad may never send its final axis stop.
                            let (x, y) = self.logical_mouse();
                            events.push_back(InputEvent::Mouse(MouseEvent::Scroll {
                                axis: Axis::Vertical, finger: true, lines: 0.0, notches: 0.0, release: None,
                                x, y, stream: self.stream, at: Instant::now(),
                            }));
                        }
                        // A mouse or touchpad going away (Bluetooth sleep)
                        // must not drop the modifiers held on the keyboard.
                        if !ev.device().has_capability(input::DeviceCapability::Keyboard) {
                            continue;
                        }
                        sync_leds = true;
                        self.keyboards.retain(|device| device != &ev.device());
                        if ev.device().keyboard_has_key(88) == Ok(true) {
                            self.confirm_keyboards = self.confirm_keyboards.saturating_sub(1);
                        }
                        // libinput sends releases before removal. Do not
                        // discard held keys on the other keyboards.
                        if self.keyboards.is_empty() {
                            self.repeating = None;
                            self.display_keys.reset();
                            self.mods.reset();
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }

        // Registering a new keyboard can reset the console LEDs on
        // existing devices too. Reapply locks once per batch, after removals.
        if sync_leds {
            // Power switches and media keys can also have Keyboard capability.
            self.typing_keyboard = self.keyboards.iter().any(is_typing_keyboard);
            let leds = self.mods.leds();
            for device in &mut self.keyboards { device.led_update(leds); }
        }

        // Generate key repeats
        let now = Instant::now();
        if let Some((next_repeat, event)) = &mut self.repeating {
            if now >= *next_repeat {
                // Generate repeat event, rebuilt from the current XKB state:
                // a modifier may have been pressed or released since the
                // original press.
                let mut repeat_event = event.clone();
                repeat_event.is_press = true; // Keep as true for backward compatibility
                repeat_event.action = KeyAction::Repeat; // Set proper action
                repeat_event.time_usec = 0;
                refresh_repeat(&mut repeat_event, &self.mods);
                events.push_back(InputEvent::Key(repeat_event));
                // Only a nonzero interval arms the timer.
                let repeat_interval = Duration::from_millis(self.repeat_rate_ms);
                // Update next repeat time
                let late = now.duration_since(*next_repeat).as_nanos() % repeat_interval.as_nanos();
                if let Some(next) = now.checked_add(repeat_interval - Duration::from_nanos(late as u64)) {
                    *next_repeat = next;
                } else {
                    self.repeating = None;
                }
            }
        }

    }

    pub fn mouse_modifiers(&self) -> super::pointer::MouseModifiers {
        let (shift, ctrl, alt) = self.mods.current();
        super::pointer::MouseModifiers { shift, ctrl, alt }
    }

    pub fn cancel_repeat(&mut self) {
        self.repeating = None;
    }

    pub fn cancel_key_repeat(&mut self, keycode: u32) {
        self.repeating.take_if(|(_, event)| event.keycode == keycode);
    }

    pub fn next_repeat(&self) -> Option<Instant> {
        self.repeating.as_ref().map(|(at, _)| *at)
    }

    /// Suspend libinput (call when VT switches away)
    ///
    /// This releases input devices so other VTs can use them.
    pub fn suspend(&mut self) {
        self.retry_resume = None;
        self.typing_keyboard = false;
        self.pointers = 0;
        self.confirm_keyboards = 0;
        info!("Suspending libinput");
        self.keyboards.clear();
        self.pointing_devices.clear();
        self.input.suspend();
        // Discard synthesized releases and removals before accepting a new seat.
        self.input.by_ref().for_each(drop);
        self.reset_transient_input();
    }

    /// Start a fresh click or scroll sequence when the device or source changes.
    fn pointer_stream(&mut self, device: LibinputDevice, kind: PointerSource) -> u64 {
        if self.source.as_ref().is_none_or(|(dev, source)| *dev != device || *source != kind) {
            self.stream = self.stream.wrapping_add(1);
            self.source = Some((device, kind));
        }
        self.stream
    }

    pub fn cancel_gesture(&mut self) {
        self.gesture = None;
    }

    /// Keep XKB locks, but cancel repeat, held modifiers and gestures.
    pub fn reset_transient_input(&mut self) {
        self.display_keys.reset();
        self.repeating = None;
        self.user_activity = false;
        self.cancel_gesture();
        self.source = None;
        self.mods.reset();
        let leds = self.mods.leds();
        for device in &mut self.keyboards { device.led_update(leds); }
    }

    /// Resume libinput (call when VT switches back)
    ///
    /// This re-acquires input devices.
    pub fn resume(&mut self) {
        info!("Resuming libinput");
        self.retry_resume = None;
        let mut resume = || self.input.resume();
        if let Err(e) = if self.direct_access { with_open_devices(resume) } else { resume() } {
            warn!("Failed to resume libinput: {e:?}, retrying");
            self.retry_resume = Some(Instant::now() + Duration::from_secs(1));
        }
    }

    pub fn init_keyboard_locks(&mut self, flags: u8) {
        self.mods.import_locks(flags);
        let leds = self.mods.leds();
        for device in &mut self.keyboards { device.led_update(leds); }
    }

    pub fn keyboard_locks(&self) -> u8 {
        let leds = self.mods.leds();
        u8::from(leds.contains(input::Led::CAPSLOCK)) * 4
            + u8::from(leds.contains(input::Led::NUMLOCK)) * 2
    }

    pub fn typing_available(&self) -> bool {
        self.typing_keyboard
    }

    pub fn resume_deadline(&self) -> Option<Instant> {
        self.retry_resume
    }
}

// Store a bounded position even for absolute devices. Otherwise the next
// relative motion must cross the off-screen distance before the cursor moves.
fn panel_position(x: f64, y: f64, width: f64, height: f64) -> (f64, f64) {
    let bound = |v: f64, size: f64| if v.is_nan() { 0. } else { v.clamp(0., (size - 1.).max(0.)) };
    (bound(x, width), bound(y, height))
}

pub(crate) fn physical_to_logical_point(
    px: f64,
    py: f64,
    width: f64,
    height: f64,
    rotation: u32,
) -> (f64, f64) {
    // Absolute devices can report the outer edge or coordinates outside the
    // active area. Clamp before rotation so the inverse never becomes negative.
    let (px, py) = panel_position(px, py, width, height);
    match rotation {
        90 => (py, width - 1.0 - px),
        180 => (width - 1.0 - px, height - 1.0 - py),
        270 => (height - 1.0 - py, px),
        _ => (px, py),
    }
}

/// Rotate a relative motion seen on screen into panel coordinates: the
/// inverse of the rotation in `physical_to_logical_point`.
fn logical_to_physical_delta(dx: f64, dy: f64, rotation: u32) -> (f64, f64) {
    match rotation {
        90 => (-dy, dx),
        180 => (-dx, -dy),
        270 => (dy, -dx),
        _ => (dx, dy),
    }
}

#[test]
fn bad_pointer_samples_cannot_poison_later_motion() {
    assert_eq!(panel_position(f64::NAN, f64::INFINITY, 0., 100.), (0., 99.));
}

#[test]
fn relative_motion_starts_at_the_visible_absolute_edge() {
    let (w, h) = (800., 600.);
    for (x, y, dx, dy) in [(800., 630., -0.5, -1.), (-4., -2., 0.5, 1.)] {
        let (px, py) = panel_position(x, y, w, h);
        for rotation in [0, 90, 180, 270] {
            let a = physical_to_logical_point(x, y, w, h, rotation);
            let b = physical_to_logical_point(px + dx, py + dy, w, h, rotation);
            assert_eq!(logical_to_physical_delta(b.0 - a.0, b.1 - a.1, rotation), (dx, dy));
        }
    }
}

#[test]
fn relative_motion_follows_the_rotated_screen() {
    let (w, h) = (800.0, 600.0);
    for rotation in [0, 90, 180, 270] {
        let start = (300.0, 200.0);
        for (dx, dy) in [(10.0, 0.0), (0.0, 10.0)] {
            let (px, py) = logical_to_physical_delta(dx, dy, rotation);
            let a = physical_to_logical_point(start.0, start.1, w, h, rotation);
            let b = physical_to_logical_point(start.0 + px, start.1 + py, w, h, rotation);
            assert_eq!((b.0 - a.0, b.1 - a.1), (dx, dy), "rotation {rotation}");
        }
    }
}

// evdev keycodes for F1-F12
const KEY_F1: u32 = 59;
const KEY_F2: u32 = 60;
const KEY_F3: u32 = 61;
const KEY_F4: u32 = 62;
const KEY_F5: u32 = 63;
const KEY_F6: u32 = 64;
const KEY_F7: u32 = 65;
const KEY_F8: u32 = 66;
const KEY_F9: u32 = 67;
const KEY_F10: u32 = 68;
const KEY_F11: u32 = 87;
const KEY_F12: u32 = 88;

/// Check if key event is a VT switch request (Ctrl+Alt+Fn)
/// Returns the target VT number (1-12) if it is a VT switch.
///
/// Ctrl/Alt are the XKB-effective modifiers, so an `xkb_options` swap such as
/// `ctrl:swap_lalt_lctl` is honored: the usual physical Ctrl+Alt+Fn still has
/// both modifiers active and continues to switch VTs.
pub fn check_vt_switch(event: &RawKeyEvent) -> Option<u16> {
    // Only on a real key press with Ctrl+Alt held: a repeat of a key held
    // from before Ctrl+Alt went down must not switch VTs.
    if event.action != KeyAction::Press || !event.mods_ctrl || !event.mods_alt {
        return None;
    }

    vt_for_function_key(event.keycode)
}

// Shared with config diagnostics so a reserved shortcut is never missed.
pub(crate) fn vt_for_function_key(keycode: u32) -> Option<u16> {
    match keycode {
        KEY_F1 => Some(1),
        KEY_F2 => Some(2),
        KEY_F3 => Some(3),
        KEY_F4 => Some(4),
        KEY_F5 => Some(5),
        KEY_F6 => Some(6),
        KEY_F7 => Some(7),
        KEY_F8 => Some(8),
        KEY_F9 => Some(9),
        KEY_F10 => Some(10),
        KEY_F11 => Some(11),
        KEY_F12 => Some(12),
        _ => None,
    }
}

/// Whether a keysym is a modifier or lock key (Shift, Ctrl, Alt, Super,
/// CapsLock, NumLock, AltGr, ...). Pressing one alone is not text input.
pub fn is_modifier_keysym(raw: u32) -> bool {
    matches!(raw, 0xffe1..=0xffee | 0xfe01..=0xfe13)
        || raw == keysyms::KEY_Num_Lock
        || raw == keysyms::KEY_Mode_switch
}

/// NumLock-off keypad keys have distinct XKB keysyms, but their navigation
/// behavior should match the dedicated keys in bcon and in terminal apps.
fn normalize_keypad_navigation(raw: u32) -> u32 {
    match raw {
        keysyms::KEY_KP_Up => keysyms::KEY_Up,
        keysyms::KEY_KP_Down => keysyms::KEY_Down,
        keysyms::KEY_KP_Left => keysyms::KEY_Left,
        keysyms::KEY_KP_Right => keysyms::KEY_Right,
        keysyms::KEY_KP_Home => keysyms::KEY_Home,
        keysyms::KEY_KP_End => keysyms::KEY_End,
        keysyms::KEY_KP_Prior => keysyms::KEY_Page_Up,
        keysyms::KEY_KP_Next => keysyms::KEY_Page_Down,
        keysyms::KEY_KP_Insert => keysyms::KEY_Insert,
        keysyms::KEY_KP_Delete => keysyms::KEY_Delete,
        // Shift+Tab: the Shift that selects this keysym is still reported.
        keysyms::KEY_ISO_Left_Tab => keysyms::KEY_Tab,
        _ => raw,
    }
}

/// C0 control byte for Ctrl+`ch`, as xterm sends it.
fn ctrl_byte(ch: char) -> Option<u8> {
    match ch {
        'a'..='z' | 'A'..='Z' => Some(ch.to_ascii_uppercase() as u8 - b'@'),
        '@' | '[' | '\\' | ']' | '^' | '_' => Some(ch as u8 - b'@'),
        ' ' | '2' => Some(0),
        '/' => Some(0x1f),
        '?' => Some(0x7f),
        _ => None,
    }
}

/// Convert keysym to terminal escape sequence
pub fn keysym_to_bytes(sym: xkb::Keysym, utf8: &str) -> Vec<u8> {
    let raw = normalize_keypad_navigation(sym.raw());
    match raw {
        // Control keys
        _ if raw == keysyms::KEY_Return || raw == keysyms::KEY_KP_Enter => vec![b'\r'],
        _ if raw == keysyms::KEY_BackSpace => vec![0x7f],
        _ if sym.raw() == keysyms::KEY_ISO_Left_Tab => b"\x1b[Z".to_vec(),
        _ if raw == keysyms::KEY_Tab => vec![b'\t'],
        _ if raw == keysyms::KEY_Escape => vec![0x1b],

        // Cursor keys
        _ if raw == keysyms::KEY_Up => b"\x1b[A".to_vec(),
        _ if raw == keysyms::KEY_Down => b"\x1b[B".to_vec(),
        _ if raw == keysyms::KEY_Right => b"\x1b[C".to_vec(),
        _ if raw == keysyms::KEY_Left => b"\x1b[D".to_vec(),

        // Navigation
        _ if raw == keysyms::KEY_Home => b"\x1b[H".to_vec(),
        _ if raw == keysyms::KEY_End => b"\x1b[F".to_vec(),
        _ if raw == keysyms::KEY_Insert => b"\x1b[2~".to_vec(),
        _ if raw == keysyms::KEY_Delete => b"\x1b[3~".to_vec(),
        _ if raw == keysyms::KEY_Page_Up => b"\x1b[5~".to_vec(),
        _ if raw == keysyms::KEY_Page_Down => b"\x1b[6~".to_vec(),

        // Function keys
        _ if raw == keysyms::KEY_F1 => b"\x1bOP".to_vec(),
        _ if raw == keysyms::KEY_F2 => b"\x1bOQ".to_vec(),
        _ if raw == keysyms::KEY_F3 => b"\x1bOR".to_vec(),
        _ if raw == keysyms::KEY_F4 => b"\x1bOS".to_vec(),
        _ if raw == keysyms::KEY_F5 => b"\x1b[15~".to_vec(),
        _ if raw == keysyms::KEY_F6 => b"\x1b[17~".to_vec(),
        _ if raw == keysyms::KEY_F7 => b"\x1b[18~".to_vec(),
        _ if raw == keysyms::KEY_F8 => b"\x1b[19~".to_vec(),
        _ if raw == keysyms::KEY_F9 => b"\x1b[20~".to_vec(),
        _ if raw == keysyms::KEY_F10 => b"\x1b[21~".to_vec(),
        _ if raw == keysyms::KEY_F11 => b"\x1b[23~".to_vec(),
        _ if raw == keysyms::KEY_F12 => b"\x1b[24~".to_vec(),

        // Ignore modifier keys (don't generate characters by themselves)
        _ if raw == keysyms::KEY_Shift_L
            || raw == keysyms::KEY_Shift_R
            || raw == keysyms::KEY_Control_L
            || raw == keysyms::KEY_Control_R
            || raw == keysyms::KEY_Alt_L
            || raw == keysyms::KEY_Alt_R
            || raw == keysyms::KEY_Super_L
            || raw == keysyms::KEY_Super_R
            || raw == keysyms::KEY_Caps_Lock
            || raw == keysyms::KEY_Num_Lock =>
        {
            vec![]
        }

        // Normal characters: use xkbcommon UTF-8 output directly
        _ => {
            if !utf8.is_empty() {
                utf8.as_bytes().to_vec()
            } else {
                vec![]
            }
        }
    }
}

/// Key action (press, repeat, release)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyAction {
    #[default]
    Press,
    Repeat,
    Release,
}

/// Terminal keyboard configuration
#[derive(Debug, Clone, Copy, Default)]
pub struct KeyboardConfig {
    pub mods_super: bool,
    /// Kitty modifier bits of Caps Lock (64) and Num Lock (128)
    pub locks: u8,
    pub alternate: Option<AlternateKeys>,
    /// DECCKM: Application cursor keys mode
    pub application_cursor_keys: bool,
    pub application_keypad: bool,
    pub delete_sends_del: bool,
    pub backarrow_sends_bs: bool,
    pub linefeed_newline: bool,
    /// modifyOtherKeys level (0=off, 1=most, 2=all)
    pub modify_other_keys: u8,
    /// Kitty keyboard protocol flags
    /// Bit 0: Disambiguate escape codes
    /// Bit 1: Report event types (press/repeat/release)
    /// Bit 2: Report alternate keys (shifted_key:alternate_key)
    /// Bit 3: Report all keys as CSI u
    /// Bit 4: Report associated text
    pub kitty_flags: u32,
    /// Current key action (for event type reporting)
    pub key_action: KeyAction,
}

fn kitty_keypad(raw: u32) -> Option<u32> {
    Some(match raw {
        keysyms::KEY_KP_0..=keysyms::KEY_KP_9 => 57399 + raw - keysyms::KEY_KP_0,
        keysyms::KEY_KP_Decimal => 57409,
        keysyms::KEY_KP_Divide => 57410,
        keysyms::KEY_KP_Multiply => 57411,
        keysyms::KEY_KP_Subtract => 57412,
        keysyms::KEY_KP_Add => 57413,
        keysyms::KEY_KP_Enter => 57414,
        keysyms::KEY_KP_Equal => 57415,
        keysyms::KEY_KP_Separator => 57416,
        keysyms::KEY_KP_Left => 57417,
        keysyms::KEY_KP_Right => 57418,
        keysyms::KEY_KP_Up => 57419,
        keysyms::KEY_KP_Down => 57420,
        keysyms::KEY_KP_Prior => 57421,
        keysyms::KEY_KP_Next => 57422,
        keysyms::KEY_KP_Home => 57423,
        keysyms::KEY_KP_End => 57424,
        keysyms::KEY_KP_Insert => 57425,
        keysyms::KEY_KP_Delete => 57426,
        keysyms::KEY_KP_Begin => 57427,
        _ => return None,
    })
}

/// Modifier key bitmask (xterm compatible)
impl KeyboardConfig {
    /// Modifiers that only the Kitty protocol reports. The lock keys need
    /// flag 8: programs that only ask for disambiguation get plain arrows
    /// and keypad keys with Num Lock on.
    fn kitty_modifiers(&self) -> u8 {
        8 * u8::from(self.mods_super && self.kitty_flags & 9 != 0)
            + if self.kitty_flags & 8 != 0 { self.locks } else { 0 }
    }
}

fn modifier_code(ctrl: bool, alt: bool, shift: bool) -> u8 {
    let mut code = 1u8; // Base value
    if shift {
        code += 1;
    }
    if alt {
        code += 2;
    }
    if ctrl {
        code += 4;
    }
    code
}

/// Convert keysym to bytes considering modifiers and terminal settings
///
/// - DECCKM: Application cursor mode (SS3 format)
/// - Modifiers: CSI 1;{mod}X format
/// - Kitty keyboard: CSI u format
pub fn keysym_to_bytes_with_mods(
    sym: xkb::Keysym,
    utf8: &str,
    ctrl: bool,
    alt: bool,
    shift: bool,
    config: &KeyboardConfig,
) -> Vec<u8> {
    let original = sym.raw();
    let raw = normalize_keypad_navigation(original);
    let sym = xkb::Keysym::new(raw);
    let mod_code = modifier_code(ctrl, alt, shift) + config.kitty_modifiers();
    let has_mods = mod_code > 1;

    // Kitty keyboard protocol
    // flags & 1 = disambiguate escape codes
    // flags & 2 = report event types
    // flags & 8 = report all keys as escape codes (CSI u for everything)
    let kitty_disambiguate = config.kitty_flags & 1 != 0;
    let kitty_report_events = config.kitty_flags & 2 != 0;
    let kitty_all_keys = config.kitty_flags & 8 != 0;
    let release = config.key_action == KeyAction::Release;
    if release && !kitty_report_events {
        return Vec::new();
    }
    if (kitty_disambiguate || kitty_all_keys) && kitty_keypad(original).is_some() {
        if let Some(bytes) = encode_kitty_keyboard(original, ctrl, alt, shift, config, utf8) {
            return bytes;
        }
    }
    // Only unmodified legacy keypad keys use DEC application sequences.
    if config.application_keypad && !has_mods && !config.mods_super && config.kitty_flags == 0 {
        let suffix = match original {
            keysyms::KEY_KP_Insert => b'p',
            keysyms::KEY_KP_End => b'q',
            keysyms::KEY_KP_Down => b'r',
            keysyms::KEY_KP_Next => b's',
            keysyms::KEY_KP_Left => b't',
            keysyms::KEY_KP_Begin => b'u',
            keysyms::KEY_KP_Right => b'v',
            keysyms::KEY_KP_Home => b'w',
            keysyms::KEY_KP_Up => b'x',
            keysyms::KEY_KP_Prior => b'y',
            keysyms::KEY_KP_Delete => b'n',
            keysyms::KEY_KP_Enter => b'M',
            keysyms::KEY_KP_Equal => b'X',
            keysyms::KEY_KP_Multiply..=keysyms::KEY_KP_9 => b'j' + (original - keysyms::KEY_KP_Multiply) as u8,
            _ => 0,
        };
        if suffix != 0 { return vec![0x1b, b'O', suffix]; }
    }
    if let Some((mut code, mut suffix)) = functional_key(raw) {
        let enhanced = kitty_disambiguate || kitty_report_events || kitty_all_keys;
        if !enhanced && !has_mods && config.delete_sends_del && raw == keysyms::KEY_Delete {
            return vec![0x7f];
        }
        if enhanced && raw == keysyms::KEY_F3 {
            (code, suffix) = (13, '~'); // CSI R is reserved for cursor position reports.
        }
        if kitty_report_events && config.key_action != KeyAction::Press {
            let event = if release { 3 } else { 2 };
            return format!("\x1b[{code};{mod_code}:{event}{suffix}").into_bytes();
        }
        if has_mods {
            return format!("\x1b[{code};{mod_code}{suffix}").into_bytes();
        }
        if suffix == '~' {
            return format!("\x1b[{code}~").into_bytes();
        }
        let ss3 = !enhanced && (config.application_cursor_keys
            || (keysyms::KEY_F1..=keysyms::KEY_F4).contains(&raw));
        return vec![0x1b, if ss3 { b'O' } else { b'[' }, suffix as u8];
    }
    if kitty_disambiguate || kitty_all_keys || (kitty_report_events && raw == keysyms::KEY_Escape) {
        if let Some(bytes) = encode_kitty_keyboard(raw, ctrl, alt, shift, config, utf8) {
            return bytes;
        }
    }
    if release { return Vec::new(); }

    // Consult the keysym before legacy Ctrl/Alt translation loses the
    // printable character. Level one preserves standard control bindings.
    if config.modify_other_keys != 0 && has_mods && config.kitty_flags == 0 {
        let code = xkb::keysym_to_utf32(sym);
        let special = matches!(code, 8 | 9 | 13 | 27 | 127);
        // Level one leaves chords with a standard control code alone.
        let control = utf8.starts_with(|c: char| c.is_control())
            || char::from_u32(code).is_some_and(|c| ctrl_byte(c).is_some() || matches!(c, '3'..='8'));
        if (config.modify_other_keys >= 2 && (special || code == 32 || (code > 32 && (ctrl || alt))))
            || (raw == keysyms::KEY_Return && (ctrl || shift)) || (raw == keysyms::KEY_Tab && ctrl)
            || (ctrl && code >= 32 && raw < 0x100 && ((shift && code != 32) || !control))
        {
            return format!("\x1b[27;{mod_code};{code}~").into_bytes();
        }
    }

    // Ctrl and DECBKM each switch legacy Backspace between DEL and BS, as in xterm.
    if raw == keysyms::KEY_BackSpace && (ctrl != config.backarrow_sends_bs) {
        return if alt { vec![0x1b, 0x08] } else { vec![0x08] };
    }

    // LNM affects legacy Return only. Negotiated reports above already
    // encode the key, including a distinct keypad Enter when requested.
    if config.linefeed_newline && matches!(raw, keysyms::KEY_Return | keysyms::KEY_KP_Enter) {
        return if alt { b"\x1b\r\n".to_vec() } else { b"\r\n".to_vec() };
    }

    // Shift+Tab is back-tab (CBT) in xterm.
    if raw == keysyms::KEY_Tab && shift {
        return if alt { b"\x1b\x1b[Z".to_vec() } else { b"\x1b[Z".to_vec() };
    }

    // Ctrl + letter or symbol gives a C0 control byte, ESC-prefixed with Alt.
    // Use the keysym: xkb's text is already a control byte (or, on the IME
    // ForwardKey path, the bare character). Keypad keysyms are not ASCII and
    // keep their digits.
    if ctrl {
        let ch = char::from_u32(raw).filter(char::is_ascii);
        let code = ch.filter(|ch| !shift || !ch.is_ascii_alphabetic()).and_then(ctrl_byte);
        if let Some(code) = code {
            return if alt { vec![0x1b, code] } else { vec![code] };
        }
    }

    // Alt + character (ESC prefix)
    if alt {
        let base = keysym_to_bytes(sym, utf8);
        if !base.is_empty() {
            let mut result = vec![0x1b];
            result.extend(base);
            return result;
        }
    }

    // Default: normal processing without modifiers
    keysym_to_bytes(sym, utf8)
}

/// Extended terminfo names use no suffix for Shift and the xterm
/// modifier parameter for other combinations of Shift, Alt and Control.
pub(crate) fn navigation_capability(name: &str) -> Option<String> {
    let (key, modifier) = match name.as_bytes() {
        [key @ .., digit @ b'3'..=b'8'] => (key, digit - b'0'),
        key => (key, 2),
    };
    let raw = match key {
        b"kLFT" => keysyms::KEY_Left,
        b"kRIT" => keysyms::KEY_Right,
        b"kDN" => keysyms::KEY_Down,
        b"kUP" => keysyms::KEY_Up,
        b"kHOM" => keysyms::KEY_Home,
        b"kEND" => keysyms::KEY_End,
        b"kIC" => keysyms::KEY_Insert,
        b"kDC" => keysyms::KEY_Delete,
        b"kPRV" => keysyms::KEY_Page_Up,
        b"kNXT" => keysyms::KEY_Page_Down,
        _ => return None,
    };
    let (code, suffix) = functional_key(raw)?;
    Some(format!("\x1b[{code};{modifier}{suffix}"))
}

/// Numeric parameter and final byte shared by legacy CSI and Kitty function keys.
fn functional_key(raw: u32) -> Option<(u8, char)> {
    Some(match raw {
        keysyms::KEY_Up => (1, 'A'),
        keysyms::KEY_Down => (1, 'B'),
        keysyms::KEY_Right => (1, 'C'),
        keysyms::KEY_Left => (1, 'D'),
        keysyms::KEY_Home => (1, 'H'),
        keysyms::KEY_End => (1, 'F'),
        keysyms::KEY_Insert => (2, '~'),
        keysyms::KEY_Delete => (3, '~'),
        keysyms::KEY_Page_Up => (5, '~'),
        keysyms::KEY_Page_Down => (6, '~'),
        keysyms::KEY_F1 => (1, 'P'),
        keysyms::KEY_F2 => (1, 'Q'),
        keysyms::KEY_F3 => (1, 'R'),
        keysyms::KEY_F4 => (1, 'S'),
        keysyms::KEY_F5 => (15, '~'),
        keysyms::KEY_F6 => (17, '~'),
        keysyms::KEY_F7 => (18, '~'),
        keysyms::KEY_F8 => (19, '~'),
        keysyms::KEY_F9 => (20, '~'),
        keysyms::KEY_F10 => (21, '~'),
        keysyms::KEY_F11 => (23, '~'),
        keysyms::KEY_F12 => (24, '~'),
        _ => return None,
    })
}

/// Kitty keyboard protocol encoding (CSI u format)
/// all_keys: if true (flags & 8), report all keys including plain letters
/// report_events: if true (flags & 2), include event type (press/repeat/release)
///
/// Flag 1 (disambiguate) affects:
/// - Escape key (always CSI u)
/// - Ctrl+key, Alt+key, Ctrl+Alt+key, Shift+Alt+key combinations
/// - Enter/Tab/Backspace only WITH modifiers (without modifiers, keep legacy for shell compat)
///
/// Flag 2 (report events) affects:
/// - Adds event type after modifiers: CSI code ; mods:event_type u
/// - Event types: 1=press, 2=repeat, 3=release
///
/// Flag 8 (all keys) affects:
/// - All keys including functional keys (arrows, F-keys) and plain text
fn encode_kitty_keyboard(
    raw: u32,
    ctrl: bool,
    alt: bool,
    shift: bool,
    config: &KeyboardConfig,
    utf8_input: &str,
) -> Option<Vec<u8>> {
    let all_keys = config.kitty_flags & 8 != 0;
    let report_events = config.kitty_flags & 2 != 0;
    let action = config.key_action;
    let super_key = config.mods_super && config.kitty_flags & 9 != 0;
    let mod_code = modifier_code(ctrl, alt, shift) + config.kitty_modifiers();
    let has_mods = mod_code > 1;
    let disambiguate_mods = ctrl || alt || super_key;

    // Event type encoding: 1=press, 2=repeat, 3=release
    let event_type = match action {
        KeyAction::Press => 1,
        KeyAction::Repeat => 2,
        KeyAction::Release => 3,
    };

    // Helper to format the modifier+event part
    // Format: mods or mods:event_type
    let format_mods = |mods: u8| -> String {
        if report_events && action != KeyAction::Press {
            // Include event type for repeat/release
            format!("{}:{}", mods, event_type)
        } else {
            format!("{}", mods)
        }
    };

    if let Some(code) = kitty_keypad(raw) {
        // Disambiguation only covers keypad keys that produce no text.
        // Digits and operators stay text until every key is reported.
        let text_key = (57399..=57416).contains(&code) && code != 57414;
        if text_key && !all_keys && !disambiguate_mods && !(report_events && action == KeyAction::Release) {
            return None;
        }
        let suffix = if code == 57427 { '~' } else { 'u' };
        let text = all_keys && config.kitty_flags & 16 != 0 && action != KeyAction::Release
            && !disambiguate_mods && !utf8_input.is_empty() && !utf8_input.chars().any(char::is_control);
        let mut out = format!("\x1b[{code}");
        if text || has_mods || (report_events && action != KeyAction::Press) {
            out.push(';');
            out.push_str(&format_mods(mod_code));
        }
        if text {
            for (i, ch) in utf8_input.chars().enumerate() {
                out.push(if i == 0 { ';' } else { ':' });
                out.push_str(&(ch as u32).to_string());
            }
        }
        out.push(suffix);
        return Some(out.into_bytes());
    }

    // === Escape key: always CSI u in disambiguate mode ===
    if raw == keysyms::KEY_Escape {
        if has_mods || report_events {
            return Some(format!("\x1b[27;{}u", format_mods(mod_code)).into_bytes());
        } else {
            return Some(b"\x1b[27u".to_vec());
        }
    }

    // === Enter, Tab, Backspace: CSI u only with modifiers ===
    // Without modifiers, return None to use legacy encoding (shell compatibility)
    let legacy_key_code = match raw {
        _ if raw == keysyms::KEY_Return || raw == keysyms::KEY_KP_Enter => Some(13),
        _ if raw == keysyms::KEY_Tab => Some(9),
        _ if raw == keysyms::KEY_BackSpace => Some(127),
        _ => None,
    };

    if let Some(code) = legacy_key_code {
        if action == KeyAction::Release && !all_keys { return None; }
        if has_mods {
            return Some(format!("\x1b[{};{}u", code, format_mods(mod_code)).into_bytes());
        } else if all_keys {
            // all_keys mode: encode everything
            if report_events && action != KeyAction::Press {
                return Some(format!("\x1b[{};{}u", code, format_mods(mod_code)).into_bytes());
            }
            return Some(format!("\x1b[{}u", code).into_bytes());
        }
        // No modifiers and not all_keys and not release: use legacy encoding
        return None;
    }

    // Ctrl+_ on the JIS Ro key would read as Ctrl+Shift+\ without the
    // shifted code. Keep the control byte that applications bind to undo.
    if raw == keysyms::KEY_underscore && ctrl && !alt && !super_key && !all_keys
        && config.kitty_flags & 4 == 0 && action != KeyAction::Release
        && config.alternate.is_some_and(|keys| keys.unshifted == '\\' as u32)
    {
        return None;
    }

    // Keys without a legacy sequence
    let code = match raw {
        keysyms::KEY_Scroll_Lock if all_keys => Some(57359),
        keysyms::KEY_Print => Some(57361),
        keysyms::KEY_Pause => Some(57362),
        keysyms::KEY_Menu => Some(57363),
        keysyms::KEY_F13..=keysyms::KEY_F35 => Some(57376 + raw - keysyms::KEY_F13),
        _ => None,
    };
    if let Some(code) = code {
        return Some(if has_mods || (report_events && action != KeyAction::Press) {
            format!("\x1b[{code};{}u", format_mods(mod_code))
        } else {
            format!("\x1b[{code}u")
        }.into_bytes());
    }

    // Flag 4 extends an existing CSI-u report. It never turns text into a report.
    if all_keys || disambiguate_mods || (report_events && action == KeyAction::Release) {
        if let Some(keys) = config.alternate.filter(|_| {
            char::from_u32(xkb::keysym_to_utf32(xkb::Keysym::new(raw)))
                .is_some_and(|c| !c.is_control())
        }) {
            use std::fmt::Write;
            let mut out = format!("\x1b[{}", keys.unshifted);
            let shifted = keys.shifted.filter(|_| shift);
            if config.kitty_flags & 4 != 0 && (shifted.is_some() || keys.physical.is_some()) {
                out.push(':');
                if let Some(c) = shifted { let _ = write!(out, "{c}"); }
                if let Some(c) = keys.physical { let _ = write!(out, ":{c}"); }
            }
            let text = config.kitty_flags & 16 != 0 && all_keys && action != KeyAction::Release
                && !disambiguate_mods && !utf8_input.is_empty() && !utf8_input.chars().any(char::is_control);
            if text || has_mods || (report_events && action != KeyAction::Press) {
                let _ = write!(out, ";{}", format_mods(mod_code));
            }
            if text {
                for (i, c) in utf8_input.chars().enumerate() {
                    let _ = write!(out, "{}{}", if i == 0 { ';' } else { ':' }, c as u32);
                }
            }
            out.push('u');
            return Some(out.into_bytes());
        }
    }

    // === Ctrl+key, Alt+key combinations in disambiguate mode ===
    // This is the key fix: Ctrl+A should be CSI 97;5u, not 0x01
    if disambiguate_mods {
        // XKB's UTF-8 output is a control character when Ctrl is held (e.g.
        // "\u{1}" for Ctrl+A), so it cannot be used to derive the CSI u key
        // code. Use the keysym, which still carries the printable character.
        // Only Latin-1 printable keysyms equal their code point; for others
        // (keypad digits, non-Latin layouts) fall back to UTF-8.
        //
        // With Shift, a punctuation/digit keysym is the shifted symbol ('@'
        // for Shift+2), but CSI u wants the unshifted key, which depends on
        // the layout and is not known here. Keep the previous behavior for
        // that case (UTF-8, i.e. legacy fallback for control bytes).
        let shifted_symbol =
            shift && !char::from_u32(raw).is_some_and(|c| c.is_ascii_alphabetic());
        let ch = if (0x20..=0x7e).contains(&raw) && !shifted_symbol {
            char::from_u32(raw)
        } else {
            utf8_input.chars().next()
        };
        if let Some(ch) = ch {
            if ch.is_ascii_alphanumeric() || ch.is_ascii_punctuation() || ch == ' ' {
                // Use lowercase codepoint for letters
                let code = if ch.is_ascii_alphabetic() {
                    ch.to_ascii_lowercase() as u32
                } else {
                    ch as u32
                };
                return Some(format!("\x1b[{};{}u", code, format_mods(mod_code)).into_bytes());
            }
        }
    }

    if all_keys {
        let functional_code = match raw {
            keysyms::KEY_Shift_L => Some(57441), keysyms::KEY_Shift_R => Some(57447),
            keysyms::KEY_Control_L => Some(57442), keysyms::KEY_Control_R => Some(57448),
            keysyms::KEY_Alt_L => Some(57443), keysyms::KEY_Alt_R => Some(57449),
            keysyms::KEY_Super_L => Some(57444), keysyms::KEY_Super_R => Some(57450),
            keysyms::KEY_Hyper_L => Some(57445), keysyms::KEY_Hyper_R => Some(57451),
            keysyms::KEY_Meta_L => Some(57446), keysyms::KEY_Meta_R => Some(57452),
            keysyms::KEY_ISO_Level3_Shift => Some(57453), keysyms::KEY_ISO_Level5_Shift => Some(57454),
            keysyms::KEY_Caps_Lock => Some(57358), keysyms::KEY_Num_Lock => Some(57360),
            _ => None,
        };

        if let Some(code) = functional_code {
            if has_mods || (report_events && action != KeyAction::Press) {
                return Some(format!("\x1b[{};{}u", code, format_mods(mod_code)).into_bytes());
            } else {
                return Some(format!("\x1b[{}u", code).into_bytes());
            }
        }

        // Normal printable characters in all_keys mode
        if let Some(ch) = utf8_input.chars().next() {
            let code = ch.to_ascii_lowercase() as u32;
            // Flag 16 carries the actual text separately from the key.
            // Releases and shortcuts must not insert text in the editor.
            if config.kitty_flags & 16 != 0 && action != KeyAction::Release
                && !disambiguate_mods && !utf8_input.chars().any(char::is_control)
            {
                use std::fmt::Write;
                let mut seq = format!("\x1b[{code};{};{}", format_mods(mod_code), ch as u32);
                for extra in utf8_input.chars().skip(1) {
                    let _ = write!(seq, ":{}", extra as u32);
                }
                seq.push('u');
                return Some(seq.into_bytes());
            }
            if has_mods || (report_events && action != KeyAction::Press) {
                return Some(format!("\x1b[{};{}u", code, format_mods(mod_code)).into_bytes());
            } else {
                return Some(format!("\x1b[{}u", code).into_bytes());
            }
        }
    }

    // Not handled by Kitty protocol - fall back to legacy encoding
    None
}

#[cfg(test)]
mod test_keys {
    pub const KEY_LEFTCTRL: u32 = 29;
    pub const KEY_RIGHTCTRL: u32 = 97;
    pub const KEY_LEFTSHIFT: u32 = 42;
    pub const KEY_LEFTALT: u32 = 56;
    pub const KEY_RIGHTALT: u32 = 100;
}
#[cfg(test)]
use test_keys::*;

#[cfg(test)]
mod associated_text_tests {
    use super::*;

    #[test]
    fn terminal_code_receives_text_on_press_and_repeat_only() {
        let mut cfg = KeyboardConfig { kitty_flags: 27, ..KeyboardConfig::default() };
        let a = xkb::Keysym::new(97);
        assert_eq!(keysym_to_bytes_with_mods(a, "a", false, false, false, &cfg), b"\x1b[97;1;97u");
        assert_eq!(keysym_to_bytes_with_mods(a, "A", false, false, true, &cfg), b"\x1b[97;2;65u");
        assert_eq!(keysym_to_bytes_with_mods(a, "a", true, false, false, &cfg), b"\x1b[97;5u");
        cfg.key_action = KeyAction::Repeat;
        assert_eq!(keysym_to_bytes_with_mods(a, "a\u{301}", false, false, false, &cfg), b"\x1b[97;1:2;97:769u");
        cfg.key_action = KeyAction::Release;
        assert_eq!(keysym_to_bytes_with_mods(a, "a", false, false, false, &cfg), b"\x1b[97;1:3u");
        cfg.key_action = KeyAction::Press;
        cfg.kitty_flags = 11;
        assert_eq!(keysym_to_bytes_with_mods(a, "a", false, false, false, &cfg), b"\x1b[97u");
    }
}

#[cfg(test)]
mod mouse_button_tests {
    use super::MouseButton;

    #[test]
    fn linux_button_codes_map_to_distinct_xterm_buttons() {
        for (code, expected) in [
            (0x110, Some(0)), (0x111, Some(2)), (0x112, Some(1)),
            (0x113, Some(128)), (0x114, Some(129)), (0x115, None),
        ] {
            assert_eq!(MouseButton::from_evdev(code).map(|b| b as u8), expected);
        }
    }
}

#[cfg(test)]
mod keypad_navigation_tests {
    use super::*;

    #[test]
    fn keypad_navigation_matches_dedicated_keys_in_terminal_modes() {
        let pairs = [
            (keysyms::KEY_KP_Up, keysyms::KEY_Up),
            (keysyms::KEY_KP_Down, keysyms::KEY_Down),
            (keysyms::KEY_KP_Left, keysyms::KEY_Left),
            (keysyms::KEY_KP_Right, keysyms::KEY_Right),
            (keysyms::KEY_KP_Home, keysyms::KEY_Home),
            (keysyms::KEY_KP_End, keysyms::KEY_End),
            (keysyms::KEY_KP_Prior, keysyms::KEY_Page_Up),
            (keysyms::KEY_KP_Next, keysyms::KEY_Page_Down),
            (keysyms::KEY_KP_Insert, keysyms::KEY_Insert),
            (keysyms::KEY_KP_Delete, keysyms::KEY_Delete),
        ];
        for config in [
            KeyboardConfig::default(),
            KeyboardConfig {
                application_cursor_keys: true,
                ..KeyboardConfig::default()
            },
        ] {
            for (keypad, dedicated) in pairs {
                let keypad = xkb::Keysym::new(keypad);
                let dedicated = xkb::Keysym::new(dedicated);
                assert_eq!(
                    keysym_to_bytes_with_mods(keypad, "", false, false, false, &config),
                    keysym_to_bytes_with_mods(dedicated, "", false, false, false, &config),
                    "keypad key {:?} differs with config {:?}",
                    keypad,
                    config
                );
            }
        }
    }

    #[test]
    fn kitty_keypad_and_super_are_negotiated() {
        use keysyms::*;
        let send = |sym, text, flags, action, mods_super| {
            keysym_to_bytes_with_mods(xkb::Keysym::new(sym), text, false, false, false,
                &KeyboardConfig { kitty_flags: flags, key_action: action, mods_super, ..Default::default() })
        };
        use KeyAction::*;
        assert_eq!(send(KEY_KP_Up, "", 1, Press, false), b"\x1b[57419u");
        assert_eq!(send(KEY_KP_9, "9", 24, Press, false), b"\x1b[57408;1;57u");
        assert_eq!(send(KEY_KP_9, "9", 1, Press, false), b"9");
        assert_eq!(send(KEY_KP_Add, "+", 3, Repeat, false), b"+");
        assert_eq!(send(KEY_KP_9, "", 3, Release, false), b"\x1b[57408;1:3u");
        assert_eq!(send(KEY_KP_9, "9", 1, Press, true), b"\x1b[57408;9u");
        assert_eq!(send(KEY_KP_Enter, "\r", 1, Press, false), b"\x1b[57414u");
        assert_eq!(send(KEY_KP_9, "9", 26, Release, false), b"\x1b[57408;1:3u");
        assert_eq!(send(KEY_Super_R, "", 10, Press, true), b"\x1b[57450;9u");
        assert_eq!(send(KEY_Super_L, "", 10, Release, false), b"\x1b[57444;1:3u");
        assert_eq!(send(KEY_a, "a", 1, Press, true), b"\x1b[97;9u");
        assert_eq!(send(KEY_a, "a", 0, Press, true), b"a");
        assert_eq!(send(KEY_Left, "", 1, Press, true), b"\x1b[1;9D");
    }

    #[test]
    fn urxvt_application_keypad_preserves_dedicated_and_negotiated_keys() {
        let send = |key, flags, shift| {
            let config = KeyboardConfig { application_keypad: true, kitty_flags: flags, ..Default::default() };
            keysym_to_bytes_with_mods(xkb::Keysym::new(key), "", false, false, shift, &config)
        };
        for (key, suffix) in [(keysyms::KEY_KP_Enter, b'M'), (keysyms::KEY_KP_Delete, b'n'),
            (keysyms::KEY_KP_Up, b'x'), (keysyms::KEY_KP_8, b'x'), (keysyms::KEY_KP_Add, b'k')] {
            assert_eq!(send(key, 0, false), [27, b'O', suffix]);
        }
        assert_eq!(send(keysyms::KEY_Up, 0, false), b"\x1b[A");
        assert_eq!(send(keysyms::KEY_KP_Up, 0, true), b"\x1b[1;2A");
        assert_eq!(send(keysyms::KEY_KP_Up, 8, false), b"\x1b[57419u");
    }

    #[test]
    fn keypad_digits_keep_their_numeric_output() {
        let key = xkb::Keysym::new(keysyms::KEY_KP_9);
        assert_eq!(normalize_keypad_navigation(key.raw()), key.raw());
        assert_eq!(keysym_to_bytes(key, "9"), b"9");
    }
}

#[cfg(test)]
mod modifier_keysym_tests {
    use super::*;

    #[test]
    fn modifier_and_lock_keys_are_modifiers() {
        for sym in [
            keysyms::KEY_Shift_L,
            keysyms::KEY_Control_L,
            keysyms::KEY_Control_R,
            keysyms::KEY_Alt_L,
            keysyms::KEY_Super_L,
            keysyms::KEY_Caps_Lock,
            keysyms::KEY_Num_Lock,
            keysyms::KEY_ISO_Level3_Shift,
        ] {
            assert!(is_modifier_keysym(sym), "{sym:#x}");
        }
        for sym in [keysyms::KEY_a, keysyms::KEY_Left, keysyms::KEY_Return, keysyms::KEY_Escape] {
            assert!(!is_modifier_keysym(sym), "{sym:#x}");
        }
    }
}

#[cfg(test)]
mod kitty_encoding_tests {
    use super::*;

    fn config() -> KeyboardConfig {
        KeyboardConfig {
            kitty_flags: 1, // disambiguate escape codes
            ..KeyboardConfig::default()
        }
    }

    #[test]
    fn newline_mode_only_expands_legacy_return() {
        let send = |sym, alt, cfg| {
            keysym_to_bytes_with_mods(xkb::Keysym::new(sym), "", false, alt, false, &cfg)
        };
        let on = KeyboardConfig { linefeed_newline: true, ..Default::default() };
        for key in [keysyms::KEY_Return, keysyms::KEY_KP_Enter] {
            assert_eq!(send(key, false, Default::default()), b"\r");
            assert_eq!(send(key, false, on), b"\r\n");
            assert_eq!(send(key, true, on), b"\x1b\r\n");
            assert_eq!(send(key, false, KeyboardConfig { key_action: KeyAction::Repeat, ..on }), b"\r\n");
            assert!(send(key, false, KeyboardConfig { key_action: KeyAction::Release, ..on }).is_empty());
        }
        let kitty = KeyboardConfig { kitty_flags: 8, ..on };
        assert_eq!(send(keysyms::KEY_Return, false, kitty), b"\x1b[13u");
        assert_eq!(send(keysyms::KEY_KP_Enter, false, kitty), b"\x1b[57414u");
        let modified = KeyboardConfig { modify_other_keys: 2, ..on };
        assert_eq!(send(keysyms::KEY_Return, true, modified), b"\x1b[27;3;13~");
    }

    #[test]
    fn backarrow_mode_respects_keyboard_negotiation() {
        let send = |enabled, alt, kitty_flags, key_action| {
            let cfg = KeyboardConfig { backarrow_sends_bs: enabled, kitty_flags, key_action, ..Default::default() };
            keysym_to_bytes_with_mods(xkb::Keysym::new(keysyms::KEY_BackSpace), "", false, alt, false, &cfg)
        };
        assert_eq!(send(false, false, 0, KeyAction::Press), b"\x7f");
        assert_eq!(send(true, false, 0, KeyAction::Repeat), b"\x08");
        assert_eq!(send(true, true, 0, KeyAction::Press), b"\x1b\x08");
        assert_eq!(send(true, false, 8, KeyAction::Press), b"\x1b[127u");
        assert!(send(true, false, 0, KeyAction::Release).is_empty());
    }

    #[test]
    fn ctrl_backspace_sends_bs() {
        let send = |ctrl, alt, shift, cfg: KeyboardConfig| {
            keysym_to_bytes_with_mods(xkb::Keysym::new(keysyms::KEY_BackSpace), "\x7f", ctrl, alt, shift, &cfg)
        };
        let plain = KeyboardConfig::default;
        assert_eq!(send(true, false, false, plain()), b"\x08");
        assert_eq!(send(true, false, true, plain()), b"\x08");
        assert_eq!(send(true, true, false, plain()), b"\x1b\x08");
        assert_eq!(send(false, false, true, plain()), b"\x7f");
        assert_eq!(send(false, true, false, plain()), b"\x1b\x7f");
        assert_eq!(send(true, false, false, KeyboardConfig { backarrow_sends_bs: true, ..plain() }), b"\x7f");
        assert_eq!(send(true, false, false, KeyboardConfig { kitty_flags: 1, ..plain() }), b"\x1b[127;5u");
    }

    #[test]
    fn delete_mode_keeps_modified_and_kitty_reports() {
        let send = |shift, kitty_flags, key_action| {
            let cfg = KeyboardConfig { delete_sends_del: true, kitty_flags, key_action, ..Default::default() };
            keysym_to_bytes_with_mods(xkb::Keysym::new(keysyms::KEY_Delete), "", false, false, shift, &cfg)
        };
        assert_eq!(send(false, 0, KeyAction::Press), b"\x7f");
        assert_eq!(send(false, 0, KeyAction::Repeat), b"\x7f");
        assert!(send(false, 0, KeyAction::Release).is_empty());
        assert_eq!(send(true, 0, KeyAction::Press), b"\x1b[3;2~");
        assert_eq!(send(false, 1, KeyAction::Press), b"\x1b[3~");
        assert_eq!(send(false, 3, KeyAction::Release), b"\x1b[3;1:3~");
    }

    #[test]
    fn modify_other_keys_precedes_legacy_translation() {
        let cfg = KeyboardConfig { modify_other_keys: 2, ..Default::default() };
        let a = xkb::Keysym::new(keysyms::KEY_a);
        assert_eq!(keysym_to_bytes_with_mods(a, "\x01", true, false, false, &cfg), b"\x1b[27;5;97~");
        assert_eq!(keysym_to_bytes_with_mods(a, "a", false, true, false, &cfg), b"\x1b[27;3;97~");
        let level1 = KeyboardConfig { modify_other_keys: 1, ..cfg };
        assert_eq!(keysym_to_bytes_with_mods(a, "\x01", true, false, false, &level1), b"\x01");
    }

    #[test]
    fn ctrl_letters_use_keysym_when_utf8_is_a_control_character() {
        let cfg = config();

        // XKB reports UTF-8 "\u{1}" for Ctrl+A; the keysym still says 'a'.
        let a = xkb::Keysym::new(0x61);
        assert_eq!(
            keysym_to_bytes_with_mods(a, "\u{1}", true, false, false, &cfg),
            b"\x1b[97;5u".to_vec()
        );

        // Ctrl+Shift+F, with both lowercase and uppercase keysyms.
        for sym in [0x66, 0x46] {
            assert_eq!(
                keysym_to_bytes_with_mods(xkb::Keysym::new(sym), "\u{6}", true, false, true, &cfg),
                b"\x1b[102;6u".to_vec()
            );
        }
    }

    #[test]
    fn ctrl_shift_symbol_never_reports_the_shifted_symbol() {
        let cfg = config();
        let at = xkb::Keysym::new(0x40); // '@' (Shift+2 on US)
        // Direct path: XKB gives a control byte, so CSI 64;6u ("Ctrl+Shift+@")
        // must not be produced; legacy encoding is used as before.
        assert_ne!(
            keysym_to_bytes_with_mods(at, "\u{0}", true, false, true, &cfg),
            b"\x1b[64;6u".to_vec()
        );
    }

    #[test]
    fn legacy_shift_tab_and_ctrl_alt_keys() {
        let cfg = KeyboardConfig::default();
        let left_tab = xkb::Keysym::new(keysyms::KEY_ISO_Left_Tab);
        assert_eq!(keysym_to_bytes_with_mods(left_tab, "", false, false, true, &cfg), b"\x1b[Z");
        assert_eq!(keysym_to_bytes(left_tab, ""), b"\x1b[Z");
        let a = xkb::Keysym::new(0x61);
        // Real keymap text and the IME ForwardKey text give the same bytes.
        for text in ["\u{1}", "a"] {
            assert_eq!(keysym_to_bytes_with_mods(a, text, true, true, false, &cfg), b"\x1b\x01");
            assert_eq!(keysym_to_bytes_with_mods(a, text, true, false, false, &cfg), b"\x01");
        }
        let bracket = xkb::Keysym::new(0x5b);
        assert_eq!(keysym_to_bytes_with_mods(bracket, "[", true, false, false, &cfg), b"\x1b");
        let space = xkb::Keysym::new(0x20);
        assert_eq!(keysym_to_bytes_with_mods(space, " ", true, false, false, &cfg), b"\x00");
        let kp2 = xkb::Keysym::new(keysyms::KEY_KP_2);
        assert_eq!(keysym_to_bytes_with_mods(kp2, "2", true, false, false, &cfg), b"2");
        let kitty = KeyboardConfig { kitty_flags: 1, ..KeyboardConfig::default() };
        assert_eq!(keysym_to_bytes_with_mods(left_tab, "", false, false, true, &kitty), b"\x1b[9;2u");
    }

    #[test]
    fn ctrl_punctuation_uses_keysym() {
        let cfg = config();
        let bracket = xkb::Keysym::new(0x5d); // ']'
        assert_eq!(
            keysym_to_bytes_with_mods(bracket, "\u{1d}", true, false, false, &cfg),
            b"\x1b[93;5u".to_vec()
        );
    }

    #[test]
    fn alt_keypad_digit_keeps_keypad_identity() {
        let cfg = config();
        assert_eq!(
            keysym_to_bytes_with_mods(xkb::Keysym::new(0xffb1), "1", false, true, false, &cfg),
            b"\x1b[57400;3u".to_vec()
        );
    }

    #[test]
    fn release_and_repeat_follow_requested_keyboard_flags() {
        let encode = |key, text, flags, action| {
            keysym_to_bytes_with_mods(
                xkb::Keysym::new(key),
                text,
                false,
                false,
                false,
                &KeyboardConfig {
                    kitty_flags: flags,
                    key_action: action,
                    ..KeyboardConfig::default()
                },
            )
        };
        for flags in [0, 1, 8] {
            assert!(encode(keysyms::KEY_Left, "", flags, KeyAction::Release).is_empty());
        }
        for flags in [2, 3, 10, 11] {
            assert_eq!(
                encode(keysyms::KEY_Left, "", flags, KeyAction::Repeat),
                b"\x1b[1;1:2D"
            );
            assert_eq!(
                encode(keysyms::KEY_F3, "", flags, KeyAction::Release),
                b"\x1b[13;1:3~"
            );
        }
        for (key, text) in [(keysyms::KEY_a, "a"), (keysyms::KEY_Return, "\r")] {
            assert!(encode(key, text, 3, KeyAction::Release).is_empty());
            assert_eq!(encode(key, text, 3, KeyAction::Repeat), text.as_bytes());
        }
        assert_eq!(
            encode(keysyms::KEY_a, "a", 11, KeyAction::Release),
            b"\x1b[97;1:3u"
        );
        assert_eq!(
            encode(keysyms::KEY_Shift_R, "", 11, KeyAction::Release),
            b"\x1b[57447;1:3u"
        );
    }

    #[test]
    fn navigation_capabilities_match_the_legacy_encoder() {
        for (name, key) in [
            ("kLFT", keysyms::KEY_Left), ("kRIT", keysyms::KEY_Right),
            ("kUP", keysyms::KEY_Up), ("kDN", keysyms::KEY_Down),
            ("kIC", keysyms::KEY_Insert), ("kDC", keysyms::KEY_Delete),
            ("kHOM", keysyms::KEY_Home), ("kEND", keysyms::KEY_End),
            ("kPRV", keysyms::KEY_Page_Up), ("kNXT", keysyms::KEY_Page_Down),
        ] {
            for bits in 1..=7 {
                let cap = if bits == 1 { name.to_owned() } else { format!("{name}{}", bits + 1) };
                let bytes = keysym_to_bytes_with_mods(xkb::Keysym::new(key), "",
                    bits & 4 != 0, bits & 2 != 0, bits & 1 != 0, &KeyboardConfig::default());
                assert_eq!(navigation_capability(&cap).unwrap().as_bytes(), bytes, "{cap}");
            }
        }
        for invalid in ["kUP0", "kUP2", "kDN33", "kIC9", "kEnd", "kHOMé"] {
            assert!(navigation_capability(invalid).is_none());
        }
    }

    #[test]
    fn shift_navigation_keys_use_legacy_csi() {
        // Passed through to full-screen apps on the alternate screen.
        let cases = [
            (keysyms::KEY_Left, "D"),
            (keysyms::KEY_Right, "C"),
            (keysyms::KEY_Up, "A"),
            (keysyms::KEY_Down, "B"),
            (keysyms::KEY_Home, "H"),
            (keysyms::KEY_End, "F"),
        ];
        for kitty_flags in [0, 1] {
            for app_cursor in [false, true] {
                let cfg = KeyboardConfig {
                    kitty_flags,
                    application_cursor_keys: app_cursor,
                    ..KeyboardConfig::default()
                };
                for (sym, suffix) in cases {
                    assert_eq!(
                        keysym_to_bytes_with_mods(xkb::Keysym::new(sym), "", false, false, true, &cfg),
                        format!("\x1b[1;2{suffix}").into_bytes(),
                        "kitty_flags={kitty_flags} app_cursor={app_cursor}"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod modifier_state_tests {
    use super::*;

    #[test]
    fn key_or_button_changes_once_per_seat() {
        assert!(seat_transition(true, 1));
        assert!(!seat_transition(true, 2));
        assert!(!seat_transition(false, 1));
        assert!(seat_transition(false, 0));
    }

    #[test]
    fn xkb_repeat_policy_excludes_lock_keys() {
        let map = test_keymap(false);
        assert!(!map.key_repeats(xkb::Keycode::new(58 + 8)));
        assert!(map.key_repeats(xkb::Keycode::new(30 + 8)));
    }

    fn test_keymap(swapped: bool) -> xkb::Keymap {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let options = if swapped {
            Some("ctrl:swap_lalt_lctl".to_string())
        } else {
            None
        };
        xkb::Keymap::new_from_names(&context, "", "", "us", "", options, xkb::COMPILE_NO_FLAGS)
            .expect("failed to build test keymap")
    }

    #[test]
    fn kitty_alternate_keys_follow_layout_shift_and_event_flags() {
        let us = ModifierState::new(test_keymap(false));
        let send = |code, sym, text, shift, flags, action| {
            let cfg = KeyboardConfig {
                alternate: AlternateKeys::from_layout(&us, code, shift),
                kitty_flags: flags, key_action: action, ..Default::default()
            };
            keysym_to_bytes_with_mods(xkb::Keysym::new(sym), text, false, false, shift, &cfg)
        };
        assert_eq!(send(4, 35, "#", true, 8, KeyAction::Press), b"\x1b[51;2u");
        let cfg = KeyboardConfig {
            alternate: AlternateKeys::from_layout(&us, 3, true),
            kitty_flags: 1, ..Default::default()
        };
        assert_eq!(keysym_to_bytes_with_mods(xkb::Keysym::new(64), "\0", true, false, true, &cfg),
            b"\x1b[50;6u");
        assert_eq!(send(30, 65, "A", true, 4, KeyAction::Press), b"A");
        assert_eq!(send(30, 65, "A", true, 15, KeyAction::Press), b"\x1b[97:65;2u");
        assert_eq!(send(4, 35, "#", true, 31, KeyAction::Repeat), b"\x1b[51:35;2:2;35u");
        assert_eq!(send(4, 35, "#", true, 3, KeyAction::Press), b"#");
        assert_eq!(send(4, 35, "#", true, 3, KeyAction::Repeat), b"#");
        assert_eq!(send(4, 35, "#", true, 3, KeyAction::Release), b"\x1b[51;2:3u");
        assert_eq!(send(4, 35, "#", true, 31, KeyAction::Release), b"\x1b[51:35;2:3u");
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let de = ModifierState::new(xkb::Keymap::new_from_names(
            &context, "", "", "de", "", None, xkb::COMPILE_NO_FLAGS).unwrap());
        let cfg = KeyboardConfig {
            alternate: AlternateKeys::from_layout(&de, 21, false),
            kitty_flags: 15, ..Default::default()
        };
        assert_eq!(keysym_to_bytes_with_mods(xkb::Keysym::new(122), "z", false, false, false, &cfg),
            b"\x1b[122::121u");
    }

    #[test]
    fn kitty_alternate_keys_keep_layout_levels_separate_from_text() {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let report = |layout: &str, code, shift, text: &str| {
            let mods = ModifierState::new(xkb::Keymap::new_from_names(
                &context, "", "", layout, "", None, xkb::COMPILE_NO_FLAGS).unwrap());
            let cfg = KeyboardConfig {
                alternate: AlternateKeys::from_layout(&mods, code, shift),
                kitty_flags: 31, ..Default::default()
            };
            let key = xkb::utf32_to_keysym(text.chars().next().unwrap() as u32);
            keysym_to_bytes_with_mods(key, text, false, false, shift, &cfg)
        };
        // Shift+2 is double quote on JIS. German AltGr+E produces a euro.
        assert_eq!(report("jp", 3, true, "\""), b"\x1b[50:34;2;34u");
        assert_eq!(report("de", 18, false, "€"), b"\x1b[101;1;8364u");
        assert_eq!(report("de", 21, true, "Z"), b"\x1b[122:90:121;2;90u");
    }

    fn press(mods: &mut ModifierState, evdev_code: u32) {
        mods.update_key(xkb::Keycode::new(evdev_code + 8), xkb::KeyDirection::Down);
    }

    fn release(mods: &mut ModifierState, evdev_code: u32) {
        mods.update_key(xkb::Keycode::new(evdev_code + 8), xkb::KeyDirection::Up);
    }

    #[test]
    fn only_printable_presses_hide_the_pointer() {
        let mut key = RawKeyEvent {
            alternate: None, keypad: None, num_lock: false, mods_super: false, repeat_chord_changed: false,
            keycode: 30, action: KeyAction::Press, time_usec: 100, keysym: 0,
            xkb_state: 0, locks: 0, utf8: "A".into(), is_press: true,
            mods_ctrl: false, mods_shift: true, mods_alt: false,
        };
        assert!(key.is_typing());
        key.mods_super = true;
        assert!(!key.is_typing());
        key.mods_super = false;
        key.mods_shift = false;
        for text in ["", "\t", "\r", "\x1b", "\x7f"] {
            key.utf8 = text.into();
            assert!(!key.is_typing());
        }
        key.utf8 = "日".into();
        assert!(key.is_typing());
        key.action = KeyAction::Repeat;
        assert!(!key.is_typing());
        key.action = KeyAction::Release;
        assert!(!key.is_typing());
    }

    #[test]
    fn stale_f12_cannot_confirm_but_releases_and_vt_keys_survive() {
        let mut key = RawKeyEvent {
            alternate: None,
            keypad: None, num_lock: false, mods_super: false, repeat_chord_changed: false,
            keycode: 88, action: KeyAction::Press, time_usec: 100, keysym: 0,
            xkb_state: 0, locks: 0, utf8: "".into(), is_press: true,
            mods_ctrl: false, mods_shift: false, mods_alt: false,
        };
        assert!(stale_display_press(&key, 101));
        assert!(!stale_display_press(&key, 99));
        key.mods_ctrl = true;
        key.mods_alt = true;
        assert!(!stale_display_press(&key, 101));
        key.action = KeyAction::Release;
        key.is_press = false;
        assert!(!stale_display_press(&key, 101));
    }

    #[test]
    fn repeat_follows_released_ctrl() {
        let mut mods = ModifierState::new(test_keymap(false));
        press(&mut mods, KEY_LEFTCTRL);
        press(&mut mods, 30); // KEY_A
        let mut event = RawKeyEvent {
            alternate: None,
            keypad: None, num_lock: false, mods_super: false, repeat_chord_changed: false,
            time_usec: 0,
            keysym: keysyms::KEY_a,
            keycode: 30, // KEY_A
            xkb_state: 0, locks: 0,
            utf8: Default::default(),
            is_press: true,
            action: KeyAction::Repeat,
            mods_shift: false,
            mods_ctrl: true,
            mods_alt: false,
        };
        refresh_repeat(&mut event, &mods);
        assert_eq!((event.utf8.as_str(), event.mods_ctrl), ("\x01", true));

        let ctrl_a = crate::config::ParsedKeybinds::parse(&["ctrl+a".into()]);
        let plain_a = crate::config::ParsedKeybinds::parse(&["a".into()]);
        assert!(event.matches_binding(&ctrl_a));
        release(&mut mods, KEY_LEFTCTRL);
        refresh_repeat(&mut event, &mods);
        assert!(!event.matches_binding(&plain_a));
        assert_eq!((event.utf8.as_str(), event.mods_ctrl), ("a", false));
        assert_eq!(event.keysym, keysyms::KEY_a);
    }

    #[test]
    fn xkb_swap_option_defines_ctrl_and_alt() {
        let mut mods = ModifierState::new(test_keymap(true));

        press(&mut mods, KEY_LEFTCTRL);
        assert_eq!(
            mods.current(),
            (false, false, true),
            "physical Left Ctrl is Alt under ctrl:swap_lalt_lctl"
        );
        release(&mut mods, KEY_LEFTCTRL);

        press(&mut mods, KEY_LEFTALT);
        assert_eq!(
            mods.current(),
            (false, true, false),
            "physical Left Alt is Ctrl under ctrl:swap_lalt_lctl"
        );

        // Right Ctrl is not swapped. Releasing the (swapped) Left Alt must
        // not clear Ctrl while Right Ctrl is still held.
        press(&mut mods, KEY_RIGHTCTRL);
        release(&mut mods, KEY_LEFTALT);
        assert_eq!(mods.current(), (false, true, false));

        press(&mut mods, KEY_RIGHTALT);
        assert_eq!(mods.current(), (false, true, true));
        release(&mut mods, KEY_RIGHTCTRL);
        release(&mut mods, KEY_RIGHTALT);
        assert_eq!(mods.current(), (false, false, false));

        // Stuck state after device loss is dropped by reset().
        press(&mut mods, KEY_LEFTCTRL);
        mods.reset();
        assert_eq!(mods.current(), (false, false, false));
    }

    #[test]
    fn kernel_locks_ignore_defaults_and_scroll() {
        let mut mods = ModifierState::new(test_keymap(false));
        for flags in [0x75, 0x73, 0x77, 0x71] {
            mods.import_locks(flags);
            assert_eq!(mods.leds().contains(input::Led::CAPSLOCK), flags & 4 != 0);
            assert_eq!(mods.leds().contains(input::Led::NUMLOCK), flags & 2 != 0);
            assert_eq!(mods.current(), (false, false, false));
        }
    }

    #[test]
    fn reset_keeps_locks() {
        const KEY_CAPSLOCK: u32 = 58;
        let mut mods = ModifierState::new(test_keymap(false));
        press(&mut mods, KEY_CAPSLOCK);
        release(&mut mods, KEY_CAPSLOCK);
        press(&mut mods, KEY_LEFTCTRL);
        mods.reset();

        let caps = mods.keymap.mod_get_index("Lock");
        assert!(mods.state.mod_index_is_active(caps, xkb::STATE_MODS_LOCKED));
        assert!(mods.leds().contains(input::Led::CAPSLOCK));
        assert_eq!(mods.current(), (false, false, false));
    }

    #[test]
    fn without_swap_modifiers_follow_physical_keys() {
        let mut mods = ModifierState::new(test_keymap(false));

        press(&mut mods, KEY_LEFTCTRL);
        assert_eq!(mods.current(), (false, true, false));
        release(&mut mods, KEY_LEFTCTRL);

        press(&mut mods, KEY_LEFTALT);
        assert_eq!(mods.current(), (false, false, true));
        release(&mut mods, KEY_LEFTALT);

        press(&mut mods, KEY_LEFTSHIFT);
        assert_eq!(mods.current(), (true, false, false));
    }

    #[test]
    fn a_lock_key_reports_the_state_it_sets() {
        let mut mods = ModifierState::new(test_keymap(false));
        let caps = xkb::Keycode::new(58 + 8);
        let mut event = RawKeyEvent {
            alternate: None, keypad: None, num_lock: false, mods_super: false, repeat_chord_changed: false,
            time_usec: 0, keysym: keysyms::KEY_Caps_Lock, keycode: 58,
            xkb_state: 0, locks: 0, utf8: Default::default(), is_press: true, action: KeyAction::Press,
            mods_shift: false, mods_ctrl: false, mods_alt: false,
        };
        for (direction, locks) in [(xkb::KeyDirection::Down, 64), (xkb::KeyDirection::Up, 64),
                                   (xkb::KeyDirection::Down, 64), (xkb::KeyDirection::Up, 0)] {
            mods.state.update_key(caps, direction);
            apply_current_mods(&mut event, &mods);
            assert_eq!(event.locks, locks);
        }
    }

    #[test]
    fn keypad_repeat_follows_num_lock() {
        let mut mods = ModifierState::new(test_keymap(false));
        let mut event = RawKeyEvent {
            alternate: None, keypad: None, num_lock: false, mods_super: false, repeat_chord_changed: false,
            time_usec: 0, keysym: 0, keycode: 72, // KEY_KP8
            xkb_state: 0, locks: 0, utf8: Default::default(), is_press: true, action: KeyAction::Repeat,
            mods_shift: false, mods_ctrl: false, mods_alt: false,
        };
        for (flags, sym) in [(0, keysyms::KEY_KP_Up), (2, keysyms::KEY_KP_8), (0, keysyms::KEY_KP_Up)] {
            mods.import_locks(flags);
            refresh_repeat(&mut event, &mods);
            assert_eq!(event.keypad, Some(sym));
            assert_eq!(event.num_lock, flags != 0);
        }
    }

    #[test]
    fn applying_mods_refreshes_alt_on_repeats() {
        let mut mods = ModifierState::new(test_keymap(true));
        let mut event = RawKeyEvent {
            alternate: None,
            keypad: None, num_lock: false, mods_super: false, repeat_chord_changed: false,
            time_usec: 0,
            keysym: keysyms::KEY_a,
            keycode: 30,
            xkb_state: 0, locks: 0,
            utf8: "a".into(),
            is_press: true,
            action: KeyAction::Press,
            mods_shift: false,
            mods_ctrl: false,
            mods_alt: false,
        };

        // Physical Left Alt is Ctrl with the swap option enabled.
        press(&mut mods, KEY_LEFTALT);
        apply_current_mods(&mut event, &mods);
        assert_eq!(
            (event.mods_shift, event.mods_ctrl, event.mods_alt),
            (false, true, false)
        );

        // Modifier released while the key is held: repeats must not keep the
        // stale Ctrl from the original press.
        release(&mut mods, KEY_LEFTALT);
        event.action = KeyAction::Repeat;
        apply_current_mods(&mut event, &mods);
        assert_eq!(
            (event.mods_shift, event.mods_ctrl, event.mods_alt),
            (false, false, false)
        );
    }

    #[test]
    fn super_modifier_matches_kitty_flag_gating_for_escape() {
        let mut cfg = KeyboardConfig::default();
        cfg.kitty_flags = 2; // report_events only
        cfg.mods_super = true;
        cfg.key_action = KeyAction::Press;
        let esc = keysym_to_bytes_with_mods(
            xkb::Keysym::new(keysyms::KEY_Escape), "", false, false, false, &cfg,
        );
        let left = keysym_to_bytes_with_mods(
            xkb::Keysym::new(keysyms::KEY_Left), "", false, false, false, &cfg,
        );
        assert_eq!(esc, b"\x1b[27;1u");
        assert_eq!(left, b"\x1b[D");
    }
}

#[cfg(test)]
mod layout_encoding_tests {
    use super::*;

    fn keymap(layout: &str) -> xkb::Keymap {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        xkb::Keymap::new_from_names(&context, "", "", layout, "", None, xkb::COMPILE_NO_FLAGS).unwrap()
    }

    /// Run a physical chord through XKB and the encoder, as process_raw_events does.
    fn chord(layout: &str, held: &[u32], code: u32, base: KeyboardConfig) -> String {
        let mut mods = ModifierState::new(keymap(layout));
        for k in held { mods.update_key(xkb::Keycode::new(k + 8), xkb::KeyDirection::Down); }
        let key = xkb::Keycode::new(code + 8);
        let sym = mods.state.key_get_one_sym(key);
        let text = mods.state.key_get_utf8(key);
        let (shift, ctrl, alt) = mods.current();
        let cfg = KeyboardConfig { alternate: AlternateKeys::from_layout(&mods, code, shift), ..base };
        String::from_utf8(keysym_to_bytes_with_mods(
            xkb::Keysym::new(normalize_keypad_navigation(sym.raw())), &text, ctrl, alt, shift, &cfg)).unwrap()
    }

    fn check(cases: &[(&str, String, &str)]) {
        let bad: Vec<_> = cases.iter().filter(|(_, got, want)| got != want).collect();
        assert!(bad.is_empty(), "{bad:#?}");
    }

    const C: u32 = KEY_LEFTCTRL;
    const S: u32 = KEY_LEFTSHIFT;
    const A: u32 = KEY_LEFTALT;

    #[test]
    fn iso_and_jis_keys_report_the_unshifted_code() {
        let f = |kitty_flags, key_action| KeyboardConfig { kitty_flags, key_action, ..Default::default() };
        use KeyAction::*;
        check(&[
            ("de > all", chord("de", &[S], 86, f(8, Press)), "\x1b[60;2u"),
            ("de > text", chord("de", &[S], 86, f(24, Press)), "\x1b[60;2;62u"),
            ("de C->", chord("de", &[C, S], 86, f(1, Press)), "\x1b[60;6u"),
            ("de < release", chord("de", &[], 86, f(3, Release)), "\x1b[60;1:3u"),
            ("jp _ all", chord("jp", &[S], 89, f(8, Press)), "\x1b[92;2u"),
            ("jp C-_", chord("jp", &[C, S], 89, f(1, Press)), "\x1f"),
            ("jp C-_ alternates", chord("jp", &[C, S], 89, f(5, Press)), "\x1b[92:95;6u"),
            ("jp | alt", chord("jp", &[S], 124, f(12, Press)), "\x1b[92:124;2u"),
            ("jp yen release", chord("jp", &[], 124, f(3, Release)), "\x1b[92;1:3u"),
            ("us a", chord("us", &[S], 30, f(12, Press)), "\x1b[97:65;2u"),
            ("us enter", chord("us", &[], 28, f(1, Press)), "\r"),
        ]);
    }

    #[test]
    fn ctrl_alt_keeps_the_escape_prefix_without_a_control_code() {
        let d = KeyboardConfig::default();
        check(&[
            ("C-M-%", chord("us", &[C, A, S], 6, d), "\x1b%"),
            ("C-M-.", chord("us", &[C, A], 52, d), "\x1b."),
            ("C-M-3", chord("us", &[C, A], 4, d), "\x1b\x1b"),
            ("C-M-S-a", chord("us", &[C, A, S], 30, d), "\x1b\x01"),
            ("C-M-RET", chord("us", &[C, A], 28, d), "\x1b\r"),
            ("C-M-a", chord("us", &[C, A], 30, d), "\x1b\x01"),
            ("C-.", chord("us", &[C], 52, d), "."),
            ("M-a", chord("us", &[A], 30, d), "\x1ba"),
            ("C-S-TAB", chord("us", &[C, S], 15, d), "\x1b[Z"),
            ("AltGr-e", chord("de", &[KEY_RIGHTALT], 18, d), "€"),
        ]);
    }

    #[test]
    fn modify_other_keys_keeps_shifted_text() {
        let cfg = KeyboardConfig { modify_other_keys: 2, ..Default::default() };
        check(&[
            ("capital", chord("us", &[S], 30, cfg), "A"),
            ("colon", chord("us", &[S], 39, cfg), ":"),
            ("space", chord("us", &[S], 57, cfg), "\x1b[27;2;32~"),
        ]);
    }

    #[test]
    fn kitty_reports_lock_keys_with_all_keys_only() {
        let f = |kitty_flags, locks| KeyboardConfig { kitty_flags, locks, ..Default::default() };
        check(&[
            ("caps a, flag 8", chord("us", &[58], 30, f(8, 64)), "\x1b[97;65u"),
            ("caps a, flags 31", chord("us", &[58], 30, f(31, 64)), "\x1b[97;65;65u"),
            ("caps C-a, flag 8", chord("us", &[58, C], 30, f(8, 64)), "\x1b[97;69u"),
            ("num Up, flag 8", chord("us", &[69], 103, f(8, 128)), "\x1b[1;129A"),
            ("num Up, flag 1", chord("us", &[69], 103, f(1, 128)), "\x1b[A"),
            ("caps a, flag 1", chord("us", &[58], 30, f(1, 64)), "A"),
            ("caps Enter, flag 1", chord("us", &[58], 28, f(1, 64)), "\r"),
        ]);
    }

    #[test]
    fn kitty_reports_keys_without_a_legacy_sequence() {
        let f = |kitty_flags| KeyboardConfig { kitty_flags, ..Default::default() };
        check(&[
            ("Menu", chord("us", &[], 127, f(0)), ""),
            ("Menu, flag 1", chord("us", &[], 127, f(1)), "\x1b[57363u"),
            ("C-Menu, flag 8", chord("us", &[C], 127, f(8)), "\x1b[57363;5u"),
            ("Pause, flag 8", chord("us", &[], 119, f(8)), "\x1b[57362u"),
        ]);
        let key = |sym| keysym_to_bytes_with_mods(xkb::Keysym::new(sym), "", false, false, false, &f(1));
        assert_eq!(key(keysyms::KEY_F13), b"\x1b[57376u");
        assert_eq!(key(keysyms::KEY_F35), b"\x1b[57398u");
    }

    #[test]
    fn modify_other_keys_level_one_matches_xterm() {
        let m = KeyboardConfig { modify_other_keys: 1, ..Default::default() };
        check(&[
            ("C-SPC", chord("us", &[C], 57, m), "\0"),
            ("C-.", chord("us", &[C], 52, m), "\x1b[27;5;46~"),
            ("C-;", chord("us", &[C], 39, m), "\x1b[27;5;59~"),
            ("C-1", chord("us", &[C], 2, m), "\x1b[27;5;49~"),
            ("C-3", chord("us", &[C], 4, m), "\x1b"),
            ("C-a", chord("us", &[C], 30, m), "\x01"),
            ("C-[", chord("us", &[C], 26, m), "\x1b"),
            ("C-S-a", chord("us", &[C, S], 30, m), "\x1b[27;6;65~"),
            ("C-RET", chord("us", &[C], 28, m), "\x1b[27;5;13~"),
            ("S-RET", chord("us", &[S], 28, m), "\x1b[27;2;13~"),
            ("C-BS", chord("us", &[C], 14, m), "\x08"),
            ("ru C-a", chord("us,ru", &[C], 30, m), "\x01"),
        ]);
    }
}

#[cfg(test)]
mod binding_layout_tests {
    use super::*;
    use crate::config::{ParsedKeybinds, KeybindConfig};

    #[test]
    fn punctuation_bindings_follow_the_key_labels() {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let hit = |layout: &str, held: &[u32], code: u32, keys: &[String]| {
            let map = xkb::Keymap::new_from_names(&context, "", "", layout, "", None, xkb::COMPILE_NO_FLAGS).unwrap();
            let mut mods = ModifierState::new(map);
            for k in held { mods.update_key(xkb::Keycode::new(k + 8), xkb::KeyDirection::Down); }
            let (mods_shift, mods_ctrl, mods_alt) = mods.current();
            let raw = RawKeyEvent {
                keycode: code, keysym: mods.state.key_get_one_sym(xkb::Keycode::new(code + 8)).raw(),
                xkb_state: 0, locks: 0, is_press: true, utf8: Default::default(), action: KeyAction::Press,
                alternate: AlternateKeys::from_layout(&mods, code, mods_shift), keypad: None, num_lock: false,
                mods_super: false, repeat_chord_changed: false, mods_shift, mods_ctrl, mods_alt, time_usec: 0,
            };
            raw.matches_binding(&ParsedKeybinds::parse(keys))
        };
        let (vim, base) = (KeybindConfig::vim_preset(), KeybindConfig::default_preset());
        let c = &[KEY_LEFTCTRL][..];
        let cs = &[KEY_LEFTCTRL, KEY_LEFTSHIFT][..];
        let k = |s: &str| vec![s.to_string()];
        let cases = [
            ("us ctrl+=", hit("us", c, 13, &base.font_increase), true),
            ("us ctrl+shift+=", hit("us", cs, 13, &base.font_increase), true),
            ("us ctrl+shift+backslash", hit("us", cs, 43, &vim.split_down), true),
            ("us ctrl+shift+[", hit("us", cs, 26, &k("ctrl+shift+[")), true),
            ("jp Ctrl+Plus", hit("jp", cs, 39, &base.font_increase), true),
            ("jp Ctrl+^ stays with the app", hit("jp", c, 13, &base.font_increase), false),
            ("jp ctrl+minus", hit("jp", c, 12, &base.font_decrease), true),
            ("jp ctrl+shift+minus", hit("jp", cs, 12, &base.font_decrease), true),
            ("jp ctrl+shift+minus is not plus", hit("jp", cs, 12, &base.font_increase), false),
            ("jp yen splits", hit("jp", cs, 124, &vim.split_down), true),
            ("jp ro splits", hit("jp", cs, 89, &vim.split_down), true),
            ("jp ] does not split", hit("jp", cs, 43, &vim.split_down), false),
            ("jp [", hit("jp", c, 27, &k("ctrl+[")), true),
            ("jp @ is not [", hit("jp", c, 26, &k("ctrl+[")), false),
            ("jp ]", hit("jp", c, 43, &k("ctrl+]")), true),
            ("de Ctrl+Plus", hit("de", c, 27, &base.font_increase), true),
            ("de Ctrl+Minus", hit("de", c, 53, &base.font_decrease), true),
            ("de position of ] kept", hit("de", c, 27, &k("ctrl+]")), true),
            ("de position of backslash kept", hit("de", cs, 43, &vim.split_down), true),
            ("gb backslash key", hit("gb", cs, 86, &vim.split_down), true),
            ("us ctrl+shift+'", hit("us", cs, 40, &k("ctrl+shift+'")), true),
            ("us `", hit("us", c, 41, &k("ctrl+`")), true),
            ("jp ;", hit("jp", c, 39, &k("ctrl+;")), true),
            ("jp ; is not plus", hit("jp", c, 39, &base.font_increase), false),
            ("jp shift+;", hit("jp", cs, 39, &k("ctrl+shift+;")), true),
            ("jp /", hit("jp", c, 53, &k("ctrl+/")), true),
            ("jp position of ' kept", hit("jp", c, 40, &k("ctrl+'")), true),
            ("de - is not /", hit("de", c, 53, &k("ctrl+/")), false),
            ("de .", hit("de", c, 52, &k("ctrl+.")), true),
            ("fr ,", hit("fr", c, 50, &k("ctrl+,")), true),
            ("fr ; is not ,", hit("fr", c, 51, &k("ctrl+,")), false),
            ("fr ;", hit("fr", c, 51, &k("ctrl+;")), true),
        ];
        let bad: Vec<_> = cases.iter().filter(|(_, got, want)| got != want).map(|c| c.0).collect();
        assert!(bad.is_empty(), "{bad:#?}");
    }
}
