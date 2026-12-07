//! Utility functions shared across bcon
//!
//! Common helpers that don't fit in specialized modules.

pub mod color;

/// Undo bcon's signalfd mask in a child before exec. Keep other inherited
/// signal choices made by the caller. This only uses async-signal-safe calls.
pub fn unblock_vt_signals() -> std::io::Result<()> {
    unsafe {
        let mut mask = std::mem::zeroed();
        libc::sigemptyset(&mut mask);
        libc::sigaddset(&mut mask, libc::SIGUSR1);
        libc::sigaddset(&mut mask, libc::SIGUSR2);
        if libc::sigprocmask(libc::SIG_UNBLOCK, &mask, std::ptr::null_mut()) < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}
