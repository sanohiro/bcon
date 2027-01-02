//! Optional, unprivileged login-shell supervisor. login still owns PAM and
//! waits for its direct child. Only the service sends file descriptors.
use super::*;
use nix::sys::socket::{
    getsockopt, recvmsg, sendmsg, sockopt::PeerCredentials, ControlMessage, ControlMessageOwned, MsgFlags,
};
use std::io::{IoSlice, IoSliceMut};
use std::os::fd::FromRawFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::sync::Arc;

const ENDPOINT: &str = "BCON_LOGIN_SOCKET";

// util-linux 2.42 introduced --shell. Older login implementations can use
// -s for a different purpose. Probe the advertised long option, not the distro.
fn supports_shell(help: &[u8]) -> bool {
    String::from_utf8_lossy(help).lines().any(|line| {
        let mut words = line.split_ascii_whitespace();
        words.next() == Some("-s,") && words.next() == Some("--shell")
    })
}

pub(super) fn available() -> bool {
    use std::process::Stdio;
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let mut check = Command::new("/bin/login");
        check
            .arg("--help")
            .env_clear()
            .env("LC_ALL", "C")
            .stdin(Stdio::null());
        crate::utils::isolate_child_fds(&mut check).is_ok()
            && check
                .output()
                .is_ok_and(|out| out.status.success() && supports_shell(&out.stdout))
    })
}

// Leave restricted shells, wrappers and privileged accounts entirely to login.
fn eligible(uid: Uid, shell: &std::path::Path) -> bool {
    !uid.is_root()
        && matches!(
            shell.to_str(),
            Some(
                "/bin/bash"
                    | "/usr/bin/bash"
                    | "/bin/sh"
                    | "/usr/bin/sh"
                    | "/bin/dash"
                    | "/usr/bin/dash"
                    | "/bin/zsh"
                    | "/usr/bin/zsh"
                    | "/bin/fish"
                    | "/usr/bin/fish"
            )
        )
}

pub(super) fn configure_login(cmd: &mut Command, name: &str) {
    let Some(endpoint) = std::env::var_os(ENDPOINT) else {
        return;
    };
    // login interprets a shell containing spaces as a shell command. Use
    // only the fixed installation paths, never arguments or profile text.
    let Ok(exe) = std::env::current_exe() else { return };
    if !matches!(exe.to_str(), Some("/usr/bin/bcon" | "/usr/local/bin/bcon")) {
        return;
    }
    let Ok(Some(user)) = User::from_name(name) else {
        return;
    };
    if eligible(user.uid, &user.shell) {
        cmd.env(ENDPOINT, endpoint).arg("--shell").arg(exe);
    }
}

pub(super) fn listen(cmd: &mut Command) -> Result<UnixListener> {
    // Linux autobind. The name is public and never used for authorization.
    let listener = UnixListener::bind("")?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    cmd.env(
        ENDPOINT,
        std::ffi::OsStr::from_bytes(address.as_abstract_name().context("Missing login endpoint")?),
    );
    Ok(listener)
}

pub struct Session {
    socket: UnixStream,
    pub(super) uid: u32,
    leader: Pid,
}

pub(super) struct Pane {
    pub session: Arc<Session>,
    pub lifetime: UnixStream,
}

impl Pane {
    pub fn alive(&self) -> bool {
        let mut p = libc::pollfd {
            fd: self.lifetime.as_raw_fd(),
            events: libc::POLLRDHUP,
            revents: 0,
        };
        // SAFETY: one live descriptor, no blocking.
        unsafe { libc::poll(&mut p, 1, 0) <= 0 }
    }
}

impl Pty {
    // Accept only the authenticated login child that owns the controlling
    // terminal. Other processes of the same account cannot claim this login.
    pub fn start_session(&mut self) -> Result<Option<Pty>> {
        let Some(listener) = &self.listener else {
            return Ok(None);
        };
        // The pane still has to show what login printed, such as the message
        // of the day. The supervisor waits for its first request.
        if self.unread_output() { return Ok(None); }
        let socket = match listener.accept() {
            Ok((socket, _)) => socket,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let peer = getsockopt(&socket, PeerCredentials)?;
        let pid = peer.pid();
        if peer.uid() == 0
            || pid <= 1
            || unsafe { libc::tcgetsid(self.master_fd()) } != pid
            || !self.is_alive()
            || self.find_logged_in_uid() != Some((pid, peer.uid()))
        {
            return Ok(None);
        }
        socket.set_nonblocking(true)?;
        let session = Arc::new(Session {
            socket,
            uid: peer.uid(),
            leader: Pid::from_raw(pid),
        });
        let mut size = Winsize {
            ws_row: 0,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        if unsafe { libc::ioctl(self.master_fd(), libc::TIOCGWINSZ, &mut size) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let pane = session.spawn(size)?;
        self.listener = None;
        self.exit_grace = LOGIN_GRACE;
        Ok(Some(std::mem::replace(self, pane)))
    }
}

impl Session {
    pub fn spawn(self: Arc<Self>, size: Winsize) -> Result<Pty> {
        let pty = open_pty(&size)?;
        nix::sys::stat::fchmod(
            pty.slave.as_raw_fd(),
            nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR,
        )?;
        nix::unistd::fchown(pty.slave.as_raw_fd(), Some(Uid::from_raw(self.uid)), None)?;
        let (lifetime, child) = UnixStream::pair()?;
        let fds = [pty.slave.as_raw_fd(), child.as_raw_fd()];
        sendmsg::<()>(
            self.socket.as_raw_fd(),
            &[IoSlice::new(b"S")],
            &[ControlMessage::ScmRights(&fds)],
            MsgFlags::MSG_NOSIGNAL,
            None,
        )?;
        let mut pane = Pty::from_master(pty.master, self.leader);
        pane.shared = Some(Pane {
            session: self,
            lifetime,
        });
        Ok(pane)
    }

    pub fn activity(&self) {
        let _ = sendmsg::<()>(
            self.socket.as_raw_fd(),
            &[IoSlice::new(b"A")],
            &[],
            MsgFlags::MSG_NOSIGNAL,
            None,
        );
    }
}

struct Shell {
    child: std::process::Child,
    lifetime: UnixStream,
}

impl Shell {
    fn reap(mut self) -> Result<()> {
        Ok(super::reap(&mut self.child)?)
    }
}

fn request(socket: &UnixStream, shell: &std::path::Path, children: &mut Vec<Shell>) -> Result<bool> {
    let mut byte = [0u8];
    let mut iov = [IoSliceMut::new(&mut byte)];
    let mut space = nix::cmsg_space!([RawFd; 2]);
    let msg = recvmsg::<()>(
        socket.as_raw_fd(),
        &mut iov,
        Some(&mut space),
        MsgFlags::MSG_CMSG_CLOEXEC,
    )?;
    let mut fds: Vec<OwnedFd> = msg
        .cmsgs()
        .filter_map(|c| match c {
            ControlMessageOwned::ScmRights(fds) => Some(fds),
            _ => None,
        })
        .flatten()
        .map(|fd| unsafe { OwnedFd::from_raw_fd(fd) })
        .collect();
    if msg.bytes == 0 {
        return Ok(false);
    }
    ensure!(
        !msg.flags.contains(MsgFlags::MSG_CTRUNC),
        "Truncated login request"
    );
    if byte == *b"A" && fds.is_empty() {
        // logind tracks the original login PTY. Update only its atime, as
        // the logged-in user, for input observed by the active console.
        let times = [
            libc::timespec {
                tv_sec: 0,
                tv_nsec: libc::UTIME_NOW,
            },
            libc::timespec {
                tv_sec: 0,
                tv_nsec: libc::UTIME_OMIT,
            },
        ];
        unsafe {
            libc::futimens(0, times.as_ptr());
        }
        return Ok(true);
    }
    ensure!(byte == *b"S" && fds.len() == 2, "Invalid login request");
    let lifetime = UnixStream::from(fds.pop().unwrap());
    let slave = fds.pop().unwrap();
    let mut cmd = Command::new(shell);
    cmd.arg0(format!(
        "-{}",
        shell.file_name().context("Missing shell name")?.to_string_lossy()
    ))
    .env("SHELL", shell)
    .env_remove(ENDPOINT)
    .stdin(slave.try_clone()?)
    .stdout(slave.try_clone()?)
    .stderr(slave);
    unsafe {
        cmd.pre_exec(prepare_child_tty);
    }
    match cmd.spawn() {
        Ok(child) => children.push(Shell { child, lifetime }),
        // A per-user process limit must not take down unrelated panes.
        Err(_) if !children.is_empty() => return Ok(true),
        Err(e) => return Err(e.into()),
    }
    Ok(true)
}

/// Invoked as -bcon by login after authentication, with PAM credentials
/// and limits already installed. No privilege transitions here.
pub fn run() -> Result<()> {
    use nix::sys::signal::{SigSet, Signal};
    use nix::sys::signalfd::{SfdFlags, SignalFd};
    let uid = Uid::current();
    ensure!(
        !uid.is_root() && uid == Uid::effective(),
        "Expected non-root login"
    );
    ensure!(
        nix::unistd::getsid(None)? == Pid::this(),
        "Expected the login session leader"
    );
    let shell = User::from_uid(uid)?.context("Missing login account")?.shell;
    // PAM can retry with a different account. Never trust the initial name.
    ensure!(
        eligible(uid, &shell),
        "Login account changed. Log in again with the new account."
    );
    let name = std::env::var_os(ENDPOINT).context("Not a bcon service login")?;
    let socket = UnixStream::connect_addr(&SocketAddr::from_abstract_name(name.as_bytes())?)?;
    ensure!(
        getsockopt(&socket, PeerCredentials)?.uid() == 0,
        "Expected system console"
    );
    let mut mask = SigSet::empty();
    mask.add(Signal::SIGCHLD);
    mask.thread_block()?;
    // Ensure we have waitable children even if the launcher ignored SIGCHLD.
    unsafe {
        nix::sys::signal::signal(Signal::SIGCHLD, nix::sys::signal::SigHandler::SigDfl)?;
        // The login PTY hangs up at logout. Stay to end the remaining shells,
        // the closed control socket ends this process.
        nix::sys::signal::signal(Signal::SIGHUP, nix::sys::signal::SigHandler::SigIgn)?;
    }
    let mut signals = SignalFd::with_flags(&mask, SfdFlags::SFD_CLOEXEC | SfdFlags::SFD_NONBLOCK)?;
    let mut children: Vec<Shell> = Vec::new();
    let poll = |fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let mut fds = vec![poll(socket.as_raw_fd()), poll(signals.as_raw_fd())];
        fds.extend(children.iter().map(|c| poll(c.lifetime.as_raw_fd())));
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, -1) } < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e.into());
        }
        while signals.read_signal()?.is_some() {}
        for i in (0..children.len()).rev() {
            if children[i].child.try_wait()?.is_some() {
                children.swap_remove(i);
            } else if fds[i + 2].revents != 0 {
                // The master has already sent HUP. Give the shell the same
                // grace period as a directly spawned shell, under its own UID.
                children.swap_remove(i).reap()?;
            }
        }
        if fds[0].revents != 0 {
            let result = request(&socket, &shell, &mut children);
            if matches!(result, Ok(true)) {
                continue;
            }
            // Losing the control socket can precede the individual PTY
            // closures. Give every remaining shell the same grace period.
            for shell in children {
                let pid = Pid::from_raw(shell.child.id() as i32);
                let _ = nix::sys::signal::kill(pid, Signal::SIGHUP);
                shell.reap()?;
            }
            finish_reaping();
            return result.map(|_| ());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_explicit_login_shell_support() {
        assert!(supports_shell(
            b" -s, --shell <path>  define the shell to log in to"
        ));
        assert!(!supports_shell(b" -s, --silent\n --shell-command"));
        assert!(!supports_shell(b" -s, --shell-command <command>"));
    }

    #[test]
    fn leave_special_accounts_to_login() {
        let user = Uid::from_raw(1000);
        assert!(eligible(user, "/bin/bash".as_ref()));
        assert!(!eligible(Uid::from_raw(0), "/bin/bash".as_ref()));
        for shell in [
            "/usr/sbin/nologin",
            "/bin/false",
            "/bin/rbash",
            "/custom/bash",
            "",
        ] {
            assert!(!eligible(user, shell.as_ref()));
        }
    }

    /// The supervisor of the next test, started from a copy of this program.
    #[test]
    #[ignore]
    fn supervisor_process() {
        if std::env::var_os(ENDPOINT).is_some() { let _ = run(); }
    }

    /// A closed pane has 30 seconds to end, but not beyond the logout, and
    /// login must live long enough to close the PAM session.
    #[test]
    fn requires_pty_closed_shell_ends_with_the_login() -> Result<()> {
        use std::{os::unix::fs::PermissionsExt, time::{Duration, Instant}};
        if !Uid::effective().is_root() { return Ok(()); }
        let Some(user) = (1000..1010).find_map(|uid| User::from_uid(Uid::from_raw(uid)).ok().flatten()
            .filter(|user| eligible(user.uid, &user.shell))) else { return Ok(()) };
        let dir = tempfile::tempdir()?;
        std::fs::set_permissions(dir.path(), PermissionsExt::from_mode(0o777))?;
        let (exe, pid_file, closed) = (dir.path().join("supervisor"), dir.path().join("pid"), dir.path().join("closed"));
        std::fs::copy(std::env::current_exe()?, &exe)?;
        // Like login: pass the hangup on, wait for the session, then clean up.
        let mut cmd = Command::new("perl");
        cmd.env("EXE", &exe).env("ID", user.uid.to_string()).env("CLOSED", &closed).args(["-e", r#"use POSIX;
            chown $ENV{ID}, -1, POSIX::ttyname(0);
            my $pid; $SIG{HUP} = sub { kill 'HUP', -$pid if $pid }; ioctl(STDIN, 0x5422, 0);
            if (!($pid = fork())) {
                $SIG{HUP} = 'DEFAULT'; POSIX::setsid(); ioctl(STDIN, 0x540E, 1); POSIX::setuid($ENV{ID});
                exec $ENV{EXE}, '--exact', 'terminal::pty::session::tests::supervisor_process', '--ignored', '--nocapture';
            }
            1 while waitpid($pid, 0) == -1 && $!{EINTR};
            open(F, '>', $ENV{CLOSED});"#]);
        unsafe { cmd.pre_exec(prepare_child_tty) };
        let listener = listen(&mut cmd)?;
        let size = Winsize { ws_row: 24, ws_col: 80, ws_xpixel: 0, ws_ypixel: 0 };
        let mut first = Pty::spawn_command(cmd, open_pty(&size)?, "xterm", &[])?;
        first.listener = Some(listener);
        let end = Instant::now() + Duration::from_secs(10);
        let mut shown = Vec::new();
        let anchor = loop {
            let mut buf = [0; 4096];
            if let Ok(n) = first.read(&mut buf) { shown.extend_from_slice(&buf[..n]); }
            if let Some(anchor) = first.start_session()? { break anchor; }
            assert!(Instant::now() < end, "no session: {}", String::from_utf8_lossy(&shown));
            std::thread::sleep(Duration::from_millis(5));
        };
        let second = first.session().unwrap().clone().spawn(size)?;
        second.write_all(format!("trap '' HUP; echo $$ > {}; while :; do sleep 0.2; done\n", pid_file.display()).as_bytes())?;
        let pid = loop {
            if let Some(pid) = std::fs::read_to_string(&pid_file).ok().and_then(|s| s.trim().parse().ok()) { break Pid::from_raw(pid); }
            assert!(Instant::now() < end, "no shell");
            std::thread::sleep(Duration::from_millis(5));
        };
        let alive = || std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|stat| !stat.rsplit(") ").next().unwrap().starts_with('Z'));
        drop(second);
        std::thread::sleep(Duration::from_millis(700));
        assert!(alive(), "the closed pane had no time to end");
        drop(first);
        drop(anchor);
        finish_reaping();
        let left = alive();
        if left { let _ = nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGKILL); }
        assert!(!left, "the shell outlived the login");
        assert!(closed.exists(), "login was killed before its cleanup");
        Ok(())
    }

    /// login prints the last login and the message of the day right before
    /// it starts the supervisor.
    #[test]
    fn requires_pty_login_messages_stay_in_the_pane() -> Result<()> {
        if !Uid::effective().is_root() { return Ok(()); }
        let mut cmd = Command::new("perl");
        cmd.args(["-e", r#"use Socket; $| = 1; print "Last login: today\n"; socket(S, AF_UNIX, SOCK_STREAM, 0) or die;
            connect(S, pack_sockaddr_un("\0" . $ENV{BCON_LOGIN_SOCKET})) or die $!; sleep 5"#]);
        unsafe {
            cmd.pre_exec(|| { prepare_child_tty()?; nix::unistd::setuid(Uid::from_raw(1000))?; Ok(()) });
        }
        let listener = listen(&mut cmd)?;
        let size = Winsize { ws_row: 24, ws_col: 80, ws_xpixel: 0, ws_ypixel: 0 };
        let mut pty = Pty::spawn_command(cmd, open_pty(&size)?, "xterm", &[])?;
        pty.listener = Some(listener);
        let mut shown = Vec::new();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
        // The main loop wakes, looks for the supervisor and then reads output.
        let anchor = loop {
            assert!(std::time::Instant::now() < end, "no session");
            let mut fd = pty.session_poll().unwrap();
            unsafe { libc::poll(&mut fd, 1, 1000) };
            if let Some(anchor) = pty.start_session()? { break anchor; }
            let mut buf = [0; 4096];
            let n = pty.read(&mut buf)?;
            shown.extend_from_slice(&buf[..n]);
        };
        assert!(!anchor.unread_output());
        assert_eq!(shown, b"Last login: today\r\n");
        Ok(())
    }

    #[test]
    fn disconnect_ends_only_its_own_pane() -> Result<()> {
        let (socket, _peer) = UnixStream::pair()?;
        let session = Arc::new(Session {
            socket,
            uid: Uid::current().as_raw(),
            leader: Pid::this(),
        });
        let (first, a) = UnixStream::pair()?;
        let (second, b) = UnixStream::pair()?;
        let left = Pane {
            session: session.clone(),
            lifetime: first,
        };
        let right = Pane {
            session,
            lifetime: second,
        };
        assert!(left.alive() && right.alive());
        // A concurrent fork can hold a copy until exec. Explicit shutdown
        // signals the peer even while another test is spawning a process.
        a.shutdown(std::net::Shutdown::Both)?;
        assert!(!left.alive() && right.alive());
        b.shutdown(std::net::Shutdown::Both)?;
        assert!(!right.alive());
        Ok(())
    }

    #[test]
    fn shell_request_requires_both_descriptors() -> Result<()> {
        use std::io::Write;
        let (mut sender, receiver) = UnixStream::pair()?;
        let mut children = Vec::new();
        let shell = std::path::Path::new("/bin/false");
        sender.write_all(b"S")?;
        assert!(request(&receiver, shell, &mut children).is_err());
        assert!(children.is_empty());
        drop(sender);
        assert!(!request(&receiver, shell, &mut children)?);
        Ok(())
    }
}
