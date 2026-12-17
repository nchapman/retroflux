use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub fn build_guest(target: &Path) -> PathBuf {
    let status = Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "build",
            "--locked",
            "-p",
            "retroflux-libretro-export",
            "--example",
            "save_guest",
        ])
        .arg("--target-dir")
        .arg(target)
        .status()
        .expect("build save guest");
    assert!(status.success(), "building save guest");
    target
        .join("debug/examples")
        .join(format!("{DLL_PREFIX}save_guest{DLL_SUFFIX}"))
}

// Only the diagnostic's first pre-mutation observation matters. Never dump
// subprocess output, storage paths or file contents in a failure report.
pub fn check(phase: &str, output: Output, code: i32, expected: &str) {
    assert_eq!(output.status.code(), Some(code), "{phase}: process exit");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first = stdout.lines().find_map(|line| line.strip_prefix("guest "));
    assert!(
        first == Some(expected),
        "{phase}: guest-visible machine/RAM/RTC mismatch"
    );
}
