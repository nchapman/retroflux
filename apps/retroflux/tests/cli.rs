mod support;

use std::fs;
use std::process::Command;

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_retroflux"))
        .args(args)
        .output()
        .expect("run retroflux")
}

#[test]
fn no_arguments_and_help_show_usage() {
    for args in [&[][..], &["--help"]] {
        let output = run(args);
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("Usage:"));
    }
}

#[test]
fn version_matches_the_package() {
    let output = run(&["--version"]);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        concat!("retroflux ", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn unknown_options_are_errors() {
    let output = run(&["--unknown"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--unknown"));
}

#[test]
fn run_requires_an_explicit_core_headless_mode_and_frame_budget() {
    for (args, expected) in [
        (&["run", "--headless", "--frames", "1"][..], "--core"),
        (&["run", "--core", "missing", "--frames", "1"], "--headless"),
        (&["run", "--core", "missing", "--headless"], "--frames"),
        (
            &["run", "--core", "missing", "--headless", "--frames", "many"],
            "many",
        ),
    ] {
        let output = run(args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{output:?}"
        );
    }
}

#[test]
fn runs_pulse_headlessly_with_and_without_content() {
    let library = support::build_core("retroflux-pulse-libretro");
    let temp = support::TestDir::new("pulse-cli");
    let dir = &temp.0;
    let pulse = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .current_dir(dir)
            .args(["run", "--core"])
            .arg(&library)
            .arg("--headless")
            .args(args)
            .output()
            .expect("run exported Pulse")
    };

    let output = pulse(&["--frames", "3"]);
    assert!(output.status.success(), "{output:?}");
    let summary = String::from_utf8(output.stdout).unwrap();
    assert!(summary.contains("Frames: 3\n"), "{summary}");
    assert!(summary.contains("Video: 3 presentations"), "{summary}");
    assert!(summary.contains("Audio: 2400 stereo frames"), "{summary}");
    assert!(summary.contains("16x8 at 60 fps, 48000 Hz"), "{summary}");
    assert!(dir.join(".retroflux/system").is_dir());
    assert!(dir.join(".retroflux/saves").is_dir());

    fs::write(dir.join("game.pulse"), [9]).unwrap();
    let output = pulse(&[
        "game.pulse",
        "--frames",
        "0",
        "--system-dir",
        "firmware",
        "--save-dir",
        "my saves",
    ]);
    assert!(output.status.success(), "{output:?}");
    let summary = String::from_utf8(output.stdout).unwrap();
    assert!(summary.contains("Frames: 0\n"), "{summary}");
    assert!(summary.contains("Video: 0 presentations"), "{summary}");
    assert!(summary.contains("Audio: 0 stereo frames"), "{summary}");
    assert!(dir.join("firmware").is_dir());
    assert!(dir.join("my saves").is_dir());

    for bytes in [&[][..], &[16], &[1, 2]] {
        fs::write(dir.join("game.pulse"), bytes).unwrap();
        let output = pulse(&["--frames", "1", "game.pulse"]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("content"),
            "{output:?}"
        );
    }
}
