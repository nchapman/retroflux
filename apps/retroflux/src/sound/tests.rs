use std::time::Instant;

use retroflux_core::Geometry;
use retroflux_input::ScriptedInput;
use retroflux_runtime::PlaybackClock;
use retroflux_video::FrameRecorder;

use super::*;
use crate::AudioCount;

#[test]
fn a_blocked_audio_open_cannot_hold_up_launch() {
    let (block, wait) = mpsc::channel::<()>();
    let (claim, requested) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        let _ = wait.recv();
        let _ = requested.recv();
    });
    let (done, completed) = mpsc::channel();
    thread::spawn(move || {
        let mut job = Some(Warmup { claim, worker });
        let result = Warmup::claim(&mut job).receive();
        done.send(result.is_none()).unwrap();
    });
    let muted = completed.recv_timeout(Duration::from_secs(1));
    drop(block);
    assert_eq!(muted, Ok(true));
}

#[test]
fn rejected_mode_does_not_change_the_clock_or_next_write_rate() {
    let rate = Cell::new(48000.0);
    let mut clock = PlaybackClock::default();
    let changed = AvInfo {
        geometry: Geometry {
            width: 160,
            height: 144,
            aspect_ratio: None,
        },
        sample_rate_hz: 32768.0,
        frames_per_second: 59.7275,
    };
    let mut modes = Modes {
        rate: &rate,
        clock: &mut clock,
    };
    assert!(modes.configure(changed));
    assert_eq!(rate.get(), 32768.0);
    assert!(!modes.configure(AvInfo {
        sample_rate_hz: 192001.0,
        ..changed
    }));
    assert!(!modes.configure(AvInfo {
        sample_rate_hz: 44100.0,
        frames_per_second: 0.0,
        ..changed
    }));
    assert_eq!(clock.current(), Some(changed));
    assert_eq!(rate.get(), 32768.0);
}

const MODE: AvInfo = AvInfo {
    geometry: Geometry {
        width: 160,
        height: 144,
        aspect_ratio: None,
    },
    frames_per_second: 50.0,
    sample_rate_hz: 16000.0,
};

#[test]
fn video_only_intervals_do_not_disable_later_audio() {
    let silent = AvInfo {
        sample_rate_hz: 0.0,
        ..MODE
    };
    let mut clock = PlaybackClock::default();
    let rate = Cell::new(0.0);
    let mut modes = Modes {
        rate: &rate,
        clock: &mut clock,
    };
    let (mut output, _callback) = Output::simulated(48000.0, 8000, 32).unwrap();
    let mut count = AudioCount::default();
    let mut samples = Samples {
        rate: &rate,
        count: &mut count,
        output: &mut output,
        error: None,
    };
    for mode in [silent, MODE, silent, MODE] {
        assert!(modes.configure(mode));
        assert_eq!(rate.get(), mode.sample_rate_hz);
        assert_eq!(samples.buffer().is_some(), mode != silent);
        assert_eq!(
            samples.write_samples(&[StereoSample { left: 1, right: 1 }; 256]),
            256
        );
        assert!(samples.error.is_none());
    }
    assert!(output.stats().queued > 0);
}

struct Tone {
    step: usize,
}

impl Session for Tone {
    type Error = ();

    fn step(&mut self, host: &mut Host<'_>) -> Result<Step, ()> {
        const FRAME: StereoSample = StereoSample {
            left: 4096,
            right: -4096,
        };
        if self.step == 100 {
            assert_eq!(host.audio.write_samples(&[FRAME; 160]), 160);
            assert!(host.av.configure(AvInfo {
                sample_rate_hz: 8000.0,
                ..MODE
            }));
            assert_eq!(host.audio.write_samples(&[FRAME; 80]), 80);
        } else {
            let n = if self.step < 100 { 320 } else { 160 };
            assert_eq!(host.audio.write_samples(&[FRAME; 320][..n]), n);
        }
        self.step += 1;
        Ok(Step::Continue)
    }
}

#[test]
fn core_sees_device_frames_until_device_loss_then_no_buffer() {
    #[derive(Default)]
    struct Probe(Option<retroflux_core::AudioBuffer>);

    impl Session for Probe {
        type Error = ();

        fn step(&mut self, host: &mut Host<'_>) -> Result<Step, ()> {
            self.0 = host.audio.buffer();
            Ok(Step::Continue)
        }
    }

    let (mut output, mut callback) = Output::simulated(MODE.sample_rate_hz, 8000, 32).unwrap();
    output
        .write(
            MODE.sample_rate_hz,
            &[StereoSample { left: 1, right: 1 }; 1024],
        )
        .unwrap();
    callback(&mut [0.0; 128]);
    let stats = output.stats();
    assert!(stats.running && stats.queued > 0);
    let mut sound = Some(Sound::new(output, MODE));
    let mut probe = Probe::default();
    let mut observe = || {
        Sound::step(
            &mut sound,
            &mut probe,
            Host {
                video: &mut FrameRecorder::default(),
                audio: &mut AudioCount::default(),
                input: &mut ScriptedInput::default(),
                av: &mut PlaybackClock::default(),
            },
            MODE,
            false,
        )
        .unwrap();
        probe.0.take()
    };
    let buffer = observe().unwrap();
    assert_eq!(buffer.rate_hz, 8000);
    assert_eq!(buffer.queued, stats.queued);
    assert_eq!(buffer.capacity, stats.capacity);
    assert!(buffer.running);
    drop(callback);
    assert!(observe().is_none());
}

#[test]
fn pausing_discards_buffered_sound_before_the_next_callback() {
    let (output, mut callback) = Output::simulated(MODE.sample_rate_hz, 8000, 32).unwrap();
    let mut sound = Some(Sound::new(output, MODE));
    let mut core = Tone { step: 0 };
    for _ in 0..3 {
        Sound::step(
            &mut sound,
            &mut core,
            Host {
                video: &mut FrameRecorder::default(),
                audio: &mut AudioCount::default(),
                input: &mut ScriptedInput::default(),
                av: &mut PlaybackClock::default(),
            },
            MODE,
            false,
        )
        .unwrap();
    }
    let active = sound.as_mut().unwrap();
    let mut block = [0.0f32; 128];
    callback(&mut block);
    assert!(block.iter().any(|&s| s != 0.0));
    assert!(active.output.stats().queued > 0);
    active.pause();
    callback(&mut block);
    assert_eq!(block, [0.0; 128]);
    assert_eq!(active.output.stats().queued, 0);
    assert_eq!(active.output.stats().underruns, 0);
}

#[test]
fn closed_loop_recovers_from_starvation_and_keeps_native_time_through_device_loss() {
    let mut clock = PlaybackClock::default();
    assert!(clock.configure(MODE));
    let (output, mut callback) = Output::simulated(MODE.sample_rate_hz, 8000, 32).unwrap();
    let mut sound = Some(Sound::new(output, MODE));
    let mut core = Tone { step: 0 };
    let mut count = AudioCount::default();
    let start = Instant::now();
    let mut deadline = start;
    let mut next_callback = 0.0;
    let mut block = [0.0f32; 128];
    let mut step = |clock: &mut PlaybackClock, sound: &mut Option<Sound>, now| {
        let mode = clock.current().unwrap();
        let stalled = clock.stalled(now);
        Sound::step(
            sound,
            &mut core,
            Host {
                video: &mut FrameRecorder::default(),
                audio: &mut count,
                input: &mut ScriptedInput::default(),
                av: clock,
            },
            mode,
            stalled,
        )
        .unwrap();
        clock.next_deadline(now).unwrap()
    };
    // A 1000 ppm fast device would drain 40 ms in 40 seconds without feedback.
    for i in 0..2500 {
        let now = if i == 300 {
            deadline + Duration::from_millis(100)
        } else {
            deadline
        };
        while next_callback < now.duration_since(start).as_secs_f64() {
            callback(&mut block);
            next_callback += 64.0 / 8008.0;
        }
        assert!(!sound.as_mut().unwrap().backpressured(now));
        deadline = step(&mut clock, &mut sound, now);
        let audio = sound.as_ref().unwrap();
        let stats = audio.output.stats();
        assert_eq!(stats.underruns, u64::from(i >= 300));
        assert_eq!(stats.dropped, 0);
        if i == 300 {
            assert_eq!(audio.correction, 0.0);
        }
        if i == 305 || i > 2400 {
            assert!(stats.running);
            assert!(block[0] > 0.12 && block[1] < -0.12);
        }
    }
    assert!((sound.as_ref().unwrap().correction - 0.001).abs() < 0.0003);
    drop(callback);
    deadline = step(&mut clock, &mut sound, deadline);
    assert!(sound.is_none());
    assert_eq!(core.step, 2501);
    assert_eq!(count.0, 100 * 320 + 240 + 2400 * 160);
    assert_eq!(deadline, start + Duration::from_millis(2501 * 20 + 100));
}

#[test]
fn audio_rate_tracking_forwards_rumble_to_the_host() {
    use retroflux_core::RumbleMotor;
    let mut history = retroflux_runtime::AvHistory::with_rumble();
    let mut modes = Modes {
        rate: &Cell::new(48000.0),
        clock: &mut history,
    };
    assert!(modes.supports_rumble());
    assert!(modes.set_rumble(2, RumbleMotor::Strong, 12345));
    assert!(modes.set_rumble(2, RumbleMotor::Weak, 0));
    assert_eq!(
        history.rumble(),
        &[(2, RumbleMotor::Strong, 12345), (2, RumbleMotor::Weak, 0)]
    );
}

#[test]
fn late_first_audio_and_a_second_device_gap_do_not_lose_the_opening() {
    let (output, mut callback) = Output::simulated(48000.0, 48000, 32).unwrap();
    let mode = AvInfo {
        sample_rate_hz: 48000.0,
        frames_per_second: 60.0,
        ..MODE
    };
    let mut sound = Sound::new(output, mode);
    // Loading and silent intro frames must not spend the device wait budget.
    let now = Instant::now() + Duration::from_secs(1);
    assert!(!sound.backpressured(now));
    let write = |sound: &mut Sound| {
        sound.prepare(mode, false).unwrap();
        sound
            .output
            .write(48000.0, &[StereoSample { left: 1, right: 1 }; 800])
            .unwrap();
    };
    for _ in 0..3 {
        write(&mut sound);
    }
    assert!(sound.backpressured(now));
    for _ in 0..3 {
        callback(&mut [0.0; 512]);
    }
    assert!(!sound.backpressured(now));
    // A few callbacks aren't evidence the device is draining continuously.
    for i in 1..=5 {
        if !sound.backpressured(now + Duration::from_millis(17 * i)) {
            write(&mut sound);
        }
    }
    assert_eq!(sound.pressure.waits, 2);
    callback(&mut [0.0; 512]);
    assert_eq!(sound.output.stats().dropped, 0);
}

#[test]
fn a_single_opening_burst_can_drain_without_reader_trimming() {
    let (output, mut callback) = Output::simulated(48000.0, 48000, 32).unwrap();
    let mode = AvInfo {
        sample_rate_hz: 48000.0,
        frames_per_second: 60.0,
        ..MODE
    };
    let mut sound = Sound::new(output, mode);
    let now = Instant::now();
    sound.prepare(mode, false).unwrap();
    sound
        .output
        .write(48000.0, &[StereoSample { left: 1, right: 1 }; 5400])
        .unwrap();
    // A single step can exceed the trim threshold before the host can wait.
    callback(&mut [0.0; 512]);
    assert_eq!(sound.output.stats().dropped, 0);
    assert!(sound.backpressured(now));
    for i in 1..20 {
        callback(&mut [0.0; 512]);
        if !sound.backpressured(now + Duration::from_millis(i * 6)) {
            break;
        }
    }
    let stats = sound.output.stats();
    assert!(stats.queued <= stats.target && stats.running);
    assert_eq!((stats.dropped, stats.underruns), (0, 0));
}

#[test]
fn timeout_restores_trimming_and_only_playback_rearms_pressure() {
    let (output, mut callback) = Output::simulated(MODE.sample_rate_hz, 8000, 32).unwrap();
    let mut sound = Sound::new(output, MODE);
    sound.prepare(MODE, false).unwrap();
    let burst = [StereoSample { left: 1, right: 1 }; 800];
    sound.output.write(MODE.sample_rate_hz, &burst).unwrap();
    let now = Instant::now();
    assert!(sound.backpressured(now));
    assert!(sound.backpressured(now + Duration::from_millis(499)));
    let timeout = now + Duration::from_millis(500);
    assert!(!sound.backpressured(timeout));
    sound.output.write(MODE.sample_rate_hz, &burst).unwrap();
    assert!(!sound.backpressured(timeout + Duration::from_secs(1)));
    assert_eq!(sound.pressure.timeouts, 1);
    callback(&mut [0.0; 128]);
    let stats = sound.output.stats();
    assert!(stats.running && stats.skipped > 0);
    assert_eq!(stats.dropped, stats.skipped);
    assert_eq!(stats.startup_dropped, stats.dropped);
    assert_eq!(stats.first_drop_after, Some(0));
    let recovered = timeout + Duration::from_secs(2);
    assert!(!sound.backpressured(recovered));
    sound.output.write(MODE.sample_rate_hz, &burst).unwrap();
    assert!(sound.backpressured(recovered));
    assert!(!sound.backpressured(recovered + Duration::from_millis(125)));
    assert_eq!(sound.pressure.timeouts, 2);
}

#[test]
fn a_silent_first_callback_can_release_a_primed_producer_for_more_input() {
    let (output, mut callback) = Output::simulated(MODE.sample_rate_hz, 8000, 32).unwrap();
    let mut sound = Sound::new(output, MODE);
    sound.prepare(MODE, false).unwrap();
    let batch = [StereoSample { left: 1, right: 1 }; 800];
    sound.output.write(MODE.sample_rate_hz, &batch).unwrap();
    let now = Instant::now();
    assert!(sound.backpressured(now));
    let mut block = [1.0; 640];
    callback(&mut block);
    assert_eq!(block, [0.0; 640]);
    assert!(!sound.backpressured(now));
    let stats = sound.output.stats();
    assert_eq!((stats.callbacks, stats.played, stats.target), (1, 0, 480));
    sound.output.write(MODE.sample_rate_hz, &batch).unwrap();
    assert!(sound.backpressured(now));
    drop(callback);
    assert!(!sound.backpressured(now));
    assert!(sound.prepare(MODE, false).is_err());
}

#[test]
fn oversized_step_after_playback_drains_at_device_speed_without_timing_out() {
    let (output, mut callback) = Output::simulated(48000.0, 48000, 32).unwrap();
    let mode = AvInfo {
        sample_rate_hz: 48000.0,
        frames_per_second: 60.0,
        ..MODE
    };
    let mut sound = Sound::new(output, mode);
    let batch = [StereoSample {
        left: 4096,
        right: -4096,
    }; 800];
    sound.prepare(mode, false).unwrap();
    for _ in 0..3 {
        sound.output.write(48000.0, &batch).unwrap();
    }
    let mut block = [0.0; 960];
    callback(&mut block);
    let now = Instant::now();
    assert!(!sound.backpressured(now));
    // Many writes in one step: no opportunity for the host to wait between them.
    sound.prepare(mode, false).unwrap();
    for _ in 0..16 {
        sound.output.write(48000.0, &batch).unwrap();
    }
    assert_eq!(sound.output.stats().dropped, 0);
    for i in 0..=32 {
        if !sound.backpressured(now + Duration::from_millis(i * 10)) {
            break;
        }
        callback(&mut block);
        assert!(block[0] > 0.12 && block[1] < -0.12);
    }
    let stats = sound.output.stats();
    assert!(stats.played > 13000 && stats.queued < stats.target);
    assert_eq!(
        (stats.dropped, stats.underruns, sound.pressure.timeouts),
        (0, 0, 0)
    );
}
