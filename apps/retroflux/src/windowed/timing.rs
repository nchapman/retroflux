//! Owner-thread timing, not presentation intervals or GPU execution time.

use std::time::Duration;

// About ten seconds at 60 Hz. Keep the long tail of startup visible in the
// totals without letting it dominate the steady-state percentiles forever.
const WINDOW: usize = 600;

#[derive(Default)]
pub(super) struct Timing {
    recent: Vec<(Duration, Duration)>,
    count: usize,
    over_budget: usize,
    last_over: usize,
    worst: Duration,
}

impl Timing {
    pub(super) fn new() -> Self {
        Self {
            recent: Vec::with_capacity(WINDOW),
            ..Self::default()
        }
    }

    pub(super) fn record(&mut self, step: usize, work: Duration, late: Duration, fps: f64) {
        if self.count < WINDOW {
            self.recent.push((work, late));
        } else {
            self.recent[self.count % WINDOW] = (work, late);
        }
        self.count += 1;
        self.worst = self.worst.max(work);
        if work > Duration::from_secs_f64(fps.recip()) {
            self.over_budget += 1;
            self.last_over = step;
        }
    }

    pub(super) fn report(mut self) {
        if self.recent.is_empty() {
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
            self.count,
            self.worst.as_secs_f64() * 1000.0
        );
        let work = self.percentiles(|(work, _)| work);
        let late = self.percentiles(|(_, late)| late);
        println!(
            "Recent {} steps (p50/p95/p99 ms): work {:.3}/{:.3}/{:.3}, lateness {:.3}/{:.3}/{:.3}",
            self.recent.len(),
            work[0],
            work[1],
            work[2],
            late[0],
            late[1],
            late[2]
        );
    }

    // Sorting happens only once playback has finished.
    fn percentiles(&mut self, value: impl Fn((Duration, Duration)) -> Duration) -> [f64; 3] {
        self.recent.sort_unstable_by_key(|&sample| value(sample));
        [50, 95, 99].map(|rank| {
            let index = (self.recent.len() * rank).div_ceil(100) - 1;
            value(self.recent[index]).as_secs_f64() * 1000.0
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_starts_roll_out_of_recent_samples_but_stay_in_the_totals() {
        let mut timing = Timing::new();
        timing.record(1, Duration::from_millis(100), Duration::ZERO, 60.0);
        assert_eq!(timing.percentiles(|s| s.0), [100.0; 3]);
        for n in 0..WINDOW {
            timing.record(
                n + 2,
                Duration::from_millis(20),
                Duration::from_millis((n % 100) as u64),
                50.0,
            );
        }
        assert_eq!(timing.percentiles(|s| s.0), [20.0; 3]);
        assert_eq!(timing.percentiles(|s| s.1), [49.0, 94.0, 98.0]);
        assert_eq!(timing.worst, Duration::from_millis(100));
        assert_eq!((timing.over_budget, timing.last_over), (1, 1));
    }
}
