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

/// Invoked via exec from the user's login profile, with PAM credentials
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
        "Use exec in the login profile"
    );
    let shell = User::from_uid(uid)?.context("Missing login account")?.shell;
    let name = std::env::var_os(ENDPOINT).context("Not a bcon service login")?;
    let socket = UnixStream::connect_addr(&SocketAddr::from_abstract_name(name.as_bytes())?)?;
    ensure!(
        getsockopt(&socket, PeerCredentials)?.uid() == 0,
        "Expected system console"
    );
    let mut mask = SigSet::empty();
    mask.add(Signal::SIGCHLD);
    mask.thread_block()?;
    // A login profile can ignore SIGCHLD. We need waitable shell children.
    unsafe {
        nix::sys::signal::signal(Signal::SIGCHLD, nix::sys::signal::SigHandler::SigDfl)?;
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
                let mut closed = children.swap_remove(i);
                let pid = Pid::from_raw(closed.child.id() as i32);
                if reaper()
                    .as_ref()
                    .is_none_or(|tx| tx.send(Reap::Child(pid)).is_err())
                {
                    let _ = closed.child.kill();
                    closed.child.wait()?;
                }
            }
        }
        if fds[0].revents != 0 && !request(&socket, &shell, &mut children)? {
            break;
        }
    }
    finish_reaping();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        drop(a);
        assert!(!left.alive() && right.alive());
        drop(b);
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
