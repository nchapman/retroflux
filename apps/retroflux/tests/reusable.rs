//! This binary owns the process-wide reusable loader slot.

#[path = "../../../tests/support/mod.rs"]
mod support;

use std::path::Path;

use retroflux_core::{Host, SaveRam, SaveState, Session, Step};
use retroflux_libretro::{CoreError, Directories, LibretroCore};

fn open(path: &Path) -> Result<LibretroCore, CoreError> {
    #[allow(unsafe_code)]
    // SAFETY: Only the workspace Pulse and synchronous diagnostic fixtures are
    // used here. Each owner thread finishes teardown before the next session.
    unsafe {
        LibretroCore::open_reusable(path)
    }
}

#[test]
fn switch_cores_and_restart_after_rejection_shutdown_and_drop() {
    let dir = support::TestDir::new("reuse");
    let trace = dir.0.join("trace");
    // Pin the diagnostic scenario and capture actual lifecycle calls without
    // mutating this test runner's environment.
    if std::env::var_os("RETROFLUX_REUSE_CHILD").is_none() {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .env("RETROFLUX_REUSE_CHILD", "1")
            .env("RETROFLUX_SCENARIO", "observe-memory")
            .env("RETROFLUX_TRACE", &trace)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let events = std::fs::read_to_string(trace).unwrap();
        let lifetime: Vec<_> = events
            .lines()
            .filter(|line| matches!(*line, "init" | "load" | "unload" | "deinit"))
            .collect();
        assert_eq!(lifetime, ["init", "load", "unload", "deinit"].repeat(8));
        return;
    }

    let pulse = support::build_core("retroflux-pulse-libretro");
    let diagnostic = support::build_core("retroflux-test-core");
    let root = &dir.0;
    let invalid = root.join("invalid-library");
    std::fs::write(&invalid, b"not a library").unwrap();
    assert!(matches!(open(&invalid), Err(CoreError::Load(_))));

    let run = |turn: u8| {
        let mut host = Host {
            video: &mut retroflux_test_host::FrameRecorder::default(),
            audio: &mut retroflux_test_host::AudioRecorder::default(),
            input: &mut retroflux_test_host::ScriptedInput::default(),
            av: &mut retroflux_test_host::AvHistory::default(),
        };
        let dirs = || Directories {
            system: root.join("system"),
            save: root.join("save"),
        };
        let content = root.join("test.pulse");
        std::fs::write(&content, [255]).unwrap();
        assert!(matches!(
            open(&pulse)
                .unwrap()
                .start(&mut host, Some(&content), dirs()),
            Err(CoreError::LoadRejected)
        ));
        std::fs::write(&content, [turn]).unwrap();
        let mut session = open(&pulse)
            .unwrap()
            .start(&mut host, Some(&content), dirs())
            .unwrap();
        assert!(matches!(open(&diagnostic), Err(CoreError::AlreadyLoaded)));
        assert_eq!(session.step(&mut host).unwrap(), Step::Continue);
        assert_eq!(session.capture_state(&mut host).unwrap(), [turn + 1]);
        let mut ram = [0];
        session.read_save_ram(&mut host, &mut ram).unwrap();
        assert_eq!(ram, [1]);
        session.close(&mut host).unwrap();

        let mut session = open(&diagnostic)
            .unwrap()
            .start(&mut host, Some(&content), dirs())
            .unwrap();
        for expected in [Step::Continue, Step::Continue, Step::Shutdown] {
            assert_eq!(session.step(&mut host).unwrap(), expected);
        }
        // Alternate explicit close with the Drop fallback.
        if turn.is_multiple_of(2) {
            session.close(&mut host).unwrap();
        }
    };
    for turn in 0..8 {
        std::thread::scope(|scope| scope.spawn(|| run(turn)).join().unwrap());
    }
    #[allow(unsafe_code)]
    // SAFETY: same trusted Pulse build. Single-use mode cannot mix with reuse.
    let single = unsafe { LibretroCore::open(&pulse) };
    assert!(matches!(single, Err(CoreError::AlreadyLoaded)));

    // A panicking owner must not silently re-enable a potentially dirty plugin
    // or report an ordinary overlapping session.
    assert!(
        std::panic::catch_unwind(|| {
            let _core = open(&pulse).unwrap();
            panic!("owner failed");
        })
        .is_err()
    );
    assert!(matches!(open(&pulse), Err(CoreError::LoaderPoisoned)));
}
