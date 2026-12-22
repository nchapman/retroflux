use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, Command, value_parser};
use retroflux_audio::{Output, SoundError};
use retroflux_core::{AvInfo, Host, Session, Step};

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
    #[cfg(test)]
    pub fn ready(output: Output) -> Self {
        let (reply, result) = mpsc::channel();
        reply.send(Some(output)).unwrap();
        Self(result)
    }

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AudioConfig {
    pub mute: bool,
    pub device: Option<String>,
    pub latency_ms: u32,
    pub volume: u8,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            mute: false,
            device: None,
            latency_ms: 32,
            volume: 100,
        }
    }
}

pub(crate) fn open(config: &AudioConfig, mode: AvInfo) -> AppResult<Option<Sound>> {
    if config.mute {
        return Ok(None);
    }
    let id = config.device.as_deref();
    // A silent core may enable audio mid-step. Prime the converter with a
    // valid rate; actual writes always use the current negotiated rate.
    let initial_rate = if mode.sample_rate_hz == 0.0 {
        48_000.0
    } else {
        mode.sample_rate_hz
    };
    let output = match Output::open(id, initial_rate, config.latency_ms, config.volume) {
        Ok(output) => output,
        Err(error) if id.is_none() => {
            eprintln!("warning: audio unavailable, continuing muted: {error}");
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    Ok(Some(Sound::new(output, mode)))
}

pub(super) struct Sound(retroflux_audio::Sound);

impl Sound {
    pub(super) fn new(output: Output, mode: AvInfo) -> Self {
        Self(retroflux_audio::Sound::new(output, mode))
    }

    pub(super) fn output_rate(&self) -> u32 {
        self.0.stats().output.rate
    }

    pub(super) fn failed(&self) -> bool {
        self.0.failed()
    }

    pub(super) fn pressure_delay(&mut self, now: Instant) -> Option<Duration> {
        self.0.pressure_delay(now)
    }

    pub(super) fn pause(&mut self) {
        self.0.pause();
    }

    pub(super) fn soft_reset(&mut self) {
        self.0.soft_reset();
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
        let (result, failure) = active.0.step(session, host, mode, stalled);
        if let Some(error) = failure {
            match error {
                SoundError::Prepare(error) => {
                    eprintln!("warning: audio failed, continuing muted: {error}")
                }
                SoundError::Conversion(error) => {
                    eprintln!("warning: audio conversion failed, continuing muted: {error}")
                }
            }
            *sound = None;
        }
        result
    }

    pub(super) fn report(&self) {
        let stats = self.0.stats();
        let s = stats.output;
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
            stats.correction * 1e6
        );
        println!(
            "Audio queue: {} callbacks (max {} frames), {} trimmed, {} rejected, {} dropped before first playback; {} waits ({} ms, {} timeouts)",
            s.callbacks,
            s.largest_request,
            s.skipped,
            s.dropped - s.skipped,
            s.startup_dropped,
            stats.waits,
            stats.waited.as_millis(),
            stats.timeouts
        );
        if stats.silent != 0 {
            println!(
                "Audio startup: {} silent source frames served by device silence",
                stats.silent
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

#[cfg(test)]
mod tests;
