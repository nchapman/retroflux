use std::cell::Cell;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_audio::{Output, Stats};
use retroflux_core::{AudioSink, AvInfo, AvSink, Host, RumbleMotor, Session, Step, StereoSample};
use retroflux_runtime::DriftControl;

use super::AppResult;

pub(super) fn arguments(run: Command) -> Command {
    run.arg(
        Arg::new("mute")
            .long("mute")
            .action(ArgAction::SetTrue)
            .conflicts_with("headless")
            .help("Skip audio device setup"),
    )
    .arg(
        Arg::new("audio-device")
            .long("audio-device")
            .value_name("ID")
            .conflicts_with_all(["headless", "mute"])
            .help("Output ID from audio-devices (default: system output)"),
    )
    .arg(
        Arg::new("volume")
            .long("volume")
            .value_name("PERCENT")
            .default_value("100")
            .value_parser(value_parser!(u8).range(0..=100))
            .conflicts_with_all(["headless", "mute"])
            .help("Output gain from 0 to 100"),
    )
    .arg(
        Arg::new("audio-latency")
            .long("audio-latency")
            .value_name("MS")
            .default_value("32")
            .value_parser(value_parser!(u32).range(16..=128))
            .conflicts_with_all(["headless", "mute"])
            .help("Software queue target in milliseconds (16–128, not total latency)"),
    )
}

/// Prepare one default device while the user picks a game. A slow open
/// never blocks the event loop, and idle browsing won't hold a stream open.
pub(crate) struct Warmup {
    claim: mpsc::SyncSender<mpsc::Sender<Option<Output>>>,
    worker: thread::JoinHandle<()>,
}

impl Warmup {
    pub fn prepare(slot: &mut Option<Self>) {
        if slot.as_ref().is_some_and(|job| !job.worker.is_finished()) {
            return;
        }
        let (claim, requested) = mpsc::sync_channel::<mpsc::Sender<Option<Output>>>(1);
        *slot = thread::Builder::new()
            .name("retroflux-audio".into())
            .spawn(move || {
                let output = Output::open(None, 48_000.0, 32, 100).ok();
                if let Ok(reply) = requested.recv_timeout(Duration::from_secs(5)) {
                    let _ = reply.send(output);
                }
            })
            .ok()
            .map(|worker| Self { claim, worker });
    }

    // Retain the handle in the launcher. A hung driver can occupy at most
    // one worker even after a timed-out claim and repeated launches.
    pub fn claim(slot: &mut Option<Self>) -> Prepared {
        Self::prepare(slot);
        let (reply, result) = mpsc::channel();
        if let Some(job) = slot {
            let _ = job.claim.try_send(reply);
        }
        Prepared(result)
    }
}

pub(crate) struct Prepared(mpsc::Receiver<Option<Output>>);

impl Prepared {
    pub fn receive(self) -> Option<Output> {
        let output = self
            .0
            .recv_timeout(Duration::from_millis(200))
            .ok()
            .flatten();
        if output.is_none() {
            eprintln!("warning: audio unavailable or slow to open, continuing muted");
        }
        output
    }
}

pub(super) struct Sound {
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
    pub(super) fn open(args: &ArgMatches, mode: AvInfo) -> AppResult<Option<Self>> {
        if args.get_flag("mute") {
            return Ok(None);
        }
        let id = args.get_one::<String>("audio-device").map(String::as_str);
        // A silent core may enable audio mid-step. Prime the converter with a
        // valid rate; actual writes always use the current negotiated rate.
        let initial_rate = if mode.sample_rate_hz == 0.0 {
            48_000.0
        } else {
            mode.sample_rate_hz
        };
        let output = match Output::open(
            id,
            initial_rate,
            *args.get_one("audio-latency").unwrap(),
            *args.get_one("volume").unwrap(),
        ) {
            Ok(output) => output,
            Err(error) if id.is_none() => {
                eprintln!("warning: audio unavailable, continuing muted: {error}");
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        Ok(Some(Self::new(output, mode)))
    }

    pub(super) fn new(mut output: Output, mode: AvInfo) -> Self {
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

    // Poll from the interruptible owner loop, never from a core write or the
    // device callback. Charge only time actually under pressure: loading a
    // game or running a silent intro can take longer than opening the stream.
    pub(super) fn pressure_delay(&mut self, now: Instant) -> Option<Duration> {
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

    pub(super) fn soft_reset(&mut self) {
        self.pause();
        self.opening.started = false;
    }

    fn flush(&mut self) {
        self.pressure.waiting = None;
        self.output.reset();
        if self.pressure.resume_after.is_some() {
            // Protect the first new burst even if the callback returns during
            // its write. The FIFO remains bounded; don't wait again until
            // there's evidence the device has actually made progress.
            self.output.set_paced(true);
            self.pressure.resume_after = Some(ResumeAfter::Callback(self.output.stats().callbacks));
        }
    }

    pub(super) fn pause(&mut self) {
        self.flush();
        self.drift = DriftControl::default();
        self.correction = 0.0;
        self.previous = self.output.stats();
    }

    fn prepare(&mut self, mode: AvInfo, stalled: bool) -> AppResult<()> {
        let stats = self.output.stats();
        if stalled {
            self.flush();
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

    pub(super) fn step<S: Session>(
        sound: &mut Option<Self>,
        session: &mut S,
        mut host: Host<'_>,
        mode: AvInfo,
        stalled: bool,
    ) -> Result<Step, S::Error> {
        let Some(active) = sound else {
            return session.step(&mut host);
        };
        if let Err(error) = active.prepare(mode, stalled) {
            eprintln!("warning: audio failed, continuing muted: {error}");
            *sound = None;
            return session.step(&mut host);
        }
        // AV changes are synchronous and can split two writes in the same step.
        let rate = Cell::new(mode.sample_rate_hz);
        let mut audio = Samples {
            rate: &rate,
            count: host.audio,
            output: &mut active.output,
            opening: &mut active.opening,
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
        if let Some(error) = audio.error {
            eprintln!("warning: audio conversion failed, continuing muted: {error}");
            *sound = None;
        }
        result
    }

    pub(super) fn report(&self) {
        let s = self.output.stats();
        println!(
            "Output: {} Hz, {} played, {}/{} queued (target {} / {:.1} ms), {} underruns, {} dropped, {} device xruns, {:+.0} ppm",
            s.rate,
            s.played,
            s.queued,
            s.capacity,
            s.target,
            1000.0 * s.target as f64 / f64::from(s.rate),
            s.underruns,
            s.dropped,
            s.xruns,
            self.correction * 1e6
        );
        println!(
            "Audio queue: {} callbacks (max {} frames), {} trimmed, {} rejected, {} dropped before first playback; {} waits ({} ms, {} timeouts)",
            s.callbacks,
            s.largest_request,
            s.skipped,
            s.dropped - s.skipped,
            s.startup_dropped,
            self.pressure.waits,
            self.pressure.waited.as_millis(),
            self.pressure.timeouts
        );
        if self.opening.silent != 0 {
            println!(
                "Audio startup: {} silent source frames served by device silence",
                self.opening.silent
            );
        }
        if s.overflow != 0 {
            println!(
                "Audio burst reserve: {} additional frames queued",
                s.overflow
            );
        }
        if let Some(played) = s.first_drop_after {
            println!("First audio drop after {played} device frames played");
        }
    }
}

struct Modes<'a> {
    rate: &'a Cell<f64>,
    clock: &'a mut dyn AvSink,
}

impl AvSink for Modes<'_> {
    fn supports_rumble(&self) -> bool {
        self.clock.supports_rumble()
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

    fn write(&mut self, output: &mut Output, rate: f64, samples: &[StereoSample]) -> AppResult<()> {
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
