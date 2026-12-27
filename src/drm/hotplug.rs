//! DRM hotplug detection
//!
//! Monitors udev events for DRM connector changes (monitor plug/unplug).
//! Integrates with bcon's event loop for real-time hotplug handling.

#![allow(dead_code)]

use anyhow::{Context, Result};
use log::{debug, info, warn};
use std::os::unix::io::{AsFd, AsRawFd, RawFd};
use std::time::{Duration, Instant};

use drm::control::connector;

/// Hotplug event types
#[derive(Debug, Clone)]
pub enum HotplugEvent {
    /// A connector state changed (connect/disconnect/mode change)
    ConnectorChanged,
}

/// udev-based hotplug monitor for DRM devices
pub struct HotplugMonitor {
    socket: udev::MonitorSocket,
    card: Option<libc::dev_t>,
}

impl HotplugMonitor {
    /// Create a new hotplug monitor for DRM subsystem
    pub fn new(device: &super::Device) -> Result<Self> {
        let card = nix::sys::stat::fstat(device.as_fd().as_raw_fd()).ok().map(|s| s.st_rdev);
        let socket = udev::MonitorBuilder::new()
            .context("Failed to create udev monitor builder")?
            .match_subsystem("drm")
            .context("Failed to match drm subsystem")?
            .listen()
            .context("Failed to start udev monitor")?;

        info!("DRM hotplug monitor initialized");
        Ok(Self { socket, card })
    }

    /// Get the raw file descriptor for polling
    pub fn as_raw_fd(&self) -> RawFd {
        self.socket.as_raw_fd()
    }

    /// Check for hotplug events (non-blocking)
    ///
    /// Returns Some(HotplugEvent) if a hotplug event occurred.
    pub fn poll(&mut self) -> Option<HotplugEvent> {
        // Some drivers omit HOTPLUG=1 or the device number on connectors.
        // An unknown origin still requires a fresh snapshot.
        let events = self.socket.iter().map(|event| {
            (event.action().is_some_and(|a| a == "change"), event.devnum())
        });
        let changes = pending_changes(self.card, events);
        if changes == 0 { return None; }
        debug!("Reprobing connectors after {changes} DRM changes");
        Some(HotplugEvent::ConnectorChanged)
    }
}

// A probe reads the current state of every connector on this card, so only
// one probe is needed for a queued burst. Bound work before returning to input.
fn pending_changes(card: Option<libc::dev_t>, events: impl Iterator<Item = (bool, Option<libc::dev_t>)>) -> usize {
    events.take(64).filter(|&(change, origin)| {
        change && card.zip(origin).is_none_or(|(active, source)| active == source)
    }).count()
}

#[test]
fn drm_changes_share_a_probe_but_do_not_starve_input_or_cross_cards() {
    let active = Some(1);
    let other = Some(2);
    assert_eq!(pending_changes(active, [(false, active), (true, other)].into_iter()), 0);
    assert_eq!(pending_changes(None, [(true, other)].into_iter()), 1);
    let mut batch = [(true, active), (true, other), (true, None), (true, active)].into_iter();
    assert_eq!(pending_changes(active, &mut batch), 3);
    assert_eq!(pending_changes(active, batch), 0);
    let mut flood = std::iter::repeat_n((true, active), 65);
    assert_eq!(pending_changes(active, &mut flood), 64);
    assert_eq!(pending_changes(active, flood), 1);
}

/// Snapshot of connector state for comparison
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorSnapshot {
    pub handle: connector::Handle,
    pub connected: bool,
    pub mode_count: usize,
    pub(super) modes: Vec<drm::control::Mode>,
    pub(super) edid: Option<Vec<u8>>,
    pub port: String,
    pub interface: connector::Interface,
}

// A virtual display may still be switching consoles or resizing when KMS accepts a frame.
// Present again once, even for an idle terminal, without delaying input.
pub(crate) fn virtual_repaint_deadline(
    requested: bool,
    output: connector::Handle,
    snapshot: &[ConnectorSnapshot],
) -> Option<Instant> {
    (requested && snapshot.iter().any(|s| {
        s.handle == output && s.interface == connector::Interface::Virtual
    })).then(|| Instant::now() + Duration::from_millis(200))
}

impl ConnectorSnapshot {
    pub fn has_edid(&self) -> bool { self.edid.is_some() }
    pub fn from_info(handle: connector::Handle, info: &connector::Info) -> Self {
        Self {
            handle,
            connected: info.state() == connector::State::Connected,
            mode_count: info.modes().len(),
            modes: info.modes().to_vec(),
            edid: None,
            port: super::profiles::port(info),
            interface: info.interface(),
        }
    }

    /// Check if this is an external connector (HDMI, DP, DVI, VGA)
    pub fn is_external(&self) -> bool {
        super::device::is_external_connector(self.interface)
    }

    /// Check if this is an internal connector (eDP, LVDS, DSI)
    pub fn is_internal(&self) -> bool {
        super::device::is_internal_connector(self.interface)
    }
}

/// Take a snapshot of all connector states
pub fn snapshot_connectors(device: &impl drm::control::Device) -> Result<Vec<ConnectorSnapshot>> {
    Ok(probe(device, &[], true)?.0)
}

// Preserve the last observation on read errors, but exclude those ports from
// modesets until a fresh probe confirms their identity and modes.
pub fn probe(device: &impl drm::control::Device, previous: &[ConnectorSnapshot], force: bool)
    -> Result<(Vec<ConnectorSnapshot>, Vec<connector::Handle>)>
{
    let resources = device
        .resource_handles()
        .context("Failed to get DRM resources")?;

    Ok(collect_probe(resources.connectors(), previous, |handle| {
        let info = device.get_connector(handle, force).ok()?;
        if info.state() == connector::State::Unknown { return None; }
        let mut snapshot = ConnectorSnapshot::from_info(handle, &info);
        if snapshot.connected {
            // Startup can use the port alone. During a switch, never
            // replace an existing observation on an ioctl error.
            let properties = super::display::ConnectorProperties::read(device, handle);
            if properties.as_ref().is_ok_and(|props| props.non_desktop) {
                snapshot.connected = false;
                snapshot.mode_count = 0;
                snapshot.modes.clear();
                return Some(snapshot);
            }
            snapshot.edid = match properties.and_then(|props| props.edid(device)) {
                Ok(edid) => edid,
                Err(_) if previous.is_empty() => None,
                Err(_) => return None,
            };
        }
        Some(snapshot)
    }))
}

fn collect_probe(
    handles: &[connector::Handle],
    previous: &[ConnectorSnapshot],
    mut read: impl FnMut(connector::Handle) -> Option<ConnectorSnapshot>,
) -> (Vec<ConnectorSnapshot>, Vec<connector::Handle>) {
    let mut snapshots = Vec::new();
    let mut uncertain = Vec::new();
    for &handle in handles {
        if let Some(snapshot) = read(handle) {
            snapshots.push(snapshot);
        } else {
            uncertain.push(handle);
            snapshots.extend(previous.iter().find(|old| old.handle == handle).cloned());
        }
    }
    (snapshots, uncertain)
}

// Mode's derived Eq includes unused bytes after the terminating NUL in
// the DRM name. Drivers may change those on every probe.
// The active CRTC and connector can report different type bits for
// identical timings. Preferred status matters only when comparing probes.
pub fn same_timing(a: &drm::control::Mode, b: &drm::control::Mode) -> bool {
    a.size() == b.size() && a.clock() == b.clock() && a.hsync() == b.hsync()
        && a.vsync() == b.vsync() && a.hskew() == b.hskew() && a.vscan() == b.vscan()
        && a.flags() == b.flags() && a.vrefresh() == b.vrefresh()
}

/// Detect changes between two connector snapshots
pub fn detect_changes(old: &[ConnectorSnapshot], new: &[ConnectorSnapshot]) -> ConnectorChanges {
    let mut changes = ConnectorChanges::default();

    for new_conn in new {
        let old_conn = old.iter().find(|c| c.handle == new_conn.handle);

        match old_conn {
            Some(old) => {
                if !old.connected && new_conn.connected {
                    changes.connected.push(new_conn.clone());
                } else if old.connected && !new_conn.connected {
                    changes.disconnected.push(old.clone());
                } else if old.modes.len() != new_conn.modes.len()
                    || old.modes.iter().zip(&new_conn.modes).any(|(a,b)| {
                        a.mode_type() != b.mode_type() || !same_timing(a, b)
                    })
                    || old.edid != new_conn.edid || old.port != new_conn.port {
                    changes.mode_changed.push(new_conn.handle);
                }
            }
            None => {
                // New connector appeared (rare, but possible with USB DisplayLink)
                if new_conn.connected {
                    changes.connected.push(new_conn.clone());
                }
            }
        }
    }

    // Check for removed connectors
    for old_conn in old {
        if old_conn.connected && !new.iter().any(|c| c.handle == old_conn.handle) {
            changes.disconnected.push(old_conn.clone());
        }
    }

    changes
}

/// Summary of connector state changes
#[derive(Debug, Default)]
pub struct ConnectorChanges {
    /// Connectors that were connected (with snapshot info)
    pub connected: Vec<ConnectorSnapshot>,
    /// Connectors that were disconnected (with snapshot info)
    pub disconnected: Vec<ConnectorSnapshot>,
    /// Connectors whose mode list changed
    pub mode_changed: Vec<connector::Handle>,
}

impl ConnectorChanges {
    /// Returns true if any changes occurred
    pub fn has_changes(&self) -> bool {
        !self.connected.is_empty() || !self.disconnected.is_empty() || !self.mode_changed.is_empty()
    }

    /// Log the changes
    pub fn log(&self) {
        for snap in &self.connected {
            info!(
                "Monitor connected: {:?} ({:?})",
                snap.handle, snap.interface
            );
        }
        for snap in &self.disconnected {
            warn!(
                "Monitor disconnected: {:?} ({:?})",
                snap.handle, snap.interface
            );
        }
        for handle in &self.mode_changed {
            info!("Monitor mode changed: {:?}", handle);
        }
    }

    /// Check if an external monitor was connected
    pub fn external_connected(&self) -> bool {
        self.connected.iter().any(|s| s.is_external())
    }

    /// Check if an external monitor was disconnected
    pub fn external_disconnected(&self) -> bool {
        self.disconnected.iter().any(|s| s.is_external())
    }

    /// Get the newly connected external connector (if any)
    pub fn get_connected_external(&self) -> Option<&ConnectorSnapshot> {
        self.connected.iter().find(|s| s.is_external())
    }
}

#[cfg(test)]
fn test_output(interface: connector::Interface) -> ConnectorSnapshot {
    ConnectorSnapshot {
        handle: std::num::NonZeroU32::new(1).unwrap().into(),
        connected: true,
        mode_count: 0,
        modes: Vec::new(),
        edid: None,
        port: "DP-1".to_string(),
        interface,
    }
}

#[test]
fn repaint_only_on_the_selected_virtual_output_when_requested() {
    let displays = [test_output(connector::Interface::Virtual)];
    let output = displays[0].handle;
    let other = std::num::NonZeroU32::new(2).unwrap().into();
    assert!(virtual_repaint_deadline(true, output, &displays).is_some());
    assert!(virtual_repaint_deadline(false, output, &displays).is_none());
    assert!(virtual_repaint_deadline(true, other, &displays).is_none());
    assert!(virtual_repaint_deadline(true, output, &[]).is_none());
    let physical = [test_output(connector::Interface::DisplayPort)];
    assert!(virtual_repaint_deadline(true, output, &physical).is_none());
}

#[test]
fn incomplete_probe_preserves_connection_but_cannot_authorize_switch() {
    let old = [test_output(connector::Interface::DisplayPort)];
    let handle = old[0].handle;
    let (held, uncertain) = collect_probe(&[handle], &old, |_| None);
    assert_eq!(uncertain, [handle]);
    assert!(!detect_changes(&old, &held).has_changes());
    let (fresh, uncertain) = collect_probe(&[handle], &held, |_| Some(old[0].clone()));
    assert!(uncertain.is_empty());
    assert!(!detect_changes(&held, &fresh).has_changes());
    let (removed, _) = collect_probe(&[], &fresh, |_| None);
    assert_eq!(detect_changes(&fresh, &removed).disconnected.len(), 1);
}
