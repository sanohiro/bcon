//! Keyboard input
//!
//! Set console TTY stdin to raw mode and
//! read keystrokes non-blocking.
//! Kernel VT layer handles scancode to character conversion,
//! so we get normal ASCII keys and escape sequences (arrow keys, etc.).

use anyhow::{anyhow, Result};
use log::info;
use nix::fcntl::{fcntl, FcntlArg, OFlag};
use nix::sys::termios::{self, Termios};
use std::os::fd::{AsRawFd, BorrowedFd};

// The panic hook also runs in release builds configured with panic=abort.
static STDIN_RESTORE: std::sync::Mutex<Option<(libc::termios, i32)>> = std::sync::Mutex::new(None);

pub fn restore_stdin_on_panic() {
    if let Ok(state) = STDIN_RESTORE.try_lock() {
        if let Some((settings, flags)) = state.as_ref() {
            unsafe {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, settings);
                libc::fcntl(libc::STDIN_FILENO, libc::F_SETFL, *flags);
            }
        }
    }
}

/// Keyboard input management
pub struct Keyboard {
    /// stdin file descriptor
    fd: i32,
    /// Original termios settings (for restoration)
    orig_termios: Termios,
    orig_flags: OFlag,
}

impl Keyboard {
    /// Initialize keyboard input by setting TTY to raw mode
    pub fn new() -> Result<Self> {
        Self::from_fd(std::io::stdin().as_raw_fd())
    }

    fn from_fd(fd: i32) -> Result<Self> {
        let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };

        // Save original settings
        let orig_termios =
            termios::tcgetattr(borrowed).map_err(|e| anyhow!("tcgetattr failed: {}", e))?;

        // Set to raw mode
        let mut raw = orig_termios.clone();
        termios::cfmakeraw(&mut raw);
        let orig_flags = OFlag::from_bits_truncate(fcntl(fd, FcntlArg::F_GETFL)?);
        if fd == libc::STDIN_FILENO {
            *STDIN_RESTORE.lock().unwrap() = Some((orig_termios.clone().into(), orig_flags.bits()));
        }
        // Construct the guard before changing the shared terminal state.
        let keyboard = Self {
            fd,
            orig_termios,
            orig_flags,
        };
        termios::tcsetattr(borrowed, termios::SetArg::TCSAFLUSH, &raw)
            .map_err(|e| anyhow!("tcsetattr failed: {}", e))?;
        fcntl(fd, FcntlArg::F_SETFL(orig_flags | OFlag::O_NONBLOCK))?;

        info!("Keyboard initialized (raw mode)");
        Ok(keyboard)
    }

    /// Read key input non-blocking
    ///
    /// Returns number of bytes read if data available.
    /// Returns Ok(0) if no data available.
    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        match nix::unistd::read(self.fd, buf) {
            Ok(n) => Ok(n),
            Err(nix::errno::Errno::EAGAIN) => Ok(0),
            Err(e) => Err(anyhow!("Keyboard read error: {}", e)),
        }
    }
}

impl Keyboard {
    pub fn discard_input(&self) {
        // SAFETY: the keyboard owns this descriptor throughout the flush.
        let fd = unsafe { BorrowedFd::borrow_raw(self.fd) };
        let _ = termios::tcflush(fd, termios::FlushArg::TCIFLUSH);
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        // Restore original termios settings
        let borrowed = unsafe { BorrowedFd::borrow_raw(self.fd) };
        let _ = termios::tcsetattr(borrowed, termios::SetArg::TCSAFLUSH, &self.orig_termios);
        let _ = fcntl(self.fd, FcntlArg::F_SETFL(self.orig_flags));
        if self.fd == libc::STDIN_FILENO { STDIN_RESTORE.lock().unwrap().take(); }
        info!("Keyboard settings restored");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsFd;

    #[test]
    fn dropping_keyboard_restores_shared_pty_settings() {
        let pty = nix::pty::openpty(None, None).unwrap();
        let fd = pty.slave.as_raw_fd();
        let before = termios::tcgetattr(pty.slave.as_fd()).unwrap();
        let flags = fcntl(fd, FcntlArg::F_GETFL).unwrap();
        let keyboard = Keyboard::from_fd(fd).unwrap();
        assert_ne!(fcntl(fd, FcntlArg::F_GETFL).unwrap() & libc::O_NONBLOCK, 0);
        drop(keyboard);
        assert_eq!(fcntl(fd, FcntlArg::F_GETFL).unwrap(), flags);
        assert_eq!(termios::tcgetattr(pty.slave.as_fd()).unwrap(), before);
    }
}
