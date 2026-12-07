//! A login pane and its authenticated splits share one clipboard.
use anyhow::{ensure, Result};
use std::cell::RefCell;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default, Clone)]
pub struct Clipboard {
    text: Rc<RefCell<String>>,
    path: Option<PathBuf>,
}

impl Clipboard {
    pub fn set_path(&mut self, path: &str) {
        self.path = (!path.is_empty() && !nix::unistd::Uid::effective().is_root())
            .then(|| PathBuf::from(path));
    }

    pub fn set(&self, text: String) -> Result<()> {
        ensure!(text.len() <= MAX_BYTES, "clipboard exceeds size limit");
        *self.text.borrow_mut() = text;
        if let Some(path) = &self.path {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let mut file = tempfile::NamedTempFile::new_in(parent)?;
            file.write_all(self.text.borrow().as_bytes())?;
            file.persist(path)?;
        }
        Ok(())
    }

    pub fn read(&self) -> Result<String> {
        if let Some(path) = &self.path {
            let file = match std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
                .open(path)
            {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
                other => other?,
            };
            let meta = file.metadata()?;
            ensure!(
                meta.is_file()
                    && meta.uid() == nix::unistd::Uid::effective().as_raw()
                    && meta.mode() & 0o077 == 0,
                "clipboard file must be private and owned by this user"
            );
            ensure!(
                meta.len() <= MAX_BYTES as u64,
                "clipboard file exceeds size limit"
            );
            let mut text = String::new();
            file.take(MAX_BYTES as u64 + 1).read_to_string(&mut text)?;
            ensure!(text.len() <= MAX_BYTES, "clipboard file exceeds size limit");
            return Ok(text);
        }
        Ok(self.text.borrow().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
