#[path = "../../../tests/support/mod.rs"]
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
fn frontend_only_handles_browsing_playback_and_inspection() {
    for command in ["ui", "run", "info", "audio-devices"] {
        let output = run(&[command, "--help"]);
        assert!(output.status.success(), "{command}: {output:?}");
    }
    for command in [
        "diff",
        "suite",
        "playtest",
        "trace",
        "diff-trace",
        "inspect-trace",
        "diff-worker",
        "bench-worker",
    ] {
        let output = run(&[command, "--help"]);
        assert_eq!(output.status.code(), Some(2), "{command}: {output:?}");
    }
}

#[test]
fn ui_help_explains_the_library_root_and_playback_trust() {
    let output = run(&["ui", "--help"]);
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    for text in [
        "[ROOT]",
        "ROMs/",
        "BIOS/",
        "Saves/",
        "ES-DE/",
        "Theme/",
        "Trusts",
        "ROOT/Cores/",
        "ROOT/retroflux.toml",
        "--browse-only",
    ] {
        assert!(help.contains(text), "{text}: {help}");
    }
    for flag in ["--es-de", "--emulators", "--emulator-preferences"] {
        assert!(!help.contains(flag));
        let output = run(&["ui", ".", flag, "."]);
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&output.stderr).contains(flag));
    }
}

#[test]
fn ui_takes_only_one_root_and_requires_roms_before_opening_a_window() {
    for args in [["ui", "--show-discs"], ["ui", "--browse-only"]] {
        let output = run(&args);
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&output.stderr).contains("ROOT"));
    }
    assert_eq!(run(&["ui", ".", "."]).status.code(), Some(2));
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    let output = run(&["ui", root]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("ROMs"));

    fs::create_dir(dir.path().join("roms")).unwrap();
    for contents in ["[systems", "[emulators]\ngb = 'gambatte'"] {
        fs::write(dir.path().join("retroflux.toml"), contents).unwrap();
        let output = run(&["ui", root]);
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("retroflux.toml"));
    }
}

#[test]
fn run_requires_a_core_and_headless_requires_a_budget_without_window_flags() {
    for (args, expected) in [
        (&["run", "--headless", "--frames", "1"][..], "--core"),
        (
            &[
                "run",
                "--core",
                "missing",
                "--headless",
                "--frames",
                "1",
                "--fullscreen",
            ],
            "--fullscreen",
        ),
        (
            &[
                "run",
                "--core",
                "missing",
                "--headless",
                "--frames",
                "1",
                "--integer-scale",
            ],
            "--integer-scale",
        ),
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
fn windowed_playback_accepts_optional_budget_and_display_options() {
    for args in [
        &[][..],
        &["--frames", "3"],
        &["--fullscreen", "--integer-scale"],
        &[
            "--bind",
            "1:B=space",
            "--bind",
            "2:start=tab",
            "--bind-pad",
            "4:a=south",
        ],
        &["--no-gamepads"],
        &["--controller", "1=257", "--controller", "4=0"],
        &["--mute"],
        &[
            "--volume",
            "0",
            "--audio-latency",
            "16",
            "--audio-device",
            "coreaudio:test",
        ],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .args(["run", "--core", "missing"])
            .args(args)
            .output()
            .unwrap();
        // Parsing should reach the loader without requiring a real display.
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("missing"));
    }
}

#[test]
fn rejects_invalid_or_inapplicable_audio_options_before_loading_a_core() {
    for flags in [
        &["--volume", "101"][..],
        &["--audio-latency", "15"],
        &["--audio-latency", "129"],
        &["--mute", "--audio-device", "missing"],
        &["--headless", "--frames", "1", "--volume", "0"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .args(["run", "--core", "missing"])
            .args(flags)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{flags:?}: {output:?}");
    }
}

#[test]
fn rejects_malformed_or_inapplicable_bindings_before_loading_a_core() {
    for args in [
        &["--bind", "0:b=x"][..],
        &["--bind", "5:a=x"],
        &["--bind", "1:missing=x"],
        &["--bind", "1:a=escape"],
        &["--bind", "1:b=f11"],
        &["--bind-pad", "1:b=z"],
        &["--bind-pad", "1:a=east", "--no-gamepads"],
        &["--bind", "b=x"],
        &["--headless", "--frames", "2", "--bind", "2:a=w"],
        &["--headless", "--frames", "2", "--bind-pad", "2:a=none"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .args(["run", "--core", "missing"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
    }
}

#[test]
fn rejects_malformed_or_conflicting_controller_flags_before_loading_a_core() {
    for flags in [
        &["--controller", "1"][..],
        &["--controller", "0=1"],
        &["--controller", "5=1"],
        &["--controller", "1=pad"],
        &["--controller", "1=4294967296"],
        &["--controller", "1=0", "--list-options"],
        &["--list-controllers", "--controller", "1=1"],
        &["--list-controllers", "--list-options"],
        &["--list-controllers", "--frames", "0"],
        &["--list-controllers", "--load-state", "0"],
        &["--list-controllers", "--save-state", "0"],
        &["--list-controllers", "--reset-options"],
        &["--list-controllers", "--set-option", "x=y"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .args(["run", "--core", "missing"])
            .args(flags)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{flags:?}: {output:?}");
    }
}

#[test]
fn duplicate_controller_players_are_rejected_before_loading_a_core() {
    let output = run(&[
        "run",
        "--core",
        "missing",
        "--headless",
        "--frames",
        "1",
        "--controller",
        "1=257",
        "--controller",
        "01=0",
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("duplicate --controller player 1"));
}

#[test]
fn inspection_and_failed_disconnect_leave_an_unregistered_core_without_saves() {
    let library = support::build_core("retroflux-pulse-libretro");
    let temp = support::TestDir::new("pulse-controllers");
    let pulse = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .current_dir(&temp.0)
            .args(["run", "--core"])
            .arg(&library)
            .args(flags)
            .output()
            .unwrap()
    };

    let listing = pulse(&["--list-controllers"]);
    assert!(listing.status.success(), "{listing:?}");
    let stdout = String::from_utf8(listing.stdout).unwrap();
    assert!(stdout.contains("No controller types registered."));
    assert!(!stdout.contains("Frames:"));

    let output = pulse(&["--headless", "--frames", "1", "--controller", "1=0"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("--list-controllers"));
    assert_eq!(
        fs::read_dir(temp.0.join(".retroflux/saves"))
            .unwrap()
            .count(),
        0
    );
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

#[test]
fn native_requires_content_and_rejects_external_only_flags() {
    for flags in [
        &[][..],
        &["test.gb", "--core", "plugin"],
        &["test.gb", "--frames", "1"],
        &["test.gb", "--headless", "--frames", "1"],
        &["test.gb", "--system-dir", "."],
        &["test.gb", "--no-save-ram"],
        &["test.gb", "--list-options"],
        &["test.gb", "--volume", "50"],
    ] {
        let output = run(&[&["run", "--native"][..], flags].concat());
        assert_eq!(output.status.code(), Some(2), "{flags:?}: {output:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("--native"), "{error}");
    }
}

#[test]
fn native_selection_validates_content_before_opening_a_window_or_library() {
    let output = run(&[
        "run",
        "--native",
        "unknown.so",
        "--fullscreen",
        "--mute",
        "--no-gamepads",
        "--save-dir",
        ".",
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("unsupported native content"), "{error}");
    for ext in retroflux_native::EXTENSIONS {
        assert!(error.contains(ext), "{error}");
    }
}

#[test]
fn native_rejects_oversized_members_before_reading_their_payload() {
    use std::io::Write;
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.zip");
    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    zip.start_file("game.pulse", options).unwrap();
    zip.write_all(b"oversized").unwrap();
    let mut bytes = zip.finish().unwrap().into_inner();
    // Reading through the payload would report a CRC error instead.
    let start = bytes.windows(9).position(|s| s == b"oversized").unwrap();
    bytes[start] ^= 1;
    fs::write(&path, bytes).unwrap();
    let output = run(&["run", "--native", path.to_str().unwrap()]);
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("cartridge size"),
        "{output:?}"
    );
}

#[test]
fn native_rejects_unsafe_ambiguous_disc_and_oversized_zip_content_before_window() {
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("game.ZIP");
    for (names, size, message) in [
        (&["game.pulse", "../bad.txt"][..], 1, "unsafe ZIP"),
        (&["game.pulse", "other.PULSE"], 1, "multiple matching ZIP"),
        (&["disc.cue", "disc.chd"], 1, "no matching ZIP"),
        (&["game.pulse"], 2, "cartridge size"),
    ] {
        let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
        for name in names {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(&[3; 2][..size]).unwrap();
        }
        zip.finish().unwrap();
        let output = run(&["run", "--native", path.to_str().unwrap()]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains(message), "{error}");
    }
}
