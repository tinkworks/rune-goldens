//! Runs the built binary the way CI does.

use std::process::Command;

#[test]
fn prints_its_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_rune-goldens")).arg("--version").output().expect("run rune-goldens");
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), concat!("rune-goldens ", env!("CARGO_PKG_VERSION")));
}

#[test]
fn doing_nothing_is_not_a_pass() {
    let out = Command::new(env!("CARGO_BIN_EXE_rune-goldens")).output().expect("run rune-goldens");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("nothing was done"));
}
