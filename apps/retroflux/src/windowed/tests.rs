use retroflux_core::AvSink;
use retroflux_pulse::Pulse;
use retroflux_runtime::{SaveFile, StateSlots};
use retroflux_sdk::{Content, NativeSession};

use super::*;
use crate::movie::{Recording, Replay};

#[test]
fn movie_replays_mapped_controls_even_when_live_keys_and_poll_counts_change() {
    use retroflux_core::{Button, Control, Device};
    use retroflux_input::Pad;

    #[derive(Default)]
    struct Probe {
        values: Vec<(u16, i16, i16)>,
        extra_poll: bool,
    }
    impl Session for Probe {
        type Error = &'static str;
        fn step(&mut self, host: &mut Host<'_>) -> Result<Step, Self::Error> {
            host.input.poll();
            if self.extra_poll {
                host.input.poll();
            }
            let analog = |port, index, id| {
                host.input.state(
                    port,
                    Control {
                        device: Device::Analog,
                        index,
                        id,
                    },
                )
            };
            self.values.push((
                host.input.joypad(0).0,
                analog(3, 2, Button::R3 as u32),
                analog(1, 1, 0),
            ));
            Ok(Step::Continue)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("record.rfm");
    let args = crate::cli().get_matches_from([
        "retroflux",
        "run",
        "--core",
        "unused",
        "--bind",
        "1:a=space",
    ]);
    let args = args.subcommand_matches("run").unwrap();
    let mut probe = Probe::default();
    let (mut live, _frames, _) = Playback::new(args);
    let mode = NativeSession::<Pulse>::load(Content::None)
        .unwrap()
        .av_info();
    assert!(live.clock.configure(mode));
    live.movie = Movie::Record(Box::new(Recording::create(&path, [0; 32]).unwrap()));
    let mut pads = [Pad::default(); 4];
    pads[3].buttons[Button::R3 as usize] = true;
    pads[1].sticks[1][0] = i16::MIN;
    live.input.set_pads(pads);
    live.input.key(KeyCode::Space, true);
    for _ in 0..2 {
        live.advance(&mut probe, &mut None, Some(3), Instant::now())
            .unwrap();
    }
    live.input.focus(false);
    live.advance(&mut probe, &mut None, Some(3), Instant::now())
        .unwrap();
    assert_eq!(
        probe.values,
        [(256, 32767, -32768), (256, 32767, -32768), (0, 0, 0)]
    );
    assert!(!path.exists());
    live.movie.finish(live.report.steps).unwrap();

    let (mut replay, _frames, _) = Playback::new(args);
    assert!(replay.clock.configure(mode));
    replay.movie = Movie::Play(Replay::open(&path).unwrap());
    replay.input.key(KeyCode::KeyZ, true);
    let mut target = Probe {
        extra_poll: true,
        ..Probe::default()
    };
    let budget = replay.movie.budget(None).unwrap();
    for _ in 0..budget.unwrap() {
        replay
            .advance(&mut target, &mut None, budget, Instant::now())
            .unwrap();
    }
    assert_eq!(target.values, probe.values);
}

fn slots(dir: &Path) -> StateSlots {
    StateSlots::new(dir, "Pulse", "test", Some(&[7][..])).unwrap()
}

fn capture(dir: &Path, steps: usize) -> (Report, std::path::PathBuf) {
    let args = crate::cli().get_matches_from([
        "retroflux",
        "run",
        "--core",
        "unused",
        "--mute",
        "--no-gamepads",
    ]);
    let (mut playback, _, _) = Playback::new(args.subcommand_matches("run").unwrap());
    let mut session = NativeSession::<Pulse>::load(Content::Bytes(&[7])).unwrap();
    let ram = SaveFile::open(dir, "Pulse", &[7][..], 1).unwrap();
    let path = ram.path().to_owned();
    let saves = Persistence {
        ram: Some(ram),
        rtc: None,
        target: Some((slots(dir), 0)),
    };
    for _ in 0..steps {
        session.step(&mut playback.host()).unwrap();
    }
    let pending = saves.capture(&mut session, &mut playback.host(), steps);
    (
        Report {
            steps,
            pending,
            ..Report::default()
        },
        path,
    )
}

#[test]
fn final_draw_failure_reports_the_error_but_publishes_completed_saves() {
    let dir = tempfile::tempdir().unwrap();
    let (report, ram) = capture(dir.path(), 1);
    let error = finish_window(Err("final draw failed".into()), Ok(report), 0).unwrap_err();
    assert_eq!(error.to_string(), "final draw failed");
    assert_eq!(std::fs::read(ram).unwrap(), [1]);
    assert_eq!(slots(dir.path()).load(0).unwrap(), [8]);
}

#[test]
fn a_conflicting_battery_save_and_failed_draw_report_both_errors_and_keep_the_state() {
    let dir = tempfile::tempdir().unwrap();
    let (report, ram) = capture(dir.path(), 1);
    std::fs::write(&ram, [42]).unwrap();
    let error = finish_window(Err("draw failed".into()), Ok(report), 0)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("draw failed") && error.contains("save changed"),
        "{error}"
    );
    assert_eq!(std::fs::read(ram).unwrap(), [42]);
    assert_eq!(slots(dir.path()).load(0).unwrap(), [8]);
}

#[test]
fn display_failure_before_playback_does_not_replace_the_previous_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    slots(dir.path()).save(0, &[5]).unwrap();
    let (report, _) = capture(dir.path(), 0);
    assert!(finish_window(Err("display failed".into()), Ok(report), 0).is_err());
    assert_eq!(slots(dir.path()).load(0).unwrap(), [5]);
}

#[test]
fn close_before_first_step_saves_the_requested_snapshot_but_not_battery_ram() {
    let dir = tempfile::tempdir().unwrap();
    let (report, ram) = capture(dir.path(), 0);
    finish_window(Ok(()), Ok(report), 0).unwrap();
    assert!(!ram.exists());
    assert_eq!(slots(dir.path()).load(0).unwrap(), [7]);
}

#[test]
fn manual_steps_publish_and_record_exactly_one_input_each_then_resume_on_a_fresh_clock() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("steps.rfm");
    let args = crate::cli().get_matches_from([
        "retroflux",
        "run",
        "--core",
        "unused",
        "--mute",
        "--no-gamepads",
    ]);
    let args = args.subcommand_matches("run").unwrap();
    let (mut playback, _frames, mut keys) = Playback::new(args);
    let mut core = NativeSession::<Pulse>::load(Content::None).unwrap();
    assert!(playback.clock.configure(core.av_info()));
    playback
        .clock
        .next_deadline(Instant::now() - Duration::from_secs(10));
    playback.movie = Movie::Record(Box::new(Recording::create(&path, [0; 32]).unwrap()));

    let (control, pacing) = playback_loop();
    control.set_paused(true);
    let mut keyboard = Keyboard::default();
    let mut published = 0;
    // Send each next command only after the preceding step was published.
    control.advance();
    playback
        .play(&mut core, args, Some(3), pacing, || {
            published += 1;
            keyboard.key(KeyCode::KeyZ, published == 1);
            keys.write(keyboard.clone());
            match published {
                1 => control.advance(),
                2 => control.set_paused(false),
                _ => (),
            }
        })
        .unwrap();
    assert_eq!(
        (published, playback.report.steps, playback.report.audio.0),
        (3, 3, 2400)
    );
    assert_eq!(playback.report.worst_late, Duration::ZERO);
    assert_eq!(playback.report.stalls, 0);
    playback.movie.finish(playback.report.steps).unwrap();
    let mut movie = Replay::open(&path).unwrap();
    assert_eq!(movie.frames, 3);
    assert_eq!(
        [0, 1, 0],
        std::array::from_fn(|_| movie.read_frame().unwrap()[0])
    );
}

#[test]
fn a_display_holding_the_first_upload_cannot_stop_core_audio_or_input() {
    let args = crate::cli().get_matches_from([
        "retroflux",
        "run",
        "--core",
        "unused",
        "--mute",
        "--no-gamepads",
    ]);
    let args = args.subcommand_matches("run").unwrap();
    let (mut playback, mut frames, mut keys) = Playback::new(args);
    let (_stop, pacing) = playback_loop();
    let mut keyboard = Keyboard::default();
    keyboard.key(KeyCode::KeyZ, true);
    keys.write(keyboard.clone());

    thread::scope(|scope| {
        let (first, ready) = mpsc::channel();
        let (resume, acquired) = mpsc::channel();
        let (complete, done) = mpsc::channel();
        let worker = scope.spawn(move || {
            let mut session = NativeSession::<Pulse>::load(Content::None).unwrap();
            assert!(playback.clock.configure(session.av_info()));
            let mut sent = false;
            playback
                .play(&mut session, args, Some(8), pacing, || {
                    if !sent {
                        // A test-only rendezvous establishes which frame is held.
                        first.send(()).unwrap();
                        acquired.recv().unwrap();
                        sent = true;
                    }
                })
                .unwrap();
            complete
                .send((playback.report.steps, playback.report.audio.0))
                .unwrap();
        });
        ready.recv().unwrap();
        let (video, _) = frames.latest().unwrap();
        let (_, _, first) = video.take_upload().unwrap().unwrap();
        assert_eq!(first[..4], [255, 0, 0, 255]);
        // Coalesce loss and restoration of focus before the second step.
        keyboard.focus(false);
        keys.write(keyboard.clone());
        keyboard.focus(true);
        keys.write(keyboard);
        resume.send(()).unwrap();

        // No second draw, input event, or acknowledgement until the full budget.
        assert_eq!(
            done.recv_timeout(Duration::from_secs(5)).unwrap(),
            (8, 6400)
        );
        worker.join().unwrap();
        assert_eq!(first[..4], [255, 0, 0, 255]);
        let (video, _) = frames.latest().unwrap();
        let (_, _, last) = video.take_upload().unwrap().unwrap();
        // One step left to 15, then six right to 5 before the last submission.
        assert_eq!(last[20..24], [0, 255, 0, 255]);
    });
}
