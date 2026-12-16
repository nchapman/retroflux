use std::time::Duration;

/// Correct oscillator drift in resampling, never in the emulation clock.
#[derive(Default)]
pub struct DriftControl {
    filtered: f64,
    integral: f64,
    correction: f64,
}

impl DriftControl {
    /// Sample just before producing a step. The queue is normally at its trough
    /// then, so compare the estimated *mean* against the target. All errors are
    /// in seconds, independent of sample rate or the size of a device callback.
    pub fn update(&mut self, queued: Duration, target: Duration, period: Duration) -> f64 {
        const LIMIT: f64 = 0.005;
        let dt = period.as_secs_f64().min(0.1);
        let error = target.as_secs_f64() - queued.as_secs_f64() - 0.5 * dt;
        // Half-second low-pass, then PI with conditional integration at the rails.
        self.filtered += dt / (0.5 + dt) * (error - self.filtered);
        let p = 0.55 * self.filtered;
        let demand = p + self.integral;
        if demand.abs() < LIMIT || demand.signum() != self.filtered.signum() {
            self.integral = (self.integral + 0.055 * dt * self.filtered).clamp(-LIMIT, LIMIT);
        }
        let slew = 0.002 * dt;
        self.correction +=
            ((p + self.integral).clamp(-LIMIT, LIMIT) - self.correction).clamp(-slew, slew);
        self.correction
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overload_is_limited_and_does_not_wind_up_the_integral() {
        let mut control = DriftControl::default();
        let period = Duration::from_millis(20);
        let mut previous = 0.0;
        for _ in 0..3000 {
            let rate = control.update(Duration::ZERO, period, period);
            assert!((rate - previous).abs() < 0.000041);
            assert!((0.0..=0.005).contains(&rate));
            previous = rate;
        }
        assert_eq!(previous, 0.005);
        for _ in 0..200 {
            previous = control.update(period, period, period);
        }
        assert!(previous < 0.0);
    }

    #[test]
    fn hour_of_variable_callbacks_and_jitter_tracks_device_drift_at_native_speed() {
        use crate::PlaybackClock;
        use retroflux_core::{AvInfo, AvSink, Geometry};
        use std::time::Instant;

        for (fps, ppm) in [(59.72750056960583, 100.0), (59.94, -200.0), (50.0, 500.0)] {
            let mut clock = PlaybackClock::default();
            assert!(clock.configure(AvInfo {
                geometry: Geometry {
                    width: 160,
                    height: 144,
                    aspect_ratio: None
                },
                frames_per_second: fps,
                sample_rate_hz: 32768.0,
            }));
            let start = Instant::now();
            let mut deadline = start;
            let period = Duration::from_secs_f64(1.0 / fps);
            let mut control = DriftControl::default();
            let mut callback = 0;
            let mut next = 0.0;
            let mut queue: f64 = 0.0;
            let mut running = false;
            let mut correction_sum = 0.0;
            let mut fill_sum = 0.0;
            let steps = (3600.0 * fps) as u32;
            for i in 0..steps {
                let now = deadline + Duration::from_micros(u64::from((i * 719) % 2400));
                while next < now.duration_since(start).as_secs_f64() {
                    let frames = [128, 256, 512, 256][callback % 4];
                    running |= queue >= 1536.0;
                    if running {
                        queue -= f64::from(frames);
                        assert!(queue >= 0.0, "underrun at {i}, {ppm} ppm");
                    }
                    next += f64::from(frames) / (48000.0 * (1.0 + ppm * 1e-6));
                    callback += 1;
                }
                let correction = if running {
                    control.update(
                        Duration::from_secs_f64(queue / 48000.0),
                        Duration::from_millis(32),
                        period,
                    )
                } else {
                    0.0
                };
                correction_sum += correction;
                fill_sum += queue / 48000.0 + 0.5 / fps;
                // Model integer core batches, not the cost of a billion sinc conversions.
                let produced = |n: u32| (f64::from(n) * 32768.0 / fps).floor();
                queue += (produced(i + 1) - produced(i)) * 48000.0 / 32768.0 * (1.0 + correction);
                assert!(queue < 48000.0 * 0.064, "excessive fill at {i}, {ppm} ppm");
                deadline = clock.next_deadline(now).unwrap();
            }
            assert_eq!(deadline, start + period * steps);
            assert!((correction_sum * 1e6 / f64::from(steps) - ppm).abs() < 6.0);
            assert!((fill_sum / f64::from(steps) - 0.032).abs() < 0.0005);
        }
    }
}
