#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::sync::LazyLock;

use zip::{ZipWriter, write::SimpleFileOptions};

static CORE: LazyLock<PathBuf> = LazyLock::new(|| support::build_core("retroflux-test-core"));
const SLOTS: &[&str] = &["left.cart", "-", "right.rom"];
const NORMAL: &str = "save-subsystem";

struct Game {
    dir: support::TestDir,
    frames: u32,
}

impl Game {
    fn new() -> Self {
        let dir = support::TestDir::new("subsystem");
        fs::write(dir.0.join("left.cart"), b"A").unwrap();
        fs::write(dir.0.join("right.rom"), b"B").unwrap();
        fs::write(dir.0.join("native.zip"), b"not an archive").unwrap();
        Self { dir, frames: 1 }
    }

    fn run(
        &self,
        scenario: &str,
        ident: &str,
        slots: &[&str],
        flags: &[&str],
        code: i32,
    ) -> (String, String) {
        let root = &self.dir.0;
        fs::write(root.join("trace"), []).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux"));
        cmd.current_dir(root)
            .args(["run", "--headless", "--core"])
            .arg(&*CORE)
            .args(["--frames", &self.frames.to_string(), "--subsystem", ident]);
        for path in slots {
            cmd.args(["--component", path]);
        }
        let out = cmd
            .args(flags)
            .env("RETROFLUX_SCENARIO", scenario)
            .env("RETROFLUX_TRACE", root.join("trace"))
            .output()
            .unwrap();
        let events = fs::read_to_string(root.join("trace")).unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}\n{events}");
        (events, String::from_utf8(out.stderr).unwrap())
    }

    fn saves(&self) -> Vec<PathBuf> {
        fs::read_dir(self.dir.0.join(".retroflux/saves"))
            .unwrap()
            .map(|f| f.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "sav"))
            .collect()
    }
}

#[test]
fn subsystem_restores_states_beyond_the_observation_script() {
    let mut game = Game::new();
    game.frames = 5;
    let (saved, _) = game.run(NORMAL, "link", SLOTS, &["--save-state", "1"], 0);
    assert!(
        saved.contains("serialize size=4 accepted=true frame=5"),
        "{saved}"
    );
    let (loaded, _) = game.run(NORMAL, "link", SLOTS, &["--load-state", "1"], 0);
    assert!(
        loaded.contains("restore size=4 accepted=true frame=5"),
        "{loaded}"
    );
}

#[test]
fn sparse_load_restores_all_declared_regions_and_keys_states_by_selected_bytes() {
    let game = Game::new();
    let (events, _) = game.run(NORMAL, "link", SLOTS, &["--save-state", "1"], 0);
    assert!(events.contains("special\ngap\nright=[66]"), "{events}");
    assert!(events.contains("deinit\npersistent=65"));
    assert!(!events.contains("memory=257"));
    assert_eq!(game.saves().len(), 3);
    let mut bytes: Vec<_> = game.saves().iter().map(|p| fs::read(p).unwrap()).collect();
    bytes.sort();
    assert_eq!(bytes, [[0], [1], [21]]);
    let (events, _) = game.run(NORMAL, "link", SLOTS, &["--no-save-ram"], 0);
    assert!(events.contains("initial=[0, 10, 20, 255]"));
    assert!(!events.contains("memory="));

    let mut zip = ZipWriter::new(fs::File::create(game.dir.0.join("both.zip")).unwrap());
    for (name, data) in [("folder/a.CART", b"A"), ("b.rom", b"B")] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
    let archived = &["both.zip", "-", "both.zip"];
    let (events, _) = game.run(NORMAL, "link", archived, &[], 0);
    assert!(events.contains("archived\ngap\nright=[66]"));
    assert!(events.contains("initial=[1, 10, 21, 0]"), "{events}");
    assert_eq!(game.saves().len(), 3);
    game.run(NORMAL, "link", archived, &["--load-state", "1"], 0);

    fs::write(game.dir.0.join("right.rom"), b"C").unwrap();
    let (events, _) = game.run(NORMAL, "link", SLOTS, &["--load-state", "1"], 1);
    assert!(!events.contains("run\n"));
    let (events, _) = game.run(NORMAL, "link", SLOTS, &[], 0);
    assert!(events.contains("initial=[0, 10, 20, 255]"));
    assert_eq!(game.saves().len(), 6);
    let (events, _) = game.run(
        NORMAL,
        "link",
        &["left.cart", "native.zip", "right.rom"],
        &[],
        0,
    );
    assert!(events.contains("memory=257"));
    assert_eq!(game.saves().len(), 10);
}

#[test]
fn malformed_requests_and_rejection_never_fall_back_to_plain_load() {
    let game = Game::new();
    for (ident, slots, reason) in [
        ("unknown", SLOTS, "unknown subsystem"),
        ("link", &SLOTS[..2], "expects 3 slots"),
        ("link", &["-", "-", "right.rom"], "is required"),
        ("link", &["left.cart", "-", "left.cart"], "does not accept"),
    ] {
        let (events, error) = game.run(NORMAL, ident, slots, &[], 1);
        assert!(error.contains(reason), "{error}");
        assert!(
            !events
                .lines()
                .any(|e| matches!(e, "special" | "load" | "run" | "unload"))
        );
        assert!(events.contains("deinit"));
    }
    let (events, error) = game.run("save-subsystem-reject", "link", SLOTS, &[], 1);
    assert!(error.contains("retro_load_game_special"));
    assert!(events.contains("special"));
    assert!(
        !events
            .lines()
            .any(|e| matches!(e, "load" | "run" | "unload"))
    );
}

#[test]
fn recordings_check_the_secondary_component() {
    let game = Game::new();
    game.run(NORMAL, "link", SLOTS, &["--record-input", "input.rfr"], 0);
    game.run(NORMAL, "link", SLOTS, &["--replay-input", "input.rfr"], 0);
    fs::write(game.dir.0.join("right.rom"), b"other").unwrap();
    let (events, error) = game.run(NORMAL, "link", SLOTS, &["--replay-input", "input.rfr"], 1);
    assert!(!events.contains("run\n"));
    assert!(error.contains("content"), "{error}");
}

#[test]
fn bad_restore_prevents_steps_and_failed_capture_preserves_later_regions() {
    let game = Game::new();
    game.run(NORMAL, "link", SLOTS, &[], 0);
    let (events, error) = game.run("save-subsystem-resize", "link", SLOTS, &[], 1);
    assert!(error.contains("size changed"), "{error}");
    assert_eq!(events.matches("memory=259").count(), 2); // size and restore, no capture
    let bad = game
        .saves()
        .into_iter()
        .find(|p| p.to_str().unwrap().ends_with("-258.sav"))
        .unwrap();
    assert_eq!(fs::read(&bad).unwrap(), [21]);
    fs::write(&bad, [3, 4]).unwrap();
    let (events, _) = game.run(NORMAL, "link", SLOTS, &[], 1);
    assert!(!events.contains("run\n"));
    assert_eq!(fs::read(bad).unwrap(), [3, 4]);
}
