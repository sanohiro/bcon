//! PTY (pseudo-terminal) management
//!
//! Creates a PTY pair and starts the login program or shell on its slave.
//! Provides master side read/write and terminal size setting.

#![allow(dead_code)]

pub mod session;

use crate::utils::trusted_text;
use anyhow::{anyhow, ensure, Context, Result};
use log::info;
use nix::fcntl::OFlag;
#[cfg(not(target_os = "linux"))]
use nix::fcntl::{fcntl, FcntlArg, FdFlag};
use nix::pty::{OpenptyResult, Winsize};
use nix::sys::wait::{waitpid, WaitPidFlag};
use nix::unistd::{Pid, Uid, User};
use std::io;
use std::mem::ManuallyDrop;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::process::Command;

/// Open both ends close-on-exec at creation, including during concurrent IME startup.
#[cfg(target_os = "linux")]
fn open_pty(size: &Winsize) -> Result<OpenptyResult> {
    use nix::pty::{grantpt, posix_openpt, unlockpt};
    use std::os::fd::{FromRawFd, IntoRawFd};
    use std::os::unix::fs::OpenOptionsExt;

    let flags = OFlag::O_RDWR | OFlag::O_NOCTTY | OFlag::O_CLOEXEC;
    let master = posix_openpt(flags | OFlag::O_NONBLOCK)?;
    grantpt(&master)?;
    unlockpt(&master)?;
    let peer = unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCGPTPEER, flags.bits()) };
    let slave = if peer >= 0 {
        unsafe { OwnedFd::from_raw_fd(peer) }
    } else {
        // TIOCGPTPEER was introduced in Linux 4.13.
        let err = io::Error::last_os_error();
        if !matches!(
            err.raw_os_error(),
            Some(libc::EINVAL | libc::ENOTTY | libc::EIO)
        ) {
            return Err(err.into());
        }
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY)
            .open(nix::pty::ptsname_r(&master)?)?
            .into()
    };
    if unsafe { libc::ioctl(slave.as_raw_fd(), libc::TIOCSWINSZ, size) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(OpenptyResult {
        master: unsafe { OwnedFd::from_raw_fd(master.into_raw_fd()) },
        slave,
    })
}

#[cfg(not(target_os = "linux"))]
fn open_pty(size: &Winsize) -> Result<OpenptyResult> {
    let pty = nix::pty::openpty(Some(size), None)?;
    for fd in [&pty.master, &pty.slave] {
        fcntl(fd.as_raw_fd(), FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
    }
    let flags = OFlag::from_bits_truncate(fcntl(pty.master.as_raw_fd(), FcntlArg::F_GETFL)?);
    fcntl(
        pty.master.as_raw_fd(),
        FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK),
    )?;
    Ok(pty)
}

// Called in the child after its slave PTY becomes stdin and before exec.
fn prepare_child_tty() -> io::Result<()> {
    unsafe {
        nix::unistd::setsid()?;
        if libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY, 0) < 0 {
            return Err(io::Error::last_os_error());
        }
        // exec preserves ignored signals and the calling thread's mask.
        // A launcher must not disable job control or Ctrl-C in the new PTY.
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = libc::SIG_DFL;
        libc::sigemptyset(&mut action.sa_mask);
        for sig in [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM,
                    libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU, libc::SIGWINCH,
                    libc::SIGCHLD, libc::SIGPIPE, libc::SIGUSR1, libc::SIGUSR2] {
            if libc::sigaction(sig, &action, std::ptr::null_mut()) < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        if libc::sigprocmask(libc::SIG_SETMASK, &action.sa_mask, std::ptr::null_mut()) < 0 {
            return Err(io::Error::last_os_error());
        }
        #[cfg(target_os = "linux")]
        {
            let mut settings = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut settings) < 0 {
                return Err(io::Error::last_os_error());
            }
            settings.c_iflag |= libc::IUTF8;
            if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &settings) < 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

fn login_command() -> Command {
    let mut cmd = Command::new("/bin/login");
    cmd.arg0("login").arg("-p");
    login_environment(cmd)
}

fn interactive_login(env: &[(&str, &str)]) -> (Command, Option<std::os::unix::net::UnixListener>) {
    // Re-exec outside pre_exec so the parent can render and service the VT.
    // The RPM service uses a dedicated SELinux entry point instead.
    if !env.contains(&("XDG_SEAT", "seat0")) {
        return (login_command(), None);
    }
    // A confined service may be unable to stat selinuxfs. Only a definite
    // absence permits the generic prompt and shared-shell path.
    if matches!(std::path::Path::new("/sys/fs/selinux/enforce").try_exists(), Ok(false)) {
        let mut cmd = Command::new("/proc/self/exe");
        cmd.arg("--console-prompt");
        let mut cmd = login_environment(cmd);
        let listener = if session::available() {
            session::listen(&mut cmd).inspect_err(|e| log::warn!("Shared login unavailable: {e}")).ok()
        } else { None };
        return (cmd, listener);
    }
    // Only the verified primary console can claim a seat. Older RPMs
    // without the entry point keep their original direct login path.
    const ENTRY: &str = "/usr/libexec/bcon-login";
    if std::path::Path::new(ENTRY).is_file() {
        if let Some(vt) = crate::drm::device::stdin_vt() {
            let mut cmd = Command::new(ENTRY);
            cmd.arg(vt.to_string());
            return (login_environment(cmd), None);
        }
    }
    (login_command(), None)
}

fn login_name(line: &[u8]) -> Option<&str> {
    let name = std::str::from_utf8(line.strip_suffix(b"\n")?).ok()?;
    if name.is_empty() || name.len() > 256 || name.starts_with('-')
        || name.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    Some(name)
}

/// Wait only for a name on a fresh canonical PTY. Running agetty directly
/// here selects its serial-line settings, disabling IEXTEN and ECHOCTL.
/// All authentication, including time limits, belongs to login and PAM.
pub fn console_prompt() -> Result<()> {
    use std::io::Write;
    ensure!(Uid::current().is_root() && Uid::effective().is_root(), "Expected the login service");
    ensure!(nix::unistd::isatty(0)?, "Expected a terminal");
    // SAFETY: PR_SET_NAME copies this constant string before returning.
    unsafe { libc::prctl(libc::PR_SET_NAME, c"bcon-prompt".as_ptr()) };
    let mut hostname = get_uname().nodename;
    hostname.retain(|ch| !ch.is_control());
    let mut line = [0u8; 4096];
    loop {
        print!("{hostname} login: ");
        io::stdout().flush()?;
        // One canonical read cannot prefetch the next line.
        let n = nix::unistd::read(0, &mut line)?;
        if n == 0 { return Ok(()); }
        let Some(name) = login_name(&line[..n]) else { continue };
        let mut cmd = login_command();
        session::configure_login(&mut cmd, name);
        for key in ["TERM", "TERM_PROGRAM", "COLORTERM", "XDG_SEAT", "XDG_VTNR"] {
            if let Some(value) = std::env::var_os(key) { cmd.env(key, value); }
        }
        return Err(cmd.args(["--", name]).exec()).context("Cannot start login");
    }
}

#[test]
fn only_a_complete_login_name_is_accepted() {
    assert_eq!(login_name(b"tester\n"), Some("tester"));
    for bad in [b"\n".as_slice(), b"test", b"-f\n", b" user\n", b"a\0b\n", b"a\tb\n"] {
        assert!(login_name(bad).is_none());
    }
}

fn login_environment(mut cmd: Command) -> Command {
    // Preserve the terminal identity added by spawn_command across PAM login.
    // Build the environment from scratch before asking login to preserve it.
    cmd.env_clear();
    for (key, value) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name == "LANG" || name == "LANGUAGE" || name.starts_with("LC_") { cmd.env(key, value); }
    }
    cmd
}

/// The socket bounds the backlog and applies backpressure only to this
/// reader. Closing the receiving end interrupts both poll and write_all.
fn relay_scroll(master: OwnedFd, mut tx: std::os::unix::net::UnixStream) {
    use std::io::{Read, Write};
    let mut fds = [
        libc::pollfd { fd: master.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        libc::pollfd { fd: tx.as_raw_fd(), events: 0, revents: 0 },
    ];
    let mut master = std::fs::File::from(master);
    let mut buf = [0; 65536];
    loop {
        let mut n = 0;
        while n < buf.len() {
            match master.read(&mut buf[n..]) {
                Ok(0) if n == 0 => return,
                Ok(0) => break,
                Ok(size) => n += size,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) if n == 0 && err.kind() != io::ErrorKind::WouldBlock => return,
                Err(_) => break,
            }
        }
        if n != 0 {
            if tx.write_all(&buf[..n]).is_err() { return; }
            continue;
        }
        // A quiet period ends the burst. The next read can go straight
        // to the PTY again. Both descriptors are owned for the whole poll.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, 50) };
        if ready <= 0 || fds[1].revents != 0 || fds[0].revents & libc::POLLIN == 0 { return; }
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum ChildState {
    Running,
    Exited,
    Failed,
}

/// PTY management structure
pub struct Pty {
    /// Master side file descriptor
    master: ManuallyDrop<OwnedFd>,
    relay: Option<std::os::unix::net::UnixStream>,
    short_reads: u8,
    reader: Option<std::thread::JoinHandle<()>>,
    listener: Option<std::os::unix::net::UnixListener>,
    shared: Option<session::Pane>,
    /// The direct child or the authenticated supervisor. Only direct
    /// children are signalled and waited for by the renderer.
    child_pid: Pid,
    state: std::cell::Cell<ChildState>,
    hung_up: std::cell::Cell<bool>,
    /// Process and UID the login user was last found in. While that process
    /// keeps that UID one status read confirms it, instead of the /proc walk
    /// for every input batch.
    login_uid: std::cell::Cell<Option<(i32, u32)>>,
    pending_input: std::cell::RefCell<std::collections::VecDeque<u8>>,
}

impl Pty {
    pub fn master_fd(&self) -> i32 {
        self.master.as_raw_fd()
    }

    /// Create PTY and spawn shell
    ///
    /// Specify initial terminal size with `cols`, `rows`.
    /// `term_env` sets the TERM environment variable.
    pub fn spawn(cols: u16, rows: u16, term_env: &str) -> Result<Self> {
        Self::spawn_with_pixels(cols, rows, 0, 0, term_env, &[])
    }

    /// Create PTY and spawn shell with extra environment variables
    pub fn spawn_with_env(
        cols: u16,
        rows: u16,
        term_env: &str,
        extra_env: &[(&str, &str)],
    ) -> Result<Self> {
        Self::spawn_with_pixels(cols, rows, 0, 0, term_env, extra_env)
    }

    /// Start a split for the authenticated account, using PAM login in service mode.
    pub fn spawn_as_user(
        winsize: Winsize,
        term_env: &str,
        extra_env: &[(&str, &str)],
        uid: u32,
        directory: Option<std::fs::File>,
    ) -> Result<Self> {
        let uid = Uid::from_raw(uid);
        let user = User::from_uid(uid)?.ok_or_else(|| anyhow!("Unknown user {uid}"))?;
        let euid = Uid::effective();
        ensure!(
            euid.is_root() || euid == uid,
            "Cannot start a shell for UID {uid} as UID {euid}"
        );

        let pty = open_pty(&winsize)?;
        if euid.is_root() {
            ensure!(!uid.is_root(), "Privileged panes require interactive login");
            // This UID was authenticated on the source PTY. Let login open a
            // fresh PAM session on the new tty (limits, accounting, logind).
            nix::sys::stat::fchmod(pty.slave.as_raw_fd(), nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR)?;
            nix::unistd::fchown(pty.slave.as_raw_fd(), Some(uid), None)?;
            let mut cmd = login_command();
            cmd.args(["-f", "--", &user.name]);
            unsafe { cmd.pre_exec(prepare_child_tty); }
            return Self::spawn_command(cmd, pty, term_env, extra_env);
        }
        let mut cmd = Command::new(&user.shell);
        let shell_name = user
            .shell
            .file_name()
            .unwrap_or_else(|| std::ffi::OsStr::new("sh"));
        cmd.arg0(format!("-{}", shell_name.to_string_lossy()))
            .env("HOME", &user.dir)
            .env("USER", &user.name)
            .env("LOGNAME", &user.name)
            .env("SHELL", &user.shell);

        let home = std::ffi::CString::new(user.dir.as_os_str().as_bytes())?;
        cmd.env_remove("PWD");
        // stdio is already attached to the slave. Command reports pre_exec and
        // exec errors to the parent; a failed credential change aborts the spawn.
        unsafe {
            cmd.pre_exec(move || {
                prepare_child_tty()?;
                // As before, allow login shells whose home is unavailable.
                if !directory.as_ref().is_some_and(|dir| libc::fchdir(dir.as_raw_fd()) == 0) {
                    libc::chdir(home.as_ptr());
                }
                Ok(())
            });
        }
        Self::spawn_command(cmd, pty, term_env, extra_env)
            .with_context(|| format!("Failed to start shell for UID {uid}"))
    }

    /// Create PTY and spawn shell (with pixel size)
    ///
    /// Specify initial terminal size with `cols`, `rows`,
    /// and pixel size with `xpixel`, `ypixel`.
    /// `term_env` sets the TERM environment variable.
    /// `extra_env` sets additional environment variables for the child process.
    pub fn spawn_with_pixels(
        cols: u16,
        rows: u16,
        xpixel: u16,
        ypixel: u16,
        term_env: &str,
        extra_env: &[(&str, &str)],
    ) -> Result<Self> {
        let winsize = Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: xpixel,
            ws_ypixel: ypixel,
        };

        let (mut cmd, listener) = if Uid::current().is_root() {
            interactive_login(extra_env)
        } else {
            let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
            let name = std::path::Path::new(&shell)
                .file_name()
                .unwrap_or("sh".as_ref());
            let mut cmd = Command::new(&shell);
            cmd.arg0(format!("-{}", name.to_string_lossy()));
            (cmd, None)
        };
        unsafe {
            cmd.pre_exec(prepare_child_tty);
        }
        let mut primary = Self::spawn_command(cmd, open_pty(&winsize)?, term_env, extra_env)?;
        primary.listener = listener;
        Ok(primary)
    }

    fn spawn_command(
        mut cmd: Command,
        pty: OpenptyResult,
        term_env: &str,
        extra_env: &[(&str, &str)],
    ) -> Result<Self> {
        if Uid::effective().is_root() {
            crate::utils::isolate_child_fds(&mut cmd)?;
        }
        let child = cmd
            .stdin(pty.slave.try_clone()?)
            .stdout(pty.slave.try_clone()?)
            .stderr(pty.slave)
            .env("TERM", term_env)
            .env("COLORTERM", "truecolor")
            .env("TERM_PROGRAM", "bcon")
            .envs(extra_env.iter().copied())
            .spawn()
            .context("Failed to start PTY child")?;
        let child_pid = Pid::from_raw(child.id() as i32);
        info!(
            "PTY spawned: pid={}, master_fd={}",
            child_pid,
            pty.master.as_raw_fd()
        );
        Ok(Self::from_master(pty.master, child_pid))
    }

    fn from_master(master: OwnedFd, child_pid: Pid) -> Self {
        Self {
            listener: None,
            shared: None,
            master: ManuallyDrop::new(master),
            relay: None,
            short_reads: 0,
            reader: None,
            child_pid,
            state: std::cell::Cell::new(ChildState::Running),
            hung_up: std::cell::Cell::new(false),
            login_uid: std::cell::Cell::new(None),
            pending_input: Default::default(),
        }
    }

    pub fn session(&self) -> Option<&std::sync::Arc<session::Session>> {
        self.shared.as_ref().map(|p| &p.session)
    }

    pub fn disable_handoff(&mut self) {
        // Once a legacy split exists we must not mix session models.
        self.listener = None;
    }

    pub fn session_poll(&self) -> Option<libc::pollfd> {
        let (fd, events) = if let Some(listener) = &self.listener {
            (listener.as_raw_fd(), libc::POLLIN)
        } else {
            (self.shared.as_ref()?.lifetime.as_raw_fd(), libc::POLLRDHUP)
        };
        Some(libc::pollfd { fd, events, revents: 0 })
    }

    pub fn output_fd(&self) -> RawFd {
        self.relay.as_ref().map_or_else(|| self.master_fd(), AsRawFd::as_raw_fd)
    }

    /// Keep draining a burst of small writes while the main thread draws.
    /// Large transfers and interactive output normally stay on the direct path.
    pub fn start_scroll_reader(&mut self) {
        if self.relay.is_some() || self.short_reads < 4 { return; }
        self.short_reads = 0;
        let start = || -> io::Result<_> {
            let master = self.master.try_clone()?;
            let (tx, rx) = std::os::unix::net::UnixStream::pair()?;
            rx.set_nonblocking(true)?;
            let reader = std::thread::Builder::new().name("pty-scroll".into())
                .spawn(move || relay_scroll(master, tx))?;
            Ok((rx, reader))
        };
        match start() {
            Ok((rx, reader)) => {
                self.reader = Some(reader);
                self.relay = Some(rx);
            }
            Err(err) => log::debug!("Using direct PTY reads: {err}"),
        }
    }

    /// Only one thread reads the master. EOF on the relay transfers ownership
    /// back after the last queued byte, even if the child already exited.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        if buf.is_empty() { return Ok(0); }
        loop {
            match nix::unistd::read(self.output_fd(), buf) {
                Ok(0) if self.relay.is_some() => self.relay = None,
                Ok(n) => {
                    if self.relay.is_none() {
                        self.short_reads = if n < 2048 && n < buf.len() {
                            self.short_reads.saturating_add(1)
                        } else { 0 };
                    }
                    return Ok(n);
                }
                Err(nix::errno::Errno::EINTR) => continue,
                // Linux reports EIO while the PTY has no open slave.
                Err(nix::errno::Errno::EAGAIN | nix::errno::Errno::EIO) => return Ok(0),
                Err(e) => return Err(anyhow!("PTY read error: {}", e)),
            }
        }
    }

    /// Accept a complete input event, preserving the suffix across short writes.
    pub fn write(&self, data: &[u8]) -> Result<usize> {
        const MAX_PENDING: usize = 16 * 1024 * 1024;
        self.flush_input()?;
        let mut queue = self.pending_input.borrow_mut();
        ensure!(
            data.len() <= MAX_PENDING - queue.len(),
            "PTY input queue full"
        );
        if queue.is_empty() {
            let n = self.try_write(data)?;
            queue.extend(&data[n..]);
        } else {
            queue.extend(data);
        }
        Ok(data.len())
    }

    fn try_write(&self, data: &[u8]) -> Result<usize> {
        loop {
            match nix::unistd::write(self.master_fd(), data) {
                Ok(n) => return Ok(n),
                Err(nix::errno::Errno::EINTR) => continue,
                Err(nix::errno::Errno::EAGAIN) => return Ok(0),
                Err(e) => return Err(e.into()),
            }
        }
    }

    pub fn flush_input(&self) -> Result<()> {
        let mut queue = self.pending_input.borrow_mut();
        if !queue.is_empty() {
            let bytes = queue.as_slices().0;
            let n = self.try_write(&bytes[..bytes.len().min(65536)])?;
            queue.drain(..n);
        }
        Ok(())
    }

    pub fn wants_write(&self) -> bool {
        !self.pending_input.borrow().is_empty()
    }

    pub fn write_all(&self, data: &[u8]) -> Result<()> {
        self.write(data).map(|_| ())
    }

    /// Change terminal size (TIOCSWINSZ) - without pixel size
    pub fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        self.set_size_with_pixels(cols, rows, 0, 0)
    }

    /// Change terminal size (TIOCSWINSZ) - with pixel size
    pub fn resize_with_pixels(&self, cols: u16, rows: u16, xpixel: u16, ypixel: u16) -> Result<()> {
        self.set_size_with_pixels(cols, rows, xpixel, ypixel)
    }

    /// Change terminal size (TIOCSWINSZ)
    pub fn set_size(&self, cols: u16, rows: u16) -> Result<()> {
        self.set_size_with_pixels(cols, rows, 0, 0)
    }

    /// Change terminal size (TIOCSWINSZ) - with pixel size
    pub fn set_size_with_pixels(
        &self,
        cols: u16,
        rows: u16,
        xpixel: u16,
        ypixel: u16,
    ) -> Result<()> {
        let winsize = Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: xpixel,
            ws_ypixel: ypixel,
        };

        unsafe {
            let ret = libc::ioctl(
                self.master.as_raw_fd(),
                libc::TIOCSWINSZ,
                &winsize as *const Winsize,
            );
            if ret < 0 {
                return Err(anyhow!("TIOCSWINSZ failed: {}", io::Error::last_os_error()));
            }
        }

        // Linux notifies the foreground process group when TIOCSWINSZ changes the size.

        Ok(())
    }

    /// Send SIGHUP to child process group (for pre-shutdown)
    pub fn send_sighup(&self) {
        if self.shared.is_some() { return; }
        if self.hung_up.replace(true) || !self.is_alive() {
            return;
        }
        // Job-control shells put foreground commands in a separate group.
        // Signal it while its controlling terminal still identifies the job.
        if let Some(group) = self.foreground_group().filter(|&g| g > 1 && g != self.child_pid.as_raw()) {
            #[cfg(target_os = "linux")]
            if let Some(tx) = reaper() {
                // login may have started a new session for the user's shell.
                // SAFETY: query the controlling session on our live PTY master.
                let session = unsafe { libc::tcgetsid(self.master_fd()) };
                let _ = for_group_member(group, |pid| {
                    if let Some(job) = ForegroundJob::open(pid, group, session) {
                        let _ = tx.send(Reap::Foreground(job));
                    }
                    true
                });
            }
            let pgid = Pid::from_raw(group);
            let _ = nix::sys::signal::killpg(pgid, nix::sys::signal::Signal::SIGHUP);
            let _ = nix::sys::signal::killpg(pgid, nix::sys::signal::Signal::SIGCONT);
        }
        let pgid = Pid::from_raw(-self.child_pid.as_raw());
        let _ = nix::sys::signal::kill(pgid, nix::sys::signal::Signal::SIGHUP);
    }

    /// Check if child process is alive
    pub fn is_alive(&self) -> bool {
        if let Some(pane) = &self.shared { return pane.alive(); }
        if self.state.get() == ChildState::Running {
            self.state.set(child_state(self.child_pid));
        }
        self.state.get() == ChildState::Running
    }

    pub fn failed(&self) -> bool {
        self.state.get() == ChildState::Failed
    }

    pub fn unread_output(&self) -> bool {
        self.relay.is_some() || fd_has_unread_bytes(self.master_fd())
    }

    /// Pin the directory of a local foreground login shell. Never use a
    /// path reported by the application (OSC 7 can describe another host).
    pub fn shell_directory(&self) -> Option<std::fs::File> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let uid = Uid::effective();
        if uid.is_root() || !self.is_alive() { return None; }
        let pid = self.child_pid.as_raw();
        let foreground = || self.foreground_group() == Some(pid)
            && Self::process_uids(pid) == Some((uid.as_raw(), uid.as_raw()));
        if !foreground() { return None; }
        let user = User::from_uid(uid).ok()??;
        let shell = std::fs::metadata(user.shell).ok()?;
        let exe = std::fs::metadata(format!("/proc/{pid}/exe")).ok()?;
        if (shell.dev(), shell.ino()) != (exe.dev(), exe.ino()) { return None; }
        let dir = std::fs::OpenOptions::new().read(true)
            .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(format!("/proc/{pid}/cwd")).ok()?;
        (dir.metadata().ok()?.nlink() > 0 && foreground() && self.is_alive()).then_some(dir)
    }

    /// Get the UID of the child process
    pub fn child_uid(&self) -> Option<u32> {
        Self::uid_of_pid(self.child_pid.as_raw())
    }

    /// Get the UID of the logged-in user (walks process tree).
    ///
    /// `/bin/login` forks: the direct child stays as root (waiting),
    /// and the grandchild becomes the user's shell. This method checks
    /// the child first, then walks to grandchildren to find a non-root UID.
    pub fn logged_in_uid(&self) -> Option<u32> {
        if let Some(pane) = &self.shared { return pane.alive().then_some(pane.session.uid); }
        if self.state.get() != ChildState::Running {
            return None;
        }
        if let Some((pid, uid)) = self.login_uid.get() {
            if Self::uid_of_pid(pid) == Some(uid) {
                return Some(uid);
            }
        }
        let found = self.find_logged_in_uid();
        self.login_uid.set(found);
        found.map(|(_, uid)| uid)
    }

    fn find_logged_in_uid(&self) -> Option<(i32, u32)> {
        // Check direct child first
        let uid = Self::uid_of_pid(self.child_pid.as_raw());
        if let Some(u) = uid {
            if u != 0 {
                return Some((self.child_pid.as_raw(), u));
            }
        }

        // Direct child is root (login parent), check grandchildren
        let children_path = format!(
            "/proc/{}/task/{}/children",
            self.child_pid, self.child_pid
        );
        if let Ok(children) = std::fs::read_to_string(&children_path) {
            for pid_str in children.split_whitespace() {
                if let Ok(pid) = pid_str.parse::<i32>() {
                    if let Some(u) = Self::uid_of_pid(pid) {
                        // A PAM helper can already have a non-root UID at the login prompt.
                        // Require the kernel audit login identity or the login-owned slave.
                        let audit_uid = std::fs::read_to_string(format!("/proc/{pid}/loginuid"))
                            .ok().and_then(|value| value.trim().parse::<u32>().ok());
                        let mut index: libc::c_uint = 0;
                        let tty_owned = unsafe { libc::ioctl(self.master_fd(), libc::TIOCGPTN, &mut index) } == 0
                            && std::fs::metadata(format!("/dev/pts/{index}")).is_ok_and(|m| {
                                use std::os::unix::fs::MetadataExt;
                                m.uid() == u
                            });
                        if u != 0 && (audit_uid == Some(u) || tty_owned) {
                            return Some((pid, u));
                        }
                    }
                }
            }
        }

        None
    }

    pub fn foreground_group(&self) -> Option<libc::pid_t> {
        let group = unsafe { libc::tcgetpgrp(self.master_fd()) };
        (group > 0).then_some(group)
    }

    /// Line-oriented password prompts suppress echo. Full-screen TUIs also
    /// disable echo but normally select noncanonical input. A privileged
    /// foreground job must never receive keys through a user's input method.
    pub fn ime_foreground_allowed(&self, owner: u32) -> bool {
        let mut settings = std::mem::MaybeUninit::uninit();
        if unsafe { libc::tcgetattr(self.master_fd(), settings.as_mut_ptr()) } != 0 {
            return false;
        }
        let flags = unsafe { settings.assume_init() }.c_lflag;
        if flags & (libc::ICANON | libc::ECHO) == libc::ICANON {
            return false;
        }
        let Some(group) = self.foreground_group() else { return false };
        // A pipeline can have different credentials in each process.
        // The group leader alone does not identify the terminal reader.
        let mut leader = false;
        for_group_member(group, |pid| {
            leader |= pid == group;
            Self::process_uids(pid) == Some((owner, owner))
        }) && leader && self.foreground_group() == Some(group)
    }

    /// Read fresh credentials for each check. Linux puts Uid near the
    /// beginning of status. Avoid a stat, heap buffer and EOF probe on
    /// every key and IME reply. Missing or incomplete records fail closed.
    fn process_uids(pid: i32) -> Option<(u32, u32)> {
        use std::io::Read;
        let mut file = std::fs::File::open(format!("/proc/{pid}/status")).ok()?;
        let mut buf = [0; 1024];
        let n = file.read(&mut buf).ok()?;
        Self::parse_uids(&buf[..n])
    }

    fn parse_uids(status: &[u8]) -> Option<(u32, u32)> {
        let end = memchr::memrchr(b'\n', status)?;
        let status = std::str::from_utf8(&status[..end]).ok()?;
        let line = status.lines().find_map(|line| line.strip_prefix("Uid:"))?;
        let mut ids = line.split_ascii_whitespace();
        Some((ids.next()?.parse().ok()?, ids.next()?.parse().ok()?))
    }

    fn uid_of_pid(pid: i32) -> Option<u32> {
        Self::process_uids(pid).map(|(real, _)| real)
    }

    /// Get the home directory of the child process's owner
    pub fn child_home_dir(&self) -> Option<String> {
        let uid = self.logged_in_uid().or_else(|| self.child_uid())?;
        User::from_uid(Uid::from_raw(uid))
            .ok()??
            .dir
            .into_os_string()
            .into_string()
            .ok()
    }
}

pub(crate) fn fd_has_unread_bytes(fd: RawFd) -> bool {
    let mut count = 0i32;
    unsafe { libc::ioctl(fd, libc::FIONREAD, &mut count) == 0 && count > 0 }
}

fn child_state(pid: Pid) -> ChildState {
    use nix::sys::wait::WaitStatus;
    loop {
        match waitpid(pid, Some(WaitPidFlag::WNOHANG)) {
            Ok(WaitStatus::Exited(_, 0)) | Err(nix::errno::Errno::ECHILD) => return ChildState::Exited,
            Ok(WaitStatus::Exited(..) | WaitStatus::Signaled(..)) => return ChildState::Failed,
            Err(nix::errno::Errno::EINTR) => continue,
            _ => return ChildState::Running,
        }
    }
}

#[cfg(target_os = "linux")]
fn for_group_member(group: i32, mut visit: impl FnMut(i32) -> bool) -> bool {
    // Read fresh membership for each check. Avoid allocating an OsString
    // for every PID on the system on the keyboard input path.
    let Ok(procfs) = std::fs::File::open("/proc") else { return false };
    let mut buf = [std::mem::MaybeUninit::uninit(); 8192];
    let mut entries = rustix::fs::RawDir::new(procfs, &mut buf);
    while let Some(entry) = entries.next() {
        let Ok(entry) = entry else { return false };
        let Ok(name) = entry.file_name().to_str() else { continue };
        let Ok(pid) = name.parse::<i32>() else { continue };
        // SAFETY: getpgid takes a numeric PID and returns no pointers.
        if unsafe { libc::getpgid(pid) } == group && !visit(pid) { return false; }
    }
    true
}

#[cfg(not(target_os = "linux"))]
fn for_group_member(group: i32, mut visit: impl FnMut(i32) -> bool) -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else { return false };
    for entry in entries {
        let Ok(entry) = entry else { return false };
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else { continue };
        // SAFETY: getpgid takes a numeric PID and returns no pointers.
        if unsafe { libc::getpgid(pid) } == group && !visit(pid) { return false; }
    }
    true
}

// A shell may exit before its foreground pipeline does. Never signal a
// recycled process group after the grace period. Pin each original member.
#[cfg(target_os = "linux")]
struct ForegroundJob {
    fd: OwnedFd,
    pid: i32,
    group: i32,
    session: i32,
}

#[cfg(target_os = "linux")]
impl ForegroundJob {
    fn open(pid: i32, group: i32, session: i32) -> Option<Self> {
        use std::os::fd::FromRawFd;
        if session <= 0 { return None; }
        // SAFETY: pidfd_open returns a fresh owned descriptor on success.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        if fd < 0 { return None; }
        let job = Self { fd: unsafe { OwnedFd::from_raw_fd(fd as RawFd) }, pid, group, session };
        job.attached().then_some(job)
    }

    fn attached(&self) -> bool {
        // SAFETY: both calls query numeric process identifiers.
        unsafe { libc::getsid(self.pid) == self.session && libc::getpgid(self.pid) == self.group }
    }

    fn expire(&self) {
        if self.attached() {
            // SAFETY: the pidfd pins the original task. No siginfo is supplied.
            unsafe {
                libc::syscall(libc::SYS_pidfd_send_signal, self.fd.as_raw_fd(), libc::SIGKILL,
                    std::ptr::null::<libc::siginfo_t>(), 0);
            }
        }
    }
}

enum Reap {
    #[cfg(target_os = "linux")]
    Foreground(ForegroundJob),
    Child(Pid),
    Finish(std::sync::mpsc::Sender<()>),
}

fn reaper() -> &'static Option<std::sync::mpsc::Sender<Reap>> {
    static REAPER: std::sync::OnceLock<Option<std::sync::mpsc::Sender<Reap>>> =
        std::sync::OnceLock::new();
    REAPER.get_or_init(|| {
        use std::sync::mpsc::{channel, RecvTimeoutError};
        use std::time::{Duration, Instant};
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("bcon-reap".into())
            .spawn(move || {
                let mut children: Vec<(Pid, Option<Instant>)> = Vec::new();
                #[cfg(target_os = "linux")]
                let mut jobs: Vec<(ForegroundJob, Instant)> = Vec::new();
                let mut finishing = Vec::new();
                loop {
                    let idle = children.is_empty();
                    #[cfg(target_os = "linux")]
                    let idle = idle && jobs.is_empty();
                    let msg = if idle {
                        rx.recv().ok()
                    } else {
                        match rx.recv_timeout(Duration::from_millis(10)) {
                            Ok(msg) => Some(msg),
                            Err(RecvTimeoutError::Timeout) => None,
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    };
                    match msg {
                        Some(Reap::Child(pid)) => {
                            children.push((pid, Some(Instant::now() + Duration::from_millis(500))))
                        }
                        #[cfg(target_os = "linux")]
                        Some(Reap::Foreground(job)) => {
                            jobs.push((job, Instant::now() + Duration::from_millis(500)));
                        }
                        Some(Reap::Finish(done)) => finishing.push(done),
                        None if idle => break,
                        None => {}
                    }
                    children.retain_mut(|(pid, deadline)| {
                        if child_state(*pid) != ChildState::Running {
                            return false;
                        }
                        if deadline.is_some_and(|end| Instant::now() >= end) {
                            if let Err(e) = nix::sys::signal::kill(
                                Pid::from_raw(-pid.as_raw()),
                                nix::sys::signal::Signal::SIGKILL,
                            ) {
                                log::warn!("Cannot kill PTY process group {pid}: {e}");
                                let _ =
                                    nix::sys::signal::kill(*pid, nix::sys::signal::Signal::SIGKILL);
                            }
                            *deadline = None;
                        }
                        true
                    });
                    #[cfg(target_os = "linux")]
                    {
                        jobs.retain(|(job, deadline)| {
                            if Instant::now() >= *deadline {
                                job.expire();
                                return false;
                            }
                            let mut fd = libc::pollfd {
                                fd: job.fd.as_raw_fd(), events: libc::POLLIN, revents: 0,
                            };
                            // SAFETY: a single live pidfd becomes readable on exit.
                            unsafe { libc::poll(&mut fd, 1, 0) <= 0 }
                        });
                        if !jobs.is_empty() { continue; }
                    }
                    if children.is_empty() {
                        for done in finishing.drain(..) {
                            let _ = done.send(());
                        }
                    }
                }
        }).ok().map(|_| tx)
    })
}

pub fn finish_reaping() {
    let (done, rx) = std::sync::mpsc::channel();
    if let Some(tx) = reaper() {
        if tx.send(Reap::Finish(done)).is_ok() {
            let _ = rx.recv_timeout(std::time::Duration::from_secs(2));
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.send_sighup();
        // Wake the scroll reader before releasing our copy of the master.
        if let Some(relay) = self.relay.take() {
            let _ = relay.shutdown(std::net::Shutdown::Both);
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        // Closing the controlling PTY also hangs up its foreground job.
        unsafe { ManuallyDrop::drop(&mut self.master) };
        if self.shared.is_some() || self.state.get() != ChildState::Running {
            return;
        }
        if !reaper()
            .as_ref()
            .is_some_and(|tx| tx.send(Reap::Child(self.child_pid)).is_ok())
        {
            let _ = nix::sys::signal::kill(self.child_pid, nix::sys::signal::Signal::SIGKILL);
            while waitpid(self.child_pid, None) == Err(nix::errno::Errno::EINTR) {}
        }
    }
}

/// Read and expand /etc/issue file (like getty does)
///
/// Expands the following escape sequences:
/// - \d  Current date
/// - \l  TTY name (e.g., tty2)
/// - \m  Machine architecture
/// - \n  Hostname (nodename)
/// - \o  Domain name
/// - \r  Kernel release
/// - \S  Distribution name from os-release
/// - \s  Kernel name (e.g., Linux)
/// - \t  Current time
/// - \v  Kernel version
/// - \\  Literal backslash
///
/// Read the local, runtime and vendor banners in agetty order.
pub fn read_issue(tty_name: &str) -> Option<String> {
    let mut content = String::new();
    for root in ["/etc", "/run", "/usr/lib"] {
        append_banner(std::path::Path::new(root), &mut content);
    }
    (!content.is_empty()).then(|| expand_issue(&content, tty_name))
}

fn append_banner(root: &std::path::Path, content: &mut String) {
    use std::os::unix::fs::MetadataExt;
    let trusted = |m: &std::fs::Metadata| m.uid() == 0 && m.mode() & 0o022 == 0;
    if !root.symlink_metadata().is_ok_and(|m| m.is_dir() && trusted(&m)) { return; }
    let local = root == std::path::Path::new("/etc");
    let mut append = |text: &str, controls: bool| {
        if text.len() + content.len() > 65536 { return; }
        content.extend(text.chars().filter(|c| controls || !c.is_control() || matches!(c, '\n' | '\r' | '\t')));
    };
    // Only the traditional /etc/issue may supply terminal control sequences.
    if let Some(base) = trusted_text(&root.join("issue"), local) {
        append(&base, local);
    } else if local {
        // agetty skips /etc/issue.d when /etc/issue is missing.
        return;
    }
    let dir = root.join("issue.d");
    if dir.symlink_metadata().is_ok_and(|m| m.is_dir() && trusted(&m)) {
        let mut files: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten()
            .filter(|f| f.path().extension().is_some_and(|e| e == "issue"))
            .take(128).collect();
        files.sort_by_cached_key(|f| {
            let name = f.file_name();
            let prefix = name.as_bytes().iter().take_while(|b| b.is_ascii_digit()).count();
            let number = std::str::from_utf8(&name.as_bytes()[..prefix]).ok()
                .and_then(|n| n.parse::<u64>().ok()).unwrap_or(u64::MAX);
            (number, name)
        });
        for file in files {
            if !file.file_type().is_ok_and(|ty| ty.is_file()) { continue; }
            if let Some(text) = trusted_text(&file.path(), false) { append(&text, false); }
        }
    }
}

// Read the display name as data. Never source shell code in the login service.
fn pretty_name(release: &str) -> Option<&str> {
    let value = release.lines().find_map(|line| line.strip_prefix("PRETTY_NAME="))?;
    let value = value.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(value);
    (!value.is_empty() && !value.chars().any(char::is_control)).then_some(value)
}

/// Expand /etc/issue escape sequences
fn expand_issue(content: &str, tty_name: &str) -> String {
    let mut result = String::with_capacity(content.len() * 2);
    let mut chars = content.chars().peekable();

    // Get system info (cached)
    let uname = get_uname();
    let hostname = uname.nodename.clone();
    let machine = uname.machine.clone();
    let release = uname.release.clone();
    let sysname = uname.sysname.clone();
    let version = uname.version.clone();

    // Get domain name
    let domainname = get_domainname().unwrap_or_default();
    let mut distribution = None;

    while let Some(c) = chars.next() {
        if result.len() >= 65536 { break; }
        if c == '\\' {
            match chars.next() {
                Some('d') => {
                    // Current date
                    let now = chrono::Local::now();
                    result.push_str(&now.format("%a %b %d %Y").to_string());
                }
                Some('l') => {
                    // TTY name
                    result.push_str(tty_name);
                }
                Some('m') => {
                    // Machine architecture
                    result.push_str(&machine);
                }
                Some('n') => {
                    // Hostname
                    result.push_str(&hostname);
                }
                Some('o') => {
                    // Domain name
                    result.push_str(&domainname);
                }
                Some('r') => {
                    // Kernel release
                    result.push_str(&release);
                }
                Some('S') => {
                    // Arch's issue file names the default os-release field explicitly.
                    if chars.peek() == Some(&'{') {
                        let field = "{PRETTY_NAME}";
                        if !chars.clone().take(field.len()).eq(field.chars()) {
                            result.push_str(r"\S");
                            continue;
                        }
                        chars.by_ref().take(field.len()).for_each(drop);
                    }
                    let release = distribution.get_or_insert_with(|| {
                        trusted_text(std::path::Path::new("/etc/os-release"), true)
                            .or_else(|| trusted_text(std::path::Path::new("/usr/lib/os-release"), true))
                            .unwrap_or_default()
                    });
                    result.push_str(pretty_name(release).unwrap_or(&sysname));
                }
                Some('s') => {
                    // Kernel name
                    result.push_str(&sysname);
                }
                Some('t') => {
                    // Current time
                    let now = chrono::Local::now();
                    result.push_str(&now.format("%H:%M:%S").to_string());
                }
                Some('v') => {
                    // Kernel version
                    result.push_str(&version);
                }
                Some('\\') => {
                    result.push('\\');
                }
                Some(other) => {
                    // Unknown escape, keep as-is
                    result.push('\\');
                    result.push(other);
                }
                None => {
                    result.push('\\');
                }
            }
        } else {
            // The banner bypasses the PTY's normal output newline conversion.
            if c == '\n' && !result.ends_with('\r') {
                result.push('\r');
            }
            result.push(c);
        }
    }

    result
}

/// System info from uname()
struct UnameInfo {
    sysname: String,
    nodename: String,
    release: String,
    version: String,
    machine: String,
}

fn get_uname() -> UnameInfo {
    let mut utsname: libc::utsname = unsafe { std::mem::zeroed() };
    unsafe { libc::uname(&mut utsname) };

    // Use CStr::from_ptr for portable handling of utsname fields
    // (i8 on x86_64, u8 on aarch64)
    unsafe fn field_to_string(ptr: *const libc::c_char) -> String {
        std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }

    unsafe {
        UnameInfo {
            sysname: field_to_string(utsname.sysname.as_ptr() as *const libc::c_char),
            nodename: field_to_string(utsname.nodename.as_ptr() as *const libc::c_char),
            release: field_to_string(utsname.release.as_ptr() as *const libc::c_char),
            version: field_to_string(utsname.version.as_ptr() as *const libc::c_char),
            machine: field_to_string(utsname.machine.as_ptr() as *const libc::c_char),
        }
    }
}

fn get_domainname() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/domainname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != "(none)")
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn issue_expands_distribution_name() {
        assert_eq!(pretty_name("NAME=Fedora\nPRETTY_NAME=\"Fedora Linux 45\""), Some("Fedora Linux 45"));
        assert_eq!(pretty_name("PRETTY_NAME='openSUSE Leap'"), Some("openSUSE Leap"));
        assert_eq!(pretty_name("PRETTY_NAME=Linux"), Some("Linux"));
        assert_eq!(pretty_name("PRETTY_NAME=\x1b[31m"), None);
        assert_eq!(expand_issue("a\nb\r\n", "tty2"), "a\r\nb\r\n");
        assert_ne!(expand_issue(r"\S", "tty2"), r"\S");
        assert_eq!(expand_issue(r"\S{PRETTY_NAME}!", "tty2"), expand_issue(r"\S!", "tty2"));
        assert_eq!(expand_issue(r"\S{ID}", "tty2"), r"\S{ID}");
        assert_eq!(expand_issue(r"\\S", "tty2"), r"\S");
    }

    #[test]
    fn credentials_require_complete_real_and_effective_ids() {
        assert_eq!(Pty::parse_uids(b"Name:\ttest\nUid:\t1000\t0\t0\t0\nGid:"), Some((1000, 0)));
        assert_eq!(Pty::parse_uids(b"Uid: 1000 1000"), None);
        assert_eq!(Pty::parse_uids(b"Uid: 1000 bad 1000 1000\n"), None);
        assert_eq!(Pty::parse_uids(b"Uid: 1000\n"), None);
        assert_eq!(
            Pty::process_uids(std::process::id() as i32),
            Some((Uid::current().as_raw(), Uid::effective().as_raw())),
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn reaper_keeps_foreground_identity_after_shell_exit() -> Result<()> {
        let mut child = Command::new("sleep").arg("5").process_group(0).spawn()?;
        let pid = child.id() as i32;
        let session = nix::unistd::getsid(None)?.as_raw();
        assert!(ForegroundJob::open(pid, pid, session + 1).is_none());
        if let Some(job) = ForegroundJob::open(pid, pid, session) {
            reaper().as_ref().unwrap().send(Reap::Foreground(job)).unwrap();
            finish_reaping();
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(child.wait()?.signal(), Some(libc::SIGKILL));
        } else {
            // Older kernels do not implement pidfd_open.
            child.kill()?;
            child.wait()?;
        }
        Ok(())
    }

    #[test]
    fn pty_child_restores_interrupts_ignored_and_blocked_by_launcher() -> Result<()> {
        let pair = open_pty(&Winsize {
            ws_row: 3, ws_col: 8, ws_xpixel: 80, ws_ypixel: 60,
        })?;
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "kill -INT $$; exit 42"]);
        unsafe {
            cmd.pre_exec(|| {
                let mut mask = std::mem::zeroed();
                libc::sigemptyset(&mut mask);
                libc::sigaddset(&mut mask, libc::SIGINT);
                libc::sigprocmask(libc::SIG_BLOCK, &mask, std::ptr::null_mut());
                libc::signal(libc::SIGINT, libc::SIG_IGN);
                prepare_child_tty()
            });
        }
        let child = Pty::spawn_command(cmd, pair, "xterm", &[])?;
        assert!(matches!(waitpid(child.child_pid, None)?,
            nix::sys::wait::WaitStatus::Signaled(_, nix::sys::signal::Signal::SIGINT, _)));
        child.state.set(ChildState::Exited);
        Ok(())
    }

    #[test]
    fn dropping_scroll_reader_unblocks_a_full_relay() -> Result<()> {
        let pair = open_pty(&Winsize {
            ws_row: 3, ws_col: 8, ws_xpixel: 80, ws_ypixel: 60,
        })?;
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "exec head -c 1048576 /dev/zero"]);
        unsafe { cmd.pre_exec(prepare_child_tty); }
        let mut pty = Pty::spawn_command(cmd, pair, "xterm", &[])?;
        let pid = pty.child_pid;
        pty.short_reads = 4;
        pty.start_scroll_reader();
        assert!(pty.reader.is_some());
        std::thread::sleep(std::time::Duration::from_millis(60));
        drop(pty);
        finish_reaping();
        assert_eq!(waitpid(pid, Some(WaitPidFlag::WNOHANG)), Err(nix::errno::Errno::ECHILD));
        Ok(())
    }

    #[test]
    fn scroll_reader_keeps_tail_after_child_exit() -> Result<()> {
        let pair = open_pty(&Winsize {
            ws_row: 3, ws_col: 8, ws_xpixel: 80, ws_ypixel: 60,
        })?;
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "head -c 131072 /dev/zero && printf tail"]);
        let mut pty = Pty::spawn_command(cmd, pair, "xterm", &[])?;
        pty.short_reads = 4;
        pty.start_scroll_reader();
        assert_ne!(pty.output_fd(), pty.master_fd());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut out = Vec::new();
        let mut buf = [0; 4096];
        while pty.is_alive() || pty.unread_output() {
            assert!(std::time::Instant::now() < deadline);
            let n = pty.read(&mut buf)?;
            if n == 0 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            out.extend_from_slice(&buf[..n]);
        }
        assert_eq!(out.len(), 131076);
        assert!(out[..131072].iter().all(|&b| b == 0));
        assert_eq!(&out[131072..], b"tail");
        assert_eq!(pty.output_fd(), pty.master_fd());
        Ok(())
    }

    #[test]
    fn scroll_reader_returns_to_direct_reads_and_preserves_input() -> Result<()> {
        let pair = open_pty(&Winsize {
            ws_row: 3, ws_col: 8, ws_xpixel: 80, ws_ypixel: 60,
        })?;
        let slave = pair.slave.try_clone()?;
        let mut pty = Pty::spawn_command(Command::new("true"), pair, "xterm", &[])?;
        let mut buf = [0; 4096];
        for i in 0..4 {
            pty.start_scroll_reader();
            assert_eq!(pty.output_fd(), pty.master_fd());
            nix::unistd::write(slave.as_raw_fd(), &[b'a' + i])?;
            let mut fd = libc::pollfd { fd: pty.output_fd(), events: libc::POLLIN, revents: 0 };
            assert_eq!(unsafe { libc::poll(&mut fd, 1, 3000) }, 1);
            assert_eq!(pty.read(&mut buf)?, 1);
            assert_eq!(buf[0], b'a' + i);
        }
        pty.start_scroll_reader();
        assert_ne!(pty.output_fd(), pty.master_fd());
        let mut fd = libc::pollfd { fd: pty.output_fd(), events: libc::POLLIN, revents: 0 };
        assert_eq!(unsafe { libc::poll(&mut fd, 1, 3000) }, 1);
        assert_eq!(pty.read(&mut buf)?, 0);
        assert_eq!(pty.output_fd(), pty.master_fd());
        pty.write_all(b"input\n")?;
        fd.fd = slave.as_raw_fd();
        assert_eq!(unsafe { libc::poll(&mut fd, 1, 3000) }, 1);
        let n = nix::unistd::read(fd.fd, &mut buf)?;
        assert_eq!(&buf[..n], b"input\n");
        Ok(())
    }

    #[test]
    fn prefetch_preserves_pending_bytes_and_frame_boundary() -> Result<()> {
        let mut term = crate::terminal::Terminal::new(8, 3)?;
        let pair = open_pty(&Winsize {
            ws_row: 3, ws_col: 8, ws_xpixel: 80, ws_ypixel: 60,
        })?;
        let output = "\x1b[?2026hB\x1b[?2026lC";
        let mut cmd = Command::new("printf");
        cmd.arg(output);
        term.pty = Pty::spawn_command(cmd, pair, "xterm-256color", &[])?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !term.pty.unread_output() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        term.read_buf[..2].copy_from_slice(b"XA");
        term.pending_output = 1..term.read_buf.len();
        term.prefetch_pty();
        assert_eq!(term.pending_output, 1..term.read_buf.len());
        assert!(term.pty.unread_output());

        term.pending_output = 1..2;
        while term.pending_output.end < 2 + output.len() {
            assert!(std::time::Instant::now() < deadline);
            term.prefetch_pty();
        }
        assert_eq!(term.pending_output, 1..2 + output.len());
        assert_eq!(term.grid.cursor_col, 0);
        term.process_pty_output(4096)?;
        assert!(term.grid.frame_complete);
        assert_eq!(term.grid.cell(0, 0).ch(), 'A');
        assert_eq!(term.grid.cell(0, 1).ch(), 'B');
        term.prefetch_pty();
        assert_eq!(term.process_pty_output(4096)?, 1);
        assert_eq!(term.grid.cell(0, 2).ch(), 'C');
        assert!(!term.has_buffered_output());
        Ok(())
    }

    /// Include terminal setup and exec, but time the first output separately.
    #[test]
    #[ignore = "launches a short-lived shell in a real PTY 110 times"]
    fn bench_pty_spawn() -> Result<()> {
        use std::time::Instant;
        let mut samples = [Vec::new(), Vec::new(), Vec::new()];
        for round in 0..110 {
            let start = Instant::now();
            let pair = open_pty(&Winsize {
                ws_row: 37, ws_col: 100, ws_xpixel: 1000, ws_ypixel: 740,
            })?;
            let opened = start.elapsed();
            let mut shell = Command::new("/bin/sh");
            shell.args(["-c", "test -t 0 && test -t 1 && test -t 2 && printf ready"]);
            unsafe { shell.pre_exec(prepare_child_tty); }
            let mut pty = Pty::spawn_command(shell, pair, "xterm-256color", &[])?;
            let spawned = start.elapsed();
            let mut marker = [0; 5];
            let mut n = 0;
            while n < marker.len() {
                let mut poll = libc::pollfd {
                    fd: pty.master_fd(), events: libc::POLLIN, revents: 0,
                };
                ensure!(unsafe { libc::poll(&mut poll, 1, 2000) } > 0, "PTY timeout");
                let got = pty.read(&mut marker[n..])?;
                ensure!(got > 0, "shell exited before marker");
                n += got;
            }
            let visible = start.elapsed();
            assert_eq!(marker, *b"ready");
            let status = waitpid(pty.child_pid, None)?;
            pty.state.set(ChildState::Exited);
            assert_eq!(status, nix::sys::wait::WaitStatus::Exited(pty.child_pid, 0));
            if round >= 10 {
                for (times, value) in samples.iter_mut().zip([opened, spawned, visible]) {
                    times.push(value);
                }
            }
        }
        for (name, mut times) in ["open", "exec", "first output"].into_iter().zip(samples) {
            times.sort_unstable();
            println!("{name} from start p50 {:?} p95 {:?}", times[49], times[94]);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires BCON_TEST_USER to name a non-root test account with a login shell"]
    fn authenticated_pane_pty_is_writable_by_its_shell_user() {
        let name = std::env::var("BCON_TEST_USER").expect("set BCON_TEST_USER");
        let user = User::from_name(&name).unwrap().unwrap();
        assert!(!user.uid.is_root());

        let reference = nix::pty::openpty(None, None).unwrap();
        let tty_gid = nix::sys::stat::fstat(reference.slave.as_raw_fd())
            .unwrap()
            .st_gid;
        let pty = Pty::spawn_as_user(Winsize { ws_col: 80, ws_row: 24, ws_xpixel: 800, ws_ypixel: 480 }, "xterm", &[], user.uid.as_raw(), None).unwrap();
        let mut index: libc::c_uint = 0;
        assert_eq!(
            unsafe { libc::ioctl(pty.master.as_raw_fd(), libc::TIOCGPTN, &mut index) },
            0
        );
        let path = format!("/dev/pts/{index}");
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.uid(), user.uid.as_raw());
        assert_eq!(meta.gid(), tty_gid);
        if Uid::effective().is_root() {
            assert_eq!(meta.mode() & 0o777, 0o600);

            // login can temporarily reclaim the slave while setting up PAM.
            // Check writes only once the authenticated user is running.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while pty.logged_in_uid() != Some(user.uid.as_raw()) {
                assert!(std::time::Instant::now() < deadline, "login did not finish");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(std::fs::metadata(&path).unwrap().uid(), user.uid.as_raw());
        }

        let mut writer = Command::new("/bin/sh");
        writer.args([
            "-c",
            r#"printf 'pane ownership check\n' > "$1""#,
            "writer",
            &path,
        ]);
        if Uid::effective().is_root() {
            writer.gid(user.gid.as_raw()).uid(user.uid.as_raw());
        }
        assert!(writer.status().unwrap().success());

        #[cfg(target_os = "linux")]
        if Uid::effective().is_root() {
            let mut pty = pty;
            pty.write_all(b"sh -c 'trap \"\" HUP; echo READY-$$; exec sleep 15'\n").unwrap();
            let mut text = String::new();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let pid = loop {
                let mut buf = [0; 4096];
                let n = pty.read(&mut buf).unwrap();
                text.push_str(&String::from_utf8_lossy(&buf[..n]));
                if let Some(pid) = text.lines().find_map(|l| l.trim_end().rsplit_once("READY-")?.1.parse::<i32>().ok()) {
                    if pty.foreground_group() == Some(pid) { break pid; }
                }
                assert!(std::time::Instant::now() < until, "foreground job did not start: {text}");
                std::thread::sleep(std::time::Duration::from_millis(10));
            };
            // SAFETY: the slave is still attached to this live PTY master.
            let sid = unsafe { libc::tcgetsid(pty.master_fd()) };
            let job = ForegroundJob::open(pid, pid, sid).expect("foreground pidfd");
            drop(pty);
            finish_reaping();
            let mut fd = libc::pollfd { fd: job.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: poll one live pidfd for exit after the reaper deadline.
            assert_eq!(unsafe { libc::poll(&mut fd, 1, 1000) }, 1);
        }
    }
}
