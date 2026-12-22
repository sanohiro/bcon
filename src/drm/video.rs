//! Native-size, opaque image scanout. The producer owns the DMA-BUF for
//! the entire mapping. Never map a client-supplied file or POSIX shm object.
use super::atomic::{Layout, Region};
use super::{Device, DisplayConfig, DrmFramebuffer};
use anyhow::{ensure, Result};
use drm::{
    buffer::Buffer,
    control::{dumbbuffer::DumbBuffer, Device as _},
};
use memmap2::MmapMut;
use std::os::fd::{AsFd, BorrowedFd};

struct Allocation {
    fd: OwnedFd,
    buffer: Option<DumbBuffer>,
}

impl AsFd for Allocation {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}
impl drm::Device for Allocation {}
impl drm::control::Device for Allocation {}
impl Drop for Allocation {
    fn drop(&mut self) {
        if let Some(buffer) = self.buffer.take() {
            let _ = self.destroy_dumb_buffer(buffer);
        }
    }
}

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

pub struct Video {
    pub source: Option<(u64, u32)>,
    pub region: Region,
    pub fb: DrmFramebuffer,
    pixels: MmapMut,
    dma: OwnedFd,
    stride: usize,
    allocation: Allocation,
}

impl Video {
    pub fn new(device: &Device, config: &DisplayConfig, region: Region) -> Result<Self> {
        let (w, h) = if region.layout == Layout::Above {
            (region.width, region.height)
        } else {
            (config.width, config.height)
        };
        ensure!(
            w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 4096 * 2160,
            "image plane exceeds cache limit"
        );
        let bo = Allocation {
            fd: device.as_fd().try_clone_to_owned()?,
            buffer: Some(device.create_dumb_buffer((w, h), gbm::Format::Xrgb8888, 32)?),
        };
        let buffer = bo.buffer.as_ref().unwrap();
        let stride = buffer.pitch() as usize;
        ensure!(
            stride >= w as usize * 4 && stride <= 32768,
            "invalid image stride"
        );
        let dma =
            device.buffer_to_prime_fd(buffer.handle(), (libc::O_CLOEXEC | libc::O_RDWR) as u32)?;
        let file = std::fs::File::from(dma);
        let len = stride.checked_mul(h as usize).ok_or_else(|| anyhow::anyhow!("invalid DMA-BUF size"))?;
        ensure!(file.metadata()?.len() >= len as u64, "short DMA-BUF");
        // SAFETY: the exclusively owned BO is linear, fixed size and cannot
        // be resized by a terminal client. Writes happen only off scanout.
        let pixels = unsafe { memmap2::MmapOptions::new().len(len).map_mut(&file)? };
        let fb = DrmFramebuffer::from_dumb(device, buffer)?;
        Ok(Self {
            source: None,
            region,
            fb,
            pixels,
            dma: file.into(),
            stride,
            allocation: bo,
        })
    }

    pub fn upload(&mut self, rgba: &[u8], fresh: bool, patch: Option<crate::terminal::UploadPatches>) -> Result<bool> {
        let r = self.region;
        let (x, y) = if r.layout == Layout::Above {
            (0, 0)
        } else {
            (r.x, r.y)
        };
        let cols = self.stride / 4;
        let rows = self.pixels.len() / self.stride;
        ensure!(x as usize <= cols && y as usize <= rows
            && r.width as usize <= cols - x as usize && r.height as usize <= rows - y as usize,
            "image outside DMA-BUF");
        let start = y as usize * self.stride + x as usize * 4;
        let bytes = r.width as usize * 4;
        ensure!(
            bytes > 0
                && r.height > 0
                && rgba.len() == bytes * r.height as usize
                && start + (r.height as usize - 1) * self.stride + bytes <= self.pixels.len(),
            "bad image bounds"
        );
        // Validate both rectangles before opening the DMA write interval.
        let (first, second) = patch.unwrap_or(([0, 0, r.width, r.height], None));
        let mut rects = std::iter::once(first).chain(second);
        ensure!(
            (!fresh || patch.is_none()) && rects.clone().all(|[left, top, width, height]| {
                width > 0 && height > 0 && width <= r.width && height <= r.height
                    && left <= r.width - width && top <= r.height - height
            }),
            "bad image patch"
        );
        sync(&self.dma, 2)?;
        if fresh {
            // Direct scanout is limited to a black canvas. Clear the
            // letterbox area once, including potentially uninitialized pitch.
            self.pixels[..start].fill(0);
            for row in 0..r.height as usize - 1 {
                let left = start + row * self.stride;
                self.pixels[left + bytes..left + self.stride].fill(0);
            }
            self.pixels[start + (r.height as usize - 1) * self.stride + bytes..].fill(0);
        }
        let opaque = crate::latency::video(crate::latency::VideoStage::Upload, || {
            rects.all(|[left, top, width, height]| {
                let dst = start + top as usize * self.stride + left as usize * 4;
                let offset = top as usize * bytes + left as usize * 4;
                let width = width as usize * 4;
                let src = &rgba[offset..offset + (height as usize - 1) * bytes + width];
                copy_rows(&mut self.pixels[dst..], self.stride, src, bytes, width)
            })
        });
        sync(&self.dma, 2 | 4)?;
        if opaque {
            // Virtual displays may need to transfer CPU writes to the host.
            if let Err(err) = self.allocation.dirty_framebuffer(self.fb.handle(), &[]) {
                // A coherent framebuffer can omit the optional dirty ioctl.
                if !matches!(
                    err.raw_os_error(),
                    Some(libc::ENOSYS | libc::EOPNOTSUPP | libc::ENOTTY | libc::EINVAL)
                ) {
                    return Err(err.into());
                }
            }
        }
        Ok(opaque)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn shuffle_row(dst: &mut [u8], src: &[u8]) -> bool {
    use std::arch::x86_64::*;
    let shuffle = _mm256_setr_epi8(
        2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15, 2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11,
        14, 13, 12, 15,
    );
    let alpha = _mm256_set1_epi32(0xff00_0000u32 as i32);
    let mut bits = alpha;
    for (out, input) in dst.chunks_exact_mut(32).zip(src.chunks_exact(32)) {
        // SAFETY: each slice contains one full vector and may be unaligned.
        unsafe {
            let rgba = _mm256_loadu_si256(input.as_ptr().cast());
            bits = _mm256_and_si256(bits, rgba);
            _mm256_storeu_si256(out.as_mut_ptr().cast(), _mm256_shuffle_epi8(rgba, shuffle));
        }
    }
    _mm256_testc_si256(bits, alpha) != 0
}

fn copy_rows(dst: &mut [u8], stride: usize, src: &[u8], src_stride: usize, width: usize) -> bool {
    for (out, row) in dst.chunks_mut(stride).zip(src.chunks(src_stride)) {
        let row = &row[..width];
        let out = &mut out[..width];
        #[cfg(target_arch = "x86_64")]
        let (out, row) = if std::is_x86_feature_detected!("avx2") {
            // SAFETY: runtime detection guards the AVX2 implementation.
            if !unsafe { shuffle_row(out, row) } {
                return false;
            }
            let n = width / 32 * 32;
            (&mut out[n..], &row[n..])
        } else {
            (out, row)
        };
        #[cfg(target_arch = "aarch64")]
        let (out, row) = if width >= 64 && crate::neon::available() {
            // SAFETY: the helper checks full vector bounds on both slices.
            let Some(n) = (unsafe { crate::neon::shuffle_row(out, row) }) else {
                return false;
            };
            (&mut out[n..], &row[n..])
        } else {
            (out, row)
        };
        for (d, s) in out.chunks_exact_mut(4).zip(row.chunks_exact(4)) {
            if s[3] != 255 {
                return false;
            }
            d.copy_from_slice(&[s[2], s[1], s[0], 255]);
        }
    }
    true
}

fn sync(fd: &OwnedFd, flags: u64) -> std::io::Result<()> {
    const SYNC: libc::c_ulong = nix::request_code_write!(b'b', 0, 8) as _;
    for _ in 0..8 {
        // SAFETY: DMA_BUF_IOCTL_SYNC reads one u64 while the fd is live.
        if unsafe { libc::ioctl(fd.as_raw_fd(), SYNC, &flags) } == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if !matches!(err.raw_os_error(), Some(libc::EINTR | libc::EAGAIN)) {
            return Err(err);
        }
    }
    Err(std::io::Error::from_raw_os_error(libc::EAGAIN))
}

/// Snapshot the GPU writer fence after EGL has submitted the rendered BO.
/// Implicit synchronization remains available on older kernels.
pub fn read_fence(bo: &gbm::BufferObject<DrmFramebuffer>) -> Option<OwnedFd> {
    export_fence(&bo.fd().ok()?)
}

pub(super) fn export_fence(dma: &OwnedFd) -> Option<OwnedFd> {
    #[repr(C)]
    struct Export {
        flags: u32,
        fd: i32,
    }
    const EXPORT: libc::c_ulong =
        nix::request_code_readwrite!(b'b', 2, std::mem::size_of::<Export>()) as _;
    let mut request = Export { flags: 1, fd: -1 };
    // SAFETY: this ioctl writes the new sync_file descriptor into Export.
    if unsafe { libc::ioctl(dma.as_raw_fd(), EXPORT, &mut request) } == 0 && request.fd >= 0 {
        // SAFETY: ownership of a newly created descriptor passes to us.
        Some(unsafe { OwnedFd::from_raw_fd(request.fd) })
    } else {
        None
    }
}

pub fn candidate<'a>(
    term: &'a crate::terminal::Terminal,
    config: &DisplayConfig,
    (left, top): (f32, f32),
    (cw, ch): (f32, f32),
) -> Option<(Region, &'a crate::terminal::TerminalImage)> {
    let grid = &term.grid;
    if config.rotation != 0
        || grid.modes.cursor_visible
        || term.scroll_offset != 0
        || term.is_synchronized_update()
        || term.selection.is_some()
        || term.copy_mode.is_some()
        || term.search.is_some()
        || term.progress.visible().is_some()
    {
        return None;
    }
    let p = term.single_visible_placement()?;
    if p.z < i32::MIN / 2 || p.is_virtual || p.clipped_top != 0 || p.clipped_bottom != 0 {
        return None;
    }
    let image = term.images.get(p.id)?;
    let (width, height) = (image.width, image.height);
    if (p.pixel_width, p.pixel_height) != (width, height)
        || image.indexed.is_some()
        || p.source_rect() != (0, 0, width, height)
        || p.draw_size(cw, ch) != (width as f32, height as f32)
        || u64::from(width) * u64::from(height)
            < u64::from(config.width) * u64::from(config.height) / 4
    {
        return None;
    }
    let row = if p.screen_fixed {
        p.row
    } else {
        p.row.checked_sub(grid.scrollback_total())?
    };
    let x = left + p.col as f32 * cw + p.offset_x as f32;
    let y = top + row as f32 * ch + p.offset_y as f32;
    if x < 0. || y < 0. || x.fract() != 0. || y.fract() != 0. {
        return None;
    }
    let (x, y) = (x as u32, y as u32);
    if x.checked_add(width)? > config.width || y.checked_add(height)? > config.height {
        return None;
    }
    let blank = |i| {
        grid.plain_row(i)
            .is_some_and(|s| s.iter().all(|&b| b == b' '))
    };
    let layout = if (grid.display_colors().1 == (0., 0., 0.) && (0..grid.rows()).all(blank))
        || (p.z >= 0 && width == config.width && height == config.height)
    {
        Layout::Direct
    } else if p.z >= 0 {
        Layout::Above
    } else {
        Layout::Below
    };
    Some((
        Region {
            x,
            y,
            width,
            height,
            layout,
        },
        image,
    ))
}

pub fn cutout(gl: &glow::Context, r: Region, screen_height: u32) {
    use glow::HasContext;
    // SAFETY: called with the EGL back buffer current. ARGB scanout needs
    // opaque margins and premultiplied transparent black over the video.
    unsafe {
        gl.disable(glow::SCISSOR_TEST);
        gl.color_mask(false, false, false, true);
        gl.clear_color(0., 0., 0., 1.);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.color_mask(true, true, true, true);
        gl.enable(glow::SCISSOR_TEST);
        gl.scissor(
            r.x as i32,
            (screen_height - r.y - r.height) as i32,
            r.width as i32,
            r.height as i32,
        );
        gl.clear_color(0., 0., 0., 0.);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.disable(glow::SCISSOR_TEST);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_respects_pitch_and_rejects_alpha() {
        let mut dest = [77; 16];
        let mut src = [1, 2, 3, 255, 4, 5, 6, 255];
        assert!(copy_rows(&mut dest[4..], 8, &src, 4, 4));
        assert_eq!(
            dest,
            [77, 77, 77, 77, 3, 2, 1, 255, 77, 77, 77, 77, 6, 5, 4, 255]
        );
        src[7] = 254;
        assert!(!copy_rows(&mut dest[4..], 8, &src, 4, 4));
    }

    #[test]
    fn narrow_patch_skips_source_and_destination_padding() {
        let mut dst = [77; 24];
        let mut src = [1, 2, 3, 255, 0, 0, 0, 0, 4, 5, 6, 255];
        assert!(copy_rows(&mut dst[4..], 12, &src, 8, 4));
        assert_eq!(&dst[4..8], &[3, 2, 1, 255]);
        assert_eq!(&dst[8..16], &[77; 8]);
        assert_eq!(&dst[16..20], &[6, 5, 4, 255]);
        src[11] = 254;
        assert!(!copy_rows(&mut dst[4..], 12, &src, 8, 4));
    }

    #[test]
    fn channel_shuffle_checks_all_alpha_lanes_and_the_tail() {
        for width in 1..66 {
            let mut input = Vec::new();
            let mut expected = Vec::new();
            for i in 0..width {
                input.extend_from_slice(&[i, 42, 255 - i, 255]);
                expected.extend_from_slice(&[255 - i, 42, i, 255]);
            }
            let mut out = vec![0; input.len()];
            assert!(copy_rows(&mut out, input.len(), &input, input.len(), input.len()));
            assert_eq!(out, expected);
            for i in (3..input.len()).step_by(4) {
                input[i] = 254;
                assert!(!copy_rows(&mut out, input.len(), &input, input.len(), input.len()));
                input[i] = 255;
            }
        }
    }
}
