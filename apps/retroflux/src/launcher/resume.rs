//! Exercise desktop resolution and real frontend playback without a display.
#[path = "../../tests/fixtures/battery.rs"]
mod battery;

use std::env::consts::DLL_SUFFIX;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};
use std::{env, fs, process};

use retroflux_frontend::emulators::Resolver;
use retroflux_frontend::environment::Root;

use retroflux_frontend::{Backend, Launch, Platform};
use retroflux_libretro::LibretroCore;
use retroflux_runtime::{ContentId, SaveFolders, StateSlots};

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

// The save guest prints its machine, RAM and RTC counters before every step.
// Count actual steps: the worker can run again between waking us and stopping.
#[derive(Clone, Copy, Default)]
struct Counters {
    machine: u8,
    ram: u8,
    rtc: u8,
}

impl Counters {
    fn cold(self) -> Self {
        Self { machine: 0, ..self }
    }
}

fn launch(root: &Path, file: &str, phase: &str, start: Counters) -> Counters {
    let output = process::Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "launcher::resume::launcher_only_resume",
            "--nocapture",
        ])
        .current_dir(root)
        .env(PHASE, phase)
        .env("RETROFLUX_TEST_UI_FILE", file)
        .output()
        .unwrap();
    let steps = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.starts_with("guest "))
        .count();
    if matches!(phase, "cancel-fresh" | "rejected") {
        assert!(output.status.success(), "{phase}: worker failed");
        assert_eq!(steps, 0, "{phase}: unexpected guest step");
        return start;
    }
    let Counters { machine, ram, rtc } = start;
    battery::check(phase, output, 0, &format!("{machine} {ram} {rtc}"));
    let steps = steps as u8;
    Counters {
        machine: machine.wrapping_add(steps),
        ram: ram.wrapping_add(steps.wrapping_mul(2)),
        rtc: rtc.wrapping_add(steps.wrapping_mul(3)),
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
    let run = |phase, start| launch(root, "game.diag", phase, start);
    let seed = run("seed", Counters::default());
    assert!(root.join("BIOS").is_dir());
    assert!(!root.join(".retroflux/system").exists());
    let slots = SaveFolders::within(root)
        .game(Some("diag"), Path::new("game"), "guest")
        .unwrap()
        .states(
            "Save guest",
            "1",
            ContentId::new(Some(&b"test"[..])).unwrap(),
        )
        .unwrap();
    slots.save(0, &[99]).unwrap();
    let resumed = run("resume", seed);
    let checkpoint = fs::read(slots.path(StateSlots::RESUME)).unwrap();
    run("cancel-fresh", resumed);
    assert_eq!(
        fs::read(slots.path(StateSlots::RESUME)).unwrap(),
        checkpoint
    );
    // Make timestamp ordering independent of filesystem granularity.
    fs::File::options()
        .write(true)
        .open(slots.path(StateSlots::RESUME))
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    let newer = run("newer-battery", resumed.cold());
    let fresh = run("fresh", newer.cold());
    let resumed = run("resume", fresh);
    // A verified but oversized payload fails inside the core session, unlike
    // damage detected by the storage layer. Never step or re-save after it.
    slots.save(StateSlots::RESUME, &[1; 64]).unwrap();
    run("rejected", resumed);
    assert_eq!(slots.load(StateSlots::RESUME).unwrap(), [1; 64]);
    fs::write(slots.path(StateSlots::RESUME), b"damaged").unwrap();
    run("invalid", resumed.cold());
    assert_eq!(
        fs::read(slots.path(StateSlots::RESUME)).unwrap(),
        b"damaged"
    );
    assert_eq!(slots.load(0).unwrap(), [99]);
}

#[test]
fn games_in_separate_folders_never_share_battery_or_resume() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    install_guest(root);
    // Identical content, as when two playlists list the same disc names.
    let playlist = b"Disc 1.chd\nDisc 2.chd\n";
    for name in ["A", "B"] {
        fs::create_dir(root.join("ROMs/diag").join(name)).unwrap();
        fs::write(root.join("ROMs/diag").join(name).join("Set.M3U"), playlist).unwrap();
    }
    let run = |file, start| launch(root, file, "resume", start);
    let a = run("A/Set.M3U", Counters::default());
    let b = run("B/Set.M3U", Counters::default());
    run("./A/Set.M3U", a);
    run("B/Set.M3U", b);
    assert!(root.join("Saves/diag/A/Set.srm").is_file());
    assert!(root.join("States/diag/guest/B/Set.state.auto").is_file());
}

fn worker(phase: &str) -> crate::AppResult<()> {
    let root = Root::open(Path::new("."))?;
    let system = retroflux_library::System::new(root.path().join("ROMs/diag"), PathBuf::new());
    let game = retroflux_library::Game::new(
        system
            .root
            .join(env::var_os("RETROFLUX_TEST_UI_FILE").unwrap()),
        system.into(),
    );
    let resolver = Resolver::new(&root, root.path().join("bundled"))?;
    let launch = Launch {
        game,
        platform: Platform::Desktop,
        fresh: matches!(phase, "fresh" | "cancel-fresh"),
        adopt: false,
    };
    let (wake, wakes) = mpsc::channel();
    let mut player = resolver.plan(launch)?.start_with_audio(
        move |core| {
            #[allow(unsafe_code)]
            // SAFETY: Each child opens only the synchronous in-tree save guest
            // installed by the parent in its temporary library.
            unsafe { LibretroCore::open_reusable(core) }.map_err(|e| e.to_string())
        },
        move || wake.send(()).unwrap(),
        |_, _| None,
    )?;
    if phase != "cancel-fresh" {
        player.set_active(true);
        // The worker announces the first step even for this video-less guest,
        // or wakes on exit if startup failed.
        wakes.recv_timeout(Duration::from_secs(5))?;
    }
    let result = player.finish();
    if phase == "rejected" {
        let error = result.expect_err("rejected state must end the session");
        assert!(error.contains("automatic resume failed"));
    } else {
        result?;
    }
    Ok(())
}
