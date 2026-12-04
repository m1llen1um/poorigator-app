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
    assert_eq!(run(&["--version"]), "poorigator 0.1.0\n");
    assert_eq!(run(&["daemon", "--version"]), "poorigator-daemon 0.1.0\n");
}

#[test]
fn daemon_help_describes_the_background_mode() {
    assert!(run(&["daemon", "--help"]).contains("background part"));
}

#[test]
fn no_subcommand_and_daemon_exit_cleanly_until_built() {
    assert!(run(&[]).contains("window"));
    assert!(run(&["daemon"]).contains("background"));
}
