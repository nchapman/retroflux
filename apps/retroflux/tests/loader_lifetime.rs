//! The inspection test owns the single core slot. Run session tests in child processes.

mod fixtures;
#[path = "../../../tests/support/mod.rs"]
mod support;

use fixtures::fixture;

#[test]
fn dropping_the_handle_does_not_allow_in_process_replacement() {
    use retroflux_libretro::{CoreError, LibretroCore};

    let path = fixture("LIFETIME");
    // SAFETY: This test builds the fixture from our C source against the pinned header.
    #[allow(unsafe_code)]
    let open = || unsafe { LibretroCore::open(&path) };
    let snapshot = {
        let core = open().unwrap();
        assert!(matches!(open(), Err(CoreError::AlreadyLoaded)));
        let first = core.system_info().unwrap();
        assert_eq!(core.system_info().unwrap(), first);
        first
    };
    assert_eq!(snapshot.name, "Fixture");
    assert!(matches!(open(), Err(CoreError::AlreadyLoaded)));
    #[allow(unsafe_code)]
    // SAFETY: The trusted inspection fixture supports repeated metadata queries.
    let reusable = unsafe { LibretroCore::open_reusable(&path) };
    assert!(matches!(reusable, Err(CoreError::AlreadyLoaded)));
}

#[test]
fn shutdown_allows_final_reads_until_a_transfer_fails() {
    use retroflux_core::{Host, Rtc, SaveRam, SaveState, Session, Step};
    use retroflux_libretro::{CoreError, Directories, LibretroCore, MemoryRegion};
    use std::env;
    use std::process::Command;

    // Leave this binary's core slot to the inspection test.
    const CHILD: &str = "RETROFLUX_LIFETIME_CHILD";
    if env::var_os(CHILD).is_none() {
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "shutdown_allows_final_reads_until_a_transfer_fails",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("RETROFLUX_SCENARIO", "save-rtc-shutdown")
            .env_remove("RETROFLUX_TRACE")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    }
    let library = support::build_core("retroflux-test-core");
    let dir = support::TestDir::new("loader");
    let content = dir.0.join("game.gb");
    std::fs::write(&content, b"game").unwrap();
    let directories = Directories {
        system: dir.0.join("system"),
        save: dir.0.join("save"),
    };
    let mut host = Host {
        video: &mut retroflux_test_host::FrameRecorder::default(),
        audio: &mut retroflux_test_host::AudioRecorder::default(),
        input: &mut retroflux_test_host::ScriptedInput::default(),
        av: &mut retroflux_test_host::AvHistory::default(),
    };
    #[allow(unsafe_code)]
    // SAFETY: we just built the trusted diagnostic core in this isolated process.
    let core = unsafe { LibretroCore::open(library) }.unwrap();
    let mut session = core.start(&mut host, Some(&content), directories).unwrap();
    assert!(!session.supports_states(&mut host).unwrap());
    assert!(matches!(
        session.set_option("missing", "x"),
        Err(CoreError::Option { .. })
    ));
    assert!(matches!(
        session.set_controller(&mut host, 0, 1),
        Err(CoreError::Controller { .. })
    ));
    assert_eq!(session.step(&mut host).unwrap(), Step::Shutdown);

    // Ended takes precedence over validation, and rejected writes must not
    // change the final snapshots or prevent subsequent reads.
    assert!(matches!(
        session.set_option("missing", "x"),
        Err(CoreError::Ended)
    ));
    assert!(matches!(
        session.set_controller(&mut host, 0, 1),
        Err(CoreError::Ended)
    ));
    assert!(matches!(
        session.restore_save_ram(&mut host, &[0; 4]),
        Err(CoreError::Ended)
    ));
    assert!(matches!(
        session.restore_rtc(&mut host, &[0; 2]),
        Err(CoreError::Ended)
    ));
    assert_eq!(
        session
            .read_memory(&mut host, MemoryRegion::SaveRam)
            .unwrap(),
        [1, 11, 21, 0]
    );
    let mut rtc = [0; 2];
    session.read_rtc(&mut host, &mut rtc).unwrap();
    assert_eq!(rtc, [43, 255]);
    assert!(matches!(session.reset(&mut host), Err(CoreError::Ended)));

    let mut short = [0xaa; 3];
    assert!(matches!(
        session.read_save_ram(&mut host, &mut short),
        Err(CoreError::SaveRam(_))
    ));
    assert_eq!(short, [0xaa; 3]);
    assert!(matches!(
        session.read_rtc(&mut host, &mut rtc),
        Err(CoreError::Ended)
    ));
    assert!(matches!(
        session.capture_state(&mut host),
        Err(CoreError::Ended)
    ));
    session.close(&mut host).unwrap();
}
