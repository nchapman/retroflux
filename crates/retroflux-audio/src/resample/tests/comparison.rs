//! Device-free experiments. No alternate filter or bypass in playback builds.
use std::hint::black_box;
use std::time::{Duration, Instant};

use retroflux_runtime::DriftControl;

use super::*;
use crate::queue::queue;

const OUTPUT: u32 = 48_000;

// Keep the shipping converter's chunking, scaling, correction ramps and write path.
// Change only the base length and its corresponding Blackman-Harris cutoff.
fn shorter(rate: u32) -> Converter {
    let mut converter = Converter::new(rate.into(), OUTPUT).unwrap();
    let ratio = f64::from(OUTPUT) / f64::from(rate);
    let window = WindowFunction::BlackmanHarris;
    let length = (64.0 / ratio.min(1.0)).ceil() as usize;
    let cutoff = calculate_cutoff::<f64>(64, window) * (1.0 - MAX_CORRECTION);
    let params = SincInterpolationParameters::new(length, window)
        .f_cutoff(cutoff as f32)
        .interpolation(SincInterpolationType::Linear);
    converter.resampler = Async::new_sinc(
        ratio,
        (1.0 / (1.0 - MAX_CORRECTION)).next_up(),
        &params,
        converter.input.len(),
        2,
        FixedAsync::Input,
    )
    .unwrap();
    converter
        .output
        .resize(converter.resampler.output_frames_max(), [0.0; 2]);
    converter
}

#[test]
fn compare_band_edge_and_folded_tone() {
    // 25 kHz at 96 kHz folds to 23 kHz on the output clock.
    for (rate, wanted_hz, source_hz, unwanted_hz) in [
        (96000, 20000.0, 25000.0, 23000.0),
        // The first image of 14 kHz at the GB/GBA source rate.
        (32768, 14000.0, 14000.0, 18768.0),
    ] {
        let input = tones(rate as usize, rate as usize / 4, wanted_hz, source_hz);
        for (name, mut converter, min_gain) in [
            (
                "current",
                Converter::new(rate.into(), OUTPUT).unwrap(),
                0.99,
            ),
            ("short", shorter(rate), 0.6),
        ] {
            let frames = collect(&mut converter, &input);
            // 125 ms gives whole cycles for all four output bins.
            let steady = &frames[frames.len() - 6000..];
            let wanted = amplitude(steady, 0, wanted_hz, OUTPUT) / 0.5;
            let unwanted = amplitude(steady, 1, unwanted_hz, OUTPUT) / 0.25;
            println!(
                "{name}: {wanted_hz} Hz {:.3} dB, {source_hz} → {unwanted_hz} Hz {:.1} dB",
                20.0 * wanted.log10(),
                20.0 * unwanted.log10()
            );
            assert!(
                (min_gain..1.001).contains(&wanted),
                "{rate} {name}: {wanted}"
            );
            assert!(unwanted < 0.001, "{rate} {name}: {unwanted}");
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Path {
    Current,
    Short,
    LockedCopy,
}

fn trial(rate: u32, device_hz: u32, path: Path, input: &[StereoSample]) -> (f64, usize) {
    let mut converter = match path {
        Path::Current => Some(Converter::new(rate.into(), OUTPUT).unwrap()),
        Path::Short => Some(shorter(rate)),
        Path::LockedCopy => {
            assert_eq!((rate, device_hz), (OUTPUT, OUTPUT));
            None
        }
    };
    let (mut writer, mut reader) = queue(OUTPUT, 32, 1.0);
    writer.set_period(800);
    let mut control = DriftControl::default();
    let mut block = [0.0f32; 512];
    let mut direct = [[0.0; 2]; 800];
    let mut depth = 0;
    let duration = |frames: usize| Duration::from_secs_f64(frames as f64 / f64::from(OUTPUT));
    const SECONDS: u32 = 30;
    let start = Instant::now();
    for step in 0..SECONDS * 60 {
        let stats = writer.stats();
        depth += stats.queued;
        let offset = |n| (n * rate / 60) as usize;
        let n = step % 60;
        let samples = black_box(&input[offset(n)..offset(n + 1)]);
        if let Some(converter) = &mut converter {
            let correction = if stats.running && device_hz != OUTPUT {
                control.update(
                    duration(stats.queued),
                    duration(stats.target),
                    duration(800),
                )
            } else {
                0.0
            };
            converter.set_correction(correction).unwrap();
            converter
                .write(samples, |frames| writer.write(frames))
                .unwrap();
        } else {
            for (frame, sample) in direct.iter_mut().zip(samples) {
                *frame = [
                    f32::from(sample.left) / 32768.0,
                    f32::from(sample.right) / 32768.0,
                ];
            }
            writer.write(&direct);
        }
        let callbacks = |n| n * device_hz / (60 * 256);
        for _ in callbacks(step)..callbacks(step + 1) {
            reader.render(&mut block, 2);
            black_box(&block);
        }
    }
    let ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(SECONDS);
    let stats = writer.stats();
    assert_eq!((stats.dropped, stats.underruns), (0, 0), "{stats:?}");
    assert!(stats.running && stats.played > u64::from((SECONDS - 1) * device_hz));
    (ms, depth / (SECONDS as usize * 60))
}

fn median(mut values: [f64; 8]) -> f64 {
    values.sort_by(f64::total_cmp);
    (values[3] + values[4]) / 2.0
}

#[test]
#[ignore = "paired release benchmark; see docs/audio-quality.md"]
fn benchmark_filter_pairs() {
    for (rate, candidate) in [
        (32040, Path::Short),
        (32768, Path::Short),
        (44100, Path::Short),
        (48000, Path::Short),
        (96000, Path::Short),
        (48000, Path::LockedCopy),
    ] {
        let input = tones(rate as usize, rate as usize, 1000.0, 700.0);
        // Only the locked-clock control disables feedback, for both arms.
        let device_hz = if matches!(candidate, Path::LockedCopy) {
            OUTPUT
        } else {
            48048
        };
        let run = |path| trial(rate, device_hz, path, &input);
        let mut pairs = [(0.0, 0.0); 8];
        let mut depths = (0, 0);
        for (i, pair) in pairs.iter_mut().enumerate() {
            let (a, b) = if i % 2 == 0 {
                (run(Path::Current), run(candidate))
            } else {
                let b = run(candidate);
                (run(Path::Current), b)
            };
            *pair = (a.0, b.0);
            depths.0 += a.1;
            depths.1 += b.1;
        }
        let depths = (depths.0 / pairs.len(), depths.1 / pairs.len());
        let changes = pairs.map(|(a, b)| 100.0 * (b / a - 1.0));
        let change = median(changes);
        let mad = median(changes.map(|x| (x - change).abs()));
        println!(
            "{rate} → {OUTPUT} {candidate:?}: {:.3} → {:.3} ms/s, paired {change:+.2}% (MAD {mad:.2} pp), mean pre-step frames {depths:?}",
            median(pairs.map(|p| p.0)),
            median(pairs.map(|p| p.1))
        );
    }
}
