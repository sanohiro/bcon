//! Display recovery must work even when the IME or PTY is stalled.
use super::evdev::{check_vt_switch, KeyAction, RawKeyEvent};
use crate::config::{KeybindConfig, ParsedKeybinds};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Next,
    Restore,
    Safe,
}

#[derive(Default)]
pub struct DisplayKeys {
    bindings: Vec<(Action, ParsedKeybinds)>,
    // Keep swallowing releases even after cancellation or a configuration reload.
    captured: Vec<u32>,
    hold: Option<(Instant, Action)>,
}

impl DisplayKeys {
    pub fn configure(&mut self, cfg: &KeybindConfig) {
        self.hold = None;
        self.bindings = [
            (Action::Next, &cfg.display_next),
            (Action::Restore, &cfg.display_restore),
            (Action::Safe, &cfg.display_safe),
        ]
        .map(|(action, keys)| (action, ParsedKeybinds::parse(keys)))
        .into();
    }

    pub fn reset(&mut self) {
        self.hold = None;
        self.captured.clear();
    }

    pub fn event(&mut self, key: &RawKeyEvent, now: Instant) -> bool {
        if let Some(i) = self.captured.iter().position(|&c| c == key.keycode) {
            if key.action == KeyAction::Release {
                self.captured.swap_remove(i);
                self.hold = None;
            }
            return true;
        }
        if key.action == KeyAction::Repeat {
            return false;
        }
        // Any intervening key transition (including releasing a modifier)
        // cancels the gesture. Never re-arm from an autorepeat.
        self.hold = None;
        if key.action != KeyAction::Press || check_vt_switch(key).is_some() {
            return false;
        }
        for (action, binding) in &self.bindings {
            if key.matches_binding(binding) {
                if self.captured.is_empty() {
                    self.hold = Some((now + Duration::from_secs(2), *action));
                }
                self.captured.push(key.keycode);
                return true;
            }
        }
        false
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.hold.map(|h| h.0)
    }

    pub fn take(&mut self, now: Instant) -> Option<Action> {
        if self.deadline()? <= now {
            self.hold.take().map(|h| h.1)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(keycode: u32, action: KeyAction) -> RawKeyEvent {
        RawKeyEvent {
            alternate: None,
            keypad: None, num_lock: false, mods_super: false, repeat_chord_changed: false,
            keycode,
            action,
            time_usec: 0,
            keysym: 0,
            xkb_state: 0, locks: 0,
            utf8: "".into(),
            is_press: action != KeyAction::Release,
            mods_ctrl: true,
            mods_shift: true,
            mods_alt: true,
        }
    }

    #[test]
    fn exact_hold_fires_once_and_consumes_release() {
        let t = Instant::now();
        for cfg in [
            KeybindConfig::default_preset(),
            KeybindConfig::vim_preset(),
            KeybindConfig::emacs_preset(),
        ] {
            let mut keys = DisplayKeys::default();
            keys.configure(&cfg);
            for (code, action) in [
                (25, Action::Next),
                (19, Action::Restore),
                (31, Action::Safe),
            ] {
                assert!(keys.event(&key(code, KeyAction::Press), t));
                assert!(keys.event(&key(code, KeyAction::Repeat), t));
                assert_eq!(keys.take(t + Duration::from_millis(1999)), None);
                assert_eq!(keys.take(t + Duration::from_secs(2)), Some(action));
                assert_eq!(keys.take(t + Duration::from_secs(5)), None);
                assert!(keys.event(&key(code, KeyAction::Release), t));
            }
        }
    }

    #[test]
    fn interruptions_and_disabling_never_trigger() {
        let t = Instant::now();
        let mut cfg = KeybindConfig::default_preset();
        let mut keys = DisplayKeys::default();
        keys.configure(&cfg);
        for code in [25, 29, 42, 56] {
            keys.event(&key(25, KeyAction::Press), t);
            keys.event(&key(code, KeyAction::Release), t);
            assert_eq!(keys.deadline(), None);
            keys.reset();
        }
        let mut extra = key(31, KeyAction::Press);
        extra.mods_super = true;
        assert!(!keys.event(&extra, t));
        assert_eq!(keys.deadline(), None);
        for mask in 0..7 {
            let mut k = key(31, KeyAction::Press);
            k.mods_alt = mask & 1 != 0;
            k.mods_ctrl = mask & 2 != 0;
            k.mods_shift = mask & 4 != 0;
            assert!(!keys.event(&k, t));
        }
        assert!(keys.event(&key(25, KeyAction::Press), t));
        keys.reset();
        assert_eq!(keys.deadline(), None);
        cfg.display_next.clear();
        cfg.display_restore = vec!["ctrl+alt+shift+d".into()];
        keys.configure(&cfg);
        assert!(!keys.event(&key(25, KeyAction::Press), t));
        assert!(keys.event(&key(32, KeyAction::Press), t));
        keys.configure(&cfg);
        assert!(keys.event(&key(32, KeyAction::Release), t));
        assert_eq!(keys.deadline(), None);
    }
}
