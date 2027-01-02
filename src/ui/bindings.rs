//! The configured keys, and the tables behind a prefix key.

use crate::{config, input, pane};

// Both startup and live reload build a complete binding set before installing it.
macro_rules! bindings {
    ($($action:ident),* $(,)?) => {
        pub struct Bindings {
            $(pub $action: config::ParsedKeybinds,)*
            pub swap: [(pane::NavDirection, config::ParsedKeybinds); 4],
        }

        impl Bindings {
            /// Whether any action has this key
            pub fn matches(&self, key: &input::evdev::RawKeyEvent) -> bool {
                $(key.matches_binding(&self.$action))||* || self.swap.iter().any(|(_, keys)| key.matches_binding(keys))
            }

            pub fn new(keys: &config::KeybindConfig) -> Self {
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
pub struct KeyTable {
    pub enter: config::ParsedKeybinds,
    pub once: bool,
    pub keys: Bindings,
    /// The plain arrows swap panes, so the pane navigation keys do too
    arrows_swap: bool,
    /// Shown while the table is active, in the order of the file
    pub help: Vec<String>,
}

impl KeyTable {
    pub fn load(cfg: &config::Config) -> Vec<Self> {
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
    pub fn swap_choice(&self, key: &input::evdev::RawKeyEvent, shortcuts: &Bindings) -> Option<pane::NavDirection> {
        (self.arrows_swap && !self.keys.matches(key) && !key.matches_binding(&self.enter))
            .then(|| shortcuts.swap_choice(key)).flatten()
    }

    /// Accept the keys of the table while the modifiers of the prefix are
    /// still held, so that a quick hand need not wait.
    pub fn forget_held_prefix(&self, key: &mut input::evdev::RawKeyEvent) {
        let held = self.enter.bindings.iter()
            .any(|enter| (enter.ctrl, enter.shift, enter.alt) == (key.mods_ctrl, key.mods_shift, key.mods_alt));
        if !held || key.matches_binding(&self.enter) || self.keys.matches(key)
            || input::evdev::check_vt_switch(key).is_some() { return; }
        let plain = input::evdev::RawKeyEvent { mods_ctrl: false, mods_shift: false, mods_alt: false, ..key.clone() };
        if self.keys.matches(&plain) { *key = plain; }
    }
}

impl Bindings {
    /// Direction chosen at the swap prompt. Arrows always work. The pane
    /// navigation keys work too, with or without their modifiers, so a
    /// preset keeps one set of direction keys.
    pub fn swap_choice(&self, key: &input::evdev::RawKeyEvent) -> Option<pane::NavDirection> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_table_accepts_keys_while_the_prefix_is_held() {
        let tables = KeyTable::load(&config::Config::default());
        let press = |keycode, (mods_ctrl, mods_shift, mods_alt)| {
            let mut key = input::evdev::RawKeyEvent {
                alternate: None, keypad: None, num_lock: false, mods_super: false, repeat_chord_changed: false,
                keycode, action: input::KeyAction::Press, time_usec: 0, keysym: 0, xkb_state: 0, locks: 0, utf8: "".into(),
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
                keycode, action: input::KeyAction::Press, time_usec: 0, keysym, xkb_state: 0, locks: 0, utf8: "".into(),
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

    #[test]
    fn swap_prompt_accepts_arrows_and_pane_navigation_keys() {
        use pane::NavDirection::*;
        use xkbcommon::xkb::keysyms;
        let key = |keycode, keysym, held| input::evdev::RawKeyEvent {
            alternate: None, keypad: None, num_lock: false, mods_super: false,
            repeat_chord_changed: false, keycode, action: input::KeyAction::Press, time_usec: 0,
            keysym, xkb_state: 0, locks: 0, utf8: "".into(), is_press: true,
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
}
