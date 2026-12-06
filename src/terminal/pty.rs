//! PTY (pseudo-terminal) management
//!
//! Creates PTY pair with forkpty and spawns shell in child process.
//! Provides master side read/write and terminal size setting.

#![allow(dead_code)]

use anyhow::{anyhow, ensure, Context, Result};
use log::info;
use nix::fcntl::{fcntl, FcntlArg, FdFlag, OFlag};
use nix::pty::{forkpty, openpty, ForkptyResult, Winsize};
use nix::sys::wait::{waitpid, WaitPidFlag};
use nix::unistd::{ForkResult, Pid, Uid, User};
use std::io;
use std::mem::ManuallyDrop;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::process::Command;

/// PTY management structure
pub struct Pty {
    /// Master side file descriptor
    master: ManuallyDrop<OwnedFd>,
    /// Child process PID
    child_pid: Pid,
}

impl Pty {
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

    /// Create PTY and spawn user's shell directly (for split panes / new tabs).
    ///
    /// Unlike `spawn()` which runs `/bin/login` when root, this method
    /// drops privileges to the specified user and runs their shell directly.
    /// Used when the user is already authenticated (e.g., split pane from existing session).
    pub fn spawn_as_user(
        cols: u16,
        rows: u16,
        term_env: &str,
        extra_env: &[(&str, &str)],
        uid: u32,
    ) -> Result<Self> {
        let winsize = Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };

        let uid = Uid::from_raw(uid);
        let user = User::from_uid(uid)?.ok_or_else(|| anyhow!("Unknown user {uid}"))?;
        let euid = Uid::effective();
        ensure!(
            euid.is_root() || euid == uid,
            "Cannot start a shell for UID {uid} as UID {euid}"
        );

        let pty = openpty(Some(&winsize), None)?;
        // A root-owned service bypasses /bin/login for authenticated panes.
        // Transfer only the slave, retaining the devpts mount's terminal group.
        let groups = if euid.is_root() {
            nix::sys::stat::fchmod(
                pty.slave.as_raw_fd(),
                nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR,
            )
            .context("Failed to set slave PTY permissions")?;
            nix::unistd::fchown(pty.slave.as_raw_fd(), Some(uid), None)
                .context("Failed to set slave PTY owner")?;
            let name = std::ffi::CString::new(user.name.as_str())?;
            Some(nix::unistd::getgrouplist(&name, user.gid)?)
        } else {
            None
        };

        let master = pty.master;
        fcntl(master.as_raw_fd(), FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
        fcntl(pty.slave.as_raw_fd(), FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
        let flags = OFlag::from_bits_truncate(fcntl(master.as_raw_fd(), FcntlArg::F_GETFL)?);
        fcntl(
            master.as_raw_fd(),
            FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK),
        )?;

        let mut cmd = Command::new(&user.shell);
        let shell_name = user
            .shell
            .file_name()
            .unwrap_or_else(|| std::ffi::OsStr::new("sh"));
        cmd.arg0(format!("-{}", shell_name.to_string_lossy()))
            .stdin(pty.slave.try_clone()?)
            .stdout(pty.slave.try_clone()?)
            .stderr(pty.slave)
            .env("TERM", term_env)
            .env("COLORTERM", "truecolor")
            .env("TERM_PROGRAM", "bcon")
            .env("HOME", &user.dir)
            .env("USER", &user.name)
            .env("LOGNAME", &user.name)
            .env("SHELL", &user.shell)
            .envs(extra_env.iter().copied());

        let home = std::ffi::CString::new(user.dir.as_os_str().as_bytes())?;
        let gid = user.gid;
        // stdio is already attached to the slave. Command reports pre_exec and
        // exec errors to the parent; a failed credential change aborts the spawn.
        unsafe {
            cmd.pre_exec(move || {
                nix::unistd::setsid()?;
                if libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                if let Some(groups) = &groups {
                    nix::unistd::setgroups(groups)?;
                    nix::unistd::setgid(gid)?;
                    nix::unistd::setuid(uid)?;
                }
                // As before, allow login shells whose home is unavailable.
                libc::chdir(home.as_ptr());
                Ok(())
            });
        }
        let child = cmd
            .spawn()
            .with_context(|| format!("Failed to start shell for UID {uid}"))?;
        let child_pid = Pid::from_raw(child.id() as i32);
        info!(
            "PTY spawned: pid={}, master_fd={} (as user uid={})",
            child_pid,
            master.as_raw_fd(),
            uid
        );
        Ok(Self {
            master: ManuallyDrop::new(master),
            child_pid,
        })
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

        let ForkptyResult {
            master,
            fork_result,
        } = unsafe { forkpty(Some(&winsize), None)? };

        match fork_result {
            ForkResult::Child => {
                // Child process: set environment variables and spawn shell
                std::env::set_var("TERM", term_env);
                std::env::set_var("COLORTERM", "truecolor");
                std::env::set_var("TERM_PROGRAM", "bcon");

                // Set extra environment variables (e.g., DBUS_SESSION_BUS_ADDRESS for IME)
                for (key, value) in extra_env {
                    std::env::set_var(key, value);
                }

                // If running as root (uid=0), use /bin/login for authentication
                // Otherwise, spawn user's shell directly
                if unsafe { libc::getuid() } == 0 {
                    // Running as root (e.g., systemd service) - require login
                    // Disable login timeout — bcon acts as a getty replacement,
                    // so the login prompt should persist indefinitely.
                    std::env::set_var("LOGIN_TIMEOUT", "0");
                    let login = match std::ffi::CString::new("/bin/login") {
                        Ok(s) => s,
                        Err(_) => std::process::exit(1),
                    };
                    let argv0 = match std::ffi::CString::new("login") {
                        Ok(s) => s,
                        Err(_) => std::process::exit(1),
                    };
                    match nix::unistd::execvp(&login, &[&argv0]) {
                        Ok(infallible) => match infallible {},
                        Err(e) => {
                            eprintln!("bcon: failed to exec /bin/login: {}", e);
                            std::process::exit(1);
                        }
                    }
                } else {
                    // Running as normal user - spawn shell directly
                    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
                    let shell_cstr = match std::ffi::CString::new(shell.as_str()) {
                        Ok(s) => s,
                        Err(_) => {
                            eprintln!("bcon: invalid shell path (contains NUL byte)");
                            std::process::exit(1);
                        }
                    };

                    // Launch as login shell (prefix with '-')
                    let shell_name = std::path::Path::new(&shell)
                        .file_name()
                        .map(|n| format!("-{}", n.to_string_lossy()))
                        .unwrap_or_else(|| "-sh".to_string());
                    let argv0 = match std::ffi::CString::new(shell_name) {
                        Ok(s) => s,
                        Err(_) => {
                            eprintln!("bcon: invalid shell name (contains NUL byte)");
                            std::process::exit(1);
                        }
                    };

                    match nix::unistd::execvp(&shell_cstr, &[&argv0]) {
                        Ok(infallible) => match infallible {},
                        Err(e) => {
                            eprintln!("bcon: failed to spawn shell: {}", e);
                            std::process::exit(1);
                        }
                    }
                }
            }
            ForkResult::Parent { child } => {
                info!(
                    "PTY spawned: pid={}, master_fd={}",
                    child,
                    master.as_raw_fd()
                );

                // Set master fd to non-blocking
                let flags = nix::fcntl::fcntl(master.as_raw_fd(), nix::fcntl::FcntlArg::F_GETFL)?;
                let mut flags = nix::fcntl::OFlag::from_bits_truncate(flags);
                flags.insert(nix::fcntl::OFlag::O_NONBLOCK);
                nix::fcntl::fcntl(master.as_raw_fd(), nix::fcntl::FcntlArg::F_SETFL(flags))?;

                Ok(Self {
                    master: ManuallyDrop::new(master),
                    child_pid: child,
                })
            }
        }
    }

    /// Non-blocking read from PTY
    ///
    /// Returns number of bytes read if data available.
    /// Returns Ok(0) if no data.
    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        match nix::unistd::read(self.master.as_raw_fd(), buf) {
            Ok(n) => Ok(n),
            Err(nix::errno::Errno::EAGAIN) => Ok(0),
            Err(e) => Err(anyhow!("PTY read error: {}", e)),
        }
    }

    /// Write data to PTY (single attempt, may be partial)
    pub fn write(&self, data: &[u8]) -> Result<usize> {
        match nix::unistd::write(self.master.as_raw_fd(), data) {
            Ok(n) => Ok(n),
            Err(nix::errno::Errno::EAGAIN) => Ok(0),
            Err(e) => Err(anyhow!("PTY write error: {}", e)),
        }
    }

    /// Write all data to PTY (handles partial writes and EAGAIN)
    ///
    /// Retries up to 100 times with short delays for EAGAIN/partial writes.
    /// Use this for important data like paste operations.
    pub fn write_all(&self, data: &[u8]) -> Result<()> {
        let mut written = 0;
        let mut retries = 0;
        const MAX_RETRIES: usize = 100;

        while written < data.len() && retries < MAX_RETRIES {
            match nix::unistd::write(self.master.as_raw_fd(), &data[written..]) {
                Ok(0) => {
                    // No progress, wait and retry
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    retries += 1;
                }
                Ok(n) => {
                    written += n;
                    retries = 0; // Reset retries on successful write
                }
                Err(nix::errno::Errno::EAGAIN) => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    retries += 1;
                }
                Err(e) => return Err(anyhow!("PTY write error: {}", e)),
            }
        }

        if written < data.len() {
            Err(anyhow!(
                "PTY write incomplete: {} of {} bytes after {} retries",
                written,
                data.len(),
                retries
            ))
        } else {
            Ok(())
        }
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

        // Send SIGWINCH to child process
        let _ = nix::sys::signal::kill(self.child_pid, nix::sys::signal::Signal::SIGWINCH);

        Ok(())
    }

    /// Send SIGHUP to child process group (for pre-shutdown)
    pub fn send_sighup(&self) {
        let pgid = Pid::from_raw(-self.child_pid.as_raw());
        let _ = nix::sys::signal::kill(pgid, nix::sys::signal::Signal::SIGHUP);
    }

    /// Check if child process is alive
    pub fn is_alive(&self) -> bool {
        match waitpid(self.child_pid, Some(WaitPidFlag::WNOHANG)) {
            Ok(nix::sys::wait::WaitStatus::StillAlive) => true,
            Ok(_) => false, // Exited
            Err(_) => false,
        }
    }

    /// Get foreground process name
    ///
    /// Gets the PTY's foreground process group
    /// and returns the leader process name.
    /// Can also detect processes inside tmux/screen/zellij.
    /// Returns None if unavailable.
    pub fn foreground_process_name(&self) -> Option<String> {
        // Get foreground process group with tcgetpgrp
        let pgid = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        if pgid <= 0 {
            return None;
        }

        // Get process name
        let proc_name = Self::get_process_name(pgid)?;

        // For terminal multiplexers, find the foreground process inside
        match proc_name.as_str() {
            // tmux: get current command via tmux display-message
            name if name == "tmux: client" || name.starts_with("tmux") => {
                Self::get_tmux_foreground_command().or_else(|| Self::find_leaf_process(pgid))
            }
            // screen: screen -Q title or process tree
            "screen" | "SCREEN" => {
                Self::get_screen_foreground_command().or_else(|| Self::find_leaf_process(pgid))
            }
            // zellij: traverse process tree
            "zellij" => {
                Self::find_zellij_foreground(pgid).or_else(|| Self::find_leaf_process(pgid))
            }
            // Normal process
            _ => Some(proc_name),
        }
    }

    /// Get process name from PID
    fn get_process_name(pid: i32) -> Option<String> {
        let comm_path = format!("/proc/{}/comm", pid);
        std::fs::read_to_string(&comm_path)
            .ok()
            .map(|s| s.trim().to_string())
    }

    /// Get currently running command in tmux's current pane
    fn get_tmux_foreground_command() -> Option<String> {
        let output = std::process::Command::new("tmux")
            .args(["display-message", "-p", "#{pane_current_command}"])
            .output()
            .ok()?;

        if output.status.success() {
            let cmd = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !cmd.is_empty() {
                return Some(cmd);
            }
        }
        None
    }

    /// Get currently running command in screen's current window
    fn get_screen_foreground_command() -> Option<String> {
        // Get current window title with screen -Q title
        // (In many cases, the running command name becomes the title)
        let output = std::process::Command::new("screen")
            .args(["-Q", "title"])
            .output()
            .ok()?;

        if output.status.success() {
            let title = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !title.is_empty() && title != "bash" && title != "zsh" && title != "sh" {
                return Some(title);
            }
        }

        // Fallback: try to get from hardstatus
        None
    }

    /// Find currently running process in zellij's current pane
    fn find_zellij_foreground(_client_pid: i32) -> Option<String> {
        // zellij server process manages child processes
        // Find pane process via server from client PID

        // First find zellij-server process
        if let Ok(entries) = std::fs::read_dir("/proc") {
            for entry in entries.flatten() {
                if let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() {
                    if let Some(name) = Self::get_process_name(pid) {
                        if name == "zellij" {
                            // Find deepest process from zellij server's child processes
                            if let Some(leaf) = Self::find_leaf_process(pid) {
                                // Prefer non-shell processes
                                if !matches!(leaf.as_str(), "bash" | "zsh" | "sh" | "fish") {
                                    return Some(leaf);
                                }
                            }
                        }
                    }
                }
            }
        }
        None
    }

    /// Traverse process tree to find deepest leaf process
    /// Excludes multiplexers and shells to find actual command
    fn find_leaf_process(pid: i32) -> Option<String> {
        let mut current_pid = pid;
        let mut last_meaningful_name: Option<String> = None;
        let mut visited = std::collections::HashSet::new();

        loop {
            if visited.contains(&current_pid) {
                break;
            }
            visited.insert(current_pid);

            // Get child processes
            let children = Self::get_children(current_pid);

            if children.is_empty() {
                // Leaf process
                if let Some(name) = Self::get_process_name(current_pid) {
                    return Some(name);
                }
                break;
            }

            // Save current process name (excluding multiplexers/shells)
            if let Some(name) = Self::get_process_name(current_pid) {
                if !Self::is_wrapper_process(&name) {
                    last_meaningful_name = Some(name);
                }
            }

            // Follow first child process (assumed to be active pane)
            current_pid = children[0];
        }

        last_meaningful_name
    }

    /// Get list of child process IDs
    fn get_children(pid: i32) -> Vec<i32> {
        let children_path = format!("/proc/{}/task/{}/children", pid, pid);
        std::fs::read_to_string(&children_path)
            .unwrap_or_default()
            .split_whitespace()
            .filter_map(|s| s.parse().ok())
            .collect()
    }

    /// Check if process is a wrapper (multiplexer, shell, etc.)
    fn is_wrapper_process(name: &str) -> bool {
        matches!(
            name,
            "tmux"
                | "tmux: client"
                | "tmux: server"
                | "screen"
                | "SCREEN"
                | "zellij"
                | "bash"
                | "zsh"
                | "sh"
                | "fish"
                | "dash"
                | "ksh"
                | "tcsh"
                | "csh"
        ) || name.starts_with("tmux:")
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
        // Check direct child first
        let uid = Self::uid_of_pid(self.child_pid.as_raw());
        if let Some(u) = uid {
            if u != 0 {
                return Some(u);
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
                        if u != 0 {
                            return Some(u);
                        }
                    }
                }
            }
        }

        None
    }

    /// Read the real UID of a process from /proc/<pid>/status
    fn uid_of_pid(pid: i32) -> Option<u32> {
        let content = std::fs::read_to_string(format!("/proc/{}/status", pid)).ok()?;
        for line in content.lines() {
            if line.starts_with("Uid:") {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 2 {
                    return parts[1].parse().ok();
                }
            }
        }
        None
    }

    /// Get the home directory of the child process's owner
    pub fn child_home_dir(&self) -> Option<String> {
        let uid = self.child_uid()?;

        // Use getpwuid to get user info
        unsafe {
            let pwd = libc::getpwuid(uid);
            if pwd.is_null() {
                return None;
            }
            let home = std::ffi::CStr::from_ptr((*pwd).pw_dir);
            home.to_str().ok().map(|s| s.to_string())
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        // Close master fd first — this causes EIO on the slave side,
        // prompting well-behaved children to exit on their own.
        // This is the sole drop of the master, before we wait for its child.
        unsafe { ManuallyDrop::drop(&mut self.master) };

        // Send SIGHUP to the entire process group (bash + all its children).
        // forkpty calls setsid(), so child_pid == process group ID.
        let pgid = Pid::from_raw(-self.child_pid.as_raw());
        let _ = nix::sys::signal::kill(pgid, nix::sys::signal::Signal::SIGHUP);

        // Wait with timeout: try non-blocking waits for up to 500ms, then SIGKILL
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        loop {
            match waitpid(self.child_pid, Some(WaitPidFlag::WNOHANG)) {
                Ok(nix::sys::wait::WaitStatus::StillAlive) => {
                    if std::time::Instant::now() >= deadline {
                        log::warn!(
                            "Child {} did not exit after SIGHUP, sending SIGKILL to process group",
                            self.child_pid
                        );
                        let _ = nix::sys::signal::kill(pgid, nix::sys::signal::Signal::SIGKILL);
                        // Non-blocking wait after SIGKILL (max 500ms)
                        let kill_deadline =
                            std::time::Instant::now() + std::time::Duration::from_millis(500);
                        loop {
                            match waitpid(self.child_pid, Some(WaitPidFlag::WNOHANG)) {
                                Ok(nix::sys::wait::WaitStatus::StillAlive) => {
                                    if std::time::Instant::now() >= kill_deadline {
                                        log::error!(
                                            "Child {} still alive after SIGKILL, abandoning",
                                            self.child_pid
                                        );
                                        break;
                                    }
                                    std::thread::sleep(std::time::Duration::from_millis(10));
                                }
                                _ => break,
                            }
                        }
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                _ => break, // Exited or error
            }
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
/// - \s  Kernel name (e.g., Linux)
/// - \t  Current time
/// - \v  Kernel version
/// - \\  Literal backslash
///
/// Returns None if /etc/issue doesn't exist or can't be read.
pub fn read_issue(tty_name: &str) -> Option<String> {
    let content = std::fs::read_to_string("/etc/issue").ok()?;
    Some(expand_issue(&content, tty_name))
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

    while let Some(c) = chars.next() {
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
    #[ignore = "requires BCON_TEST_USER to name a non-root test account with a login shell"]
    fn authenticated_pane_pty_is_writable_by_its_shell_user() {
        let name = std::env::var("BCON_TEST_USER").expect("set BCON_TEST_USER");
        let user = User::from_name(&name).unwrap().unwrap();
        assert!(!user.uid.is_root());

        let reference = openpty(None, None).unwrap();
        let tty_gid = nix::sys::stat::fstat(reference.slave.as_raw_fd())
            .unwrap()
            .st_gid;
        let pty = Pty::spawn_as_user(80, 24, "xterm", &[], user.uid.as_raw()).unwrap();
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
    }
}
