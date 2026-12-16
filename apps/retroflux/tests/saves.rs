mod support;

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::sync::LazyLock;
use zip::{ZipWriter, write::SimpleFileOptions};

static CORE: LazyLock<PathBuf> = LazyLock::new(|| support::build_core("retroflux-test-core"));
const HEADLESS: &[&str] = &["--headless"];
const OPT_OUT: &[&str] = &["--headless", "--no-save-ram"];

struct Game {
    dir: support::TestDir,
    saves: PathBuf,
    content: &'static str,
}

impl Game {
    fn new() -> Self {
        let dir = support::TestDir::new("saves");
        fs::write(dir.0.join("game.diag"), b"test\0data").unwrap();
        let saves = dir.0.join("saves");
        fs::create_dir(&saves).unwrap();
        Self {
            dir,
            saves,
            content: "game.diag",
        }
    }

    fn run(&self, scenario: &str, frames: u32, flags: &[&str], code: i32) -> String {
        let trace = self.dir.0.join("events");
        fs::write(&trace, []).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .current_dir(&self.dir.0)
            .args(["run", "--core"])
            .arg(&*CORE)
            .args([self.content, "--save-dir"])
            .arg(&self.saves)
            .arg("--frames")
            .arg(frames.to_string())
            .args(flags)
            .env("RETROFLUX_SCENARIO", scenario)
            .env("RETROFLUX_TRACE", &trace)
            .output()
            .unwrap();
        let events = fs::read_to_string(trace).unwrap();
        assert_eq!(
            output.status.code(),
            Some(code),
            "{scenario}: {output:?}\n{events}"
        );
        events
    }

    fn files(&self) -> Vec<PathBuf> {
        fs::read_dir(&self.saves)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "srm"))
            .collect()
    }

    fn seed(&self, flags: &[&str]) -> PathBuf {
        let events = self.run("save-normal", 2, flags, 0);
        assert!(events.contains("initial=[0, 10, 20, 255]"), "{events}");
        let [path]: [_; 1] = self.files().try_into().expect("expected one .srm file");
        assert_eq!(fs::read(&path).unwrap(), [2, 12, 22, 1]);
        path
    }
}

fn round_trip(flags: &[&str]) {
    let game = Game::new();
    let path = game.seed(flags);
    let events = game.run("save-shutdown", 10, flags, 0);
    assert!(events.contains("initial=[2, 12, 22, 1]"), "{events}");
    assert_eq!(events.lines().filter(|e| *e == "run").count(), 1);
    assert_eq!(fs::read(&path).unwrap(), [3, 13, 23, 2]);
    assert_eq!(game.files(), [path]);
}

#[test]
fn budget_saves_raw_bytes_and_another_process_restores_and_saves_on_shutdown() {
    round_trip(HEADLESS);
}

#[test]
#[ignore = "opens native windows; run mise run video:check"]
fn windowed_save_ram_round_trip() {
    round_trip(&["--mute", "--no-gamepads"]);
}

#[test]
fn save_follows_selected_bytes_through_zip_and_full_path_extraction() {
    let mut game = Game::new();
    let path = game.seed(HEADLESS);
    game.content = "renamed.zip";
    let mut archive = ZipWriter::new(fs::File::create(game.dir.0.join(game.content)).unwrap());
    archive
        .start_file("nested/other.diag", SimpleFileOptions::default())
        .unwrap();
    archive.write_all(b"test\0data").unwrap();
    archive.finish().unwrap();
    game.run("save-normal", 1, HEADLESS, 0);
    game.run("save-path", 1, HEADLESS, 0);
    assert_eq!(fs::read(&path).unwrap(), [4, 14, 24, 3]);
    assert_eq!(game.files(), [path]);
}

#[test]
fn unsupported_state_capture_does_not_lose_completed_battery_save() {
    let game = Game::new();
    let path = game.seed(HEADLESS);
    game.run("save-normal", 1, &["--headless", "--save-state", "0"], 1);
    assert_eq!(fs::read(path).unwrap(), [3, 13, 23, 2]);
}

#[test]
fn failed_ram_capture_keeps_the_old_battery_but_publishes_valid_preferences() {
    let game = Game::new();
    let path = game.seed(HEADLESS);
    game.run(
        "save-resize",
        1,
        &["--headless", "--set-option", "diagnostic_mode=second"],
        1,
    );
    assert_eq!(fs::read(path).unwrap(), [2, 12, 22, 1]);
    let events = game.run("save-resize", 1, OPT_OUT, 0);
    assert!(events.contains("step mode=second"), "{events}");
}

#[test]
fn failed_teardown_discards_preferences_as_well_as_battery_changes() {
    let game = Game::new();
    let path = game.seed(HEADLESS);
    game.run(
        "save-bad-unload",
        1,
        &["--headless", "--set-option", "diagnostic_mode=second"],
        1,
    );
    assert_eq!(fs::read(path).unwrap(), [2, 12, 22, 1]);
    let events = game.run("save-resize", 1, OPT_OUT, 0);
    assert!(events.contains("step mode=first"), "{events}");
}

#[test]
fn zero_frames_do_not_create_a_save() {
    let game = Game::new();
    let events = game.run("save-normal", 0, HEADLESS, 0);
    assert!(!events.lines().any(|e| e == "run"), "{events}");
    assert!(game.files().is_empty());
}

#[test]
fn failed_step_teardown_or_final_size_change_preserves_the_previous_save() {
    let game = Game::new();
    let path = game.seed(HEADLESS);
    for scenario in ["save-bad-step", "save-bad-unload", "save-resize"] {
        let events = game.run(scenario, 2, HEADLESS, 1);
        assert!(events.contains("initial=[2, 12, 22, 1]"), "{events}");
        assert!(events.contains("unload\ndeinit\n"), "{events}");
        assert_eq!(fs::read(&path).unwrap(), [2, 12, 22, 1], "{scenario}");
        assert_eq!(game.files(), std::slice::from_ref(&path));
    }
}

#[test]
fn null_or_oversized_regions_fail_before_stepping() {
    let game = Game::new();
    for scenario in ["save-null", "save-oversized"] {
        let events = game.run(scenario, 1, HEADLESS, 1);
        assert!(events.lines().any(|e| e == "load"), "{events}");
        assert!(!events.lines().any(|e| e == "run"), "{events}");
        assert!(game.files().is_empty());
    }
}

#[test]
fn opt_out_neither_creates_nor_restores_a_save() {
    let game = Game::new();
    game.run("save-normal", 1, OPT_OUT, 0);
    assert!(game.files().is_empty());
    let path = game.seed(HEADLESS);
    let events = game.run("save-normal", 1, OPT_OUT, 0);
    assert!(events.contains("initial=[0, 10, 20, 255]"), "{events}");
    assert_eq!(fs::read(path).unwrap(), [2, 12, 22, 1]);
}

#[test]
fn wrong_lengths_are_rejected_but_opt_out_ignores_the_bad_file() {
    let game = Game::new();
    let path = game.seed(HEADLESS);
    for bytes in [b"abc".as_slice(), b"abcde"] {
        fs::write(&path, bytes).unwrap();
        let events = game.run("save-normal", 1, HEADLESS, 1);
        assert!(!events.lines().any(|e| e == "run"), "{events}");
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let events = game.run("save-normal", 1, OPT_OUT, 0);
        assert!(events.contains("initial=[0, 10, 20, 255]"), "{events}");
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}
