//! ROM-free release probes. Compare on the same idle machine, not in CI.
use retroflux_dsp::{StereoQueue, floor_pcm, round_shift};
use std::{hint::black_box, time::Instant};

const PAIRS: usize = 800;
const STEPS: usize = 10_000;

fn probe(name: &str, mut step: impl FnMut() -> i64) {
    for _ in 0..100 {
        black_box(step());
    }
    let start = Instant::now();
    let mut checksum = 0_i64;
    for _ in 0..STEPS {
        checksum = checksum.wrapping_add(black_box(step()));
    }
    let ns = start.elapsed().as_nanos() as f64 / (STEPS * PAIRS) as f64;
    println!("{name}: {ns:.3} ns/pair checksum={checksum}");
}

fn checksum(batch: &[[i16; 2]]) -> i64 {
    batch
        .iter()
        .map(|&[l, r]| i64::from(l) - i64::from(r))
        .sum()
}

fn main() {
    let input: [i32; PAIRS] = std::array::from_fn(|i| (i as i32).wrapping_mul(0x61c88647));
    let wide = input.map(|x| [x, x.rotate_left(13)]);
    let pairs = input.map(|x| [x as i16, (x >> 16) as i16]);
    probe("Q15 floor", || {
        black_box(&wide)
            .iter()
            .map(|&[l, r]| i64::from(floor_pcm::<15>(l)) + i64::from(floor_pcm::<15>(r)))
            .sum()
    });
    probe("Q16 nearest", || {
        black_box(&input)
            .iter()
            .map(|&x| round_shift::<16>(x.into()) + round_shift::<16>(i64::from(x) * 3))
            .sum()
    });
    let mut queue = StereoQueue::<2048>::default();
    let mut frame = Vec::with_capacity(PAIRS);
    probe("frame via iterator", || {
        for &pair in black_box(&pairs) {
            assert!(queue.try_push(pair));
        }
        frame.clear();
        frame.extend(queue.drain(PAIRS));
        checksum(black_box(&frame))
    });
    probe("frame via slice", || {
        for &pair in black_box(&pairs) {
            assert!(queue.try_push(pair));
        }
        frame.clear();
        queue.drain_batch(|batch| frame.extend_from_slice(batch));
        checksum(black_box(&frame))
    });
    probe("whole batch", || {
        for &pair in black_box(&pairs) {
            assert!(queue.try_push(pair));
        }
        queue.drain_batch(|batch| checksum(black_box(batch)))
    });
    probe("stereo staging", || {
        for &pair in black_box(&pairs) {
            assert!(queue.try_push(pair));
        }
        black_box(queue.as_slices());
        queue
            .drain(PAIRS)
            .map(|[l, r]| i64::from(l) - i64::from(r))
            .sum()
    });
}
