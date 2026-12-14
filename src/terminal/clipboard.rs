//! A login pane and its authenticated splits share one clipboard.
use anyhow::{ensure, Result};
use std::cell::RefCell;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub struct Clipboard {
    text: Rc<RefCell<String>>,
    path: Option<PathBuf>,
    /// When the last write to each path failed, shared by clones that may
    /// use other paths. Until a file changes after that, it is older than
    /// `text`.
    write_failed: Rc<std::cell::RefCell<std::collections::HashMap<PathBuf, std::time::SystemTime>>>,
    paste_key: Option<PasteKeys>,
}

struct PasteKeys {
    foreground: libc::pid_t,
    deadline: Instant,
    remaining: u16,
    poll_until: Option<Instant>,
}

// Splits share the clipboard contents, but a paste key belongs to its input pane.
impl Clone for Clipboard {
    fn clone(&self) -> Self {
        Self {
            text: self.text.clone(),
            path: self.path.clone(),
            write_failed: self.write_failed.clone(),
            paste_key: None,
        }
    }
}

impl Clipboard {
    pub fn note_paste_key(&mut self, foreground: Option<libc::pid_t>) {
        let now = Instant::now();
        self.paste_key = foreground.map(|group| {
            let pending = self
                .paste_key
                .as_ref()
                .filter(|p| p.foreground == group && p.deadline > now)
                .map_or(0, |p| p.remaining);
            PasteKeys {
                foreground: group,
                deadline: now + Duration::from_secs(5),
                remaining: pending.saturating_add(1),
                poll_until: None,
            }
        });
    }

    /// Give the app time to request its paste before starting a slow image redraw.
    pub fn reply_poll_deadline(&mut self) -> Option<Instant> {
        let keys = self.paste_key.as_mut()?;
        let now = Instant::now();
        if now >= keys.deadline {
            return None;
        }
        let until = *keys
            .poll_until
            .get_or_insert(now + Duration::from_millis(32));
        (until > now).then_some(until)
    }

    pub fn can_reply_to_read(
        &mut self,
        allow_unprompted: bool,
        foreground: Option<libc::pid_t>,
    ) -> bool {
        let Some(mut keys) = self.paste_key.take() else {
            return allow_unprompted;
        };
        if Some(keys.foreground) != foreground || keys.deadline <= Instant::now() {
            return allow_unprompted;
        }
        keys.remaining -= 1;
        if keys.remaining > 0 {
            self.paste_key = Some(keys);
        }
        true
    }

    pub fn set_path(&mut self, path: &str) {
        let path = (!path.is_empty() && !nix::unistd::Uid::effective().is_root())
            .then(|| PathBuf::from(path));
        // Failures are recorded per path, so a new path needs no reset.
        self.path = path;
    }

    pub fn set(&self, text: String) -> Result<()> {
        ensure!(text.len() <= MAX_BYTES, "clipboard exceeds size limit");
        *self.text.borrow_mut() = text;
        if let Some(path) = &self.path {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let written = tempfile::NamedTempFile::new_in(parent).map_err(anyhow::Error::from).and_then(|mut file| {
                file.write_all(self.text.borrow().as_bytes())?;
                file.persist(path)?;
                Ok(())
            });
            if written.is_err() {
                self.write_failed.borrow_mut().insert(path.clone(), std::time::SystemTime::now());
            } else {
                self.write_failed.borrow_mut().remove(path);
            }
            written?;
        }
        Ok(())
    }

    pub fn read(&self) -> Result<String> {
        let Some(path) = &self.path else { return Ok(self.text.borrow().clone()) };
        let failed = self.write_failed.borrow().get(path).copied();
        match self.read_file(path, failed) {
            Ok(Some(text)) => {
                // Once a newer file wins, deleting it must not resurrect
                // the failed write in any clone sharing this path.
                if failed.is_some() {
                    self.write_failed.borrow_mut().remove(path);
                }
                Ok(text)
            }
            // After a failed write the in-memory copy is the newest, also
            // when the file that blocked the write cannot be read.
            Ok(None) | Err(_) if failed.is_some() => Ok(self.text.borrow().clone()),
            Ok(None) => Ok(String::new()),
            Err(e) => Err(e),
        }
    }

    /// The file's text, or None if it is missing or not newer than `failed`.
    fn read_file(&self, path: &Path, failed: Option<std::time::SystemTime>) -> Result<Option<String>> {
        let file = match std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(path)
        {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        let meta = file.metadata()?;
        ensure!(
            meta.is_file()
                && meta.uid() == nix::unistd::Uid::effective().as_raw()
                && meta.mode() & 0o077 == 0,
            "clipboard file must be private and owned by this user"
        );
        if failed.is_some_and(|at| meta.modified().is_ok_and(|m| m <= at)) {
            return Ok(None);
        }
        ensure!(
            meta.len() <= MAX_BYTES as u64,
            "clipboard file exceeds size limit"
        );
        let mut text = String::new();
        file.take(MAX_BYTES as u64 + 1).read_to_string(&mut text)?;
        ensure!(text.len() <= MAX_BYTES, "clipboard file exceeds size limit");
        Ok(Some(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_queries_follow_the_key_to_its_pane_and_keep_the_contents() {
        let mut pane = Clipboard::default();
        let foreground = Some(123);
        pane.set("hello".into()).unwrap();
        assert!(!pane.can_reply_to_read(false, foreground));
        pane.note_paste_key(foreground);
        pane.note_paste_key(foreground);
        let mut split = pane.clone();
        assert!(!split.can_reply_to_read(false, foreground));
        assert!(pane.can_reply_to_read(false, foreground));
        assert!(pane.can_reply_to_read(false, foreground));
        assert!(!pane.can_reply_to_read(false, foreground));
        assert_eq!(pane.read().unwrap(), "hello");
        pane.note_paste_key(foreground);
        assert!(!pane.can_reply_to_read(false, Some(456)));
        assert!(!pane.can_reply_to_read(false, foreground));
        pane.note_paste_key(foreground);
        pane.paste_key.as_mut().unwrap().deadline = Instant::now();
        assert!(!pane.can_reply_to_read(false, foreground));
        assert!(pane.can_reply_to_read(true, foreground));
    }

    #[test]
    fn failed_file_write_keeps_pastes_current() {
        if nix::unistd::Uid::effective().is_root() {
            return; // The clipboard file is not used as root.
        }
        let dir = tempfile::tempdir().unwrap();
        let mut clipboard = Clipboard::default();
        clipboard.set_path(dir.path().join("missing/clip").to_str().unwrap());
        assert!(clipboard.set("copied".into()).is_err());
        assert_eq!(clipboard.read().unwrap(), "copied");
        // Reconfiguring a clone with the same path keeps the failure.
        let mut split = clipboard.clone();
        split.set_path(dir.path().join("missing/clip").to_str().unwrap());
        assert_eq!(clipboard.read().unwrap(), "copied");
        // Nor does a clone with another path that fails too.
        let mut other_path = clipboard.clone();
        other_path.set_path(dir.path().join("missing/other").to_str().unwrap());
        assert!(other_path.set("newer".into()).is_err());
        assert_eq!(clipboard.read().unwrap(), "newer");
        // A file that blocked the write and cannot be read is skipped.
        let blocked = dir.path().join("dir");
        std::fs::create_dir(&blocked).unwrap();
        clipboard.set_path(blocked.to_str().unwrap());
        assert!(clipboard.set("mine".into()).is_err());
        assert_eq!(clipboard.read().unwrap(), "mine");
        // A file written later by someone else wins again.
        let path = dir.path().join("clip");
        clipboard.set_path(path.to_str().unwrap());
        let mut other = Clipboard::default();
        other.set_path(path.to_str().unwrap());
        other.set("other".into()).unwrap();
        assert_eq!(clipboard.read().unwrap(), "other");
    }

    #[test]
    fn newer_external_file_retires_failed_write_for_all_clones() {
        if nix::unistd::Uid::effective().is_root() { return; }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing/clip");
        let mut c = Clipboard::default();
        c.set_path(path.to_str().unwrap());
        assert!(c.set("old".into()).is_err());
        let split = c.clone();
        std::fs::create_dir(path.parent().unwrap()).unwrap();
        let mut other = Clipboard::default();
        other.set_path(path.to_str().unwrap());
        other.set("new".into()).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        file.set_modified(std::time::SystemTime::now() + Duration::from_secs(2)).unwrap();
        assert_eq!(split.read().unwrap(), "new");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(c.read().unwrap(), "");
    }

    #[test]
    fn sharing_follows_login_lineage_including_clear() {
        let parent = Clipboard::default();
        let split = parent.clone();
        let other_login = Clipboard::default();
        split.set("shared".into()).unwrap();
        assert_eq!(parent.read().unwrap(), "shared");
        assert_eq!(other_login.read().unwrap(), "");
        parent.set(String::new()).unwrap();
        assert_eq!(split.read().unwrap(), "");
    }
}
