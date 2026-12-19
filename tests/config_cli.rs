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
}
