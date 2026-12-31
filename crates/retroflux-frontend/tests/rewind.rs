//! P9 feasibility probes, not a playback command. See docs/frontend-rewind.md.
#![cfg(feature = "playback")]

#[path = "../../../tests/support/sdk.rs"]
mod sdk;

use retroflux_core::{Host, Rtc, SaveRam, SaveState, Session, Step};
use retroflux_libretro::{CoreError, Directories, LibretroCore, LibretroSession};
use retroflux_runtime::SaveFolders;
use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

// Test-only payload budget: two retained slots plus capture scratch.
const HISTORY: [[u8; 4]; 2] = [[0; 4]; 2];
const BUDGET: usize = 12;

#[test]
fn live_state_boundaries() {
    // One core lease and one diagnostic scenario per process. Build the
    // release fixture separately so timing doesn't include a debug cdylib.
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rewind-core");
    const CHILD: &str = "RETROFLUX_REWIND_CHILD";
    if env::var_os(CHILD).is_none() {
        assert!(
            Command::new(env!("CARGO"))
                .current_dir(sdk::root())
                .args([
                    "build",
                    "--release",
                    "--locked",
                    "-p",
                    "retroflux-test-core",
                    "--target-dir"
                ])
                .arg(&target)
                .status()
                .unwrap()
                .success()
        );
        for scenario in [
            "frame-clock",
            "state-single",
            "state-large",
            "state-reject",
            "state-reject-restore",
            "state-variable",
            "state-skip-video",
            "state-context",
            "state-context-rollback",
            "state-context-rtc-rollback",
        ] {
            let status = Command::new(env::current_exe().unwrap())
                .args(["--exact", "live_state_boundaries", "--nocapture"])
                .env(CHILD, "1")
                .env("RETROFLUX_SCENARIO", scenario)
                .env_remove("RETROFLUX_TRACE")
                .status()
                .unwrap();
            assert!(status.success(), "{scenario}: {status}");
        }
        return;
    }
    let library = target.join("release").join(format!(
        "{}retroflux_test_core{}",
        env::consts::DLL_PREFIX,
        env::consts::DLL_SUFFIX
    ));
    let dir = tempfile::tempdir().unwrap();
    let directories = Directories {
        system: dir.path().join("system"),
        save: dir.path().join("save"),
    };
    let mut host = Host {
        video: &mut retroflux_test_host::FrameRecorder::default(),
        audio: &mut retroflux_test_host::AudioRecorder::default(),
        input: &mut retroflux_test_host::ScriptedInput::default(),
        av: &mut retroflux_runtime::PlaybackClock::default(),
    };
    #[allow(unsafe_code)]
    // SAFETY: Only the trusted workspace diagnostic core in an isolated child.
    let core = unsafe { LibretroCore::open(library) }.unwrap();
    let mut session = core.start(&mut host, None, directories).unwrap();
    let scenario = env::var("RETROFLUX_SCENARIO").unwrap();
    let supported = session.supports_states(&mut host).unwrap();
    match scenario.as_str() {
        "frame-clock" | "state-single" | "state-large" => {
            assert!(!supported);
            assert_eq!(session.step(&mut host).unwrap(), Step::Continue);
        }
        "state-reject" | "state-reject-restore" | "state-variable" => {
            assert!(supported);
            let failure = if scenario == "state-reject" {
                session.capture_state(&mut host).unwrap_err()
            } else {
                let old = session.capture_state(&mut host).unwrap();
                assert_eq!(old.len(), 4);
                assert_eq!(session.step(&mut host).unwrap(), Step::Continue);
                if scenario == "state-variable" {
                    // Detect the overshoot *after* allocation: the initial
                    // capture size is not a safe bound for this core.
                    let next = session.capture_state(&mut host).unwrap();
                    assert_eq!(next.len(), 8);
                    assert!(size_of_val(&HISTORY) + next.capacity() > BUDGET);
                }
                session.restore_state(&mut host, &old).unwrap_err()
            };
            assert!(matches!(failure, CoreError::SaveState(_)));
            // A refusal leaves the session running.
            assert_eq!(session.step(&mut host).unwrap(), Step::Continue);
        }
        "state-skip-video" => bounded_history(&mut session, &mut host),
        _ => check_battery(&scenario, &mut session, &mut host, dir.path()),
    }
    session.close(&mut host).unwrap();
}

fn bounded_history(session: &mut LibretroSession, host: &mut Host<'_>) {
    // Two retained boundaries and one transient capture. Account for the
    // allocation returned by capture_state, not just the bytes copied out.
    let mut history = HISTORY;
    let mut peak = 0;
    for frame in 0..4 {
        let bytes = session.capture_state(host).unwrap();
        peak = peak.max(size_of_val(&history) + bytes.capacity());
        history[frame % 2].copy_from_slice(&bytes);
        assert_eq!(session.step(host).unwrap(), Step::Continue);
    }
    assert_eq!(peak, BUDGET);
    for frame in [3_u32, 2] {
        let bytes = &history[frame as usize % 2];
        assert_eq!(*bytes, frame.to_le_bytes());
        session.restore_state(host, bytes).unwrap();
        assert_eq!(session.capture_state(host).unwrap(), *bytes);
    }
    // Lower bound on costs only: no renderer, no persistent storage, tiny states.
    let start = Instant::now();
    for _ in 0..10_000 {
        let bytes = session.capture_state(host).unwrap();
        session.restore_state(host, &bytes).unwrap();
    }
    eprintln!(
        "10,000 four-byte capture/restore pairs: {:?}; peak history + capture: {peak} bytes",
        start.elapsed()
    );
}

fn check_battery(scenario: &str, session: &mut LibretroSession, host: &mut Host<'_>, dir: &Path) {
    let files = SaveFolders::within(dir)
        .game(None, Path::new("game"), "core")
        .unwrap();
    let (mut ram, mut rtc) = (files.ram(4).unwrap(), files.rtc(2).unwrap());
    assert_eq!(session.step(host).unwrap(), Step::Continue);
    let older = session.capture_state(host).unwrap();
    assert_eq!(session.step(host).unwrap(), Step::Continue);
    ram.autosave(|bytes| session.read_save_ram(host, bytes))
        .unwrap();
    rtc.autosave(|bytes| session.read_rtc(host, bytes)).unwrap();
    session.restore_state(host, &older).unwrap();
    assert_eq!(session.capture_state(host).unwrap(), older);
    let mut live_ram = [0; 4];
    let mut live_rtc = [0; 2];
    session.read_save_ram(host, &mut live_ram).unwrap();
    session.read_rtc(host, &mut live_rtc).unwrap();
    let expected = match scenario {
        "state-context" => (2, 44),
        "state-context-rollback" => (1, 44),
        "state-context-rtc-rollback" => (2, 43),
        _ => unreachable!(),
    };
    assert_eq!((live_ram[0], live_rtc[0]), expected);
    assert_eq!(fs::read(ram.path()).unwrap()[0], 2);
    assert_eq!(fs::read(rtc.path()).unwrap()[0], 44);
    // An ordinary checkpoint will publish any rollback as a legitimate change.
    ram.autosave(|bytes| session.read_save_ram(host, bytes))
        .unwrap();
    rtc.autosave(|bytes| session.read_rtc(host, bytes)).unwrap();
    assert_eq!(
        (fs::read(ram.path()).unwrap(), fs::read(rtc.path()).unwrap()),
        (live_ram.to_vec(), live_rtc.to_vec())
    );
}
