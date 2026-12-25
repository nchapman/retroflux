//! Single-producer stereo queue. Only the device owns the read cursor.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

#[cfg(feature = "device")]
use cpal::{FromSample, Sample};
use rtrb::{Consumer, Producer, RingBuffer};

type Frame = [f32; 2];

#[derive(Default)]
pub(super) struct Shared {
    requested: usize,
    rate: u32,
    capacity: usize,
    period: AtomicUsize,
    callbacks: AtomicU64,
    paced: AtomicBool,
    startup_dropped: AtomicU64,
    first_drop_after: AtomicU64,
    skipped: AtomicU64,
    discard_through: AtomicU64,
    largest_request: AtomicUsize,
    running: AtomicBool,
    played: AtomicU64,
    underruns: AtomicU64,
    pub(super) xruns: AtomicU64,
    pub(super) failed: AtomicBool,
}

impl Shared {
    // Both ends must see a new quantum immediately: the producer may be
    // waiting for playback, and a silent callback may need more input.
    fn thresholds(&self, quantum: usize) -> (usize, usize) {
        let period = self.period.load(Ordering::Relaxed);
        if period == 0 {
            return (self.requested, self.capacity);
        }
        let target = self
            .requested
            .max(period.saturating_add(quantum))
            .min(self.capacity / 2);
        let slack = period
            .max(quantum)
            .saturating_mul(2)
            .max(self.rate as usize / 25);
        (target, slack)
    }

    fn record_drop(&self, count: usize) {
        let played = self.played.load(Ordering::Relaxed);
        self.first_drop_after.fetch_min(played, Ordering::Relaxed);
        if played == 0 {
            self.startup_dropped
                .fetch_add(count as u64, Ordering::Relaxed);
        }
    }
}

/// Approximate point-in-time counters. Lengths are stereo frames, not samples.
#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub rate: u32,
    pub target: usize,
    /// Producer pressure threshold, leaving at least half the trim margin.
    pub high_water: usize,
    pub callbacks: u64,
    /// Largest supported callback used for priming and producer pacing.
    pub largest_request: usize,
    /// Subset of drops observed before the first audio was played.
    pub startup_dropped: u64,
    /// Device frames played when the first trim or rejection was observed.
    pub first_drop_after: Option<u64>,
    /// Subset of drops trimmed by the reader rather than rejected on write.
    pub skipped: u64,
    /// Frames in the normal queue, excluding the paced burst reserve.
    pub queued: usize,
    pub overflow: usize,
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
    written: u64,
    fresh: usize,
    rejected: u64,
}

pub(super) struct Reader {
    rx: Consumer<Frame>,
    pub(super) shared: Arc<Shared>,
    volume: f32,
    consumed: u64,
    discard_through: u64,
    previous_oversized: bool,
    running: bool,
    last: Frame,
    fade_out: usize,
    fade_in: usize,
}

pub(super) fn queue(rate: u32, latency_ms: u32, volume: f32) -> (Writer, Reader) {
    let requested = (rate * latency_ms).div_ceil(1000) as usize;
    // Leave headroom for bursty producers and unexpectedly large OS requests.
    let capacity = (requested * 3).max(rate as usize / 8);
    // A core can emit more than a queue in one step, before the owner can
    // wait. Keep 250 ms of paced-only headroom in the same FIFO so playback
    // never depends on the owner waking up to transfer an overflow buffer.
    let (tx, rx) = RingBuffer::new(capacity + rate as usize / 4);
    let shared = Arc::new(Shared {
        requested,
        rate,
        capacity,
        first_drop_after: AtomicU64::new(u64::MAX),
        ..Shared::default()
    });
    let writer = Writer {
        tx,
        shared: shared.clone(),
        written: 0,
        fresh: 0,
        rejected: 0,
    };
    let reader = Reader {
        rx,
        shared,
        volume,
        consumed: 0,
        discard_through: 0,
        previous_oversized: false,
        running: false,
        last: [0.0; 2],
        fade_out: 0,
        fade_in: 0,
    };
    (writer, reader)
}

impl Writer {
    pub(super) fn write(&mut self, frames: &[Frame]) {
        let limit = if self.shared.paced.load(Ordering::Relaxed) {
            frames.len()
        } else {
            self.shared
                .capacity
                .saturating_sub(self.queued())
                .min(frames.len())
        };
        let (accepted, _) = self.tx.push_partial_slice(&frames[..limit]);
        self.written += accepted.len() as u64;
        self.fresh = self.fresh.saturating_add(accepted.len());
        let dropped = frames.len() - accepted.len();
        if dropped != 0 {
            // The newest audio no longer fits. Everything before this gap
            // will be stale when the device returns; re-prime after it.
            self.shared.record_drop(dropped);
            self.rejected += dropped as u64;
            self.flush(false);
        }
    }

    pub(super) fn set_paced(&self, paced: bool) {
        self.shared.paced.store(paced, Ordering::Relaxed);
    }

    pub(super) fn set_period(&mut self, period: usize) {
        self.shared.period.store(period, Ordering::Relaxed);
    }

    fn queued(&self) -> usize {
        self.tx.buffer().capacity() - self.tx.slots()
    }

    pub(super) fn stats(&self) -> Stats {
        // Pending discards occupy physical slots but must not stall a new
        // timeline before the device has acknowledged the watermark.
        let pending = self.queued();
        let queued = pending.min(self.fresh);
        let largest_request = self.shared.largest_request.load(Ordering::Relaxed);
        let (target, slack) = self.shared.thresholds(largest_request);
        let skipped = self.shared.skipped.load(Ordering::Relaxed);
        let first = self.shared.first_drop_after.load(Ordering::Relaxed);
        Stats {
            target,
            high_water: target + (slack / 2).min((self.shared.capacity - target) / 2),
            callbacks: self.shared.callbacks.load(Ordering::Relaxed),
            largest_request,
            startup_dropped: self.shared.startup_dropped.load(Ordering::Relaxed),
            first_drop_after: (first != u64::MAX).then_some(first),
            skipped,
            dropped: self.rejected + skipped,
            queued: queued.min(self.shared.capacity),
            overflow: queued.saturating_sub(self.shared.capacity),
            played: self.shared.played.load(Ordering::Relaxed),
            // Until a fresh frame leaves the queue, any running signal
            // belongs to the old timeline, not the new drift controller.
            running: pending < self.fresh && self.rendering(),
            underruns: self.shared.underruns.load(Ordering::Relaxed),
            xruns: self.shared.xruns.load(Ordering::Relaxed),
            rate: self.shared.rate,
            capacity: self.shared.capacity,
        }
    }

    pub(super) fn rendering(&self) -> bool {
        self.shared.running.load(Ordering::Relaxed)
    }

    pub(super) fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed) || self.tx.is_abandoned()
    }

    pub(super) fn flush(&mut self, fade: bool) {
        // A watermark lets the consumer discard old audio without also throwing
        // away new frames produced between this request and the next callback.
        // Publish the transition and cursor atomically. Reserve the low bit
        // for a smooth pause; overruns and hard resets still cut immediately.
        self.fresh = 0;
        self.shared
            .discard_through
            .store((self.written << 1) | u64::from(fade), Ordering::Release);
    }
}

/// Consumer for a custom signed 16-bit stereo device. Move it to the audio callback.
pub struct StereoReader(pub(super) Reader);

impl StereoReader {
    /// Fill interleaved left/right samples, including silence during priming or underrun.
    pub fn render(&mut self, output: &mut [i16]) {
        self.0.render_with(output, 2, 0, |x| (x * 32768.0) as i16);
    }
}

impl Reader {
    #[cfg(all(not(feature = "device"), any(test, feature = "simulation")))]
    pub(super) fn render(&mut self, output: &mut [f32], channels: usize) {
        self.render_with(output, channels, 0.0, std::convert::identity);
    }

    #[cfg(feature = "device")]
    pub(super) fn render<T: Sample + FromSample<f32>>(
        &mut self,
        output: &mut [T],
        channels: usize,
    ) {
        self.render_with(output, channels, T::EQUILIBRIUM, T::from_sample);
    }

    fn sync_queue(&mut self, ramp: usize) -> Option<usize> {
        // Snapshot availability first: never consume samples published after
        // our watermark check on a concurrently resumed timeline.
        let mut available = self.rx.slots();
        let watermark = self.shared.discard_through.load(Ordering::Acquire);
        if watermark != self.discard_through {
            let stale = (watermark >> 1).saturating_sub(self.consumed) as usize;
            // The watermark only covers committed frames, including across
            // ring wrap. Never acknowledge it or play old audio on failure.
            let chunk = self.rx.read_chunk(stale).ok()?;
            chunk.commit_all();
            self.consumed += stale as u64;
            self.discard_through = watermark;
            available = available.saturating_sub(stale);
            if watermark & 1 != 0 {
                // Synthesize the tail from the last rendered frame. Don't
                // drain old audio or consume new frames during the fade.
                if self.running {
                    self.fade_out = ramp;
                }
                self.fade_in = ramp;
            } else {
                self.fade_out = 0;
                self.fade_in = 0;
            }
            self.running = false;
            if self.fade_out == 0 {
                self.shared.running.store(false, Ordering::Relaxed);
            }
        }
        Some(available)
    }

    /// The complete data callback: no allocation, locks, logging or resampling.
    fn render_with<T: Copy>(
        &mut self,
        output: &mut [T],
        channels: usize,
        silence: T,
        from_sample: impl Fn(f32) -> T,
    ) {
        output.fill(silence);
        let requested = output.len() / channels;
        if requested == 0 {
            return;
        }
        // Allow one outlier without permanently raising the priming target.
        // Consecutive oversized requests indicate an unsupported device period.
        let oversized = requested > self.shared.capacity / 2;
        if oversized && self.previous_oversized {
            self.shared.failed.store(true, Ordering::Relaxed);
            return;
        }
        self.previous_oversized = oversized;
        self.shared.callbacks.fetch_add(1, Ordering::Relaxed);
        let quantum = if oversized {
            self.shared.largest_request.load(Ordering::Relaxed)
        } else {
            self.shared
                .largest_request
                .fetch_max(requested, Ordering::Relaxed)
                .max(requested)
        };
        let ramp = self.shared.rate as usize / 200; // 5 ms at device rate.
        let Some(mut available) = self.sync_queue(ramp) else {
            return;
        };
        let volume = self.volume;
        let write = |frame: &mut [T], [left, right]: Frame| {
            // PCM conversion expects [-1, 1); exactly +1 exceeds I24::MAX.
            let convert = |x: f32| from_sample((x * volume).clamp(-1.0, 1.0f32.next_down()));
            if channels == 1 {
                frame[0] = convert((left + right) * 0.5);
            } else {
                frame[0] = convert(left);
                frame[1] = convert(right);
            }
        };
        let (target, slack) = self.shared.thresholds(quantum);
        let tail = self.fade_out.min(requested);
        if tail != 0 {
            for frame in output.chunks_exact_mut(channels).take(tail) {
                self.fade_out -= 1;
                let gain = self.fade_out as f32 / ramp as f32;
                write(frame, self.last.map(|x| x * gain));
            }
            if self.fade_out == 0 {
                self.shared.running.store(false, Ordering::Relaxed);
            }
            if tail == requested {
                return;
            }
        }
        let output = &mut output[tail * channels..];
        let requested = requested - tail;
        // A paced producer will let even a single large batch drain before
        // advancing again. Only trim when that commitment expires or when
        // the producer isn't using back-pressure at all.
        let excess = available.saturating_sub(target);
        if excess > slack
            && !self.shared.paced.load(Ordering::Relaxed)
            && let Ok(chunk) = self.rx.read_chunk(excess)
        {
            chunk.commit_all();
            self.consumed += excess as u64;
            self.shared.record_drop(excess);
            self.shared
                .skipped
                .fetch_add(excess as u64, Ordering::Relaxed);
            available -= excess;
        }
        // A primed queue can serve a partial outlier like any other underrun.
        let prime = if oversized {
            target
        } else {
            target.max(requested)
        };
        if !self.running && available < prime {
            return;
        }
        let take = requested.min(available);
        if let Ok(chunk) = self.rx.read_chunk(take) {
            let (first, second) = chunk.as_slices();
            let mut frames = output
                .chunks_exact_mut(channels)
                .zip(first.iter().chain(second));
            for (frame, &source) in frames.by_ref().take(self.fade_in) {
                self.fade_in -= 1;
                let gain = 1.0 - self.fade_in as f32 / ramp as f32;
                self.last = source.map(|x| x * gain);
                write(frame, self.last);
            }
            if self.fade_in == 0
                && let Some(&last) = second.last().or_else(|| first.last())
            {
                self.last = last;
            }
            for (frame, &source) in frames {
                write(frame, source);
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
    fn first_large_callback_reserves_a_core_period_before_starting() {
        let (mut tx, mut rx) = queue(48_000, 32, 1.0);
        tx.set_period(800);
        tx.write(&[[0.25; 2]; 2200]);
        let mut block = [1.0f32; 4096];
        rx.render(&mut block, 2);
        assert_eq!(tx.stats().played, 0);
        assert_eq!(tx.stats().target, 2848);
        tx.write(&[[0.25; 2]; 800]);
        rx.render(&mut block, 2);
        assert_eq!(block, [0.25; 4096]);
        assert_eq!(tx.stats().queued, 952);
    }

    #[test]
    fn isolated_oversized_callback_drains_primed_audio_without_retuning() {
        let (mut tx, mut rx) = queue(48_000, 32, 1.0);
        tx.set_period(800);
        tx.write(&[[0.25; 2]; 1600]);
        let mut block = [1.0f32; 8192];
        rx.render(&mut block, 2);
        assert!(!tx.failed());
        assert_eq!(&block[..3200], &[0.25; 3200]);
        assert_eq!(&block[3200..], &[0.0; 4992]);
        let stats = tx.stats();
        assert_eq!((stats.callbacks, stats.played, stats.queued), (1, 1600, 0));
        assert_eq!((stats.underruns, stats.running), (1, false));
        assert_eq!((stats.target, stats.high_water), (1536, 2496));

        tx.write(&[[0.5; 2]; 1600]);
        rx.render(&mut block[..1024], 2);
        assert_eq!(&block[..1024], &[0.5; 1024]);
        assert!(tx.stats().running);
        rx.render(&mut block, 2);
        assert!(!tx.failed());
        assert_eq!(tx.stats().played, 3200);
    }

    #[test]
    fn consecutive_oversized_callbacks_still_fail_the_stream() {
        let (tx, mut rx) = queue(48_000, 32, 1.0);
        let mut block = [1.0f32; 6002];
        rx.render(&mut block, 2);
        assert!(!tx.failed());
        rx.render(&mut block, 2);
        assert!(tx.failed());
        rx.render(&mut block[..1024], 2);
        assert!(tx.failed());
    }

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
    fn custom_device_reverses_a_partial_fade_from_the_last_audible_frame() {
        let (mut tx, rx) = queue(8_000, 16, 0.5);
        let mut device = StereoReader(rx);
        tx.write(&[[0.5, -0.5]]);
        tx.write(&[[-1.0, 1.0]; 127]); // Never render this queued polarity change.
        let mut out = [0; 100];
        device.render(&mut out[..2]);
        assert_eq!(&out[..2], &[8192, -8192]);
        tx.flush(true);
        tx.write(&[[-0.5, 0.5]; 128]);
        device.render(&mut out);
        assert_eq!(&out[..2], &[7987, -7987]);
        assert_eq!(&out[78..80], &[0, 0]);
        assert_eq!(&out[98..], &[-2048, 2048]); // 10 of 40 fresh frames.
        tx.flush(true);
        device.render(&mut out);
        assert_eq!(&out[..2], &[-1996, 1996]);
        assert_eq!(&out[78..], &[0; 22]);
        assert_eq!(tx.stats().played, 11);
    }

    #[test]
    fn paced_reserve_is_bounded_and_flushes_with_the_queue() {
        let (mut tx, mut rx) = queue(8_000, 32, 1.0);
        tx.set_period(160);
        tx.set_paced(true);
        tx.write(&[[0.25; 2]; 2500]);
        let stats = tx.stats();
        assert_eq!(
            (stats.capacity, stats.queued, stats.overflow),
            (1000, 1000, 1500)
        );
        assert_eq!(
            (stats.target, stats.high_water, stats.dropped),
            (256, 416, 0)
        );
        tx.flush(false);
        tx.write(&[[0.5; 2]; 256]);
        let mut block = [0.0f32; 128];
        for _ in 0..4 {
            rx.render(&mut block, 2);
            assert_eq!(block, [0.5; 128]);
        }
        assert_eq!(tx.stats().overflow, 0);

        tx.write(&[[0.25; 2]; 3001]);
        assert_eq!(tx.stats().dropped, 1);
        rx.render(&mut block, 2);
        assert_eq!(block, [0.0; 128]);
        assert_eq!(tx.stats().queued, 0);
    }

    #[test]
    fn overflow_silences_stale_audio_and_reprimes_with_new_samples() {
        let (mut tx, mut rx) = queue(8_000, 16, 1.0);
        // Start with both cursors away from zero so the discard wraps.
        tx.write(&[[0.1, 0.2]; 200]);
        rx.render(&mut [0.0f32; 400], 2);
        tx.write(&[[0.1, 0.2]; 1020]);
        let stats = tx.stats();
        assert_eq!(
            (stats.dropped, stats.skipped, stats.startup_dropped),
            (20, 0, 0)
        );
        assert_eq!(stats.first_drop_after, Some(200));
        let mut silence = [1.0f32; 400];
        rx.render(&mut silence, 2);
        assert_eq!(silence, [0.0; 400]);
        assert_eq!(tx.stats().queued, 0);
    }

    #[cfg(feature = "device")]
    #[test]
    fn multichannel_output_clamps_and_silences_extra_channels() {
        let (mut tx, mut rx) = queue(8_000, 16, 1.0);
        tx.write(&[[2.0, -2.0]; 128]);
        let mut out = [0i16; 6];
        rx.render(&mut out, 3);
        assert_eq!(out, [32767, -32768, 0, 32767, -32768, 0]);
        assert_eq!(tx.stats().queued, 126);
        assert_eq!(tx.stats().played, 2);
    }

    #[cfg(feature = "device")]
    #[test]
    fn positive_overshoot_does_not_wrap_at_the_24_bit_boundary() {
        let (mut tx, mut rx) = queue(8_000, 16, 1.0);
        tx.write(&[[1.01, -1.01]; 128]);
        let mut out = [cpal::I24::EQUILIBRIUM; 2];
        rx.render(&mut out, 2);
        assert_eq!(out.map(|sample| sample.inner()), [8_388_607, -8_388_608]);
    }

    #[cfg(feature = "device")]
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
