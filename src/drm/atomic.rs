//! Optional KMS plane assignment. A failed test must never expose a partial frame.
use super::{Device, DisplayConfig};
use drm::control::{
    atomic::AtomicModeReq, crtc, framebuffer, plane, property, AtomicCommitFlags as Flags,
    Device as _, ResourceHandle,
};
use drm::{ClientCapability, Device as _, DriverCapability};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

type Prop = property::Handle;
type Fb = framebuffer::Handle;

fn properties(
    device: &Device,
    object: impl ResourceHandle,
) -> io::Result<Vec<(String, Prop, u64)>> {
    device
        .get_properties(object)?
        .into_iter()
        .map(|(id, value)| {
            Ok((
                device
                    .get_property(id)?
                    .name()
                    .to_string_lossy()
                    .into_owned(),
                id,
                value,
            ))
        })
        .collect()
}

fn lookup(props: &[(String, Prop, u64)], name: &str) -> Option<(Prop, u64)> {
    props.iter().find(|p| p.0 == name).map(|p| (p.1, p.2))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Direct,
    Above,
    Below,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub layout: Layout,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

struct Plane {
    id: plane::Handle,
    fb: Prop,
    input: Option<Prop>,
    props: [Prop; 9],
    argb: bool,
    z: Option<u64>,
}

impl Plane {
    fn new(info: &plane::Info, props: &[(String, Prop, u64)]) -> Option<Self> {
        let id = |name| lookup(props, name).map(|p| p.0);
        Some(Self {
            id: info.handle(),
            fb: id("FB_ID")?,
            input: id("IN_FENCE_FD"),
            props: [
                id("CRTC_ID")?,
                id("SRC_X")?,
                id("SRC_Y")?,
                id("SRC_W")?,
                id("SRC_H")?,
                id("CRTC_X")?,
                id("CRTC_Y")?,
                id("CRTC_W")?,
                id("CRTC_H")?,
            ],
            argb: info.formats().contains(&(gbm::Format::Argb8888 as u32)),
            z: lookup(props, "zpos").map(|p| p.1),
        })
    }

    // Exporting a sync file also exports the GBM buffer. Do neither for
    // a plane without IN_FENCE_FD or a rejected TEST_ONLY request.
    fn attach_fence(
        &self,
        req: &mut AtomicModeReq,
        export: impl FnOnce() -> Option<OwnedFd>,
    ) -> Option<OwnedFd> {
        let input = self.input?;
        let fence = export()?;
        req.add_raw_property(self.id.into(), input, fence.as_raw_fd() as u64);
        Some(fence)
    }

    fn place(
        &self,
        req: &mut AtomicModeReq,
        crtc: crtc::Handle,
        fb: Fb,
        rect: Region,
        changed: bool,
    ) {
        let (w, h) = (u64::from(rect.width), u64::from(rect.height));
        let values = [
            u32::from(crtc) as u64,
            0,
            0,
            w << 16,
            h << 16,
            rect.x as u64,
            rect.y as u64,
            w,
            h,
        ];
        req.add_raw_property(self.id.into(), self.fb, u32::from(fb) as u64);
        // KMS retains plane geometry until explicitly changed.
        if !changed {
            return;
        }
        for (prop, value) in self.props.into_iter().zip(values) {
            req.add_raw_property(self.id.into(), prop, value);
        }
    }

    fn disable(&self, req: &mut AtomicModeReq) {
        req.add_raw_property(self.id.into(), self.fb, 0);
        req.add_raw_property(self.id.into(), self.props[0], 0);
    }
}

pub(super) fn saved_vrr(device: &Device, crtc: crtc::Handle) -> Option<(Prop, u64)> {
    device
        .set_client_capability(ClientCapability::Atomic, true)
        .ok()?;
    lookup(&properties(device, crtc).ok()?, "VRR_ENABLED")
}

/// Color state is not part of a modeset. A compositor on another VT leaves
/// its night light, ICC or HDR setup on the output, so find what to clear.
fn stale_color(props: &[(String, Prop, u64)]) -> Vec<Prop> {
    ["DEGAMMA_LUT", "CTM", "GAMMA_LUT", "HDR_OUTPUT_METADATA", "Colorspace"].into_iter()
        .filter_map(|name| lookup(props, name))
        .filter(|&(_, value)| value != 0)
        .map(|(prop, _)| prop)
        .collect()
}

// A VT return can use the legacy set_crtc path, even on an atomic device.
pub(super) fn reset_output_color(device: &Device, config: &DisplayConfig) {
    if device.set_client_capability(ClientCapability::Atomic, true).is_err() { return; }
    if let Ok(props) = properties(device, config.crtc_handle) {
        reset_color(device, config.crtc_handle.into(), &props);
    }
    if let Ok(props) = properties(device, config.connector_handle) {
        reset_color(device, config.connector_handle.into(), &props);
    }
}

fn reset_color(device: &Device, object: drm::control::RawResourceHandle, props: &[(String, Prop, u64)]) {
    let stale = stale_color(props);
    if stale.is_empty() { return; }
    let mut req = AtomicModeReq::new();
    for prop in stale { req.add_raw_property(object, prop, 0); }
    if let Err(e) = device.atomic_commit(Flags::ALLOW_MODESET, req) {
        log::warn!("Could not reset display colors: {e}");
    }
}

#[test]
fn only_color_state_left_by_another_client_is_cleared() {
    let id = |n| property::Handle::from(std::num::NonZeroU32::new(n).unwrap());
    let props: Vec<_> = [("ACTIVE", 1), ("GAMMA_LUT", 91), ("GAMMA_LUT_SIZE", 256), ("CTM", 0),
        ("DEGAMMA_LUT", 0), ("Colorspace", 9), ("HDR_OUTPUT_METADATA", 92), ("max bpc", 10)]
        .into_iter().zip(1..).map(|((name, value), n)| (name.to_string(), id(n), value)).collect();
    assert_eq!(stale_color(&props), [id(2), id(7), id(6)]);
}

pub fn bad_link(device: &Device, config: &DisplayConfig) -> bool {
    properties(device, config.connector_handle)
        .ok()
        .and_then(|p| lookup(&p, "link-status"))
        .is_some_and(|(_, value)| value == 1)
}

/// Validate and apply the identical routing, timing and plane geometry.
/// Return whether Bochs recovery may have cleared the submitted image.
pub fn modeset(
    device: &Device,
    old: Option<&DisplayConfig>,
    next: &DisplayConfig,
    fb: Fb,
) -> anyhow::Result<bool> {
    let crtc = next.crtc_handle;
    let retiring = old.filter(|c| c.crtc_handle != crtc);
    if device
        .set_client_capability(ClientCapability::Atomic, true)
        .is_err()
    {
        if let Some(prev) = retiring {
            if device.get_crtc(prev.crtc_handle)?.mode().is_some() {
                // Never blank a working legacy output to try another one.
                // A disconnected CRTC can retain a mode indefinitely.
                for &handle in device.resource_handles()?.connectors() {
                    let conn = device.get_connector(handle)?;
                    if let Some(id) = conn.current_encoder() {
                        if device.get_encoder(id)?.crtc() == Some(prev.crtc_handle) {
                            anyhow::ensure!(conn.state() == drm::control::connector::State::Disconnected,
                                "Cannot hand off a live CRTC without atomic KMS");
                        }
                    }
                }
                device.disable_crtc(prev.crtc_handle)?;
            }
        }
        return super::set_crtc(device, next, fb).map(|()| false);
    }
    let resources = device.resource_handles()?;
    let mut req = AtomicModeReq::new();
    let mut primary = None;
    let mut primary_properties = Vec::new();
    for id in device.plane_handles()? {
        let info = device.get_plane(id)?;
        let props = properties(device, id)?;
        if info
            .crtc()
            .is_some_and(|c| c == crtc || retiring.is_some_and(|r| r.crtc_handle == c))
        {
            if let Some(plane) = Plane::new(&info, &props) {
                plane.disable(&mut req);
            }
        }
        if lookup(&props, "type").is_some_and(|p| p.1 == 1)
            && resources
                .filter_crtcs(info.possible_crtcs())
                .contains(&crtc)
            && info.formats().contains(&(gbm::Format::Xrgb8888 as u32))
            && (info.crtc() == Some(crtc) || (primary.is_none() &&
                info.crtc().is_none_or(|c| retiring.is_some_and(|r| r.crtc_handle == c))))
        {
            primary = Plane::new(&info, &props);
            primary_properties = props;
        }
    }
    let plane = primary.ok_or_else(|| anyhow::anyhow!("No primary plane"))?;
    plane.place(
        &mut req,
        crtc,
        fb,
        Region {
            layout: Layout::Direct,
            x: 0,
            y: 0,
            width: next.width,
            height: next.height,
        },
        true,
    );
    let mut set = |object: drm::control::RawResourceHandle,
                   props: &[(String, Prop, u64)],
                   name: &str,
                   value|
     -> anyhow::Result<()> {
        let (prop, _) = lookup(props, name).ok_or_else(|| anyhow::anyhow!("Missing {name}"))?;
        req.add_raw_property(object, prop, value);
        Ok(())
    };
    // The initial console can have several cloned connectors per CRTC.
    // Only detach routes belonging to this transaction.
    for &handle in resources.connectors() {
        if handle == next.connector_handle { continue; }
        let props = properties(device, handle)?;
        if let Some((_, route)) = lookup(&props, "CRTC_ID") {
            if route == u64::from(u32::from(crtc))
                || retiring.is_some_and(|prev| route == u64::from(u32::from(prev.crtc_handle))) {
                set(handle.into(), &props, "CRTC_ID", 0)?;
            }
        }
    }
    if let Some(prev) = retiring {
        let props = properties(device, prev.crtc_handle)?;
        set(prev.crtc_handle.into(), &props, "ACTIVE", 0)?;
        set(prev.crtc_handle.into(), &props, "MODE_ID", 0)?;
    }
    let conn = properties(device, next.connector_handle)?;
    set(
        next.connector_handle.into(),
        &conn,
        "CRTC_ID",
        u32::from(crtc) as u64,
    )?;
    if lookup(&conn, "link-status").is_some_and(|v| v.1 == 1) {
        set(next.connector_handle.into(), &conn, "link-status", 0)?;
    }
    let props = properties(device, crtc)?;
    set(crtc.into(), &props, "ACTIVE", 1)?;
    if lookup(&props, "VRR_ENABLED").is_some() {
        set(crtc.into(), &props, "VRR_ENABLED", 0)?;
    }
    let property::Value::Blob(blob) = device.create_property_blob(&next.mode)? else {
        unreachable!()
    };
    let mode_result = set(crtc.into(), &props, "MODE_ID", blob);
    let result = (|| -> anyhow::Result<bool> {
        mode_result?;
        // Reset inherited color state even when safe mode skips plane discovery.
        // Preserve a working display if the driver rejects the optional reset.
        let mut neutral = req.clone();
        let mut changed = false;
        for (object, properties) in [(crtc.into(), &props), (next.connector_handle.into(), &conn)] {
            for prop in stale_color(properties) {
                neutral.add_raw_property(object, prop, 0);
                changed = true;
            }
        }
        for (name, default) in [("rotation", 1), ("alpha", 65535), ("pixel blend mode", 0)] {
            if let Some((prop, value)) = lookup(&primary_properties, name) {
                if value != default {
                    neutral.add_raw_property(plane.id.into(), prop, default);
                    changed = true;
                }
            }
        }
        let test = Flags::ALLOW_MODESET | Flags::TEST_ONLY;
        crate::latency::startup_mark("modeset_test_start");
        if changed && device.atomic_commit(test, neutral.clone()).is_ok() {
            req = neutral;
        } else {
            if changed { log::warn!("Driver rejected neutral color or plane properties"); }
            device.atomic_commit(test, req.clone())?;
        }
        crate::latency::startup_mark("modeset_commit_start");
        let commit = device.atomic_commit(Flags::ALLOW_MODESET, req);
        crate::latency::startup_mark("modeset_commit_return");
        match commit {
            Ok(()) => Ok(false),
            Err(e) if retiring.is_none() => {
                super::display::retry_bochs_scanout(device, next, fb, e)?;
                Ok(true)
            }
            Err(e) => Err(e.into()),
        }
    })();
    if let Err(e) = device.destroy_property_blob(blob) {
        log::warn!("Release mode blob: {e}");
    }
    result
}

/// Prefer a plane above the primary one that can also show the terminal
/// with transparency over an image.
fn pick_overlay(mut planes: Vec<Plane>, primary: Option<u64>) -> Option<Plane> {
    planes.retain(|p| p.z.zip(primary).is_none_or(|(a, b)| a > b));
    let best = planes.iter().position(|p| p.argb).unwrap_or(0);
    (best < planes.len()).then(|| planes.swap_remove(best))
}

#[test]
fn later_overlay_planes_are_used_when_the_first_one_does_not_fit() {
    let id = |n| std::num::NonZeroU32::new(n).unwrap();
    let plane = |n, z, argb| Plane { id: id(n).into(), fb: id(1).into(), input: None, props: [id(1).into(); 9], argb, z };
    let pick = |planes: &[(u32, Option<u64>, bool)], primary| {
        pick_overlay(planes.iter().map(|&(n, z, argb)| plane(n, z, argb)).collect(), primary).map(|p| u32::from(p.id))
    };
    assert_eq!(pick(&[(1, Some(0), true), (2, Some(2), false), (3, Some(3), true)], Some(1)), Some(3));
    assert_eq!(pick(&[(1, Some(0), true), (2, Some(2), false)], Some(1)), Some(2));
    assert_eq!(pick(&[(1, Some(0), true)], Some(1)), None);
    assert_eq!(pick(&[(1, None, false)], None), Some(1));
}

pub struct Atomic {
    primary: Plane,
    overlay: Option<Plane>,
    crtc: crtc::Handle,
    vrr: Option<(Prop, u64)>,
    output: Option<Prop>,
    active: Option<Region>,
    initialized: bool,
    rejected: Vec<Region>,
}

impl Atomic {
    pub fn discover(device: &Device, config: &DisplayConfig) -> Option<Self> {
        // drm-rs uses the event CRTC to identify the pending frame.
        if device
            .get_driver_capability(DriverCapability::CRTCInVBlankEvent)
            .ok()?
            == 0
        {
            return None;
        }
        device
            .set_client_capability(ClientCapability::Atomic, true)
            .ok()?;
        let crtc = config.crtc_handle;
        let mut primary = None;
        let mut overlays = Vec::new();
        let resources = device.resource_handles().ok()?;
        for handle in device.plane_handles().ok()? {
            let info = device.get_plane(handle).ok()?;
            if !resources.filter_crtcs(info.possible_crtcs())
                .contains(&crtc)
                || !info.formats().contains(&(gbm::Format::Xrgb8888 as u32))
            {
                continue;
            }
            let props = properties(device, handle).ok()?;
            match lookup(&props, "type")?.1 {
                1 if info.crtc() == Some(crtc) => primary = Plane::new(&info, &props),
                0 if info.crtc().is_none()
                    && lookup(&props, "alpha").is_none_or(|p| p.1 == 65535)
                    && lookup(&props, "rotation").is_none_or(|p| p.1 == 1)
                    && lookup(&props, "pixel blend mode").is_none_or(|p| p.1 == 0) =>
                {
                    overlays.extend(Plane::new(&info, &props));
                }
                _ => {}
            }
        }
        let primary = primary?;
        let overlay = pick_overlay(overlays, primary.z);
        let props = properties(device, crtc).ok()?;
        let connector = properties(device, config.connector_handle).ok()?;
        let vrr = if lookup(&connector, "vrr_capable").is_some_and(|p| p.1 == 1) {
            lookup(&props, "VRR_ENABLED")
        } else {
            None
        };
        let output = lookup(&props, "OUT_FENCE_PTR").map(|p| p.0);
        log::info!(
            "KMS atomic: overlay={} VRR={} fences={}",
            overlay.is_some(),
            vrr.is_some(),
            primary.input.is_some() && output.is_some()
        );
        Some(Self {
            primary,
            overlay,
            crtc,
            vrr,
            output,
            active: None,
            initialized: false,
            rejected: Vec::new(),
        })
    }

    pub fn accepts(&self, region: Region) -> bool {
        self.supports(region.layout) && !self.rejected.contains(&region)
    }

    fn record_failure(&mut self, region: Region, err: &io::Error) {
        // Only cache layout errors from TEST_ONLY. Keep memory bounded even
        // when a client sends a different image offset every frame.
        if err.raw_os_error() == Some(libc::EINVAL) {
            if self.rejected.len() == 8 {
                self.rejected.remove(0);
            }
            self.rejected.push(region);
        }
    }

    fn supports(&self, layout: Layout) -> bool {
        match layout {
            Layout::Direct => true,
            Layout::Above => self.overlay.is_some(),
            Layout::Below => self.overlay.as_ref().is_some_and(|p| p.argb),
        }
    }

    pub fn needed(&self) -> bool {
        self.active.is_some() || self.vrr.is_some()
    }

    pub fn submit(
        &mut self,
        device: &Device,
        config: &DisplayConfig,
        base: Fb,
        layer: Option<(Region, Fb)>,
        export: impl FnOnce() -> Option<OwnedFd>,
    ) -> io::Result<Option<OwnedFd>> {
        let mut req = AtomicModeReq::new();
        let region = layer.map(|v| v.0);
        if region.is_some_and(|r| !self.accepts(r)) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let changed = !self.initialized || region != self.active;
        let mut rendered = &self.primary;
        let mut primary = base;
        if let Some((rect, video)) = layer {
            match rect.layout {
                Layout::Direct => primary = video,
                Layout::Above => self
                    .overlay
                    .as_ref()
                    .unwrap()
                    .place(&mut req, self.crtc, video, rect, changed),
                Layout::Below => {
                    primary = video;
                    rendered = self.overlay.as_ref().unwrap();
                    rendered.place(
                        &mut req,
                        self.crtc,
                        base,
                        Region {
                            x: 0,
                            y: 0,
                            width: config.width,
                            height: config.height,
                            ..rect
                        },
                        changed,
                    );
                }
            }
        }
        if !uses_overlay(region) && uses_overlay(self.active) {
            self.overlay.as_ref().unwrap().disable(&mut req);
        }
        req.add_raw_property(
            self.primary.id.into(),
            self.primary.fb,
            u32::from(primary) as u64,
        );
        if !self.initialized {
            if let Some((prop, _)) = self.vrr {
                let plain = req.clone();
                req.add_raw_property(self.crtc.into(), prop, 1);
                // Some drivers enable it only in a modeset. Keep the planes then.
                if device.atomic_commit(Flags::TEST_ONLY, req.clone()).is_err()
                    && device.atomic_commit(Flags::TEST_ONLY, plain.clone()).is_ok()
                {
                    log::info!("The driver does not allow a variable refresh rate here");
                    self.vrr = None;
                    req = plain;
                }
            }
        }
        if changed {
            if let Err(err) = device.atomic_commit(Flags::TEST_ONLY, req.clone()) {
                if let Some(region) = region {
                    self.record_failure(region, &err);
                }
                return Err(err);
            }
        }
        // The raw descriptor in the request must survive the commit.
        let _acquire = rendered.attach_fence(&mut req, export);
        let release = self.commit(device, req)?;
        if region != self.active {
            log::info!(
                "KMS layout {:?}, release fence={}",
                region,
                release.is_some()
            );
        }
        self.active = region;
        self.initialized = true;
        Ok(release)
    }

    /// The image is still on screen. Only the new terminal BO needs a fence.
    pub(super) fn update_terminal(
        &self,
        device: &Device,
        region: Region,
        fb: Fb,
        export: impl FnOnce() -> Option<OwnedFd>,
    ) -> io::Result<Option<OwnedFd>> {
        if self.active != Some(region) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let plane = match region.layout {
            Layout::Above => &self.primary,
            Layout::Below => self.overlay.as_ref().ok_or(io::ErrorKind::Unsupported)?,
            Layout::Direct => return Err(io::ErrorKind::InvalidInput.into()),
        };
        let mut req = AtomicModeReq::new();
        req.add_raw_property(plane.id.into(), plane.fb, u32::from(fb) as u64);
        // The raw descriptor in the request must survive the commit.
        let _acquire = plane.attach_fence(&mut req, export);
        self.commit(device, req)
    }

    /// Change only the video FB. The terminal BO remains on the same
    /// plane and has no new GPU writes or acquire fence.
    pub(super) fn update_video(
        &self,
        device: &Device,
        region: Region,
        fb: Fb,
    ) -> io::Result<Option<OwnedFd>> {
        if self.active != Some(region) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let plane = match region.layout {
            Layout::Above => self.overlay.as_ref().ok_or(io::ErrorKind::Unsupported)?,
            Layout::Below => &self.primary,
            Layout::Direct => return Err(io::ErrorKind::InvalidInput.into()),
        };
        let mut req = AtomicModeReq::new();
        req.add_raw_property(plane.id.into(), plane.fb, u32::from(fb) as u64);
        self.commit(device, req)
    }

    fn commit(&self, device: &Device, mut req: AtomicModeReq) -> io::Result<Option<OwnedFd>> {
        let mut out = -1i32;
        if let Some(prop) = self.output {
            req.add_raw_property(self.crtc.into(), prop, std::ptr::addr_of_mut!(out) as u64);
        }
        // The kernel copies the output descriptor into 'out' during the ioctl.
        device.atomic_commit(Flags::NONBLOCK | Flags::PAGE_FLIP_EVENT, req)?;
        // SAFETY: a nonnegative descriptor is newly installed by KMS.
        let release = (out >= 0).then(|| unsafe { OwnedFd::from_raw_fd(out) });

        Ok(release)
    }

    pub fn restore(&mut self, device: &Device) -> io::Result<()> {
        if !self.initialized {
            return Ok(());
        }
        let mut req = AtomicModeReq::new();
        if uses_overlay(self.active) {
            self.overlay.as_ref().unwrap().disable(&mut req);
        }
        if let Some((prop, saved)) = self.vrr {
            req.add_raw_property(self.crtc.into(), prop, saved);
        }
        if uses_overlay(self.active) || self.vrr.is_some() {
            device.atomic_commit(Flags::empty(), req)?;
        }
        self.active = None;
        self.initialized = false;
        Ok(())
    }
}

fn uses_overlay(region: Option<Region>) -> bool {
    matches!(
        region.map(|r| r.layout),
        Some(Layout::Above | Layout::Below)
    )
}

#[test]
#[ignore = "requires the disposable QEMU VKMS device"]
fn vkms_plane_transitions() -> anyhow::Result<()> {
    use drm::buffer::Buffer;
    use std::os::fd::AsRawFd;
    let device = Device::open("/dev/dri/card1")?;
    assert_eq!(device.get_driver()?.name(), "vkms");
    let config = DisplayConfig::auto_detect(&device)?;
    let size = (config.width, config.height);
    let background = device.create_dumb_buffer(size, gbm::Format::Xrgb8888, 32)?;
    let mut video = super::video::Video::new(
        &device,
        &config,
        Region {
            layout: Layout::Direct,
            x: 0,
            y: 0,
            width: size.0,
            height: size.1,
        },
    )?;
    assert!(video.upload(&vec![255; size.0 as usize * size.1 as usize * 4], true, None)?);
    let base = device.add_framebuffer(&background, 24, 32)?;
    let alpha = device.add_framebuffer(&background, 32, 32)?;
    let image = video.fb.handle();
    super::set_crtc(&device, &config, base)?;
    let mut kms = Atomic::discover(&device, &config).expect("atomic VKMS");
    assert!(kms.vrr.is_none());
    // VKMS has the CRTC property but no capable display. Inject only in
    // this test to exercise property updates and restoration, not timing.
    let vrr = lookup(&properties(&device, config.crtc_handle)?, "VRR_ENABLED").unwrap();
    assert_eq!(vrr.1, 0);
    kms.vrr = Some(vrr);
    let overlay = kms.overlay.as_ref().unwrap().id;
    let primary = kms.primary.id;
    let dma = device.buffer_to_prime_fd(background.handle(), libc::O_CLOEXEC as u32)?;
    let acquire = super::video::export_fence(&dma).expect("sync_file");
    let mut second = super::video::Video::new(&device, &config, video.region)?;
    assert!(second.upload(&vec![255; size.0 as usize * size.1 as usize * 4], true, None)?);
    for (layout, image) in [
        (Some(Layout::Direct), image),
        (Some(Layout::Above), image),
        (Some(Layout::Above), second.fb.handle()),
        (Some(Layout::Below), image),
        (Some(Layout::Below), second.fb.handle()),
        (None, image),
        (Some(Layout::Above), image),
    ] {
        let region = layout.map(|layout| {
            (
                Region {
                    layout,
                    x: 0,
                    y: 0,
                    width: size.0,
                    height: size.1,
                },
                image,
            )
        });
        let fb = if layout == Some(Layout::Below) {
            alpha
        } else {
            base
        };
        // Hide the optional input property for the primary-only commit.
        let input = kms.primary.input;
        if layout.is_none() { kms.primary.input = None; }
        let mut exported = false;
        let release = kms
            .submit(&device, &config, fb, region, || {
                exported = true;
                Some(acquire.try_clone().unwrap())
            })?
            .expect("release fence");
        assert_eq!(exported, layout.is_some());
        kms.primary.input = input;
        for fd in [release.as_raw_fd(), device.as_raw_fd()] {
            let mut p = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: poll receives one valid pollfd.
            assert_eq!(unsafe { libc::poll(&mut p, 1, 2000) }, 1);
            assert_ne!(p.revents & libc::POLLIN, 0);
        }
        assert!(device
            .receive_events()?
            .any(|e| matches!(e,drm::control::Event::PageFlip(f) if f.crtc == config.crtc_handle)));
        let (low, high) = match layout {
            Some(Layout::Above) => (base, Some(image)),
            Some(Layout::Below) => (image, Some(alpha)),
            Some(Layout::Direct) => (image, None),
            None => (base, None),
        };
        assert_eq!(device.get_plane(primary)?.framebuffer(), Some(low));
        assert_eq!(device.get_plane(overlay)?.framebuffer(), high);
    }
    // A rejected source rectangle must leave the previous overlay in place.
    let invalid = Region {
        layout: Layout::Above,
        x: 0,
        y: 0,
        width: size.0 + 1,
        height: size.1,
    };
    let err = kms
        .submit(&device, &config, base, Some((invalid, image)), || {
            panic!("exported a fence before accepting the layout")
        })
        .unwrap_err();
    // Some kernels report insufficient plane space instead of EINVAL.
    // Only EINVAL is stable enough to cache until a modeset.
    assert_eq!(
        kms.accepts(invalid),
        err.raw_os_error() != Some(libc::EINVAL)
    );
    // Exercise the error policy independently of VKMS-specific errno values.
    let mut invalid = invalid;
    for offset in 1..=12 {
        invalid.x = offset;
        kms.record_failure(invalid, &io::Error::from_raw_os_error(libc::EBUSY));
        assert!(kms.accepts(invalid));
        kms.record_failure(invalid, &io::Error::from_raw_os_error(libc::EINVAL));
        assert!(!kms.accepts(invalid));
    }
    assert_eq!(kms.rejected.len(), 8);
    assert!(kms.accepts(Region { x: 1, ..invalid }));
    assert!(!kms.accepts(Region { x: 11, ..invalid }));
    assert!(kms.accepts(Region {
        width: size.0,
        ..invalid
    }));
    assert_eq!(device.get_plane(overlay)?.framebuffer(), Some(image));
    let read_vrr = || -> io::Result<u64> {
        Ok(
            lookup(&properties(&device, config.crtc_handle)?, "VRR_ENABLED")
                .unwrap()
                .1,
        )
    };
    assert_eq!(read_vrr()?, 1);
    kms.restore(&device)?;
    assert_eq!(read_vrr()?, 0);
    assert_eq!(device.get_plane(overlay)?.framebuffer(), None);
    assert!(Atomic::discover(&device, &config).unwrap().accepts(invalid));

    // The guest's virtio card has GBM support. Repeated alpha views must
    // reuse the same registration, and both IDs must retire with the BO.
    let gpu = Device::open("/dev/dri/card0")?;
    assert_eq!(gpu.get_driver()?.name(), "virtio_gpu");
    let gbm = crate::gpu::GbmDevice::new(gpu.dup_fd()?)?;
    let bo = gbm.device().create_buffer_object::<super::DrmFramebuffer>(
        128,
        64,
        gbm::Format::Argb8888,
        gbm::BufferObjectFlags::SCANOUT | gbm::BufferObjectFlags::RENDERING,
    )?;
    let mut bo = bo;
    let registration = super::DrmFramebuffer::from_bo(&gpu, &bo)?;
    let primary = registration.handle();
    bo.set_userdata(registration)?;
    let alpha = super::DrmFramebuffer::alpha_view(&gpu, &bo)?;
    assert_ne!(primary, alpha);
    for _ in 0..100 {
        assert_eq!(super::DrmFramebuffer::alpha_view(&gpu, &bo)?, alpha);
    }
    for handle in [primary, alpha] {
        gpu.get_framebuffer(handle)?;
    }
    drop(bo);
    for handle in [primary, alpha] {
        assert!(gpu.get_framebuffer(handle).is_err());
    }
    Ok(())
}
