#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::LazyLock;

static CORE: LazyLock<PathBuf> = LazyLock::new(|| support::build_core("retroflux-test-core"));

struct Game {
    dir: support::TestDir,
}

impl Game {
    fn new() -> Self {
        Self {
            dir: support::TestDir::new("states"),
        }
    }

    fn run(&self, scenario: &str, args: &[&str], expected: i32) -> (String, String) {
        let dir = &self.dir.0;
        let trace = dir.join("trace");
        fs::write(&trace, []).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux"));
        if !args.contains(&"--mute") {
            cmd.args(["run", "--headless"]);
        } else {
            cmd.args(["run", "--no-gamepads"]);
        }
        let result = cmd
            .current_dir(dir)
            .arg("--core")
            .arg(&*CORE)
            .args(["--save-dir", "slots"])
            .args(args)
            .env("RETROFLUX_SCENARIO", scenario)
            .env("RETROFLUX_TRACE", &trace)
            .output()
            .unwrap();
        let events = fs::read_to_string(trace).unwrap();
        assert_eq!(
            result.status.code(),
            Some(expected),
            "{scenario} {args:?}: {result:?}\n{events}"
        );
        (events, String::from_utf8(result.stdout).unwrap())
    }
}

const SAVE: &[&str] = &["--frames", "1", "--save-state", "3"];
const LOAD: &[&str] = &["--frames", "5", "--load-state", "3"];

#[test]
fn restore_controls_next_frame_and_shutdown_and_can_branch_to_another_slot() {
    let game = Game::new();
    let (events, _) = game.run("observe", SAVE, 0);
    assert!(
        events.contains("serialize size=4 accepted=true frame=1"),
        "{events}"
    );
    let (events, output) = game.run(
        "observe",
        &["--frames", "5", "--load-state", "3", "--save-state", "4"],
        0,
    );
    assert!(
        events.contains("restore size=4 accepted=true frame=1"),
        "{events}"
    );
    assert!(!events.contains("run frame=0"));
    assert!(events.contains("run frame=1") && events.contains("duplicate=false"));
    assert!(events.contains("serialize size=4 accepted=true frame=3"));
    assert!(
        output.contains("Frames: 2\n") && output.contains("Audio: 4 stereo frames"),
        "{output}"
    );
    let (other, _) = game.run("observe", &["--frames", "1", "--load-state", "4"], 0);
    assert!(other.contains("run frame=3"));
    assert!(game.run("observe", LOAD, 0).0.contains("run frame=1"));
}

#[test]
fn playlist_slots_are_isolated_and_legacy_states_require_an_explicit_copy() {
    let game = Game::new();
    for path in ["legacy.diag", "A.m3u", "B.m3u"] {
        fs::write(game.dir.0.join(path), b"One.chd\nTwo.chd\n").unwrap();
    }
    let save = |file| {
        game.run(
            "observe-memory",
            &[file, "--frames", "1", "--save-state", "3"],
            0,
        )
    };
    let load = |file, code| {
        game.run(
            "observe-memory",
            &[file, "--frames", "1", "--load-state", "3"],
            code,
        )
    };
    save("legacy.diag");
    assert!(!load("A.m3u", 1).0.contains("restore size="));
    save("A.m3u");
    assert!(load("./A.m3u", 0).0.contains("restore size="));
    let (events, output) = load("B.m3u", 1);
    assert!(!events.contains("restore size="));

    // A user can still recover a trusted old slot without rewriting its header.
    let dir = game.dir.0.join("slots");
    let legacy = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|ext| ext == "state3"))
        .unwrap();
    let folder = output
        .lines()
        .find_map(|s| s.strip_prefix("Playlist saves: "))
        .unwrap();
    let destination = game.dir.0.join(folder).join(legacy.file_name().unwrap());
    assert!(!destination.exists());
    fs::copy(&legacy, destination).unwrap();
    assert!(load("B.m3u", 0).0.contains("restore size="));
    assert!(load("legacy.diag", 0).0.contains("restore size="));
}

#[test]
fn a_state_saved_after_size_decreases_restores_on_a_fresh_core() {
    let game = Game::new();
    game.run("state-shrink", SAVE, 0);
    let (events, _) = game.run("state-shrink", LOAD, 0);
    assert!(
        events.contains("restore size=4 accepted=true frame=1"),
        "{events}"
    );
    assert!(events.contains("run frame=1"));
}

#[test]
fn negotiated_variable_state_can_exceed_initial_size() {
    let game = Game::new();
    game.run("state-variable", SAVE, 0);
    let (events, _) = game.run("observe", LOAD, 1);
    assert!(!events.contains("restore size=") && !events.contains("run frame="));
    let (events, _) = game.run("state-variable", LOAD, 0);
    assert!(
        events.contains("restore size=8 accepted=true frame=1"),
        "{events}"
    );
}

#[test]
fn invalid_restore_never_steps_and_failed_capture_preserves_slot() {
    let game = Game::new();
    let (events, _) = game.run("observe", LOAD, 1);
    assert!(!events.contains("restore size=") && !events.contains("run frame="));
    game.run("observe", SAVE, 0);
    for scenario in ["state-single", "state-large", "state-reject"] {
        let (events, _) = game.run(scenario, LOAD, 1);
        assert!(!events.contains("run frame="), "{events}");
        assert!(events.contains("unload\ndeinit"), "{events}");
        let (events, _) = game.run(scenario, &["--frames", "2", "--save-state", "3"], 1);
        assert!(events.contains("unload\ndeinit"), "{events}");
        assert!(game.run("observe", LOAD, 0).0.contains("run frame=1"));
    }
}

#[test]
fn out_of_range_slot_is_rejected_before_loading_the_core() {
    let game = Game::new();
    for flag in ["--load-state", "--save-state"] {
        let (events, _) = game.run("observe", &["--frames", "1", flag, "10"], 2);
        assert!(events.is_empty());
    }
}

#[test]
#[ignore = "opens a native window; run mise run video:check"]
fn headless_and_windowed_sessions_share_slots_and_start_with_fresh_av() {
    let game = Game::new();
    game.run("observe", SAVE, 0);
    let (events, output) = game.run(
        "observe",
        &[
            "--mute",
            "--frames",
            "1",
            "--load-state",
            "3",
            "--save-state",
            "0",
        ],
        0,
    );
    assert!(events.contains("run frame=1"));
    assert!(output.contains("Video: 1 presentations"), "{output}");
    let (events, _) = game.run("observe", &["--frames", "1", "--load-state", "0"], 0);
    assert!(events.contains("run frame=2"));
}
