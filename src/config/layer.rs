//! Merges the configuration files: names from 1.x, the key preset and the
//! precedence of configured keys.

use super::{merge_value, Config, Diagnostics, KeyTarget, KeybindConfig, ParsedKeybind};
use anyhow::Result;
use std::collections::{BTreeMap, HashMap};
use toml::{Table, Value};

/// Names accepted by `keybinds.preset`
pub const KEY_PRESETS: &[&str] = &["default", "vim", "emacs", "none"];

/// The display keys recover a dark screen. Nothing but their own setting
/// changes them.
pub fn recovers_display(action: &str) -> bool {
    action.starts_with("display_")
}

/// Every action without a key
pub fn unbound() -> Table {
    KeybindConfig::default().entries().into_keys().map(|action| (action, Value::Array(Vec::new()))).collect()
}

fn preset(name: &str) -> Result<Table> {
    let keys = match name {
        "default" | "none" => KeybindConfig::default_preset(),
        "vim" => KeybindConfig::vim_preset(),
        "emacs" => KeybindConfig::emacs_preset(),
        _ => anyhow::bail!("keybinds.preset must be one of {}, not {name:?}", KEY_PRESETS.join(", ")),
    };
    let mut keys: Table = Value::try_from(keys)?.try_into()?;
    if name == "none" {
        keys.retain(|action, _| recovers_display(action));
        for (action, empty) in unbound() { keys.entry(action).or_insert(empty); }
    }
    Ok(keys)
}

/// Keys by action or table, each with the number of the file that assigned it
type Keys = BTreeMap<String, Vec<(usize, String)>>;

/// The keys of an action, written as a string or as a list
fn bindings(value: &Value, file: usize) -> Vec<(usize, String)> {
    let list = value.as_array().map_or(std::slice::from_ref(value), Vec::as_slice);
    list.iter().filter_map(Value::as_str).map(|key| (file, key.to_owned())).collect()
}

fn section<'a>(layer: &'a mut Table, name: &str) -> Option<&'a mut Table> {
    layer.get_mut(name).and_then(Value::as_table_mut)
}

/// Accept the settings of 1.x that moved or went away. Returns the keys of
/// `copy_url`, which the labels replace.
fn rename(layer: &mut Table, notes: &mut Vec<String>) -> Option<Value> {
    for name in ["tap_to_click", "natural_scroll", "disable_while_typing"] {
        let Some(value) = section(layer, "mouse").and_then(|mouse| mouse.remove(name)) else { continue };
        let hint = if name == "natural_scroll" { ". mouse.wheel_natural_scroll reverses the wheel" } else { "" };
        notes.push(format!("mouse.{name} is now touchpad.{name}{hint}"));
        layer.entry("touchpad").or_insert_with(|| Table::new().into());
        if let Some(pad) = section(layer, "touchpad") { pad.entry(name).or_insert(value); }
    }
    if section(layer, "appearance").is_some_and(|appearance| appearance.contains_key("scale")) {
        notes.push("appearance.scale still works, but font.size alone sets the text size".into());
    }
    if let Some(apps) = section(layer, "terminal").and_then(|terminal| terminal.remove("ime_disabled_apps")) {
        if apps.as_array().is_none_or(|apps| !apps.is_empty()) {
            notes.push("terminal.ime_disabled_apps has no effect".into());
        }
    }
    let urls = section(layer, "keybinds").and_then(|keys| keys.remove("copy_url"));
    if urls.as_ref().is_some_and(|urls| !bindings(urls, 0).is_empty()) {
        notes.push("keybinds.copy_url is now part of keybinds.hints, which labels links too".into());
    }
    urls
}

/// The built-in settings and the files read so far, each merged over the
/// ones before it. A key belongs to the action in the last file that assigns
/// it, so one line is enough to move a key. Presets count as built-in. Only
/// `finish` settles this, as a later file may move a key once more.
#[derive(Clone)]
pub struct Layers {
    value: Value,
    files: usize,
    keys: Keys,
    /// Whether the preset comes with the built-in key tables
    builtin_tables: bool,
    /// The key tables of the files alone, and who assigned their keys
    tables: Value,
    table_keys: BTreeMap<String, Keys>,
}

/// The last file that assigns each key
type Owners = HashMap<(bool, bool, bool, KeyTarget), usize>;

fn owners<'a>(keys: impl Iterator<Item = &'a Vec<(usize, String)>>) -> Owners {
    let mut owners = Owners::new();
    for (file, key) in keys.flatten() {
        let Some(chord) = ParsedKeybind::parse(key).chord() else { continue };
        let owner = owners.entry(chord).or_insert(*file);
        *owner = (*owner).max(*file);
    }
    owners
}

/// Take the keys that a later file assigned to something else. Returns
/// whether any was taken.
fn settle(name: &str, keys: &mut Vec<(usize, String)>, owners: &Owners, notes: &mut Vec<String>) -> bool {
    let lost = |(file, key): &(usize, String)|
        ParsedKeybind::parse(key).chord().is_some_and(|chord| owners[&chord] > *file);
    if !keys.iter().any(lost) { return false; }
    if name.ends_with("select_tab") {
        // An empty entry keeps the numbers of the following tabs.
        for key in keys.iter_mut().filter(|key| lost(key)) { key.1.clear(); }
        return true;
    }
    let last = keys.last().map(|(_, key)| key.clone()).unwrap_or_default();
    keys.retain(|key| !lost(key));
    if keys.is_empty() { notes.push(format!("{name} has no key left. Your settings use {last:?} for something else")); }
    true
}

fn list(keys: &[(usize, String)]) -> Value {
    Value::Array(keys.iter().map(|(_, key)| key.as_str().into()).collect())
}

fn table_keys(table: &Table, file: usize) -> impl Iterator<Item = (String, Vec<(usize, String)>)> + '_ {
    table.iter().filter(|(name, _)| *name != "once").map(move |(name, value)| (name.clone(), bindings(value, file)))
}

impl Layers {
    pub fn new() -> Self {
        let value = Value::try_from(Config::default()).expect("Config::default must serialize cleanly");
        let keys = value["keybinds"].as_table().into_iter().flatten()
            .map(|(action, keys)| (action.clone(), bindings(keys, 0))).collect();
        Self { value, files: 0, keys, builtin_tables: true, tables: Table::new().into(), table_keys: BTreeMap::new() }
    }

    /// Merge a file. This also gives its settings the names of this version.
    pub fn add(&mut self, layer: &mut Value, notes: &mut Vec<String>) -> Result<()> {
        self.files += 1;
        if let Some(layer) = layer.as_table_mut() {
            let urls = rename(layer, notes);
            if let Some(own) = section(layer, "keybinds") {
                match own.remove("preset") {
                    None => {}
                    Some(Value::String(name)) => {
                        self.keys = preset(&name)?.iter().map(|(action, keys)| (action.clone(), bindings(keys, 0))).collect();
                        self.builtin_tables = name != "none";
                    }
                    Some(other) => anyhow::bail!("keybinds.preset must be a string, not {}", other.type_str()),
                }
                for (action, value) in own {
                    if let Some(keys) = self.keys.get_mut(action.as_str()) { *keys = bindings(value, self.files); }
                }
            }
            if let Some(urls) = urls {
                self.keys.entry("hints".into()).or_default().extend(bindings(&urls, self.files));
            }
            if let Some(tables) = layer.get("key_tables") {
                merge_value(&mut self.tables, tables.clone());
                for (name, table) in tables.as_table().into_iter().flatten() {
                    let Some(table) = table.as_table() else { continue };
                    self.table_keys.entry(name.clone()).or_default().extend(table_keys(table, self.files));
                }
            }
        }
        merge_value(&mut self.value, layer.clone());
        Ok(())
    }

    /// The settings with every key as written, to check the types of a file
    pub fn config(&self) -> Result<Config> {
        Ok(self.value.clone().try_into()?)
    }

    /// Give every key to one action and check the result
    pub fn finish(mut self, mut diagnostics: Diagnostics) -> (Config, Diagnostics) {
        let notes = &mut diagnostics.notes;
        let mut tables = Value::Table(Table::new());
        if self.builtin_tables {
            tables = Value::try_from(Config::default().key_tables).expect("the built-in key tables must serialize cleanly");
            for (name, table) in tables.as_table().into_iter().flatten() {
                let keys = self.table_keys.entry(name.clone()).or_default();
                for (action, value) in table_keys(table.as_table().unwrap_or(&Table::new()), 0) {
                    keys.entry(action).or_insert(value);
                }
            }
        }
        merge_value(&mut tables, self.tables);

        let prefixes = self.table_keys.values().filter_map(|keys| keys.get("enter"));
        let shortcuts = owners(self.keys.values().chain(prefixes));
        for (action, keys) in self.keys.iter_mut().filter(|(action, _)| !recovers_display(action)) {
            settle(action, keys, &shortcuts, notes);
        }
        for (name, mut keys) in self.table_keys {
            let Some(tables) = tables.as_table_mut() else { break };
            let enter = keys.remove("enter");
            if let Some(mut enter) = enter {
                settle(&format!("key_tables.{name}"), &mut enter, &shortcuts, notes);
                // `enter = []` turns a table off.
                if enter.is_empty() {
                    tables.remove(&name);
                    continue;
                }
                if let Some(table) = section(tables, &name) { table.insert("enter".into(), list(&enter)); }
            }
            let inside = owners(keys.values());
            for (action, mut keys) in keys {
                if !settle(&format!("key_tables.{name}.{action}"), &mut keys, &inside, notes) { continue; }
                if let Some(table) = section(tables, &name) { table.insert(action, list(&keys)); }
            }
        }
        self.value["keybinds"] = Value::Table(self.keys.iter().map(|(action, keys)| (action.clone(), list(keys))).collect());
        self.value["key_tables"] = tables;
        diagnostics.finish(self.value.try_into().expect("every file was checked when it was added"))
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, Diagnostics};
    use std::path::PathBuf;

    struct Files(tempfile::TempDir);

    impl Files {
        fn write(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.path().join(name);
            std::fs::write(&path, text).unwrap();
            path
        }

        /// Load a system and a user file. Neither may cause errors or warnings.
        fn load(&self, system: &str, user: &str) -> (Config, Vec<String>) {
            let (cfg, found) = self.try_load(system, user);
            assert!(found.errors.is_empty() && found.warnings.is_empty(), "{user}: {found:?}");
            (cfg, found.notes)
        }

        fn try_load(&self, system: &str, user: &str) -> (Config, Diagnostics) {
            let (system, user) = (self.write("system.toml", system), self.write("user.toml", user));
            Config::load_layers(&system, Some(&user), Diagnostics::default())
        }
    }

    fn files() -> Files { Files(tempfile::tempdir().unwrap()) }

    #[test]
    fn a_preset_replaces_the_lower_keys_but_not_those_beside_it() {
        let files = files();
        let system = "[keybinds]\npreset = 'vim'\nsearch = 'f9'\n";
        let (cfg, _) = files.load(system, "[keybinds]\npaste = 'f8'\n");
        assert_eq!(cfg.keybinds.ime_toggle, ["ctrl+shift+i"], "the system preset is inherited");
        assert_eq!((cfg.keybinds.search, cfg.keybinds.paste), (vec!["f9".to_string()], vec!["f8".to_string()]));
        let (cfg, _) = files.load(system, "[keybinds]\npreset = 'emacs'\npaste = 'f8'\n");
        assert_eq!((cfg.keybinds.search, cfg.keybinds.paste), (vec!["ctrl+shift+s".to_string()], vec!["f8".to_string()]));
        let (cfg, notes) = files.load(system, "[keybinds]\npreset = 'default'\n");
        assert_eq!(cfg.keybinds.entries(), super::KeybindConfig::default().entries());
        assert!(notes.is_empty());

        let (cfg, _) = files.load("", "[keybinds]\npreset = 'none'\npaste = 'ctrl+shift+v'\n");
        let used: Vec<_> = cfg.keybinds.entries().into_iter().filter(|(_, keys)| !keys.is_empty()).map(|(name, _)| name).collect();
        assert_eq!(used, ["display_next", "display_restore", "display_safe", "paste"]);

        for (text, error) in [("preset = 'jp'", "one of default, vim, emacs, none"), ("preset = true", "must be a string")] {
            let (_, found) = files.try_load("", &format!("[keybinds]\n{text}\n"));
            assert!(found.errors.iter().any(|e| e.contains(error)), "{found:?}");
        }
    }

    #[test]
    fn a_configured_key_leaves_the_action_that_had_it_by_default() {
        let files = files();
        let (cfg, notes) = files.load("[keybinds]\nselect_tab = ['alt+1', 'alt+2', 'alt+3']\nrename_tab = 'ctrl+shift+alt+t'\n",
            "[keybinds]\nnext_tab = 'Alt+2'\ncopy_last_output = ['shift+ctrl+o']\n\
            search = 'ctrl+shift+alt+t'\n[key_tables.panes]\nenter = 'ctrl+shift+p'\npane_left = 'h'\n");
        let keys = &cfg.keybinds;
        assert_eq!(keys.select_tab, ["alt+1", "", "alt+3"], "tab 3 keeps its number");
        assert!(keys.hints.is_empty() && keys.rename_tab.is_empty());
        assert!(cfg.key_tables.keys().eq(["panes"]), "the built-in table had the same prefix");
        assert!(notes.len() == 3 && notes.iter().any(|note| note.starts_with("hints has no key left")), "{notes:?}");
        // Also across files, and only the one key of several.
        let (cfg, _) = files.load("[keybinds]\ncopy = ['f7', 'f8']\n", "[keybinds]\npaste = 'f8'\n");
        assert_eq!(cfg.keybinds.copy, ["f7"]);
        // Two lines of one file still conflict, and nothing takes a display key.
        let (_, found) = files.try_load("", "[keybinds]\ncopy = 'f8'\npaste = 'f8'\n");
        assert_eq!(found.warnings.len(), 1, "{found:?}");
        let (cfg, found) = files.try_load("", "[keybinds]\ncopy = 'ctrl+alt+shift+p'\n");
        assert_eq!((cfg.keybinds.display_next.len(), found.warnings.len()), (1, 1));
    }

    #[test]
    fn the_last_file_that_assigns_a_key_gets_it() {
        let files = files();
        let table = "[key_tables.panes]\nenter = 'ctrl+shift+p'\npane_left = 'h'\n";
        // A prefix of the system stays ahead of any preset.
        let (cfg, notes) = files.load(table, "[keybinds]\npreset = 'vim'\n");
        assert!(cfg.key_tables.len() == 1 && cfg.key_tables["panes"].enter == ["ctrl+shift+p"]);
        assert!(notes.len() == 1 && notes[0].starts_with("key_tables.bcon has no key left"), "{notes:?}");
        // The user can take it for an action, or move it.
        let (cfg, notes) = files.load(table, "[keybinds]\npaste = 'shift+ctrl+p'\n");
        assert!(cfg.keybinds.paste == ["shift+ctrl+p"] && cfg.key_tables.is_empty());
        assert!(notes.iter().any(|note| note.starts_with("key_tables.panes has no key left")), "{notes:?}");
        let (cfg, notes) = files.load(table, "[key_tables.panes]\nenter = ['ctrl+b', 'f5']\n");
        assert_eq!((&cfg.key_tables["bcon"].enter[0][..], cfg.key_tables["panes"].enter.len()), ("ctrl+shift+p", 2));
        assert!(notes.is_empty(), "{notes:?}");
        let (cfg, _) = files.load("[key_tables.panes]\nenter = ['ctrl+b', 'f5']\npane_left = 'h'\n", "[keybinds]\npaste = 'f5'\n");
        assert_eq!(cfg.key_tables["panes"].enter, ["ctrl+b"]);
        // Undoing a line of the system brings the default back.
        let (cfg, notes) = files.load("[keybinds]\npaste = 'ctrl+shift+c'\n", "[keybinds]\npaste = 'ctrl+shift+v'\n");
        assert_eq!(cfg.keybinds.entries(), super::KeybindConfig::default().entries());
        assert!(notes.is_empty(), "{notes:?}");
        // A file with an error changes nothing.
        let (cfg, found) = files.try_load(table, "[keybinds]\npreset = 'vim'\npaste = 5\n");
        assert!(found.errors.len() == 1 && cfg.keybinds.ime_toggle == ["ctrl+shift+j"], "{found:?}");
    }

    #[test]
    fn the_built_in_key_table_can_be_changed_and_turned_off() {
        let files = files();
        for name in ["default", "vim", "emacs"] {
            let (cfg, notes) = files.load("", &format!("[keybinds]\npreset = '{name}'\n"));
            assert!(cfg.key_tables["bcon"].enter == ["ctrl+shift+p"] && notes.is_empty(), "{name}: {notes:?}");
        }
        // One line changes the prefix, or moves a key inside the table.
        let (cfg, notes) = files.load("", "[key_tables.bcon]\nenter = 'ctrl+b'\ncopy_mode = 'd'\n");
        let table = &cfg.key_tables["bcon"];
        let keys = table.keybinds().unwrap();
        assert!(table.once && table.enter == ["ctrl+b"] && keys.copy_mode == ["d"] && keys.split_down.is_empty());
        assert_eq!(keys.split_right, ["r"]);
        assert!(notes.len() == 1 && notes[0].starts_with("key_tables.bcon.split_down has no key left"), "{notes:?}");
        // Two lines of one file still conflict.
        let (_, found) = files.try_load("", "[key_tables.bcon]\ncopy_mode = 'd'\nhints = 'd'\n");
        assert_eq!(found.warnings.len(), 1, "{found:?}");
        // Without it, the files start from an empty table.
        for off in ["[key_tables.bcon]\nenter = []\n", "[keybinds]\npreset = 'none'\n"] {
            let (cfg, notes) = files.load("", off);
            assert!(cfg.key_tables.is_empty() && notes.is_empty(), "{off}: {notes:?}");
        }
        let own = "[keybinds]\npreset = 'none'\n[key_tables.bcon]\nenter = 'f5'\nzoom_pane = 'z'\n";
        let (cfg, _) = files.load("", own);
        assert!(cfg.key_tables["bcon"].actions().eq(["zoom_pane"]) && !cfg.key_tables["bcon"].once);
        // A later preset brings it back below the lines of the lower file.
        let (cfg, _) = files.load(own, "[keybinds]\npreset = 'vim'\n");
        assert!(cfg.key_tables["bcon"].enter == ["f5"] && cfg.key_tables["bcon"].actions().count() > 9);
    }

    #[test]
    fn settings_of_1_x_keep_working_under_their_new_names() {
        let files = files();
        let (cfg, notes) = files.load("[touchpad]\ntap_to_click = true\n",
            "[mouse]\nspeed = 2.0\ntap_to_click = false\nnatural_scroll = true\ndisable_while_typing = false\n\
             [appearance]\nscale = 1.5\n[terminal]\nime_disabled_apps = ['vim']\n[keybinds]\ncopy_url = 'ctrl+shift+g'\n");
        assert_eq!((cfg.touchpad.tap_to_click, cfg.touchpad.natural_scroll, cfg.touchpad.disable_while_typing), (false, true, false));
        assert!(!cfg.mouse.wheel_natural_scroll);
        assert_eq!((cfg.mouse.speed, cfg.font_size(1920, 1080)), (2.0, 24));
        assert_eq!(cfg.keybinds.hints, ["ctrl+shift+o", "ctrl+shift+g"]);
        assert_eq!(notes.len(), 6, "{notes:?}");
        // The new name wins, and the empty lines of a generated file need no note.
        let (cfg, notes) = files.load("", "[mouse]\ntap_to_click = true\n[touchpad]\ntap_to_click = false\n\
            [terminal]\nime_disabled_apps = []\n[keybinds]\ncopy_url = []\nhints = 'f9'\n");
        assert!(!cfg.touchpad.tap_to_click);
        assert_eq!(cfg.keybinds.hints, ["f9"]);
        assert_eq!(notes.len(), 1, "{notes:?}");
        let (cfg, _) = files.load("", "[keybinds]\ncopy_url = ['f8']\nhints = 'f9'\n");
        assert_eq!(cfg.keybinds.hints, ["f9", "f8"]);
    }

    #[test]
    fn documented_examples_load_without_warnings() {
        let files = files();
        let docs = [
            include_str!("../../docs/configuration.md"), include_str!("../../docs/configuration.ja.md"),
            include_str!("../../docs/keybinds.md"), include_str!("../../docs/keybinds.ja.md"),
            include_str!("../../docs/display-selection.md"), include_str!("../../docs/permissions.md"),
        ];
        let examples: Vec<_> = docs.iter().flat_map(|doc| doc.split("```toml\n").skip(1))
            .map(|rest| rest.split("```").next().unwrap()).collect();
        assert!(examples.len() > 20, "{}", examples.len());
        for example in examples {
            let (_, notes) = files.load("", example);
            assert!(notes.iter().all(|note| note.contains("no key left")), "{example}: {notes:?}");
        }
        // The lines under "Upgrading from 1.x" restore the old behavior.
        let old = docs[0].split("restores the behavior of 1.x:\n\n```toml\n").nth(1).unwrap().split("```").next().unwrap();
        let (cfg, _) = files.load("", old);
        assert!(!cfg.terminal.inherit_cwd && !cfg.terminal.confirm_close_tab && !cfg.mouse.hide_when_typing);
        assert!(!cfg.notifications.command_finish && cfg.keybinds.next_prompt.is_empty());
    }

    /// `--init-config=vim` of 1.12.1 wrote every key.
    #[test]
    fn a_file_generated_by_1_x_loads_without_warnings() {
        let files = files();
        let text = include_str!("../../tests/data/config-1.12-vim.toml");
        let (cfg, notes) = files.load("", text);
        // Its line for swap_pane keeps the prefix of the key table.
        assert!(notes.len() == 1 && notes[0].starts_with("key_tables.bcon has no key left"), "{notes:?}");
        let (new, _) = files.load("", "[keybinds]\npreset = 'vim'\n");
        let (old, new) = (cfg.keybinds.entries(), new.keybinds.entries());
        let changed: Vec<_> = new.iter().filter(|(action, keys)| old[*action] != **keys).map(|(action, _)| action.as_str()).collect();
        assert_eq!(changed, ["next_prompt", "previous_prompt", "swap_pane"]);
    }
}
