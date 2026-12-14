use std::process::Command;

fn run(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_poorigator"))
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?} failed: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn version_prints_name_and_version() {
    assert_eq!(
        run(&["--version"]),
        concat!("poorigator ", env!("CARGO_PKG_VERSION"), "\n")
    );
    assert_eq!(
        run(&["daemon", "--version"]),
        concat!("poorigator-daemon ", env!("CARGO_PKG_VERSION"), "\n")
    );
}

#[test]
fn daemon_help_describes_the_background_mode() {
    assert!(run(&["daemon", "--help"]).contains("background part"));
}

#[test]
fn window_without_a_runtime_folder_fails_before_opening() {
    let out = Command::new(env!("CARGO_BIN_EXE_poorigator"))
        .env_remove("XDG_RUNTIME_DIR")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("XDG_RUNTIME_DIR is not set"));
}

#[test]
fn window_without_a_display_fails_with_a_message() {
    let out = Command::new(env!("CARGO_BIN_EXE_poorigator"))
        .env("XDG_RUNTIME_DIR", std::env::temp_dir())
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no display to open the window on"));
}
