//! Open a login user's staged Kitty image with that user's filesystem permissions.
use anyhow::{anyhow, ensure, Context, Result};
use nix::fcntl::{openat, OFlag};
use nix::sys::socket::{recvmsg, sendmsg, ControlMessage, ControlMessageOwned, MsgFlags};
use nix::sys::stat::Mode;
use nix::unistd::{Uid, User};
use std::fs::File;
use std::io::{IoSlice, IoSliceMut, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Component, Path};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const MAX_PATH: usize = 4096;

fn open_staged(path: &Path) -> Result<File> {
    let uid = Uid::effective();
    ensure!(!uid.is_root(), "image opener requires a login user");
    let runtime_dir = format!("/run/user/{uid}");
    let (base, relative) = ["/tmp", "/dev/shm", &runtime_dir]
        .into_iter()
        .find_map(|base| path.strip_prefix(base).ok().map(|rest| (base, rest)))
        .context("image is outside a temporary directory")?;
    let mut dir = File::open(base)?;
    let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let mut parts = relative.components().peekable();
    while let Some(Component::Normal(name)) = parts.next() {
        if parts.peek().is_some() {
            let fd = openat(
                dir.as_raw_fd(),
                name,
                flags | OFlag::O_DIRECTORY,
                Mode::empty(),
            )?;
            dir = unsafe { File::from_raw_fd(fd) };
        } else {
            let parent = dir.metadata()?;
            ensure!(
                parent.uid() == uid.as_raw() && parent.mode() & 0o077 == 0,
                "expected a private image directory owned by the login user"
            );
            let fd = openat(
                dir.as_raw_fd(),
                name,
                flags | OFlag::O_NONBLOCK | OFlag::O_NOCTTY,
                Mode::empty(),
            )?;
            let file = unsafe { File::from_raw_fd(fd) };
            let meta = file.metadata()?;
            ensure!(
                meta.uid() == uid.as_raw() && meta.is_file(),
                "expected a user-owned regular file"
            );
            return Ok(file);
        }
    }
    Err(anyhow!("invalid image path"))
}

pub struct SessionImageOpener {
    uid: Uid,
    child: Child,
    socket: UnixStream,
}

impl Drop for SessionImageOpener {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl SessionImageOpener {
    fn start(uid: Uid) -> Result<Self> {
        ensure!(!uid.is_root(), "no unprivileged login for this pane");
        let user = User::from_uid(uid)?.context("unknown login user")?;
        let (socket, worker) = UnixStream::pair()?;
        let timeout = Some(Duration::from_secs(1));
        socket.set_read_timeout(timeout)?;
        socket.set_write_timeout(timeout)?;
        let mut cmd = Command::new("/proc/self/exe");
        cmd.arg("--open-session-images")
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::from(OwnedFd::from(worker)))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let max_fd = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
        ensure!(max_fd > 0, "cannot determine descriptor limit");
        unsafe {
            cmd.pre_exec(move || {
                // Do not pass the service's display, input or PTY descriptors into a user process.
                if libc::syscall(
                    libc::SYS_close_range,
                    3u32,
                    u32::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                ) < 0
                {
                    for fd in 3..max_fd as i32 {
                        if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0 {
                            let error = std::io::Error::last_os_error();
                            if error.raw_os_error() != Some(libc::EBADF) {
                                return Err(error);
                            }
                        }
                    }
                }
                // Private staging files need no supplementary groups.
                nix::unistd::setgroups(&[])?;
                nix::unistd::setgid(user.gid)?;
                nix::unistd::setuid(uid)?;
                Ok(())
            });
        }
        Ok(Self {
            uid,
            child: cmd.spawn()?,
            socket,
        })
    }

    pub fn open(slot: &mut Option<Self>, login_uid: Option<u32>, path: &str) -> Result<File> {
        ensure!(
            !path.is_empty() && path.len() <= MAX_PATH,
            "invalid image path length"
        );
        if !Uid::effective().is_root() {
            return open_staged(Path::new(path));
        }
        let uid = login_uid.filter(|id| *id != 0).map(Uid::from_raw);
        if slot.as_ref().map(|s| s.uid) != uid {
            *slot = None;
        }
        let uid = uid.context("no unprivileged login for this pane")?;
        if slot.is_none() {
            *slot = Some(Self::start(uid)?);
        }
        let result = slot.as_mut().unwrap().request(path);
        if result.is_err() {
            *slot = None; // Discard a broken or timed-out connection before the next frame.
        }
        result?.context("image is not accessible in the login user's staging directory")
    }

    fn request(&mut self, path: &str) -> Result<Option<File>> {
        let mut request = Vec::with_capacity(2 + path.len());
        request.extend_from_slice(&(path.len() as u16).to_be_bytes());
        request.extend_from_slice(path.as_bytes());
        self.socket.write_all(&request)?;
        let mut reply = [0];
        let mut iov = [IoSliceMut::new(&mut reply)];
        let mut space = nix::cmsg_space!([RawFd; 1]);
        let msg = recvmsg::<()>(
            self.socket.as_raw_fd(),
            &mut iov,
            Some(&mut space),
            MsgFlags::MSG_CMSG_CLOEXEC,
        )?;
        let files: Vec<File> = msg
            .cmsgs()
            .filter_map(|cmsg| match cmsg {
                ControlMessageOwned::ScmRights(fds) => Some(fds),
                _ => None,
            })
            .flatten()
            .map(|fd| unsafe { File::from_raw_fd(fd) })
            .collect();
        ensure!(
            msg.bytes == 1 && !msg.flags.contains(MsgFlags::MSG_CTRUNC) && files.len() <= 1,
            "invalid image opener response"
        );
        let file = files.into_iter().next();
        if let Some(file) = &file {
            let meta = file.metadata()?;
            ensure!(
                meta.uid() == self.uid.as_raw() && meta.is_file(),
                "unexpected image descriptor"
            );
        }
        Ok(file)
    }
}

/// The caller supplies a bidirectional socket as stdin. Only the descriptor
/// crosses this socket, so large frames do not take another trip through a pipe.
pub fn run() -> Result<()> {
    ensure!(
        !Uid::effective().is_root(),
        "image opener requires a login user"
    );
    let mut input = std::io::stdin().lock();
    let mut path = [0; MAX_PATH];
    loop {
        let mut length = [0; 2];
        if input.read(&mut length[..1])? == 0 {
            return Ok(());
        }
        input.read_exact(&mut length[1..])?;
        let size = u16::from_be_bytes(length) as usize;
        ensure!(size > 0 && size <= path.len(), "invalid image path length");
        input.read_exact(&mut path[..size])?;
        let file = std::str::from_utf8(&path[..size])
            .ok()
            .and_then(|name| open_staged(Path::new(name)).ok());
        let iov = [IoSlice::new(&[0])];
        if let Some(file) = file {
            sendmsg::<()>(
                0,
                &iov,
                &[ControlMessage::ScmRights(&[file.as_raw_fd()])],
                MsgFlags::MSG_NOSIGNAL,
                None,
            )?;
        } else {
            sendmsg::<()>(0, &iov, &[], MsgFlags::MSG_NOSIGNAL, None)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    #[test]
    fn private_staging_directory_is_required_for_default_file_transfers() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let path = temp.path().join("frame");
        std::fs::write(&path, b"test image").unwrap();
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        if Uid::effective().is_root() {
            assert!(open_staged(&path).is_err());
            return;
        }
        let mut contents = String::new();
        open_staged(&path)
            .unwrap()
            .read_to_string(&mut contents)
            .unwrap();
        assert_eq!(contents, "test image");
        let alias = temp.path().join("alias");
        symlink(&path, &alias).unwrap();
        assert!(open_staged(&alias).is_err());
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(open_staged(&path).is_err());
    }
}
