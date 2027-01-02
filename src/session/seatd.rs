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
    /// The connection to the seat daemon, the same one for the whole session
    fd: Option<RawFd>,
    /// The last dispatch found nothing and libseat has not been called since.
    settled: bool,
    /// Shared state (kept for callback lifetime)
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
            settled: false,
            fd: None,
        })
    }

    pub fn defer_disable_until_suspended(&mut self) {
        self.state.borrow_mut().defer_disable = true;
    }

    pub fn ack_disable(&mut self) {
        self.settled = false;
        if let Err(e) = self.seat.disable() {
            warn!("libseat: failed to disable seat: {e}");
        }
    }

    /// Get the seat name
    pub fn name(&mut self) -> &str {
        self.seat.name()
    }

    /// Check if session is currently active
    pub fn is_active(&self) -> bool {
        self.state.borrow().active
    }

    /// Get pollable file descriptor for event loop integration
    pub fn get_fd(&mut self) -> Result<RawFd> {
        if let Some(fd) = self.fd { return Ok(fd); }
        let fd = self.seat.get_fd().context("Failed to get seat fd")?.as_raw_fd();
        self.fd = Some(fd);
        Ok(fd)
    }

    /// Dispatch pending events. `quiet` says that the descriptor has just been
    /// polled and has nothing to read.
    ///
    /// Returns true if events were processed
    pub fn dispatch(&mut self, quiet: bool) -> Result<bool> {
        self.drain_closes();
        // Calls to libseat can leave messages in its own queue.
        if quiet && self.settled { return Ok(false); }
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
            check_connection(self.get_fd()?)?;
        }
        self.settled = !processed;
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
        self.settled = false;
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
            self.settled = false;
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
    pub fn switch_session(&mut self, session: i32) -> Result<()> {
        self.settled = false;
        self.seat
            .switch_session(session)
            .with_context(|| format!("Failed to switch to session {}", session))?;
        Ok(())
    }
}

fn check_connection(socket: RawFd) -> Result<()> {
    let mut fd = libc::pollfd { fd: socket, events: 0, revents: 0 };
    // SAFETY: poll gets one valid pollfd and does not retain it.
    unsafe { libc::poll(&mut fd, 1, 0) };
    anyhow::ensure!(fd.revents & (libc::POLLHUP | libc::POLLERR) == 0, "Seat connection closed");
    Ok(())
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

    #[test]
    fn a_closed_seat_socket_is_an_error() {
        let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
        check_connection(client.as_raw_fd()).unwrap();
        drop(server);
        assert!(check_connection(client.as_raw_fd()).is_err());
    }

    // Requires a running seatd or logind and permission to open a session.
    #[test]
    #[ignore]
    fn test_open_session() {
        let session = SeatSession::open();
        assert!(session.is_ok(), "Failed to open seat session");
    }
}
