//! Native SDK throughput, not a hardware correctness test. See tools/bench_compare.py.
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use native_{{crate}}::Core;
use retroflux_sdk::{Content, Step, StereoSample};
use retroflux_test_host::TestHost;

const WARMUP: usize = 30;
const FRAMES: usize = 600;

fn main() {
    // Replace this no-content fixture with an original, deterministic device probe.
    let mut host = TestHost::<Core>::load(Content::None).unwrap();
    let mut elapsed = Duration::ZERO;
    let mut checksum = DefaultHasher::new();
    for step in 0..WARMUP + FRAMES {
        let start = host.audio.samples().len();
        let clock = Instant::now();
        let result = host.run_frames(1).unwrap();
        let duration = clock.elapsed();
        assert_eq!(result, Step::Continue);
        if step >= WARMUP {
            elapsed += duration;
        }
        // Include warmup output, but never time the checksum. These probes have
        // one presentation per step, so the recorder retains every image we need.
        assert_eq!(host.video.presentations(), step + 1);
        let frame = host.video.last_frame().unwrap();
        (frame.width, frame.height, frame.pitch).hash(&mut checksum);
        format!("{:?} {:?}", frame.format, host.av.changes().last()).hash(&mut checksum);
        frame.data.hash(&mut checksum);
        StereoSample::as_pairs(&host.audio.samples()[start..]).hash(&mut checksum);
    }
    assert!(!host.audio.samples().is_empty());
    println!("{FRAMES} {} {:016x}", elapsed.as_nanos(), checksum.finish());
}
