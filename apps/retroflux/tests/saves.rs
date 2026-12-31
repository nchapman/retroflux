#[path = "../../../tests/support/mod.rs"]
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
        self.run_with_stderr(scenario, frames, flags, code).0
    }

    fn run_with_stderr(
        &self,
        scenario: &str,
        frames: u32,
        flags: &[&str],
        code: i32,
    ) -> (String, String) {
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
        (events, String::from_utf8(output.stderr).unwrap())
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

    /// Each emulator has its own clock format, so its own file.
    fn rtc(&self) -> PathBuf {
        let emulator = retroflux_frontend::emulators::core_id(&CORE);
        let folder = self.saves.join("States").join(emulator);
        fs::create_dir_all(&folder).unwrap();
        folder.join("game.rtc")
    }
}

#[test]
fn budget_saves_raw_bytes_and_another_process_restores_and_saves_on_shutdown() {
    let game = Game::new();
    let path = game.seed(HEADLESS);
    let events = game.run("save-shutdown", 10, HEADLESS, 0);
    assert!(events.contains("initial=[2, 12, 22, 1]"), "{events}");
    assert_eq!(events.lines().filter(|e| *e == "run").count(), 1);
    assert_eq!(fs::read(&path).unwrap(), [3, 13, 23, 2]);
    assert_eq!(game.files(), [path]);
}

#[test]
fn save_follows_the_name_through_zip_and_full_path_extraction() {
    let mut game = Game::new();
    let path = game.seed(HEADLESS);
    assert_eq!(path, game.saves.join("game.srm"));
    game.content = "game.zip";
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
fn a_disc_keeps_its_battery_and_clock_after_upgrading_a_whole_image_owner() {
    let game = Game::new();
    let path = game.dir.0.join(game.content);
    let mut image = [0; 512];
    image[..8].copy_from_slice(b"MComprHD");
    image[8..12].copy_from_slice(&124u32.to_be_bytes());
    image[12..16].copy_from_slice(&5u32.to_be_bytes());
    image[84..104].fill(1);
    fs::write(&path, image).unwrap();
    let mut old = blake3::Hasher::new();
    old.update(&[1]).update(&image);
    let owners = game.saves.join(".retroflux/saves");
    fs::create_dir_all(&owners).unwrap();
    fs::write(owners.join("game.game"), old.finalize().to_hex().as_bytes()).unwrap();
    fs::write(game.saves.join("game.srm"), [1, 2, 3, 4]).unwrap();
    fs::write(game.rtc(), [7, 8]).unwrap();
    let events = game.run("save-rtc", 1, HEADLESS, 0);
    assert!(events.contains("initial=[1, 2, 3, 4]"), "{events}");
    assert!(events.contains("rtc=[7, 8]"), "{events}");
    // Different physical layout, same combined digest.
    image[200] = 1;
    fs::write(&path, image).unwrap();
    let events = game.run("save-rtc", 1, HEADLESS, 0);
    assert!(events.contains("initial=[2, 3, 4, 5]"), "{events}");
    assert!(events.contains("rtc=[8, 9]"), "{events}");
    image[84] = 2;
    fs::write(path, image).unwrap();
    game.run("save-rtc", 1, HEADLESS, 1);
    assert_eq!(fs::read(game.rtc()).unwrap(), [9, 10]);
}

#[test]
fn another_game_with_the_same_name_neither_reads_nor_replaces_a_save() {
    let mut game = Game::new();
    let path = game.seed(HEADLESS);
    game.content = "game.rom";
    fs::write(game.dir.0.join(game.content), b"other").unwrap();
    let (events, error) = game.run_with_stderr("save-normal", 1, HEADLESS, 1);
    assert!(!events.lines().any(|e| e == "run"), "{events}");
    assert!(error.contains("belong to another game"), "{error}");
    let states = &["--headless", "--no-save-ram", "--save-state", "0"];
    game.run("save-normal", 1, states, 1);
    game.run("save-normal", 1, OPT_OUT, 0);
    assert_eq!(fs::read(&path).unwrap(), [2, 12, 22, 1]);
    // Moving the save away frees the name.
    fs::rename(&path, game.dir.0.join("backup.srm")).unwrap();
    let events = game.run("save-normal", 1, HEADLESS, 0);
    assert!(events.contains("initial=[0, 10, 20, 255]"), "{events}");
}

#[test]
fn unsupported_state_capture_does_not_lose_completed_battery_save() {
    let game = Game::new();
    let path = game.seed(HEADLESS);
    game.run("save-rtc", 1, &["--headless", "--save-state", "0"], 1);
    assert_eq!(fs::read(game.rtc()).unwrap(), [43, 255]);
    assert_eq!(fs::read(path).unwrap(), [3, 13, 23, 2]);
}

#[test]
fn a_resized_battery_region_keeps_the_old_save_and_still_saves_everything_else() {
    let game = Game::new();
    let path = game.seed(HEADLESS);
    let rtc = game.rtc();
    fs::write(&rtc, [11, 22]).unwrap();
    let events = game.run(
        "save-resize",
        1,
        &["--headless", "--set-option", "diagnostic_mode=second"],
        1,
    );
    assert!(events.contains("rtc=[11, 22]"), "{events}");
    assert_eq!(fs::read(rtc).unwrap(), [12, 23]);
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
fn mgba_detects_a_smaller_save_after_boot_without_truncating_the_startup_image() {
    let game = Game::new();
    game.run("save-detect-flash", 2, HEADLESS, 0);
    let [path]: [_; 1] = game.files().try_into().unwrap();
    let mut image = fs::read(&path).unwrap();
    assert_eq!(image.len(), 128 * 1024);
    assert_eq!(&image[..4], &[2, 12, 22, 1]);
    assert!(image[4..].iter().all(|&b| b == 0xff));

    image[100_000] = 0x42;
    fs::write(&path, &image).unwrap();
    let events = game.run("save-detect-sram", 1, HEADLESS, 0);
    assert!(events.contains("initial=[2, 12, 22, 1]"), "{events}");
    image[..4].copy_from_slice(&[3, 13, 23, 2]);
    assert!(fs::read(&path).unwrap() == image);

    game.run("save-detect-invalid", 1, HEADLESS, 1);
    assert!(fs::read(&path).unwrap() == image);
}

#[test]
fn cartridges_detected_without_battery_ram_skip_only_the_battery_write() {
    for core in ["save-genesis", "save-detect"] {
        let game = Game::new();
        let absent = format!("{core}-none");
        game.run(&absent, 1, HEADLESS, 0);
        assert!(game.files().is_empty());

        game.run(&format!("{core}-present"), 1, HEADLESS, 0);
        let [path]: [_; 1] = game.files().try_into().unwrap();
        let previous = fs::read(&path).unwrap();
        assert_eq!(&previous[..4], &[1, 11, 21, 0]);
        game.run(&format!("{core}-invalid"), 1, HEADLESS, 1);
        assert!(fs::read(&path).unwrap() == previous);
        if core == "save-detect" {
            game.run(&absent, 1, HEADLESS, 0);
            assert!(fs::read(path).unwrap() == previous);
        }
    }
    // Any core can withdraw its region while there's nothing to save.
    let game = Game::new();
    game.run("save-disappears", 1, HEADLESS, 0);
    assert!(game.files().is_empty());
}

#[test]
fn shorter_saves_from_other_frontends_continue_and_grow_to_the_whole_region() {
    for (scenario, size, whole) in [
        ("save-detect-sram", 32 * 1024, 128 * 1024),
        ("save-genesis-present", 285, 64 * 1024),
    ] {
        let game = Game::new();
        let path = game.saves.join("game.srm");
        let mut image = vec![0x42; size];
        image[..4].copy_from_slice(&[2, 12, 22, 1]);
        fs::write(&path, &image).unwrap();
        let events = game.run(scenario, 1, HEADLESS, 0);
        assert!(events.contains("initial=[2, 12, 22, 1]"), "{events}");
        image[..4].copy_from_slice(&[3, 13, 23, 2]);
        image.resize(whole, 0xff);
        assert!(fs::read(&path).unwrap() == image, "{scenario}");
    }
    // Sizes that mGBA never saves are damage.
    let game = Game::new();
    fs::write(game.saves.join("game.srm"), [0x42; 1000]).unwrap();
    game.run("save-detect-sram", 1, HEADLESS, 1);
}

#[test]
fn genesis_reconstructs_trimmed_and_fully_erased_saves_for_the_next_boot() {
    let game = Game::new();
    game.run("save-genesis-present", 1, HEADLESS, 0);
    let [path]: [_; 1] = game.files().try_into().unwrap();
    fs::write(&path, vec![0x42; 65_536]).unwrap();
    game.run("save-genesis-trimmed", 1, HEADLESS, 0);
    let image = fs::read(&path).unwrap();
    assert_eq!(image.len(), 65_536);
    assert_eq!(image[284], 0x42);
    assert!(image[285..].iter().all(|&b| b == 0xff));
    game.run("save-genesis-none", 1, HEADLESS, 0);
    assert!(fs::read(path).unwrap() == vec![0xff; 65_536]);
}

#[test]
fn oversized_regions_fail_before_stepping_but_a_missing_one_is_only_skipped() {
    let game = Game::new();
    let events = game.run("save-oversized", 1, HEADLESS, 1);
    assert!(events.lines().any(|e| e == "load"), "{events}");
    assert!(!events.lines().any(|e| e == "run"), "{events}");
    // A size without memory behind it.
    for scenario in ["save-null", "save-rtc-null"] {
        game.run(scenario, 1, HEADLESS, 0);
    }
    assert!(!game.rtc().exists());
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
fn empty_images_warn_and_recover_each_region_independently() {
    let game = Game::new();
    let ram = game.seed(HEADLESS);
    let rtc = game.rtc();
    fs::write(&ram, []).unwrap();
    fs::write(&rtc, [7, 8]).unwrap();
    let (events, warnings) = game.run_with_stderr("save-rtc", 1, HEADLESS, 0);
    assert!(events.contains("initial=[0, 10, 20, 255]"), "{events}");
    assert!(events.contains("rtc=[7, 8]"), "{events}");
    assert!(
        warnings.contains("Save RAM: Empty save; starting fresh"),
        "{warnings}"
    );
    assert!(!warnings.contains("RTC: Empty save"));
    fs::write(&rtc, []).unwrap();
    let (events, warnings) = game.run_with_stderr("save-rtc", 1, HEADLESS, 0);
    assert!(events.contains("initial=[1, 11, 21, 0]"), "{events}");
    assert!(events.contains("rtc=[7, 8]"), "{events}");
    assert!(
        warnings.contains("RTC: Empty save; using the previous checkpoint"),
        "{warnings}"
    );
    assert!(!warnings.contains("Save RAM: Empty save"));
    assert_eq!(fs::read(rtc).unwrap(), [8, 9]);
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

#[test]
fn rtc_round_trips_independently_with_or_without_ram() {
    let game = Game::new();
    let events = game.run("save-rtc-only", 2, HEADLESS, 0);
    assert!(events.contains("rtc=[42, 254]"), "{events}");
    assert!(game.files().is_empty());
    let events = game.run("save-rtc-only", 1, HEADLESS, 0);
    assert!(events.contains("rtc=[44, 0]"), "RTC-only restart");
    assert!(game.files().is_empty());
    let events = game.run("save-rtc-shutdown", 10, HEADLESS, 0);
    assert!(events.contains("rtc=[45, 1]"), "{events}");
    assert!(events.contains("initial=[0, 10, 20, 255]"), "{events}");
    let [ram]: [_; 1] = game.files().try_into().unwrap();
    let rtc = game.rtc();
    assert_eq!(fs::read(&ram).unwrap(), [1, 11, 21, 0]);
    assert_eq!(fs::read(&rtc).unwrap(), [46, 2]);
    let events = game.run("save-rtc", 1, HEADLESS, 0);
    assert!(events.contains("rtc=[46, 2]"), "{events}");
    assert!(events.contains("initial=[1, 11, 21, 0]"), "{events}");
    assert_eq!(fs::read(rtc).unwrap(), [47, 3]);
}

#[test]
fn invalid_rtc_blocks_play_but_opt_out_and_zero_steps_skip_the_region() {
    let game = Game::new();
    game.seed(HEADLESS);
    let rtc = game.rtc();
    assert!(!rtc.exists());
    fs::write(&rtc, [9]).unwrap();
    let events = game.run("save-rtc", 1, HEADLESS, 1);
    assert!(!events.lines().any(|e| e == "run"), "{events}");
    let events = game.run("save-rtc", 1, OPT_OUT, 0);
    assert!(!events.contains("rtc-size"), "{events}");
    let events = game.run("save-rtc", 0, HEADLESS, 0);
    assert!(!events.contains("rtc-size"), "{events}");
    assert_eq!(fs::read(rtc).unwrap(), [9]);
}

#[test]
fn a_clock_from_another_emulator_neither_blocks_play_nor_changes() {
    let game = Game::new();
    let other = game.seed(HEADLESS).with_extension("rtc");
    fs::write(&other, [9; 48]).unwrap();
    let events = game.run("save-rtc", 1, HEADLESS, 0);
    assert!(events.contains("rtc=[42, 254]"), "{events}");
    assert_eq!(fs::read(game.rtc()).unwrap(), [43, 255]);
    assert_eq!(fs::read(other).unwrap(), [9; 48]);
}

#[test]
fn failed_rtc_capture_preserves_old_clock_and_publishes_completed_ram() {
    let game = Game::new();
    let ram = game.seed(HEADLESS);
    let rtc = game.rtc();
    fs::write(&rtc, [7, 8]).unwrap();
    let events = game.run("save-rtc-resize", 1, HEADLESS, 1);
    assert!(events.contains("rtc=[7, 8]"), "{events}");
    assert_eq!(fs::read(rtc).unwrap(), [7, 8]);
    assert_eq!(fs::read(ram).unwrap(), [3, 13, 23, 2]);
}

#[path = "fixtures/battery.rs"]
mod battery;

#[test]
fn older_sdk_snapshot_restores_machine_but_resumes_newer_ram_and_rtc() {
    let game = Game::new();
    let guest =
        battery::build_guest(&PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("save-guest"));
    let run = |phase, flags: &[&str], expected| {
        let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .current_dir(&game.dir.0)
            .args(["run", "--core"])
            .arg(&guest)
            .args([
                game.content,
                "--save-dir",
                "saves",
                "--headless",
                "--frames",
                "1",
            ])
            .args(flags)
            .output()
            .unwrap();
        battery::check(phase, output, 0, expected);
    };
    run("snapshot", &["--save-state", "1"], "0 0 0");
    run("advance battery", &[], "0 2 3");
    run("restore older machine", &["--load-state", "1"], "1 4 6");
    run("restart after restore", &[], "0 6 9");
}

#[test]
fn exported_step_error_fails_without_saving_but_shutdown_commits() {
    let guest = support::build_cdylib("retroflux-libretro-export", Some("save_guest"));
    // With persistence disabled, no final RAM read can mask a mistaken clean stop.
    for (content, flags, code) in [
        ("panic", OPT_OUT, 1),
        ("panic", HEADLESS, 1),
        ("fail", OPT_OUT, 1),
        ("fail", HEADLESS, 1),
        ("shutdown", HEADLESS, 0),
    ] {
        let game = Game::new();
        fs::write(game.dir.0.join(game.content), content).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .current_dir(&game.dir.0)
            .args(["run", "--core"])
            .arg(&guest)
            .args([game.content, "--save-dir", "saves", "--frames", "2"])
            .args(flags)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{content}: {output:?}");
        if code == 0 {
            let [path]: [_; 1] = game.files().try_into().unwrap();
            assert_eq!(fs::read(path).unwrap(), [2]);
        } else {
            assert!(game.files().is_empty());
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = if content == "panic" {
                "save guest panic"
            } else {
                "save guest step error"
            };
            assert!(stderr.contains(detail), "{stderr}");
            assert!(stderr.contains("exported emulator step failed"), "{stderr}");
        }
    }
}
