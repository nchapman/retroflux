use std::cell::Cell;
use std::time::Duration;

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

pub(super) struct Sound {
    output: Output,
    drift: DriftControl,
    previous: Stats,
    mode: AvInfo,
    correction: f64,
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

    fn new(output: Output, mode: AvInfo) -> Self {
        Self {
            previous: output.stats(),
            output,
            drift: DriftControl::default(),
            mode,
            correction: 0.0,
        }
    }

    pub(super) fn pause(&mut self) {
        self.output.reset();
        self.drift = DriftControl::default();
        self.correction = 0.0;
        self.previous = self.output.stats();
    }

    fn prepare(&mut self, mode: AvInfo, stalled: bool) -> AppResult<()> {
        let stats = self.output.stats();
        if stalled {
            self.output.reset();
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

struct Samples<'a> {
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
            self.error = self.output.write(self.rate.get(), samples).err();
        }
        self.count.write_samples(samples)
    }
}

#[cfg(test)]
mod tests;
