//! Native bench support.
//!
//! Time one case and verify its outputs on a fresh machine. See `docs/native-bench.md`.
//!
//! ```
//! use retroflux_sdk::{Content, CoreError, Emulator};
//! use retroflux_test_host::bench::{self, Inputs};
//!
//! fn trial<E: Emulator>(rom: &[u8]) -> Result<(), CoreError> {
//!     let inputs = Inputs::Synthetic { warmup: 30, frames: 600 };
//!     bench::run::<E>("probe", Content::Bytes(rom), inputs)?.print()
//! }
//! ```

use std::cell::RefCell;
use std::io::{self, Write};
use std::time::Instant;

use retroflux_core::{AvInfo, AvSink, Host};
use retroflux_recording::Frame;
use retroflux_sdk::{CoreError, Emulator, Load, NativeSession, Step};
use serde::Serialize;

use crate::{
    AudioCount, AudioSink, LatestAv, PixelFormat, StereoSample, VideoCount, VideoFrame, VideoSink,
};

/// Both passes start at power-on. Recorded inputs never have an implicit warmup.
#[derive(Clone, Copy)]
pub enum Inputs<'a> {
    Synthetic { warmup: usize, frames: usize },
    Replay(&'a [Frame]),
}

/// One trial, with nearest-rank percentiles and a one-based window start.
#[derive(Debug, Serialize)]
pub struct Report {
    pub name: String,
    pub frames: usize,
    pub elapsed_ns: u128,
    pub digest: String,
    pub p50_ns: u128,
    pub p95_ns: u128,
    pub p99_ns: u128,
    pub slowest_start: usize,
    pub slowest_ns: u128,
}

impl Report {
    /// Write one compact JSON line to stdout.
    pub fn print(&self) -> Result<(), CoreError> {
        let mut out = io::stdout().lock();
        serde_json::to_writer(&mut out, self)?;
        writeln!(out)?;
        Ok(())
    }
}

fn benchmark_load(load: Load<'_>) -> Result<Load<'_>, CoreError> {
    if load.is_subsystem() {
        return Err("benchmark digest does not cover subsystem memory".into());
    }
    Ok(load)
}

/// Measure native SDK steps, then load the same recipe on a fresh machine
/// to replay and digest the whole case. Subsystems are unsupported
/// because the digest does not include component saves.
pub fn run<'a, E: Emulator>(
    name: &str,
    load: impl Into<Load<'a>>,
    inputs: Inputs<'_>,
) -> Result<Report, CoreError> {
    let (warmup, frames) = match inputs {
        Inputs::Synthetic { warmup, frames } => (warmup, frames),
        Inputs::Replay(script) => (0, script.len()),
    };
    if name.trim().is_empty() || frames == 0 {
        return Err("benchmark requires a name and at least one timed frame".into());
    }
    let load = benchmark_load(load.into())?;
    let total = warmup
        .checked_add(frames)
        .ok_or("benchmark frame count overflow")?;
    let input = |i: usize| match inputs {
        Inputs::Synthetic { .. } => Frame::default(),
        Inputs::Replay(script) => script[i],
    };
    let mut times = Vec::new();
    times.try_reserve_exact(frames)?;
    {
        let mut session = NativeSession::<E>::load(load)?;
        let mut video = VideoCount::default();
        let mut audio = AudioCount::default();
        let mut av = LatestAv::default();
        for i in 0..total {
            let mut frame = input(i);
            // Keep sink calls opaque even with whole-program optimization.
            let mut step = std::hint::black_box(Host {
                input: &mut frame,
                video: &mut video,
                audio: &mut audio,
                av: &mut av,
            });
            let start = Instant::now();
            let result = session.step(&mut step)?;
            let elapsed = start.elapsed();
            if result != Step::Continue {
                return Err(format!("{name}: shutdown at step {} during timing", i + 1).into());
            }
            if i >= warmup {
                times.push(elapsed.as_nanos());
            }
        }
    }

    let digest = verify::<E>(name, load, (0..total).map(input))?;
    summarize(name, &mut times, digest)
}

/// Digest a full replay on a fresh machine, without running a timing trial.
/// This is the same verification pass used by [`run`], for callers that
/// already measured a custom window or collected work counters.
/// As in [`run`], subsystem loads are unsupported.
pub fn replay_digest<'a, E: Emulator>(
    name: &str,
    load: impl Into<Load<'a>>,
    frames: &[Frame],
) -> Result<String, CoreError> {
    if name.trim().is_empty() || frames.is_empty() {
        return Err("verification requires a name and at least one frame".into());
    }
    let load = benchmark_load(load.into())?;
    Ok(verify::<E>(name, load, frames.iter().copied())?
        .to_hex()
        .to_string())
}

fn verify<E: Emulator>(
    name: &str,
    load: Load<'_>,
    inputs: impl Iterator<Item = Frame>,
) -> Result<blake3::Hash, CoreError> {
    let mut session = NativeSession::<E>::load(load)?;
    let hash = RefCell::new(blake3::Hasher::new());
    hash.borrow_mut().update(b"retroflux.native-bench.v1");
    for (i, mut frame) in inputs.enumerate() {
        hash.borrow_mut().update(b"S");
        let result = session.step(&mut Host {
            input: &mut frame,
            video: &mut Output(&hash),
            audio: &mut Output(&hash),
            av: &mut Output(&hash),
        })?;
        if result != Step::Continue {
            return Err(format!("{name}: shutdown at step {} during verification", i + 1).into());
        }
    }
    let mut hash = hash.into_inner();
    hash.update(b"F");
    let mut state = vec![0; session.state_bytes()];
    if !state.is_empty() {
        session.serialize(&mut state)?;
    }
    hash.update(&(state.len() as u64).to_le_bytes())
        .update(&state);
    for region in [session.battery(), session.rtc()] {
        state.clear();
        state.extend(region.iter().map(std::cell::Cell::get));
        hash.update(&(state.len() as u64).to_le_bytes())
            .update(&state);
    }
    Ok(hash.finalize())
}

/// Build the same report as [`run`] for custom probes, e.g. CPU-only trials.
/// Pass ordered nanoseconds and a digest already checked against replay.
/// Computes the slowest overlapping window before sorting the samples in place.
pub fn summarize(
    name: &str,
    times: &mut [u128],
    digest: blake3::Hash,
) -> Result<Report, CoreError> {
    if times.is_empty() {
        return Err("empty benchmark trial".into());
    }
    let elapsed_ns = times
        .iter()
        .copied()
        .try_fold(0u128, u128::checked_add)
        .ok_or("benchmark duration overflow")?;
    let frames = times.len();
    let width = frames.min(60);
    let mut window = times[..width].iter().sum();
    let (mut slowest_start, mut slowest_ns) = (1, window);
    for i in width..frames {
        window = window - times[i - width] + times[i];
        if window > slowest_ns {
            slowest_start = i + 2 - width;
            slowest_ns = window;
        }
    }
    times.sort_unstable();
    let percentile = |rank: usize| times[(frames * rank).div_ceil(100) - 1];
    Ok(Report {
        name: name.to_owned(),
        frames,
        elapsed_ns,
        digest: digest.to_hex().to_string(),
        p50_ns: percentile(50),
        p95_ns: percentile(95),
        p99_ns: percentile(99),
        slowest_start,
        slowest_ns,
    })
}

// Synchronous callbacks share one transcript so even interleaved events keep their order.
struct Output<'a>(&'a RefCell<blake3::Hasher>);

impl VideoSink for Output<'_> {
    fn submit_frame(&mut self, frame: VideoFrame<'_>) {
        let (format, size) = match frame.format {
            PixelFormat::Xrgb1555 => (0, 2),
            PixelFormat::Rgb565 => (1, 2),
            PixelFormat::Xrgb8888 => (2, 4),
        };
        let mut hash = self.0.borrow_mut();
        hash.update(&[b'V', format])
            .update(&frame.width.to_le_bytes())
            .update(&frame.height.to_le_bytes())
            .update(&(frame.pitch as u64).to_le_bytes());
        let visible = frame.width as usize * size;
        if visible == frame.pitch {
            hash.update(frame.data);
        } else {
            for row in frame.data.chunks(frame.pitch) {
                hash.update(&row[..visible]);
            }
        }
    }

    fn supports_repeat(&self) -> bool {
        true
    }

    fn repeat_frame(&mut self) -> bool {
        // FrameContext enforces that a previous presentation is available.
        self.0.borrow_mut().update(b"R");
        true
    }
}

impl AudioSink for Output<'_> {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        let mut hash = self.0.borrow_mut();
        hash.update(b"A")
            .update(&(samples.len() as u64).to_le_bytes());
        for sample in samples {
            hash.update(&sample.left.to_le_bytes())
                .update(&sample.right.to_le_bytes());
        }
        samples.len()
    }
}

impl AvSink for Output<'_> {
    fn configure(&mut self, info: AvInfo) -> bool {
        if !info.is_valid() {
            return false;
        }
        let geometry = info.geometry;
        self.0
            .borrow_mut()
            .update(b"M")
            .update(&geometry.width.to_le_bytes())
            .update(&geometry.height.to_le_bytes())
            .update(&geometry.aspect_ratio.unwrap_or_default().to_le_bytes())
            .update(&info.frames_per_second.to_le_bytes())
            .update(&info.sample_rate_hz.to_le_bytes());
        true
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use retroflux_sdk::{
        Content, Control, CoreInfo, Device, FrameContext, Geometry, LoadConfig, LoadContent,
    };

    #[test]
    fn invalid_benchmark_times_are_rejected() {
        let digest = blake3::hash(&[]);
        assert!(summarize("empty", &mut [], digest).is_err());
        assert!(summarize("overflow", &mut [u128::MAX, 1], digest).is_err());
    }

    #[test]
    fn distribution_uses_nearest_rank_and_overlapping_windows_in_original_order() {
        let mut times: Vec<_> = (1..=100).rev().collect();
        times.rotate_right(3);
        let report = summarize("stats", &mut times, blake3::hash(&[])).unwrap();
        assert_eq!(report.elapsed_ns, 5050);
        assert_eq!((report.p50_ns, report.p95_ns, report.p99_ns), (50, 95, 99));
        assert_eq!((report.slowest_start, report.slowest_ns), (4, 4230));
        let tied = summarize("ties", &mut [2; 61], blake3::hash(&[])).unwrap();
        assert_eq!((tied.slowest_start, tied.slowest_ns), (1, 120));
    }

    pub(crate) struct Probe(u8);

    impl Emulator for Probe {
        const INFO: CoreInfo = CoreInfo {
            name: "probe",
            version: "1",
            extensions: &[],
            supports_no_content: true,
        };
        const SAVE_RAM_BYTES: usize = 1;
        const RTC_BYTES: usize = 1;

        fn load(content: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
            Ok(Self(match content {
                LoadContent::Path(_) => unreachable!(),
                LoadContent::None => 0,
                LoadContent::Bytes(bytes) => bytes[0],
            }))
        }
        fn state_bytes(&self) -> usize {
            usize::from(self.0 != 255)
        }
        fn reset(&mut self) -> Result<(), CoreError> {
            self.0 = 0;
            Ok(())
        }
        fn av_info(&self) -> AvInfo {
            AvInfo {
                geometry: Geometry {
                    width: 1,
                    height: 1,
                    aspect_ratio: None,
                },
                frames_per_second: 60.,
                sample_rate_hz: 48_000.,
            }
        }
        fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
            let buttons = frame.joypad(0).0;
            if buttons == u16::MAX {
                return Ok(Step::Shutdown);
            }
            self.0 |= buttons as u8;
            frame.save_ram()[0].set(frame.joypad(1).0 as u8);
            frame.rtc()[0].set(frame.joypad(2).0 as u8);
            let video = frame.joypad(3).0;
            frame.present_rgb565(&[video & 1], 1, 1, 1)?;
            if video & 2 != 0 {
                assert!(frame.repeat_frame());
            }
            if video & 4 != 0 {
                assert!(frame.configure(self.av_info()));
            }
            frame.present_rgb565(&[0], 1, 1, 1)?;
            let axis = frame.input(
                3,
                Control {
                    device: Device::Analog,
                    index: 1,
                    id: 1,
                },
            );
            frame.write_audio_pairs(&[[0, axis]])?;
            Ok(Step::Continue)
        }
        fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
            if self.0 >= 254 {
                return Err("snapshot failed".into());
            }
            bytes[0] = self.0;
            Ok(())
        }
    }

    #[test]
    fn warmup_is_verified_but_not_timed_and_json_is_one_record() {
        let name = "probe\ncase";
        let report = run::<Probe>(
            name,
            Content::None,
            Inputs::Synthetic {
                warmup: 1,
                frames: 1,
            },
        )
        .unwrap();
        let replay = run::<Probe>(
            "replay",
            Content::None,
            Inputs::Replay(&[Frame::default(); 2]),
        )
        .unwrap();
        assert_eq!(report.digest, replay.digest);
        assert_eq!(
            report.digest,
            "c5a4d1f116f48797eb3e74a22799f7cdea47ff411b04cfdd5961d1b78bd3e3dc"
        );
        assert_eq!(
            replay_digest::<Probe>("replay", Content::None, &[Frame::default(); 2]).unwrap(),
            replay.digest
        );
        assert!(replay_digest::<Probe>("replay", Content::None, &[]).is_err());
        assert_eq!(report.frames, 1);
        assert_eq!(replay.frames, 2);
        assert_eq!(
            (report.slowest_start, report.slowest_ns),
            (1, report.elapsed_ns)
        );
        let line = serde_json::to_string(&report).unwrap();
        assert_eq!(line.lines().count(), 1);
        let row: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(row["name"], name);
        assert_eq!(row.as_object().unwrap().len(), 9);
        assert_eq!(report.digest.len(), 64);
        assert!(
            report
                .digest
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        );
    }

    #[test]
    fn transcript_covers_early_video_repeats_av_stereo_snapshot_ram_and_rtc() {
        let digest = |frames: &[Frame]| {
            run::<Probe>("probe", Content::None, Inputs::Replay(frames))
                .unwrap()
                .digest
        };
        let baseline = digest(&[Frame::default(); 2]);
        // Distinct controls affect only one output each. The last image never varies.
        for (step, byte, value) in [
            (0, 30, 1),
            (0, 30, 2),
            (0, 30, 4),
            (0, 39, 1),
            (0, 0, 1),
            (1, 10, 1),
            (1, 20, 1),
        ] {
            let mut frames = [Frame::default(); 2];
            frames[step].0[byte] = value;
            assert_ne!(digest(&frames), baseline, "{step} {byte} {value}");
        }
    }

    #[test]
    fn skips_unsupported_snapshots_but_propagates_serialization_failures() {
        let frames = [Frame::default()];
        let inputs = Inputs::Replay(&frames);
        run::<Probe>("unsupported", Content::Bytes(&[255]), inputs).unwrap();
        let error = run::<Probe>("broken", Content::Bytes(&[254]), inputs).unwrap_err();
        assert_eq!(error.to_string(), "snapshot failed");
    }

    #[test]
    fn empty_cases_and_shutdown_do_not_produce_reports() {
        assert!(run::<Probe>("empty", Content::None, Inputs::Replay(&[])).is_err());
        let mut shutdown = Frame::default();
        shutdown.0[..2].fill(255);
        assert!(run::<Probe>("short", Content::None, Inputs::Replay(&[shutdown])).is_err());
    }
}
