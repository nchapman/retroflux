//! Single-producer stereo queue. Only the device owns the read cursor.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use cpal::{FromSample, Sample};
use rtrb::{Consumer, Producer, RingBuffer};

type Frame = [f32; 2];

#[derive(Default)]
pub(super) struct Shared {
    prime: AtomicUsize,
    slack: AtomicUsize,
    skipped: AtomicU64,
    discard_through: AtomicU64,
    largest_request: AtomicUsize,
    running: AtomicBool,
    played: AtomicU64,
    underruns: AtomicU64,
    pub(super) xruns: AtomicU64,
    pub(super) failed: AtomicBool,
}

/// Approximate point-in-time counters. Lengths are stereo frames, not samples.
#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub rate: u32,
    pub target: usize,
    pub queued: usize,
    pub capacity: usize,
    pub running: bool,
    pub played: u64,
    pub dropped: u64,
    pub underruns: u64,
    pub xruns: u64,
}

pub(super) struct Writer {
    tx: Producer<Frame>,
    shared: Arc<Shared>,
    requested: usize,
    written: u64,
    stats: Stats,
}

pub(super) struct Reader {
    rx: Consumer<Frame>,
    pub(super) shared: Arc<Shared>,
    capacity: usize,
    volume: f32,
    consumed: u64,
    discard_through: u64,
    running: bool,
}

pub(super) fn queue(rate: u32, latency_ms: u32, volume: f32) -> (Writer, Reader) {
    let requested = (rate * latency_ms).div_ceil(1000) as usize;
    // Leave headroom for bursty producers and unexpectedly large OS requests.
    let capacity = (requested * 3).max(rate as usize / 8);
    let (tx, rx) = RingBuffer::new(capacity);
    let shared = Arc::new(Shared {
        prime: AtomicUsize::new(requested),
        slack: AtomicUsize::new(capacity),
        ..Shared::default()
    });
    let writer = Writer {
        tx,
        shared: shared.clone(),
        requested,
        written: 0,
        stats: Stats {
            rate,
            capacity,
            target: requested,
            ..Stats::default()
        },
    };
    let reader = Reader {
        rx,
        shared,
        capacity,
        volume,
        consumed: 0,
        discard_through: 0,
        running: false,
    };
    (writer, reader)
}

impl Writer {
    pub(super) fn write(&mut self, frames: &[Frame]) {
        let (accepted, dropped) = self.tx.push_partial_slice(frames);
        self.written += accepted.len() as u64;
        if !dropped.is_empty() {
            // The newest audio no longer fits. Everything before this gap
            // will be stale when the device returns; re-prime after it.
            self.stats.dropped += dropped.len() as u64;
            self.flush();
        }
    }

    pub(super) fn set_period(&mut self, period: usize) {
        let quantum = self.shared.largest_request.load(Ordering::Relaxed);
        let target = self
            .requested
            .max(period.saturating_add(quantum))
            .min(self.stats.capacity / 2);
        // Allow normal burstiness, including a catch-up step and callback jitter.
        let slack = period
            .max(quantum)
            .saturating_mul(2)
            .max(self.stats.rate as usize / 25);
        self.shared.slack.store(slack, Ordering::Relaxed);
        if self.stats.target != target {
            self.stats.target = target;
            self.shared.prime.store(target, Ordering::Relaxed);
        }
    }

    pub(super) fn stats(&self) -> Stats {
        Stats {
            dropped: self.stats.dropped + self.shared.skipped.load(Ordering::Relaxed),
            queued: self.stats.capacity - self.tx.slots(),
            played: self.shared.played.load(Ordering::Relaxed),
            running: self.shared.running.load(Ordering::Relaxed),
            underruns: self.shared.underruns.load(Ordering::Relaxed),
            xruns: self.shared.xruns.load(Ordering::Relaxed),
            ..self.stats
        }
    }

    pub(super) fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed) || self.tx.is_abandoned()
    }

    pub(super) fn flush(&self) {
        // A watermark lets the consumer discard old audio without also throwing
        // away new frames produced between this request and the next callback.
        self.shared
            .discard_through
            .store(self.written, Ordering::Release);
    }
}

impl Reader {
    /// The complete data callback: no allocation, locks, logging or resampling.
    pub(super) fn render<T: Sample + FromSample<f32>>(
        &mut self,
        output: &mut [T],
        channels: usize,
    ) {
        output.fill(T::EQUILIBRIUM);
        let requested = output.len() / channels;
        if requested == 0 {
            return;
        }
        if requested > self.capacity / 2 {
            self.shared.failed.store(true, Ordering::Relaxed);
            return;
        }
        self.shared
            .largest_request
            .fetch_max(requested, Ordering::Relaxed);
        let watermark = self.shared.discard_through.load(Ordering::Acquire);
        if watermark != self.discard_through {
            let stale = watermark.saturating_sub(self.consumed) as usize;
            // The watermark only covers committed frames, including across
            // ring wrap. Never acknowledge it or play old audio on failure.
            let Ok(chunk) = self.rx.read_chunk(stale) else {
                return;
            };
            chunk.commit_all();
            self.consumed += stale as u64;
            self.discard_through = watermark;
            self.running = false;
            self.shared.running.store(false, Ordering::Relaxed);
        }
        let mut available = self.rx.slots();
        let target = requested.max(self.shared.prime.load(Ordering::Relaxed));
        // A stalled device can leave a large backlog even without overflow.
        // Only the reader may advance this cursor. Keep the latest target
        // rather than spending seconds correcting a discontinuity as drift.
        let excess = available.saturating_sub(target);
        if excess > self.shared.slack.load(Ordering::Relaxed)
            && let Ok(chunk) = self.rx.read_chunk(excess)
        {
            chunk.commit_all();
            self.consumed += excess as u64;
            self.shared
                .skipped
                .fetch_add(excess as u64, Ordering::Relaxed);
            available -= excess;
        }
        if !self.running && available < target {
            return;
        }
        let take = requested.min(available);
        if let Ok(chunk) = self.rx.read_chunk(take) {
            let (first, second) = chunk.as_slices();
            for (frame, &[left, right]) in output
                .chunks_exact_mut(channels)
                .zip(first.iter().chain(second))
            {
                // PCM conversion expects [-1, 1); exactly +1 exceeds I24::MAX.
                let convert =
                    |x: f32| T::from_sample((x * self.volume).clamp(-1.0, 1.0f32.next_down()));
                if channels == 1 {
                    frame[0] = convert((left + right) * 0.5);
                } else {
                    frame[0] = convert(left);
                    frame[1] = convert(right);
                }
            }
            chunk.commit_all();
            self.consumed += take as u64;
            self.shared.played.fetch_add(take as u64, Ordering::Relaxed);
        }
        self.running = take == requested;
        self.shared.running.store(self.running, Ordering::Relaxed);
        if !self.running {
            self.shared.underruns.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primes_then_zero_fills_a_short_callback_and_reprimes() {
        let (mut tx, mut rx) = queue(8_000, 16, 0.5);
        tx.write(&[[0.4, -0.5]; 127]);
        let mut out = [1.0f32; 192];
        rx.render(&mut out, 2);
        assert_eq!(out, [0.0; 192]);
        assert_eq!(tx.stats().queued, 127);
        tx.write(&[[0.4, -0.5]]);
        rx.render(&mut out, 2);
        assert_eq!(&out[..2], &[0.2, -0.25]);
        rx.render(&mut out, 2);
        assert_eq!(&out[62..66], &[0.2, -0.25, 0.0, 0.0]);
        tx.write(&[[0.9, -0.9]; 100]);
        rx.render(&mut out, 2);
        assert_eq!(out, [0.0; 192]);
        let stats = tx.stats();
        assert_eq!((stats.played, stats.underruns, stats.queued), (128, 1, 100));
    }

    #[test]
    fn overflow_silences_stale_audio_and_reprimes_with_new_samples() {
        let (mut tx, mut rx) = queue(8_000, 16, 1.0);
        // Start with both cursors away from zero so the discard wraps.
        tx.write(&[[0.1, 0.2]; 200]);
        rx.render(&mut [0.0f32; 400], 2);
        tx.write(&[[0.1, 0.2]; 1020]);
        assert_eq!(tx.stats().dropped, 20);
        let mut silence = [1.0f32; 400];
        rx.render(&mut silence, 2);
        assert_eq!(silence, [0.0; 400]);
        assert_eq!(tx.stats().queued, 0);
        tx.write(&[[2.0, -2.0]; 128]);
        let mut out = [0i16; 6];
        rx.render(&mut out, 3);
        assert_eq!(out, [32767, -32768, 0, 32767, -32768, 0]);
        assert_eq!(tx.stats().queued, 126);
        assert_eq!(tx.stats().played, 202);
    }

    #[test]
    fn positive_overshoot_does_not_wrap_at_the_24_bit_boundary() {
        let (mut tx, mut rx) = queue(8_000, 16, 1.0);
        tx.write(&[[1.01, -1.01]; 128]);
        let mut out = [cpal::I24::EQUILIBRIUM; 2];
        rx.render(&mut out, 2);
        assert_eq!(out.map(|sample| sample.inner()), [8_388_607, -8_388_608]);
    }

    #[test]
    fn mono_downmix_and_unsigned_silence() {
        let (mut tx, mut rx) = queue(8_000, 16, 1.0);
        tx.write(&[[0.5, -0.5]; 128]);
        let mut mono = [0u16; 129];
        rx.render(&mut mono[..100], 1);
        rx.render(&mut mono[100..], 1);
        assert_eq!(mono, [32768; 129]);
        assert_eq!(tx.stats().played, 128);
    }
}
