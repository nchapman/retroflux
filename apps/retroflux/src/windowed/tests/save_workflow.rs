//! Run the window worker in fresh processes without a display or input devices.
use super::*;
use retroflux_runtime::{PUBLISH_PROBE, PublishStage};
use std::{env, fs, io, process};

#[path = "../../../tests/fixtures/battery.rs"]
mod battery;

const PHASE: &str = "RETROFLUX_TEST_SAVE_PHASE";
const LOST_EXIT: i32 = 75;
const INTERRUPTED: i32 = 76;

#[test]
fn autosave_and_resume() {
    if let Ok(phase) = env::var(PHASE) {
        return worker(&phase).unwrap();
    }
    let build = tempfile::tempdir().unwrap();
    let guest = battery::build_guest(build.path());
    for (fault, code, resumed) in [
        ("lost-exit", LOST_EXIT, "0 4 6"),
        ("reject-ram", 0, "0 2 6"),
        ("interrupt-ram", INTERRUPTED, "0 2 3"),
        ("interrupt-rtc", INTERRUPTED, "0 4 3"),
        ("after-rtc", 0, "0 4 6"),
    ] {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("game.diag"), b"test").unwrap();
        let run = |phase: &str, code, expected| {
            let output = process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "windowed::tests::save_workflow::autosave_and_resume",
                    "--nocapture",
                ])
                .current_dir(root.path())
                .env(PHASE, phase)
                .env("RETROFLUX_TEST_SAVE_GUEST", &guest)
                .output()
                .unwrap();
            battery::check(&format!("{fault}/{phase}"), output, code, expected);
        };
        run("seed", 0, "0 0 0");
        run(fault, code, "0 2 3");
        run("resume", 0, resumed);
    }
}

fn worker(phase: &str) -> AppResult<()> {
    let guest = env::var_os("RETROFLUX_TEST_SAVE_GUEST").unwrap();
    let headless = matches!(phase, "seed" | "resume");
    let flags: &[&str] = if headless {
        &["--headless", "--frames", "1"]
    } else {
        &[
            "--mute",
            "--no-gamepads",
            "--autosave-interval",
            "1",
            "--frames",
            "2",
        ]
    };
    let matches = crate::cli().try_get_matches_from(
        ["retroflux", "run", "--core"]
            .map(Into::into)
            .into_iter()
            .chain([guest])
            .chain(["game.diag", "--save-dir", "saves"].map(Into::into))
            .chain(flags.iter().map(Into::into)),
    )?;
    let args = matches.subcommand_matches("run").unwrap();
    let path = args.get_one::<std::path::PathBuf>("core").unwrap();
    if headless {
        return crate::profiles::run(path, args);
    }
    let dir = |name| args.get_one::<std::path::PathBuf>(name).unwrap().clone();
    let dirs = Directories {
        system: dir("system-dir"),
        save: dir("save-dir"),
    };
    let (mut playback, _frames, _keys) = Playback::new(args);
    let (mut session, _prefs) = options::start(
        options::CorePath::Single(path),
        &mut playback.host(),
        Some(&dir("content")),
        dirs,
        args,
    )?;
    let (mut saves, _, budget) = crate::prepare_playback(
        &mut session,
        &mut playback.host(),
        args,
        args.get_one::<usize>("frames").copied(),
    )?;
    // Make the first non-final step due, independent of OS scheduling.
    assert_eq!(saves.autosave_interval(), Some(Duration::from_secs(1)));
    saves.autosave_interval = Some(Duration::ZERO);
    playback.saves = Some(saves);
    PUBLISH_PROBE.set(|path, stage| {
        let extension = path.extension().and_then(|s| s.to_str());
        match (env::var(PHASE).unwrap().as_str(), extension, stage) {
            ("interrupt-ram", Some("srm"), PublishStage::Staged)
            | ("interrupt-rtc", Some("rtc"), PublishStage::Staged) => process::exit(INTERRUPTED),
            ("reject-ram", Some("srm"), PublishStage::Staged)
            | ("after-rtc", Some("rtc"), PublishStage::Replaced) => {
                Err(io::Error::other("simulated storage failure"))
            }
            _ => Ok(()),
        }
    });
    let (_control, pacing) = command_loop();
    playback.play(&mut session, args, budget, pacing, || {})?;
    if phase == "lost-exit" {
        assert_eq!(playback.report.steps, 2);
        // The second step must not reach disk through a clean exit capture.
        process::exit(LOST_EXIT);
    }
    assert_eq!(playback.report.steps, 1);
    session.close(&mut playback.host())?;
    let err = finish_window(Ok(()), Ok(playback.report), 0)
        .unwrap_err()
        .to_string();
    let region = if phase == "reject-ram" { "RAM" } else { "RTC" };
    assert!(
        err.contains(&format!("autosaving {region}:")) && err.contains("simulated storage failure")
    );
    assert_eq!(
        err.contains("file replaced but directory sync failed"),
        phase == "after-rtc"
    );
    Ok(())
}
