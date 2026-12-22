//! Exercise launcher settings and real libretro startup without a display.
use super::*;
use crate::{AppResult, options, prepare_playback};
use retroflux_core::{Host, Session};
use retroflux_runtime::StateSlots;
use std::env::consts::DLL_SUFFIX;
use std::path::{Path, PathBuf};
use std::{env, fs, process};

use crate::battery;

const PHASE: &str = "RETROFLUX_TEST_UI_PHASE";

fn install_guest(root: &Path) {
    let guest = battery::build_guest(root);
    fs::create_dir(root.join("Cores")).unwrap();
    fs::copy(
        guest,
        root.join(format!("Cores/guest_libretro{DLL_SUFFIX}")),
    )
    .unwrap();
    fs::write(root.join("retroflux.toml"), "[systems]\ndiag = 'guest'").unwrap();
    fs::create_dir_all(root.join("ROMs/diag")).unwrap();
}

fn launch(root: &Path, file: &str, phase: &str, expected: &str) {
    let output = process::Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "launcher::player::resume::launcher_only_resume",
            "--nocapture",
        ])
        .current_dir(root)
        .env(PHASE, phase)
        .env("RETROFLUX_TEST_UI_FILE", file)
        .output()
        .unwrap();
    if expected.is_empty() {
        assert!(output.status.success(), "{phase}: worker failed");
    } else {
        battery::check(phase, output, 0, expected);
    }
}

#[test]
fn launcher_only_resume() {
    if let Ok(phase) = env::var(PHASE) {
        return worker(&phase).unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    install_guest(root);
    fs::write(root.join("ROMs/diag/game.diag"), b"test").unwrap();
    let run = |phase, expected| launch(root, "game.diag", phase, expected);
    run("seed", "0 0 0");
    assert!(root.join("BIOS").is_dir());
    assert!(!root.join(".retroflux/system").exists());
    let slots =
        StateSlots::new(&root.join("Saves"), "Save guest", "1", Some(&b"test"[..])).unwrap();
    slots.save(0, &[99]).unwrap();
    run("resume", "1 2 3");
    let checkpoint = fs::read(slots.path(255)).unwrap();
    run("cancel-fresh", "");
    assert_eq!(fs::read(slots.path(255)).unwrap(), checkpoint);
    run("menu", "0 4 6");
    assert_eq!(fs::read(slots.path(255)).unwrap(), checkpoint);
    // Make timestamp ordering independent of filesystem granularity.
    fs::File::options()
        .write(true)
        .open(slots.path(255))
        .unwrap()
        .set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    run("newer-battery", "0 6 9");
    run("fresh", "0 8 12");
    run("resume", "1 10 15");
    // A verified but oversized payload fails inside the core session, unlike
    // damage detected by the storage layer. Never step or re-save after it.
    slots.save(255, &[1; 64]).unwrap();
    run("rejected", "");
    assert_eq!(slots.load(255).unwrap(), [1; 64]);
    fs::write(slots.path(255), b"damaged").unwrap();
    run("invalid", "0 12 18");
    assert_eq!(fs::read(slots.path(255)).unwrap(), b"damaged");
    assert_eq!(slots.load(0).unwrap(), [99]);
}

#[test]
fn playlists_with_identical_text_never_share_battery_or_resume() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    install_guest(root);
    let playlist = b"Disc 1.chd\nDisc 2.chd\n";
    // Reproduce the old, unscoped playlist key without relying on a path hash.
    fs::write(root.join("ROMs/diag/game.diag"), playlist).unwrap();
    for name in ["A", "B"] {
        fs::create_dir(root.join("ROMs/diag").join(name)).unwrap();
        fs::write(root.join("ROMs/diag").join(name).join("Set.M3U"), playlist).unwrap();
    }
    let run = |file, expected| launch(root, file, "resume", expected);
    run("A/Set.M3U", "0 0 0");
    run("B/Set.M3U", "0 0 0");
    run("./A/Set.M3U", "1 2 3");
    run("game.diag", "0 0 0");
    run("game.diag", "1 2 3");
    run("B/Set.M3U", "1 2 3");
    run("game.diag", "2 4 6");
}

fn worker(phase: &str) -> AppResult<()> {
    let root = Root::open(Path::new("."))?;
    let system = retroflux_library::System::new(root.path().join("ROMs/diag"), PathBuf::new());
    let game = Game::new(
        system
            .root
            .join(env::var_os("RETROFLUX_TEST_UI_FILE").unwrap()),
        system.into(),
    );
    let player = Player::new(&root)?;
    let args = match phase {
        "fresh" | "cancel-fresh" => player.settings_with_resume(&game, false)?,
        "menu" => {
            let matches = crate::cli()
                .try_get_matches_from([
                    "retroflux",
                    "run",
                    "--game-menu",
                    "--core",
                    &format!("Cores/guest_libretro{DLL_SUFFIX}"),
                    "--save-dir",
                    "Saves",
                    "ROMs/diag/game.diag",
                ])?
                .remove_subcommand()
                .unwrap()
                .1;
            LaunchConfig::from_cli(&matches)?
        }
        _ => player.settings(&game)?,
    };
    let mut host = Host {
        video: &mut crate::VideoCount::default(),
        audio: &mut crate::AudioCount::default(),
        input: &mut crate::ScriptedInput::default(),
        av: &mut crate::AvHistory::default(),
    };
    let (mut session, _prefs) = options::start(&mut host, &args)?;
    let start = prepare_playback(&mut session, &mut host, &args);
    if phase == "rejected" {
        let error = start.err().expect("rejected state must end the session");
        assert!(error.to_string().contains("automatic resume failed"));
        return Ok(session.close(&mut host)?);
    }
    let (saves, _, _) = start?;
    let play = phase != "cancel-fresh";
    if play {
        session.step(&mut host)?;
    }
    let pending = saves.capture(&mut session, &mut host, usize::from(play));
    session.close(&mut host)?;
    pending.commit()
}
