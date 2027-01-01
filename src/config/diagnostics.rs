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
}

impl Diagnostics {
    pub fn log(&self) {
        for message in self.errors.iter().chain(&self.warnings) {
            log::warn!("Configuration: {message}");
        }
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
        self.check_keys(&cfg.keybinds);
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

    fn check_keys(&mut self, keys: &KeybindConfig) {
        let mut seen = HashMap::new();
        for (action, bindings) in keys.entries() {
            for key in bindings {
                let parsed = ParsedKeybind::parse(&key);
                let Some(target) = parsed.target() else {
                    self.errors
                        .push(format!("keybinds.{action}: invalid binding {key:?}"));
                    continue;
                };
                if let KeyTarget::Code(code) = target {
                    if parsed.ctrl
                        && parsed.alt
                        && crate::input::evdev::vt_for_function_key(code).is_some()
                    {
                        self.warnings.push(format!(
                            "keybinds.{action}: {key:?} is reserved for VT switching"
                        ));
                    }
                }
                let id = (parsed.ctrl, parsed.shift, parsed.alt, target);
                match seen.entry(id) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(action.clone());
                    }
                    std::collections::hash_map::Entry::Occupied(entry) => {
                        let first = entry.get();
                        if first == &action {
                            self.warnings
                                .push(format!("keybinds.{action}: duplicate binding {key:?}"));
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
    fn entries(&self) -> BTreeMap<String, Vec<String>> {
        Value::try_from(self).unwrap().try_into().unwrap()
    }
}

impl Config {
    pub fn inspect(list: bool) -> Result<()> {
        let (cfg, diagnostics) = Self::load_checked(false);
        for warning in &diagnostics.warnings {
            eprintln!("Warning: {warning}");
        }
        if !diagnostics.errors.is_empty() {
            anyhow::bail!("{}", diagnostics.errors.join("\n"));
        }
        let mut output = std::io::stdout().lock();
        if list {
            for (action, keys) in cfg.keybinds.entries() {
                writeln!(output, "{action:24} {}", Value::try_from(keys)?)?;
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
    fn presets_have_no_invalid_or_overlapping_keys() {
        for keys in [
            KeybindConfig::default_preset(),
            KeybindConfig::vim_preset(),
            KeybindConfig::emacs_preset(),
        ] {
            let mut report = Diagnostics::default();
            report.check_keys(&keys);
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
        report.check_keys(&keys);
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
