//! Read-only commands must work without a console or a display.
use std::process::Command;

#[test]
fn inspect_override_without_starting_a_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let run = |flag: &str| {
        Command::new(env!("CARGO_BIN_EXE_bcon"))
            .env("BCON_CONFIG", &path)
            .arg(flag)
            .output()
            .unwrap()
    };
    assert!(!run("--check-config").status.success());
    std::fs::write(&path, "[keybinds]\ncopy = 'Shift+Control+V'\nsearch = []").unwrap();
    let result = run("--list-keybinds");
    assert!(result.status.success());
    let list = String::from_utf8(result.stdout).unwrap();
    assert!(list
        .lines()
        .any(|s| s.starts_with("copy ") && s.ends_with("[\"Shift+Control+V\"]")));
    assert!(list
        .lines()
        .any(|s| s.starts_with("search ") && s.ends_with("[]")));
    assert!(String::from_utf8(result.stderr)
        .unwrap()
        .contains("copy and paste"));
    assert!(run("--check-config").status.success());

    for invalid in ["copy = [", "copy = 42", "copy = 'ctrl+g,l'", "coppy = []"] {
        std::fs::write(&path, format!("[keybinds]\n{invalid}")).unwrap();
        for flag in ["--check-config", "--list-keybinds"] {
            let result = run(flag);
            assert!(!result.status.success(), "{invalid}");
            assert!(!result.stderr.is_empty());
            assert!(result.stdout.is_empty());
        }
    }

    // A broken BCON_CONFIG must not leak warnings from the user's XDG config.
    let xdg = dir.path().join("xdg");
    std::fs::create_dir_all(xdg.join("bcon")).unwrap();
    std::fs::write(
        xdg.join("bcon/config.toml"),
        "[keybinds]\ncopy = 'Shift+Control+V'\n",
    )
    .unwrap();
    std::fs::write(&path, "[keybinds]\ncopy = [").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_bcon"))
        .env("BCON_CONFIG", &path)
        .env("XDG_CONFIG_HOME", &xdg)
        .arg("--check-config")
        .output()
        .unwrap();
    assert!(!result.status.success());
    let stderr = String::from_utf8(result.stderr).unwrap();
    assert!(stderr.contains("BCON_CONFIG"));
    assert!(!stderr.contains("copy and paste"));
}

#[test]
fn checking_a_fifo_does_not_wait_for_a_writer() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    nix::unistd::mkfifo(&path, nix::sys::stat::Mode::S_IRWXU).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_bcon"))
        .env("BCON_CONFIG", path)
        .arg("--check-config")
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("blocked opening the configuration FIFO");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let result = child.wait_with_output().unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("regular configuration file"));
}

#[test]
fn pointer_scale_accepts_whole_factors_one_through_four() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    for (value, valid) in [("1", true), ("2", true), ("4", true), ("0", false), ("5", false), ("1.5", false)] {
        std::fs::write(&path, format!("[mouse]\npointer_scale = {value}")).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_bcon"))
            .env("BCON_CONFIG", &path)
            .arg("--check-config")
            .output()
            .unwrap();
        assert_eq!(result.status.success(), valid, "pointer_scale = {value}");
    }
}
