//! DRM device management
//!
//! Opens DRM device (/dev/dri/card*) and
//! enumerates available connectors, CRTCs, and encoders
//!

#![allow(dead_code)]
//! VT switching is handled via VT_SETMODE with VT_PROCESS mode.
//! The kernel sends SIGUSR1/SIGUSR2 signals for VT switch requests.

use anyhow::{anyhow, Context, Result};
use drm::control::{connector, crtc, encoder, Device as ControlDevice, ResourceHandles};
use drm::Device as BasicDevice;
use log::{debug, info, warn};
use nix::sys::signal::{SigSet, Signal};
use nix::sys::signalfd::{SfdFlags, SignalFd};
use std::fs::{File, OpenOptions};
use std::os::unix::io::{AsFd, AsRawFd, BorrowedFd, IntoRawFd, RawFd};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};
use std::time::Duration;

/// Global flag for shutdown requested via signal (SIGTERM/SIGINT/SIGHUP)
static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Global TTY fd for panic hook recovery.
/// When set (>= 0), the panic hook will restore KD_TEXT and VT_AUTO
/// to prevent the console from being stuck in KD_GRAPHICS mode.
static ORIGINAL_KEYBOARD_MODE: AtomicI32 = AtomicI32::new(-1);
static PANIC_RECOVERY_TTY_FD: AtomicI32 = AtomicI32::new(-1);

/// Fallback flags for VT switch signals (SIGUSR1/SIGUSR2)
///
/// Normally we receive VT switch events via signalfd with SIGUSR1/2 blocked.
/// If the signals ever leak past the mask (e.g., an unexpected thread mask),
/// a default SIGUSR2 would terminate the process. This handler keeps the
/// process alive and lets us recover in the main loop.
static VT_SIG_PENDING: AtomicU8 = AtomicU8::new(0);
const VT_SIG_ACQUIRE: u8 = 0b01;
const VT_SIG_RELEASE: u8 = 0b10;

/// Check if shutdown was requested (SIGTERM, SIGINT, or SIGHUP)
pub fn shutdown_requested() -> bool {
    SHUTDOWN_REQUESTED.load(Ordering::Relaxed)
}

/// Set up signal handlers for graceful shutdown (call once at startup)
///
/// Handles SIGTERM (systemd stop), SIGINT (Ctrl+C), and SIGHUP (terminal hangup).
pub fn setup_signal_handlers() {
    unsafe {
        libc::signal(
            libc::SIGTERM,
            shutdown_signal_handler as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGINT,
            shutdown_signal_handler as *const () as libc::sighandler_t,
        );
        libc::signal(libc::SIGQUIT, shutdown_signal_handler as *const () as libc::sighandler_t);
        libc::signal(
            libc::SIGHUP,
            shutdown_signal_handler as *const () as libc::sighandler_t,
        );
    }
}

extern "C" fn shutdown_signal_handler(_signo: libc::c_int) {
    SHUTDOWN_REQUESTED.store(true, Ordering::Relaxed);
}

/// Install a panic hook that restores the console to text mode.
///
/// Even with `panic = "abort"`, `std::panic::set_hook` runs before the abort.
/// This ensures KD_TEXT and VT_AUTO are restored so the console is usable.
pub fn setup_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        crate::input::keyboard::restore_stdin_on_panic();
        let fd = PANIC_RECOVERY_TTY_FD.load(Ordering::Relaxed);
        if fd >= 0 {
            let keyboard = ORIGINAL_KEYBOARD_MODE.load(Ordering::Relaxed);
            if keyboard >= 0 {
                unsafe { libc::ioctl(fd, KDSKBMODE, keyboard as libc::c_ulong) };
            }
            // Restore KD_TEXT
            unsafe { libc::ioctl(fd, KDSETMODE, KD_TEXT) };
            // Restore VT_AUTO
            let mode = VtMode {
                mode: VT_AUTO,
                waitv: 0,
                relsig: 0,
                acqsig: 0,
                frsig: 0,
            };
            unsafe { libc::ioctl(fd, VT_SETMODE, &mode) };
        }
        // Print panic info to stderr so it's visible on the restored console
        eprintln!("[bcon] PANIC: {}", info);
        prev(info);
    }));
}

/// Set up fallback handlers for VT switch signals.
///
/// This should not replace signalfd-based handling. It only prevents the
/// default action (terminate) if SIGUSR1/2 are delivered unexpectedly.
fn setup_vt_signal_handlers() {
    unsafe {
        libc::signal(
            libc::SIGUSR1,
            vt_signal_handler as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGUSR2,
            vt_signal_handler as *const () as libc::sighandler_t,
        );
    }
}

extern "C" fn vt_signal_handler(signo: libc::c_int) {
    match signo {
        libc::SIGUSR1 => {
            VT_SIG_PENDING.fetch_or(VT_SIG_ACQUIRE, Ordering::Relaxed);
        }
        libc::SIGUSR2 => {
            VT_SIG_PENDING.fetch_or(VT_SIG_RELEASE, Ordering::Relaxed);
        }
        _ => {}
    }
}

fn take_pending_vt_event() -> Option<VtEvent> {
    // Prefer Release over Acquire if both are pending.
    if (VT_SIG_PENDING.fetch_and(!VT_SIG_RELEASE, Ordering::Relaxed) & VT_SIG_RELEASE) != 0 {
        return Some(VtEvent::Release);
    }
    if (VT_SIG_PENDING.fetch_and(!VT_SIG_ACQUIRE, Ordering::Relaxed) & VT_SIG_ACQUIRE) != 0 {
        return Some(VtEvent::Acquire);
    }
    None
}

/// DRM device wrapper
pub struct Device {
    file: File,
    resources: ResourceHandles,
    seat_managed: bool,
}

// Trait implementations required by drm crate
impl AsFd for Device {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}

impl BasicDevice for Device {}
impl ControlDevice for Device {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayAvailability {
    Missing,
    Fallback,
    Ready,
}

fn availability<T>(displays: impl Iterator<Item = T>, prefer_active: bool, active: impl Fn(T) -> bool) -> DisplayAvailability {
    let mut result = DisplayAvailability::Missing;
    for display in displays {
        if !prefer_active || active(display) { return DisplayAvailability::Ready; }
        result = DisplayAvailability::Fallback;
    }
    result
}

#[test]
fn monitor_preflight_stops_at_the_first_suitable_display() {
    use DisplayAvailability::*;
    assert_eq!(availability(std::iter::empty::<bool>(), false, |_| unreachable!()), Missing);
    let mut displays = [false, true, false].into_iter();
    assert_eq!(availability(&mut displays, false, |_| panic!("unneeded CRTC lookup")), Ready);
    assert_eq!(displays.len(), 2);
    assert_eq!(availability(&mut displays, true, |active| active), Ready);
    assert_eq!(displays.len(), 1);
    assert_eq!(availability(&mut displays, true, |active| active), Fallback);
}

impl Device {
    /// Open DRM device
    ///
    /// # Arguments
    /// * `path` - Device path (e.g., "/dev/dri/card0")
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let path = path.as_ref();
        info!("Opening DRM device: {}", path.display());

        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .with_context(|| format!("Cannot open DRM device {}", path.display()))?;

        // Create temporary device wrapper to get resources
        struct TempDevice<'a>(&'a File);
        impl AsFd for TempDevice<'_> {
            fn as_fd(&self) -> BorrowedFd<'_> {
                self.0.as_fd()
            }
        }
        impl BasicDevice for TempDevice<'_> {}
        impl ControlDevice for TempDevice<'_> {}

        let temp = TempDevice(&file);

        // The first opener can become master implicitly. The VT owner
        // relinquishes that grant if it must wait in the background.

        // Get resources
        let resources = temp
            .resource_handles()
            .context("Failed to get DRM resources")?;

        info!(
            "DRM resources: connectors={}, crtcs={}, encoders={}, framebuffers={}",
            resources.connectors().len(),
            resources.crtcs().len(),
            resources.encoders().len(),
            resources.framebuffers().len()
        );

        Ok(Self { file, resources, seat_managed: false })
    }

    /// Create Device from a pre-opened file descriptor
    ///
    /// Used when libseat provides the DRM device fd.
    /// The fd is duplicated, so the original can be closed.
    #[cfg(all(target_os = "linux", feature = "seatd"))]
    pub fn from_fd(fd: RawFd) -> Result<Self> {
        info!("Creating DRM device from fd {}", fd);

        // Duplicate the fd so we own it
        let dup_fd = nix::fcntl::fcntl(fd, nix::fcntl::FcntlArg::F_DUPFD_CLOEXEC(3))
            .context("Failed to dup DRM fd")?;
        use std::os::fd::FromRawFd;
        let file = unsafe { File::from_raw_fd(dup_fd) };

        // Create temporary device wrapper to get resources
        struct TempDevice<'a>(&'a File);
        impl AsFd for TempDevice<'_> {
            fn as_fd(&self) -> BorrowedFd<'_> {
                self.0.as_fd()
            }
        }
        impl BasicDevice for TempDevice<'_> {}
        impl ControlDevice for TempDevice<'_> {}

        let temp = TempDevice(&file);

        // Note: When using libseat, we don't need to call SET_MASTER
        // libseat handles DRM master privileges automatically

        // Get resources
        let resources = temp
            .resource_handles()
            .context("Failed to get DRM resources")?;

        info!(
            "DRM resources: connectors={}, crtcs={}, encoders={}, framebuffers={}",
            resources.connectors().len(),
            resources.crtcs().len(),
            resources.encoders().len(),
            resources.framebuffers().len()
        );

        Ok(Self { file, resources, seat_managed: true })
    }

    /// Get resource handles
    #[allow(dead_code)]
    pub fn resources(&self) -> &ResourceHandles {
        &self.resources
    }

    /// Get connector info
    pub fn get_connector(&self, handle: connector::Handle) -> Result<connector::Info> {
        ControlDevice::get_connector(self, handle, false)
            .with_context(|| format!("Failed to get connector {:?} info", handle))
    }

    /// Get encoder info
    pub fn get_encoder(&self, handle: encoder::Handle) -> Result<encoder::Info> {
        ControlDevice::get_encoder(self, handle)
            .with_context(|| format!("Failed to get encoder {:?} info", handle))
    }

    /// Get CRTC info
    pub fn get_crtc(&self, handle: crtc::Handle) -> Result<crtc::Info> {
        ControlDevice::get_crtc(self, handle)
            .with_context(|| format!("Failed to get CRTC {:?} info", handle))
    }

    /// Get RawFd (needed for GBM/EGL)
    pub fn as_raw_fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    /// Duplicate fd and return as File (for GBM device)
    pub fn dup_fd(&self) -> Result<std::fs::File> {
        self.file.try_clone().context("Failed to dup DRM fd")
    }

    // Only filter output candidates. A headset already using a CRTC
    // still counts as occupying it when routing other displays.
    fn desktop_connector(&self, info: &connector::Info) -> bool {
        info.state() == connector::State::Connected
            && super::display::ConnectorProperties::read(self, info.handle())
                .map_or(true, |props| !props.non_desktop)
    }

    /// Before claiming the VT, only check for a usable display. The full
    /// probe after acquiring the seat reads EDID and resolves profiles.
    pub fn display_availability(&self, prefer_active: bool) -> Result<DisplayAvailability> {
        let resources = self.resource_handles()?;
        let displays = resources.connectors().iter()
            .filter_map(|&handle| ControlDevice::get_connector(self, handle, true).ok())
            .filter(|c| !c.modes().is_empty() && self.desktop_connector(c));
        Ok(availability(displays, prefer_active, |c| self.is_driving_display(&c)))
    }

    fn current_route(&self, connector: &connector::Info) -> Option<(crtc::Handle, Option<drm::control::Mode>)> {
        let handle = self.get_encoder(connector.current_encoder()?).ok()?.crtc()?;
        Some((handle, self.get_crtc(handle).ok()?.mode()))
    }

    pub(super) fn is_driving_display(&self, connector: &connector::Info) -> bool {
        self.current_route(connector).is_some_and(|(_, mode)| mode.is_some())
    }

    /// Find connected connector
    pub fn find_connected_connector(&self) -> Result<(connector::Handle, connector::Info)> {
        for &handle in self.resource_handles()?.connectors() {
            let Ok(info) = self.get_connector(handle) else { continue };
            if self.desktop_connector(&info) {
                debug!("Found connected connector: {:?}", handle);
                return Ok((handle, info));
            }
        }
        Err(anyhow!("No connected connector found"))
    }

    /// Find preferred connected connector based on priority
    ///
    /// When prefer_external is true, external connectors (HDMI, DP, DVI, VGA)
    /// are prioritized over internal (eDP, LVDS).
    ///
    /// Priority order: HDMI > DisplayPort > DVI > VGA > eDP > LVDS > others
    pub fn find_preferred_connector(
        &self,
        prefer_external: bool,
        prefer_active: bool,
    ) -> Result<(connector::Handle, connector::Info)> {
        let mut connectors: Vec<(connector::Handle, connector::Info, i32)> = Vec::new();

        for &handle in self.resource_handles()?.connectors() {
            let Ok(info) = self.get_connector(handle) else { continue };
            if !info.modes().is_empty() && self.desktop_connector(&info) {
                let priority = if prefer_active && self.is_driving_display(&info) {
                    -1
                } else { connector_priority(info.interface(), prefer_external) };
                connectors.push((handle, info, priority));
            }
        }

        if connectors.is_empty() {
            return Err(anyhow!("No connected connector found"));
        }

        // Sort by priority (lower is better)
        connectors.sort_by_key(|(_, _, p)| *p);

        let (handle, info, _) = connectors
            .into_iter()
            .find(|(_, info, _)| self.find_crtc_for_connector(info).is_ok())
            .context("No connected monitor has an available CRTC")?;
        info!("Selected connector: {:?} ({:?})", handle, info.interface());
        Ok((handle, info))
    }

    /// Get all connected connectors with their info
    pub fn get_connected_connectors(&self) -> Vec<(connector::Handle, connector::Info)> {
        let mut result = Vec::new();
        let Ok(resources) = self.resource_handles() else { return result };
        for &handle in resources.connectors() {
            if let Ok(info) = self.get_connector(handle) {
                if self.desktop_connector(&info) {
                    result.push((handle, info));
                }
            }
        }
        result
    }

    pub fn disable_crtc(&self, handle: crtc::Handle) -> Result<()> {
        self.set_crtc(handle, None, (0, 0), &[], None).context("disable CRTC")
    }

    /// Return a current mode only for a CRTC already driving this connector.
    pub fn find_crtc_for_connector(
        &self,
        connector: &connector::Info,
    ) -> Result<(crtc::Handle, Option<drm::control::Mode>)> {
        self.find_output_route(connector, None)
    }

    // A single-CRTC device can reroute its own scanout in one atomic
    // transaction. Do not offer another connector's active mode as current.
    pub(super) fn find_output_route(
        &self, connector: &connector::Info, reusable: Option<crtc::Handle>,
    ) -> Result<(crtc::Handle, Option<drm::control::Mode>)> {
        if let Some(route) = self.current_route(connector) { return Ok(route); }

        // Avoid routing a second monitor onto a CRTC already serving another connector.
        let resources = self.resource_handles()?;
        let occupied: std::collections::HashSet<_> = resources.connectors().iter().copied()
            .filter(|&handle| handle != connector.handle())
            .filter_map(|handle| self.get_connector(handle).ok())
            .filter(|info| info.state() == connector::State::Connected)
            .filter_map(|info| info.current_encoder())
            .filter_map(|handle| self.get_encoder(handle).ok()?.crtc()).collect();
        let mut fallback = None;
        for &encoder_handle in connector.encoders() {
            let Ok(encoder) = self.get_encoder(encoder_handle) else { continue };

            // Check CRTCs supported by encoder
            let possible = encoder.possible_crtcs();
            let filtered = resources.filter_crtcs(possible);

            if let Some(handle) = reusable.filter(|h| filtered.contains(h)) {
                fallback = Some(handle);
            }
            for handle in filtered.into_iter().filter(|handle| !occupied.contains(handle)) {
                if self.get_crtc(handle).is_ok() { return Ok((handle, None)); }
            }
        }

        fallback.map(|h| (h, None)).context("No CRTC found for connector")
    }

    /// Probe permissions without changing the scanout or trying to take master.
    /// Empty atomic requests can return EINVAL. Only EACCES indicates denial.
    pub fn master_denied(&self) -> bool {
        use drm::control::{atomic::AtomicModeReq, AtomicCommitFlags};
        self.atomic_commit(AtomicCommitFlags::TEST_ONLY, AtomicModeReq::new())
            .is_err_and(|e| e.raw_os_error() == Some(libc::EACCES))
    }

    /// Drop DRM master privileges (allows VT switch)
    pub fn drop_master(&self) -> Result<()> {
        let ret = unsafe { libc::ioctl(self.file.as_raw_fd(), drm_ioctl::DRM_IOCTL_DROP_MASTER) };
        if ret < 0 {
            return Err(anyhow!(
                "DROP_MASTER failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        info!("DRM master dropped");
        Ok(())
    }

    /// Acquire DRM master privileges (after VT switch back)
    pub fn set_master(&self) -> Result<()> {
        let ret = unsafe { libc::ioctl(self.file.as_raw_fd(), drm_ioctl::DRM_IOCTL_SET_MASTER) };
        if ret < 0 {
            return Err(anyhow!(
                "SET_MASTER failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        info!("DRM master acquired");
        Ok(())
    }
}

// DRM ioctl constants
mod drm_ioctl {
    // Linux: include/uapi/drm/drm.h
    // _IO('d', 0x1e) = SET_MASTER, _IO('d', 0x1f) = DROP_MASTER
    const DRM_IOCTL_BASE: u64 = 0x64;
    pub const DRM_IOCTL_SET_MASTER: libc::c_ulong =
        nix::request_code_none!(DRM_IOCTL_BASE, 0x1e) as libc::c_ulong;
    pub const DRM_IOCTL_DROP_MASTER: libc::c_ulong =
        nix::request_code_none!(DRM_IOCTL_BASE, 0x1f) as libc::c_ulong;
}

// VT ioctl constants (from linux/vt.h)
const VT_GETSTATE: libc::c_ulong = 0x5603;
const VT_SETMODE: libc::c_ulong = 0x5602;
const VT_RELDISP: libc::c_ulong = 0x5605;
const VT_ACTIVATE: libc::c_ulong = 0x5606;
const VT_WAITACTIVE: libc::c_ulong = 0x5607;

fn query_active_vt(tty_fd: RawFd) -> std::io::Result<u16> {
    // struct vt_stat from linux/vt.h, filled by VT_GETSTATE.
    #[repr(C)]
    #[derive(Default)]
    struct VtStat {
        v_active: libc::c_ushort,
        v_signal: libc::c_ushort,
        v_state: libc::c_ushort,
    }
    let mut stat = VtStat::default();
    if unsafe { libc::ioctl(tty_fd, VT_GETSTATE, &mut stat) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(stat.v_active)
}

// VT_SETMODE constants
const VT_AUTO: libc::c_char = 0;
const VT_PROCESS: libc::c_char = 1;
const VT_ACKACQ: libc::c_int = 2;

// KDSETMODE constants (from linux/kd.h)
const KDSETMODE: libc::c_ulong = 0x4B3A;
const KDGKBMODE: libc::c_ulong = 0x4B44;
const KDSKBMODE: libc::c_ulong = 0x4B45;
const K_OFF: libc::c_int = 4;
const KD_TEXT: libc::c_long = 0x00;
const KD_GRAPHICS: libc::c_long = 0x01;

/// vt_mode structure for VT_SETMODE ioctl
#[repr(C)]
struct VtMode {
    mode: libc::c_char,    // VT_AUTO or VT_PROCESS
    waitv: libc::c_char,   // unused
    relsig: libc::c_short, // signal to send on release
    acqsig: libc::c_short, // signal to send on acquire
    frsig: libc::c_short,  // unused
}

/// VT switch event from signalfd
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VtEvent {
    /// Kernel requests us to release the VT (SIGUSR2)
    Release,
    /// Kernel grants us the VT (SIGUSR1)
    Acquire,
}

/// VT switching manager using VT_SETMODE with VT_PROCESS mode
///
/// This is the correct way to handle VT switching for DRM applications.
/// The kernel sends SIGUSR1 (acquire) and SIGUSR2 (release) signals
/// when VT switch is requested (e.g., Ctrl+Alt+Fn).
///
/// Also handles:
/// - KDSETMODE (KD_GRAPHICS/KD_TEXT) to prevent kernel console rendering
/// - TTY settings save/restore
/// - Input buffer flushing on VT switch
///
/// Reference: kmscon's src/uterm_vt.c
pub struct VtSwitcher {
    /// fd for the TTY we're running on
    tty_fd: RawFd,
    /// Target VT number
    target_vt: u16,
    /// signalfd for receiving SIGUSR1/SIGUSR2
    signal_fd: SignalFd,
    /// Whether we currently have focus (are the active VT)
    active: bool,
    /// Original signal mask to restore on drop
    old_sigmask: SigSet,
    /// Original display mode (KD_TEXT/KD_GRAPHICS)
    original_kd_mode: libc::c_long,
    kernel_input: bool,
}

impl VtSwitcher {
    /// Wait for the target VT, then set up process-controlled switching.
    /// Returns None if shutdown is requested while waiting.
    pub fn wait_for_activation() -> Result<Option<Self>> {
        // Get VT number from systemd instance or stdin (TTYPath)
        let target_vt = get_target_vt()
            .ok_or_else(|| anyhow!("Cannot determine VT from stdin - not running on a VT?"))?;

        info!("Target VT: {}", target_vt);

        // Open the TTY for ioctls
        let tty_path = format!("/dev/tty{}", target_vt);
        let tty = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&tty_path)
            .with_context(|| format!("Cannot open {}", tty_path))?;
        let tty_fd = tty.as_raw_fd();

        // A boot service may wait indefinitely for the user to select this VT.
        // Poll so shutdown stays responsive even with SA_RESTART signal handlers.
        info!("Waiting for VT{} to become active...", target_vt);
        loop {
            if shutdown_requested() {
                info!("Shutdown requested while waiting for VT{}", target_vt);
                return Ok(None);
            }
            match query_active_vt(tty_fd) {
                Ok(active) if active == target_vt => break,
                Ok(_) => std::thread::sleep(Duration::from_millis(100)),
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => {
                    return Err(err).with_context(|| format!("VT_GETSTATE failed on {}", tty_path));
                }
            }
        }
        info!("VT{} is now active", target_vt);

        // Block signals so we can receive them via signalfd
        // SIGUSR1/SIGUSR2: VT switching
        let mut mask = SigSet::empty();
        mask.add(Signal::SIGUSR1);
        mask.add(Signal::SIGUSR2);

        let signal_fd = SignalFd::with_flags(&mask, SfdFlags::SFD_NONBLOCK | SfdFlags::SFD_CLOEXEC)
            .context("Failed to create signalfd")?;

        // Save old mask and block signals
        let old_sigmask = mask
            .thread_swap_mask(nix::sys::signal::SigmaskHow::SIG_BLOCK)
            .context("Failed to block signals")?;

        // Install a fallback handler to avoid process termination if SIGUSR1/2
        // are delivered outside signalfd (should be rare, but it's safer).
        setup_vt_signal_handlers();

        // Set up process-controlled VT switching
        // Same as kmscon: acqsig = SIGUSR1, relsig = SIGUSR2
        let mode = VtMode {
            mode: VT_PROCESS,
            waitv: 0,
            relsig: Signal::SIGUSR2 as libc::c_short, // release signal (switching away)
            acqsig: Signal::SIGUSR1 as libc::c_short, // acquire signal (switching to us)
            frsig: 0,
        };

        let ret = unsafe { libc::ioctl(tty_fd, VT_SETMODE, &mode) };
        if ret < 0 {
            let err = std::io::Error::last_os_error();
            old_sigmask.thread_set_mask().ok();
            return Err(err).context("VT_SETMODE failed");
        }

        // Save original keyboard mode and set KD_GRAPHICS
        // This prevents the kernel from rendering to the framebuffer
        let mut original_kd_mode: libc::c_int = KD_TEXT as libc::c_int;
        unsafe {
            // KDGETMODE = 0x4B3B
            libc::ioctl(tty_fd, 0x4B3B as libc::c_ulong, &mut original_kd_mode);
        }

        // A killed graphics session cannot restore its VT before restart.
        let original_kd_mode = if original_kd_mode as libc::c_long == KD_GRAPHICS { KD_TEXT } else { original_kd_mode as libc::c_long };
        let ret = unsafe { libc::ioctl(tty_fd, KDSETMODE, KD_GRAPHICS) };
        if ret < 0 {
            let err = std::io::Error::last_os_error();
            let mode = VtMode { mode: VT_AUTO, waitv: 0, relsig: 0, acqsig: 0, frsig: 0 };
            unsafe { libc::ioctl(tty_fd, VT_SETMODE, &mode) };
            old_sigmask.thread_set_mask().ok();
            return Err(err).context("KDSETMODE(KD_GRAPHICS) failed");
        }
        PANIC_RECOVERY_TTY_FD.store(tty_fd, Ordering::Relaxed);

        // Flush input buffer to clear any stale events
        unsafe { libc::tcflush(tty_fd, libc::TCIFLUSH) };

        info!(
            "VT{} process-controlled mode enabled (SIGUSR1=acquire, SIGUSR2=release)",
            target_vt
        );

        // Another VT could have become active since the initial wait.
        let is_active = query_active_vt(tty_fd)
            .map(|active| active == target_vt)
            .unwrap_or(false);

        if is_active {
            info!("VT{} is active, keeping KD_GRAPHICS", target_vt);
        } else {
            // We're not the active VT - restore KD_TEXT so the active VT can display
            info!(
                "VT{} is not active (active={}), restoring KD_TEXT",
                target_vt, is_active
            );
            unsafe { libc::ioctl(tty_fd, KDSETMODE, KD_TEXT) };
        }

        Ok(Some(Self {
            tty_fd: tty.into_raw_fd(),
            target_vt,
            signal_fd,
            active: is_active,
            old_sigmask,
            original_kd_mode,
            kernel_input: false,
        }))
    }

    /// Disable the kernel keyboard only when libinput supplies input on our VT.
    pub fn use_evdev_keyboard(&self) -> Result<()> {
        let mut previous: libc::c_int = 0;
        if unsafe { libc::ioctl(self.tty_fd, KDGKBMODE, &mut previous) } < 0 {
            return Err(std::io::Error::last_os_error()).context("KDGKBMODE failed");
        }
        const K_UNICODE: libc::c_int = 3;
        if previous == K_OFF { previous = K_UNICODE; }
        ORIGINAL_KEYBOARD_MODE.store(previous, Ordering::Relaxed);
        PANIC_RECOVERY_TTY_FD.store(self.tty_fd, Ordering::Relaxed);
        if self.active {
            self.set_keyboard_mode(K_OFF)?;
        }
        Ok(())
    }

    /// Keep the VT usable during a libinput outage. Only switch input
    /// paths on our own numbered foreground console, never through libseat.
    pub fn select_kernel_input(&mut self, enable: bool) -> Result<()> {
        if self.kernel_input == enable || !self.is_focused() { return Ok(()); }
        let original = ORIGINAL_KEYBOARD_MODE.load(Ordering::Relaxed);
        if original < 0 { return Ok(()); }
        self.apply_input_mode(enable)?;
        unsafe { libc::tcflush(self.tty_fd, libc::TCIFLUSH) };
        self.kernel_input = enable;
        info!("VT keyboard input {}", if enable { "enabled" } else { "disabled" });
        Ok(())
    }

    fn apply_input_mode(&self, enable: bool) -> Result<()> {
        let original = ORIGINAL_KEYBOARD_MODE.load(Ordering::Relaxed);
        // Never forward raw scancodes as text. Keep the original mode for Drop.
        const K_XLATE: libc::c_int = 1;
        const K_UNICODE: libc::c_int = 3;
        let translated = if original == K_XLATE { K_XLATE } else { K_UNICODE };
        self.set_keyboard_mode(if enable { translated } else { K_OFF })
    }

    /// Per-VT logical flags, not the physical LEDs shared with other VTs.
    pub fn keyboard_flags(&self) -> Option<u8> {
        const KDGKBLED: libc::c_ulong = 0x4b64;
        let mut flags = 0u8;
        if !self.is_focused() { return None; }
        (unsafe { libc::ioctl(self.tty_fd, KDGKBLED, &mut flags) } == 0).then_some(flags)
    }

    pub fn set_keyboard_locks(&self, locks: u8) {
        const KDSKBLED: libc::c_ulong = 0x4b65;
        // Keep the high nibble (defaults) and Scroll Lock (console flow control).
        if let Some(flags) = self.keyboard_flags() {
            let next = (flags & !6) | (locks & 6);
            if flags != next && unsafe { libc::ioctl(self.tty_fd, KDSKBLED, next as libc::c_ulong) } < 0 {
                warn!("Cannot transfer VT lock flags: {}", std::io::Error::last_os_error());
            }
        }
    }

    pub fn kernel_input(&self) -> bool {
        self.kernel_input
    }

    fn set_keyboard_mode(&self, mode: libc::c_int) -> Result<()> {
        if unsafe { libc::ioctl(self.tty_fd, KDSKBMODE, mode as libc::c_ulong) } < 0 {
            return Err(std::io::Error::last_os_error()).context("KDSKBMODE failed");
        }
        Ok(())
    }

    fn restore_keyboard(&self) {
        let previous = ORIGINAL_KEYBOARD_MODE.load(Ordering::Relaxed);
        if previous >= 0 {
            if let Err(e) = self.set_keyboard_mode(previous) {
                warn!("Cannot restore VT keyboard mode: {e}");
            }
        }
    }

    /// Get signalfd's raw fd for polling
    pub fn as_raw_fd(&self) -> RawFd {
        self.signal_fd.as_raw_fd()
    }

    /// Get target VT number
    pub fn target_vt(&self) -> u16 {
        self.target_vt
    }

    /// Check if we're currently the active VT
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Poll for VT switch events (non-blocking)
    ///
    /// Call this in the event loop to check for VT switch requests.
    /// Returns Some(VtEvent) if a switch event occurred.
    pub fn poll(&mut self) -> Option<VtEvent> {
        if let Some(event) = take_pending_vt_event() {
            return Some(event);
        }
        match self.signal_fd.read_signal() {
            Ok(Some(siginfo)) => {
                let signo = siginfo.ssi_signo as i32;
                if signo == Signal::SIGUSR2 as i32 {
                    // Release request - we should give up the VT
                    debug!("SIGUSR2 received: VT release requested");
                    Some(VtEvent::Release)
                } else if signo == Signal::SIGUSR1 as i32 {
                    // Acquire - we're getting the VT back
                    debug!("SIGUSR1 received: VT acquire");
                    Some(VtEvent::Acquire)
                } else {
                    None
                }
            }
            Ok(None) => None, // No signal pending
            Err(e) => {
                warn!("signalfd read error: {}", e);
                None
            }
        }
    }

    pub fn refuse_release(&self) {
        if unsafe { libc::ioctl(self.tty_fd, VT_RELDISP, 0 as libc::c_int) } < 0 {
            warn!("Cannot refuse VT release: {}", std::io::Error::last_os_error());
        }
    }

    /// Acknowledge VT release - call this after dropping DRM master
    ///
    /// This tells the kernel we're done cleaning up and the VT switch can proceed.
    pub fn ack_release(&mut self) -> Result<()> {
        info!("Acknowledging VT release");

        self.restore_keyboard();
        // Flush input buffer before releasing
        unsafe { libc::tcflush(self.tty_fd, libc::TCIFLUSH) };

        // Restore text mode while VT is inactive (allows kernel console to work)
        unsafe { libc::ioctl(self.tty_fd, KDSETMODE, KD_TEXT) };

        let ret = unsafe { libc::ioctl(self.tty_fd, VT_RELDISP, 1 as libc::c_int) };
        if ret < 0 {
            return Err(anyhow!(
                "VT_RELDISP(1) failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        self.active = false;
        info!("VT released");
        Ok(())
    }

    /// Also needed when release restored text mode but VT_RELDISP failed.
    pub fn enable_graphics(&self) -> Result<()> {
        if ORIGINAL_KEYBOARD_MODE.load(Ordering::Relaxed) >= 0 {
            self.apply_input_mode(self.kernel_input)?;
        }
        if unsafe { libc::ioctl(self.tty_fd, KDSETMODE, KD_GRAPHICS) } < 0 {
            return Err(std::io::Error::last_os_error()).context("Cannot restore graphics mode");
        }
        unsafe { libc::tcflush(self.tty_fd, libc::TCIFLUSH) };
        Ok(())
    }

    pub fn ack_acquire(&mut self) -> Result<()> {
        let ret = unsafe { libc::ioctl(self.tty_fd, VT_RELDISP, VT_ACKACQ) };
        if ret < 0 {
            return Err(anyhow!(
                "VT_RELDISP(VT_ACKACQ) failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        self.active = true;
        info!("VT acquired");
        Ok(())
    }

    /// Request switch to another VT
    ///
    /// This triggers a VT switch by calling VT_ACTIVATE.
    /// The kernel will send SIGUSR2 to us, and we should handle it
    /// in the event loop by calling ack_release().
    pub fn switch_to(&self, target: u16) -> Result<()> {
        info!("Requesting switch to VT{}", target);
        let ret = unsafe { libc::ioctl(self.tty_fd, VT_ACTIVATE, target as libc::c_int) };
        if ret < 0 {
            return Err(anyhow!(
                "VT_ACTIVATE({}) failed: {}",
                target,
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    /// Check if VT is currently active using VT_GETSTATE
    pub fn is_focused(&self) -> bool {
        query_active_vt(self.tty_fd)
            .map(|active| active == self.target_vt)
            .unwrap_or(false)
    }
}

impl Drop for VtSwitcher {
    fn drop(&mut self) {
        self.restore_keyboard();
        ORIGINAL_KEYBOARD_MODE.store(-1, Ordering::Relaxed);
        // Clear panic recovery fd (we're cleaning up properly)
        PANIC_RECOVERY_TTY_FD.store(-1, Ordering::Relaxed);

        // Restore original keyboard mode (KD_TEXT)
        let ret = unsafe { libc::ioctl(self.tty_fd, KDSETMODE, self.original_kd_mode) };
        if ret < 0 {
            warn!(
                "Failed to restore KD mode: {}",
                std::io::Error::last_os_error()
            );
        } else {
            info!("Restored KD_TEXT mode");
        }

        // Reset to VT_AUTO mode
        let mode = VtMode {
            mode: VT_AUTO,
            waitv: 0,
            relsig: 0,
            acqsig: 0,
            frsig: 0,
        };

        let ret = unsafe { libc::ioctl(self.tty_fd, VT_SETMODE, &mode) };
        if ret < 0 {
            warn!(
                "Failed to reset VT to VT_AUTO: {}",
                std::io::Error::last_os_error()
            );
        }

        // Restore original signal mask
        if let Err(e) = self.old_sigmask.thread_set_mask() {
            warn!("Failed to restore signal mask: {}", e);
        }

        unsafe { libc::close(self.tty_fd) };
        info!("VT switcher cleaned up");
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // A duplicated libseat descriptor shares the daemon's file description.
        if self.seat_managed { return; }
        unsafe {
            libc::ioctl(self.file.as_raw_fd(), drm_ioctl::DRM_IOCTL_DROP_MASTER);
        }
    }
}

// ============================================================================
// Public VT utility functions (used by both seatd and non-seatd code paths)
// ============================================================================

/// Get VT number from stdin (for systemd TTYPath integration)
///
/// This reads the VT number from stdin's tty device.
/// When systemd starts a service with TTYPath=/dev/ttyN, stdin will be
/// connected to that tty, allowing us to determine the target VT.
pub fn get_target_vt() -> Option<u16> {
    // A real numbered stdin is stronger evidence than inherited metadata.
    if let Some(vt) = stdin_vt() { return Some(vt); }
    // Use the systemd instance if present (e.g., bcon@tty2.service -> "tty2")
    if let Ok(instance) = std::env::var("SYSTEMD_INSTANCE") {
        if let Some(num_str) = instance.strip_prefix("tty") {
            if let Ok(vt) = num_str.parse::<u16>() {
                if vt >= 1 && vt <= 63 {
                    return Some(vt);
                }
            }
        }
    }

    // Fallback: parse SYSTEMD_UNIT if instance isn't available
    if let Ok(unit) = std::env::var("SYSTEMD_UNIT") {
        // Example: "bcon@tty2.service"
        if let Some(at) = unit.find('@') {
            let rest = &unit[at + 1..];
            if let Some(dot) = rest.find('.') {
                let inst = &rest[..dot];
                if let Some(num_str) = inst.strip_prefix("tty") {
                    if let Ok(vt) = num_str.parse::<u16>() {
                        if vt >= 1 && vt <= 63 {
                            return Some(vt);
                        }
                    }
                }
            }
        }
    }

    // Try ttyname first
    let tty_path = unsafe {
        let ptr = libc::ttyname(0);
        if ptr.is_null() {
            None
        } else {
            Some(std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned())
        }
    };

    if let Some(path) = &tty_path {
        debug!("stdin TTY: {}", path);
        if let Some(num_str) = path.strip_prefix("/dev/tty") {
            if let Ok(vt) = num_str.parse::<u16>() {
                if vt >= 1 && vt <= 63 {
                    return Some(vt);
                }
            }
        }
    }

    None
}

/// Identify a numbered Linux console from the descriptor alone.
pub fn stdin_vt() -> Option<u16> {
    let mut stat_buf: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(0, &mut stat_buf) } < 0 {
        return None;
    }

    let major = libc::major(stat_buf.st_rdev);
    let minor = libc::minor(stat_buf.st_rdev);

    debug!("stdin device: major={}, minor={}", major, minor);

    // tty1-tty63 is major=4, minor=1-63
    if stat_buf.st_mode & libc::S_IFMT == libc::S_IFCHR && major == 4 && (1..=63).contains(&minor) {
        Some(minor as u16)
    } else {
        None
    }
}

/// Reflect actual local input only on our own foreground controlling VT.
pub fn record_console_input() -> std::io::Result<()> {
    use nix::sys::stat::fstat;
    let fd = libc::STDIN_FILENO;
    let Some(vt) = stdin_vt() else { return Ok(()) };
    let stat = fstat(fd).map_err(std::io::Error::from)?;
    // SAFETY: fd is the existing stdin. No path lookup or permission changes.
    unsafe {
        if libc::geteuid() == 0 || stat.st_uid != libc::geteuid()
            || libc::tcgetpgrp(fd) != libc::getpgrp()
            || query_active_vt(fd).ok() != Some(vt) { return Ok(()); }
        let times = [
            libc::timespec { tv_sec: 0, tv_nsec: libc::UTIME_NOW },
            libc::timespec { tv_sec: 0, tv_nsec: libc::UTIME_OMIT },
        ];
        if libc::futimens(fd, times.as_ptr()) < 0 { return Err(std::io::Error::last_os_error()); }
    }
    Ok(())
}

/// Get currently active VT number
pub fn get_active_vt() -> Option<u16> {
    // First try sysfs (no special permissions required)
    if let Ok(content) = std::fs::read_to_string("/sys/class/tty/tty0/active") {
        // Content is like "tty2\n"
        if let Some(num_str) = content.trim().strip_prefix("tty") {
            if let Ok(vt) = num_str.parse::<u16>() {
                return Some(vt);
            }
        }
    }

    let tty = File::open("/dev/tty0").ok()?;
    query_active_vt(tty.as_raw_fd()).ok()
}

/// Check if specified VT is currently active
pub fn is_vt_active(target_vt: u16) -> bool {
    get_active_vt()
        .map(|active| active == target_vt)
        .unwrap_or(false)
}

/// Wait for specified VT to become active (blocking)
///
/// This blocks until the target VT becomes the active console.
/// Returns Ok(()) when the VT becomes active, or Err if waiting fails.
pub fn wait_for_vt(target_vt: u16) -> anyhow::Result<()> {
    // Open /dev/tty0 for ioctl
    let tty0 =
        std::ffi::CString::new("/dev/tty0").map_err(|_| anyhow::anyhow!("Invalid tty path"))?;
    let fd = unsafe { libc::open(tty0.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(anyhow::anyhow!(
            "Cannot open /dev/tty0: {}",
            std::io::Error::last_os_error()
        ));
    }

    info!("Waiting for VT{} to become active...", target_vt);

    loop {
        let ret = unsafe { libc::ioctl(fd, VT_WAITACTIVE, target_vt as libc::c_int) };
        if ret >= 0 {
            break;
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EINTR) {
            // Interrupted by signal - check if we should exit
            if shutdown_requested() {
                info!("Shutdown signal received during VT_WAITACTIVE, exiting");
                unsafe { libc::close(fd) };
                return Err(anyhow::anyhow!(
                    "VT_WAITACTIVE interrupted by shutdown signal"
                ));
            }
            continue;
        }
        unsafe { libc::close(fd) };
        return Err(anyhow::anyhow!("VT_WAITACTIVE failed: {}", err));
    }

    unsafe { libc::close(fd) };
    info!("VT{} is now active", target_vt);
    Ok(())
}

/// Get connector priority for display selection
///
/// When prefer_external is true, external connectors are prioritized.
/// Lower number = higher priority.
pub(super) fn connector_priority(interface: connector::Interface, prefer_external: bool) -> i32 {
    use connector::Interface;

    if prefer_external {
        // External monitors first
        match interface {
            Interface::HDMIA | Interface::HDMIB => 10,
            Interface::DisplayPort => 20,
            Interface::DVID | Interface::DVII | Interface::DVIA => 30,
            Interface::VGA => 40,
            // Internal displays last
            Interface::EmbeddedDisplayPort => 100, // eDP (laptop internal)
            Interface::LVDS => 110,
            Interface::DSI => 120,
            // Other/unknown
            _ => 50,
        }
    } else {
        // First connected wins (no preference)
        0
    }
}

/// Check if connector is external (not internal laptop display)
pub fn is_external_connector(interface: connector::Interface) -> bool {
    use connector::Interface;
    matches!(
        interface,
        Interface::HDMIA
            | Interface::HDMIB
            | Interface::DisplayPort
            | Interface::DVID
            | Interface::DVII
            | Interface::DVIA
            | Interface::VGA
    )
}

/// Check if connector is internal (laptop built-in display)
pub fn is_internal_connector(interface: connector::Interface) -> bool {
    use connector::Interface;
    matches!(
        interface,
        Interface::EmbeddedDisplayPort | Interface::LVDS | Interface::DSI
    )
}
