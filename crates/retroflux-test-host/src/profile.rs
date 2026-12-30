//! Lab profile worker protocol. Keep the non-generic, `#[inline(never)]`
//! `profile_window` in the worker: the sampler filters stacks by that symbol.

use crate::CountingHost;
use retroflux_recording::Frame;
use retroflux_sdk::{CoreError, Emulator, NativeSession, Step, host::Host};
use std::collections::BTreeMap;
use std::hint::black_box;
use std::io::{BufRead, Read, Write};
use std::ops::Range;
use std::time::Instant;

/// Lab's dense counter cell budget for an entire pass. Individual workers
/// may impose a smaller per-route bound before serializing the result.
pub const MAX_CELLS: usize = (32 << 20) / 2;
const MAX_SAFE: u64 = (1 << 53) - 1;

fn running(step: Step, index: usize) -> Result<(), CoreError> {
    if step != Step::Continue {
        return Err(format!("unexpected shutdown at step {} of profile slice", index + 1).into());
    }
    Ok(())
}

/// Replay a prefix or a sample window without a timer. Call separately for
/// each slice so only the latter runs under the worker's `profile_window`.
pub fn advance<E: Emulator>(
    player: &mut CountingHost<E>,
    frames: &[Frame],
) -> Result<(), CoreError> {
    for (index, mut frame) in frames.iter().copied().enumerate() {
        let (session, host) = player.parts_with_input(&mut frame);
        running(session.step(&mut black_box(host))?, index)?;
    }
    Ok(())
}

/// Time only native SDK steps, after [`advance`] has completed pre-roll.
/// Lab requires positive, JSON-safe integer nanoseconds for every step.
pub fn timings<E: Emulator>(
    player: &mut CountingHost<E>,
    frames: &[Frame],
) -> Result<Vec<u64>, CoreError> {
    let mut ns = Vec::with_capacity(frames.len());
    for (index, mut frame) in frames.iter().copied().enumerate() {
        let (session, host) = player.parts_with_input(&mut frame);
        let mut host = black_box(host);
        let start = Instant::now();
        let step = session.step(&mut host)?;
        let elapsed = start.elapsed().as_nanos();
        running(step, index)?;
        if elapsed > MAX_SAFE.into() {
            return Err("step duration exceeds Lab safe integer range".into());
        }
        ns.push(elapsed.max(1) as u64);
    }
    Ok(ns)
}

/// Collect one dense series per counter. Discard pre-roll counters before
/// calling this. `capture` must step once (ordinary or observed) and return
/// that step's counters, including zeros. Names may arrive in any order.
pub fn counters<E: Emulator, I: IntoIterator<Item = (&'static str, u64)>>(
    player: &mut CountingHost<E>,
    frames: &[Frame],
    max_cells: usize,
    mut capture: impl FnMut(&mut NativeSession<E>, &mut Host<'_>) -> Result<(Step, I), CoreError>,
) -> Result<BTreeMap<&'static str, Vec<u64>>, CoreError> {
    if frames.is_empty() {
        return Err("expected a nonempty counter window".into());
    }
    let max_series = (max_cells.min(MAX_CELLS) / frames.len()).min(768);
    let mut series = BTreeMap::new();
    for (index, mut frame) in frames.iter().copied().enumerate() {
        let (session, host) = player.parts_with_input(&mut frame);
        let (step, counts) = capture(session, &mut black_box(host))?;
        running(step, index)?;
        let mut seen = 0;
        for (name, value) in counts {
            seen += 1;
            if seen > max_series || value > MAX_SAFE {
                return Err("counter matrix or value exceeds profile limits".into());
            }
            let values = if index == 0 {
                series
                    .entry(name)
                    .or_insert_with(|| Vec::with_capacity(frames.len()))
            } else {
                series.get_mut(name).ok_or("new counter after first step")?
            };
            if values.len() != index {
                return Err(format!("duplicate counter {name}").into());
            }
            values.push(value);
        }
        if seen == 0 || seen != series.len() {
            return Err("missing profile counters".into());
        }
    }
    Ok(series)
}

/// Read just the workload, leaving the sampler's release byte in `input`.
/// `max_json` excludes the required terminating newline.
pub fn workload_line(input: &mut impl BufRead, max_json: u64) -> Result<Vec<u8>, CoreError> {
    let limit = max_json.checked_add(1).ok_or("workload limit overflow")?;
    let mut line = Vec::new();
    input.take(limit).read_until(b'\n', &mut line)?;
    if line.pop() != Some(b'\n') || line.is_empty() {
        return Err("expected one bounded newline-terminated workload".into());
    }
    Ok(line)
}

/// Convert one-based CLI frames to a nonempty slice range without truncation.
pub fn window(
    first: usize,
    frames: Option<usize>,
    total: usize,
) -> Result<Range<usize>, CoreError> {
    let start = first.checked_sub(1).ok_or("first frame must be positive")?;
    let end = frames.map_or(Some(total), |n| start.checked_add(n));
    match end {
        Some(end) if start < end && end <= total => Ok(start..end),
        _ => Err("profile window outside recording".into()),
    }
}

/// Validate the repeat count used by Lab's `profile capture --sample`.
pub fn repeats(count: usize) -> Result<usize, CoreError> {
    if !(1..=1000).contains(&count) {
        return Err("expected 1-1000 sample repetitions".into());
    }
    Ok(count)
}

/// Legacy positional workers use `FIRST [FRAMES]` except when sampling.
/// The third result is `Some(repeat)` only for a sample request.
pub fn positional(
    args: &[&str],
    counter_build: bool,
) -> Result<(usize, Option<usize>, Option<usize>), CoreError> {
    match args {
        [first] => Ok((first.parse()?, None, None)),
        [first, frames] => Ok((first.parse()?, Some(frames.parse()?), None)),
        [
            "--mode",
            "sample",
            "--first",
            first,
            "--repeat",
            repeat,
            rest @ ..,
        ] if !counter_build => {
            let frames = match rest {
                [] => None,
                ["--frames", n] => Some(n.parse()?),
                _ => return Err("expected optional --frames N".into()),
            };
            Ok((first.parse()?, frames, Some(repeats(repeat.parse()?)?)))
        }
        _ => Err("expected FIRST [FRAMES] or Lab sample arguments".into()),
    }
}

/// Bracket all passes with one handshake. `replay_frames` includes pre-roll;
/// the worker supplies a fresh machine for each pass.
pub fn sample(
    mut input: impl Read,
    mut output: impl Write,
    repeat: usize,
    replay_frames: usize,
    mut replay: impl FnMut(usize) -> Result<(), CoreError>,
) -> Result<(), CoreError> {
    repeats(repeat)?;
    if !matches!(repeat.checked_mul(replay_frames), Some(1..)) {
        return Err("empty or overflowing sample budget".into());
    }
    output.write_all(b"READY\n")?;
    output.flush()?;
    let mut release = [0];
    input.read_exact(&mut release)?;
    if release != *b"\n" {
        return Err("expected sampler release newline".into());
    }
    for pass in 0..repeat {
        replay(pass)?;
    }
    output.write_all(b"DONE\n")?;
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TestHost, bench::tests::Probe};
    use retroflux_sdk::Content;
    use std::io::{self, BufWriter};

    fn player() -> CountingHost<Probe> {
        TestHost::load_counting(Content::None).unwrap()
    }

    #[test]
    fn pre_roll_and_window_share_one_machine_but_only_window_steps_are_timed() {
        let mut player = player();
        let mut frames = [Frame::default(); 3];
        for (i, frame) in frames.iter_mut().enumerate() {
            frame.0[0] = 1 << i;
        }
        advance(&mut player, &frames[..1]).unwrap();
        let ns = timings(&mut player, &frames[1..]).unwrap();
        assert_eq!(ns.len(), 2);
        assert!(ns.iter().all(|n| (1..=MAX_SAFE).contains(n)));
        assert_eq!(player.capture_state().unwrap(), [7]);
        assert_eq!(player.video.presentations(), 6);
    }

    #[test]
    fn all_passes_stop_at_shutdown() {
        let mut frames = [Frame::default(); 3];
        frames[1].0[..2].fill(255);
        frames[2].0[0] = 1;
        for pass in 0..3 {
            let mut player = player();
            let result = match pass {
                0 => advance(&mut player, &frames),
                1 => timings(&mut player, &frames).map(drop),
                _ => counters(&mut player, &frames, 3, |session, host| {
                    Ok((session.step(host)?, [("idle", 0)]))
                })
                .map(drop),
            };
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("shutdown at step 2")
            );
            assert_eq!(player.video.presentations(), 2);
        }
    }

    #[test]
    fn dense_counters_require_a_complete_bounded_set_even_on_the_last_frame() {
        let collect = |limit, second: Vec<(&'static str, u64)>| {
            let mut rows = [vec![("a", 0), ("b", 1)], second].into_iter();
            counters(
                &mut player(),
                &[Frame::default(); 2],
                limit,
                |session, host| Ok((session.step(host)?, rows.next().unwrap())),
            )
        };
        let reversed = vec![("b", MAX_SAFE), ("a", 2)];
        let series = collect(4, reversed.clone()).unwrap();
        assert_eq!(series["a"], [0, 2]);
        assert_eq!(series["b"], [1, MAX_SAFE]);
        assert!(collect(3, reversed).is_err());
        for bad in [
            vec![],
            vec![("a", 0)],
            vec![("a", 0), ("a", 2)],
            vec![("c", 0), ("a", 2)],
            vec![("b", MAX_SAFE + 1), ("a", 2)],
        ] {
            assert!(collect(4, bad).is_err());
        }
    }

    #[test]
    fn line_is_bounded_and_leaves_the_release_byte() {
        let mut input = &b"{}\n\nnext"[..];
        assert_eq!(workload_line(&mut input, 2).unwrap(), b"{}");
        assert_eq!(input, b"\nnext");
        for mut invalid in [b"".as_slice(), b"\n", b"{}", b"123\n"] {
            assert!(workload_line(&mut invalid, 2).is_err());
        }
        let mut oversized = &b"123456789"[..];
        assert!(workload_line(&mut oversized, 2).is_err());
        assert_eq!(oversized, b"456789");
        assert!(workload_line(&mut io::empty(), u64::MAX).is_err());
    }

    #[test]
    fn validates_windows_and_positional_sampling() {
        assert_eq!(window(2, None, 4).unwrap(), 1..4);
        assert_eq!(window(4, Some(1), 4).unwrap(), 3..4);
        for (first, frames) in [
            (0, None),
            (5, None),
            (1, Some(0)),
            (4, Some(2)),
            (2, Some(usize::MAX)),
        ] {
            assert!(window(first, frames, 4).is_err());
        }
        assert_eq!(positional(&["1", "0"], true).unwrap(), (1, Some(0), None));
        let args = ["--mode", "sample", "--first", "1", "--repeat", "1000"];
        assert_eq!(positional(&args, false).unwrap(), (1, None, Some(1000)));
        assert!(positional(&args, true).is_err());
        assert!(repeats(0).is_err());
        assert!(repeats(1001).is_err());
    }

    #[test]
    fn flushes_ready_before_release_and_done_after_all_passes() {
        sample(&b"\n"[..], io::sink(), 1000, 1, |_| Ok(())).unwrap();
        let mut input = &b"\nnext"[..];
        let mut out = BufWriter::new(Vec::new());
        let mut passes = Vec::new();
        sample(&mut input, &mut out, 2, 3, |pass| {
            passes.push(pass);
            Ok(())
        })
        .unwrap();
        assert_eq!(passes, [0, 1]);
        assert_eq!(input, b"next");
        assert_eq!(out.get_ref(), b"READY\nDONE\n");
        for invalid in [b"".as_slice(), b"x\n", b"\r\n"] {
            let mut out = BufWriter::new(Vec::new());
            assert!(sample(invalid, &mut out, 1, 1, |_| panic!()).is_err());
            assert_eq!(out.get_ref(), b"READY\n");
        }
    }

    #[test]
    fn failed_ready_flush_does_not_consume_release_or_start_replay() {
        // Buffer READY successfully, then fail to drain it into an empty slice.
        let mut out = BufWriter::new(&mut [][..]);
        let mut input = &b"\n"[..];
        assert!(sample(&mut input, &mut out, 1, 1, |_| panic!()).is_err());
        assert_eq!(out.buffer(), b"READY\n");
        assert_eq!(input, b"\n");
    }

    #[test]
    fn failure_never_signals_completion() {
        let mut out = Vec::new();
        for (repeat, frames) in [(0, 1), (1, 0), (2, usize::MAX), (1001, 1)] {
            assert!(sample(&b"\n"[..], &mut out, repeat, frames, |_| panic!()).is_err());
            assert!(out.is_empty());
        }
        assert!(
            sample(&b"\n"[..], &mut out, 3, 1, |pass| match pass {
                0 => Ok(()),
                1 => Err("shutdown".into()),
                _ => panic!(),
            })
            .is_err()
        );
        assert_eq!(out, b"READY\n");
    }
}
