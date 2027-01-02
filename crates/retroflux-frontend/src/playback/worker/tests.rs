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

#[cfg(all(target_os = "linux", feature = "gpu"))]
fn native_playback() -> Playback {
    Playback {
        controls: Arc::new(Controls {
            native: Some(native::Changes::default()),
            ..Controls::default()
        }),
        worker: None,
    }
}

#[cfg(all(target_os = "linux", feature = "gpu"))]
#[test]
fn continuous_redraws_and_due_game_frames_both_make_progress() {
    let playback = native_playback();
    playback.send(Command::Resume);
    assert!(matches!(
        playback.controls.next(None),
        Event::Control(Command::Resume)
    ));
    let due = Some(Instant::now());
    for frame in 0..16 {
        playback.redraw_native();
        assert!(matches!(playback.controls.next(due), Event::Redraw));
        // Another animation update arrives while the worker is presenting.
        playback.redraw_native();
        let mut pads = [Pad::default(); PLAYERS];
        pads[0].buttons[Button::A as usize] = frame % 2 == 0;
        playback.send(Command::Pads(pads));
        assert!(
            matches!(playback.controls.next(due), Event::Control(Command::Pads(p)) if p == pads)
        );
    }
    // The last update must survive even if the animation stops here.
    assert!(matches!(playback.controls.next(due), Event::Redraw));
}

#[cfg(all(target_os = "linux", feature = "gpu"))]
#[test]
fn redraws_never_force_an_early_or_paused_step() {
    let playback = native_playback();
    let later = Instant::now() + std::time::Duration::from_secs(60);
    for deadline in [None, Some(later)] {
        for _ in 0..2 {
            playback.redraw_native();
            assert!(matches!(playback.controls.next(deadline), Event::Redraw));
        }
    }
}

#[cfg(all(target_os = "linux", feature = "gpu"))]
#[test]
fn due_step_never_overtakes_controls_behind_a_redraw() {
    let playback = native_playback();
    let due = Some(Instant::now());
    playback.redraw_native();
    assert!(matches!(playback.controls.next(due), Event::Redraw));
    playback.redraw_native();
    playback.send(Command::Pause);
    playback.command(Action::Save);
    playback.send(Command::Stop);
    assert!(matches!(playback.controls.next(due), Event::Redraw));
    assert!(matches!(
        playback.controls.next(due),
        Event::Control(Command::Pause)
    ));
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
fn desktop_layers_menu_choices_over_defaults_saved_by_the_cli() {
    use retroflux_runtime::OptionFile;
    let root = tempfile::tempdir().unwrap();
    let library = root.path().join("core.so");
    let game = root.path().join("game.pulse");
    std::fs::write(&library, []).unwrap();
    let folders = retroflux_runtime::SaveFolders::within(root.path());
    std::fs::create_dir(&folders.saves).unwrap();
    std::fs::create_dir_all(folders.settings()).unwrap();
    let file = OptionFile::open(&folders.saves, &library).unwrap();
    let menu = OptionFile::open(&folders.settings(), &library).unwrap();
    let defaults: std::collections::BTreeMap<String, String> =
        [("stride".into(), "2".into())].into();
    let mut menu = crate::settings::MenuPreferences::open(
        menu.open_menu().unwrap(),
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
    let settings = settings::Settings::open("Pulse", &game, &folders, Some(&library)).unwrap();
    assert_eq!(settings.core["stride"], "2");
    assert_eq!(settings.front.fast, 4);
    // Old menu files can contain the retired prototype alongside live settings.
    assert!(
        !settings
            .front
            .fields()
            .iter()
            .any(|(key, _, _)| key == "scanlines")
    );
    let other = root.path().join("other.pulse");
    let settings = settings::Settings::open("Pulse", &other, &folders, Some(&library)).unwrap();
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

#[test]
fn packed_preference_only_applies_to_rgb565_even_during_worker_startup() {
    use retroflux_core::{Geometry, PixelFormat, VideoFrame, VideoSink};
    use retroflux_video::SoftwareImage;

    for (format, data, expected) in [
        (
            PixelFormat::Rgb565,
            0xf800u16.to_ne_bytes().to_vec(),
            [255, 0, 0, 255],
        ),
        (
            PixelFormat::Xrgb1555,
            0x03e0u16.to_ne_bytes().to_vec(),
            [0, 255, 0, 255],
        ),
        (
            PixelFormat::Xrgb8888,
            0x123456u32.to_ne_bytes().to_vec(),
            [18, 52, 86, 255],
        ),
    ] {
        let (worker, mut frames) = Playback::worker(
            true,
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            None,
            || {},
            move |mut player, _| {
                let video = player.video_sink_mut();
                video.submit_frame(VideoFrame {
                    data: &data,
                    width: 1,
                    height: 1,
                    pitch: data.len(),
                    format,
                });
                video.publish(Geometry {
                    width: 1,
                    height: 1,
                    aspect_ratio: None,
                })?;
                let ((_, _, rgba), _) = video.snapshot().unwrap();
                assert_eq!(rgba, expected);
                Ok(())
            },
        )
        .unwrap();
        worker.join().unwrap();
        let (video, _) = frames.latest().unwrap();
        let (_, _, image) = video.take_image_if_needed(false).unwrap().unwrap();
        match format {
            PixelFormat::Rgb565 => {
                assert_eq!(image, SoftwareImage::Rgb565(&[0xf800u16.to_ne_bytes()]))
            }
            _ => assert_eq!(image, SoftwareImage::Rgba(&[expected])),
        }
    }
}

#[test]
fn checkpoint_follows_suspend_and_replies_before_waking_even_on_warning() {
    let playback = Playback {
        controls: Arc::default(),
        worker: None,
    };
    playback.controls.state.lock().unwrap().started = true;
    playback.send(Command::Suspend);
    let received = playback.checkpoint(Checkpoint::Sleep);
    assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Empty));
    assert!(matches!(
        playback.controls.next(None),
        Event::Control(Command::Suspend)
    ));
    let Event::Checkpoint(kind, reply) = playback.controls.next(None) else {
        panic!()
    };
    let worker = Worker {
        controls: &playback.controls,
        wake: &|| assert_eq!(received.try_recv().unwrap(), Err("RAM save failed".into())),
    };
    worker
        .checkpoint(kind, reply, State::Paused, false, None, |_| {
            assert!(playback.controls.state.try_lock().is_ok());
            assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Empty));
            Ok("RAM save failed".into())
        })
        .unwrap();
    assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn checkpoint_requires_pause_and_closed_stream_and_quit_vetoes_in_flight_success() {
    let controls = Controls::default();
    let worker = Worker {
        controls: &controls,
        wake: &|| {},
    };
    for (state, stream_open) in [(State::Playing, false), (State::Paused, true)] {
        let (reply, received) = mpsc::channel();
        worker
            .checkpoint(
                Checkpoint::Sleep,
                reply,
                state,
                stream_open,
                None,
                |_| unreachable!(),
            )
            .unwrap();
        assert!(received.try_recv().unwrap().is_err());
    }
    for stopping in [false, true] {
        let (reply, received) = mpsc::channel();
        worker
            .checkpoint(Checkpoint::Sleep, reply, State::Paused, false, None, |_| {
                controls.state.lock().unwrap().stop = stopping;
                Ok(String::new())
            })
            .unwrap();
        assert_eq!(received.try_recv().unwrap().is_err(), stopping);
    }
}

#[test]
fn warm_barrier_accepts_open_audio_but_never_retries_a_pause_warning() {
    let controls = Controls::default();
    let worker = Worker {
        controls: &controls,
        wake: &|| {},
    };
    for (warm, disk, warning, success) in [
        (true, false, "", true),
        (true, true, "", true),
        (true, false, "RTC save failed", false),
        (true, true, "RTC save failed", false),
        (false, true, "", false),
    ] {
        let ready = Arc::default();
        let kind = if warm {
            Checkpoint::Warm {
                ready: Arc::clone(&ready),
                entered_pause: true,
                disk,
            }
        } else {
            Checkpoint::Deep {
                ready: Arc::clone(&ready),
                disk,
            }
        };
        let (reply, received) = mpsc::channel();
        let mut serialized = false;
        worker
            .checkpoint(
                kind,
                reply,
                State::Paused,
                true,
                Some(warning.into()),
                |battery| {
                    assert!(!battery);
                    serialized = true;
                    Ok(String::new())
                },
            )
            .unwrap();
        assert_eq!(received.try_recv().unwrap().is_ok(), success);
        assert_eq!(ready.load(Ordering::Acquire), success);
        assert_eq!(serialized, disk && success);
        assert!(!controls.resume_saved.load(Ordering::Acquire));
    }
}

#[test]
fn startup_worker_failure_and_quit_cannot_leave_a_checkpoint_waiting() {
    let playback = Playback {
        controls: Arc::default(),
        worker: None,
    };
    assert!(
        playback
            .checkpoint(Checkpoint::Sleep)
            .try_recv()
            .unwrap()
            .is_err()
    );
    playback.controls.state.lock().unwrap().started = true;
    let received = playback.checkpoint(Checkpoint::Sleep);
    drop(OnExit(Worker {
        controls: &playback.controls,
        wake: &|| assert!(received.try_recv().unwrap().is_err()),
    }));
    assert!(
        playback
            .checkpoint(Checkpoint::Sleep)
            .try_recv()
            .unwrap()
            .is_err()
    );
    let quitting = Playback {
        controls: Arc::default(),
        worker: None,
    };
    quitting.controls.state.lock().unwrap().started = true;
    quitting.command(Action::Quit);
    assert!(
        quitting
            .checkpoint(Checkpoint::Sleep)
            .try_recv()
            .unwrap()
            .is_err()
    );
}

#[test]
fn suspend_capture_is_not_retried_but_a_menu_checkpoint_reads_the_core() {
    let controls = Controls::default();
    let worker = Worker {
        controls: &controls,
        wake: &|| {},
    };
    for warning in ["", "RTC save failed"] {
        let (reply, received) = mpsc::channel();
        worker
            .checkpoint(
                Checkpoint::Sleep,
                reply,
                State::Paused,
                false,
                Some(warning.into()),
                |_| unreachable!(),
            )
            .unwrap();
        assert_eq!(received.try_recv().unwrap().is_ok(), warning.is_empty());
    }
    let (reply, received) = mpsc::channel();
    let fatal = worker.checkpoint(Checkpoint::Sleep, reply, State::Paused, false, None, |_| {
        Err("Reading RAM".into())
    });
    assert_eq!(fatal, Err("Reading RAM".into()));
    assert_eq!(received.try_recv().unwrap(), fatal);
}
