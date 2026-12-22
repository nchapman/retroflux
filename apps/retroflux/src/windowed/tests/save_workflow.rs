//! Run the window worker in fresh processes without a display or input devices.
use super::*;
use retroflux_runtime::{PUBLISH_PROBE, PublishStage};
use std::{env, fs, io, process};

use crate::battery;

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
        ("connected", 0, "0 4 6"),
        ("lost-exit", LOST_EXIT, "0 4 6"),
        ("reject-ram", 0, "0 2 6"),
        ("reject-rtc", 0, "0 4 3"),
        ("after-ram", 0, "0 4 6"),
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

// Connect to the real worker without opening a window. CPU transfer means the
// placeholder device never needs to present a texture or submit a GPU command.
fn connected_worker(args: &LaunchConfig) -> AppResult<()> {
    use settings::{Edit, Field};
    let (control, pacing) = command_loop();
    control.set_paused(true);
    control.command(Command::Edit(Edit::Set(Field::Scale, "Integer".into())));
    control.command(Command::EffectUnavailable);
    control.advance();
    control.command(Command::Quit);
    let mut connected = None;
    let report = Playback::run(args, pacing, |port| {
        assert_eq!(port.game_title, "game");
        assert!(port.menu_keys.is_some());
        assert_eq!(port.video_settings.unwrap().scanlines, Some(false));
        let (device, queue) = wgpu::Device::noop(&Default::default());
        port.begin
            .send(Connection {
                gpu: (device, queue, wgpu::TextureFormat::Rgba8Unorm),
                warmup: None,
                notify: Box::new(|| {}),
                pads: None,
            })
            .unwrap();
        connected = Some(port);
        true
    })?;
    // A manual advance must reach the final save, but the queued quit must
    // stop before the two-frame budget is consumed.
    assert_eq!(report.stats.steps, 1);
    let mut port = connected.unwrap();
    let status = port.status.read();
    assert_eq!(status.message, "Scanlines unavailable");
    let front = &status.settings.as_ref().unwrap().front;
    assert_eq!(front.video.scale, retroflux_video::Scale::Integer);
    assert_eq!(front.video.scanlines, None);
    assert_eq!(front.sound, None);
    finish_window(Ok(()), Ok(report), 0)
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
    let mut config =
        crate::config::LaunchConfig::from_cli(matches.subcommand_matches("run").unwrap())?;
    if phase == "connected" {
        config.game_menu = true;
        config.transfer = VideoTransfer::Cpu;
        return connected_worker(&config);
    }
    if headless {
        return crate::run(config);
    }
    let args = &config;
    let (mut playback, _frames, _keys) = Playback::new(args);
    let (mut session, _prefs) = options::start(&mut playback.host(), args)?;
    let (mut saves, _, budget) = crate::prepare_playback(&mut session, &mut playback.host(), args)?;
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
            | ("reject-rtc", Some("rtc"), PublishStage::Staged)
            | ("after-ram", Some("srm"), PublishStage::Replaced)
            | ("after-rtc", Some("rtc"), PublishStage::Replaced) => {
                Err(io::Error::other("simulated storage failure"))
            }
            _ => Ok(()),
        }
    });
    let (_control, pacing) = command_loop();
    playback.play(&mut session, None, args, budget, pacing, || {})?;
    if phase == "lost-exit" {
        assert_eq!(playback.player.stats().steps, 2);
        // The second step must not reach disk through a clean exit capture.
        process::exit(LOST_EXIT);
    }
    assert_eq!(playback.player.stats().steps, 1);
    session.close(&mut playback.host())?;
    let err = finish_window(Ok(()), Ok(playback.report), 0)
        .unwrap_err()
        .to_string();
    let region = if phase.ends_with("-ram") {
        "RAM"
    } else {
        "RTC"
    };
    assert!(
        err.contains(&format!("autosaving {region}:")) && err.contains("simulated storage failure")
    );
    assert_eq!(
        err.contains("file replaced but directory sync failed"),
        phase.starts_with("after-")
    );
    Ok(())
}
