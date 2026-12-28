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
    for command in ["ui", "run", "info"] {
        let output = run(&[command, "--help"]);
        assert!(output.status.success(), "{command}: {output:?}");
    }
    for command in [
        "audio-devices",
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
        "States/",
        "ES-DE/",
        "Theme/",
        "Trusts",
        "ROOT/Cores/",
        "ROOT/retroflux.toml",
        "--browse-only",
        "--shader <PATH>",
        ".slangp",
        ".slang",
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
fn shader_is_only_for_interactive_play() {
    for command in ["run", "info"] {
        let output = run(&[command, "--shader", "filter.slangp"]);
        assert_eq!(output.status.code(), Some(2));
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("unexpected argument") && error.contains("--shader"),
            "{error}"
        );
    }
}

#[test]
fn ui_checks_shader_paths_before_opening_a_window() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    fs::create_dir(dir.path().join("folder.slangp")).unwrap();
    fs::write(dir.path().join("other.wgsl"), []).unwrap();
    for name in ["missing.slang", "folder.slangp", "other.wgsl"] {
        let path = dir.path().join(name);
        let output = run(&["ui", root, "--shader", path.to_str().unwrap()]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("--shader") && error.contains(name),
            "{error}"
        );
    }
    let preset = dir.path().join("test.GLSLP");
    fs::write(&preset, []).unwrap();
    let path = preset.to_str().unwrap();
    let output = run(&["ui", "--shader", path, "--browse-only", root]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--browse-only"));
    // An incomplete library stops startup after argument validation but before winit.
    for name in [
        "single pass.slang",
        "preset.slangp",
        "stock.glsl",
        "crt.glslp",
        "test.GLSLP",
    ] {
        let path = dir.path().join(name);
        fs::write(&path, []).unwrap();
        let output = run(&["ui", "--shader", path.to_str().unwrap(), root]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("ROMs"));
    }
}

#[test]
fn ui_takes_only_one_root_and_requires_roms_before_opening_a_window() {
    for flag in ["--group-discs", "--show-discs"] {
        let output = run(&["ui", ".", flag]);
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&output.stderr).contains(flag));
    }
    {
        let output = run(&["ui", "--browse-only"]);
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
fn run_requires_explicit_headless_even_with_a_budget_replay_or_inspection() {
    for flags in [
        &[][..],
        &["--frames", "3"],
        &["--replay-input", "input.rfr"],
        &["--list-options"],
        &["--list-controllers"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .args(["run", "--core", "missing"])
            .args(flags)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{flags:?}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("--headless"));
    }
}

#[test]
fn run_requires_a_core_and_a_valid_budget() {
    for (args, expected) in [
        (&["run", "--headless", "--frames", "1"][..], "--core"),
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
fn run_rejects_removed_interactive_switches() {
    for flag in [
        "--game-menu",
        "--fullscreen",
        "--integer-scale",
        "--bind",
        "--bind-pad",
        "--no-gamepads",
        "--mute",
        "--volume",
        "--audio-device",
        "--audio-latency",
        "--shader",
        "--video-transfer",
        "--load-profile",
        "--save-profile",
        "--autosave-interval",
    ] {
        let output = run(&[
            "run",
            "--core",
            "missing",
            "--headless",
            "--frames",
            "1",
            flag,
        ]);
        assert_eq!(output.status.code(), Some(2), "{flag}: {output:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("unexpected argument") && error.contains(flag),
            "{error}"
        );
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
            .args(["run", "--headless", "--core", "missing"])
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

    let listing = pulse(&["--headless", "--list-controllers"]);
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
fn run_requires_an_explicit_libretro_core() {
    for args in [
        &["run", "game.pulse"][..],
        &["run", "--native", "game.pulse"],
    ] {
        let output = run(args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
    }
}
