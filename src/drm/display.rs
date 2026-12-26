//! DRM display management
//!
//! Mode setting and page flip handling

#![allow(dead_code)]

use anyhow::{anyhow, Context, Result};
use drm::control::{connector, crtc, framebuffer, Device as ControlDevice, Mode};
use std::os::fd::AsRawFd;
use log::{debug, info};

use super::device::Device;
use super::hdr::{self, HdrCapabilities};

pub(crate) fn parse_resolution(value: &str) -> Option<((u16, u16), Option<u32>)> {
    fn number(s: &str) -> Option<u32> {
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse().ok().filter(|&n| n > 0)
    }

    let (size, rate) = match value.split_once('@') {
        Some((size, hz)) => (size, Some(number(hz)?)),
        None => (value, None),
    };
    let (w, h) = size.split_once('x')?;
    let size = (number(w)?.try_into().ok()?, number(h)?.try_into().ok()?);
    Some((size, rate))
}

pub(super) fn select_mode(request: &str, current: Option<Mode>, modes: &[Mode]) -> Option<Mode> {
    let preferred = modes.iter().copied().find(|m| {
        m.mode_type()
            .contains(drm::control::ModeTypeFlags::PREFERRED)
    });
    let first = modes.first().copied();
    let area = |mode: Mode| {
        let (w, h) = mode.size();
        u32::from(w) * u32::from(h)
    };
    let auto = match (current, preferred) {
        (Some(c), Some(p)) if area(p) > area(c) => Some(p),
        _ => current.or(preferred).or(first),
    };
    if request != "auto" || current.map(|m| m.size()) != preferred.map(|m| m.size()) {
        info!(
            "Resolution request {:?}, current {:?}, preferred {:?}",
            request,
            current.map(|m| m.size()),
            preferred.map(|m| m.size())
        );
    }
    match request {
        "auto" => auto,
        "current" => current.or(preferred).or(first),
        "preferred" => preferred.or(first).or(current),
        _ => {
            // Kernel-forced modes can be absent from the connector's EDID list.
            if let Some((size, rate)) = parse_resolution(request) {
                if let Some(mode) = current
                    .into_iter()
                    .chain(preferred)
                    .chain(modes.iter().copied())
                    .find(|m| m.size() == size && rate.is_none_or(|hz| m.vrefresh() == hz))
                {
                    return Some(mode);
                }
            }
            log::warn!(
                "Invalid or unavailable display.resolution {:?}, using auto",
                request
            );
            auto
        }
    }
}

/// Display configuration
#[derive(Clone)]
pub struct DisplayConfig {
    pub connector_handle: connector::Handle,
    pub crtc_handle: crtc::Handle,
    pub mode: Mode,
    /// Physical framebuffer dimensions (selected mode before rotation).
    pub width: u32,
    pub height: u32,
    /// HDR capabilities detected from display EDID
    pub hdr: HdrCapabilities,
    /// Rotation applied to user-facing content in clockwise degrees: 0/90/180/270.
    /// Set from the configured `display.rotation`. Does NOT change the framebuffer
    /// or DRM mode — it only affects the projection matrix and input coordinates.
    pub rotation: u32,
}

impl DisplayConfig {
    /// Logical width seen by the application (rendering, terminal grid, layout, input).
    /// For 0/180 it equals the physical width; for 90/270 it equals the physical height.
    pub fn logical_width(&self) -> u32 {
        match self.rotation {
            90 | 270 => self.height,
            _ => self.width,
        }
    }

    /// Logical height seen by the application.
    /// For 0/180 it equals the physical height; for 90/270 it equals the physical width.
    pub fn logical_height(&self) -> u32 {
        match self.rotation {
            90 | 270 => self.width,
            _ => self.height,
        }
    }

    /// Map a logical pointer position to the physical cursor plane.
    pub fn cursor_position(&self, x: f64, y: f64) -> (f64, f64) {
        logical_to_physical_cursor(x, y, self.width, self.height, self.rotation)
    }
}

pub(crate) fn logical_to_physical_cursor(
    x: f64,
    y: f64,
    width: u32,
    height: u32,
    rotation: u32,
) -> (f64, f64) {
    let w = width as f64 - 1.0;
    let h = height as f64 - 1.0;
    match rotation {
        90 => (w - y, x),
        180 => (w - x, h - y),
        270 => (y, h - x),
        _ => (x, y),
    }
}

impl DisplayConfig {
    /// Auto-detect connected display and get configuration
    pub fn auto_detect(device: &Device) -> Result<Self> {
        Self::detect_with_preference(device, false, "auto", false)
    }

    /// Detect display with external monitor preference
    ///
    /// When prefer_external is true, external connectors (HDMI, DP, etc.)
    /// are prioritized over internal displays (eDP, LVDS).
    pub fn detect_with_preference(
        device: &Device,
        prefer_external: bool,
        resolution: &str,
        prefer_active: bool,
    ) -> Result<Self> {
        let (connector_handle, connector_info) =
            device.find_preferred_connector(prefer_external, prefer_active)?;

        info!(
            "Connector: {:?}, type: {:?}",
            connector_handle,
            connector_info.interface()
        );

        Self::from_connector(device, connector_handle, &connector_info, resolution)
    }

    /// Create DisplayConfig from a specific connector
    pub fn from_connector(
        device: &Device,
        connector_handle: connector::Handle,
        connector_info: &connector::Info,
        resolution: &str,
    ) -> Result<Self> {
        let route = device.find_crtc_for_connector(connector_info)?;
        Self::routed(device, connector_handle, connector_info, resolution, route)
    }

    pub(super) fn routed(
        device: &Device,
        connector_handle: connector::Handle,
        connector_info: &connector::Info,
        resolution: &str,
        (crtc_handle, current): (crtc::Handle, Option<Mode>),
    ) -> Result<Self> {
        info!("CRTC: {:?}", crtc_handle);

        let mode = select_mode(resolution, current, connector_info.modes())
            .context("No available display modes")?;

        let (width, height) = mode.size();
        info!("Display mode: {}x{} @ {}Hz", width, height, mode.vrefresh());

        // Detect HDR capabilities from EDID
        let hdr = detect_hdr_capabilities(device, connector_handle);
        hdr.log();

        Ok(Self {
            connector_handle,
            crtc_handle,
            mode,
            width: width as u32,
            height: height as u32,
            hdr,
            rotation: 0,
        })
    }

    /// Check if this config uses an external connector
    pub fn is_external(&self, device: &Device) -> bool {
        if let Ok(info) = device.get_connector(self.connector_handle) {
            super::device::is_external_connector(info.interface())
        } else {
            false
        }
    }
}

/// Detect HDR capabilities from connector EDID
fn detect_hdr_capabilities(device: &Device, connector: connector::Handle) -> HdrCapabilities {
    // Try to get EDID blob from connector properties
    match ConnectorProperties::read(device, connector).and_then(|props| props.edid(device)) {
        Ok(Some(edid)) => {
            debug!("EDID data: {} bytes", edid.len());
            hdr::parse_edid_hdr(&edid)
        }
        Ok(None) => HdrCapabilities::default(),
        Err(e) => {
            debug!("Could not read EDID: {}", e);
            HdrCapabilities::default()
        }
    }
}

#[derive(Default)]
pub(super) struct ConnectorProperties {
    pub non_desktop: bool,
    edid: Option<u64>,
}

impl ConnectorProperties {
    fn record(&mut self, name: &[u8], value: u64) {
        match name {
            b"non-desktop" => self.non_desktop = value != 0,
            b"EDID" => self.edid = (value != 0).then_some(value),
            _ => {}
        }
    }

    pub fn read(device: &impl ControlDevice, connector: connector::Handle) -> Result<Self> {
        let props = device.get_properties(connector)?;
        let mut result = Self::default();
        for (&handle, &value) in props.iter() {
            // Zero is the default for both properties. Avoid a name ioctl.
            if value == 0 { continue; }
            result.record(device.get_property(handle)?.name().to_bytes(), value);
            if result.non_desktop { break; }
        }
        Ok(result)
    }

    pub fn edid(&self, device: &impl ControlDevice) -> Result<Option<Vec<u8>>> {
        self.edid.map(|id| device.get_property_blob(id))
            .transpose().context("Failed to get EDID blob")
    }
}

#[test]
fn non_desktop_takes_precedence_even_after_edid() {
    let mut props = ConnectorProperties::default();
    props.record(b"EDID", 17);
    props.record(b"DPMS", 1);
    props.record(b"non-desktop", 0);
    assert!(!props.non_desktop);
    assert_eq!(props.edid, Some(17));
    props.record(b"non-desktop", 1);
    assert!(props.non_desktop);
}

/// DRM framebuffer management
pub struct DrmFramebuffer {
    device_fd: std::fs::File,
    fb: framebuffer::Handle,
    alpha: std::cell::Cell<Option<framebuffer::Handle>>,
}

impl DrmFramebuffer {
    pub(super) fn from_dumb(device: &Device, buffer: &drm::control::dumbbuffer::DumbBuffer) -> Result<Self> {
        Ok(Self { device_fd: device.dup_fd()?, fb: device.add_framebuffer(buffer, 24, 32)?, alpha: std::cell::Cell::new(None) })
    }

    /// Create framebuffer from GBM BO
    pub fn from_bo<T>(device: &Device, bo: &gbm::BufferObject<T>) -> Result<Self> {
        Ok(Self {
            device_fd: device.dup_fd()?,
            fb: Self::register(device, bo, 24)?,
            alpha: std::cell::Cell::new(None),
        })
    }

    /// Keep both interpretations of the same ARGB buffer until GBM destroys it.
    pub(super) fn alpha_view(device: &Device, bo: &gbm::BufferObject<Self>) -> Result<framebuffer::Handle> {
        let cached = bo.userdata()?.context("unregistered GBM buffer")?;
        if let Some(fb) = cached.alpha.get() {
            return Ok(fb);
        }
        let fb = Self::register(device, bo, 32)?;
        cached.alpha.set(Some(fb));
        Ok(fb)
    }

    fn register<T>(device: &Device, bo: &gbm::BufferObject<T>, depth: u32) -> Result<framebuffer::Handle> {
        let raw_handle = bo
            .handle()
            .map_err(|e| anyhow!("Failed to get BO handle: {:?}", e))?;
        // SAFETY: GBM exposes DRM GEM handles in the unsigned 32-bit union field.
        let handle = unsafe { raw_handle.u32_ };
        anyhow::ensure!(handle != 0, "Invalid GBM buffer handle");
        let width = bo.width().map_err(|e| anyhow!("{:?}", e))?;
        let height = bo.height().map_err(|e| anyhow!("{:?}", e))?;
        let stride = bo.stride().map_err(|e| anyhow!("{:?}", e))?;

        // Add framebuffer directly via DRM_IOCTL_MODE_ADDFB
        let fb = unsafe {
            let mut fb_cmd = drm_mode_fb_cmd {
                fb_id: 0,
                width,
                height,
                pitch: stride,
                bpp: 32,
                depth,
                handle,
            };

            let ret = libc::ioctl(
                device.as_raw_fd(),
                DRM_IOCTL_MODE_ADDFB,
                &mut fb_cmd as *mut _,
            );
            if ret < 0 {
                return Err(anyhow!(
                    "Failed to add framebuffer: {}",
                    std::io::Error::last_os_error()
                ));
            }

            debug!(
                "Framebuffer created: id={}, {}x{}, stride={}",
                fb_cmd.fb_id, width, height, stride
            );

            fb_cmd.fb_id
        };
        drm::control::from_u32(fb).context("invalid DRM framebuffer ID")
    }

    pub fn handle(&self) -> framebuffer::Handle {
        self.fb
    }
}

impl Drop for DrmFramebuffer {
    fn drop(&mut self) {
        for handle in self.alpha.get().into_iter().chain([self.fb]) {
            let mut fb_id = u32::from(handle);
            // SAFETY: RMFB reads one live framebuffer ID during the ioctl.
            unsafe {
                libc::ioctl(self.device_fd.as_raw_fd(), DRM_IOCTL_MODE_RMFB, &mut fb_id as *mut _);
            }
        }
    }
}

/// Set display mode
pub fn set_crtc(device: &Device, config: &DisplayConfig, fb: framebuffer::Handle) -> Result<()> {
    device
        .set_crtc(
            config.crtc_handle,
            Some(fb),
            (0, 0),
            &[config.connector_handle],
            Some(config.mode),
        )
        .context("Failed to set display mode")?;
    Ok(())
}

fn bochs_vram_error(device: &Device, error: &std::io::Error) -> bool {
    use drm::Device as _;
    error.raw_os_error() == Some(libc::ENOMEM)
        && device.get_driver().is_ok_and(|driver| driver.name() == "bochs-drm")
}

/// On Bochs, the pinned scanout can split VRAM into two holes, neither
/// large enough for the next BO. A blocking disable lets TTM relocate it.
/// Keep both BOs alive and restore the previous route if the retry fails.
pub(super) fn retry_bochs_scanout(
    device: &Device,
    config: &DisplayConfig,
    fb: framebuffer::Handle,
    error: std::io::Error,
) -> Result<()> {
    if !bochs_vram_error(device, &error) {
        return Err(error.into());
    }
    let saved = SavedCrtc::save(device, config)?;
    if saved.info.framebuffer().is_none() {
        return Err(error.into());
    }
    info!("Bochs scanout ran out of contiguous VRAM, retrying after CRTC disable");
    device.disable_crtc(config.crtc_handle)?;
    if let Err(err) = set_crtc(device, config, fb) {
        if let Err(restore) = saved.restore(device) {
            log::warn!("Could not restore Bochs scanout after failed retry: {restore:#}");
        }
        return Err(err);
    }
    Ok(())
}

/// Save and restore original CRTC configuration
pub struct SavedCrtc {
    vrr: Option<(drm::control::property::Handle, u64)>,
    info: crtc::Info,
    connectors: Vec<connector::Handle>,
}

impl SavedCrtc {
    pub fn save(device: &Device, config: &DisplayConfig) -> Result<Self> {
        let info = device.get_crtc(config.crtc_handle)?;
        let mut connectors = Vec::new();
        for &handle in device.resource_handles()?.connectors() {
            let route = device.get_connector(handle).and_then(|connector| {
                connector.current_encoder().map(|id| device.get_encoder(id)).transpose()
            });
            match route {
                Ok(Some(encoder)) if encoder.crtc() == Some(config.crtc_handle) => connectors.push(handle),
                Err(e) if handle == config.connector_handle => return Err(e),
                Err(e) => log::warn!("Skipping unavailable connector {handle:?}: {e}"),
                _ => {}
            }
        }
        anyhow::ensure!(info.mode().is_none() || !connectors.is_empty(),
            "Cannot save active CRTC without any connected outputs");
        let vrr = super::atomic::saved_vrr(device, config.crtc_handle);
        Ok(Self { info, connectors, vrr })
    }

    pub fn handle(&self) -> crtc::Handle {
        self.info.handle()
    }

    pub fn changes_resolution(&self, config: &DisplayConfig) -> bool {
        self.info.mode().is_some_and(|old| old.size() != config.mode.size())
    }

    pub fn restore(&self, device: &Device) -> Result<()> {
        let restore = || {
            device.set_crtc(
                self.handle(),
                self.info.framebuffer(),
                self.info.position(),
                &self.connectors,
                self.info.mode(),
            )
        };
        // A small terminal mode can also split the space needed by fbcon.
        // The outgoing scanout is about to be released on exit anyway.
        restore().or_else(|error| -> Result<()> {
            if self.info.framebuffer().is_none() || !bochs_vram_error(device, &error) {
                return Err(error.into());
            }
            info!("Retrying Bochs console restore after CRTC disable");
            device.disable_crtc(self.handle())?;
            Ok(restore()?)
        }).context("Failed to restore original CRTC")?;
        if let Some((property, value)) = self.vrr {
            device.set_property(self.handle(), property, value)
                .context("Failed to restore VRR")?;
        }
        Ok(())
    }
}

// DRM ioctl constants
#[repr(C)]
struct drm_mode_fb_cmd {
    fb_id: u32,
    width: u32,
    height: u32,
    pitch: u32,
    bpp: u32,
    depth: u32,
    handle: u32,
}

const DRM_IOCTL_MODE_ADDFB: libc::c_ulong =
    nix::request_code_readwrite!(0x64, 0xAE, std::mem::size_of::<drm_mode_fb_cmd>())
        as libc::c_ulong;

const DRM_IOCTL_MODE_RMFB: libc::c_ulong =
    nix::request_code_readwrite!(0x64, 0xAF, std::mem::size_of::<u32>()) as libc::c_ulong;

#[cfg(test)]
mod resolution_tests {
    use super::*;
    use drm::control::ModeTypeFlags;

    fn mode(w: u16, h: u16, hz: u32, preferred: bool) -> Mode {
        drm_ffi::drm_mode_modeinfo {
            hdisplay: w,
            vdisplay: h,
            vrefresh: hz,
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
    fn auto_compares_pixel_count_and_keeps_current_on_ties() {
        let preferred = mode(1280, 800, 60, true);
        let modes = [mode(3840, 2160, 60, false), preferred];
        for (w, h, keep) in [
            (1920, 1080, true),
            (1024, 768, false),
            (1600, 600, false),
            (800, 1280, true),
            (1280, 800, true),
        ] {
            let current = mode(w, h, 75, false);
            assert_eq!(
                select_mode("auto", Some(current), &modes),
                Some(if keep { current } else { preferred })
            );
            assert_eq!(select_mode("current", Some(current), &modes), Some(current));
            assert_eq!(
                select_mode("preferred", Some(current), &modes),
                Some(preferred)
            );
        }
    }

    #[test]
    fn missing_current_or_preferred() {
        let first = mode(1024, 768, 60, false);
        let preferred = mode(1280, 800, 60, true);
        let current = mode(800, 600, 60, false);
        for request in ["auto", "current", "preferred"] {
            assert_eq!(
                select_mode(request, None, &[first, preferred]),
                Some(preferred)
            );
            assert_eq!(select_mode(request, None, &[first]), Some(first));
            assert_eq!(select_mode(request, None, &[]), None);
        }
        assert_eq!(select_mode("auto", Some(current), &[first]), Some(current));
        assert_eq!(
            select_mode("preferred", Some(current), &[first]),
            Some(first)
        );
    }

    #[test]
    fn explicit_resolution_matches_rate_and_accepts_kernel_forced_modes() {
        let current = mode(1920, 1080, 75, false);
        let preferred = mode(1920, 1080, 60, true);
        let first = mode(1920, 1080, 90, false);
        let modes = [first, preferred];
        assert_eq!(
            select_mode("1920x1080", Some(current), &modes),
            Some(current)
        );
        assert_eq!(select_mode("1920x1080", None, &modes), Some(preferred));
        for m in [current, preferred, first] {
            let request = format!("1920x1080@{}", m.vrefresh());
            assert_eq!(select_mode(&request, Some(current), &modes), Some(m));
        }
    }

    #[test]
    fn invalid_or_unavailable_requests_fall_back_to_auto() {
        let current = mode(1920, 1080, 75, false);
        let modes = [mode(1280, 800, 60, true)];
        for request in [
            "",
            "max",
            "1280x800@",
            "1280x800@0",
            "1280x800@+60",
            "66816x800",
            "1280x800@75",
            "800x600",
        ] {
            assert_eq!(select_mode(request, Some(current), &modes), Some(current));
        }
    }
}
