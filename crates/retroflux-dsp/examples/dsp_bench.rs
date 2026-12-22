//! ROM-free release workloads. See docs/dsp.md for the paired comparison.
use blake3::Hasher;
use retroflux_dsp::{StereoQueue, floor_pcm, low_pass_q16, round_shift, wrapping_round_shift};
use serde_json::json;
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};
use std::{alloc::System, hint::black_box, time::Instant};

#[global_allocator]
static ALLOC: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const PAIRS: usize = 800;
const STEPS: usize = 32_000;
const CAP: usize = 1024;
type Pair = [i16; 2];

// Every step starts at the same logical boundary. Observe the complete output
// before and after timing, without charging the hot path for hashing or copies.
fn submit(batch: &[Pair], digest: Option<&mut Hasher>) {
    let samples = black_box(batch);
    if let Some(hash) = digest {
        for sample in samples.as_flattened() {
            hash.update(&sample.to_le_bytes());
        }
    }
}

fn digest(step: &mut impl FnMut(Option<&mut Hasher>)) -> blake3::Hash {
    let mut hash = Hasher::new();
    step(Some(&mut hash));
    hash.finalize()
}

fn probe(name: &str, pairs: usize, mut step: impl FnMut(Option<&mut Hasher>)) {
    let expected = digest(&mut step);
    for _ in 0..100 {
        step(None);
    }
    let region = Region::new(ALLOC);
    let start = Instant::now();
    for _ in 0..STEPS {
        step(None);
    }
    let elapsed = start.elapsed().as_nanos();
    let stats = region.change();
    assert_eq!(digest(&mut step), expected, "unstable output: {name}");
    assert_eq!(
        (stats.allocations, stats.reallocations, stats.deallocations),
        (0, 0, 0),
        "steady-state allocation: {name}"
    );
    println!(
        "{}",
        json!({
            "name": name, "pairs": pairs * STEPS, "elapsed_ns": elapsed,
            "digest": expected.to_hex().as_str(), "allocations": stats.allocations,
            "reallocations": stats.reallocations, "deallocations": stats.deallocations,
        })
    );
}

fn input(i: usize) -> [i32; 2] {
    let x = (i as i32).wrapping_mul(0x61c88647);
    [x, x.rotate_left(13)]
}

fn pair(i: usize) -> Pair {
    input(i).map(|x| (x >> 16) as i16)
}

fn arithmetic(name: &str, convert: impl Fn(i32) -> i64) {
    let values: [_; PAIRS] = std::array::from_fn(input);
    let mut output = [[0; 2]; PAIRS];
    probe(name, PAIRS, |hash| {
        for (out, &value) in output.iter_mut().zip(black_box(&values)) {
            *out = value.map(&convert);
        }
        let samples = black_box(&output);
        if let Some(hash) = hash {
            for x in samples.as_flattened() {
                hash.update(&x.to_le_bytes());
            }
        }
    });
}

// Historical synthetic dependency with wrapping output. Keep its digest stable.
fn feedback() {
    let values: [_; PAIRS] = std::array::from_fn(|i| i64::from(input(i)[0]));
    let mut output = [[0; 2]; PAIRS];
    probe("feedback", PAIRS, |hash| {
        let (mut slow, mut fast) = (0, 0);
        for (out, &x) in output.iter_mut().zip(black_box(&values)) {
            slow += round_shift::<16>((x - slow) * 32);
            fast += round_shift::<16>((x - slow - fast) * 128);
            *out = [round_shift::<16>(x - slow - fast) as i16; 2];
        }
        submit(&output, hash);
    });
}

// NES-style post-mix feedback, including the wide multiply, polarity and
// final saturation. No chip timing, waveform generation or FIR in this probe.
fn mixer_feedback() {
    let values: [_; PAIRS] = std::array::from_fn(|i| i64::from(input(i)[0] >> 16));
    let mut output = [[0; 2]; PAIRS];
    probe("mixer-feedback", PAIRS, |hash| {
        let (mut first, mut second) = (0, 0);
        for (out, &level) in output.iter_mut().zip(black_box(&values)) {
            let x = level * 175_964;
            first += round_shift::<16>((x - first) * 128);
            second += round_shift::<16>((x - first - second) * 32);
            let sample = round_shift::<16>(first - x + second);
            *out = [sample.clamp(-32768, 32767) as i16; 2];
        }
        submit(&output, hash);
    });
}

// Stereo feedback with either a fixed 60% pole or a setting read
// at runtime. Include the whole output in the digest, not just final history.
fn low_pass<const FIXED: bool>(name: &str) {
    let values: [_; PAIRS] = std::array::from_fn(pair);
    let mut output = [[0; 2]; PAIRS];
    probe(name, PAIRS, |hash| {
        let keep = if FIXED { 39321 } else { black_box(39321) };
        let mut history = [0; 2];
        for (out, &input) in output.iter_mut().zip(black_box(&values)) {
            for side in 0..2 {
                history[side] = low_pass_q16(history[side], input[side], keep);
            }
            *out = history;
        }
        submit(&output, hash);
    });
}

#[derive(Clone, Copy)]
enum Drain {
    Iterator,
    Copy,
    Borrow,
}

fn frame(name: &str, mode: Drain) {
    let mut queue = StereoQueue::<2048>::default();
    let mut frame = Vec::with_capacity(PAIRS);
    let pairs: [_; PAIRS] = std::array::from_fn(pair);
    probe(name, PAIRS, |hash| {
        for &p in black_box(&pairs) {
            assert!(queue.try_push(p));
        }
        frame.clear();
        match mode {
            Drain::Iterator => frame.extend(queue.drain(PAIRS)),
            Drain::Copy => queue.drain_batch(|batch| frame.extend_from_slice(batch)),
            Drain::Borrow => return queue.drain_batch(|batch| submit(batch, hash)),
        }
        submit(&frame, hash);
    });
}

#[derive(Clone, Copy)]
enum Pressure {
    Wrap,
    Split,
    KeepOldest,
    KeepLatest,
}

fn pressure(name: &str, mode: Pressure) {
    let mut queue = StereoQueue::<CAP>::default();
    let pairs: [_; CAP + PAIRS] = std::array::from_fn(pair);
    // Count all offered pairs. Partial drain and refill are part of the cost.
    probe(name, pairs.len(), |mut hash| {
        let (initial, extra) = black_box(&pairs).split_at(CAP);
        for &p in initial {
            assert!(queue.try_push(p));
        }
        match mode {
            Pressure::KeepOldest => {
                for &p in extra {
                    assert!(!black_box(queue.try_push(p)));
                }
            }
            Pressure::KeepLatest => {
                for &p in extra {
                    queue.push_latest(p);
                }
            }
            Pressure::Wrap | Pressure::Split => {
                drop(queue.drain(PAIRS));
                for &p in extra {
                    assert!(queue.try_push(p));
                }
            }
        }
        if hash.is_some() && !matches!(mode, Pressure::KeepOldest) {
            assert!(!queue.as_slices().1.is_empty(), "expected wrapped queue");
        }
        if matches!(mode, Pressure::Split) {
            let (head, tail) = queue.as_slices();
            submit(head, hash.as_deref_mut());
            submit(tail, hash);
            queue.clear();
        } else {
            queue.drain_batch(|batch| submit(batch, hash));
        }
    });
}

fn main() {
    let mut cases: [fn(); 15] = [
        || low_pass::<true>("low-pass-fixed"),
        || low_pass::<false>("low-pass-runtime"),
        || arithmetic("saturate-q0", |x| i64::from(floor_pcm::<0>(x >> 15))),
        mixer_feedback,
        || arithmetic("floor-q15", |x| i64::from(floor_pcm::<15>(x))),
        || arithmetic("nearest-q16", |x| round_shift::<16>(x.into())),
        || arithmetic("wrapping-q15", |x| wrapping_round_shift::<15>(x.into())),
        feedback,
        || frame("frame-iterator", Drain::Iterator),
        || frame("frame-copy", Drain::Copy),
        || frame("frame-borrow", Drain::Borrow),
        || pressure("wrapped-batch", Pressure::Wrap),
        || pressure("wrapped-slices", Pressure::Split),
        || pressure("overflow-oldest", Pressure::KeepOldest),
        || pressure("overflow-latest", Pressure::KeepLatest),
    ];
    let rotation = std::env::var("DSP_BENCH_ROTATION")
        .map_or(0, |v| v.parse::<usize>().expect("invalid rotation"));
    let count = cases.len();
    cases.rotate_left(rotation % count);
    for run in cases {
        run();
    }
}
