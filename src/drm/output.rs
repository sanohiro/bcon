//! Reprobe before each display change. Never reuse stale connector routing.
use super::{
    hotplug::same_timing,
    scanout::{Frame, Scanout},
    Device, DisplayConfig, SavedCrtc,
};
use crate::gpu;
use anyhow::Result;
use drm::control::{Mode, ModeFlags};
use log::{info, warn};
use std::time::{Duration, Instant};

/// A successful modeset only proves that KMS accepted the first buffer.
/// Remember presentation failures across modesets, even if the driver reports
/// different current/preferred flags for the same resolution and refresh rate.
#[derive(Default)]
pub struct FailedModes {
    until: std::collections::HashMap<(u32, (u16, u16), u32), Instant>,
}

impl FailedModes {
    pub fn record(&mut self, connector: u32, mode: Mode, now: Instant) {
        self.until.insert(
            (connector, mode.size(), mode.vrefresh()),
            now + Duration::from_secs(5),
        );
    }

    pub fn forget(&mut self, handles: &std::collections::HashSet<drm::control::connector::Handle>) {
        self.until.retain(|(id, _, _), _| !handles.iter().any(|&h| u32::from(h) == *id));
    }

    pub fn active(&mut self, now: Instant) -> bool {
        self.until.retain(|_, until| *until > now);
        !self.until.is_empty()
    }

    fn conservative(&self, request: Request, connector: u32) -> bool {
        request == Request::Safe || (request == Request::Recover
            && self.until.keys().any(|(port, _, _)| *port == connector))
    }

    pub fn contains(&self, connector: u32, mode: Mode) -> bool {
        self.until
            .contains_key(&(connector, mode.size(), mode.vrefresh()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Next,
    Restore,
    Safe,
    Prefer(drm::control::connector::Handle),
    Recover,
    Reconfigure,
    Resume,
    Confirm,
}

fn safe_order(m: Mode, max_pixels: u32) -> (bool, bool, bool, u32, u32) {
    let (w, h) = m.size();
    let area = u32::from(w) * u32::from(h);
    (
        m.flags().contains(ModeFlags::INTERLACE),
        area > max_pixels,
        w > 1920 || h > 1080,
        m.vrefresh().abs_diff(60),
        area.abs_diff(1280 * 720),
    )
}

fn ordered_modes(first: Mode, current: Option<Mode>, modes: &[Mode], safe: bool) -> Vec<Mode> {
    let mut low = modes.to_vec();
    let (w, h) = current.unwrap_or(first).size();
    let max_pixels = u32::from(w) * u32::from(h);
    low.sort_by_key(|m| safe_order(*m, max_pixels));
    let mut result = Vec::new();
    let mut push = |m| {
        if result.iter().any(|other| same_timing(other, &m)) {
            return false;
        }
        result.push(m);
        true
    };
    if !safe {
        push(first);
        if let Some(m) = super::display::select_mode("auto", current, modes) {
            push(m);
        }
        if let Some(m) = current {
            push(m);
        }
        if let Some(m) = modes.iter().find(|m| {
            m.mode_type()
                .contains(drm::control::ModeTypeFlags::PREFERRED)
        }) {
            push(*m);
        }
    }
    // Try a small range of timings. A broken link must not cause an
    // unbounded series of black flashes for every advertised refresh rate.
    let mut remaining = 6;
    for m in low {
        if push(m) {
            remaining -= 1;
            if remaining == 0 { break; }
        }
    }
    push(first);
    result
}

/// A reconnected port can lead to a different monitor. Keep its identity
/// during a preview, but never force the old timing after a disconnect.
pub struct RestoreTarget {
    connector: drm::control::connector::Handle,
    mode: Option<Mode>,
    pub safe: bool,
    rotation: u32,
}

impl RestoreTarget {
    pub fn new(config: &DisplayConfig, safe: bool) -> Self {
        Self {
            connector: config.connector_handle,
            mode: Some(config.mode),
            rotation: config.rotation,
            safe,
        }
    }

    pub fn matches(&self, c: &DisplayConfig) -> bool {
        self.connector == c.connector_handle && self.mode.is_some_and(|m| same_timing(&m, &c.mode)) && self.rotation == c.rotation
    }

    pub fn unverified(&self, uncertain: &[drm::control::connector::Handle]) -> bool {
        uncertain.contains(&self.connector)
    }

    pub fn forget_mode(&mut self) {
        self.mode = None;
    }

    /// Keep the port for rollback but drop its timing and rotation even
    /// when a second monitor made the old profile ambiguous without unplugging.
    pub fn disconnected(
        &mut self,
        changes: &super::hotplug::ConnectorChanges,
        invalidated: &std::collections::HashSet<drm::control::connector::Handle>,
    ) -> bool {
        if invalidated.contains(&self.connector) { self.forget_mode(); }
        if changes
            .disconnected
            .iter()
            .any(|c| c.handle == self.connector)
        {
            self.mode = None;
            return true;
        }
        false
    }
}

pub fn candidates(
    device: &Device,
    active: &DisplayConfig,
    previous: Option<&RestoreTarget>,
    request: Request,
    profiles: &super::profiles::Profiles,
    failed: &FailedModes,
) -> Vec<DisplayConfig> {
    let mut connected = device.get_connected_connectors();
    let here = active.connector_handle;
    let target = previous.map_or(here, |p| p.connector);
    match request {
        Request::Next => {
            if let Some(i) = connected.iter().position(|(h, _)| *h == here) {
                connected.rotate_left(i + 1);
                connected.pop();
            }
        }
        Request::Restore => connected.retain(|(h, _)| *h == target),
        Request::Prefer(port) => connected.retain(|(h, _)| *h == port && *h != here),
        _ => connected.sort_by_key(|(h, c)| {
            (*h != here, request == Request::Recover && previous.is_some() && *h != target, profiles.priority(c))
        }),
    }
    let mut out = Vec::new();
    for (handle, conn) in connected {
        let Ok(mut route) = device.find_output_route(&conn, Some(active.crtc_handle)) else {
            continue;
        };
        if request == Request::Restore && previous.is_some_and(|p| p.mode.is_none()) {
            // A reconnected port can still report the old CRTC's timing.
            route.1 = route.1.filter(|m| conn.modes().iter().any(|other| same_timing(other, m)));
        }
        let choice = profiles.selection(&conn);
        let current = profiles.baseline(handle, route.1, conn.modes());
        route.1 = current;
        let Ok(mut config) = DisplayConfig::routed(device, handle, &conn, choice.resolution, route) else {
            continue;
        };
        config.rotation = choice.rotation;
        if request == Request::Restore {
            if let Some(old) = previous.filter(|p| p.mode.is_some()) {
                config.rotation = old.rotation;
            }
        }
        let desired = match request {
            Request::Restore => previous.map_or(Some(active.mode), |p| p.mode),
            Request::Resume if handle == here => Some(active.mode),
            _ => None,
        };
        let first = desired
            // A forced timing may be absent from EDID. After an unplug the
            // saved mode is cleared, so the reconnected port uses config.mode.
            .filter(|m| {
                (request == Request::Restore && previous.is_some()) || conn.modes().iter().any(|other| same_timing(other, m)) || current.is_some_and(|active| same_timing(m, &active))
            })
            .unwrap_or(config.mode);
        let conservative = failed.conservative(request, handle.into());
        let mut modes = ordered_modes(first, current, conn.modes(), conservative);
        if !conservative {
            if let Some(&saved) = profiles.history.get(&handle).filter(|m| !same_timing(m, &first)) {
                modes.retain(|m| !same_timing(m, &saved));
                modes.insert(1, saved);
            }
        }
        for mode in modes {
            let (w, h) = mode.size();
            if w == 0 || h == 0 {
                continue;
            }
            out.push(DisplayConfig {
                mode,
                width: w.into(),
                height: h.into(),
                ..config.clone()
            });
        }
    }
    out
}

pub struct Output<'a> {
    pub device: &'a Device,
    pub gbm: &'a gpu::GbmDevice,
    pub surface: &'a mut gpu::GbmSurface,
    pub egl: &'a mut gpu::EglContext,
    pub renderer: &'a gpu::GlRenderer,
    pub scanout: &'a mut Scanout,
    pub saved: &'a mut Vec<SavedCrtc>,
    pub retained: &'a mut Option<gpu::Fbo>,
}

impl Output<'_> {
    pub fn activate(
        &mut self,
        old: Option<&DisplayConfig>,
        next: &DisplayConfig,
        safe: bool,
        blitter: Option<&std::rc::Rc<gpu::Blitter>>,
        draw: impl FnOnce(),
    ) -> Result<()> {
        self.egl.check_window()?;
        let saved = if self.saved.iter().any(|s| s.handle() == next.crtc_handle) {
            None
        } else {
            Some(SavedCrtc::save(self.device, next)?)
        };
        let surface = gpu::GbmSurface::new(self.gbm.device(), next.width, next.height)?;
        let gl = self.renderer.gl();
        // This changes the EGL window, not the context. The old attachment
        // stays valid on failure. Never draw a preview from retained pixels.
        let trial = match self.retained.as_ref() {
            Some(old) if old.size() == (next.width, next.height) => None,
            Some(old) => Some(old.with_size(gl, next.width, next.height)?),
            None => Some(gpu::Fbo::new_with(gl, next.width, next.height, blitter)?),
        };
        let result = self.egl.try_window(surface, |egl, surface| {
            gpu::Fbo::unbind(gl);
            self.renderer
                .set_viewport(0, 0, next.width as i32, next.height as i32);
            self.renderer.clear(0., 0., 0., 1.);
            draw();
            egl.swap_buffers()?;
            let frame = Frame::new(self.device, surface.lock_front_buffer()?)?;
            self.scanout.switch(self.device, old, next, frame, safe)
        });
        if self.egl.context_lost() || self.egl.check_window().is_err() {
            // The old GL names belong to the lost context.
            return result.map(|_| ());
        }
        gpu::Fbo::unbind(gl);
        if let Some(mut buffer) = trial {
            // Direct rendering may not need a retained frame at all. Keep
            // that allocation lazy when we only needed a compatibility test.
            if result.is_ok() {
                if let Some(old) = self.retained {
                    std::mem::swap(old, &mut buffer);
                }
            }
            buffer.destroy(gl);
        }
        if let Err(e) = result {
            if let Some(c) = old {
                self.renderer
                    .set_viewport(0, 0, c.width as i32, c.height as i32);
            }
            warn!(
                "Rejected {:?} {}x{} @ {}Hz: {e:#}",
                next.connector_handle,
                next.width,
                next.height,
                next.mode.vrefresh()
            );
            return Err(e);
        }
        *self.surface = result?;
        self.saved.extend(saved);
        info!(
            "Display active {:?} {}x{} @ {}Hz (rotation {}, safe={safe})",
            next.connector_handle,
            next.width,
            next.height,
            next.mode.vrefresh(),
            next.rotation
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use drm::control::ModeTypeFlags;
    fn mode(w: u16, h: u16, rate: u32, preferred: bool) -> Mode {
        drm_ffi::drm_mode_modeinfo {
            hdisplay: w,
            vdisplay: h,
            vrefresh: rate,
            type_: if preferred {
                ModeTypeFlags::PREFERRED.bits()
            } else {
                0
            },
            ..Default::default()
        }
        .into()
    }

    #[test]
    fn recovery_skips_failed_timings_per_port_until_retry() {
        let mut failed = FailedModes::default();
        let start = Instant::now();
        let high = mode(3840, 2160, 120, true);
        let low = mode(1280, 720, 60, false);
        failed.record(1, high, start);
        assert!(failed.active(start));
        assert!(failed.conservative(Request::Recover, 1));
        assert!(!failed.conservative(Request::Recover, 2));
        assert!(failed.conservative(Request::Safe, 2));
        assert!(failed.contains(1, mode(3840, 2160, 120, false)));
        assert!(!failed.contains(2, high));
        assert!(!failed.contains(1, mode(3840, 2160, 60, true)));
        let options = ordered_modes(high, Some(high), &[high, low], true);
        let next = |failed: &FailedModes| options.iter().copied().find(|m| !failed.contains(1, *m));
        assert_eq!(next(&failed), Some(low));
        failed.record(1, low, start + Duration::from_secs(1));
        assert_eq!(next(&failed), None);
        assert!(failed.active(start + Duration::from_secs(5)));
        assert_eq!(next(&failed), Some(high));
        assert!(!failed.active(start + Duration::from_secs(6)));
    }

    #[test]
    fn kernel_mode_and_preferred_survive_fallback_without_duplicates() {
        let forced = mode(1920, 1080, 60, false);
        let preferred = mode(1280, 800, 60, true);
        let explicit = mode(3840, 2160, 120, false);
        let modes = [explicit, preferred, preferred];
        assert_eq!(
            ordered_modes(explicit, Some(forced), &modes, false),
            [explicit, forced, preferred]
        );
        assert_eq!(ordered_modes(forced, Some(forced), &[], false), [forced]);
    }

    #[test]
    fn recovery_counts_unique_timings_not_driver_labels() {
        let current = mode(1280, 720, 60, false);
        let preferred = mode(1280, 720, 60, true);
        let mut raw: drm_ffi::drm_mode_modeinfo = preferred.into();
        raw.clock += 1;
        let other = Mode::from(raw);
        let modes = [preferred, current, preferred, current, current, current, other];
        assert_eq!(ordered_modes(current, Some(current), &modes, false), [current, other]);
        assert_eq!(ordered_modes(current, Some(current), &modes, true), [preferred, other]);
    }

    #[test]
    fn safe_mode_uses_conservative_advertised_timings_before_large_modes() {
        let large = mode(3840, 2160, 144, true);
        let low = mode(1280, 720, 60, false);
        let fast = mode(1280, 720, 120, false);
        let tiny = mode(640, 480, 60, false);
        let modes = [large, fast, tiny, low];
        assert_eq!(ordered_modes(large, Some(large), &modes, true)[0], low);
        assert_eq!(ordered_modes(large, Some(tiny), &modes, true)[0], tiny);
        let only = [mode(1366, 768, 59, true)];
        assert_eq!(ordered_modes(only[0], None, &only, true), only);
    }
}
