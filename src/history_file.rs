//! Save the history of a pane to a private file of the session user, so
//! that a pager or an editor can open it.
use anyhow::{ensure, Context, Result};
use nix::unistd::Uid;
use std::io::{Read, Write};
use std::process::Stdio;
use crate::utils::background::Background;

/// Resolves to the path of the new file.
pub fn save(text: String, login_uid: Option<u32>) -> Result<Background<Result<String>>> {
    let uid = crate::screenshot::file_owner(login_uid)?;
    Ok(Background::spawn("bcon-history", move || {
        let (mut cmd, _) = crate::screenshot::command_as(uid, "--write-history")?;
        let mut child = cmd.stdout(Stdio::piped()).spawn()?;
        let sent = child.stdin.take().context("missing history pipe")?.write_all(text.as_bytes());
        let output = child.wait_with_output()?;
        ensure!(output.status.success(), "history writer exited with {}", output.status);
        sent?;
        Ok(String::from_utf8(output.stdout)?)
    })?)
}

/// Entry point of the unprivileged child process.
pub fn write() -> Result<()> {
    ensure!(!Uid::effective().is_root(), "history writer requires an unprivileged account");
    let path = write_to(&std::env::temp_dir(), &mut std::io::stdin().lock())?;
    print!("{}", path.to_str().context("temporary directory is not UTF-8")?);
    Ok(())
}

fn write_to(directory: &std::path::Path, text: &mut impl Read) -> Result<std::path::PathBuf> {
    // Readable by its owner only.
    let mut file = tempfile::Builder::new().prefix("bcon-history-").suffix(".txt").tempfile_in(directory)?;
    std::io::copy(text, &mut file)?;
    Ok(file.keep()?.1)
}

#[test]
fn history_files_are_private_and_never_replace_each_other() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let paths = ["一行目\nsecond\n", ""].map(|text| {
        let path = write_to(directory.path(), &mut text.as_bytes()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        path
    });
    assert_ne!(paths[0], paths[1]);
}
