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
        cmd.args(["run", "--headless"]);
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
fn slots_have_readable_names_and_reject_another_game() {
    let game = Game::new();
    for (path, text) in [("A.diag", "one"), ("B.diag", "one"), ("A.rom", "two")] {
        fs::write(game.dir.0.join(path), text).unwrap();
    }
    let run = |file, flag, code| {
        let args = [file, "--frames", "1", flag, "3"];
        game.run("observe-memory", &args, code).0
    };
    run("A.diag", "--save-state", 0);
    let folder = game.dir.0.join("slots/States");
    let state = folder
        .join(retroflux_frontend::emulators::core_id(&CORE))
        .join("A.state3");
    let saved = fs::read(&state).unwrap();
    assert!(run("./A.diag", "--load-state", 0).contains("restore size="));
    assert!(!run("B.diag", "--load-state", 1).contains("restore size="));
    for flag in ["--load-state", "--save-state"] {
        assert!(!run("A.rom", flag, 1).contains("restore size="));
    }
    assert_eq!(fs::read(state).unwrap(), saved);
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
fn a_fresh_core_can_read_an_older_larger_state_without_variable_capture_sizes() {
    let game = Game::new();
    game.run("state-wide", SAVE, 0);
    let (events, _) = game.run("state-compact", LOAD, 0);
    assert!(events.contains("state_size bytes=4"), "{events}");
    assert!(
        events.contains("restore size=8 accepted=true frame=1"),
        "{events}"
    );
    assert!(events.contains("run frame=1"));
}

#[test]
fn negotiated_variable_state_can_exceed_initial_size() {
    let game = Game::new();
    game.run("state-variable", SAVE, 0);
    let (events, _) = game.run("observe", LOAD, 1);
    assert!(events.contains("restore size=8 accepted=false"), "{events}");
    assert!(!events.contains("run frame="));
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
