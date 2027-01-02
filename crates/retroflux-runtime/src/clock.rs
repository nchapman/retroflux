use std::time::{Duration, Instant};

use retroflux_core::{AvInfo, AvSink};

/// Only retain the current AV mode for open-ended playback. The caller supplies
/// the monotonic time at the start of each step, not the time a redraw arrives.
#[derive(Clone, Default)]
pub struct PlaybackClock {
    current: Option<AvInfo>,
    period: Duration,
    speed: Option<f32>,
    deadline: Option<Instant>,
    last_step: Option<Instant>,
}

impl PlaybackClock {
    pub fn current(&self) -> Option<AvInfo> {
        self.current
    }

    /// Discard the previous timeline without changing the negotiated AV mode.
    pub fn restart(&mut self) {
        self.deadline = None;
        self.last_step = None;
    }

    /// None is normal playback; values below one mean unthrottled.
    pub fn set_speed(&mut self, speed: Option<f32>) {
        if self.speed != speed {
            self.speed = speed;
            self.restart();
        }
    }

    pub fn lateness(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.deadline.unwrap_or(now))
    }

    fn needs_rebase(&self, now: Instant) -> bool {
        self.lateness(now) > self.period.saturating_mul(3)
    }

    /// A discontinuity in production, not just accumulated deadline drift.
    /// RetroArch 69a4f0e runloop.c:7489–7514 also corrects late pacing
    /// independently of audio rate control (audio/audio_driver.c:511–523).
    pub fn stalled(&self, now: Instant) -> bool {
        self.needs_rebase(now)
            && self.last_step.is_some_and(|last| {
                now.saturating_duration_since(last) > self.period.saturating_mul(3)
            })
    }

    /// Advance after one step. Stay on the original timeline through normal
    /// scheduling jitter, but don't replay a backlog after sleep or a long stall.
    pub fn next_deadline(&mut self, now: Instant) -> Option<Instant> {
        self.current?;
        let previous = self.deadline.unwrap_or(now);
        let base = if self.needs_rebase(now) {
            now
        } else {
            previous
        };
        self.last_step = Some(now);
        let period = match self.speed {
            None => self.period,
            Some(ratio) if ratio >= 1.0 => self.period.div_f64(ratio.into()),
            Some(_) => return Some(now),
        };
        self.deadline = base.checked_add(period);
        self.deadline
    }
}

impl AvSink for PlaybackClock {
    fn configure(&mut self, info: AvInfo) -> bool {
        let Ok(period) = Duration::try_from_secs_f64(info.frames_per_second.recip()) else {
            return false;
        };
        if !info.is_valid() || period.is_zero() {
            return false;
        }
        if period != self.period {
            self.restart();
        }
        self.period = period;
        self.current = Some(info);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_core::Geometry;

    const MODE: AvInfo = AvInfo {
        geometry: Geometry {
            width: 160,
            height: 144,
            aspect_ratio: None,
        },
        frames_per_second: 59.94,
        sample_rate_hz: 48000.0,
    };

    #[test]
    fn speed_changes_rebase_without_catch_up() {
        let mut clock = PlaybackClock::default();
        assert!(clock.configure(MODE));
        let start = Instant::now();
        clock.set_speed(Some(0.0));
        assert_eq!(clock.next_deadline(start), Some(start));
        clock.set_speed(Some(2.0));
        let period = Duration::from_secs_f64(1.0 / 59.94);
        assert_eq!(clock.next_deadline(start), Some(start + period / 2));
        clock.set_speed(None);
        assert_eq!(clock.next_deadline(start), Some(start + period));
    }

    #[test]
    fn jitter_and_geometry_changes_do_not_shift_the_clock() {
        let mut clock = PlaybackClock::default();
        let start = Instant::now();
        let period = Duration::from_secs_f64(1.0 / 59.94);
        assert!(clock.configure(MODE));
        let first = clock.next_deadline(start).unwrap();
        assert_eq!(first, start + period);
        let mut resized = MODE;
        resized.geometry.width = 320;
        assert!(clock.configure(resized));
        assert_eq!(
            clock.next_deadline(first + Duration::from_millis(2)),
            Some(first + period)
        );
        assert_eq!(clock.current(), Some(resized));
    }

    #[test]
    fn accumulated_lateness_rebases_but_only_a_gap_signals_a_stall() {
        let mut clock = PlaybackClock::default();
        assert!(clock.configure(AvInfo {
            frames_per_second: 50.,
            ..MODE
        }));
        let start = Instant::now();
        let mut due = clock.next_deadline(start).unwrap();
        for step in 1..=61 {
            let now = start + Duration::from_millis(step * 21);
            assert!(!clock.stalled(now));
            due = clock.next_deadline(now).unwrap();
        }
        assert_eq!(due, start + Duration::from_millis(61 * 21 + 20));
        let gap = due + Duration::from_millis(61);
        assert!(clock.stalled(gap));
        assert_eq!(
            clock.next_deadline(gap),
            Some(gap + Duration::from_millis(20))
        );
    }

    #[test]
    fn resyncs_after_stalls_and_rate_changes_but_not_rejected_modes() {
        let mut clock = PlaybackClock::default();
        let now = Instant::now();
        assert_eq!(clock.next_deadline(now), None);
        assert!(clock.configure(MODE));
        clock.next_deadline(now);
        for fps in [0.0, f64::NAN, f64::MAX, f64::MIN_POSITIVE] {
            assert!(!clock.configure(AvInfo {
                frames_per_second: fps,
                ..MODE
            }));
        }
        assert_eq!(clock.current(), Some(MODE));
        let wake = now + Duration::from_secs(60);
        assert!(clock.stalled(wake));
        let next = clock.next_deadline(wake).unwrap();
        assert!(!clock.stalled(wake));
        assert_eq!(next, wake + Duration::from_secs_f64(1.0 / 59.94));
        assert!(clock.configure(AvInfo {
            frames_per_second: 50.0,
            ..MODE
        }));
        assert_eq!(
            clock.next_deadline(next),
            Some(next + Duration::from_millis(20))
        );
    }
}
