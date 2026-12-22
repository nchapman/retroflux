//! Presentation deadlines only. Input repeat, video timestamps and emulation
//! have independent clocks.
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cadence(Duration);

impl Default for Cadence {
    fn default() -> Self {
        Self::from_millihertz(None)
    }
}

impl Cadence {
    pub(crate) fn from_millihertz(rate: Option<u32>) -> Self {
        // Ignore unknown modes and bogus driver reports. Keep fractional rates
        // such as 59.94 Hz rather than rounding the period to milliseconds.
        let mhz = rate
            .filter(|hz| (10_000..=1_000_000).contains(hz))
            .unwrap_or(60_000);
        Self(Duration::from_nanos(
            1_000_000_000_000_u64.div_ceil(u64::from(mhz)),
        ))
    }

    pub(crate) fn interval(self) -> Duration {
        self.0
    }

    pub(crate) fn animation(
        self,
        active: Option<std::ops::Range<Instant>>,
        now: Instant,
    ) -> Option<Instant> {
        active.map(|range| self.next(range.start, now).min(range.end))
    }

    /// First tick after `now`. Anchor to the start, not the previous wake:
    /// millisecond timers and missed frames must not slow down the animation.
    pub(crate) fn next(self, start: Instant, now: Instant) -> Instant {
        let period = self.interval().as_nanos();
        let phase = now.saturating_duration_since(start).as_nanos() % period;
        now.max(start) + Duration::from_nanos((period - phase) as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_rates_keep_fractional_precision_and_unknown_modes_fall_back_to_60() {
        for (rate, ns) in [
            (59_940, 16_683_351),
            (90_000, 11_111_112),
            (120_000, 8_333_334),
            (144_000, 6_944_445),
        ] {
            assert_eq!(
                Cadence::from_millihertz(Some(rate)).interval(),
                Duration::from_nanos(ns)
            );
        }
        for rate in [None, Some(0), Some(1), Some(u32::MAX)] {
            assert_eq!(
                Cadence::from_millihertz(rate).interval(),
                Duration::from_nanos(16_666_667)
            );
        }
    }

    #[test]
    fn late_wakes_skip_ticks_without_drifting_or_requesting_catch_up_frames() {
        let start = Instant::now();
        let rate = Cadence::from_millihertz(Some(120_000));
        let tick = rate.interval();
        assert_eq!(rate.next(start, start + tick), start + 2 * tick);
        assert_eq!(
            rate.next(start, start + Duration::from_millis(34)),
            start + 5 * tick
        );
    }
}
