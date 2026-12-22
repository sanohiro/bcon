//! DRM hardware cursor support
//!
//! Uses the DRM cursor plane for zero-latency mouse cursor rendering.
//! The display controller composites the cursor at scanout time,
//! independent of the main framebuffer rendering pipeline.

#![allow(dead_code)]

use drm::control::crtc;
use drm::Device as DrmDevice;
use std::os::fd::AsRawFd;
use log::{info, warn};
use super::device::Device;

// ============================================================================
// DRM ioctl constants
// ============================================================================

const DRM_IOCTL_MODE_CURSOR: libc::c_ulong =
    nix::request_code_readwrite!(0x64, 0xA3, std::mem::size_of::<DrmModeCursor>())
        as libc::c_ulong;

const DRM_IOCTL_MODE_CURSOR2: libc::c_ulong =
    nix::request_code_readwrite!(0x64, 0xBB, std::mem::size_of::<DrmModeCursor2>())
        as libc::c_ulong;

const DRM_IOCTL_MODE_CREATE_DUMB: libc::c_ulong =
    nix::request_code_readwrite!(0x64, 0xB2, std::mem::size_of::<DrmModeCreateDumb>())
        as libc::c_ulong;

const DRM_IOCTL_MODE_MAP_DUMB: libc::c_ulong =
    nix::request_code_readwrite!(0x64, 0xB3, std::mem::size_of::<DrmModeMapDumb>())
        as libc::c_ulong;

const DRM_IOCTL_MODE_DESTROY_DUMB: libc::c_ulong =
    nix::request_code_readwrite!(0x64, 0xB4, std::mem::size_of::<DrmModeDestroyDumb>())
        as libc::c_ulong;

const DRM_MODE_CURSOR_BO: u32 = 0x01;
const DRM_MODE_CURSOR_MOVE: u32 = 0x02;

// ============================================================================
// DRM ioctl structs
// ============================================================================

#[repr(C)]
struct DrmModeCursor {
    flags: u32,
    crtc_id: u32,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    handle: u32,
}

#[repr(C)]
struct DrmModeCursor2 {
    flags: u32,
    crtc_id: u32,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    handle: u32,
    hot_x: i32,
    hot_y: i32,
}

#[repr(C)]
struct DrmModeCreateDumb {
    height: u32,
    width: u32,
    bpp: u32,
    flags: u32,
    handle: u32,
    pitch: u32,
    size: u64,
}

#[repr(C)]
struct DrmModeMapDumb {
    handle: u32,
    pad: u32,
    offset: u64,
}

#[repr(C)]
struct DrmModeDestroyDumb {
    handle: u32,
}

/// Default cursor size (most DRM drivers support 64x64)
const DEFAULT_CURSOR_SIZE: u32 = 64;

// ============================================================================
// HardwareCursor
// ============================================================================

/// Hardware cursor using DRM cursor plane.
///
/// The display controller composites this over the framebuffer at scanout,
/// so cursor movement is independent of the GPU rendering pipeline.
pub struct HardwareCursor {
    pub shape: PointerShape,
    // Immutable cursor images belong to this DRM file and mode. Only
    // allocate a shape when an application first requests it.
    handles: [Option<u32>; PointerShape::ALL.len()],
    size: u32,
    device_fd: std::fs::File,
    crtc_id: u32,
    /// Hotspot offset (center of crosshair cursor)
    hotspot: i32,
    rotation: u32,
}

use crate::terminal::pointer_shape::PointerShape;

impl HardwareCursor {
    /// Create a hardware cursor with a crosshair image.
    ///
    /// Returns `None` if the driver doesn't support hardware cursors.
    pub fn new(device: &Device, crtc_handle: crtc::Handle, rotation: u32) -> Option<Self> {
        // Query cursor size from driver (fallback to 64x64)
        let size = [drm::DriverCapability::CursorWidth, drm::DriverCapability::CursorHeight]
            .into_iter().map(|cap| device.get_driver_capability(cap).ok()
                .and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0).unwrap_or(DEFAULT_CURSOR_SIZE))
            .min().unwrap_or(DEFAULT_CURSOR_SIZE).min(256);

        let device_fd = device.dup_fd().ok()?;
        let mut cursor = Self {
            shape: PointerShape::default(),
            handles: [None; PointerShape::ALL.len()],
            size,
            device_fd,
            crtc_id: crtc_handle.into(),
            hotspot: (size / 2) as i32,
            rotation,
        };
        if !cursor.set_shape(cursor.shape) { return None; }
        info!("Hardware cursor enabled ({}x{}, hotspot={})", size, size, cursor.hotspot);
        Some(cursor)
    }

    /// Replacing just the BO preserves the hotspot and current position.
    pub fn set_shape(&mut self, shape: PointerShape) -> bool {
        if self.handles[shape as usize].is_none() {
            let Some(handle) = self.allocate(shape) else { return false };
            self.handles[shape as usize] = Some(handle);
        }
        self.shape = shape;
        if self.show() { return true; }
        warn!("Failed to set hardware cursor: {}", std::io::Error::last_os_error());
        false
    }

    fn allocate(&self, shape: PointerShape) -> Option<u32> {
        let fd = self.device_fd.as_raw_fd();
        let size = self.size;
        // Create dumb buffer for cursor (ARGB8888)
        let mut create = DrmModeCreateDumb {
            height: size,
            width: size,
            bpp: 32,
            flags: 0,
            handle: 0,
            pitch: 0,
            size: 0,
        };

        if unsafe { libc::ioctl(fd, DRM_IOCTL_MODE_CREATE_DUMB, &mut create as *mut _) } < 0 {
            warn!(
                "Failed to create cursor dumb buffer: {}",
                std::io::Error::last_os_error()
            );
            return None;
        }

        // CURSOR2 has no pitch field. Use the software cursor if the
        // driver's allocation cannot be addressed as packed ARGB8888.
        let stride = (create.pitch / 4) as usize;
        if create.pitch % 4 != 0 || stride != size as usize
            || u64::from(create.pitch) * u64::from(size) > create.size
            || create.size > isize::MAX as u64
        {
            warn!("Invalid cursor buffer pitch or size");
            destroy_dumb(fd, create.handle);
            return None;
        }

        // Map the buffer to write pixel data
        let mut map = DrmModeMapDumb {
            handle: create.handle,
            pad: 0,
            offset: 0,
        };

        if unsafe { libc::ioctl(fd, DRM_IOCTL_MODE_MAP_DUMB, &mut map as *mut _) } < 0 {
            warn!(
                "Failed to map cursor buffer: {}",
                std::io::Error::last_os_error()
            );
            destroy_dumb(fd, create.handle);
            return None;
        }

        let Ok(offset) = libc::off_t::try_from(map.offset) else {
            destroy_dumb(fd, create.handle);
            return None;
        };
        // mmap the buffer
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                create.size as usize,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                offset,
            )
        };

        if ptr == libc::MAP_FAILED {
            warn!(
                "Failed to mmap cursor buffer: {}",
                std::io::Error::last_os_error()
            );
            destroy_dumb(fd, create.handle);
            return None;
        }

        // SAFETY: mmap provides aligned writable storage. The pitch and
        // mapping size checked above cover all rows, including padding.
        let pixels =
            unsafe { std::slice::from_raw_parts_mut(ptr as *mut u32, stride * size as usize) };
        render_shape(pixels, size, stride, shape, self.rotation);

        // Unmap (data is already in the dumb buffer)
        unsafe {
            libc::munmap(ptr, create.size as usize);
        }

        log::debug!("Allocated cursor shape {shape:?}");
        Some(create.handle)
    }

    /// A driver can lose its cursor plane after a successful installation.
    /// Drop the old buffer before the next frame paints a software cursor.
    pub fn position(cursor: &mut Option<Self>, (x, y): (f64, f64), restore: bool) -> bool {
        let Some(hw) = cursor else { return false };
        if (!restore || hw.show()) && hw.move_to(x, y) { return true; }
        warn!("Hardware cursor update failed, using software cursor: {}", std::io::Error::last_os_error());
        *cursor = None;
        false
    }

    /// Move cursor to screen position.
    ///
    /// Called directly from the input handler — no frame render needed.
    /// The display controller updates the cursor position at scanout.
    #[inline]
    fn move_to(&self, x: f64, y: f64) -> bool {
        // Subtract hotspot so the crosshair center aligns with (x, y).
        // DRM cursor ioctl positions the image's top-left corner, not the hotspot.
        let mut cursor = DrmModeCursor {
            flags: DRM_MODE_CURSOR_MOVE,
            crtc_id: self.crtc_id,
            x: x.round() as i32 - self.hotspot,
            y: y.round() as i32 - self.hotspot,
            width: 0,
            height: 0,
            handle: 0,
        };
        unsafe {
            libc::ioctl(
                self.device_fd.as_raw_fd(),
                DRM_IOCTL_MODE_CURSOR,
                &mut cursor as *mut _,
            ) == 0
        }
    }

    /// Hide the cursor
    pub fn hide(&self) {
        let mut cursor = DrmModeCursor {
            flags: DRM_MODE_CURSOR_BO,
            crtc_id: self.crtc_id,
            x: 0,
            y: 0,
            width: self.size,
            height: self.size,
            handle: 0, // handle=0 disables cursor
        };
        unsafe {
            libc::ioctl(
                self.device_fd.as_raw_fd(),
                DRM_IOCTL_MODE_CURSOR,
                &mut cursor as *mut _,
            );
        }
    }

    /// Show the cursor (re-enable with the stored buffer)
    fn show(&self) -> bool {
        let Some(handle) = self.handles[self.shape as usize] else { return false };
        let mut cursor2 = DrmModeCursor2 {
            flags: DRM_MODE_CURSOR_BO,
            crtc_id: self.crtc_id,
            x: 0,
            y: 0,
            width: self.size,
            height: self.size,
            handle,
            hot_x: self.hotspot,
            hot_y: self.hotspot,
        };
        unsafe {
            libc::ioctl(
                self.device_fd.as_raw_fd(),
                DRM_IOCTL_MODE_CURSOR2,
                &mut cursor2 as *mut _,
            ) == 0
        }
    }
}

impl Drop for HardwareCursor {
    fn drop(&mut self) {
        if self.handles[self.shape as usize].is_some() { self.hide(); }
        for handle in self.handles.into_iter().flatten() {
            destroy_dumb(self.device_fd.as_raw_fd(), handle);
        }
    }
}

/// Destroy a dumb buffer
fn destroy_dumb(fd: i32, handle: u32) {
    let mut destroy = DrmModeDestroyDumb { handle };
    unsafe {
        libc::ioctl(fd, DRM_IOCTL_MODE_DESTROY_DUMB, &mut destroy as *mut _);
    }
}

// ============================================================================
// Cursor rendering
// ============================================================================

fn render_shape(pixels: &mut [u32], size: u32, stride: usize, shape: PointerShape, rotation: u32) {
    let size = size as i32;
    pixels.fill(0);
    shape.draw(|x, y, w, h, white| {
        // Rotate inclusive pixel bounds around the hotspot, including the outline.
        let (x, y, w, h) = match rotation {
            90 => (1 - y - h, x, h, w),
            180 => (1 - x - w, 1 - y - h, w, h),
            270 => (y, 1 - x - w, h, w),
            _ => (x, y, w, h),
        };
        let x = size / 2 + x;
        let y = size / 2 + y;
        for row in y.max(0)..(y + h).min(size) {
            for col in x.max(0)..(x + w).min(size) {
                pixels[row as usize * stride + col as usize] = if white { 0xffffffff } else { 0xff000000 };
            }
        }
    });
}

#[test]
fn cursor_respects_padded_scanlines() {
    for shape in PointerShape::ALL {
        let mut tight = [0; 64 * 64];
        let mut padded = [0; 72 * 64];
        render_shape(&mut tight, 64, 64, shape, 0);
        render_shape(&mut padded, 64, 72, shape, 0);
        for rotation in [90, 180, 270] {
            let mut rotated = [0; 72 * 64];
            render_shape(&mut rotated, 64, 72, shape, rotation);
            for y in 0..64 {
                for x in 0..64 {
                    let (px, py) = super::display::logical_to_physical_cursor(
                        x as f64, y as f64, 65, 65, rotation);
                    assert_eq!(rotated[(py as usize % 64) * 72 + px as usize % 64], tight[y * 64 + x]);
                }
            }
        }
        assert_eq!(padded[32 * 72 + 32], 0xffffffff);
        for (row, reference) in padded.chunks_exact(72).zip(tight.chunks_exact(64)) {
            assert_eq!(&row[..64], reference);
            assert_eq!(&row[64..], &[0; 8]);
        }
    }
}
