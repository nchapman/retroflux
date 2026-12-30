//! Exercise a trusted software export through the public loader, not the native SDK.
use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_core::{
    AudioSink, AvInfo, AvSink, Control, Host, InputSource, PixelFormat, Rtc, SaveRam, SaveState,
    Session, Step, StereoSample, VideoFrame, VideoSink,
};
use retroflux_libretro::{Directories, LibretroCore, LibretroSession, MemoryRegion};
use serde_json::{Value, json};

use super::AppResult;

pub(super) fn command() -> Command {
    Command::new("conformance")
        .about("Check a trusted software libretro export in process (JSON, not a parity test)")
        .arg(
            Arg::new("core")
                .long("core")
                .value_name("PATH")
                .required(true)
                .value_parser(value_parser!(PathBuf))
                .help("Trusted native library safe to initialize repeatedly"),
        )
        .arg(
            Arg::new("content")
                .long("content")
                .value_name("PATH")
                .value_parser(value_parser!(PathBuf))
                .help("Load this file instead of requesting no content"),
        )
        .arg(
            Arg::new("frames")
                .long("frames")
                .value_name("N")
                .default_value("60")
                .value_parser(value_parser!(u32).range(1..=10000))
                .help("Neutral-input steps (1–10000), excluding replay, reset and reload probes"),
        )
        .arg(
            Arg::new("require-state")
                .long("require-state")
                .action(ArgAction::SetTrue)
                .help("Require persistent state support"),
        )
        .arg(
            Arg::new("require-save")
                .long("require-save")
                .action(ArgAction::SetTrue)
                .help("Require nonempty save RAM"),
        )
        .arg(
            Arg::new("require-rtc")
                .long("require-rtc")
                .action(ArgAction::SetTrue)
                .help("Require nonempty RTC storage"),
        )
}

pub(super) fn run(args: &ArgMatches) -> AppResult<()> {
    let report = with_session(args, |session, probe| check(args, session, probe))?;
    with_session(args, |session, probe| {
        probe.step(session, "reload")?.require_output("reload")
    })?;
    println!("{report}");
    Ok(())
}

fn with_session<T>(
    args: &ArgMatches,
    check: impl FnOnce(&mut LibretroSession, &mut Probe) -> AppResult<T>,
) -> AppResult<T> {
    let path = args.get_one::<PathBuf>("core").expect("required by clap");
    let content = args.get_one::<PathBuf>("content").map(PathBuf::as_path);
    let root = tempfile::tempdir()?;
    let dirs = Directories {
        system: root.path().join("system"),
        save: root.path().join("save"),
    };
    let mut probe = Probe::default();
    let mut session = open(path)?.start(&mut probe.host(), content, dirs)?;
    let result = check(&mut session, &mut probe);
    let close = session.close(&mut probe.host());
    if let (Err(_), Err(error)) = (&result, &close) {
        eprintln!("error: teardown also failed: {error}");
    }
    let value = result?;
    close?;
    root.close()?;
    Ok(value)
}

fn open(path: &Path) -> AppResult<LibretroCore> {
    #[allow(unsafe_code)]
    // SAFETY: --core explicitly selects trusted ABI-conforming native code safe
    // for repeated initialization. Sessions close sequentially on this thread.
    let core = unsafe { LibretroCore::open_reusable(path) }?;
    Ok(core)
}

fn check(args: &ArgMatches, session: &mut LibretroSession, probe: &mut Probe) -> AppResult<Value> {
    let frames = *args.get_one::<u32>("frames").expect("defaulted by clap");
    let mut run = Counts::default();
    for _ in 1..frames {
        run.add(probe.step(session, "run")?);
    }
    let context = Storage::read(session, probe)?;
    let states = session.supports_states(&mut probe.host())?;
    if args.get_flag("require-state") && !states {
        return Err("required persistent state support unavailable".into());
    }
    if args.get_flag("require-save") && context.save.is_empty() {
        return Err("required save RAM unavailable".into());
    }
    if args.get_flag("require-rtc") && context.rtc.is_empty() {
        return Err("required RTC storage unavailable".into());
    }
    let state = if states {
        let bytes = session.capture_state(&mut probe.host())?;
        context.verify(session, probe, "capture")?;
        Some(bytes)
    } else {
        None
    };
    run.add(probe.step(session, "run")?);
    run.require_output("run")?;
    let info = probe.mode.0.ok_or("missing AV configuration")?;
    let format = probe.video.format.ok_or("missing video format")?;
    let expected = probe.output();
    let advanced = Storage::read(session, probe)?;
    if let Some(bytes) = &state {
        session.restore_state(&mut probe.host(), bytes)?;
        // A restore must leave *current* host memory alone. Only after checking
        // that invariant do we rewind storage ourselves to replay the same step.
        advanced.verify(session, probe, "state restore")?;
        context.restore(session, probe)?;
        session.restore_state(&mut probe.host(), bytes)?;
        context.verify(session, probe, "full-context restore")?;
        probe.video.previous = None;
        probe.step(session, "replay")?;
        if probe.output() != expected {
            return Err("state continuation changed video, audio or AV configuration".into());
        }
        advanced.verify(session, probe, "replayed step")?;
    }
    session.reset(&mut probe.host())?;
    advanced.verify(session, probe, "reset")?;
    probe.video.previous = None;
    probe.step(session, "reset")?.require_output("reset")?;
    let unsupported = [!states, context.save.is_empty(), context.rtc.is_empty()];
    Ok(json!({
        "status": "passed", "core": session.core_name(), "version": session.core_version(),
        "content": args.contains_id("content"), "frames": frames,
        "video_frames": run.frames, "video_repeats": run.repeats,
        "pixel_format": format!("{format:?}"), "stereo_samples": run.samples,
        "width": info.geometry.width, "height": info.geometry.height,
        "fps": info.frames_per_second, "sample_rate_hz": info.sample_rate_hz,
        "state": capability(state.as_ref().map_or(0, Vec::len)),
        "save_ram": capability(context.save.len()), "rtc": capability(context.rtc.len()),
        "storage_changed": {
            "save_ram": context.save != advanced.save,
            "rtc": context.rtc != advanced.rtc,
        },
        "unsupported_count": unsupported.into_iter().filter(|missing| *missing).count(),
        "reset": "passed", "reload": "passed",
    }))
}

fn capability(bytes: usize) -> Value {
    json!({"status": if bytes == 0 { "unsupported" } else { "passed" }, "bytes": bytes})
}

struct Storage {
    save: Vec<u8>,
    rtc: Vec<u8>,
}

impl Storage {
    fn read(session: &mut LibretroSession, probe: &mut Probe) -> AppResult<Self> {
        Ok(Self {
            save: session.read_memory(&mut probe.host(), MemoryRegion::SaveRam)?,
            rtc: session.read_memory(&mut probe.host(), MemoryRegion::Rtc)?,
        })
    }

    fn verify(
        &self,
        session: &mut LibretroSession,
        probe: &mut Probe,
        stage: &str,
    ) -> AppResult<()> {
        let current = Self::read(session, probe)?;
        if self.save != current.save {
            return Err(format!("{stage}: save RAM changed").into());
        }
        if self.rtc != current.rtc {
            return Err(format!("{stage}: RTC storage changed").into());
        }
        Ok(())
    }

    fn restore(&self, session: &mut LibretroSession, probe: &mut Probe) -> AppResult<()> {
        session.restore_save_ram(&mut probe.host(), &self.save)?;
        session.restore_rtc(&mut probe.host(), &self.rtc)?;
        self.verify(session, probe, "host storage restore")
    }
}

#[derive(Default)]
struct Probe {
    video: Video,
    audio: Audio,
    input: Neutral,
    mode: Mode,
}

impl Probe {
    fn host(&mut self) -> Host<'_> {
        Host {
            video: &mut self.video,
            audio: &mut self.audio,
            input: &mut self.input,
            av: &mut self.mode,
        }
    }

    fn step(&mut self, session: &mut LibretroSession, stage: &str) -> AppResult<Counts> {
        self.video.digest.reset();
        self.audio.digest.reset();
        self.video.frames = 0;
        self.video.repeats = 0;
        self.audio.samples = 0;
        if session.step(&mut self.host())? != Step::Continue {
            return Err(format!("{stage}: core requested shutdown").into());
        }
        if self.mode.0.is_none_or(|av| av.sample_rate_hz == 0.0) {
            return Err(
                format!("{stage}: expected stereo audio and a positive sample rate").into(),
            );
        }
        Ok(Counts {
            frames: self.video.frames,
            repeats: self.video.repeats,
            samples: self.audio.samples,
        })
    }

    fn output(&self) -> (blake3::Hash, blake3::Hash, Option<AvInfo>) {
        (
            self.video.digest.finalize(),
            self.audio.digest.finalize(),
            self.mode.0,
        )
    }
}

#[derive(Default)]
struct Counts {
    frames: u64,
    repeats: u64,
    samples: u64,
}

impl Counts {
    fn add(&mut self, step: Self) {
        self.frames += step.frames;
        self.repeats += step.repeats;
        self.samples += step.samples;
    }

    fn require_output(&self, stage: &str) -> AppResult<()> {
        if self.frames == 0 {
            return Err(format!("{stage}: no software video frames").into());
        }
        if self.samples == 0 {
            return Err(format!("{stage}: no stereo audio samples").into());
        }
        Ok(())
    }
}

#[derive(Default)]
struct Video {
    frames: u64,
    repeats: u64,
    format: Option<PixelFormat>,
    previous: Option<blake3::Hash>,
    digest: blake3::Hasher,
}

impl VideoSink for Video {
    fn submit_frame(&mut self, frame: VideoFrame<'_>) {
        // The loader validates software geometry and pitch. Ignore padding and
        // compare repeated presentations like equivalent freshly drawn ones.
        let mut pixels = blake3::Hasher::new();
        pixels.update(&frame.width.to_le_bytes());
        pixels.update(&frame.height.to_le_bytes());
        pixels.update(&[frame.format as u8]);
        let bpp = if frame.format == PixelFormat::Xrgb8888 {
            4
        } else {
            2
        };
        for row in frame.data.chunks(frame.pitch) {
            pixels.update(&row[..frame.width as usize * bpp]);
        }
        let hash = pixels.finalize();
        self.format = Some(frame.format);
        self.previous = Some(hash);
        self.digest.update(hash.as_bytes());
        self.frames += 1;
    }

    fn supports_repeat(&self) -> bool {
        true
    }

    fn repeat_frame(&mut self) -> bool {
        let Some(hash) = self.previous else {
            return false;
        };
        self.digest.update(hash.as_bytes());
        self.repeats += 1;
        true
    }
}

#[derive(Default)]
struct Audio {
    samples: u64,
    digest: blake3::Hasher,
}

impl AudioSink for Audio {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        for sample in samples {
            self.digest.update(&sample.left.to_le_bytes());
            self.digest.update(&sample.right.to_le_bytes());
        }
        self.samples += samples.len() as u64;
        samples.len()
    }
}

#[derive(Default)]
struct Mode(Option<AvInfo>);

impl AvSink for Mode {
    fn configure(&mut self, info: AvInfo) -> bool {
        if !info.is_valid() {
            return false;
        }
        self.0 = Some(info);
        true
    }
}

#[derive(Default)]
struct Neutral;

impl InputSource for Neutral {
    fn poll(&mut self) {}
    fn state(&self, _: u32, _: Control) -> i16 {
        0
    }
}
