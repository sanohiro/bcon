//! Resolve physical monitor and connector rules independently for each field.
use super::{
    device::connector_priority,
    display::select_mode,
    hotplug::{same_timing, ConnectorChanges},
    ConnectorSnapshot, Device, DisplayConfig,
};
use crate::config::DisplayOutputConfig;
use anyhow::{bail, Result};
use drm::control::{
    connector::{self, Handle},
    Mode, ModeTypeFlags,
};
use std::collections::{HashMap, HashSet};

pub fn port(info: &connector::Info) -> String {
    format!("{}-{}", info.interface().as_str(), info.interface_id())
}

fn validated(data: Option<&[u8]>) -> Result<&[u8], &'static str> {
    let d = data.ok_or("no EDID")?;
    if d.len() < 128
        || d[..8] != [0, 255, 255, 255, 255, 255, 255, 0]
        || d.len() != 128 * (1 + usize::from(d[126]))
        || d.chunks_exact(128)
            .any(|b| b.iter().fold(0u8, |a, &x| a.wrapping_add(x)) != 0)
    {
        return Err("invalid EDID");
    }
    let maker = u16::from_be_bytes([d[8], d[9]]);
    if maker & 0x8000 != 0
        || [0, 5, 10]
            .iter()
            .any(|shift| !(1..=26).contains(&((maker >> shift) & 31)))
    {
        return Err("invalid manufacturer");
    }
    Ok(d)
}

fn model_name(data: Option<&[u8]>) -> Option<&str> {
    validated(data).ok()?[54..126]
        .chunks_exact(18)
        .find(|b| b[..5] == [0, 0, 0, 0xfc, 0])
        .and_then(|b| std::str::from_utf8(&b[5..]).ok())
        .map(|text| text.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0'))
        .filter(|text| !text.is_empty() && text.bytes().all(|c| (32..127).contains(&c)))
}

// v1 is FNV-1a over EDID manufacturer/product bytes and the typed serial.
// Exclude extension blocks and timings, which may vary with the connection.
// This is a selector for user preferences, never proof of a safe timing.
fn identity(data: Option<&[u8]>) -> Result<String, &'static str> {
    let d = validated(data)?;
    let ascii = d[54..126]
        .chunks_exact(18)
        .filter(|b| b[..5] == [0, 0, 0, 0xff, 0])
        .find_map(|b| {
            let text = std::str::from_utf8(&b[5..])
                .ok()?
                .trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0');
            (text.bytes().all(|c| (32..127).contains(&c))
                && text.bytes().any(|c| c.is_ascii_alphanumeric() && c != b'0')
                && !matches!(
                    text.to_ascii_lowercase().as_str(),
                    "unknown"
                        | "none"
                        | "n/a"
                        | "default"
                        | "serial number"
                        | "12345678"
                        | "123456789"
                        | "1234567890"
                ))
            .then_some(text.as_bytes())
        });
    let binary = &d[12..16];
    let (kind, serial) = if let Some(text) = ascii {
        (b'T', text)
    } else if binary != [0; 4] && binary != [255; 4] && binary != [1; 4] {
        (b'B', binary)
    } else {
        return Err("no serial number");
    };
    let hash = d[8..12]
        .iter()
        .copied()
        .chain([kind])
        .chain(serial.iter().copied())
        .fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
    Ok(format!("edid-v1-{hash:016x}"))
}

fn valid_selector(s: &str) -> bool {
    if let Some(hex) = s.strip_prefix("edid-v1-") {
        return hex.len() == 16
            && hex
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase());
    }
    s.rsplit_once('-').is_some_and(|(kind, num)| {
        (0..=20).any(|n| connector::Interface::from(n as u32).as_str() == kind)
            && !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DisplayStartup {
    Manual,
    LoginConsole,
    Safe,
}

pub struct Profiles {
    pub settings: DisplayOutputConfig,
    startup: DisplayStartup,
    ids: HashMap<Handle, Result<String, &'static str>>,
    duplicates: HashSet<String>,
    pub history: HashMap<Handle, Mode>,
    // An old CRTC may still be driving a newly attached screen.
    replaced: HashSet<Handle>,
}

pub struct Selection<'a> {
    pub resolution: &'a str,
    pub rotation: u32,
    resolution_source: &'static str,
    rotation_source: &'static str,
    primary: bool,
}

impl Profiles {
    pub fn new(
        settings: &DisplayOutputConfig,
        startup: DisplayStartup,
        snapshot: &[ConnectorSnapshot],
    ) -> Self {
        let mut settings = settings.clone();
        settings.rotation = settings.normalized_rotation();
        settings.outputs.retain(|selector, p| {
            if !valid_selector(selector) {
                log::warn!("Ignoring invalid output selector {selector:?}");
                return false;
            }
            if !matches!(p.rotation, None | Some(0 | 90 | 180 | 270)) {
                log::warn!("Ignoring invalid rotation for {selector}");
                p.rotation = None;
            }
            true
        });
        if settings
            .primary
            .as_deref()
            .is_some_and(|p| !valid_selector(p))
        {
            log::warn!("Ignoring invalid display.primary {:?}", settings.primary);
            settings.primary = None;
        }
        let mut profiles = Self {
            settings,
            startup,
            ids: HashMap::new(),
            duplicates: HashSet::new(),
            history: HashMap::new(),
            replaced: HashSet::new(),
        };
        profiles.identify(snapshot);
        profiles
    }

    fn identify(&mut self, snapshot: &[ConnectorSnapshot]) {
        let mut seen = HashSet::new();
        self.ids.clear();
        for c in snapshot.iter().filter(|c| c.connected) {
            let id = identity(c.edid.as_deref());
            if let Ok(key) = &id {
                if !seen.insert(key.clone())
                    && self.duplicates.insert(key.clone())
                    && (self.settings.outputs.contains_key(key)
                        || self.settings.primary.as_ref() == Some(key))
                {
                    log::warn!("Duplicate monitor ID {key}, using connector settings");
                }
            }
            self.ids.insert(c.handle, id);
        }
        for id in self.ids.values_mut() {
            if id.as_ref().is_ok_and(|key| self.duplicates.contains(key)) {
                *id = Err("duplicate ID");
            }
        }
    }

    pub fn update(
        &mut self,
        snapshot: &[ConnectorSnapshot],
        changes: &ConnectorChanges,
    ) -> HashSet<Handle> {
        let prior = std::mem::take(&mut self.ids);
        self.identify(snapshot);
        // A second monitor can make a previously unique ID ambiguous
        // without changing the first connector's EDID or mode list.
        let mut invalidated: HashSet<_> = prior
            .into_iter()
            .filter_map(|(h, id)| (self.ids.get(&h) != Some(&id)).then_some(h))
            .collect();
        for h in changes
            .disconnected
            .iter()
            .chain(&changes.connected)
            .map(|s| s.handle)
            .chain(changes.mode_changed.iter().copied())
        {
            invalidated.insert(h);
        }
        for &h in &invalidated {
            self.history.remove(&h);
            self.replaced.insert(h);
        }
        invalidated
    }

    pub fn baseline(&self, h: Handle, live: Option<Mode>, modes: &[Mode]) -> Option<Mode> {
        live.filter(|m| {
            !self.replaced.contains(&h) || modes.iter().any(|other| same_timing(m, other))
        })
        .or_else(|| self.history.get(&h).copied())
    }

    pub fn remember(&mut self, config: &DisplayConfig) {
        self.replaced.remove(&config.connector_handle);
        self.history.insert(config.connector_handle, config.mode);
    }

    fn resolve(&self, h: Handle, name: &str) -> Selection<'_> {
        let id = self.ids.get(&h).and_then(|r| r.as_deref().ok());
        let (resolution, resolution_source) = match self.settings.resolution.as_deref() {
            Some(mode) => (mode, "common"),
            None if self.startup == DisplayStartup::LoginConsole => ("auto", "login default"),
            None => ("current", "manual default"),
        };
        let mut choice = Selection {
            resolution,
            rotation: self.settings.rotation,
            resolution_source,
            rotation_source: "common",
            primary: self.startup != DisplayStartup::Safe
                && self
                    .settings
                    .primary
                    .as_deref()
                    .is_some_and(|key| key == name || Some(key) == id),
        };
        for (key, source) in [(Some(name), "connector"), (id, "monitor")] {
            if let Some(p) = key.and_then(|key| self.settings.outputs.get(key)) {
                if let Some(res) = &p.resolution {
                    choice.resolution = res;
                    choice.resolution_source = source;
                }
                if let Some(rot) = p.rotation {
                    choice.rotation = rot as u32;
                    choice.rotation_source = source;
                }
            }
        }
        if self.startup == DisplayStartup::Safe {
            choice.resolution = "current";
            choice.resolution_source = "safe mode";
        }
        choice
    }

    pub fn selection(&self, c: &connector::Info) -> Selection<'_> {
        self.resolve(c.handle(), &port(c))
    }

    pub fn priority(&self, c: &connector::Info) -> i32 {
        if self.selection(c).primary {
            -1
        } else {
            connector_priority(c.interface(), self.settings.prefer_external)
        }
    }

    pub fn newly_preferred(
        &self,
        active: Handle,
        snapshot: &[ConnectorSnapshot],
        previous: &[ConnectorSnapshot],
        changes: &ConnectorChanges,
    ) -> Option<Handle> {
        let rank = |s: &ConnectorSnapshot| {
            if self.resolve(s.handle, &s.port).primary {
                -1
            } else {
                connector_priority(s.interface, self.settings.prefer_external)
            }
        };
        let current = rank(snapshot.iter().find(|c| c.handle == active)?);
        snapshot
            .iter()
            .filter(|c| c.connected && c.handle != active)
            .filter(|c| {
                if changes.connected.iter().any(|new| new.handle == c.handle) {
                    return true;
                }
                if !changes.mode_changed.contains(&c.handle) {
                    return false;
                }
                let Some(old) = previous.iter().find(|old| old.handle == c.handle) else {
                    return false;
                };
                old.mode_count == 0
                    || (rank(c) == -1
                        && self.settings.primary.as_deref() != Some(c.port.as_str())
                        && identity(old.edid.as_deref()) != identity(c.edid.as_deref()))
            })
            .filter(|c| c.mode_count > 0 && rank(c) < current && (rank(c) == -1 || c.is_external()))
            .min_by_key(|c| rank(c))
            .map(|s| s.handle)
    }

    pub fn startup(&self, device: &Device) -> Result<DisplayConfig> {
        let mut connected = device.get_connected_connectors();
        // Keep driver queries out of the comparator. A disconnected route
        // need not search for a free CRTC just to rank a safe startup.
        connected.sort_by_cached_key(|(_, c)| {
            if self.startup == DisplayStartup::Safe && device.is_driving_display(c) {
                -2
            } else {
                self.priority(c)
            }
        });
        for (h, c) in connected {
            let choice = self.selection(&c);
            if let Ok(mut config) = DisplayConfig::from_connector(device, h, &c, choice.resolution)
            {
                config.rotation = choice.rotation;
                log::info!(
                    "Selected {} ({}, rotation {})",
                    port(&c),
                    choice.resolution,
                    choice.rotation
                );
                return Ok(config);
            }
        }
        bail!("No connected monitor has an available mode and CRTC")
    }

    pub fn list(&self, device: &Device, snapshot: &[ConnectorSnapshot]) {
        for (h, c) in device.get_connected_connectors() {
            let name = port(&c);
            let choice = self.selection(&c);
            let current = device.find_crtc_for_connector(&c).ok().and_then(|(_, m)| m);
            println!("{name}{}", if choice.primary { " [primary]" } else { "" });
            if let Some(model) = snapshot
                .iter()
                .find(|s| s.handle == h)
                .and_then(|s| model_name(s.edid.as_deref()))
            {
                println!("  Model: {model}");
            }
            match self
                .ids
                .get(&h)
                .map(|r| r.as_deref().map_err(|e| *e))
                .unwrap_or(Err("no EDID"))
            {
                Ok(id) => println!("  Monitor ID: {id}\n  [display.outputs.\"{id}\"]"),
                Err(reason) => {
                    println!("  Monitor ID: unavailable ({reason})\n  [display.outputs.\"{name}\"]")
                }
            }
            println!(
                "  resolution={} ({})  rotation={} ({})",
                choice.resolution,
                choice.resolution_source,
                choice.rotation,
                choice.rotation_source
            );
            let candidate = select_mode(choice.resolution, current, c.modes());
            if current.is_none() {
                println!("  Current: inactive");
            }
            match choice.resolution {
                "current" if current.is_none() => {
                    println!("  No active mode, using preferred or first available")
                }
                "auto" | "preferred" | "current" => (),
                requested
                    if !super::display::parse_resolution(requested).is_some_and(
                        |(size, hz)| {
                            candidate.is_some_and(|m| {
                                m.size() == size && hz.is_none_or(|rate| rate == m.vrefresh())
                            })
                        },
                    ) =>
                {
                    println!("  Invalid or unavailable mode, using auto")
                }
                _ => (),
            }
            for mode in current
                .iter()
                .filter(|m| !c.modes().iter().any(|other| same_timing(m, other)))
                .chain(c.modes())
            {
                let (w, h) = mode.size();
                let mut tags = String::new();
                if current.is_some_and(|m| same_timing(&m, mode)) {
                    tags.push_str(" [current]");
                }
                if mode.mode_type().contains(ModeTypeFlags::PREFERRED) {
                    tags.push_str(" [preferred]");
                }
                if candidate.is_some_and(|m| same_timing(&m, mode)) {
                    tags.push_str(" [candidate]");
                }
                println!("  {w}x{h} @ {} Hz{tags}", mode.vrefresh());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::OutputProfile;

    fn edid(serial: u32) -> Vec<u8> {
        let mut d = vec![0u8; 128];
        d[..12].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0, 0x10, 0xac, 0x42, 0]);
        d[12..16].copy_from_slice(&serial.to_le_bytes());
        checksum(&mut d);
        d
    }
    fn checksum(d: &mut [u8]) {
        d[127] = d[..127].iter().fold(0u8, |v, b| v.wrapping_sub(*b));
    }
    fn screen(index: u32, serial: u32) -> ConnectorSnapshot {
        ConnectorSnapshot {
            handle: std::num::NonZeroU32::new(index).unwrap().into(),
            connected: true,
            mode_count: 1,
            modes: vec![],
            edid: Some(edid(serial)),
            interface: connector::Interface::DisplayPort,
            port: format!("DP-{index}"),
        }
    }
    fn mode(w: u16, h: u16) -> Mode {
        drm_ffi::drm_mode_modeinfo {
            hdisplay: w,
            vdisplay: h,
            vrefresh: 60,
            type_: ModeTypeFlags::PREFERRED.bits(),
            ..Default::default()
        }
        .into()
    }

    #[test]
    fn model_is_only_a_printable_label() {
        let mut d = edid(0);
        d[57] = 0xfc;
        d[59..72].copy_from_slice(b"Display X    ");
        checksum(&mut d);
        assert_eq!(model_name(Some(&d)), Some("Display X"));
        assert!(identity(Some(&d)).is_err());
        d[61] = 27;
        checksum(&mut d);
        assert_eq!(model_name(Some(&d)), None);
    }

    #[test]
    fn mode_padding_is_irrelevant_but_timing_changes_matter() {
        let mut raw = drm_ffi::drm_mode_modeinfo::default();
        let a = Mode::from(raw);
        raw.name[30] = 7;
        assert!(super::super::hotplug::same_timing(&a, &raw.into()));
        raw.clock += 1;
        assert!(!super::super::hotplug::same_timing(&a, &raw.into()));
    }

    #[test]
    fn changed_preference_still_invalidates_the_connector_snapshot() {
        let mut before = screen(1, 7);
        before.modes = vec![mode(1280, 720)];
        let mut after = before.clone();
        let mut raw: drm_ffi::drm_mode_modeinfo = before.modes[0].into();
        raw.type_ = 0;
        after.modes[0] = raw.into();
        assert!(same_timing(&before.modes[0], &after.modes[0]));
        let handle = before.handle;
        let changes = crate::drm::hotplug::detect_changes(&[before], &[after]);
        assert_eq!(changes.mode_changed, [handle]);
    }

    #[test]
    fn serial_and_integrity_are_required() {
        assert!(identity(None).is_err());
        assert!(identity(Some(&[])).is_err());
        let mut d = edid(0);
        assert!(identity(Some(&d)).is_err());
        d[57] = 0xff;
        d[59..72].copy_from_slice(b"SN007\n       ");
        assert!(identity(Some(&d)).is_err());
        checksum(&mut d);
        let id = identity(Some(&d)).unwrap();
        assert!(valid_selector(&id));
        d[30] = 10;
        checksum(&mut d);
        assert_eq!(identity(Some(&d)).unwrap(), id);
        d[126] = 1;
        checksum(&mut d);
        assert!(identity(Some(&d)).is_err());
        assert_ne!(identity(Some(&edid(7))), identity(Some(&edid(8))));
        for key in ["HDMI-A-1", "eDP-1", "Virtual-2", "DP-12"] {
            assert!(valid_selector(key));
        }
        for key in ["", "123", "HDMIA-1", "DP-", "edid-v1-xyz"] {
            assert!(!valid_selector(key));
        }
    }

    #[test]
    fn only_unconfigured_outputs_use_the_launch_default() {
        let screen = screen(1, 77);
        let snapshot = std::slice::from_ref(&screen);
        let current = mode(1024, 768);
        let preferred = mode(1488, 930);
        let selected = |settings: &DisplayOutputConfig, startup| {
            let profiles = Profiles::new(settings, startup, snapshot);
            let request = profiles.resolve(screen.handle, &screen.port).resolution;
            select_mode(request, Some(current), &[preferred, current]).unwrap()
        };
        let mut cfg = DisplayOutputConfig::default();
        assert_eq!(selected(&cfg, DisplayStartup::Manual), current);
        assert_eq!(selected(&cfg, DisplayStartup::LoginConsole), preferred);

        cfg.resolution = Some("auto".into());
        assert_eq!(selected(&cfg, DisplayStartup::Manual), preferred);
        cfg.resolution = Some("current".into());
        assert_eq!(selected(&cfg, DisplayStartup::LoginConsole), current);

        cfg.outputs.insert(screen.port.clone(), OutputProfile {
            resolution: Some("1488x930".into()),
            rotation: None,
        });
        assert_eq!(selected(&cfg, DisplayStartup::Manual), preferred);
        assert_eq!(selected(&cfg, DisplayStartup::LoginConsole), preferred);
        assert_eq!(selected(&cfg, DisplayStartup::Safe), current);
    }

    #[test]
    fn monitor_follows_port_changes_and_duplicates_fall_back() {
        let a = screen(1, 77);
        let b = screen(2, 77);
        let id = identity(a.edid.as_deref()).unwrap();
        let mut cfg = DisplayOutputConfig {
            primary: Some(id.clone()),
            rotation: 180,
            ..Default::default()
        };
        cfg.outputs.insert(
            a.port.clone(),
            OutputProfile {
                resolution: Some("1920x1080".into()),
                rotation: Some(90),
            },
        );
        cfg.outputs.insert(
            id,
            OutputProfile {
                resolution: None,
                rotation: Some(0),
            },
        );
        let mut p = Profiles::new(&cfg, DisplayStartup::Manual, std::slice::from_ref(&a));
        let choice = p.resolve(a.handle, &a.port);
        assert!(choice.primary);
        assert_eq!((choice.resolution, choice.rotation), ("1920x1080", 0));
        p.identify(std::slice::from_ref(&b));
        let choice = p.resolve(b.handle, &b.port);
        assert_eq!((choice.resolution, choice.rotation), ("current", 0));
        assert!(choice.primary);
        let changed = p.update(&[a.clone(), b.clone()], &ConnectorChanges::default());
        assert!(changed.contains(&b.handle));
        p.identify(std::slice::from_ref(&a));
        let choice = p.resolve(a.handle, &a.port);
        assert!(!choice.primary);
        assert_eq!(choice.rotation, 90);
    }

    #[test]
    fn duplicate_monitor_invalidates_a_saved_preview_without_unplugging_it() {
        use crate::drm::output::RestoreTarget;
        let original = screen(1, 77);
        let mut profiles = Profiles::new(&Default::default(), DisplayStartup::Manual,
            std::slice::from_ref(&original));
        let config = DisplayConfig {
            connector_handle: original.handle,
            crtc_handle: std::num::NonZeroU32::new(3).unwrap().into(),
            mode: mode(1920, 1080),
            width: 1920, height: 1080, rotation: 90, hdr: Default::default(),
        };
        let mut target = RestoreTarget::new(&config, false);
        for serial in [78, 77] {
            let old = [original.clone()];
            let new = [original.clone(), screen(2, serial)];
            let changes = crate::drm::hotplug::detect_changes(&old, &new);
            let invalidated = profiles.update(&new, &changes);
            assert_eq!(invalidated.contains(&original.handle), serial == 77);
            assert!(!target.disconnected(&changes, &invalidated));
            assert_eq!(target.matches(&config), serial != 77);
            profiles.identify(&old);
        }
    }

    #[test]
    fn history_is_local_and_dies_on_replacement() {
        let a = screen(1, 77);
        let b = screen(2, 78);
        let forced = mode(1920, 1080);
        let preferred = mode(1280, 800);
        let mut p = Profiles::new(&Default::default(), DisplayStartup::Manual, &[a.clone(), b.clone()]);
        p.history.insert(a.handle, forced);
        for key in ["auto", "current"] {
            assert_eq!(
                select_mode(key, p.baseline(a.handle, None, &[preferred]), &[preferred]),
                Some(forced)
            );
            assert_eq!(
                select_mode(key, p.baseline(b.handle, None, &[preferred]), &[preferred]),
                Some(preferred)
            );
        }
        assert_eq!(
            p.baseline(a.handle, Some(preferred), &[preferred]),
            Some(preferred)
        );
        p.history.insert(b.handle, preferred);
        p.update(
            &[screen(1, 99), b.clone()],
            &ConnectorChanges {
                mode_changed: vec![a.handle],
                ..Default::default()
            },
        );
        assert_eq!(p.baseline(a.handle, Some(forced), &[preferred]), None);
        assert_eq!(p.baseline(b.handle, None, &[preferred]), Some(preferred));
    }

    #[test]
    fn primary_becomes_available_without_a_disconnect() {
        let a = screen(1, 1);
        let b = screen(2, 2);
        let cfg = DisplayOutputConfig {
            primary: Some(identity(b.edid.as_deref()).unwrap()),
            ..Default::default()
        };
        let now = [a.clone(), b.clone()];
        let mut delayed = b.clone();
        delayed.edid = None;
        let mut empty = b.clone();
        empty.mode_count = 0;
        empty.modes.clear();
        let mut available = b.clone();
        available.modes.push(mode(1920, 1080));
        for prior in [screen(2, 7), delayed, empty] {
            let old = [a.clone(), prior];
            let new = [a.clone(), available.clone()];
            let mut profiles = Profiles::new(&cfg, DisplayStartup::Manual, &old);
            let changes = super::super::hotplug::detect_changes(&old, &new);
            profiles.update(&new, &changes);
            assert_eq!(
                profiles.newly_preferred(a.handle, &new, &old, &changes),
                Some(b.handle)
            );
        }
        let profiles = Profiles::new(&cfg, DisplayStartup::Manual, &now);
        let changes = ConnectorChanges {
            mode_changed: vec![b.handle],
            ..Default::default()
        };
        assert_eq!(
            profiles.newly_preferred(a.handle, &now, &now, &changes),
            None
        );
    }

    #[test]
    fn primary_wins_even_when_external_preference_is_off() {
        let a = screen(1, 1);
        let b = screen(2, 2);
        let cfg = DisplayOutputConfig {
            primary: Some(b.port.clone()),
            prefer_external: false,
            ..Default::default()
        };
        let all = [a.clone(), b.clone()];
        let changes = ConnectorChanges {
            connected: vec![b.clone()],
            ..Default::default()
        };
        let p = Profiles::new(&cfg, DisplayStartup::Manual, &all);
        assert_eq!(
            p.newly_preferred(a.handle, &all, &[], &changes),
            Some(b.handle)
        );
        assert_eq!(
            p.newly_preferred(a.handle, &all, &[], &Default::default()),
            None
        );
        assert_eq!(
            Profiles::new(&cfg, DisplayStartup::Safe, &all).newly_preferred(a.handle, &all, &[], &changes),
            None
        );
    }
}
