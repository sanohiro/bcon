//! libseat session backend
//!
//! Provides rootless DRM/input access via seatd or logind.

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc;

use anyhow::{Context, Result};
use libseat::{Seat, SeatEvent, SeatRef};
use log::{info, warn};

/// Session event from libseat
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEvent {
    /// Session enabled (VT acquired)
    Enable,
    /// Session disabled (VT released)
    Disable { needs_ack: bool },
}

/// Shared state for libseat callback
struct SeatState {
    /// Event sender
    event_tx: mpsc::Sender<SessionEvent>,
    /// Is session currently active?
    active: bool,
    defer_disable: bool,
}

/// libseat session manager
pub struct SeatSession {
    /// libseat handle
    seat: Seat,
    /// Shared state (kept for callback lifetime)
    #[allow(dead_code)]
    state: Rc<RefCell<SeatState>>,
    /// Event receiver
    event_rx: mpsc::Receiver<SessionEvent>,
    // A consumer owns the duplicate. Keep the original live for libseat's release.
    devices: HashMap<RawFd, libseat::Device>,
    close_tx: mpsc::Sender<OwnedFd>,
    release_failed: bool,
    close_rx: mpsc::Receiver<OwnedFd>,
}

impl SeatSession {
    /// Open a new seat session
    pub fn open() -> Result<Self> {
        let (event_tx, event_rx) = mpsc::channel();

        let state = Rc::new(RefCell::new(SeatState {
            event_tx,
            active: false,
            defer_disable: false,
        }));

        let state_clone = state.clone();

        let mut seat = Seat::open(move |seat_ref: &mut SeatRef, event: SeatEvent| {
            let mut state = state_clone.borrow_mut();
            match event {
                SeatEvent::Enable => {
                    info!("libseat: session enabled");
                    state.active = true;
                    let _ = state.event_tx.send(SessionEvent::Enable);
                }
                SeatEvent::Disable => {
                    info!("libseat: session disabled");
                    state.active = false;
                    let needs_ack = state.defer_disable;
                    if !needs_ack {
                        if let Err(e) = seat_ref.disable() {
                            warn!("libseat: failed to disable seat: {e}");
                        }
                    }
                    let _ = state.event_tx.send(SessionEvent::Disable { needs_ack });
                }
            }
        })
        .context("Failed to open libseat session")?;

        info!("libseat: opened seat '{}'", seat.name());

        let (close_tx, close_rx) = mpsc::channel();
        Ok(Self {
            close_tx,
            release_failed: false,
            close_rx,
            seat,
            state,
            event_rx,
            devices: HashMap::new(),
        })
    }

    pub fn defer_disable_until_suspended(&mut self) {
        self.state.borrow_mut().defer_disable = true;
    }

    pub fn ack_disable(&mut self) {
        if let Err(e) = self.seat.disable() {
            warn!("libseat: failed to disable seat: {e}");
        }
    }

    /// Get the seat name
    #[allow(dead_code)]
    pub fn name(&mut self) -> &str {
        self.seat.name()
    }

    /// Check if session is currently active
    #[allow(dead_code)]
    pub fn is_active(&self) -> bool {
        self.state.borrow().active
    }

    /// Get pollable file descriptor for event loop integration
    #[allow(dead_code)]
    pub fn get_fd(&mut self) -> Result<RawFd> {
        let borrowed_fd = self.seat.get_fd().context("Failed to get seat fd")?;
        Ok(borrowed_fd.as_raw_fd())
    }

    /// Dispatch pending events (call when fd is readable)
    ///
    /// Returns true if events were processed
    pub fn dispatch(&mut self) -> Result<bool> {
        self.drain_closes();
        let mut processed = false;
        // Drain queued logind messages before classifying a failed presentation.
        // Bound each batch so continuous device activity cannot starve input.
        for _ in 0..64 {
            match self.seat.dispatch(0) {
                Ok(0) => break,
                Ok(_) => processed = true,
                Err(err) if err.0 == libc::EINTR => continue,
                Err(err) if err.0 == libc::EAGAIN => break,
                Err(err) => return Err(err).context("Failed to dispatch seat events"),
            }
        }
        // libseat reports a closed seatd connection as "no events". Without
        // this, the socket stays readable and wakes the main loop forever.
        if !processed {
            let mut fd = libc::pollfd { fd: self.get_fd()?, events: 0, revents: 0 };
            // SAFETY: one descriptor owned by the open seat, no blocking.
            unsafe { libc::poll(&mut fd, 1, 0) };
            anyhow::ensure!(fd.revents & (libc::POLLHUP | libc::POLLERR) == 0, "Seat connection closed");
        }
        Ok(processed)
    }

    /// Try to receive a session event (non-blocking)
    pub fn try_recv_event(&self) -> Option<SessionEvent> {
        self.event_rx.try_recv().ok()
    }

    /// Open a device (DRM or evdev)
    ///
    pub fn open_device<P: AsRef<Path>>(&mut self, path: P) -> Result<OwnedFd> {
        // libseat converts the path to a UTF-8 CString internally.
        anyhow::ensure!(path.as_ref().to_str().is_some_and(|s| !s.contains('\0')), "Invalid seat device path");
        let device = self
            .seat
            .open_device(&path)
            .with_context(|| format!("Failed to open {}", path.as_ref().display()))?;
        let fd = match device.as_fd().try_clone_to_owned() {
            Ok(fd) => fd,
            Err(err) => {
                Self::release(&mut self.seat, device);
                return Err(err.into());
            }
        };
        if let Some(stale) = self.devices.insert(fd.as_raw_fd(), device) {
            Self::release(&mut self.seat, stale);
        }
        Ok(fd)
    }

    pub fn close_queue(&self) -> mpsc::Sender<OwnedFd> {
        self.close_tx.clone()
    }

    fn drain_closes(&mut self) {
        while let Ok(fd) = self.close_rx.try_recv() {
            self.close_device(fd);
        }
    }

    pub fn close_device(&mut self, fd: OwnedFd) {
        if let Some(device) = self.devices.remove(&fd.as_raw_fd()) {
            self.release_failed |= !Self::release(&mut self.seat, device);
        }
    }

    pub fn take_release_failure(&mut self) -> bool {
        std::mem::take(&mut self.release_failed)
    }

    fn release(seat: &mut Seat, device: libseat::Device) -> bool {
        // logind needs a valid original FD during ReleaseDevice. libseat releases
        // the registration; closing the returned descriptor is the caller's job.
        let raw = device.as_fd().as_raw_fd();
        let result = seat.close_device(device);
        if let Err(e) = &result {
            warn!("libseat: failed to release device: {e}");
        }
        let _ = nix::unistd::close(raw);
        result.is_ok()
    }

    /// Request VT switch to another session
    #[allow(dead_code)]
    pub fn switch_session(&mut self, session: i32) -> Result<()> {
        self.seat
            .switch_session(session)
            .with_context(|| format!("Failed to switch to session {}", session))?;
        Ok(())
    }
}

impl Drop for SeatSession {
    fn drop(&mut self) {
        self.drain_closes();
        info!("libseat: closing session");
        for (_, device) in self.devices.drain() {
            Self::release(&mut self.seat, device);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Note: These tests require seatd or logind to be running
    // and the user to have appropriate permissions.
    // Skip in CI environment.

    #[test]
    #[ignore = "requires root and the seatd program"]
    fn a_stopped_seatd_is_an_error() {
        let socket = "/run/seatd.sock";
        let mut daemon = std::process::Command::new("seatd").env("SEATD_VTBOUND", "0").spawn().unwrap();
        std::env::set_var("LIBSEAT_BACKEND", "seatd");
        let wait = || std::thread::sleep(std::time::Duration::from_millis(20));
        for _ in 0..100 {
            if Path::new(socket).exists() { break; }
            wait();
        }
        let mut session = SeatSession::open().unwrap();
        for _ in 0..10 { session.dispatch().unwrap(); }
        assert!(session.is_active());
        daemon.kill().unwrap();
        daemon.wait().unwrap();
        let mut failed = false;
        for _ in 0..50 {
            failed = session.dispatch().is_err();
            if failed { break; }
            wait();
        }
        let _ = std::fs::remove_file(socket);
        assert!(failed);
    }

    #[test]
    #[ignore]
    fn test_open_session() {
        let session = SeatSession::open();
        assert!(session.is_ok(), "Failed to open seat session");
    }
}
