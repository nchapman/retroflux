use retroflux_core::Step;
use retroflux_runtime::{SaveFile, StateSlots};
use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
use std::sync::{MutexGuard, OnceLock};

use super::*;
use crate::recording::{Recording, Replay};

mod bundled;
#[cfg(debug_assertions)]
mod save_workflow;

// Build once in the test target tree, separate from the outer Cargo build.
fn pulse_library() -> &'static Path {
    static LIBRARY: OnceLock<std::path::PathBuf> = OnceLock::new();
    LIBRARY.get_or_init(|| {
        let exe = std::env::current_exe().unwrap();
        let target = exe.parent().unwrap().join("pulse-test");
        let status = std::process::Command::new(env!("CARGO"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "build",
                "--locked",
                "--offline",
                "-p",
                "retroflux-pulse-libretro",
                "--target-dir",
            ])
            .arg(&target)
            .status()
            .unwrap();
        assert!(status.success(), "building Pulse export");
        target.join(format!(
            "debug/{DLL_PREFIX}retroflux_pulse_libretro{DLL_SUFFIX}"
        ))
    })
}

// The reusable libretro loader permits only one active session per process.
// Declare this guard before the session so its storage and lease outlive it.
struct PulseFixture {
    _lease: MutexGuard<'static, ()>,
    dir: tempfile::TempDir,
}

impl PulseFixture {
    fn new() -> Self {
        static LOCK: Mutex<()> = Mutex::new(());
        Self {
            _lease: LOCK.lock().unwrap(),
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn start(&self, playback: &mut Playback, column: Option<u8>) -> LibretroSession {
        let mut args = crate::config::test_config(&[]);
        args.core = crate::config::CorePath::Library(pulse_library().to_owned());
        args.directories.system = self.dir.path().join("system");
        args.directories.save = self.dir.path().join("saves");
        args.content = column.map(|value| {
            let path = self.dir.path().join("game.pulse");
            std::fs::write(&path, [value]).unwrap();
            path
        });
        let (session, _) = options::start(&mut playback.host(), &args).unwrap();
        playback.player.restart(Instant::now());
        session
    }
}

#[test]
fn recording_replays_mapped_controls_even_when_live_keys_and_poll_counts_change() {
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
    let path = dir.path().join("record.rfr");
    let args = &crate::config::test_config(&["--bind", "1:a=space"]);
    let mut probe = Probe::default();
    let (mut live, _frames, _) = Playback::new(args);
    let mode = AvInfo {
        geometry: retroflux_core::Geometry {
            width: 16,
            height: 8,
            aspect_ratio: None,
        },
        frames_per_second: 60.0,
        sample_rate_hz: 48000.0,
    };
    assert!(live.player.configure(mode));
    live.recording = RecordingMode::Record(Box::new(Recording::create(&path, [0; 32]).unwrap()));
    let mut pads = [Pad::default(); 4];
    pads[3].buttons[Button::R3 as usize] = true;
    pads[1].sticks[1][0] = i16::MIN;
    live.input.set_pads(pads);
    live.input.key(KeyCode::Space, true);
    for _ in 0..2 {
        live.advance(
            &mut probe,
            &mut None,
            Some(3),
            live.player.deadline().unwrap(),
        )
        .unwrap();
    }
    live.input.focus(false);
    live.advance(
        &mut probe,
        &mut None,
        Some(3),
        live.player.deadline().unwrap(),
    )
    .unwrap();
    assert_eq!(
        probe.values,
        [(256, 32767, -32768), (256, 32767, -32768), (0, 0, 0)]
    );
    assert!(!path.exists());
    live.recording.finish(live.player.stats().steps).unwrap();

    let (mut replay, _frames, _) = Playback::new(args);
    assert!(replay.player.configure(mode));
    replay.recording = RecordingMode::Play(Box::new(Replay::open(&path).unwrap()));
    replay.input.key(KeyCode::KeyZ, true);
    let mut target = Probe {
        extra_poll: true,
        ..Probe::default()
    };
    let budget = replay.recording.budget(None).unwrap();
    for _ in 0..budget.unwrap() {
        replay
            .advance(
                &mut target,
                &mut None,
                budget,
                replay.player.deadline().unwrap(),
            )
            .unwrap();
    }
    assert_eq!(target.values, probe.values);
}

fn pulse_slots(dir: &Path) -> std::io::Result<StateSlots> {
    StateSlots::new(dir, "Pulse", env!("CARGO_PKG_VERSION"), Some(&[7][..]))
}

fn slots(dir: &Path) -> StateSlots {
    pulse_slots(dir).unwrap()
}

fn capture(dir: &Path, steps: usize) -> (Report, std::path::PathBuf) {
    let args = &crate::config::test_config(&["--mute", "--no-gamepads"]);
    let (mut playback, _, _) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut session = pulse.start(&mut playback, Some(7));
    let ram = SaveFile::open(dir, "Pulse", &[7][..], 1).unwrap();
    let path = ram.path().to_owned();
    let saves = Persistence {
        directory: dir.to_owned(),
        autosave_interval: None,
        ram: Some(ram.into()),
        rtc: None,
        target: Some((slots(dir), 0)),
    };
    for _ in 0..steps {
        session.step(&mut playback.host()).unwrap();
    }
    let pending = saves.capture(&mut session, &mut playback.host(), steps);
    (
        Report {
            stats: Stats {
                steps,
                ..Stats::default()
            },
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
    let path = dir.path().join("steps.rfr");
    let args = &crate::config::test_config(&["--mute", "--no-gamepads"]);
    let (mut playback, _frames, mut keys) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, None);
    playback
        .player
        .restart(Instant::now() - Duration::from_secs(10));
    playback.recording =
        RecordingMode::Record(Box::new(Recording::create(&path, [0; 32]).unwrap()));

    let (control, pacing) = command_loop();
    control.set_paused(true);
    for command in [
        Command::Reset,
        Command::Save,
        Command::Load,
        Command::ToggleFast,
    ] {
        control.command(command);
    }
    let mut keyboard = Keyboard::default();
    let mut published = 0;
    // Send each next command only after the preceding step was published.
    control.advance();
    playback
        .play(&mut core, None, args, Some(3), pacing, || {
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
        (
            published,
            playback.player.stats().steps,
            playback.report.audio.0
        ),
        (3, 3, 2400)
    );
    assert_eq!(playback.player.stats().worst_late, Duration::ZERO);
    assert_eq!(playback.player.stats().stalls, 0);
    playback
        .recording
        .finish(playback.player.stats().steps)
        .unwrap();
    let mut recording = Replay::open(&path).unwrap();
    assert_eq!(recording.frames, 3);
    assert_eq!(
        [0, 1, 0],
        std::array::from_fn(|_| recording.read_frame().unwrap()[0])
    );
}

#[test]
fn stalled_display_resumes_with_current_input_and_no_backlog_even_after_device_loss() {
    use retroflux_core::SaveState;

    let args = &crate::config::test_config(&["--no-gamepads", "--bind", "1:b=space"]);
    let (mut playback, mut frames, mut keys) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, None);
    let mode = playback.player.mode().unwrap();
    let (output, mut callback) =
        retroflux_audio::Output::simulated(mode.sample_rate_hz, 48000, 32).unwrap();
    let mut sound = Some(Sound::new(output, mode));
    let period = Duration::from_secs_f64(mode.frames_per_second.recip());
    let mut now = playback.player.deadline().unwrap();
    let mut block = [0.0; 1600]; // One Pulse frame of stereo output.
    let mut keyboard = Keyboard::default();
    // Leave the display receiver unread while playback primes the device.
    for _ in 0..5 {
        playback.advance(&mut core, &mut sound, None, now).unwrap();
        callback(&mut block);
        now += period;
    }
    assert!(block.iter().any(|&sample| sample != 0.0));
    // The owner misses six deadlines, but the device keeps draining.
    for _ in 0..6 {
        callback(&mut block);
        now += period;
    }
    assert_eq!(block, [0.0; 1600]);
    keyboard.key(KeyCode::Space, true);
    keys.write(keyboard.clone());
    playback.sample_keys();
    assert!(
        playback
            .advance(&mut core, &mut sound, None, now)
            .unwrap()
            .published
    );
    assert_eq!(core.capture_state(&mut playback.host()).unwrap(), [4]);
    assert_eq!(playback.player.stats().stalls, 1);
    assert_eq!(playback.player.deadline(), Some(now + period));
    assert_eq!(
        playback.advance(&mut core, &mut sound, None, now).unwrap(),
        Tick::default()
    );
    frames.latest().unwrap();
    assert_eq!(frames.timing().unwrap().sequence, 6);

    keyboard.key(KeyCode::Space, false);
    keys.write(keyboard);
    playback.sample_keys();
    for _ in 0..5 {
        callback(&mut block);
        now += period;
        playback.advance(&mut core, &mut sound, None, now).unwrap();
    }
    assert!(block.iter().any(|&sample| sample != 0.0));
    drop(callback);
    for _ in 0..2 {
        now += period;
        assert!(
            playback
                .advance(&mut core, &mut sound, None, now)
                .unwrap()
                .published
        );
        assert!(sound.is_none());
        assert_eq!(playback.player.deadline(), Some(now + period));
    }
    assert_eq!(core.capture_state(&mut playback.host()).unwrap(), [11]);
    assert_eq!(playback.report.audio.0, 13 * 800);
}

#[test]
fn delayed_first_audio_callback_does_not_lose_the_start_of_the_game() {
    let args = &crate::config::test_config(&[]);
    let (mut playback, _, _) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, None);
    let mode = playback.player.mode().unwrap();
    let (output, mut callback) =
        retroflux_audio::Output::simulated(mode.sample_rate_hz, 48000, 32).unwrap();
    let mut sound = Some(Sound::new(output, mode));
    let start = Instant::now();
    let tick = |p: &mut Playback, sound: &mut Option<Sound>, core: &mut LibretroSession, now| {
        p.advance(core, sound, None, now).unwrap();
        p.player.deadline().unwrap()
    };
    let mut now = tick(&mut playback, &mut sound, &mut core, start);
    assert_eq!(playback.player.stats().steps, 1);
    while now < start + Duration::from_millis(220) {
        now = tick(&mut playback, &mut sound, &mut core, now);
    }
    let primed = playback.player.stats().steps;
    assert!(
        (2..=4).contains(&primed),
        "ran {primed} steps before the device woke up"
    );
    callback(&mut [0.0; 1024]);
    tick(&mut playback, &mut sound, &mut core, now);
    assert_eq!(playback.player.stats().steps, primed + 1);
    assert_eq!(playback.player.stats().stalls, 0);
}

#[test]
fn a_long_burst_sleeps_until_near_target_then_resumes_promptly() {
    let args = &crate::config::test_config(&[]);
    let (mut playback, _, _) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, None);
    let mode = playback.player.mode().unwrap();
    let (mut output, mut callback) =
        retroflux_audio::Output::simulated(mode.sample_rate_hz, 48000, 32).unwrap();
    output.set_paced(true);
    output.prepare(60.0, 0.0).unwrap();
    let batch = [retroflux_core::StereoSample {
        left: 4096,
        right: -4096,
    }; 12000];
    output.write(mode.sample_rate_hz, &batch).unwrap();
    let mut sound = Some(Sound::new(output, mode));
    let start = Instant::now();
    let mut now = start;
    let mut due = start;
    let mut polls = 0;
    while playback.player.stats().steps == 0 {
        while due <= now {
            let mut block = [0.0; 960];
            callback(&mut block);
            assert!(block[958] > 0.1);
            due += Duration::from_millis(10);
        }
        playback.advance(&mut core, &mut sound, None, now).unwrap();
        let next = playback.player.deadline().unwrap();
        polls += 1;
        assert!(next > now);
        if playback.player.stats().steps == 0 {
            now = next;
        }
    }
    // 250 ms of audio falls below the 32 ms target on callback 22 (t=210 ms).
    assert!((210..=212).contains(&now.duration_since(start).as_millis()));
    assert!(
        polls <= 24,
        "{polls} wakeups while draining a quarter-second burst"
    );
}

#[test]
fn menu_commands_run_in_order_and_quit_without_advancing_the_paused_game() {
    let dir = tempfile::tempdir().unwrap();
    let args = &crate::config::test_config(&[
        "--mute",
        "--no-gamepads",
        "--game-menu",
        "--save-dir",
        dir.path().to_str().unwrap(),
    ]);
    let (mut playback, _, _) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, None);
    let (messages, mut status) = TripleBuffer::default().split();
    playback.status = Some(messages);
    let (control, pacing) = command_loop();
    control.set_paused(true);
    for command in [Command::Save, Command::Load, Command::Reset, Command::Quit] {
        control.command(command);
    }
    control.set_paused(false);
    let mut notices = vec![];
    playback
        .play(&mut core, None, args, Some(1), pacing, || {
            if status.update() {
                let notice = status.output_buffer_mut();
                assert_eq!(notice.indicator, Some("Paused"));
                notices.push(notice.message.clone());
            }
        })
        .unwrap();
    assert_eq!(notices, ["", "Saved state 0", "Loaded state 0", "Reset"]);
    assert_eq!(playback.player.stats().steps, 0);
}

#[test]
fn device_lost_while_muted_cannot_be_unmuted_before_the_next_step() {
    let args = &crate::config::test_config(&["--no-gamepads", "--game-menu"]);
    let (mut playback, mut frames, _) = Playback::new(args);
    let dir = tempfile::tempdir().unwrap();
    let file = retroflux_runtime::OptionFile::open(dir.path(), pulse_library()).unwrap();
    let (prefs, _) = options::Preferences::load(file, args).unwrap();
    let mut settings = settings::Settings::new(prefs.menu.unwrap(), args, &playback.input);
    assert_eq!(settings.front.sound, Some(true));
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, Some(7));
    let mode = playback.player.mode().unwrap();
    let (output, callback) =
        retroflux_audio::Output::simulated(mode.sample_rate_hz, 48000, 32).unwrap();
    playback.prepared = Some(Prepared::ready(output));
    let mut device = Some(callback);
    let (messages, mut status) = TripleBuffer::default().split();
    playback.status = Some(messages);
    let (control, pacing) = command_loop();
    control.command(Command::Mute);
    control.command(Command::Mute);
    let mut notices = Vec::new();
    playback
        .play(
            &mut core,
            Some(&mut settings),
            args,
            Some(1),
            pacing,
            || {
                if status.update() {
                    let notice = std::mem::take(status.output_buffer_mut());
                    notices.push((notice.indicator, notice.message));
                    drop(device.take());
                }
            },
        )
        .unwrap();
    assert_eq!(
        notices,
        [
            (Some("Muted"), "Muted".into()),
            (None, "Audio disabled".into()),
        ]
    );
    assert_eq!(settings.front.sound, None);
    frames.latest().unwrap();
    assert_eq!(frames.timing().unwrap().sequence, 1);
    assert_eq!(playback.report.audio.0, 800);
}

#[test]
fn disabled_audio_and_paused_speed_toggle_leave_no_indicator_on_resume() {
    let args = &crate::config::test_config(&["--mute", "--no-gamepads"]);
    let (mut playback, _frames, _) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, None);
    let (messages, mut status) = TripleBuffer::default().split();
    playback.status = Some(messages);
    let (control, pacing) = command_loop();
    control.command(Command::Mute);
    control.set_paused(true);
    control.command(Command::ToggleFast);
    control.set_paused(false);

    let mut notices = Vec::new();
    playback
        .play(&mut core, None, args, Some(1), pacing, || {
            if status.update() {
                let notice = std::mem::take(status.output_buffer_mut());
                notices.push((notice.indicator, notice.message));
            }
        })
        .unwrap();
    assert_eq!(
        notices,
        [
            (None, "Audio disabled".into()),
            (Some("Paused"), String::new()),
            (Some("Paused"), "Paused".into()),
            (None, String::new()),
        ]
    );
    assert_eq!(
        (playback.player.stats().steps, playback.report.audio.0),
        (1, 800)
    );
}

#[test]
fn menu_saves_the_published_frame_and_browses_slots_without_advancing() {
    let dir = tempfile::tempdir().unwrap();
    let args = &crate::config::test_config(&["--game-menu"]);
    let (mut playback, _, _) = Playback::new(args);
    let (pad, _keys) = menu::channel();
    playback.menu_pad = Some(pad);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, Some(7));
    playback
        .advance(&mut core, &mut None, None, Instant::now())
        .unwrap();
    let expected = preview::capture(playback.player.video()).unwrap();
    let mut transport = Transport::default();
    let mut send = |action, transport: &mut Transport| {
        transport
            .execute(action, &mut playback, &mut core, dir.path(), false, true)
            .unwrap()
    };
    assert_eq!(send(Command::Save, &mut transport), "Saved state 0");
    assert_eq!(slots(dir.path()).preview(0).unwrap().unwrap(), expected);
    send(Command::Slot(false), &mut transport);
    assert_eq!(transport.slot.number, 9);
    assert!(matches!(transport.slot.preview, preview::Preview::Empty));
    send(Command::Slot(true), &mut transport);
    assert!(matches!(
        transport.slot.preview,
        preview::Preview::Image(..)
    ));
    assert_eq!(send(Command::Load, &mut transport), "Loaded state 0");
    assert!(transport.loaded);
    assert_eq!(playback.player.stats().steps, 1);
}

#[test]
fn slot_open_and_disk_failures_allow_retry_in_the_same_slot() {
    let dir = tempfile::tempdir().unwrap();
    let directory = dir.path().join("states");
    let args = &crate::config::test_config(&[]);
    let (mut playback, _, _) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, Some(7));
    let mut transport = Transport::default();
    let mut send = |command| {
        transport
            .execute(command, &mut playback, &mut core, &directory, false, true)
            .unwrap()
    };
    assert_eq!(send(Command::Slot(false)), "State slot 9");
    assert_eq!(send(Command::Save), "States unavailable");
    std::fs::create_dir(&directory).unwrap();
    let slots = slots(&directory);
    // A directory at the slot path blocks writes even with elevated permissions.
    std::fs::create_dir(slots.path(9)).unwrap();
    assert_eq!(send(Command::Save), "Save failed slot 9");
    std::fs::remove_dir(slots.path(9)).unwrap();
    std::fs::write(slots.path(9), b"truncated").unwrap();
    assert_eq!(send(Command::Load), "Load failed slot 9");
    assert_eq!(send(Command::Save), "Saved state 9");
    assert_eq!(slots.load(9).unwrap(), [7]);
    assert_eq!(send(Command::Load), "Loaded state 9");
}

#[test]
fn hold_release_preserves_toggle_and_pause_defers_speed() {
    let args = &crate::config::test_config(&[]);
    let (mut playback, _, _) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, None);
    let mut transport = Transport::default();
    let mut send = |transport: &mut Transport, command| {
        transport
            .execute(
                command,
                &mut playback,
                &mut core,
                Path::new("."),
                true,
                false,
            )
            .unwrap()
    };
    send(&mut transport, Command::HoldFast(true));
    assert_eq!(transport.speed(None, false), Some(0.0));
    send(&mut transport, Command::HoldFast(false));
    assert_eq!(transport.speed(None, false), None);
    send(&mut transport, Command::ToggleFast);
    send(&mut transport, Command::HoldFast(true));
    send(&mut transport, Command::HoldFast(false));
    assert_eq!(transport.speed(None, true), None);
    assert_eq!(transport.speed(None, false), Some(0.0));
    let mut request = retroflux_libretro::FastForwardOverride {
        ratio: 3.0,
        fast_forward: false,
        notification: false,
        inhibit_toggle: true,
    };
    assert_eq!(transport.speed(Some(request), false), None);
    request.fast_forward = true;
    assert_eq!(transport.speed(Some(request), false), Some(3.0));
    assert_eq!(transport.indicator, None);
    send(&mut transport, Command::ToggleFast);
    assert_eq!(transport.speed(None, false), None);
    request.notification = true;
    assert_eq!(transport.speed(Some(request), true), None);
    assert_eq!(transport.indicator, Some("Paused"));
    assert_eq!(transport.speed(Some(request), false), Some(3.0));
    assert_eq!(transport.indicator, Some("Fast forward"));
    send(&mut transport, Command::Mute);
    assert!(transport.muted);
    assert_eq!(transport.speed(None, false), None);
    assert_eq!(transport.indicator, Some("Muted"));
    send(&mut transport, Command::Mute);
    assert!(!transport.muted);
    drop(send);
    // Holding fast-forward while paused latches the key state so resume engages it.
    let notice = transport
        .execute(
            Command::HoldFast(true),
            &mut playback,
            &mut core,
            Path::new("."),
            true,
            true,
        )
        .unwrap();
    assert_eq!(notice, "Paused");
    assert_eq!(transport.speed(None, true), None);
    assert_eq!(transport.speed(None, false), Some(0.0));
    transport
        .execute(
            Command::HoldFast(false),
            &mut playback,
            &mut core,
            Path::new("."),
            true,
            false,
        )
        .unwrap();
    assert_eq!(transport.speed(None, false), None);
}

#[test]
fn disc_status_shutdown_allows_exit_capture_but_callback_failure_skips_it() {
    use retroflux_libretro::CoreError;

    let args = &crate::config::test_config(&[]);
    for error in [
        CoreError::Shutdown,
        CoreError::Callback("disc status failed"),
    ] {
        let (mut playback, _, _) = Playback::new(args);
        playback.saves = Some(Persistence {
            directory: Default::default(),
            autosave_interval: None,
            ram: None,
            rtc: None,
            target: None,
        });
        let shutdown = matches!(error, CoreError::Shutdown);
        playback.end_command(PlaybackEvent::<Command>::Pause, error.into());
        assert_eq!(playback.saves.is_some(), shutdown);
        let result = playback.report.pending.commit();
        if shutdown {
            result.unwrap();
        } else {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("disc status failed")
            );
        }
    }
}

#[test]
fn clean_reset_shutdown_keeps_final_battery_capture() {
    let dir = tempfile::tempdir().unwrap();
    let args = &crate::config::test_config(&[]);
    let (mut playback, _, _) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, Some(7));
    core.step(&mut playback.host()).unwrap();
    let ram = SaveFile::open(dir.path(), "Pulse", &[7][..], 1).unwrap();
    let path = ram.path().to_owned();
    playback.saves = Some(Persistence {
        directory: dir.path().to_owned(),
        autosave_interval: None,
        ram: Some(ram.into()),
        rtc: None,
        target: None,
    });
    playback.end_command(
        Command::Reset,
        retroflux_libretro::CoreError::Shutdown.into(),
    );
    let saves = playback.saves.take().expect("final reads allowed");
    saves
        .capture(&mut core, &mut playback.host(), 1)
        .commit()
        .unwrap();
    assert_eq!(std::fs::read(path).unwrap(), [1]);
}

#[test]
fn rejected_state_ends_play_and_reports_failure_at_commit_without_recapturing() {
    let dir = tempfile::tempdir().unwrap();
    let args = &crate::config::test_config(&[
        "--mute",
        "--no-gamepads",
        "--save-dir",
        dir.path().to_str().unwrap(),
    ]);
    let (mut playback, _frames, _) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, Some(7));
    // The container is valid but the column is outside Pulse's display.
    slots(dir.path()).save(0, &[99]).unwrap();
    playback.saves = Some(Persistence {
        directory: dir.path().to_owned(),
        autosave_interval: None,
        ram: None,
        rtc: None,
        target: Some((slots(dir.path()), 3)),
    });
    let (control, pacing) = command_loop();
    control.advance();
    control.command(Command::Load);
    control.set_paused(false);
    playback
        .play(&mut core, None, args, Some(3), pacing, || {})
        .unwrap();
    assert_eq!(playback.player.stats().steps, 1);
    assert!(playback.saves.is_none());
    let error = playback.report.pending.commit().unwrap_err();
    assert!(
        error.to_string().contains("retro_unserialize failed"),
        "{error}"
    );
    assert!(!slots(dir.path()).path(3).exists());
}

#[test]
fn checkpoint_conflict_stops_play_but_preserves_independent_exit_state() {
    let dir = tempfile::tempdir().unwrap();
    let args = &crate::config::test_config(&["--mute", "--no-gamepads"]);
    let (mut playback, _frames, _) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, Some(7));
    let ram = SaveFile::open(dir.path(), "Pulse", &[7][..], 1).unwrap();
    let path = ram.path().to_owned();
    std::fs::write(&path, [99]).unwrap();
    playback.saves = Some(Persistence {
        directory: dir.path().to_owned(),
        autosave_interval: Some(Duration::ZERO),
        ram: Some(ram.into()),
        rtc: None,
        target: Some((slots(dir.path()), 3)),
    });
    let (_control, pacing) = command_loop();
    playback
        .play(&mut core, None, args, Some(3), pacing, || {})
        .unwrap();
    assert_eq!(playback.player.stats().steps, 1);
    let err = playback.report.pending.commit().unwrap_err();
    assert!(err.to_string().contains("autosaving RAM"));
    assert_eq!(std::fs::read(path).unwrap(), [99]);
    assert_eq!(slots(dir.path()).load(3).unwrap(), [8]);
}

#[test]
fn an_autosave_notice_preserves_the_selected_manual_slot() {
    let dir = tempfile::tempdir().unwrap();
    let args = &crate::config::test_config(&["--mute", "--no-gamepads"]);
    let (mut playback, _, _) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, Some(7));
    playback.saves = Some(Persistence {
        directory: dir.path().to_owned(),
        autosave_interval: Some(Duration::ZERO),
        ram: Some(
            SaveFile::open(dir.path(), "Pulse", &[7][..], 1)
                .unwrap()
                .into(),
        ),
        rtc: None,
        target: None,
    });
    let (messages, mut status) = TripleBuffer::default().split();
    playback.status = Some(messages);
    let (control, pacing) = command_loop();
    control.command(Command::Slot(true));
    playback
        .play(&mut core, None, args, Some(2), pacing, || {})
        .unwrap();
    let notice = status.read();
    assert_eq!(notice.message, "Autosaved");
    assert_eq!(notice.slot.number, 1);
}

#[test]
fn stalled_play_checkpoints_battery_before_fast_forward_and_final_capture() {
    let dir = tempfile::tempdir().unwrap();
    let args = &crate::config::test_config(&["--mute", "--no-gamepads"]);
    let (mut playback, _frames, _) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, Some(7));
    let ram = SaveFile::open(dir.path(), "Pulse", &[7][..], 1).unwrap();
    let path = ram.path().to_owned();
    playback.saves = Some(Persistence {
        directory: dir.path().to_owned(),
        // Every non-final step is due without a wall-clock dependency.
        autosave_interval: Some(Duration::ZERO),
        ram: Some(ram.into()),
        rtc: None,
        target: None,
    });
    // Establish a running timeline whose next deadline is already overdue.
    let start = Instant::now() - Duration::from_secs(1);
    playback.player.restart(start);
    playback.advance(&mut core, &mut None, None, start).unwrap();
    let (control, pacing) = command_loop();
    let mut published = 0;
    playback
        .play(&mut core, None, args, Some(4), pacing, || {
            published += 1;
            match published {
                1 => control.command(Command::ToggleFast),
                // The overdue frame was checkpointed before the next publication.
                2 => assert_eq!(std::fs::read(&path).unwrap(), [2]),
                _ => (),
            }
        })
        .unwrap();
    assert_eq!(published, 3);
    assert_eq!(playback.player.stats().stalls, 1);
    assert_eq!(std::fs::read(&path).unwrap(), [3]);
    let steps = playback.player.stats().steps;
    let pending = playback
        .saves
        .take()
        .unwrap()
        .capture(&mut core, &mut playback.host(), steps);
    pending.commit().unwrap();
    assert_eq!(std::fs::read(path).unwrap(), [4]);
}

#[test]
fn paused_slot_commands_and_reset_do_not_spend_frame_budget() {
    let dir = tempfile::tempdir().unwrap();
    let args = &crate::config::test_config(&[
        "--mute",
        "--no-gamepads",
        "--save-dir",
        dir.path().to_str().unwrap(),
    ]);
    let (mut playback, _frames, _) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, Some(7));
    let (control, pacing) = command_loop();
    control.advance(); // column 8
    control.command(Command::Slot(false)); // wrap to 9
    control.command(Command::Load); // missing slot is nonfatal
    control.command(Command::Save);
    control.advance(); // column 9
    control.command(Command::Reset); // column 7
    control.command(Command::Slot(true));
    control.command(Command::Save);
    control.command(Command::Slot(false));
    control.command(Command::Load); // column 8
    control.advance(); // column 9
    control.command(Command::Slot(false));
    control.command(Command::Save);
    control.set_paused(false);
    playback
        .play(&mut core, None, args, Some(4), pacing, || {})
        .unwrap();
    let slots = slots(dir.path());
    assert_eq!(slots.load(9).unwrap(), [8]);
    assert_eq!(slots.load(0).unwrap(), [7]);
    assert_eq!(slots.load(8).unwrap(), [9]);
    assert_eq!(playback.player.stats().steps, 4);
    assert_eq!(playback.report.audio.0, 3200);
}

#[test]
fn a_display_holding_the_first_upload_cannot_stop_core_audio_or_input() {
    let args = &crate::config::test_config(&["--mute", "--no-gamepads"]);
    let (mut playback, mut frames, mut keys) = Playback::new(args);
    let (_stop, pacing) = command_loop();
    let mut keyboard = Keyboard::default();
    keyboard.key(KeyCode::KeyZ, true);
    keys.write(keyboard.clone());

    thread::scope(|scope| {
        let (first, ready) = mpsc::channel();
        let (resume, acquired) = mpsc::channel();
        let (complete, done) = mpsc::channel();
        let worker = scope.spawn(move || {
            let pulse = PulseFixture::new();
            let mut session = pulse.start(&mut playback, None);
            let mut sent = false;
            playback
                .play(&mut session, None, args, Some(8), pacing, || {
                    if !sent {
                        // A test-only rendezvous establishes which frame is held.
                        first.send(()).unwrap();
                        acquired.recv().unwrap();
                        sent = true;
                    }
                })
                .unwrap();
            complete
                .send((playback.player.stats().steps, playback.report.audio.0))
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

#[test]
fn rumble_negotiates_before_devices_open_only_for_live_gamepads() {
    for (flags, enabled) in [
        (&[][..], true),
        (&["--mute"][..], true),
        (&["--no-gamepads"][..], false),
        (&["--replay-input", "unused.rfr"][..], false),
    ] {
        let args = &crate::config::test_config(flags);
        let (mut playback, _, _) = Playback::new(args);
        let host = playback.host();
        assert_eq!(host.av.supports_rumble(), enabled);
        assert!(!host.av.set_rumble(0, retroflux_core::RumbleMotor::Weak, 1));
    }
}

#[test]
fn disc_commands_are_nonfatal_without_support_and_blocked_during_recording() {
    let dir = tempfile::tempdir().unwrap();
    let args = &crate::config::test_config(&[]);
    let (mut playback, _, _) = Playback::new(args);
    let pulse = PulseFixture::new();
    let mut core = pulse.start(&mut playback, None);
    let mut transport = Transport::default();
    let mut send = |playback: &mut Playback, paused| {
        transport
            .execute(
                Command::ChangeDisc(1),
                playback,
                &mut core,
                dir.path(),
                false,
                paused,
            )
            .unwrap()
    };
    assert_eq!(send(&mut playback, false), "Pause to change discs");
    assert_eq!(
        send(&mut playback, true),
        "Disc change failed: switching unavailable"
    );
    let path = dir.path().join("steps.rfr");
    playback.recording =
        RecordingMode::Record(Box::new(Recording::create(&path, [0; 32]).unwrap()));
    assert_eq!(
        send(&mut playback, true),
        "Unavailable during recording or replay"
    );
    assert_eq!(playback.player.stats().steps, 0);
}
