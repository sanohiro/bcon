//! Open a login user's Kitty image with that user's filesystem permissions.
use super::kitty::{self, KittyParams};
use anyhow::{anyhow, ensure, Context, Result};
use nix::fcntl::{openat, OFlag};
use nix::sys::socket::{recvmsg, sendmsg, ControlMessage, ControlMessageOwned, MsgFlags};
use nix::sys::stat::Mode;
use nix::unistd::{Uid, User};
use std::fs::File;
use std::io::{IoSlice, IoSliceMut, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Component, Path};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const MAX_PATH: usize = 4096;
// Two high bits of the request length select the opener. Only temporary
// files and shared memory need an acknowledgement after the read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub(super) enum Source {
    Staged = 0,
    File = 1,
    Temporary = 2,
    Shared = 3,
}

enum Cleanup {
    None,
    Temporary { dir: File, name: std::ffi::OsString },
    Shared(std::ffi::CString),
}

impl Cleanup {
    fn after_read(self, file: &File) -> Result<()> {
        match self {
            Self::None => {}
            Self::Shared(name) => kitty::unlink_if_same(file, &name),
            Self::Temporary { dir, name } => {
                use nix::unistd::{unlinkat, UnlinkatFlags};
                let opened = file.metadata()?;
                let current = match nix::sys::stat::fstatat(
                    dir.as_raw_fd(),
                    name.as_os_str(),
                    nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW,
                ) {
                    Ok(current) => current,
                    Err(nix::errno::Errno::ENOENT) => return Ok(()),
                    Err(err) => return Err(err.into()),
                };
                if current.st_dev == opened.dev() && current.st_ino == opened.ino() {
                    match unlinkat(
                        Some(dir.as_raw_fd()),
                        name.as_os_str(),
                        UnlinkatFlags::NoRemoveDir,
                    ) {
                        Ok(()) | Err(nix::errno::Errno::ENOENT) => {}
                        Err(err) => return Err(err.into()),
                    }
                }
            }
        }
        Ok(())
    }
}

impl Source {
    fn open(self, name: &str) -> Result<(File, Cleanup)> {
        ensure!(
            !Uid::effective().is_root(),
            "image opener requires a login user"
        );
        match self {
            Self::Shared => {
                let (file, key) = kitty::open_owned_shm(name).map_err(anyhow::Error::msg)?;
                Ok((file, Cleanup::Shared(key)))
            }
            Self::File => {
                // Inspect the inode without opening a device or FIFO. Reopening
                // the pinned file checks read permission as the session user.
                let pinned = File::options()
                    .read(true)
                    .custom_flags(libc::O_PATH)
                    .open(name)?;
                ensure!(
                    pinned.metadata()?.is_file(),
                    "expected a regular image file"
                );
                let file = File::open(format!("/proc/self/fd/{}", pinned.as_raw_fd()))?;
                Ok((file, Cleanup::None))
            }
            Self::Staged => open_staged(Path::new(name), false),
            // Show a file from another directory, such as TMPDIR, but keep it.
            Self::Temporary => open_staged(Path::new(name), true).or_else(|_| Self::File.open(name)),
        }
    }
}

// Anchor every lookup and the eventual unlink to the approved tree.
fn open_staged(path: &Path, temporary: bool) -> Result<(File, Cleanup)> {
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
            if !temporary {
                ensure!(
                    parent.uid() == uid.as_raw() && parent.mode() & 0o077 == 0,
                    "expected a private image directory owned by the login user"
                );
            }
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
            let protected_parent = (parent.uid() == uid.as_raw() || parent.uid() == 0)
                && (parent.mode() & 0o022 == 0 || parent.mode() & libc::S_ISVTX != 0);
            let cleanup = if temporary
                && protected_parent
                && path.to_string_lossy().contains("tty-graphics-protocol")
            {
                Cleanup::Temporary {
                    dir,
                    name: name.to_owned(),
                }
            } else {
                Cleanup::None
            };
            return Ok((file, cleanup));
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
        super::pty::end_helper(&mut self.child);
    }
}

impl SessionImageOpener {
    fn start(uid: Uid) -> Result<Self> {
        ensure!(!uid.is_root(), "no unprivileged login for this pane");
        let user = User::from_uid(uid)?.context("unknown login user")?;
        let groups = nix::unistd::getgrouplist(&std::ffi::CString::new(user.name)?, user.gid)?;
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
        crate::utils::isolate_child_fds(&mut cmd)?;
        unsafe {
            cmd.pre_exec(move || {
                nix::unistd::setsid()?;
                nix::unistd::setgroups(&groups)?;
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

    pub(super) fn read(
        slot: &mut Option<Self>,
        login_uid: Option<u32>,
        source: Source,
        path: &str,
        params: &KittyParams,
        spare: Vec<u8>,
    ) -> Result<kitty::DecodedImage> {
        let shared = source == Source::Shared;
        ensure!(
            !path.is_empty() && path.len() <= MAX_PATH,
            "invalid image path length"
        );
        if !Uid::effective().is_root() {
            if shared {
                log::info!(
                    "Kitty: reading image from shared memory: {}",
                    path.escape_debug()
                );
                return kitty::read_shared_memory(path, params, spare).map_err(anyhow::Error::msg);
            }
            if source == Source::File {
                log::info!("Kitty: reading image from file: {}", path.escape_debug());
            }
            let (file, cleanup) = source.open(path)?;
            let data = kitty::read_regular_image(&file, params)
                .and_then(|data| kitty::decode_payload(params, data))
                .map_err(anyhow::Error::msg)?;
            if let Err(e) = cleanup.after_read(&file) { cleanup_failed(&e); }
            return Ok(data);
        }
        let uid = login_uid.filter(|id| *id != 0).map(Uid::from_raw);
        if slot.as_ref().map(|s| s.uid) != uid {
            *slot = None;
        }
        let uid = uid.context("no unprivileged login for this pane")?;
        if slot.is_none() {
            *slot = Some(Self::start(uid)?);
        }
        let helper = slot.as_mut().unwrap();
        let result = Self::request(&mut helper.socket, helper.uid, path, source);
        if result.is_err() {
            *slot = None; // Discard a broken or timed-out connection before the next frame.
        }
        let file = result?.context("image is not accessible to the login user")?;
        // Never authorize cleanup for an invalid range. A validated shared
        // object is released even on a short read. Temporary files require a
        // successful read and a protocol-specific name.
        let (valid, pixels) = if shared {
            let range = file
                .metadata()
                .map_err(|e| e.to_string())
                .and_then(|meta| kitty::image_range(&meta, params));
            let validated = range.is_ok() && kitty::raw_layout(params);
            let pixels = range.and_then(|r| kitty::read_shm_pixels(&file, params, r, spare));
            (validated || pixels.is_ok(), pixels)
        } else {
            let pixels = kitty::read_regular_image(&file, params)
                .and_then(|data| kitty::decode_payload(params, data));
            if source != Source::Temporary {
                return pixels.map_err(anyhow::Error::msg);
            }
            (pixels.is_ok(), pixels)
        };
        let socket = &mut slot.as_mut().unwrap().socket;
        let mut ack = [0];
        if let Err(e) = socket
            .write_all(&[u8::from(valid)])
            .and_then(|_| socket.read_exact(&mut ack))
        {
            *slot = None;
            return Err(e.into());
        }
        if ack != [0] { cleanup_failed(&"refused by the login session"); }
        pixels.map_err(anyhow::Error::msg)
    }

    fn request(
        socket: &mut UnixStream,
        uid: Uid,
        path: &str,
        source: Source,
    ) -> Result<Option<File>> {
        let mut request = Vec::with_capacity(2 + path.len());
        let size = path.len() as u16 | ((source as u16) << 14);
        request.extend_from_slice(&size.to_be_bytes());
        request.extend_from_slice(path.as_bytes());
        socket.write_all(&request)?;
        let mut reply = [0];
        let mut iov = [IoSliceMut::new(&mut reply)];
        let mut space = nix::cmsg_space!([RawFd; 1]);
        let msg = recvmsg::<()>(
            socket.as_raw_fd(),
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
                meta.is_file() && (matches!(source, Source::File | Source::Temporary) || meta.uid() == uid.as_raw()),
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
    serve(std::io::stdin().lock())
}

fn serve(mut input: impl Read + AsRawFd) -> Result<()> {
    let fd = input.as_raw_fd();
    let mut path = [0; MAX_PATH];
    loop {
        let mut length = [0; 2];
        if input.read(&mut length[..1])? == 0 {
            return Ok(());
        }
        input.read_exact(&mut length[1..])?;
        let header = u16::from_be_bytes(length);
        let source = match header >> 14 {
            0 => Source::Staged,
            1 => Source::File,
            2 => Source::Temporary,
            _ => Source::Shared,
        };
        let size = (header & 0x3fff) as usize;
        ensure!(size > 0 && size <= path.len(), "invalid image path length");
        input.read_exact(&mut path[..size])?;
        let file = std::str::from_utf8(&path[..size])
            .ok()
            .and_then(|name| source.open(name).ok());
        let iov = [IoSlice::new(&[0])];
        if let Some((file, key)) = file {
            sendmsg::<()>(
                fd,
                &iov,
                &[ControlMessage::ScmRights(&[file.as_raw_fd()])],
                MsgFlags::MSG_NOSIGNAL,
                None,
            )?;
            if matches!(source, Source::Temporary | Source::Shared) {
                let mut cleanup = [0];
                input.read_exact(&mut cleanup)?;
                let failed = cleanup == [1] && key.after_read(&file).is_err();
                let ack = [u8::from(failed)];
                sendmsg::<()>(fd, &[IoSlice::new(&ack)], &[], MsgFlags::MSG_NOSIGNAL, None)?;
            }
        } else {
            sendmsg::<()>(fd, &iov, &[], MsgFlags::MSG_NOSIGNAL, None)?;
        }
    }
}

/// The image was read, so show it even if its file has to stay.
fn cleanup_failed(reason: &dyn std::fmt::Display) {
    log::warn!("Kitty: cannot remove temporary image: {reason}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    #[cfg(target_os = "linux")]
    #[test]
    fn session_shm_cleanup_waits_for_validation_and_preserves_replacements() {
        let uid = Uid::effective();
        if uid.is_root() {
            return;
        }
        let (mut client, worker) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let thread = std::thread::spawn(move || serve(worker));
        let original = tempfile::NamedTempFile::new_in("/dev/shm").unwrap();
        let path = original.path();
        let name = path.file_name().unwrap().to_str().unwrap();
        let request = |socket: &mut UnixStream| {
            SessionImageOpener::request(socket, uid, name, Source::Shared).unwrap()
        };
        let finish = |socket: &mut UnixStream, valid: bool| {
            socket.write_all(&[u8::from(valid)]).unwrap();
            let mut ack = [1];
            socket.read_exact(&mut ack).unwrap();
            assert_eq!(ack, [0]);
        };

        let first = request(&mut client).unwrap();
        finish(&mut client, false);
        assert!(path.exists());

        let second = request(&mut client).unwrap();
        assert_eq!(
            first.metadata().unwrap().ino(),
            second.metadata().unwrap().ino()
        );
        let replacement = tempfile::NamedTempFile::new_in("/dev/shm").unwrap();
        let replacement = replacement.persist(path).unwrap();
        finish(&mut client, true);
        assert!(path.exists());

        let third = request(&mut client).unwrap();
        assert_eq!(
            third.metadata().unwrap().ino(),
            replacement.metadata().unwrap().ino()
        );
        finish(&mut client, true);
        assert!(!path.exists());
        assert!(request(&mut client).is_none());
        drop(client);
        thread.join().unwrap().unwrap();
    }

    #[test]
    fn temporary_cleanup_keeps_unmarked_files_and_replacements() {
        if Uid::effective().is_root() {
            return;
        }
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        for name in ["ordinary", "tty-graphics-protocol-test"] {
            let path = dir.path().join(name);
            std::fs::write(&path, b"old").unwrap();
            let (file, cleanup) = open_staged(&path, true).unwrap();
            if name == "ordinary" {
                cleanup.after_read(&file).unwrap();
                assert_eq!(std::fs::read(&path).unwrap(), b"old");
            } else {
                std::fs::rename(&path, dir.path().join("original")).unwrap();
                std::fs::write(&path, b"new").unwrap();
                cleanup.after_read(&file).unwrap();
                assert_eq!(std::fs::read(&path).unwrap(), b"new");
            }
        }
        let removed = dir.path().join("tty-graphics-protocol-removed");
        std::fs::write(&removed, b"RGB").unwrap();
        let (file, cleanup) = open_staged(&removed, true).unwrap();
        std::fs::remove_file(&removed).unwrap();
        cleanup.after_read(&file).unwrap();
        let link = dir.path().join("tty-graphics-protocol-link");
        symlink(dir.path().join("ordinary"), &link).unwrap();
        assert!(open_staged(&link, true).is_err());
        assert!(Source::File.open("/dev/null").is_err());
    }

    #[test]
    fn temporary_files_of_another_directory_are_read_and_kept() {
        if Uid::effective().is_root() { return; }
        let dir = tempfile::tempdir_in("/var/tmp").unwrap();
        let path = dir.path().join("tty-graphics-protocol-1");
        std::fs::write(&path, b"image").unwrap();
        let (mut file, cleanup) = Source::Temporary.open(path.to_str().unwrap()).unwrap();
        let mut data = String::new();
        file.read_to_string(&mut data).unwrap();
        assert_eq!(data, "image");
        cleanup.after_read(&file).unwrap();
        assert!(path.exists());
    }

    #[test]
    fn a_temporary_file_that_cannot_be_removed_is_still_displayed() {
        if Uid::effective().is_root() { return; }
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let path = dir.path().join("tty-graphics-protocol-locked");
        std::fs::write(&path, b"RGB").unwrap();
        let mode = |mode| std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        mode(0o500);
        let params = KittyParams {
            format: kitty::KittyFormat::Rgb, width: 1, height: 1,
            transmission: kitty::KittyTransmission::TempFile, ..Default::default()
        };
        let image = SessionImageOpener::read(&mut None, None, Source::Temporary,
            path.to_str().unwrap(), &params, Vec::new());
        mode(0o700);
        assert!(image.is_ok(), "{:?}", image.err());
    }

    #[test]
    fn private_staging_directory_is_required_for_restricted_file_transfers() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let path = temp.path().join("frame");
        std::fs::write(&path, b"test image").unwrap();
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        if Uid::effective().is_root() {
            assert!(open_staged(&path, false).is_err());
            return;
        }
        let mut contents = String::new();
        open_staged(&path, false)
            .unwrap()
            .0
            .read_to_string(&mut contents)
            .unwrap();
        assert_eq!(contents, "test image");
        let alias = temp.path().join("alias");
        symlink(&path, &alias).unwrap();
        assert!(open_staged(&alias, false).is_err());
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(open_staged(&path, false).is_err());
    }
}
