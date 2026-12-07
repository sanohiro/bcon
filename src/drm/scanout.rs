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

pub struct Scanout {
    current: Option<Frame>,
    pending: Option<Pending>,
    modeset: bool,
    legacy: bool,
}

impl Scanout {
    pub fn new() -> Self {
        Self {
            current: None,
            pending: None,
            modeset: true,
            legacy: false,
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
        if !self.modeset && !self.legacy {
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
        if unsafe { libc::poll(&mut pfd, 1, 0) } > 0 && pfd.revents & libc::POLLIN != 0 {
            if let Ok(mut events) = device.receive_events() {
                if events
                    .any(|event| matches!(event, Event::PageFlip(ev) if ev.crtc == pending.crtc))
                {
                    self.current = self.pending.take().map(|p| p.frame);
                    return;
                }
            }
        }

        if Instant::now() >= pending.deadline {
            pending.deadline = Instant::now() + Duration::from_secs(1);
            if !focused() {
                return;
            }
            if !self.legacy {
                warn!("DRM page flip completion timed out, recovering with a modeset");
            }
            // A late event cannot acknowledge a different buffer once we stop
            // queueing flips. Keep both buffers alive if recovery itself fails.
            self.legacy = true;
            if set_crtc(device, config, &pending.frame.fb).is_ok() {
                self.current = self.pending.take().map(|p| p.frame);
                self.modeset = false;
            }
        }
    }
}
