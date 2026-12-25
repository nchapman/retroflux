//! Count PCM only during replay steps. Require one fixed clock from power-on.
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_core::{AvInfo, AvSink};
use serde_json::{Value, json};
use tempfile::NamedTempFile;

use super::{AppResult, Channel, Frame, Peer, Replay, peer::WorkerSettings, recording};
use crate::firmware;

pub(super) fn command(core: Arg, option: Arg, content: Arg) -> Command {
    Command::new("audio-probe")
        .about("Measure raw stereo audio from a recorded replay and print JSON")
        .arg(core)
        .arg(recording::replay_arg().required(true))
        .arg(option)
        .arg(firmware::argument())
        .arg(
            Arg::new("candidate")
                .long("candidate")
                .action(ArgAction::SetTrue)
                .help("Select the recording's candidate controller layout (default: reference)"),
        )
        .arg(
            Arg::new("frames")
                .long("frames")
                .value_name("N")
                .value_parser(value_parser!(u64).range(1..))
                .help("Maximum number of replay steps"),
        )
        .arg(
            Arg::new("pcm")
                .long("pcm")
                .value_name("NEW_FILE")
                .value_parser(value_parser!(PathBuf))
                .help("Save private headerless interleaved stereo S16LE (never overwrite)"),
        )
        .arg(content.required(true))
}

// The normal AV channel is Debug text for comparisons. Probe workers instead
// expose the rate as LE f64 and check every configuration, even within a step.
#[derive(Clone, Default)]
pub(super) struct Clock {
    rate: Option<[u8; 8]>,
    error: Option<&'static str>,
}

impl AvSink for Clock {
    fn configure(&mut self, info: AvInfo) -> bool {
        let rate = info.sample_rate_hz.to_le_bytes();
        if !info.is_valid() || info.sample_rate_hz <= 0.0 {
            self.error = Some("invalid AV mode or missing audio clock");
        } else if self.rate.get_or_insert(rate) != &rate {
            self.error = Some("audio sample rate changed during replay");
        }
        // Preserve the normal worker response; fail at the next snapshot.
        true
    }
}

impl Clock {
    pub(super) fn bytes(&self) -> AppResult<&[u8]> {
        if let Some(error) = self.error {
            return Err(error.into());
        }
        Ok(self.rate.as_ref().ok_or("missing AV mode")?)
    }
}

#[derive(Default)]
struct Levels {
    sum: i128,
    squares: i128,
    clip_min: u64,
    clip_max: u64,
}

impl Levels {
    fn add(&mut self, sample: i16) {
        self.clip_min += u64::from(sample == i16::MIN);
        self.clip_max += u64::from(sample == i16::MAX);
        let value = i128::from(sample);
        self.sum += value;
        self.squares += value * value;
    }

    fn report(&self, pairs: u64) -> Value {
        let count = pairs as f64;
        json!({
            "clip_min": self.clip_min,
            "clip_max": self.clip_max,
            "rms": (pairs > 0).then(|| (self.squares as f64 / count).sqrt()),
            "dc": (pairs > 0).then(|| self.sum as f64 / count),
        })
    }
}

#[derive(Default)]
struct Audio {
    pairs: u64,
    hash: blake3::Hasher,
    first_active_step: Option<u64>,
    left: Levels,
    right: Levels,
}

impl Audio {
    fn observe(&mut self, step: u64, pcm: &[u8]) -> AppResult<()> {
        let (pairs, tail) = pcm.as_chunks::<4>();
        if !tail.is_empty() {
            return Err(format!("incomplete stereo pair at step {step}").into());
        }
        self.pairs = self
            .pairs
            .checked_add(pairs.len() as u64)
            .ok_or("too many stereo pairs")?;
        self.hash.update(pcm);
        for &[a, b, c, d] in pairs {
            let left = i16::from_le_bytes([a, b]);
            let right = i16::from_le_bytes([c, d]);
            if left != 0 || right != 0 {
                self.first_active_step.get_or_insert(step);
            }
            self.left.add(left);
            self.right.add(right);
        }
        Ok(())
    }
}

fn pending(path: &Path) -> AppResult<NamedTempFile> {
    match path.symlink_metadata() {
        Ok(_) => return Err("--pcm destination already exists".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let directory = path.parent().ok_or("expected --pcm file name")?;
    Ok(NamedTempFile::new_in(Path::new(".").join(directory))?)
}

pub(crate) fn run(args: &ArgMatches) -> AppResult<()> {
    let mut replay = Replay::open(args.get_one::<PathBuf>("replay-input").unwrap())?;
    let frames = replay
        .frames()
        .min(args.get_one::<u64>("frames").copied().unwrap_or(u64::MAX));
    let firmware = firmware::Firmware::standalone(args)?;
    let path = args.get_one::<PathBuf>("pcm");
    let mut file = path.map(|p| pending(p)).transpose()?;
    let mut peer = Peer::launch(
        "audio-probe",
        args.get_one::<PathBuf>("core").unwrap(),
        args.get_many::<String>("set-option").into_iter().flatten(),
        args.get_one::<PathBuf>("content"),
        &[Channel::Audio, Channel::Av],
        WorkerSettings {
            devices: if args.get_flag("candidate") {
                &replay.layout().candidate
            } else {
                &replay.layout().reference
            },
            recording: true,
            single_pad: replay.single_pad(),
            audio_probe: true,
            ..Default::default()
        },
        &firmware,
    )?;
    let initial = peer.receive(0)?;
    // On error Peer::drop terminates the worker. Only wait for a clean
    // teardown on success, so a second failure cannot hide the diagnosis.
    replay.check_content(initial.content.ok_or("missing worker content ID")?)?;
    let rate = f64::from_le_bytes(
        peer.inspect(1)?
            .try_into()
            .map_err(|_| "invalid worker AV data")?,
    );
    if !rate.is_finite() || rate <= 0.0 {
        return Err("invalid worker sample rate".into());
    }
    let mut audio = Audio::default();
    for step in 1..=frames {
        peer.step(Frame(replay.read_frame()?))?;
        let summary = peer.receive(step)?;
        if summary.shutdown && step < frames {
            return Err(
                format!("core requested shutdown at step {step} before step {frames}").into(),
            );
        }
        let pcm = peer.inspect(0)?;
        audio.observe(step, &pcm)?;
        if let Some(file) = &mut file {
            file.write_all(&pcm)?;
        }
    }
    peer.close()?;
    if let (Some(file), Some(path)) = (file, path) {
        file.as_file().sync_all()?;
        file.persist_noclobber(path)?;
    }
    let report = json!({
        "sample_rate_hz": rate,
        "frames": frames,
        "stereo_pairs": audio.pairs,
        "pcm_blake3": audio.hash.finalize().to_string(),
        "first_active_step": audio.first_active_step,
        "left": audio.left.report(audio.pairs),
        "right": audio.right.report(audio.pairs),
    });
    writeln!(io::stdout().lock(), "{report}")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_statistics_include_silence_and_both_signed_rails() {
        let mut audio = Audio::default();
        assert!(audio.left.report(0)["rms"].is_null());
        audio.observe(1, &[]).unwrap();
        audio.observe(2, &[0; 4]).unwrap();
        assert_eq!(audio.first_active_step, None);
        audio.observe(3, &[0, 128, 255, 127]).unwrap();
        audio.observe(4, &[0, 128, 1, 0]).unwrap();
        assert_eq!(audio.first_active_step, Some(3));
        assert_eq!(audio.pairs, 3);
        assert_eq!(
            audio.left.report(3),
            json!({
                "clip_min": 2, "clip_max": 0, "dc": -65536.0 / 3.0,
                "rms": (2147483648.0_f64 / 3.0).sqrt(),
            })
        );
        assert_eq!(
            audio.right.report(3),
            json!({
                "clip_min": 0, "clip_max": 1, "dc": 32768.0 / 3.0,
                "rms": (1073676290.0_f64 / 3.0).sqrt(),
            })
        );
        assert!(audio.observe(5, &[0; 6]).is_err());
    }

    #[test]
    fn clock_rejects_missing_invalid_and_transient_rate_changes() {
        let mode = |sample_rate_hz| AvInfo {
            geometry: retroflux_core::Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.0,
            sample_rate_hz,
        };
        assert!(Clock::default().bytes().is_err());
        for rate in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let mut clock = Clock::default();
            assert!(clock.configure(mode(rate)));
            assert!(clock.bytes().is_err());
        }
        let mut clock = Clock::default();
        assert!(clock.configure(mode(44100.5)));
        assert!(clock.configure(mode(44100.5)));
        assert_eq!(clock.bytes().unwrap(), 44100.5_f64.to_le_bytes());
        assert!(clock.configure(mode(48000.0)));
        assert!(clock.configure(mode(44100.5)));
        assert!(clock.bytes().is_err());
    }
}
