use super::*;
use crate::config::CorePath;
use settings::{Edit, Field, Settings};
use std::env::{
    self,
    consts::{DLL_PREFIX, DLL_SUFFIX},
};
use std::process;
use std::time::{Duration, Instant};

fn run_checked(command: &mut process::Command, name: &str, timeout: Duration) {
    let mut child = command.spawn().unwrap();
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "{name}: {status}");
            return;
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{name} exceeded {timeout:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

// Each diagnostic needs its own library lifetime and environment. Only the
// workspace's synthetic test core is built, in a disposable target directory.
#[test]
fn paused_session_recovery() {
    const CHILD: &str = "RETROFLUX_TEST_MENU_CHILD";
    if let Ok(scenario) = env::var(CHILD) {
        return exercise(&scenario).unwrap();
    }
    let build = tempfile::tempdir().unwrap();
    run_checked(
        process::Command::new(env!("CARGO"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "build",
                "--locked",
                "--offline",
                "-p",
                "retroflux-test-core",
                "--target-dir",
            ])
            .arg(build.path()),
        "build test core",
        Duration::from_secs(180),
    );
    for scenario in [
        "options-v2",
        "save-resize",
        "state-reject-restore",
        "descriptor-pads",
    ] {
        let root = tempfile::tempdir().unwrap();
        std::fs::copy(
            build
                .path()
                .join(format!("debug/{DLL_PREFIX}retroflux_test_core{DLL_SUFFIX}")),
            root.path().join(format!("diagnostic{DLL_SUFFIX}")),
        )
        .unwrap();
        run_checked(
            process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "windowed::transport::tests::recovery::paused_session_recovery",
                ])
                .current_dir(root.path())
                .env(CHILD, scenario)
                .env("RETROFLUX_SCENARIO", scenario)
                .env("RETROFLUX_TRACE", "events"),
            scenario,
            Duration::from_secs(30),
        );
        let events = std::fs::read_to_string(root.path().join("events")).unwrap();
        assert!(events.lines().any(|event| event == "reset"));
    }
}

fn exercise(scenario: &str) -> AppResult<()> {
    let mut args = crate::config::test_config(&["--game-menu", "--mute", "--no-gamepads"]);
    args.core = CorePath::Single(std::path::absolute(format!("diagnostic{DLL_SUFFIX}"))?);
    let game = scenario == "save-resize";
    if scenario == "options-v2" {
        // Restore should honor this explicit launch value over the advertised default.
        args.options
            .insert("diagnostic_mode".into(), "first".into());
    }
    if game {
        std::fs::write("game.diag", b"test")?;
        args.content = Some("game.diag".into());
    }
    let (mut playback, _, _) = Playback::new(&args);
    let (mut session, prefs) = crate::options::start(&mut playback.host(), &args)?;
    if scenario == "descriptor-pads" {
        assert_eq!(session.performance_level(), Some(2));
        assert_eq!(session.supports_achievements(), Some(false));
        // Manual steps bypass the device without changing the negotiated output rate.
        let (output, _callback) = retroflux_audio::Output::simulated(48000.0, 32000, 32)?;
        playback.prepared = Some(crate::sound::Prepared::ready(output));
        // This fixture keeps its frame-time callback registered across resets.
        let (control, pacing) = command_loop();
        let mut first = true;
        playback.play(&mut session, &args, Some(5), pacing, || {
            if first {
                first = false;
                control.set_paused(true);
                control.set_paused(false);
                // Restart the three-frame fixture before it requests shutdown.
                control.command(Command::Reset);
                control.advance();
                control.advance();
                control.set_paused(false);
            }
        })?;
        session.close(&mut playback.host())?;
        let events = std::fs::read_to_string("events")?;
        let deltas: Vec<_> = events
            .lines()
            .filter_map(|event| event.strip_prefix("frame-time usec="))
            .collect();
        assert_eq!(deltas, ["16666"; 5]);
        let targets: Vec<_> = events
            .lines()
            .filter(|line| line.starts_with("throttle "))
            .collect();
        let normal = "throttle mode=0 rate=60 phase=0 output=true target=32000";
        let manual = "throttle mode=1 rate=0 phase=0 output=true target=32000";
        assert_eq!(targets, [normal, normal, manual, manual, normal]);
        return Ok(());
    }
    let mut transport = Transport::default();
    let directory = &args.directories.save;
    let mut send = |action, paused| {
        transport.execute(
            action,
            &mut playback,
            &mut session,
            directory,
            false,
            paused,
        )
    };
    assert_eq!(
        send(Command::ChangeDisc(1), false)?,
        "Pause to change discs"
    );
    assert_eq!(
        send(Command::ChangeDisc(1), true)?,
        "Disc change failed: switching unavailable"
    );
    assert_eq!(send(Command::Reset, true)?, "Reset");
    if scenario == "state-reject-restore" {
        assert_eq!(send(Command::Load, true)?, "Load failed slot 0");
        assert_eq!(send(Command::Save, true)?, "Saved state 0");
        let err = send(Command::Load, true).unwrap_err();
        assert!(matches!(
            err.downcast_ref::<CoreError>(),
            Some(CoreError::SaveState(_))
        ));
        assert!(!transport.loaded);
    } else {
        assert_eq!(send(Command::Preview, true)?, "States unavailable");
        assert!(matches!(
            transport.slot.preview,
            preview::Preview::Unavailable
        ));
        let settings = Settings::new(prefs.menu.unwrap(), &args, &playback.input);
        edit_options(settings, &mut session, &mut playback.host(), game)?;
        // Restoring session defaults must not undo the earlier explicit save.
        let CorePath::Single(path) = &args.core else {
            unreachable!()
        };
        args.options.clear();
        let file = retroflux_runtime::OptionFile::open(directory, path)?;
        let (saved, choices) = crate::options::Preferences::load(file, &args)?;
        assert_eq!(choices["diagnostic_mode"], "second");
        assert_eq!(saved.menu.unwrap().frontend["fast"], "8");
    }
    session.close(&mut playback.host())?;
    Ok(())
}

fn edit_options(
    mut settings: Settings,
    session: &mut LibretroSession,
    host: &mut Host<'_>,
    game: bool,
) -> AppResult<()> {
    let before = settings.snapshot(session)?;
    assert_eq!(before.game, game);
    assert_eq!(before.options[0].value, "first");
    if !game {
        assert_eq!(before.categories[0].key, "video");
        assert_eq!(before.options[0].default, "second");
    }
    let change = |value: &str| Edit::Set(Field::Core("diagnostic_mode".into()), value.into());
    let other = "second";
    settings.edit(change(other), session, host)?;
    let err = settings.edit(change("invalid"), session, host).unwrap_err();
    assert!(matches!(
        err.downcast_ref::<CoreError>(),
        Some(CoreError::Option { .. })
    ));
    settings.edit(Edit::Set(Field::Fast, "8".into()), session, host)?;
    let changed = settings.snapshot(session)?;
    assert_eq!(changed.options[0].value, other);
    assert_eq!(changed.front.fast, 8);
    assert_eq!(
        settings.edit(Edit::Save { game }, session, host)?,
        if game {
            "Saved for game"
        } else {
            "Saved for system"
        }
    );
    settings.disable_effect();
    assert_eq!(
        settings.edit(Edit::Restore, session, host)?,
        "Defaults restored for this session"
    );
    let restored = settings.snapshot(session)?;
    assert_eq!(restored.options[0].value, before.options[0].value);
    assert_eq!(restored.front.fast, before.front.fast);
    assert_eq!(restored.front.video.scanlines, None);
    assert_eq!(changed.front.video.scanlines, Some(false));
    Ok(())
}
