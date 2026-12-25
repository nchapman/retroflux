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
            dir: support::TestDir::new("options"),
        }
    }

    fn run(&self, scenario: &str, args: &[&str], code: i32) -> (String, String) {
        let trace = self.dir.0.join("events");
        fs::write(&trace, []).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux"));
        cmd.current_dir(&self.dir.0)
            .args(["run", "--headless", "--core"])
            .arg(&*CORE)
            .args(["--save-dir", "preferences"])
            .args(args)
            .env("RETROFLUX_SCENARIO", scenario)
            .env("RETROFLUX_TRACE", &trace);
        if !args.contains(&"--list-options") {
            cmd.args(["--frames", "1"]);
        }
        let result = cmd.output().unwrap();
        let events = fs::read_to_string(trace).unwrap();
        assert_eq!(
            result.status.code(),
            Some(code),
            "{scenario}: {args:?} {result:?}\n{events}"
        );
        (events, String::from_utf8(result.stdout).unwrap())
    }
}

fn assert_stages(events: &str, value: &str) {
    for stage in ["registration", "init", "step"] {
        assert!(
            events.contains(&format!("{stage} mode={value}\n")),
            "{events}"
        );
    }
}

#[test]
fn all_option_interfaces_select_defaults_and_persist_choices_before_init() {
    for (scenario, default, other) in [
        ("options-legacy", "first", "second"),
        ("options-v1", "second", "first"),
        ("options-v2", "second", "first"),
    ] {
        let game = Game::new();
        assert_stages(&game.run(scenario, &[], 0).0, default);
        let assignment = format!("diagnostic_mode={other}");
        assert_stages(
            &game.run(scenario, &["--set-option", &assignment], 0).0,
            other,
        );
        assert_stages(&game.run(scenario, &[], 0).0, other);
        assert_stages(&game.run(scenario, &["--reset-options"], 0).0, default);
        assert_stages(&game.run(scenario, &[], 0).0, default);
    }
}

#[test]
fn listing_is_read_only_and_includes_category_default_and_choices() {
    let game = Game::new();
    let (events, listing) = game.run("options-v2", &["--list-options"], 0);
    for text in [
        "[video]",
        "diagnostic_mode=second",
        "default: second",
        "first | second",
    ] {
        assert!(listing.contains(text), "{listing}");
    }
    assert!(!events.contains("step mode="));
    assert!(events.contains("unload\ndeinit"));
    assert_eq!(
        fs::read_dir(game.dir.0.join("preferences"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn invalid_or_duplicate_overrides_do_not_step_or_replace_preferences() {
    let game = Game::new();
    game.run("options-v2", &["--set-option", "diagnostic_mode=first"], 0);
    for args in [
        &["--set-option", "diagnostic_mode=bad"][..],
        &["--set-option", "unknown=first"],
        &["--set-option", "diagnostic_mode"],
        &[
            "--set-option",
            "diagnostic_mode=first",
            "--set-option",
            "diagnostic_mode=second",
        ],
    ] {
        let (events, _) = game.run("options-v2", args, 1);
        assert!(!events.contains("step mode="));
    }
    assert_stages(&game.run("options-v2", &[], 0).0, "first");
}

#[test]
fn unsupported_save_state_does_not_discard_valid_preferences() {
    let game = Game::new();
    game.run(
        "options-v2",
        &["--set-option", "diagnostic_mode=first", "--save-state", "0"],
        1,
    );
    assert_stages(&game.run("options-v2", &[], 0).0, "first");
}

#[test]
fn validated_core_changes_are_remembered_for_next_launch() {
    let game = Game::new();
    let (events, _) = game.run("options-change", &[], 0);
    assert!(events.contains("changed mode=first"), "{events}");
    assert_stages(&game.run("options-v2", &[], 0).0, "first");
}

#[test]
fn stale_choices_fall_back_but_malformed_preferences_are_not_overwritten() {
    let game = Game::new();
    game.run("options-v2", &["--set-option", "diagnostic_mode=first"], 0);
    let path = fs::read_dir(game.dir.0.join("preferences"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .unwrap();
    fs::write(&path, "diagnostic_mode = 'removed'\n").unwrap();
    assert_stages(&game.run("options-v2", &[], 0).0, "second");
    fs::write(&path, "malformed!").unwrap();
    game.run("options-v2", &[], 1);
    assert_eq!(fs::read_to_string(path).unwrap(), "malformed!");
}
