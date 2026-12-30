//! Lab profile worker protocol. Keep the non-generic, `#[inline(never)]`
//! `profile_window` in the worker: the sampler filters stacks by that symbol.

use retroflux_sdk::CoreError;
use std::io::{BufRead, Read, Write};
use std::ops::Range;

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
/// the worker owns its CLI repeat limit and fresh machine for each pass.
pub fn sample(
    mut input: impl Read,
    mut output: impl Write,
    repeat: usize,
    replay_frames: usize,
    mut replay: impl FnMut(usize) -> Result<(), CoreError>,
) -> Result<(), CoreError> {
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
    use std::io::{self, BufWriter};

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
        for (repeat, frames) in [(0, 1), (1, 0), (2, usize::MAX)] {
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
