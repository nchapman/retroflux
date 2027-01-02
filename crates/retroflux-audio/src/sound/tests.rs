use retroflux_core::{Control, Geometry, InputSource, VideoFrame, VideoSink};
use retroflux_runtime::PlaybackClock;

use super::*;
use retroflux_test_host::AudioRecorder;

struct Unused;

impl InputSource for Unused {
    fn poll(&mut self) {}
    fn state(&self, _: u32, _: Control) -> i16 {
        0
    }
}

impl VideoSink for Unused {
    fn submit_frame(&mut self, _: VideoFrame<'_>) {}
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
fn playback_rate_limits_do_not_restrict_the_source_clock() {
    for hz in [4_000, 7_999, 8_000, 192_000, 192_001, 384_000] {
        let mode = AvInfo {
            sample_rate_hz: f64::from(hz),
            ..MODE
        };
        assert!(PlaybackClock::default().configure(mode));
        let supported = matches!(hz, 8_000 | 192_000);
        assert_eq!(
            Output::simulated(mode.sample_rate_hz, 48_000, 32).is_ok(),
            supported
        );
        assert_eq!(Output::simulated(48_000.0, hz, 32).is_ok(), supported);

        let rate = Cell::new(MODE.sample_rate_hz);
        let mut clock = PlaybackClock::default();
        assert!(clock.configure(MODE));
        let mut modes = Modes {
            rate: &rate,
            clock: &mut clock,
        };
        assert_eq!(modes.configure(mode), supported);
        let expected = if supported { mode } else { MODE };
        assert_eq!(clock.current(), Some(expected));
        assert_eq!(rate.get(), expected.sample_rate_hz);
    }
}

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
    let mut count = AudioRecorder::default();
    let mut samples = Samples {
        opening: &mut Opening::default(),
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
    let mut sound = Sound::new(output, MODE);
    let mut probe = Probe::default();
    let mut observe = || {
        let (result, failure) = sound.step(
            &mut probe,
            Host {
                video: &mut Unused,
                audio: &mut AudioRecorder::default(),
                input: &mut Unused,
                av: &mut PlaybackClock::default(),
            },
            MODE,
            false,
        );
        result.unwrap();
        (probe.0.take(), failure)
    };
    let (buffer, failure) = observe();
    assert!(failure.is_none());
    let buffer = buffer.unwrap();
    assert_eq!(buffer.rate_hz, 8000);
    assert_eq!(buffer.queued, stats.queued);
    assert_eq!(buffer.capacity, stats.capacity);
    assert!(buffer.running);
    drop(callback);
    assert!(matches!(observe(), (None, Some(SoundError::Prepare(_)))));
}

#[test]
fn conversion_failure_preserves_the_source_and_session_error() {
    struct Failing;
    impl Session for Failing {
        type Error = &'static str;

        fn step(&mut self, host: &mut Host<'_>) -> Result<Step, Self::Error> {
            assert_eq!(host.audio.write_samples(&BURST), BURST.len());
            Err("session failed")
        }
    }

    let (output, _callback) = Output::simulated(MODE.sample_rate_hz, 8000, 32).unwrap();
    let mut sound = Sound::new(output, MODE);
    let mut recorded = AudioRecorder::default();
    let (result, failure) = sound.step(
        &mut Failing,
        Host {
            video: &mut Unused,
            audio: &mut recorded,
            input: &mut Unused,
            av: &mut PlaybackClock::default(),
        },
        AvInfo {
            sample_rate_hz: 7999.0,
            ..MODE
        },
        false,
    );
    assert_eq!(result, Err("session failed"));
    assert!(matches!(failure, Some(SoundError::Conversion(_))));
    assert_eq!(recorded.samples(), BURST);
}

#[test]
fn pausing_discards_buffered_sound_before_the_next_callback() {
    let (output, mut callback) = Output::simulated(MODE.sample_rate_hz, 8000, 32).unwrap();
    let mut sound = Sound::new(output, MODE);
    let mut core = Tone { step: 0 };
    for _ in 0..3 {
        let (result, failure) = sound.step(
            &mut core,
            Host {
                video: &mut Unused,
                audio: &mut AudioRecorder::default(),
                input: &mut Unused,
                av: &mut PlaybackClock::default(),
            },
            MODE,
            false,
        );
        result.unwrap();
        assert!(failure.is_none());
    }
    let mut block = [0.0f32; 128];
    callback(&mut block);
    assert!(block.iter().any(|&s| s != 0.0));
    assert!(sound.stats().output.queued > 0);
    let last = block[126];
    sound.pause();
    callback(&mut block);
    assert!(block[0] > last * 0.95 && block[0] < last);
    assert_eq!(block[1], -block[0]);
    assert_eq!(&block[78..], &[0.0; 50]);
    for _ in 0..20 {
        callback(&mut block);
        assert_eq!(block, [0.0; 128]);
    }
    assert_eq!(sound.stats().output.queued, 0);
    assert_eq!(sound.stats().output.underruns, 0);
}

#[test]
fn final_close_requests_a_tail_but_does_not_require_another_callback() {
    let (done, closed) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let (output, mut render) = Output::simulated(MODE.sample_rate_hz, 8000, 32).unwrap();
        let mut sound = Sound::new(output, MODE);
        sound.prepare(MODE, false).unwrap();
        let tone = [StereoSample {
            left: 8192,
            right: 0,
        }; 1600];
        sound.output.write(MODE.sample_rate_hz, &tone).unwrap();
        let mut block = [0.0; 256];
        render(&mut block);
        assert!(sound.stats().output.running && block[254] > 0.24);
        // Keep the reader alive but make no further progress during close.
        sound.close();
        done.send(()).unwrap();
        render(&mut block);
        assert!(block[0] > 0.23 && block[0] < 0.25);
        assert_eq!(&block[78..], &[0.0; 178]);
    });
    closed.recv_timeout(Duration::from_secs(1)).unwrap();
    worker.join().unwrap();
}

#[test]
fn rapid_pause_releases_pressure_and_ramps_only_fresh_audio() {
    for rate in [8_000, 48_000] {
        let (output, mut render) = Output::simulated(rate as f64, rate, 16).unwrap();
        let mut sound = Sound::new(output, MODE);
        let mode = AvInfo {
            sample_rate_hz: rate as f64,
            ..MODE
        };
        sound.prepare(mode, false).unwrap();
        let ramp = rate as usize / 200; // 5 ms at the device rate.
        let write = |sound: &mut Sound, left| {
            let samples = vec![StereoSample { left, right: 0 }; ramp * 18 + 1];
            sound.output.write(rate as f64, &samples).unwrap();
        };
        write(&mut sound, 8192);
        let mut block = vec![0.0; ramp];
        for _ in 0..4 {
            render(&mut block);
        }
        assert!(sound.pressure_delay(Instant::now()).is_some());
        sound.pause();
        assert!(sound.pressure_delay(Instant::now()).is_none());
        sound.prepare(mode, false).unwrap();
        assert_eq!(sound.stats().correction, 0.0);
        // Resume before the reader has seen the flush. The old FIFO must
        // never supply the tail, even across several device callbacks.
        write(&mut sound, -8192);
        for half in 0..2 {
            render(&mut block);
            for (i, pair) in block.as_chunks::<2>().0.iter().enumerate() {
                let frame = half * ramp / 2 + i + 1;
                let expected = 0.25 * (1.0 - frame as f32 / ramp as f32);
                assert!((pair[0] - expected).abs() < 0.001);
                assert_eq!(pair[1], 0.0);
            }
        }
        // Compare against a clean converter, including its startup delay.
        let (output, mut reference) = Output::simulated(rate as f64, rate, 16).unwrap();
        let mut clean = Sound::new(output, MODE);
        write(&mut clean, -8192);
        let mut expected = vec![0.0; ramp];
        for half in 0..8 {
            render(&mut block);
            reference(&mut expected);
            for (i, (&actual, &fresh)) in block.iter().zip(&expected).enumerate() {
                let frame = half * ramp / 2 + i / 2 + 1;
                let gain = (frame as f32 / ramp as f32).min(1.0);
                assert!((actual - fresh * gain).abs() < 0.00001);
            }
        }
        assert!((block[ramp - 2] + 0.25).abs() < 0.001);
        assert_eq!(sound.stats().output.underruns, 0);
    }
}

#[test]
fn accumulated_lateness_keeps_playing_through_a_deadline_rebase() {
    // A slightly slower display accumulates three frames of lateness
    // without a single long frame. Check actual samples: re-priming with
    // silence doesn't count as an underrun.
    let mode = AvInfo {
        frames_per_second: 60.,
        sample_rate_hz: 48000.,
        ..MODE
    };
    let mut clock = PlaybackClock::default();
    assert!(clock.configure(mode));
    let (output, mut render) = Output::simulated(48000., 48000, 32).unwrap();
    let mut sound = Sound::new(output, mode);
    let tone = [StereoSample {
        left: 8192,
        right: -8192,
    }; 800];
    let start = Instant::now();
    let mut next_callback = 0_u64;
    let mut block = [0.; 4096];
    let mut playing = false;
    let mut rebases = 0;
    for step in 0..720 {
        let elapsed = Duration::from_secs_f64(step as f64 / 59.73);
        let now = start + elapsed;
        while Duration::from_secs_f64(next_callback as f64 / 48000.) <= elapsed {
            render(&mut block);
            if playing {
                assert!(
                    block.iter().all(|s| s.abs() > 0.2),
                    "gap at step {step}: {:?}",
                    sound.stats()
                );
            }
            playing |= sound.stats().output.running;
            next_callback += 2048;
        }
        let late = clock.lateness(now);
        sound.prepare(mode, clock.stalled(now)).unwrap();
        sound.output.write(mode.sample_rate_hz, &tone).unwrap();
        let deadline = clock.next_deadline(now).unwrap();
        if late > Duration::from_millis(50) && deadline > now {
            rebases += 1;
        }
    }
    assert!(playing);
    assert_eq!(rebases, 1);
    assert_eq!(sound.stats().output.underruns, 0);
}

#[test]
fn closed_loop_recovers_from_starvation_and_keeps_native_time_through_device_loss() {
    // At ±1000 ppm an uncompensated queue would shift by 50 ms in this run.
    for device_rate in [7992.0, 8008.0] {
        run_drifting_device(device_rate);
    }
}

fn run_drifting_device(device_rate: f64) {
    let mut clock = PlaybackClock::default();
    assert!(clock.configure(MODE));
    let (output, mut callback) = Output::simulated(MODE.sample_rate_hz, 8000, 32).unwrap();
    let mut sound = Sound::new(output, MODE);
    let mut core = Tone { step: 0 };
    let mut count = AudioRecorder::default();
    let start = Instant::now();
    let mut deadline = start;
    let mut next_callback = 0.0;
    let mut block = [0.0f32; 128];
    let mut step = |clock: &mut PlaybackClock, sound: &mut Sound, now| {
        let mode = clock.current().unwrap();
        let stalled = clock.stalled(now);
        let (result, failure) = sound.step(
            &mut core,
            Host {
                video: &mut Unused,
                audio: &mut count,
                input: &mut Unused,
                av: clock,
            },
            mode,
            stalled,
        );
        result.unwrap();
        (clock.next_deadline(now).unwrap(), failure)
    };
    for i in 0..2500 {
        let now = if i == 300 {
            deadline + Duration::from_millis(100)
        } else {
            deadline
        };
        while next_callback < now.duration_since(start).as_secs_f64() {
            callback(&mut block);
            next_callback += 64.0 / device_rate;
        }
        assert!(sound.pressure_delay(now).is_none());
        let (next, failure) = step(&mut clock, &mut sound, now);
        assert!(failure.is_none());
        deadline = next;
        let stats = sound.stats().output;
        assert_eq!(stats.underruns, u64::from(i >= 300));
        assert_eq!(stats.dropped, 0);
        if i == 300 {
            assert_eq!(sound.stats().correction, 0.0);
        }
        if i == 305 || i > 2400 {
            assert!(stats.running);
            assert!(block[0] > 0.12 && block[1] < -0.12);
        }
    }
    let drift = device_rate / 8000.0 - 1.0;
    assert!((sound.stats().correction - drift).abs() < 0.0003);
    drop(callback);
    let (deadline, failure) = step(&mut clock, &mut sound, deadline);
    assert!(matches!(failure, Some(SoundError::Prepare(_))));
    assert_eq!(core.step, 2501);
    assert_eq!(count.samples().len(), 100 * 320 + 240 + 2400 * 160);
    assert_eq!(deadline, start + Duration::from_millis(2501 * 20 + 100));
}

#[test]
fn audio_rate_tracking_preserves_host_notifications() {
    struct Notifications;
    impl AvSink for Notifications {
        fn configure(&mut self, _: AvInfo) -> bool {
            true
        }
        fn message(&mut self, text: &str, frames: u32) -> bool {
            (text, frames) == ("save complete", 90)
        }
    }
    let mut modes = Modes {
        rate: &Cell::new(48_000.0),
        clock: &mut Notifications,
    };
    assert!(modes.message("save complete", 90));
}

#[test]
fn audio_rate_tracking_forwards_rumble_to_the_host() {
    use retroflux_core::RumbleMotor;
    let mut history = retroflux_test_host::AvHistory::with_rumble();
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
fn opening_silence_does_not_prime_or_delay_the_first_signal() {
    const ZERO: StereoSample = StereoSample { left: 0, right: 0 };
    struct Audio<'a>(&'a [StereoSample]);
    impl Session for Audio<'_> {
        type Error = ();
        fn step(&mut self, host: &mut Host<'_>) -> Result<Step, ()> {
            for chunk in self.0.chunks(512) {
                assert_eq!(host.audio.write_samples(chunk), chunk.len());
            }
            Ok(Step::Continue)
        }
    }
    let (output, mut callback) = Output::simulated(48000.0, 48000, 32).unwrap();
    let mode = AvInfo {
        sample_rate_hz: 48000.0,
        frames_per_second: 60.0,
        ..MODE
    };
    let mut sound = Sound::new(output, mode);
    let mut count = AudioRecorder::default();
    let mut run = |sound: &mut Sound, samples: &[StereoSample]| {
        let (result, failure) = sound.step(
            &mut Audio(samples),
            Host {
                video: &mut Unused,
                audio: &mut count,
                input: &mut Unused,
                av: &mut PlaybackClock::default(),
            },
            mode,
            false,
        );
        result.unwrap();
        assert!(failure.is_none());
    };
    // A burst followed by several long, video-only boot steps.
    run(&mut sound, &[ZERO; 12000]);
    assert!(sound.pressure_delay(Instant::now()).is_none());
    let mut block = [1.0; 1024];
    for _ in 0..60 {
        callback(&mut block);
        assert_eq!(block, [0.0; 1024]);
    }
    // Don't lose even a single quiet sample on just one channel, or trim
    // subsequent silence between sounds. Both must reach the converter.
    let mut opening = [ZERO; 2048];
    opening[1535].right = 1;
    run(&mut sound, &opening);
    // Even a short signal at the end of an otherwise silent step must
    // prime the stream, with its timing intact across write boundaries.
    assert!(sound.output.stats().queued >= 1800);
    callback(&mut block);
    assert_eq!(block, [0.0; 1024]);
    run(&mut sound, &[ZERO; 1600]);
    let stats = sound.output.stats();
    assert_eq!(count.samples().len(), 12000 + 2048 + 1600);
    assert_eq!((stats.played, stats.underruns, stats.dropped), (512, 0, 0));
    assert!((2900..=3136).contains(&stats.queued), "{stats:?}");
    callback(&mut block);
    assert_eq!(block, [0.0; 1024]);
    let mut tail = [0.0; 2048];
    callback(&mut tail);
    assert!(tail.as_chunks::<2>().0.iter().any(|pair| pair[1] != 0.0));
}

#[test]
fn opening_silence_is_not_replayed_at_a_new_sample_rate() {
    let (mut output, mut callback) = Output::simulated(8000.0, 48000, 32).unwrap();
    let mut opening = Opening::default();
    opening
        .write(
            &mut output,
            8000.0,
            &[StereoSample { left: 0, right: 0 }; 1200],
        )
        .unwrap();
    opening
        .write(
            &mut output,
            48000.0,
            &[StereoSample {
                left: 4096,
                right: 0,
            }; 2048],
        )
        .unwrap();
    let mut block = [0.0; 1024];
    callback(&mut block);
    assert!(block[510] > 0.1, "signal delayed by old-rate samples");
    assert_eq!(opening.silent, 1200);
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
    assert!(sound.pressure_delay(now).is_none());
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
    assert!(sound.pressure_delay(now).is_some());
    for _ in 0..3 {
        callback(&mut [0.0; 512]);
    }
    assert!(sound.pressure_delay(now).is_none());
    // A few callbacks aren't evidence the device is draining continuously.
    for i in 1..=5 {
        if sound
            .pressure_delay(now + Duration::from_millis(17 * i))
            .is_none()
        {
            write(&mut sound);
        }
    }
    assert_eq!(sound.stats().waits, 2);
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
    assert!(sound.pressure_delay(now).is_some());
    for i in 1..20 {
        callback(&mut [0.0; 512]);
        if sound
            .pressure_delay(now + Duration::from_millis(i * 6))
            .is_none()
        {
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
    assert!(sound.pressure_delay(now).is_some());
    assert_eq!(
        sound.pressure_delay(now + Duration::from_millis(499)),
        Some(Duration::from_millis(1))
    );
    let timeout = now + Duration::from_millis(500);
    assert!(sound.pressure_delay(timeout).is_none());
    sound.output.write(MODE.sample_rate_hz, &burst).unwrap();
    assert!(
        sound
            .pressure_delay(timeout + Duration::from_secs(1))
            .is_none()
    );
    assert_eq!(sound.stats().timeouts, 1);
    callback(&mut [0.0; 128]);
    let stats = sound.output.stats();
    assert!(stats.running && stats.skipped > 0);
    assert_eq!(stats.dropped, stats.skipped);
    assert_eq!(stats.startup_dropped, stats.dropped);
    assert_eq!(stats.first_drop_after, Some(0));
    let recovered = timeout + Duration::from_secs(2);
    assert!(sound.pressure_delay(recovered).is_none());
    sound.output.write(MODE.sample_rate_hz, &burst).unwrap();
    assert!(sound.pressure_delay(recovered).is_some());
    assert!(
        sound
            .pressure_delay(recovered + Duration::from_millis(125))
            .is_none()
    );
    assert_eq!(sound.stats().timeouts, 2);
}

#[test]
fn a_silent_first_callback_can_release_a_primed_producer_for_more_input() {
    let (output, mut callback) = Output::simulated(MODE.sample_rate_hz, 8000, 32).unwrap();
    let mut sound = Sound::new(output, MODE);
    sound.prepare(MODE, false).unwrap();
    let batch = [StereoSample { left: 1, right: 1 }; 800];
    sound.output.write(MODE.sample_rate_hz, &batch).unwrap();
    let now = Instant::now();
    assert!(sound.pressure_delay(now).is_some());
    let mut block = [1.0; 640];
    callback(&mut block);
    assert_eq!(block, [0.0; 640]);
    assert!(sound.pressure_delay(now).is_none());
    let stats = sound.output.stats();
    assert_eq!((stats.callbacks, stats.played, stats.target), (1, 0, 480));
    sound.output.write(MODE.sample_rate_hz, &batch).unwrap();
    assert!(sound.pressure_delay(now).is_some());
    drop(callback);
    assert!(sound.pressure_delay(now).is_none());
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
    assert!(sound.pressure_delay(now).is_none());
    // Many writes in one step: no opportunity for the host to wait between them.
    sound.prepare(mode, false).unwrap();
    for _ in 0..16 {
        sound.output.write(48000.0, &batch).unwrap();
    }
    assert_eq!(sound.output.stats().dropped, 0);
    for i in 0..=32 {
        if sound
            .pressure_delay(now + Duration::from_millis(i * 10))
            .is_none()
        {
            break;
        }
        callback(&mut block);
        assert!(block[0] > 0.12 && block[1] < -0.12);
    }
    let stats = sound.output.stats();
    assert!(stats.played > 13000 && stats.queued < stats.target);
    assert_eq!(
        (stats.dropped, stats.underruns, sound.stats().timeouts),
        (0, 0, 0)
    );
}

const BURST: [StereoSample; 1600] = [StereoSample { left: 1, right: 1 }; 1600];

fn timed_out_sound() -> (Sound, impl FnMut(&mut [f32]), Instant) {
    let (output, callback) = Output::simulated(MODE.sample_rate_hz, 8000, 32).unwrap();
    let mut sound = Sound::new(output, MODE);
    let start = Instant::now();
    let timeout = start + Duration::from_millis(500);
    sound.prepare(MODE, false).unwrap();
    sound.output.write(MODE.sample_rate_hz, &BURST).unwrap();
    assert!(sound.pressure_delay(start).is_some());
    assert!(sound.pressure_delay(timeout).is_none());
    (sound, callback, timeout)
}

#[test]
fn a_silent_callback_after_a_flush_rearms_pressure() {
    let (mut sound, mut callback, timeout) = timed_out_sound();
    sound.pause();
    callback(&mut [0.0; 128]);
    assert_eq!(sound.output.stats().played, 0);
    assert!(sound.pressure_delay(timeout).is_none());
    sound.prepare(MODE, false).unwrap();
    sound.output.write(MODE.sample_rate_hz, &BURST).unwrap();
    assert!(sound.pressure_delay(timeout).is_some());
    callback(&mut [0.0; 128]);
    let stats = sound.output.stats();
    assert_eq!((stats.played, stats.dropped), (64, 0));
    assert_eq!((sound.stats().waits, sound.stats().timeouts), (2, 1));
}

#[test]
fn a_callback_returning_during_the_first_fresh_burst_does_not_trim_it() {
    let (mut sound, mut callback, timeout) = timed_out_sound();
    sound.pause();
    assert!(sound.pressure_delay(timeout).is_none());
    sound.prepare(MODE, false).unwrap();
    sound.output.write(MODE.sample_rate_hz, &BURST).unwrap();
    callback(&mut [0.0; 128]);
    let stats = sound.output.stats();
    assert_eq!((stats.played, stats.dropped), (64, 0));
}

#[test]
fn a_callback_on_an_earlier_timeline_does_not_rearm_waits_after_a_flush() {
    let (mut sound, mut callback, timeout) = timed_out_sound();
    sound.pause();
    callback(&mut [0.0; 128]);
    // The stream stops before the next reset. The old acknowledgement
    // must not cause another startup wait on the new timeline.
    sound.soft_reset();
    sound.prepare(MODE, false).unwrap();
    sound.output.write(MODE.sample_rate_hz, &BURST).unwrap();
    assert!(sound.pressure_delay(timeout).is_none());
    assert_eq!(sound.stats().waits, 1);
}

#[test]
fn repeated_flushes_on_a_dead_device_neither_wait_nor_exceed_the_reserve() {
    let (mut sound, _callback, timeout) = timed_out_sound();
    for i in 1..=10 {
        sound.pause();
        assert!(
            sound
                .pressure_delay(timeout + Duration::from_secs(i))
                .is_none()
        );
        sound.prepare(MODE, false).unwrap();
        sound.output.write(MODE.sample_rate_hz, &BURST).unwrap();
    }
    let stats = sound.output.stats();
    assert!(stats.dropped > 0);
    assert!(stats.queued <= stats.capacity && stats.overflow <= stats.rate as usize / 4);
    assert_eq!((sound.stats().waits, sound.stats().timeouts), (1, 1));
}

#[test]
fn only_soft_reset_reopens_silence_elision_and_preserves_the_signal_lead_in() {
    let (output, mut callback) = Output::simulated(16000.0, 16000, 32).unwrap();
    let mut sound = Sound::new(output, MODE);
    let silence = [StereoSample { left: 0, right: 0 }; 1200];
    let tone = [StereoSample {
        left: 4096,
        right: 0,
    }; 1200];
    let write = |s: &mut Sound, samples: &[StereoSample]| {
        s.opening.write(&mut s.output, 16000.0, samples).unwrap();
    };
    sound.prepare(MODE, false).unwrap();
    write(&mut sound, &silence);
    sound.opening.finish_step();
    write(&mut sound, &tone);
    sound.opening.finish_step();
    sound.pause();
    callback(&mut [0.0; 128]);
    write(&mut sound, &silence);
    sound.opening.finish_step();
    assert!(sound.output.stats().queued > 0);
    sound.soft_reset();
    callback(&mut [0.0; 128]);
    write(&mut sound, &silence);
    sound.opening.finish_step();
    assert_eq!(sound.output.stats().queued, 0);
    assert_eq!(sound.stats().silent, 2400);
    write(&mut sound, &silence[..700]);
    write(&mut sound, &tone);
    sound.opening.finish_step();
    let mut actual = [0.0; 1600];
    callback(&mut actual);
    let (mut reference, mut render) = Output::simulated(16000.0, 16000, 32).unwrap();
    reference.set_paced(true);
    reference.prepare(MODE.frames_per_second, 0.0).unwrap();
    reference.write(16000.0, &silence[..700]).unwrap();
    reference.write(16000.0, &tone).unwrap();
    let mut expected = [0.0; 1600];
    render(&mut expected);
    assert!(expected.iter().any(|&sample| sample > 0.1));
    assert_eq!(actual, expected);
    assert_eq!(sound.stats().silent, 2400);
}
