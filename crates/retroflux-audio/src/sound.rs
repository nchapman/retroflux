use std::cell::Cell;
use std::time::{Duration, Instant};

use retroflux_core::{AudioSink, AvInfo, AvSink, Host, RumbleMotor, Session, Step, StereoSample};
use retroflux_runtime::DriftControl;

use crate::{Output, Stats};

/// Playback failures are independent of the session's step result.
#[derive(Debug)]
pub enum SoundError {
    Prepare(Box<dyn std::error::Error>),
    Conversion(Box<dyn std::error::Error>),
}

#[derive(Debug, Clone, Copy)]
pub struct SoundStats {
    pub output: Stats,
    /// Fractional rate adjustment, not parts per million.
    pub correction: f64,
    pub waits: usize,
    pub timeouts: usize,
    pub waited: Duration,
    /// Silent source frames elided during startup.
    pub silent: u64,
}

/// Synchronizes a session's audio with a paced output and the host clock.
pub struct Sound {
    output: Output,
    drift: DriftControl,
    previous: Stats,
    mode: AvInfo,
    correction: f64,
    pressure: Pressure,
    opening: Opening,
}

#[derive(Default)]
struct Pressure {
    waiting: Option<(Instant, Duration)>,
    resume_after: Option<ResumeAfter>,
    waits: usize,
    timeouts: usize,
    waited: Duration,
}

enum ResumeAfter {
    Playback(u64),
    Callback(u64),
}

impl Sound {
    pub fn new(mut output: Output, mode: AvInfo) -> Self {
        output.set_paced(true);
        Self {
            previous: output.stats(),
            output,
            drift: DriftControl::default(),
            mode,
            correction: 0.0,
            pressure: Pressure::default(),
            opening: Opening::default(),
        }
    }

    /// Check for terminal output loss even when playback is paused or muted.
    pub fn failed(&self) -> bool {
        self.output.failed()
    }

    // Poll from the interruptible owner loop, never from a core write or the
    // device callback. Charge only time actually under pressure: loading a
    // game or running a silent intro can take longer than opening the stream.
    pub fn pressure_delay(&mut self, now: Instant) -> Option<Duration> {
        let stats = self.output.stats();
        let pressure = &mut self.pressure;
        if let Some(resume) = &pressure.resume_after {
            // A callback can acknowledge a flush without playing anything.
            // On the original timeline only actual playback proves recovery.
            let progressed = match resume {
                ResumeAfter::Playback(played) => stats.played != *played,
                ResumeAfter::Callback(callbacks) => stats.callbacks != *callbacks,
            };
            if !progressed {
                return None;
            }
            pressure.resume_after = None;
            self.output.set_paced(true);
        }
        // Ordinary jitter and oscillator drift belong to the resampler. Once
        // a burst hits high water, drain to target rather than repeatedly
        // restarting the clock a callback at a time.
        let limit = if stats.running && pressure.waiting.is_none() {
            stats.high_water
        } else {
            stats.target
        };
        if stats.queued < limit || self.output.failed() {
            if let Some((start, _)) = pressure.waiting.take() {
                pressure.waited += now.saturating_duration_since(start);
            }
            return None;
        }
        let (start, budget) = *pressure.waiting.get_or_insert_with(|| {
            pressure.waits += 1;
            // Only extend the normal wait for burst frames actually queued.
            let mut budget = Duration::from_secs_f64(
                (stats.capacity + stats.overflow) as f64 / f64::from(stats.rate),
            );
            if stats.played == 0 {
                budget = budget.max(Duration::from_millis(500));
            }
            (now, budget)
        });
        let elapsed = now.saturating_duration_since(start);
        if elapsed < budget {
            // Far above target, avoid waking the owner every 2 ms. Leave a
            // callback of margin for its unknown phase, and recheck within
            // one 60 Hz frame even if the device changes its request size.
            let excess = (stats.queued + stats.overflow - stats.target)
                .saturating_sub(stats.largest_request);
            let delay = Duration::from_secs_f64(excess as f64 / f64::from(stats.rate))
                .clamp(Duration::from_millis(2), Duration::from_millis(16));
            return Some(delay.min(budget - elapsed));
        }
        // A dead stream must not cost another timeout on every frame.
        pressure.waited += elapsed;
        pressure.waiting = None;
        pressure.timeouts += 1;
        pressure.resume_after = Some(ResumeAfter::Playback(stats.played));
        self.output.set_paced(false);
        None
    }

    pub fn soft_reset(&mut self) {
        self.pause();
        self.opening.started = false;
    }

    fn flush(&mut self, fade: bool) {
        self.pressure.waiting = None;
        self.output.reset_queue(fade);
        if self.pressure.resume_after.is_some() {
            // Protect the first new burst even if the callback returns during
            // its write. The FIFO remains bounded; don't wait again until
            // there's evidence the device has actually made progress.
            self.output.set_paced(true);
            self.pressure.resume_after = Some(ResumeAfter::Callback(self.output.stats().callbacks));
        }
    }

    /// Discard the old timeline immediately. The callback ramps to silence
    /// and fades in fresh samples without stopping the stream.
    pub fn pause(&mut self) {
        self.flush(true);
        self.drift = DriftControl::default();
        self.correction = 0.0;
        self.previous = self.output.stats();
    }

    /// Give the callback a short opportunity to finish the tail before
    /// releasing the device. Never wait for a drain or for menu pauses.
    pub fn close(self) {
        self.output.close();
    }

    fn prepare(&mut self, mode: AvInfo, stalled: bool) -> Result<(), Box<dyn std::error::Error>> {
        let stats = self.output.stats();
        if stalled {
            self.flush(false);
        }
        if stalled
            || !stats.running
            || stats.underruns != self.previous.underruns
            || stats.dropped != self.previous.dropped
            || stats.xruns != self.previous.xruns
            || self.mode.sample_rate_hz != mode.sample_rate_hz
            || self.mode.frames_per_second != mode.frames_per_second
        {
            self.drift = DriftControl::default();
            self.correction = 0.0;
        } else {
            let duration = |frames| Duration::from_secs_f64(frames as f64 / f64::from(stats.rate));
            self.correction = self.drift.update(
                duration(stats.queued),
                duration(stats.target),
                Duration::from_secs_f64(mode.frames_per_second.recip()),
            );
        }
        self.mode = mode;
        self.previous = stats;
        self.output.prepare(mode.frames_per_second, self.correction)
    }

    /// Step exactly once, forwarding source samples to the host even when
    /// playback fails. The caller decides whether to keep a failed output.
    pub fn step<S: Session>(
        &mut self,
        session: &mut S,
        mut host: Host<'_>,
        mode: AvInfo,
        stalled: bool,
    ) -> (Result<Step, S::Error>, Option<SoundError>) {
        if let Err(error) = self.prepare(mode, stalled) {
            return (session.step(&mut host), Some(SoundError::Prepare(error)));
        }
        // AV changes are synchronous and can split two writes in the same step.
        let rate = Cell::new(mode.sample_rate_hz);
        let mut audio = Samples {
            rate: &rate,
            count: host.audio,
            output: &mut self.output,
            opening: &mut self.opening,
            error: None,
        };
        let result = session.step(&mut Host {
            video: host.video,
            input: host.input,
            av: &mut Modes {
                rate: &rate,
                clock: host.av,
            },
            audio: &mut audio,
        });
        audio.opening.finish_step();
        (result, audio.error.map(SoundError::Conversion))
    }

    pub fn stats(&self) -> SoundStats {
        SoundStats {
            output: self.output.stats(),
            correction: self.correction,
            waits: self.pressure.waits,
            timeouts: self.pressure.timeouts,
            waited: self.pressure.waited,
            silent: self.opening.silent,
        }
    }
}

struct Modes<'a> {
    rate: &'a Cell<f64>,
    clock: &'a mut dyn AvSink,
}

impl AvSink for Modes<'_> {
    fn message(&mut self, text: &str, frames: u32) -> bool {
        self.clock.message(text, frames)
    }

    fn supports_rumble(&self) -> bool {
        self.clock.supports_rumble()
    }

    fn rumble_needs_refresh(&self, port: u32, motor: RumbleMotor) -> bool {
        self.clock.rumble_needs_refresh(port, motor)
    }

    fn set_rumble(&mut self, port: u32, motor: RumbleMotor, strength: u16) -> bool {
        self.clock.set_rumble(port, motor, strength)
    }

    fn configure(&mut self, info: AvInfo) -> bool {
        let rate = info.sample_rate_hz;
        if (rate != 0.0 && !(8000.0..=192000.0).contains(&rate)) || !self.clock.configure(info) {
            return false;
        }
        self.rate.set(info.sample_rate_hz);
        true
    }
}

// The device already emits silence while priming. Some cores send hundreds
// of milliseconds of zeros and then block loading. Only elide wholly silent
// opening steps, never the lead-in to a signal within a step at this rate.
#[derive(Default)]
struct Opening {
    silent: u64,
    started: bool,
    deferred: usize,
    rate: f64,
}

impl Opening {
    fn finish_step(&mut self) {
        self.silent += std::mem::take(&mut self.deferred) as u64;
    }

    fn write(
        &mut self,
        output: &mut Output,
        rate: f64,
        samples: &[StereoSample],
    ) -> Result<(), Box<dyn std::error::Error>> {
        if self.started {
            return output.write(rate, samples);
        }
        if self.rate != rate {
            self.finish_step();
            self.rate = rate;
        }
        if samples.iter().all(|s| s.left == 0 && s.right == 0) {
            self.deferred += samples.len();
            return Ok(());
        }
        self.started = true;
        // Restore the entire first active step regardless of callback sizes.
        const ZEROS: [StereoSample; 512] = [StereoSample { left: 0, right: 0 }; 512];
        while self.deferred != 0 {
            let n = self.deferred.min(ZEROS.len());
            output.write(rate, &ZEROS[..n])?;
            self.deferred -= n;
        }
        output.write(rate, samples)
    }
}

struct Samples<'a> {
    opening: &'a mut Opening,
    rate: &'a Cell<f64>,
    count: &'a mut dyn AudioSink,
    output: &'a mut Output,
    error: Option<Box<dyn std::error::Error>>,
}

impl AudioSink for Samples<'_> {
    fn buffer(&self) -> Option<retroflux_core::AudioBuffer> {
        if self.rate.get() == 0.0 {
            return None;
        }
        let stats = self.output.stats();
        Some(retroflux_core::AudioBuffer {
            queued: stats.queued,
            capacity: stats.capacity,
            rate_hz: stats.rate,
            running: stats.running,
        })
    }

    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        if self.rate.get() != 0.0 && self.error.is_none() {
            self.error = self
                .opening
                .write(self.output, self.rate.get(), samples)
                .err();
        }
        self.count.write_samples(samples)
    }
}

#[cfg(test)]
mod tests;
