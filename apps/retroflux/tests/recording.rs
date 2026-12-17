#[path = "../../../tests/support/legacy_recording.rs"]
mod legacy;
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use support::TestDir;

fn diagnostic() -> &'static Path {
    static CORE: OnceLock<PathBuf> = OnceLock::new();
    CORE.get_or_init(|| support::build_core("retroflux-test-core"))
}

fn run(dir: &TestDir, core: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux"));
    cmd.current_dir(&dir.0)
        .args(["run", "--headless", "--core"])
        .arg(core);
    cmd
}

fn check(cmd: &mut Command, code: i32) -> String {
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    String::from_utf8(if code == 0 { out.stdout } else { out.stderr }).unwrap()
}

#[test]
fn replay_uses_the_recording_length_and_delivers_button_and_analog_releases() {
    let dir = TestDir::new("recording");
    fs::write(dir.0.join("test.rfr"), legacy::fixture()).unwrap();
    let out = check(
        run(&dir, diagnostic())
            .args(["--replay-input", "test.rfr"])
            .env("RETROFLUX_SCENARIO", "observe")
            .env("RETROFLUX_TRACE", "trace"),
        0,
    );
    assert!(out.contains("Frames: 3\n"), "{out}");
    let trace = fs::read_to_string(dir.0.join("trace")).unwrap();
    let values: Vec<_> = trace
        .lines()
        .filter(|line| line.starts_with("input port="))
        .map(|line| line.split_once("value=").unwrap().1)
        .collect();
    assert_eq!(values, ["0", "0", "-912", "1", "0", "0"]);
}

#[test]
fn player_writes_new_recordings_by_default_and_detects_replay_format_from_bytes() {
    for name in ["route.rfr", "route"] {
        let dir = TestDir::new("recording-format");
        let out = check(
            run(&dir, diagnostic())
                .env("RETROFLUX_SCENARIO", "observe")
                .args(["--frames", "2", "--record-input", name]),
            0,
        );
        assert!(out.contains("Recorded 2 input frames"), "{out}");
        let path = dir.0.join(name);
        let bytes = fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"RFXRECD\x01"), "{name}");
        fs::rename(path, dir.0.join("renamed.rfm")).unwrap();
        let out = check(
            run(&dir, diagnostic())
                .env("RETROFLUX_SCENARIO", "observe")
                .args(["--replay-input", "renamed.rfm"]),
            0,
        );
        assert!(out.contains("Replayed 2 of 2 input frames"), "{out}");
    }
}

#[test]
fn recording_and_replay_are_isolated_content_bound_and_never_overwrite() {
    let dir = TestDir::new("recording-isolated");
    let pulse = support::build_core("retroflux-pulse-libretro");
    let game = dir.0.join("a.pulse");
    fs::write(&game, [4]).unwrap();
    let record = ["--frames", "4", "--record-input", "test.rfm", "a.pulse"];
    let replay = ["--replay-input", "test.rfm", "a.pulse"];
    let out = check(
        run(&dir, &pulse)
            .args(record)
            .args(["--set-option", "pulse_stride=2"]),
        0,
    );
    assert!(out.contains("Recorded 4 input frames"));
    assert!(
        check(run(&dir, &pulse).args(replay).args(["--frames", "20"]), 0).contains("Frames: 4\n")
    );
    assert!(
        check(run(&dir, &pulse).args(replay).args(["--frames", "2"]), 0).contains("Frames: 2\n")
    );
    assert!(!dir.0.join(".retroflux/saves").exists());
    let recording = dir.0.join("test.rfm");
    let original = fs::read(&recording).unwrap();
    assert_eq!(original, legacy::recording(Some(&[4]), &[[0; 40]; 4]));
    assert!(check(run(&dir, &pulse).args(record), 1).contains("already exists"));
    assert_eq!(fs::read(&recording).unwrap(), original);
    fs::write(game, [3]).unwrap();
    assert!(check(run(&dir, &pulse).args(replay), 1).contains("different content"));
}

#[test]
fn refuses_corrupt_or_truncated_input_even_when_replaying_only_a_prefix() {
    let dir = TestDir::new("recording-corrupt");
    let mut bad = legacy::fixture();
    bad[120] ^= 1;
    for (bytes, reason) in [(&bad[..], "checksum"), (&bad[..bad.len() - 1], "length")] {
        fs::write(dir.0.join("bad.rfr"), bytes).unwrap();
        let out = check(
            run(&dir, diagnostic())
                .env("RETROFLUX_SCENARIO", "observe")
                .args(["--frames", "1", "--replay-input", "bad.rfr"]),
            1,
        );
        assert!(out.contains(reason), "{out}");
    }
}

#[test]
fn failed_teardown_does_not_publish_an_input_recording() {
    let dir = TestDir::new("recording-unload");
    check(
        run(&dir, diagnostic())
            .env("RETROFLUX_SCENARIO", "bad-unload")
            .args(["--frames", "1", "--record-input", "bad.rfr"]),
        1,
    );
    assert!(!dir.0.join("bad.rfr").exists());
}

#[test]
fn recordings_reject_conflicting_input_and_initial_state_flags() {
    let dir = TestDir::new("recording-cli");
    for pair in [
        ["--load-state", "1"],
        ["--save-state", "2"],
        ["--record-input", "other.rfr"],
        ["--controller", "1=257"],
        ["--save-dir", "saves"],
    ] {
        let out = check(
            run(&dir, Path::new("unused"))
                .args(["--replay-input", "test.rfr"])
                .args(pair),
            2,
        );
        assert!(out.contains(pair[0]), "{out}");
    }
}
