//! Deterministic arithmetic and storage for guest audio. No device, clock,
//! resampler or implicit filter state. The chip chooses where to quantize.
//! See the [DSP guide](https://github.com/nchapman/retroflux/blob/main/docs/dsp.md) for usage and performance checks.

use std::collections::VecDeque;

/// Discard `F` fractional bits (round toward negative infinity), then saturate
/// to signed PCM. In particular a small negative fraction becomes -1, not 0.
#[inline]
pub fn floor_pcm<const F: u32>(value: i32) -> i16 {
    const { assert!(F < 32) };
    (value >> F).clamp(i16::MIN.into(), i16::MAX.into()) as i16
}

/// Round a signed fixed-point value to nearest, with exact ties toward +∞.
/// Keep the wide result for feedback or a later, chip-specific clipping step.
/// Reading the discarded high bit avoids overflow even at `i64::MAX`.
#[inline]
pub fn round_shift<const F: u32>(value: i64) -> i64 {
    const { assert!(F > 0 && F < 64) };
    (value >> F) + ((value >> (F - 1)) & 1)
}

/// Like [`round_shift`], but add the rounding bias in a wrapping i64 register.
/// Use when the chip wraps here or the accumulator has headroom for the bias.
/// For example, a sum of three signed i32 terms has ample room for Q15.
#[inline]
pub fn wrapping_round_shift<const F: u32>(value: i64) -> i64 {
    const { assert!(F > 0 && F < 64) };
    value.wrapping_add(1 << (F - 1)) >> F
}

/// One signed PCM sample through a one-pole low-pass. The caller supplies the
/// previous output of this channel and owns all history and reset policy.
/// `feedback` retains `feedback / 65536` of that output (zero is bypass).
/// Round down once, after combining the two terms, including for negatives.
#[inline]
pub fn low_pass_q16(previous: i16, input: i16, feedback: u16) -> i16 {
    // The nonnegative weights sum to 65536; even two i16::MIN inputs fit.
    let keep = i32::from(feedback);
    let mix = i32::from(previous) * keep + i32::from(input) * (65536 - keep);
    (mix >> 16) as i16
}

/// Bounded PCM staging in chronological order. Allocates at construction or
/// clone, never on push or drain. The guest owns overflow and snapshot policy.
#[derive(Debug, PartialEq, Eq)]
pub struct StereoQueue<const N: usize>(VecDeque<[i16; 2]>);

impl<const N: usize> Default for StereoQueue<N> {
    fn default() -> Self {
        const { assert!(N > 0) };
        Self(VecDeque::with_capacity(N))
    }
}

impl<const N: usize> Clone for StereoQueue<N> {
    fn clone(&self) -> Self {
        let mut copy = Self::default();
        copy.0.extend(self.0.iter().copied());
        copy
    }
}

impl<const N: usize> StereoQueue<N> {
    /// Retain the oldest N pairs, returning false if this pair was dropped.
    #[inline]
    pub fn try_push(&mut self, pair: [i16; 2]) -> bool {
        if self.len() == N {
            return false;
        }
        self.0.push_back(pair);
        true
    }

    /// Retain the newest N pairs, discarding the oldest when full.
    #[inline]
    pub fn push_latest(&mut self, pair: [i16; 2]) {
        if self.len() == N {
            self.0.pop_front();
        }
        self.0.push_back(pair);
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Keep the oldest `count` pairs in place, discarding any newer ones.
    /// Does nothing if fewer pairs are queued.
    pub fn truncate(&mut self, count: usize) {
        self.0.truncate(count);
    }

    /// Borrow the head followed by the wrapped tail without copying.
    pub fn as_slices(&self) -> (&[[i16; 2]], &[[i16; 2]]) {
        self.0.as_slices()
    }

    pub fn iter(&self) -> impl Iterator<Item = &[i16; 2]> {
        self.0.iter()
    }

    /// Submit the whole queue as one borrowed batch, even when empty. Wrapped
    /// data is rearranged in place. Errors and unwinding consume the batch too.
    pub fn drain_batch<T>(&mut self, write: impl FnOnce(&[[i16; 2]]) -> T) -> T {
        struct Batch<'a>(&'a mut VecDeque<[i16; 2]>);
        impl Drop for Batch<'_> {
            fn drop(&mut self) {
                self.0.clear();
            }
        }
        let batch = Batch(&mut self.0);
        write(batch.0.make_contiguous())
    }

    /// Remove up to `count` pairs. Dropping the iterator discards the rest
    /// of the selected prefix, not the remainder of the queue.
    pub fn drain(&mut self, count: usize) -> impl Iterator<Item = [i16; 2]> + '_ {
        self.0.drain(..count.min(self.len()))
    }
}
