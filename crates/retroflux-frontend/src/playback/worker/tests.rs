use super::transport::{SpeedKeys, mute};
use super::*;
use retroflux_input::Button;
use retroflux_libretro::FastForwardOverride;

#[test]
fn controller_samples_keep_ports_separate_and_clear_together_on_suspend() {
    let playback = Playback {
        controls: Arc::default(),
        worker: None,
    };
    let mut pads = [Pad::default(); PLAYERS];
    pads[1].buttons[Button::A as usize] = true;
    playback.send(Command::Resume);
    playback.send(Command::Pads(pads));
    assert_eq!(playback.controls.state.lock().unwrap().pads, pads);
    playback.send(Command::Suspend);
    playback.send(Command::Pads(pads));
    assert_eq!(
        playback.controls.state.lock().unwrap().pads,
        [Pad::default(); PLAYERS]
    );
}

#[test]
fn quit_dequeues_save_then_stop_instead_of_pending_resume() {
    let playback = Playback {
        controls: Arc::default(),
        worker: None,
    };
    playback.send(Command::Resume);
    playback.command(Action::Save);
    playback.command(Action::Quit);
    assert!(matches!(
        playback.controls.next(None),
        Event::Action(Action::Save)
    ));
    assert!(matches!(
        playback.controls.next(None),
        Event::Control(Command::Stop)
    ));
}

#[test]
fn video_only_resume_primes_the_converter_without_overriding_audio_rates() {
    let mut mode = AvInfo {
        geometry: retroflux_core::Geometry {
            width: 16,
            height: 8,
            aspect_ratio: None,
        },
        frames_per_second: 60.0,
        sample_rate_hz: 0.0,
    };
    assert_eq!(initial_audio_rate(mode), 48_000.0);
    mode.sample_rate_hz = 32_768.0;
    assert_eq!(initial_audio_rate(mode), 32_768.0);
}

#[test]
fn core_inhibition_reports_a_held_press_but_release_always_clears_it() {
    let inhibited = Some(FastForwardOverride {
        ratio: 0.0,
        fast_forward: false,
        notification: false,
        inhibit_toggle: true,
    });
    let mut keys = SpeedKeys::default();
    for action in [Action::ToggleFast, Action::HoldFast(true)] {
        assert_eq!(
            keys.command(action, false, inhibited),
            "Speed controlled by core"
        );
        assert_eq!(keys.ratio(inhibited, 4), None);
    }
    assert_eq!(keys.ratio(None, 4), Some(4.0));
    assert_eq!(keys.command(Action::HoldFast(false), false, inhibited), "");
    assert_eq!(keys.ratio(None, 4), None);
    assert_eq!(
        keys.command(Action::HoldFast(true), true, inhibited),
        "Paused"
    );
    assert_eq!(keys.ratio(None, 4), Some(4.0));
    keys.command(Action::ToggleFast, false, None);
    keys.command(Action::HoldFast(false), false, None);
    assert_eq!(keys.ratio(None, 4), Some(4.0));
}

#[test]
fn core_can_request_the_frontend_ratio_or_unlimited_speed() {
    let keys = SpeedKeys::default();
    let mut request = FastForwardOverride {
        ratio: -1.0,
        fast_forward: true,
        notification: false,
        inhibit_toggle: true,
    };
    assert_eq!(keys.ratio(Some(request), 4), Some(4.0));
    request.ratio = 0.0;
    assert_eq!(keys.ratio(Some(request), 4), Some(0.0));
    request.ratio = 3.0;
    assert_eq!(keys.ratio(Some(request), 4), Some(3.0));
}

#[test]
fn mute_without_an_output_leaves_the_preference_alone() {
    let mut sound = Some(true);
    assert_eq!(mute(&mut sound, false), "Audio disabled");
    assert_eq!(sound, Some(true));
    assert_eq!(mute(&mut sound, true), "Muted");
    assert_eq!(sound, Some(false));
    assert_eq!(mute(&mut sound, true), "Unmuted");
    assert_eq!(sound, Some(true));
}

#[test]
fn desktop_reads_library_defaults_and_game_menu_from_the_save_root() {
    use retroflux_runtime::OptionFile;
    let root = tempfile::tempdir().unwrap();
    let library = root.path().join("core.so");
    let game = root.path().join("game.pulse");
    std::fs::write(&library, []).unwrap();
    let saves = root.path().join("Saves");
    std::fs::create_dir(&saves).unwrap();
    let file = OptionFile::open(&saves, &library).unwrap();
    let defaults: std::collections::BTreeMap<String, String> =
        [("stride".into(), "2".into())].into();
    let mut menu = crate::settings::MenuPreferences::open(
        file.open_menu().unwrap(),
        Some(&game),
        defaults.clone(),
    )
    .unwrap();
    file.commit(&defaults).unwrap();
    menu.save(
        true,
        &[
            ("fast".into(), "4".into()),
            ("scanlines".into(), "true".into()),
        ]
        .into(),
        &defaults,
    )
    .unwrap();
    let settings = settings::Settings::open("Pulse", &game, &saves, Some(&library), false).unwrap();
    assert_eq!(settings.core["stride"], "2");
    assert_eq!(settings.front.fast, 4);
    assert_eq!(settings.front.video.scanlines, Some(true));
    let preset = settings::Settings::open("Pulse", &game, &saves, Some(&library), true).unwrap();
    assert_eq!(preset.front.fast, 4);
    assert_eq!(preset.front.video.scanlines, None);
    let other = root.path().join("other.pulse");
    let settings =
        settings::Settings::open("Pulse", &other, &saves, Some(&library), false).unwrap();
    assert_eq!(settings.front.fast, 0);
}

#[test]
fn paused_fast_forward_ignores_toggles_but_accepts_releases() {
    for toggled in [false, true] {
        let mut keys = SpeedKeys::default();
        if toggled {
            keys.command(Action::ToggleFast, false, None);
        }
        keys.command(Action::HoldFast(true), false, None);
        assert_eq!(keys.command(Action::ToggleFast, true, None), "Paused");
        assert_eq!(keys.command(Action::HoldFast(false), true, None), "");
        assert_eq!(keys.ratio(None, 4), toggled.then_some(4.0));
    }
}
