//! Utility functions shared across bcon
//!
//! Common helpers that don't fit in specialized modules.

pub(crate) mod background;
pub mod color;
pub(crate) mod decode;
pub(crate) mod priority;
pub(crate) mod service;

/// Read bounded, root-owned system data without hanging on a FIFO.
pub(crate) fn trusted_text(path: &std::path::Path, follow: bool) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let flags = libc::O_NONBLOCK | if follow { 0 } else { libc::O_NOFOLLOW };
    let file = std::fs::OpenOptions::new().read(true).custom_flags(flags).open(path).ok()?;
    let m = file.metadata().ok()?;
    if !m.is_file() || m.uid() != 0 || m.mode() & 0o022 != 0 { return None; }
    let mut text = String::new();
    file.take(65537).read_to_string(&mut text).ok()?;
    (text.len() <= 65536).then_some(text)
}

/// Undo bcon's signalfd mask in a child before exec. Keep other inherited
/// signal choices made by the caller. This only uses async-signal-safe calls.
pub fn unblock_vt_signals() -> std::io::Result<()> {
    unsafe {
        let mut mask = std::mem::zeroed();
        libc::sigemptyset(&mut mask);
        libc::sigaddset(&mut mask, libc::SIGUSR1);
        libc::sigaddset(&mut mask, libc::SIGUSR2);
        if libc::sigprocmask(libc::SIG_UNBLOCK, &mask, std::ptr::null_mut()) < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Only pass stdin, stdout and stderr across a service credential boundary.
/// Drivers may leave DMA buffers inheritable. Mark them close-on-exec in
/// the forked child so Rust can still report exec failures over its pipe.
pub fn isolate_child_fds(cmd: &mut std::process::Command) -> anyhow::Result<()> {
    use std::os::unix::process::CommandExt;

    unsafe {
        cmd.pre_exec(move || {
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) < 0
            {
                mark_child_fds_cloexec()?;
            }
            Ok(())
        });
    }
    Ok(())
}

// Old kernels lack close_range. Enumerate the actual descriptors, including
// ones above a lowered soft limit. No heap allocation or libc directory locks
// are permitted in this child between fork and exec.
fn mark_child_fds_cloexec() -> std::io::Result<()> {
    use rustix::fs::{open, Mode, OFlags, RawDir};
    let directory = open(c"/proc/self/fd", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())?;
    let mut buf = [std::mem::MaybeUninit::uninit(); 4096];
    let mut entries = RawDir::new(directory, &mut buf);
    while let Some(entry) = entries.next() {
        let entry = entry?;
        let Ok(name) = entry.file_name().to_str() else { continue };
        let Ok(fd) = name.parse::<i32>() else { continue };
        // SAFETY: F_SETFD takes an integer flag. Leave the exec error pipe open.
        if fd >= 3 && unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    #[test]
    fn service_exec_drops_inheritable_fds_and_reports_exec_errors() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "test ! -e /proc/self/fd/42"]);
        // Simulate an inheritable driver descriptor in the child only.
        unsafe {
            cmd.pre_exec(|| {
                if libc::dup2(1, 42) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        isolate_child_fds(&mut cmd).unwrap();
        assert!(cmd.status().unwrap().success());

        let mut fallback = Command::new("sh");
        fallback.args(["-c", "test ! -e /proc/self/fd/42"]);
        unsafe {
            fallback.pre_exec(|| {
                if libc::dup2(1, 42) < 0 { return Err(std::io::Error::last_os_error()); }
                mark_child_fds_cloexec()
            });
        }
        assert!(fallback.status().unwrap().success());

        let mut missing = Command::new("/dev/null/no-such-command");
        isolate_child_fds(&mut missing).unwrap();
        assert_eq!(
            missing.spawn().unwrap_err().raw_os_error(),
            Some(libc::ENOTDIR)
        );
    }
}
