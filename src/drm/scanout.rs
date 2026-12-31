//! Ownership of the displayed framebuffer and the one queued for the next vblank.

use super::atomic::{Atomic, Layout, Region};
use super::video::{read_fence, Video};
use std::os::fd::{AsRawFd, OwnedFd};
use std::time::{Duration, Instant};

use crate::pane::PaneId;
use anyhow::Result;
use drm::control::{crtc, framebuffer, Device as _, Event, PageFlipFlags};
use log::warn;

use super::{set_crtc, Device, DisplayConfig, DrmFramebuffer};

/// A previous commit may still be retiring. Give it one refresh without
/// blocking input. Keep the normal backoff for persistent or unknown faults.
pub fn retry_delay(error: &anyhow::Error, failures: u8, hz: u32) -> Duration {
    let normal = Duration::from_millis(100);
    if failures == 1 && hz > 0
        && error.downcast_ref::<std::io::Error>().and_then(|e| e.raw_os_error()) == Some(libc::EBUSY)
    {
        return (Duration::from_secs(1) / hz).min(normal);
    }
    normal
}

#[test]
fn only_the_first_busy_frame_gets_a_short_retry() {
    let busy = anyhow::Error::from(std::io::Error::from_raw_os_error(libc::EBUSY)).context("flip");
    let denied = std::io::Error::from_raw_os_error(libc::EACCES).into();
    assert_eq!(retry_delay(&busy, 1, 60), Duration::from_secs(1) / 60);
    assert_eq!(retry_delay(&busy, 1, 120), Duration::from_secs(1) / 120);
    for delay in [retry_delay(&busy, 2, 60), retry_delay(&busy, 1, 0),
                  retry_delay(&busy, 1, 5), retry_delay(&denied, 1, 60)] {
        assert_eq!(delay, Duration::from_millis(100));
    }
}

pub struct Frame {
    fb: framebuffer::Handle,
    // Keep the buffer locked until a later flip retires it.
    bo: Option<gbm::BufferObject<DrmFramebuffer>>,
    video: Option<Video>,
    owner: Option<PaneId>,
}

impl Frame {
    pub fn new(device: &Device, mut bo: gbm::BufferObject<DrmFramebuffer>) -> Result<Self> {
        // GBM can return the same buffer on later swaps. Attach the DRM
        // registration to the BO itself so destruction also removes the FB,
        // even if a new BO later gets the same numeric GEM handle.
        let fb = if let Some(cached) = bo.userdata()? {
            cached.handle()
        } else {
            let registration = DrmFramebuffer::from_bo(device, &bo)?;
            let handle = registration.handle();
            bo.set_userdata(registration)?;
            handle
        };
        Ok(Self {
            fb,
            bo: Some(bo),
            video: None,
            owner: None,
        })
    }

    pub fn direct(video: Video) -> Self {
        Self {
            fb: video.fb.handle(),
            bo: None,
            video: Some(video),
            owner: None,
        }
    }

    pub fn attach(&mut self, device: &Device, video: Video, owner: PaneId) -> Result<()> {
        self.set_terminal_format(device, video.region)?;
        self.video = Some(video);
        self.owner = Some(owner);
        Ok(())
    }

    fn set_terminal_format(&mut self, device: &Device, region: Region) -> Result<()> {
        if region.layout == Layout::Below {
            // The terminal surface is ARGB. Legacy primary scanout ignores
            // its alpha, so register a distinct view for the foreground.
            let bo = self
                .bo
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("missing foreground buffer"))?;
            self.fb = DrmFramebuffer::alpha_view(device, bo)?;
        }
        Ok(())
    }
}

struct Pending {
    frame: Frame,
    release: Option<OwnedFd>,
    crtc: crtc::Handle,
    deadline: Instant,
}

/// Synchronous modesets after a flip timeout, before flips are tried again.
const FLIP_RETRY_DELAY: Duration = Duration::from_secs(5);
/// Flip timeouts after which flips are given up for good.
const MAX_FLIP_TIMEOUTS: u32 = 3;

pub struct Scanout {
    current: Option<Frame>,
    atomic: Option<Atomic>,
    spare: Option<Video>,
    spare_since: Option<Instant>,
    // Transparency is a property of these exact pixels, independent of
    // their placement. Never remember an allocation or driver failure here.
    transparent: Option<(u64, u32)>,
    #[cfg(test)]
    upload_attempts: usize,
    retry: Option<(Region, Instant)>,
    stranded: Option<Frame>,
    pending: Option<Pending>,
    obsolete: bool,
    modeset: bool,
    safe: bool,
    legacy: bool,
    /// After a flip timeout, page flips resume at this time. Until then
    /// frames use modesets, and a late completion event can arrive and be
    /// discarded instead of acknowledging a newer flip.
    flips_resume_at: Option<Instant>,
    flip_timeouts: u32,
    bochs_retried: bool,
    repaint: bool,
    flipped_at: Option<Instant>,
}

impl Scanout {
    pub fn new() -> Self {
        Self {
            current: None,
            atomic: None,
            spare: None,
            spare_since: None,
            transparent: None,
            #[cfg(test)]
            upload_attempts: 0,
            retry: None,
            stranded: None,
            pending: None,
            obsolete: false,
            modeset: true,
            safe: false,
            legacy: false,
            flips_resume_at: None,
            flip_timeouts: 0,
            bochs_retried: false,
            repaint: false,
            flipped_at: None,
        }
    }

    /// fbcon may replace our buffer during VT handoff. Retire the old
    /// route if it still drives our connector or scans out a locked frame.
    fn can_retire(&self, device: &Device, config: &DisplayConfig) -> Result<bool> {
        if self.current.is_none() && self.stranded.is_none() { return Ok(false); }
        let fb = device.get_crtc(config.crtc_handle)?.framebuffer();
        if self.current.iter().chain(self.stranded.iter()).any(|frame| Some(frame.fb) == fb) {
            return Ok(true);
        }
        if !device.resource_handles()?.connectors().contains(&config.connector_handle) {
            return Ok(false);
        }
        let Some(encoder) = device.get_connector(config.connector_handle)?.current_encoder() else {
            return Ok(false);
        };
        Ok(device.get_encoder(encoder)?.crtc() == Some(config.crtc_handle))
    }

    // A pending flip still owns buffers, but it no longer proves that the
    // current connection can display the timing. Only switch() starts a new route.
    pub fn invalidate_route(&mut self) {
        self.obsolete = true;
    }

    pub fn normal_route(&self) -> bool {
        !self.obsolete && !self.safe && !self.recovering()
    }

    pub fn safe_mode(&self) -> bool {
        self.safe
    }

    pub fn showing_video(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| p.frame.video.is_some())
    }

    pub fn recovering(&self) -> bool {
        self.stranded.is_some()
    }

    pub fn take_repaint(&mut self) -> bool {
        std::mem::take(&mut self.repaint)
    }

    pub fn require_modeset(&mut self) {
        self.modeset = true;
    }

    pub fn reset(&mut self, device: &Device) {
        if let Some(atomic) = &mut self.atomic {
            if let Err(err) = atomic.restore(device) {
                warn!("Could not restore KMS properties: {err}");
            }
        }
        self.atomic = None;
        // Re-evaluate flip support on the next seat or connector.
        self.legacy = false;
        self.flip_timeouts = 0;
        self.flips_resume_at = None;
        self.spare = None;
        self.retry = None;
        self.require_modeset();
    }

    /// A synchronous disable retires even a pending flip on the old CRTC.
    /// On error retain every lock until the next successful modeset.
    #[cfg(test)]
    pub fn disable_output(&mut self, device: &Device, config: &DisplayConfig) -> Result<()> {
        self.reset(device);
        device.disable_crtc(config.crtc_handle)?;
        self.pending = None;
        self.stranded = None;
        self.current = None;
        discard_events(device);
        Ok(())
    }

    pub fn prepare(
        &mut self,
        device: &Device,
        config: &DisplayConfig,
        region: Region,
        image: &crate::terminal::TerminalImage,
    ) -> Option<Video> {
        let patch = self.spare.as_ref().filter(|v| v.region == region)
            .and_then(|v| image.upload_patches(v.source, true));
        self.prepare_pixels(device, config, region, image.current_frame_data(), patch, Some(image.scanout_key()))
    }

    fn prepare_pixels(
        &mut self,
        device: &Device,
        config: &DisplayConfig,
        region: Region,
        pixels: &[u8],
        patch: Option<crate::terminal::UploadPatches>,
        source: Option<(u64, u32)>,
    ) -> Option<Video> {
        if source.is_some() && self.transparent == source {
            return None;
        }
        if self.modeset
            || self.legacy
            || self.flips_resume_at.is_some()
            || self
                .retry
                .is_some_and(|(r, until)| r == region && Instant::now() < until)
            || !self.atomic.as_ref()?.accepts(region)
        {
            return None;
        }
        self.spare_since = None;
        let spare = self.spare.take().filter(|v| v.region == region);
        let fresh = spare.is_none();
        let result = (|| -> Result<_> {
            let mut video = match spare {
                Some(spare) => spare,
                None => Video::new(device, config, region)?,
            };
            // Only retire() makes a displayed buffer available. A looping
            // two-frame animation can alternate the same two BOs indefinitely.
            if source.is_some() && video.source == source {
                return Ok(Some(video));
            }
            // An alpha rejection may have overwritten part of the buffer.
            video.source = None;
            #[cfg(test)]
            { self.upload_attempts += 1; }
            if !video.upload(pixels, fresh, patch)? {
                self.transparent = source;
                self.spare = Some(video);
                self.spare_since = Some(Instant::now());
                return Ok(None);
            }
            video.source = source;
            Ok(Some(video))
        })();
        match result {
            Ok(frame) => frame,
            Err(err) => {
                log::debug!("KMS image buffer unavailable: {err}");
                self.reject(region);
                None
            }
        }
    }

    pub fn reject(&mut self, region: Region) {
        // An allocation failure, lost master or busy CRTC can be transient.
        // Only a failed atomic layout test can blacklist a region for the mode.
        self.retry = Some((region, Instant::now() + Duration::from_millis(100)));
        self.spare = None;
    }

    fn retire(&mut self) {
        let Some(next) = self.pending.take() else {
            return;
        };
        // Only after completion may the CPU overwrite a displayed image.
        // A terminal-only update already transferred its video to next.
        let retired = self.current.take().and_then(|f| f.video);
        // A transparent frame falls back to the terminal plane. Keep its
        // rejected allocation across that flip for the next animation frame.
        if let Some(video) = next.frame.video.as_ref() {
            self.spare = retired.or_else(|| self.spare.take())
                .filter(|v| v.region == video.region);
        }
        if self.spare.is_some() {
            self.spare_since.get_or_insert_with(Instant::now);
        } else {
            self.spare_since = None;
        }
        self.current = Some(next.frame);
    }

    pub fn release_idle_video(&mut self) {
        if self.spare_since.is_some_and(|at| at.elapsed() >= Duration::from_secs(2)) {
            self.spare = None;
            self.spare_since = None;
        }
    }

    /// When the last completed page flip reached the screen.
    pub fn take_flip(&mut self) -> Option<Instant> {
        self.flipped_at.take()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|p| p.deadline)
    }

    pub fn can_reuse_terminal(&self, owner: PaneId, region: Region) -> bool {
        !self.modeset
            && !self.legacy
            && self.flips_resume_at.is_none()
            && self.pending.is_none()
            && self.atomic.is_some()
            && self.current.as_ref().is_some_and(|f| {
                f.bo.is_some()
                    && f.owner == Some(owner)
                    && f.video.as_ref().is_some_and(|v| v.region == region)
            })
    }

    pub fn can_reuse_video(&self, owner: PaneId, region: Region, source: (u64, u32)) -> bool {
        self.can_reuse_terminal(owner, region)
            && !self
                .retry
                .is_some_and(|(r, until)| r == region && Instant::now() < until)
            && self
                .current
                .as_ref()
                .and_then(|f| f.video.as_ref())
                .and_then(|v| v.source)
                == Some(source)
    }

    pub fn update_terminal(
        &mut self,
        device: &Device,
        config: &DisplayConfig,
        mut frame: Frame,
        owner: PaneId,
        region: Region,
        source: (u64, u32),
    ) -> Result<()> {
        anyhow::ensure!(
            self.can_reuse_video(owner, region, source),
            "video plane changed"
        );
        frame.set_terminal_format(device, region)?;
        let release = self.atomic.as_ref().unwrap().update_terminal(
            device,
            region,
            frame.fb,
            || frame.bo.as_ref().and_then(read_fence),
        )?;
        // The previous frame must retain ownership on commit failure.
        frame.video = self.current.as_mut().unwrap().video.take();
        frame.owner = Some(owner);
        self.pending = Some(Pending {
            frame,
            release,
            crtc: config.crtc_handle,
            deadline: Instant::now() + Duration::from_secs(1),
        });
        Ok(())
    }

    pub fn update_video(
        &mut self,
        device: &Device,
        config: &DisplayConfig,
        video: Video,
        owner: PaneId,
    ) -> Result<()> {
        anyhow::ensure!(
            self.can_reuse_terminal(owner, video.region),
            "terminal plane changed"
        );
        let release =
            self.atomic
                .as_ref()
                .unwrap()
                .update_video(device, video.region, video.fb.handle())?;
        // Transfer the lock only after acceptance. Both the displayed and
        // pending frames reference this BO. The pending frame keeps it
        // alive even if the event is lost and a modeset becomes necessary.
        let current = self.current.as_mut().unwrap();
        let frame = Frame {
            fb: current.fb,
            bo: current.bo.take(),
            owner: current.owner,
            video: Some(video),
        };
        self.pending = Some(Pending {
            frame,
            release,
            crtc: config.crtc_handle,
            deadline: Instant::now() + Duration::from_secs(1),
        });
        Ok(())
    }

    pub fn switch(
        &mut self,
        device: &Device,
        previous: Option<&DisplayConfig>,
        next: &DisplayConfig,
        frame: Frame,
        safe: bool,
    ) -> Result<()> {
        anyhow::ensure!(self.pending.is_none(), "Page flip pending");
        let previous = match previous {
            Some(old) if old.crtc_handle != next.crtc_handle && !self.can_retire(device, old)? => None,
            _ => previous,
        };
        let repaint = super::atomic::modeset(device, previous, next, frame.fb)?;
        // The blocking commit retired all old planes. Restoring the previous
        // overlay here could accidentally modify the new output.
        *self = Self::new();
        self.repaint = repaint;
        discard_events(device);
        self.current = Some(frame);
        self.modeset = false;
        // Keep ordinary page flips even when optional atomic planes are disabled.
        self.safe = safe;
        if !safe {
            self.atomic = Atomic::discover(device, next);
        }
        Ok(())
    }

    /// Called only when there is room to submit another frame.
    pub fn present(&mut self, device: &Device, config: &DisplayConfig, frame: Frame) -> Result<()> {
        debug_assert!(self.pending.is_none());
        if self.flips_resume_at.is_some_and(|at| Instant::now() >= at) {
            self.flips_resume_at = None;
            discard_events(device);
        }
        if !self.modeset && !self.legacy && self.flips_resume_at.is_none() {
            let layer = frame.video.as_ref().map(|v| (v.region, v.fb.handle()));
            if let Some(atomic) = self
                .atomic
                .as_mut()
                .filter(|a| layer.is_some() || a.needed())
            {
                match atomic.submit(device, config, frame.fb, layer, || {
                    frame.bo.as_ref().and_then(read_fence)
                }) {
                    Ok(release) => {
                        self.pending = Some(Pending {
                            frame,
                            release,
                            crtc: config.crtc_handle,
                            deadline: Instant::now() + Duration::from_secs(1),
                        });
                        return Ok(());
                    }
                    // The GL surface omits the promoted image. Leave the old
                    // frame visible and ask the caller for full composition.
                    Err(e) if layer.is_some() || e.raw_os_error() == Some(libc::EBUSY) => return Err(e.into()),
                    Err(e) => {
                        warn!("Atomic presentation unavailable ({e}), restoring page flips");
                        atomic.restore(device)?;
                        self.atomic = None;
                    }
                }
            }
            anyhow::ensure!(layer.is_none(), "image plane no longer available");
            match device.page_flip(config.crtc_handle, frame.fb, PageFlipFlags::EVENT, None) {
                Ok(()) => {
                    self.pending = Some(Pending {
                        frame,
                        release: None,
                        crtc: config.crtc_handle,
                        deadline: Instant::now() + Duration::from_secs(1),
                    });
                    return Ok(());
                }
                Err(e)
                    if matches!(
                        e.raw_os_error(),
                        Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP | libc::ENOTTY)
                    ) =>
                {
                    warn!("DRM page flips unavailable ({e}), using synchronous modesets");
                    self.legacy = true;
                }
                // The flip given up on is still queued in the kernel: keep
                // showing frames with modesets and try flips again later.
                Err(e) if e.raw_os_error() == Some(libc::EBUSY) => {
                    warn!("DRM page flip still busy after a timeout, keeping modesets");
                    self.flip_timed_out();
                }
                // One attempt per route. If two buffers really cannot fit,
                // let normal display recovery select a smaller mode.
                Err(e) if e.raw_os_error() == Some(libc::ENOMEM) && !self.bochs_retried => {
                    self.bochs_retried = true;
                    super::display::retry_bochs_scanout(device, config, frame.fb, e)?;
                    self.current = Some(frame);
                    // Bochs can clear visible VRAM when re-enabling the mode.
                    self.repaint = true;
                    return Ok(());
                }
                Err(e) => return Err(e.into()),
            }
        }
        anyhow::ensure!(
            frame.video.is_none(),
            "image plane requires atomic presentation"
        );
        if let Some(atomic) = self.atomic.as_mut() {
            atomic.restore(device)?;
        }
        set_crtc(device, config, frame.fb)?;
        self.stranded = None;
        if self.modeset {
            // Synchronous modeset has completed and no flip is pending here.
            // Events queued before the VT or connector change cannot retire
            // a new buffer, even when the same CRTC is reused.
            discard_events(device);
            super::atomic::reset_output_color(device, config);
            if !self.safe {
                self.atomic = Atomic::discover(device, config);
            }
        }
        self.spare = None;
        self.retry = None;
        self.current = Some(frame);
        self.modeset = false;
        Ok(())
    }

    /// Poll before reading: the DRM fd may be blocking. Keep processing input and
    /// PTYs between submission and completion, without locking a third GBM buffer.
    pub fn dispatch(
        &mut self,
        device: &Device,
        config: &DisplayConfig,
        focused: impl FnOnce() -> bool,
    ) {
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        let mut pfd = libc::pollfd {
            fd: device.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` is a valid pollfd for the duration of the call, nfds is 1.
        for _ in 0..16 {
            if unsafe { libc::poll(&mut pfd, 1, 0) } <= 0 || pfd.revents & libc::POLLIN == 0 { break; }
            if let Ok(mut events) = device.receive_events() {
                if let Some(flip) = events.find_map(|event| match event {
                    Event::PageFlip(ev) if ev.crtc == pending.crtc => Some(ev),
                    _ => None,
                }) {
                    crate::latency::drm_flip(flip.frame, flip.duration);
                    // The kernel stamps the refresh itself, on the clock Instant
                    // uses. The event can arrive slightly before that time.
                    let now = (Instant::now(), crate::latency::monotonic_usec());
                    self.flipped_at = now.1.and_then(|usec| {
                        let usec = Duration::from_micros(usec);
                        let limit = Duration::from_millis(100);
                        match flip.duration.checked_sub(usec) {
                            Some(ahead) => Some(now.0 + ahead.min(limit)),
                            None => now.0.checked_sub((usec - flip.duration).min(limit)),
                        }
                    });
                    self.retire();
                    // Only consecutive timeouts give flips up for good.
                    self.flip_timeouts = 0;
                    return;
                }
            }
        }

        if Instant::now() >= pending.deadline {
            pending.deadline = Instant::now() + Duration::from_secs(1);
            if !focused() {
                return;
            }
            if !self.legacy && self.flips_resume_at.is_none() {
                warn!("DRM page flip completion timed out, recovering with a modeset");
            }
            // An explicit release fence is independent confirmation of
            // completion when the vblank event was lost. Keep late events
            // quarantined just as for a modeset recovery.
            let completed = pending.release.as_ref().is_some_and(|f| {
                let mut poll = libc::pollfd {
                    fd: f.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: the release fd and pollfd live for the duration of poll.
                unsafe { libc::poll(&mut poll, 1, 0) == 1 && poll.revents & libc::POLLIN != 0 }
            });
            // A late event cannot acknowledge a different buffer while we stop
            // queueing flips. Keep both buffers alive if recovery itself fails.
            self.flip_timed_out();
            if completed {
                self.retire();
                return;
            }
            let Some(pending) = &self.pending else { return };
            if self.obsolete || pending.frame.video.is_some() {
                // A single legacy modeset cannot reproduce a multi-plane
                // frame. Keep buffers locked until the next full modeset.
                self.modeset = true;
                self.stranded = self.pending.take().map(|p| p.frame);
                return;
            }
            if set_crtc(device, config, pending.frame.fb).is_ok() {
                self.retire();
                // A timeout may retire a pre-reset flip. Keep any outstanding
                // modeset request so present() rediscovers atomic planes.
            } else {
                // A disconnected CRTC may never complete this flip. Preserve
                // its BO and let the next blocking commit retire both frames.
                self.modeset = true;
                self.stranded = self.pending.take().map(|p| p.frame);
            }
        }
    }

    /// Stop queueing flips for a while, or for good after repeated timeouts.
    fn flip_timed_out(&mut self) {
        self.flip_timeouts += 1;
        if self.flip_timeouts >= MAX_FLIP_TIMEOUTS {
            if !self.legacy {
                warn!("DRM page flips keep timing out, using synchronous modesets");
            }
            self.legacy = true;
        } else {
            self.flips_resume_at = Some(Instant::now() + FLIP_RETRY_DELAY);
        }
    }
}

/// Drop queued DRM events (a late completion of a flip given up on).
///
/// The kernel sends a flip's event before it accepts the next flip on the
/// CRTC (until then `page_flip` fails with EBUSY), so a flip that completed
/// during the retry delay has its event queued by now. Only a completion
/// landing between this drain and the next `page_flip` could still be taken
/// for the new flip; drm-rs fixes `user_data` to the CRTC id, so events
/// cannot be told apart more precisely.
fn discard_events(device: &Device) {
    let mut pfd = libc::pollfd {
        fd: device.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `pfd` is a valid pollfd for the duration of the call, nfds is 1.
    while unsafe { libc::poll(&mut pfd, 1, 0) } > 0 && pfd.revents & libc::POLLIN != 0 {
        match device.receive_events() {
            Ok(events) => events.for_each(drop),
            Err(_) => break,
        }
    }
}

#[test]
#[ignore = "requires the disposable QEMU VKMS device"]
fn vkms_video_reuse() -> Result<()> {
    use drm::Device as _;
    let device = Device::open("/dev/dri/card1")?;
    assert_eq!(device.get_driver()?.name(), "vkms");
    let config = DisplayConfig::auto_detect(&device)?;
    let gbm = crate::gpu::GbmDevice::new(device.dup_fd()?)?;
    use glow::HasContext;
    let gbm_surface = crate::gpu::GbmSurface::new(gbm.device(), config.width, config.height)?;
    let egl = crate::gpu::EglContext::new(gbm.device(), gbm_surface.surface())?;
    let renderer = crate::gpu::GlRenderer::new(&egl)?;
    let gl = renderer.gl();
    // The benchmark uses a solid terminal surface so redraw includes
    // the clear, optional cutout, EGL swap, GBM lock and KMS submission.
    let surface = |below: Option<Region>| -> Result<Frame> {
        // SAFETY: the EGL window is current for the duration of the test.
        unsafe {
            gl.clear_color(0.2, 0.4, 0.6, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
        if let Some(region) = below {
            super::video::cutout(gl, region, config.height);
        }
        egl.swap_buffers()?;
        Frame::new(&device, gbm_surface.lock_front_buffer()?)
    };
    let finish = |scanout: &mut Scanout| {
        let end = Instant::now() + Duration::from_secs(2);
        while scanout.pending.is_some() {
            assert!(Instant::now() < end);
            scanout.dispatch(&device, &config, || true);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(scanout.flip_timeouts, 0);
    };
    let owner = PaneId(1);
    let mut scanout = Scanout::new();
    scanout.switch(&device, None, &config, surface(None)?, true)?;
    scanout.flip_timed_out();
    scanout.require_modeset();
    scanout.present(&device, &config, surface(None)?)?;
    assert!(scanout.atomic.is_none(), "timeout recovery left safe mode");
    scanout.switch(&device, Some(&config), &config, surface(None)?, false)?;
    assert!(scanout.atomic.is_some());
    // Invalid source rectangles must fail TEST_ONLY without retiring the good FB.
    let good = scanout.current.as_ref().unwrap().fb;
    let mut bad = config.clone();
    bad.width += 128;
    assert!(scanout.switch(&device, Some(&config), &bad, surface(None)?, false).is_err());
    assert_eq!(scanout.current.as_ref().unwrap().fb, good);
    assert_eq!(device.get_crtc(config.crtc_handle)?.framebuffer(), Some(good));
    // Simulate a queued completion from the previous VT on the same CRTC.
    let fb = scanout.current.as_ref().unwrap().fb;
    device.page_flip(config.crtc_handle, fb, PageFlipFlags::EVENT, None)?;
    let mut poll = libc::pollfd { fd: device.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one pollfd backed by the open VKMS device.
    assert_eq!(unsafe { libc::poll(&mut poll, 1, 1000) }, 1);
    scanout.legacy = true;
    scanout.reset(&device);
    assert!(scanout.modeset && !scanout.legacy && scanout.atomic.is_none());
    scanout.present(&device, &config, surface(None)?)?;
    assert!(scanout.atomic.is_some());
    // SAFETY: the device is still open, and no new flip has been queued.
    assert_eq!(unsafe { libc::poll(&mut poll, 1, 0) }, 0);
    scanout.disable_output(&device, &config)?;
    assert!(device.get_crtc(config.crtc_handle)?.framebuffer().is_none());
    scanout.present(&device, &config, surface(None)?)?;
    let mut pixels = vec![255; (config.width - 64) as usize * (config.height - 64) as usize * 4];
    for layout in [Layout::Above, Layout::Below] {
        let region = Region {
            layout,
            x: 32,
            y: 32,
            width: config.width - 64,
            height: config.height - 64,
        };
        let hole = (layout == Layout::Below).then_some(region);
        assert!(!scanout.can_reuse_terminal(owner, region));
        let mut frame = surface(hole)?;
        frame.attach(
            &device,
            scanout.prepare_pixels(&device, &config, region, &pixels, None, None).unwrap(),
            owner,
        )?;
        scanout.present(&device, &config, frame)?;
        finish(&mut scanout);
        assert!(!scanout.can_reuse_terminal(PaneId(2), region));
        assert!(!scanout.can_reuse_terminal(owner, Region { x: 1, ..region }));
        let mut samples = [Vec::new(), Vec::new()];
        for reuse in [false, true, true, false] {
            for _ in 0..8 {
                assert!(scanout.can_reuse_terminal(owner, region));
                let old = scanout.current.as_ref().unwrap().fb;
                pixels[0] ^= 255;
                let next = scanout.prepare_pixels(&device, &config, region, &pixels, None, None).unwrap();
                let image = next.fb.handle();
                // Exclude common video preparation and vblank wait.
                let start = Instant::now();
                if reuse {
                    scanout.update_video(&device, &config, next, owner)?;
                } else {
                    let mut redraw = surface(hole)?;
                    redraw.attach(&device, next, owner)?;
                    scanout.present(&device, &config, redraw)?;
                }
                samples[reuse as usize].push(start.elapsed().as_micros());
                assert!(!scanout.can_reuse_terminal(owner, region));
                finish(&mut scanout);
                let displayed = scanout.current.as_ref().unwrap();
                assert!(displayed.bo.is_some());
                assert_eq!(displayed.fb == old, reuse);
                let ids: Vec<_> = device
                    .plane_handles()?
                    .into_iter()
                    .filter_map(|plane| device.get_plane(plane).unwrap().framebuffer())
                    .collect();
                assert!(ids.contains(&displayed.fb) && ids.contains(&image));
            }
        }
        let median = samples.map(|mut times| {
            times.sort_unstable();
            (times[7] + times[8]) as f64 / 2.0
        });
        eprintln!(
            "KMS {layout:?} {}x{} median us: redraw {}, reuse {}",
            config.width, config.height, median[0], median[1]
        );
        // Include upload for the text-only comparison. Both sides render
        // and lock the same foreground before the timer starts.
        let key = (5, 0);
        let mut samples = [Vec::new(), Vec::new()];
        for reuse in [false, true, true, false] {
            for _ in 0..8 {
                let mut redraw = surface(hole)?;
                let image = scanout
                    .current
                    .as_ref()
                    .unwrap()
                    .video
                    .as_ref()
                    .unwrap()
                    .fb
                    .handle();
                let start = Instant::now();
                if reuse {
                    scanout.update_terminal(&device, &config, redraw, owner, region, key)?;
                } else {
                    let mut video = scanout.prepare_pixels(&device, &config, region, &pixels, None, None).unwrap();
                    video.source = Some(key);
                    redraw.attach(&device, video, owner)?;
                    scanout.present(&device, &config, redraw)?;
                }
                samples[reuse as usize].push(start.elapsed().as_micros());
                finish(&mut scanout);
                assert!(scanout.can_reuse_video(owner, region, key));
                assert!(!scanout.can_reuse_video(owner, region, (5, 1)));
                assert!(!scanout.can_reuse_video(owner, region, (6, 0)));
                assert_eq!(
                    image
                        == scanout
                            .current
                            .as_ref()
                            .unwrap()
                            .video
                            .as_ref()
                            .unwrap()
                            .fb
                            .handle(),
                    reuse
                );
                assert!(scanout.spare.is_some());
            }
        }
        let median = samples.map(|mut times| {
            times.sort_unstable();
            (times[7] + times[8]) as f64 / 2.0
        });
        eprintln!(
            "KMS {layout:?} text-only median us: upload {}, reuse {}",
            median[0], median[1]
        );
        // Alternate two distinct frames through real page flips. Compare
        // forcing an upload with using the last retired buffer, excluding vblank.
        let revision = if layout == Layout::Above { 10 } else { 11 };
        let mut samples = [Vec::new(), Vec::new()];
        for reuse in [false, true, true, false] {
            for n in 0..8 {
                let frame = n % 2;
                pixels[0] = frame as u8;
                let source = Some((revision, frame));
                if !reuse { scanout.spare.as_mut().unwrap().source = None; }
                let attempts = scanout.upload_attempts;
                let start = Instant::now();
                let next = scanout.prepare_pixels(&device, &config, region, &pixels, None, source).unwrap();
                samples[reuse as usize].push(start.elapsed().as_nanos());
                assert_eq!(scanout.upload_attempts - attempts, usize::from(!reuse));
                let handle = next.fb.handle();
                scanout.update_video(&device, &config, next, owner)?;
                finish(&mut scanout);
                let current = scanout.current.as_ref().unwrap().video.as_ref().unwrap();
                assert_eq!(current.fb.handle(), handle);
                assert_eq!(current.source, source);
                assert_ne!(scanout.spare.as_ref().unwrap().fb.handle(), handle);
            }
        }
        let median = samples.map(|mut times| {
            times.sort_unstable();
            (times[7] + times[8]) as f64 / 2000.0
        });
        eprintln!("KMS {layout:?} alternating preparation median us: upload {}, reuse {}", median[0], median[1]);

        // Reject alpha at the last pixel after overwriting most of the
        // retired buffer. Neither the old key nor a partial upload is valid.
        let old = scanout.spare.as_ref().unwrap().source.unwrap();
        let attempts = scanout.upload_attempts;
        *pixels.last_mut().unwrap() = 0;
        for _ in 0..8 {
            assert!(scanout.prepare_pixels(&device, &config, region, &pixels, None, Some((revision, 2))).is_none());
        }
        assert_eq!(scanout.upload_attempts - attempts, 1);
        assert!(scanout.spare.as_ref().unwrap().source.is_none());
        *pixels.last_mut().unwrap() = 255;
        pixels[0] = old.1 as u8;
        let next = scanout.prepare_pixels(&device, &config, region, &pixels, None, Some(old)).unwrap();
        assert_eq!(scanout.upload_attempts - attempts, 2);
        assert_eq!(next.source, Some(old));
        // Compare the same retired allocation including DMA synchronization
        // and dirty notification. Opposite corners span the entire buffer.
        let mut next = next;
        let first = [0, 0, 64, 40];
        let last = [region.width - 64, region.height - 40, 64, 40];
        for second in [None, Some(last)] {
            let mut samples = [Vec::new(), Vec::new()];
            for partial in [false, true, true, false] {
                let patch = partial.then_some((first, second));
                for _ in 0..8 {
                    pixels[0] ^= 255;
                    if second.is_some() {
                        let end = pixels.len() - 4;
                        pixels[end] ^= 255;
                    }
                    let start = Instant::now();
                    assert!(next.upload(&pixels, false, patch)?);
                    samples[partial as usize].push(start.elapsed().as_nanos());
                }
            }
            let median = samples.map(|mut times| {
                times.sort_unstable();
                (times[7] + times[8]) as f64 / 2000.0
            });
            let label = if second.is_some() { "corners" } else { "patch" };
            eprintln!("KMS {layout:?} {label} median us: full {}, partial {}", median[0], median[1]);
        }
        let handle = next.fb.handle();
        next.source = None;
        scanout.spare = Some(next);
        scanout.present(&device, &config, surface(None)?)?;
        finish(&mut scanout);
        assert_eq!(scanout.spare.as_ref().unwrap().fb.handle(), handle);
        scanout.spare_since = Some(Instant::now() - Duration::from_secs(3));
        scanout.release_idle_video();
        assert!(scanout.spare.is_none());
        scanout.reject(region);
        assert!(!scanout.can_reuse_video(owner, region, key));
    }
    scanout.present(&device, &config, surface(None)?)?;
    finish(&mut scanout);
    assert!(scanout.current.as_ref().unwrap().video.is_none());
    scanout.reset(&device);
    Ok(())
}

#[test]
fn late_flip_does_not_validate_a_replaced_output() {
    let handle = std::num::NonZeroU32::new(1).unwrap();
    let mut scanout = Scanout::new();
    scanout.pending = Some(Pending {
        frame: Frame { fb: handle.into(), bo: None, video: None, owner: None },
        release: None,
        crtc: handle.into(),
        deadline: Instant::now(),
    });
    assert!(scanout.normal_route());
    scanout.invalidate_route();
    assert!(scanout.deadline().is_some());
    scanout.retire();
    assert!(scanout.deadline().is_none());
    assert!(!scanout.normal_route());
}
