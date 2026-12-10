//! Ownership of the displayed framebuffer and the one queued for the next vblank.

use std::time::{Duration, Instant};

use anyhow::Result;
use drm::control::{crtc, Device as _, Event, PageFlipFlags};
use log::warn;

use super::{set_crtc, Device, DisplayConfig, DrmFramebuffer};

pub struct Frame {
    // Fields drop in declaration order: remove the FB before returning its BO to GBM.
    fb: DrmFramebuffer,
    _bo: gbm::BufferObject<std::fs::File>,
}

impl Frame {
    pub fn new(device: &Device, bo: gbm::BufferObject<std::fs::File>) -> Result<Self> {
        Ok(Self {
            fb: DrmFramebuffer::from_bo(device, &bo)?,
            _bo: bo,
        })
    }
}

struct Pending {
    frame: Frame,
    crtc: crtc::Handle,
    deadline: Instant,
}

/// Synchronous modesets after a flip timeout, before flips are tried again.
const FLIP_RETRY_DELAY: Duration = Duration::from_secs(5);
/// Flip timeouts after which flips are given up for good.
const MAX_FLIP_TIMEOUTS: u32 = 3;

pub struct Scanout {
    current: Option<Frame>,
    pending: Option<Pending>,
    modeset: bool,
    legacy: bool,
    /// After a flip timeout, page flips resume at this time. Until then
    /// frames use modesets, and a late completion event can arrive and be
    /// discarded instead of acknowledging a newer flip.
    flips_resume_at: Option<Instant>,
    flip_timeouts: u32,
}

impl Scanout {
    pub fn new() -> Self {
        Self {
            current: None,
            pending: None,
            modeset: true,
            legacy: false,
            flips_resume_at: None,
            flip_timeouts: 0,
        }
    }

    pub fn require_modeset(&mut self) {
        self.modeset = true;
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|p| p.deadline)
    }

    /// Called only when there is room to submit another frame.
    pub fn present(&mut self, device: &Device, config: &DisplayConfig, frame: Frame) -> Result<()> {
        debug_assert!(self.pending.is_none());
        if self.flips_resume_at.is_some_and(|at| Instant::now() >= at) {
            self.flips_resume_at = None;
            discard_events(device);
        }
        if !self.modeset && !self.legacy && self.flips_resume_at.is_none() {
            match device.page_flip(
                config.crtc_handle,
                frame.fb.handle(),
                PageFlipFlags::EVENT,
                None,
            ) {
                Ok(()) => {
                    self.pending = Some(Pending {
                        frame,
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
                Err(e) => return Err(e.into()),
            }
        }
        set_crtc(device, config, &frame.fb)?;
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
        if unsafe { libc::poll(&mut pfd, 1, 0) } > 0 && pfd.revents & libc::POLLIN != 0 {
            if let Ok(mut events) = device.receive_events() {
                if events
                    .any(|event| matches!(event, Event::PageFlip(ev) if ev.crtc == pending.crtc))
                {
                    self.current = self.pending.take().map(|p| p.frame);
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
            // A late event cannot acknowledge a different buffer while we stop
            // queueing flips. Keep both buffers alive if recovery itself fails.
            self.flip_timed_out();
            let Some(pending) = &self.pending else { return };
            if set_crtc(device, config, &pending.frame.fb).is_ok() {
                self.current = self.pending.take().map(|p| p.frame);
                self.modeset = false;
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
    let mut pfd = libc::pollfd { fd: device.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: `pfd` is a valid pollfd for the duration of the call, nfds is 1.
    while unsafe { libc::poll(&mut pfd, 1, 0) } > 0 && pfd.revents & libc::POLLIN != 0 {
        match device.receive_events() {
            Ok(events) => events.for_each(drop),
            Err(_) => break,
        }
    }
}
