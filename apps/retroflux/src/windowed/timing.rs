//! Host timings. Submitting a surface texture does not mean it reached scanout.

use std::time::{Duration, Instant};

use retroflux_video::FrameTiming;

// About ten seconds at 60 Hz. Keep the long tail of startup visible in the
// totals without letting it dominate the steady-state percentiles forever.
const WINDOW: usize = 600;

struct Recent {
    samples: Vec<Duration>,
    count: usize,
}

impl Default for Recent {
    fn default() -> Self {
        Self {
            samples: Vec::with_capacity(WINDOW),
            count: 0,
        }
    }
}

impl Recent {
    fn push(&mut self, sample: Duration) {
        if self.count < WINDOW {
            self.samples.push(sample);
        } else {
            self.samples[self.count % WINDOW] = sample;
        }
        self.count += 1;
    }

    // Only sort on exit, never at frame rate.
    fn summary(&self) -> String {
        let mut sorted = self.samples.clone();
        if sorted.is_empty() {
            return "n/a".into();
        }
        sorted.sort_unstable();
        let [median, p95, p99] = [50, 95, 99].map(|rank| {
            let index = (sorted.len() * rank).div_ceil(100) - 1;
            sorted[index].as_secs_f64() * 1000.0
        });
        format!("{median:.3}/{p95:.3}/{p99:.3}")
    }
}

#[derive(Default)]
pub(super) struct Timing {
    work: Recent,
    late: Recent,
    over_budget: usize,
    last_over: usize,
    worst: Duration,
}

impl Timing {
    pub(super) fn record(&mut self, step: usize, work: Duration, late: Duration, fps: f64) {
        self.work.push(work);
        self.late.push(late);
        self.worst = self.worst.max(work);
        if work > Duration::from_secs_f64(fps.recip()) {
            self.over_budget += 1;
            self.last_over = step;
        }
    }

    pub(super) fn report(self) {
        if self.work.count == 0 {
            return;
        }
        let last = if self.over_budget == 0 {
            String::new()
        } else {
            format!(", last at step {}", self.last_over)
        };
        println!(
            "Pacing: {}/{} normal steps over budget{last}, {:.2} ms worst work",
            self.over_budget,
            self.work.count,
            self.worst.as_secs_f64() * 1000.0
        );
        println!(
            "Recent {} steps (p50/p95/p99 ms): work {}, lateness {}",
            self.work.samples.len(),
            self.work.summary(),
            self.late.summary()
        );
    }
}

#[derive(Default)]
pub(super) struct Presentation {
    pub draws: usize,
    last: Option<(u64, Instant)>,
    bypassed: u64,
    sample: Recent,
    publication: Recent,
    interval: Recent,
}

impl Presentation {
    #[cfg(target_os = "linux")]
    pub(super) fn record_native(&mut self, sampled: Instant, present: Instant) {
        if let Some((_, previous)) = self.last {
            self.interval.push(present.duration_since(previous));
        }
        self.last = Some((self.draws as u64, present));
        self.sample.push(present.duration_since(sampled));
    }

    #[cfg(target_os = "linux")]
    pub(super) fn report_native(&self) {
        println!(
            "Native present call (recent p50/p95/p99 ms): sample to call {}, interval {}",
            self.sample.summary(),
            self.interval.summary()
        );
    }

    pub(super) fn record(&mut self, frame: FrameTiming, present: Instant) {
        self.draws += 1;
        // An exposure or final redraw is not a new image or a new input sample.
        let previous = self.last.map_or(0, |(sequence, _)| sequence);
        if frame.sequence == previous {
            return;
        }
        self.bypassed += frame.sequence - previous - 1;
        if let Some((_, time)) = self.last {
            self.interval.push(present.duration_since(time));
        }
        self.last = Some((frame.sequence, present));
        self.sample.push(present.duration_since(frame.sampled));
        self.publication
            .push(present.duration_since(frame.published));
    }

    pub(super) fn report(&self) {
        if self.draws == 0 {
            return;
        }
        println!(
            "Presentation: {} distinct publications, {} bypassed, {} redraws",
            self.sample.count,
            self.bypassed,
            self.draws - self.sample.count
        );
        println!(
            "Present call (recent p50/p95/p99 ms): sample to call {}, publication to call {}, interval {}",
            self.sample.summary(),
            self.publication.summary(),
            self.interval.summary()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_starts_roll_out_of_recent_samples_but_stay_in_the_totals() {
        let mut timing = Timing::default();
        timing.record(1, Duration::from_millis(100), Duration::ZERO, 60.0);
        assert_eq!(timing.work.summary(), "100.000/100.000/100.000");
        for n in 0..WINDOW {
            timing.record(
                n + 2,
                Duration::from_millis(20),
                Duration::from_millis((n % 100) as u64),
                50.0,
            );
        }
        assert_eq!(timing.work.summary(), "20.000/20.000/20.000");
        assert_eq!(timing.late.summary(), "49.000/94.000/98.000");
        assert_eq!(timing.worst, Duration::from_millis(100));
        assert_eq!((timing.over_budget, timing.last_over), (1, 1));
    }

    #[test]
    fn presentation_counts_gaps_but_redraws_do_not_reset_the_interval() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let frame = |sequence, t| FrameTiming {
            sequence,
            sampled: start + ms(t),
            published: start + ms(t + 3),
        };
        let mut stats = Presentation::default();
        stats.record(frame(2, 0), start + ms(5));
        assert_eq!(stats.interval.summary(), "n/a");
        stats.record(frame(2, 0), start + ms(21));
        stats.record(frame(5, 48), start + ms(54));
        assert_eq!((stats.draws, stats.bypassed, stats.sample.count), (3, 3, 2));
        assert_eq!(stats.sample.samples, [ms(5), ms(6)]);
        assert_eq!(stats.publication.samples, [ms(2), ms(3)]);
        assert_eq!(stats.interval.samples, [ms(49)]);
    }
}
