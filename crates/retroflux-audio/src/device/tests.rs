use std::hint::black_box;
use std::time::Instant;

use super::*;

#[cfg(feature = "device")]
#[test]
fn default_alsa_starts_stereo_without_enumerating_formats() {
    let (config, format) = negotiate(
        true,
        || panic!("unexpected format discovery"),
        |config, format| Ok((config, format)),
    )
    .unwrap();
    assert_eq!(config.channels, 2);
    assert_eq!(config.sample_rate, 48_000);
    assert_eq!(config.buffer_size, cpal::BufferSize::Default);
    assert_eq!(format, SampleFormat::F32);
}

#[cfg(feature = "device")]
#[test]
fn rejected_stereo_falls_back_to_the_device_format_once() {
    let mut attempts = Vec::new();
    let rate = negotiate(
        true,
        || {
            Ok(cpal::SupportedStreamConfig::new(
                1,
                44_100,
                cpal::SupportedBufferSize::Unknown,
                SampleFormat::I16,
            ))
        },
        |config, format| {
            attempts.push((config.channels, format));
            if format == SampleFormat::F32 {
                return Err(cpal::Error::from(cpal::ErrorKind::UnsupportedConfig).into());
            }
            Ok(config.sample_rate)
        },
    )
    .unwrap();
    assert_eq!(attempts, [(2, SampleFormat::F32), (1, SampleFormat::I16)]);
    assert_eq!(rate, 44_100);
}

#[cfg(feature = "device")]
#[test]
fn invalid_output_settings_do_not_trigger_a_device_retry() {
    let err = negotiate(
        true,
        || panic!("driver cannot fix invalid latency"),
        |config, _| Output::pair(48_000.0, config.sample_rate, 0, 100).map(|_| ()),
    )
    .unwrap_err();
    assert!(err.to_string().contains("latency"));
}

#[cfg(feature = "device")]
#[test]
fn normal_negotiation_reports_discovery_failure_without_guessing() {
    let err = negotiate(
        false,
        || Err(cpal::ErrorKind::DeviceNotAvailable.into()),
        |_, _| -> Result<()> { panic!("unexpected stream open") },
    )
    .unwrap_err();
    assert_eq!(
        err.downcast_ref::<cpal::Error>().unwrap().kind(),
        cpal::ErrorKind::DeviceNotAvailable
    );
}

#[cfg(feature = "device")]
#[test]
fn rerouted_or_degraded_stream_keeps_playing_until_terminal_device_loss() {
    use cpal::ErrorKind;
    let (mut output, reader) = Output::pair(48000.0, 48000, 32, 100).unwrap();
    for kind in [
        ErrorKind::DeviceChanged,
        ErrorKind::RealtimeDenied,
        ErrorKind::Xrun,
    ] {
        stream_event(&reader.shared, kind);
        assert!(output.prepare(60.0, 0.0).is_ok(), "{kind:?}");
    }
    assert_eq!(output.stats().xruns, 1);
    stream_event(&reader.shared, ErrorKind::DeviceNotAvailable);
    assert!(output.prepare(60.0, 0.0).is_err());
}

#[test]
fn callback_setup_accepts_boundary_settings_but_rejects_out_of_range_requests() {
    for (latency, volume) in [(16, 0), (128, 100)] {
        assert!(Output::pair(48000.0, 48000, latency, volume).is_ok());
    }
    for (latency, volume) in [(15, 50), (129, 50), (32, 101)] {
        assert!(Output::pair(48000.0, 48000, latency, volume).is_err());
    }
}

const SAMPLE: StereoSample = StereoSample {
    left: 8192,
    right: -16384,
};

#[test]
fn mode_switch_keeps_queued_audio_but_resets_filter_and_partial_chunk() {
    let (mut output, mut device) = Output::pair(48000.0, 44100, 32, 100).unwrap();
    output.write(48000.0, &[SAMPLE; 2400]).unwrap();
    let before = output.stats().queued;
    let reversed = StereoSample {
        left: SAMPLE.right,
        right: SAMPLE.left,
    };
    output.write(32768.0, &[reversed; 1638]).unwrap();
    let after = output.stats().queued;
    assert!(before.abs_diff(2205) < 180);
    assert!((after - before).abs_diff(2205) < 180);
    let mut played = vec![0.0f32; 2 * after];
    for chunk in played.chunks_mut(512) {
        device.render(chunk, 2);
    }
    for (i, expected) in [(before / 2, [0.25, -0.5]), (before + 500, [-0.5, 0.25])] {
        assert!((played[i * 2] - expected[0]).abs() < 0.001);
        assert!((played[i * 2 + 1] - expected[1]).abs() < 0.001);
    }
    assert_eq!(output.stats().queued, 0);
    assert_eq!(output.stats().underruns, 0);
}

#[test]
fn paused_device_recovers_near_target_without_slow_drift_correction() {
    for pause in [4, 7, 60] {
        let (mut output, mut device) = Output::pair(48000.0, 48000, 32, 100).unwrap();
        let mut block = [0.0f32; 400];
        for step in 0..(pause + 30) {
            output.prepare(60.0, 0.0).unwrap();
            output.write(48000.0, &[SAMPLE; 800]).unwrap();
            if (10..10 + pause).contains(&step) {
                continue;
            }
            for _ in 0..4 {
                device.render(&mut block, 2);
            }
            if step >= 14 + pause {
                let stats = output.stats();
                assert!(
                    stats.running && stats.queued <= stats.target + 400,
                    "pause {pause}: {stats:?}"
                );
                assert_eq!(stats.underruns, 0);
                assert!(block[0] > 0.24 && block[1] < -0.49);
            }
        }
    }
}

#[test]
fn stall_skips_stale_audio_and_restarts_at_the_new_prime_threshold() {
    let (mut output, mut device) = Output::pair(48000.0, 48000, 16, 100).unwrap();
    output.write(48000.0, &[SAMPLE; 2400]).unwrap();
    let mut out = [0.0f32; 1024];
    device.render(&mut out, 2);
    assert!(output.stats().running);
    output.reset();
    output.prepare(50.0, 0.0).unwrap();
    assert_eq!(output.stats().target, 960 + 512);
    output.write(48000.0, &[SAMPLE; 960]).unwrap();
    device.render(&mut out, 2);
    assert_eq!(out, [0.0; 1024]);
    assert!(!output.stats().running);
    output.write(48000.0, &[SAMPLE; 960]).unwrap();
    device.render(&mut out, 2);
    assert!(output.stats().running);
    assert_eq!(output.stats().underruns, 0);
    drop(device);
    assert!(output.prepare(50.0, 0.0).is_err());
}

#[test]
#[ignore = "release throughput benchmark; run mise run audio:bench"]
fn benchmark_stereo_pipeline() {
    for rate in [32768u32, 44100, 48000, 96000] {
        let (mut output, mut reader) = Output::pair(rate.into(), 48000, 32, 100).unwrap();
        let input = vec![SAMPLE; rate.div_ceil(60) as usize];
        let mut block = [0.0f32; 512];
        let start = Instant::now();
        let steps = 60 * 60;
        for n in 0..steps {
            output.prepare(60.0, 0.0001).unwrap();
            let count = (n + 1) * rate / 60 - n * rate / 60;
            output
                .write(rate.into(), black_box(&input[..count as usize]))
                .unwrap();
            let callbacks = (n + 1) * 800 / 256 - n * 800 / 256;
            for _ in 0..callbacks {
                reader.render(black_box(&mut block), 2);
            }
        }
        let elapsed = start.elapsed().as_secs_f64();
        let stats = output.stats();
        assert_eq!((stats.dropped, stats.underruns), (0, 0));
        println!(
            "{rate} -> 48000 Hz: {:.1} µs/step ({:.0}x real time)",
            elapsed * 1e6 / f64::from(steps),
            60.0 / elapsed
        );
    }
}

#[test]
fn custom_stereo_uses_negotiated_rate_volume_and_stream_lifetime() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut output = Output::custom(32768.0, 48000, 32, 50, 512, |reader| {
        tx.send(reader).unwrap();
        tx
    })
    .unwrap();
    let mut reader = rx.recv().unwrap();
    let mut block = [1; 1024];
    reader.render(&mut block);
    assert_eq!(block, [0; 1024]);
    output.write(32768.0, &[SAMPLE; 1638]).unwrap();
    reader.render(&mut block);
    assert!(block[1000].abs_diff(4096) < 10);
    assert!(block[1001].abs_diff(-8192) < 10);
    assert_eq!(output.stats().played, 512);
    output.reset();
    reader.render(&mut block);
    assert_eq!(block, [0; 1024]);
    assert!(matches!(
        rx.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    ));
    drop(output);
    assert!(matches!(
        rx.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));
}

#[test]
fn custom_output_rejects_invalid_period_before_starting() {
    for frames in [0, 3001] {
        assert!(Output::custom(48000.0, 48000, 32, 100, frames, |_| panic!("started")).is_err());
    }
}
