//! Keyboard input
//!
//! Set console TTY stdin to raw mode and
//! read keystrokes non-blocking.
//! Kernel VT layer handles scancode to character conversion,
//! so we get normal ASCII keys and escape sequences (arrow keys, etc.).

use anyhow::{anyhow, Result};
use log::info;
use nix::fcntl::{fcntl, FcntlArg, OFlag};
use nix::sys::signal::{SigSet, SigmaskHow, Signal};
use nix::sys::termios::{self, Termios};
use std::os::fd::{AsRawFd, BorrowedFd};

// The panic hook also runs in release builds configured with panic=abort.
static STDIN_RESTORE: std::sync::Mutex<Option<(libc::termios, i32)>> = std::sync::Mutex::new(None);

fn restore_termios(fd: i32, settings: &libc::termios, flush: bool) {
    // The shell may reclaim the foreground before bcon handles SIGHUP.
    // tcsetattr would then stop the entire process group with SIGTTOU.
    let mut mask = SigSet::empty();
    mask.add(Signal::SIGTTOU);
    let Ok(previous) = mask.thread_swap_mask(SigmaskHow::SIG_BLOCK) else { return };
    // Never flush input meant for the new foreground group.
    let action = if flush && nix::unistd::tcgetpgrp(fd) == Ok(nix::unistd::getpgrp()) {
        libc::TCSAFLUSH
    } else {
        libc::TCSANOW
    };
    // SAFETY: settings was saved from this descriptor and lives through the call.
    unsafe { libc::tcsetattr(fd, action, settings); }
    let _ = previous.thread_set_mask();
}

pub fn restore_stdin_on_panic() {
    if let Ok(state) = STDIN_RESTORE.try_lock() {
        if let Some((settings, flags)) = state.as_ref() {
            restore_termios(libc::STDIN_FILENO, settings, false);
            unsafe {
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
        loop {
            match nix::unistd::read(self.fd, buf) {
                Ok(n) => return Ok(n),
                Err(nix::errno::Errno::EINTR) => continue,
                Err(nix::errno::Errno::EAGAIN) => return Ok(0),
                Err(e) => return Err(anyhow!("Keyboard read error: {}", e)),
            }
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
        restore_termios(self.fd, &self.orig_termios.clone().into(), true);
        let _ = fcntl(self.fd, FcntlArg::F_SETFL(self.orig_flags));
        if self.fd == libc::STDIN_FILENO { STDIN_RESTORE.lock().unwrap_or_else(|e| e.into_inner()).take(); }
        info!("Keyboard settings restored");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsFd;

    #[test]
    fn requires_pty_restore_after_foreground_handoff() {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        // Run job control in a separate session, never on the test runner's TTY.
        const CHILD: &str = "BCON_TEST_TTY_HANDOFF_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let pty = nix::pty::openpty(None, None).unwrap();
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            cmd.args(["--exact", "input::keyboard::tests::requires_pty_restore_after_foreground_handoff"])
                .env(CHILD, "1")
                .stdin(pty.slave);
            // SAFETY: the child only uses syscalls on its private PTY before exec.
            unsafe {
                cmd.pre_exec(|| {
                    nix::unistd::setsid()?;
                    if libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    libc::signal(libc::SIGTTOU, libc::SIG_DFL);
                    Ok(())
                });
            }
            assert!(cmd.status().unwrap().success());
            return;
        }

        let mut mask = SigSet::empty();
        mask.add(Signal::SIGTTOU);
        mask.thread_unblock().unwrap();
        let stdin = std::io::stdin();
        let before = termios::tcgetattr(stdin.as_fd()).unwrap();
        let keyboard = Keyboard::new().unwrap();
        // Keep another group in the foreground until restoration finishes.
        let mut other = Command::new("cat")
            .process_group(0)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let group = nix::unistd::Pid::from_raw(other.id() as i32);
        nix::unistd::tcsetpgrp(0, group).unwrap();
        drop(keyboard);
        let restored = termios::tcgetattr(stdin.as_fd()).unwrap();
        other.wait().unwrap();
        assert_eq!(restored, before);
        assert!(!SigSet::thread_get_mask().unwrap().contains(Signal::SIGTTOU));
    }

    #[test]
    fn requires_pty_dropping_keyboard_restores_shared_pty_settings() {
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
