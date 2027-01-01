use super::{Config, KeyTarget, KeybindConfig, ParsedKeybind};
use anyhow::Result;
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::Path;
use toml::Value;

#[derive(Default, Debug)]
pub(super) struct Diagnostics {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    /// Settings with a new name. They still work.
    pub notes: Vec<String>,
}

impl Diagnostics {
    pub fn log(&self) {
        for message in self.errors.iter().chain(&self.warnings) {
            log::warn!("Configuration: {message}");
        }
        for message in &self.notes { log::info!("Configuration: {message}"); }
    }

    // Compare against a round trip of this layer's typed result. This includes
    // optional fields and connector names that are absent from the defaults.
    pub fn check_fields(&mut self, path: &Path, input: &Value, cfg: &Config) {
        match Value::try_from(cfg) {
            Ok(typed) => self.compare_fields(path, "", input, &typed),
            Err(e) => self.errors.push(format!("{}: {e}", path.display())),
        }
    }

    fn compare_fields(&mut self, path: &Path, prefix: &str, input: &Value, typed: &Value) {
        let Some(table) = input.as_table() else {
            return;
        };
        for (name, value) in table {
            let field = format!("{prefix}{name}");
            if let Some(child) = typed.get(name) {
                self.compare_fields(path, &format!("{field}."), value, child);
            } else if field != "display.outputs" {
                self.errors
                    .push(format!("{}: unknown setting {field:?}", path.display()));
            }
        }
    }

    pub fn finish(mut self, mut cfg: Config) -> (Config, Self) {
        let mut seen = HashMap::new();
        self.check_keys("keybinds.", cfg.keybinds.entries(), &mut seen);
        for (name, table) in &cfg.key_tables {
            let prefix = format!("key_tables.{name}.");
            if table.enter.is_empty() {
                self.errors.push(format!("{prefix}enter is missing"));
            }
            self.check_keys(&prefix, [("enter".to_string(), table.enter.clone())].into(), &mut seen);
            match table.keybinds() {
                Ok(keys) => self.check_keys(&prefix, keys.entries(), &mut HashMap::new()),
                Err(e) => self.errors.push(format!("key_tables.{name}: {e}")),
            }
        }
        let display = &cfg.display;
        self.check_display(
            "display",
            display.resolution.as_deref(),
            Some(display.rotation.into()),
        );
        for (name, profile) in &display.outputs {
            self.check_display(
                &format!("display.outputs.{name:?}"),
                profile.resolution.as_deref(),
                profile.rotation,
            );
        }
        for (section, speed, factor) in [
            ("mouse", cfg.mouse.accel_speed, cfg.mouse.scroll_factor),
            ("touchpad", cfg.touchpad.accel_speed, cfg.touchpad.scroll_factor),
        ] {
            if speed.is_some_and(|speed| !(-1.0..=1.0).contains(&speed)) {
                self.errors.push(format!("{section}.accel_speed must be between -1.0 and 1.0"));
            }
            if !(0.1..=10.0).contains(&factor) {
                self.errors.push(format!("{section}.scroll_factor must be between 0.1 and 10.0"));
            }
        }
        if !(0.1..=1.0).contains(&cfg.appearance.inactive_pane_opacity) {
            self.errors.push("appearance.inactive_pane_opacity must be between 0.1 and 1.0".into());
            cfg.appearance.inactive_pane_opacity = 1.0;
        }
        if !self.errors.is_empty() {
            cfg.security.allow_kitty_remote = false;
        }
        (cfg, self)
    }

    fn check_display(&mut self, section: &str, resolution: Option<&str>, rotation: Option<i64>) {
        if let Some(value) = resolution {
            if !matches!(value, "auto" | "current" | "preferred")
                && crate::drm::display::parse_resolution(value).is_none()
            {
                self.errors
                    .push(format!("invalid {section}.resolution = {value:?}"));
            }
        }
        if !matches!(rotation, None | Some(0 | 90 | 180 | 270)) {
            self.errors
                .push(format!("{section}.rotation must be 0, 90, 180 or 270"));
        }
    }

    /// `seen` names the action of every key checked so far.
    fn check_keys(&mut self, prefix: &str, keys: BTreeMap<String, Vec<String>>,
        seen: &mut HashMap<(bool, bool, bool, KeyTarget), String>)
    {
        for (action, bindings) in keys {
            let name = format!("{prefix}{action}");
            let action = if prefix == "keybinds." { action } else { name.clone() };
            for key in bindings {
                // An empty entry skips the number of that tab.
                if key.is_empty() && name.ends_with(".select_tab") { continue; }
                let parsed = ParsedKeybind::parse(&key);
                let Some(id) = parsed.chord() else {
                    self.errors
                        .push(format!("{name}: invalid binding {key:?}"));
                    continue;
                };
                if let KeyTarget::Code(code) = id.3 {
                    if parsed.ctrl
                        && parsed.alt
                        && crate::input::evdev::vt_for_function_key(code).is_some()
                    {
                        self.warnings.push(format!(
                            "{name}: {key:?} is reserved for VT switching"
                        ));
                    }
                }
                match seen.entry(id) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(action.clone());
                    }
                    std::collections::hash_map::Entry::Occupied(entry) => {
                        let first = entry.get();
                        if first == &action {
                            self.warnings
                                .push(format!("{name}: duplicate binding {key:?}"));
                        } else {
                            self.warnings.push(format!(
                                "possible key conflict {key:?}: {first} and {action}"
                            ));
                        }
                    }
                }
            }
        }
    }
}

impl KeybindConfig {
    // Use the same action names as the TOML file, including unbound actions.
    pub(crate) fn entries(&self) -> BTreeMap<String, Vec<String>> {
        Value::try_from(self).unwrap().try_into().unwrap()
    }
}

impl Config {
    pub fn inspect(list: bool) -> Result<()> {
        let (cfg, diagnostics) = Self::load_checked(false);
        for warning in &diagnostics.warnings {
            eprintln!("Warning: {warning}");
        }
        for note in &diagnostics.notes {
            eprintln!("Note: {note}");
        }
        if !diagnostics.errors.is_empty() {
            anyhow::bail!("{}", diagnostics.errors.join("\n"));
        }
        let mut output = std::io::stdout().lock();
        if list {
            for (action, keys) in cfg.keybinds.entries() {
                writeln!(output, "{action:24} {}", Value::try_from(keys)?)?;
            }
            for (name, table) in &cfg.key_tables {
                writeln!(output, "\n{:24} {}", format!("key_tables.{name}"), Value::try_from(&table.enter)?)?;
                let keys = table.keybinds()?.entries();
                for action in table.actions().filter(|action| !keys[*action].is_empty()) {
                    writeln!(output, "  {action:22} {}", Value::try_from(&keys[action])?)?;
                }
            }
        } else {
            match diagnostics.warnings.len() {
                0 => writeln!(output, "Configuration OK")?,
                1 => writeln!(output, "Configuration OK (1 warning)")?,
                n => writeln!(output, "Configuration OK ({n} warnings)")?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_tables_are_checked_and_merged() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| { let path = dir.path().join(name); std::fs::write(&path, text).unwrap(); path };
        let system = write("system.toml", "[key_tables.panes]\nenter = 'ctrl+b'\npane_left = 'h'\npane_right = 'l'\n");
        let user = write("user.toml", "[keybinds]\npreset = 'none'\npaste = 'ctrl+shift+v'\n\
            [key_tables.panes]\npane_right = ['n', 'right']\nonce = true\n");
        let (cfg, found) = Config::load_layers(&system, Some(&user), Diagnostics::default());
        assert!(found.errors.is_empty() && found.warnings.is_empty(), "{found:?}");
        let used: Vec<_> = cfg.keybinds.entries().into_iter().filter(|(_, keys)| !keys.is_empty()).map(|(a, _)| a).collect();
        assert!(used.iter().all(|action| action == "paste" || action.starts_with("display_")), "{used:?}");
        assert!(used.contains(&"paste".to_string()) && used.len() > 1);
        let table = &cfg.key_tables["panes"];
        assert!(table.once && table.enter == ["ctrl+b"]);
        let keys = table.keybinds().unwrap();
        assert_eq!((keys.pane_left, keys.pane_right), (vec!["h".to_string()], vec!["n".to_string(), "right".to_string()]));
        assert!(keys.copy.is_empty());

        // The same key may be used in every table, and a tab may have none.
        let user = write("user.toml", "[key_tables.more]\nenter = 'f9'\npane_left = 'h'\nselect_tab = ['1', '', '3']\n");
        let (cfg, found) = Config::load_layers(&system, Some(&user), Diagnostics::default());
        assert!(found.errors.is_empty() && found.warnings.is_empty(), "{found:?}");
        assert_eq!(cfg.keybinds.entries(), KeybindConfig::default().entries());
        for (text, error) in [
            ("[key_tables.x]\npane_left = 'h'\n", "key_tables.x.enter is missing"),
            ("[key_tables.x]\nenter = 'f9'\npane_left = ''\n", "key_tables.x.pane_left: invalid binding"),
            ("[key_tables.x]\nenter = 'f9'\npane_lef = 'h'\n", "unknown action \"pane_lef\""),
            ("[key_tables.x]\nenter = 'f9'\ndisplay_next = 'h'\n", "unknown action"),
            ("[key_tables.x]\nenter = 'f9'\npane_left = 'hh'\n", "key_tables.x.pane_left: invalid binding"),
            ("[key_tables.x]\nenter = 'f9'\npane_left = 3\n", "key_tables.x: "),
        ] {
            let user = write("user.toml", text);
            let (_, found) = Config::load_layers(&system, Some(&user), Diagnostics::default());
            assert!(found.errors.iter().any(|e| e.contains(error)), "{text} {found:?}");
        }
        let user = write("user.toml", "[key_tables.x]\nenter = 'ctrl+shift+v'\npane_left = 'h'\npane_right = 'h'\n[keybinds]\ncopy = 'ctrl+shift+v'\n");
        let (_, found) = Config::load_layers(&system, Some(&user), Diagnostics::default());
        assert_eq!(found.warnings.len(), 2, "{found:?}");
    }

    #[test]
    fn presets_have_no_invalid_or_overlapping_keys() {
        for keys in [
            KeybindConfig::default_preset(),
            KeybindConfig::vim_preset(),
            KeybindConfig::emacs_preset(),
        ] {
            let mut report = Diagnostics::default();
            report.check_keys("keybinds.", keys.entries(), &mut HashMap::new());
            assert!(
                report.errors.is_empty() && report.warnings.is_empty(),
                "{report:?}"
            );
        }
    }

    #[test]
    fn compare_runtime_targets_and_keep_empty_actions() {
        let mut keys = KeybindConfig::default_preset();
        keys.copy = vec!["Shift+CONTROL+return".into(), "ctrl+shift+enter".into()];
        keys.paste = vec!["ctrl++".into()];
        keys.search.clear();
        keys.swap_up = vec!["Shift+Ctrl+Alt+F12".into()];
        let mut report = Diagnostics::default();
        report.check_keys("keybinds.", keys.entries(), &mut HashMap::new());
        assert!(report.errors.is_empty());
        assert!(report.warnings.iter().any(|w| w.contains("duplicate")));
        assert!(report
            .warnings
            .iter()
            .any(|w| w.contains("copy and split_right")));
        assert!(report
            .warnings
            .iter()
            .any(|w| w.contains("font_increase and paste")));
        assert!(report.warnings.iter().any(|w| w.contains("VT switching")));
        assert!(keys.entries()["search"].is_empty());
    }

    #[test]
    fn invalid_keys_do_not_match() {
        for key in [
            "",
            "ctrl",
            "ctrl+ctrl+c",
            "alt+g,l",
            "a+b",
            "super+a",
            "f13",
            "ctrl+",
        ] {
            assert!(ParsedKeybind::parse(key).target().is_none(), "{key}");
        }
    }

    #[test]
    fn inspect_merged_keys_and_preserve_dynamic_fields() {
        let dir = tempfile::tempdir().unwrap();
        let system = dir.path().join("system.toml");
        let user = dir.path().join("user.toml");
        std::fs::write(&system, "[keybinds]\ncopy = 'ctrl+shift+v'").unwrap();
        std::fs::write(
            &user,
            "[keybinds]\npaste = []\n[display.outputs.HDMI-A-1]\nresolution = '1920x1080@60'",
        )
        .unwrap();
        let (cfg, report) = Config::load_layers(&system, Some(&user), Diagnostics::default());
        assert!(
            report.errors.is_empty() && report.warnings.is_empty(),
            "{report:?}"
        );
        assert_eq!(cfg.keybinds.entries()["copy"], ["ctrl+shift+v"]);
        assert!(cfg.keybinds.entries()["paste"].is_empty());

        std::fs::write(&user, "[keybinds]\ncoppy = []\npaste = 'ctrl+q,w'\n[display]\nrotation = 25\nresolution = '10x0'").unwrap();
        let (_, report) = Config::load_layers(&system, Some(&user), Diagnostics::default());
        for field in [
            "keybinds.coppy",
            "keybinds.paste",
            "display.rotation",
            "display.resolution",
        ] {
            assert!(
                report.errors.iter().any(|e| e.contains(field)),
                "{report:?}"
            );
        }
    }
}
