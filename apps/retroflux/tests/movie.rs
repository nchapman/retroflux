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

// An independent movie fixture: neutral, P1 A + P2 right stick left, release.
fn fixture() -> Vec<u8> {
    let mut data = b"RFXINPT\x01".to_vec();
    data.extend(blake3::hash(&[]).as_bytes());
    let mut frames = [[0u8; 40]; 3];
    frames[1][..2].copy_from_slice(&0x100u16.to_le_bytes());
    frames[1][16..18].copy_from_slice(&(-912i16).to_le_bytes());
    data.extend(frames.as_flattened());
    data.extend(blake3::hash(&data).as_bytes());
    data
}

#[test]
fn replay_uses_the_movie_length_and_delivers_button_and_analog_releases() {
    let dir = TestDir::new("movie");
    fs::write(dir.0.join("test.rfm"), fixture()).unwrap();
    let out = check(
        run(&dir, diagnostic())
            .args(["--replay-input", "test.rfm"])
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

#[cfg(unix)]
#[test]
fn diff_replays_the_same_step_even_when_only_the_candidate_polls_twice() {
    let dir = TestDir::new("movie-diff");
    fs::write(dir.0.join("test.rfm"), fixture()).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux"));
    cmd.current_dir(&dir.0)
        .env("RETROFLUX_SCENARIO", "diff")
        .args(["diff", "--reference"])
        .arg(diagnostic())
        .arg("--candidate")
        .arg(diagnostic())
        .args(["--replay-input", "test.rfm"]);
    assert!(check(&mut cmd, 0).contains("Matched 3 frames"));
    let out = cmd
        .args(["--candidate-option", "diagnostic_mode=second"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("First difference at frame 2"), "{text}");
    assert!(text.contains("joypad 0x0100"), "{text}");
    assert!(check(cmd.args(["--frames", "1"]), 0).contains("Matched 1 frames"));
    assert!(check(cmd.args(["--press", "1:a"]), 2).contains("--press"));
}

#[test]
fn recording_and_replay_are_isolated_content_bound_and_never_overwrite() {
    let dir = TestDir::new("movie-isolated");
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
    let movie = dir.0.join("test.rfm");
    let original = fs::read(&movie).unwrap();
    assert_eq!(original.len(), 40 + 4 * 40 + 32);
    assert!(check(run(&dir, &pulse).args(record), 1).contains("already exists"));
    assert_eq!(fs::read(&movie).unwrap(), original);
    fs::write(game, [3]).unwrap();
    assert!(check(run(&dir, &pulse).args(replay), 1).contains("different content"));
    #[cfg(unix)]
    {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux"));
        cmd.current_dir(&dir.0)
            .args(["diff", "--reference"])
            .arg(&pulse)
            .arg("--candidate")
            .arg(&pulse)
            .args(replay);
        assert!(check(&mut cmd, 2).contains("different content"));
    }
}

#[test]
fn refuses_corrupt_or_truncated_input_even_when_replaying_only_a_prefix() {
    let dir = TestDir::new("movie-corrupt");
    let mut bad = fixture();
    bad[120] ^= 1;
    for (bytes, reason) in [(&bad[..], "checksum"), (&bad[..bad.len() - 1], "length")] {
        fs::write(dir.0.join("bad.rfm"), bytes).unwrap();
        let out = check(
            run(&dir, diagnostic())
                .env("RETROFLUX_SCENARIO", "observe")
                .args(["--frames", "1", "--replay-input", "bad.rfm"]),
            1,
        );
        assert!(out.contains(reason), "{out}");
    }
}

#[test]
fn failed_teardown_does_not_publish_an_input_recording() {
    let dir = TestDir::new("movie-unload");
    check(
        run(&dir, diagnostic())
            .env("RETROFLUX_SCENARIO", "bad-unload")
            .args(["--frames", "1", "--record-input", "bad.rfm"]),
        1,
    );
    assert!(!dir.0.join("bad.rfm").exists());
}

#[test]
fn movies_reject_conflicting_input_and_initial_state_flags() {
    let dir = TestDir::new("movie-cli");
    for pair in [
        ["--load-state", "1"],
        ["--save-state", "2"],
        ["--record-input", "other.rfm"],
        ["--controller", "1=257"],
        ["--save-dir", "saves"],
    ] {
        let out = check(
            run(&dir, Path::new("unused"))
                .args(["--replay-input", "test.rfm"])
                .args(pair),
            2,
        );
        assert!(out.contains(pair[0]), "{out}");
    }
}
