//! DRM/KMS display management

pub mod atomic;
pub mod cursor;
pub mod device;
pub mod display;
pub mod hdr;
#[cfg(target_os = "linux")]
pub mod hotplug;
pub mod ioctl_helpers;
pub mod output;
pub mod profiles;
pub mod scanout;
pub mod video;

#[allow(unused_imports)]
pub use device::{
    get_active_vt, get_target_vt, is_vt_active, setup_panic_hook, setup_signal_handlers,
    shutdown_requested, wait_for_vt, Device, VtEvent, VtSwitcher,
};
pub use cursor::HardwareCursor;
pub use display::{set_crtc, DisplayConfig, DrmFramebuffer, SavedCrtc};
// HDR types exported for public API (future use)
#[allow(unused_imports)]
pub use hdr::{HdrCapabilities, HdrOutputMetadata};
#[cfg(target_os = "linux")]
pub use hotplug::HotplugMonitor;
// Hotplug types exported for public API
#[cfg(target_os = "linux")]
#[allow(unused_imports)]
pub use hotplug::{ConnectorChanges, ConnectorSnapshot, HotplugEvent};
