#[cfg(all(test, debug_assertions))]
#[path = "../tests/fixtures/battery.rs"]
mod battery;
mod config;
mod controls;
mod launcher;
mod native;
mod options;
mod persistence;
mod profiles;
mod recording;
mod sound;
mod windowed;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgGroup, Command, value_parser};
use config::{LaunchConfig, Mode};
use retroflux_core::{AudioSink, AvInfo, Host, Session, Step, StereoSample, VideoFrame, VideoSink};
use retroflux_input::ScriptedInput;
use retroflux_libretro::{CoreError, LibretroCore};
use retroflux_runtime::AvHistory;

type AppResult<T> = Result<T, Box<dyn Error>>;

fn cli() -> Command {
    let core = Arg::new("core")
        .long("core")
        .value_name("PATH")
        .value_parser(value_parser!(PathBuf))
        .help("Trusted libretro library (executes native code in this process)");
    Command::new("retroflux")
        .version(env!("CARGO_PKG_VERSION"))
        .about("An independent libretro frontend")
        .subcommand(launcher::command())
        .subcommand(
            Command::new("info")
                .about("Inspect a trusted core without initializing it or loading content")
                .arg(core.clone().required(true)),
        )
        .subcommand(
            Command::new("run")
                .about("Play in a window (P pauses, F toggles fullscreen, Esc exits); --core also supports K to step and --headless")
                .arg(core)
                .group(ArgGroup::new("backend").args(["core", "native"]).required(true))
                .arg(Arg::new("game-menu").long("game-menu").action(ArgAction::SetTrue)
                    .conflicts_with("headless").help("Enable the pause menu (F1 or both stick clicks)"))
                .group(
                    ArgGroup::new("inspection")
                        .args(["list-options", "list-controllers"])
                        .conflicts_with_all([
                            "controller", "set-option", "reset-options", "frames", "headless",
                            "save-state", "load-state",
                        ]),
                )
                .arg(
                    Arg::new("content")
                        .value_name("CONTENT")
                        .value_parser(value_parser!(PathBuf))
                        .help("Content file (omit only if the core supports it)"),
                )
                .arg(
                    Arg::new("headless")
                        .long("headless")
                        .action(ArgAction::SetTrue)
                        .requires("limit")
                        .help("Run unpaced without a display; requires --frames or --replay-input"),
                )
                .arg(
                    Arg::new("fullscreen")
                        .long("fullscreen")
                        .action(ArgAction::SetTrue)
                        .conflicts_with("headless")
                        .help("Start in borderless fullscreen"),
                )
                .arg(
                    Arg::new("integer-scale")
                        .long("integer-scale")
                        .action(ArgAction::SetTrue)
                        .conflicts_with("headless")
                        .help("Scale by whole source rows when they fit"),
                )
                .arg(
                    Arg::new("frames")
                        .long("frames")
                        .value_name("N")
                        .value_parser(value_parser!(usize))
                        .help("Maximum number of frames to run"),
                )
                .arg(
                    Arg::new("system-dir")
                        .long("system-dir")
                        .value_name("PATH")
                        .value_parser(value_parser!(PathBuf))
                        .default_value(config::SYSTEM_DIR)
                        .help("Directory for firmware and other system files"),
                )
                .arg(
                    Arg::new("compatibility-report")
                        .long("compatibility-report")
                        .action(ArgAction::SetTrue)
                        .help("Summarize observed core requests and playback on stderr at teardown"),
                )
                .arg(
                    Arg::new("no-save-ram")
                        .long("no-save-ram")
                        .action(ArgAction::SetTrue)
                        .help("Skip frontend save RAM and RTC loading and saving"),
                )
                .arg(
                    Arg::new("save-dir")
                        .long("save-dir")
                        .value_name("PATH")
                        .value_parser(value_parser!(PathBuf))
                        .default_value(config::SAVE_DIR)
                        .help("Directory for core saves"),
                ),
        )
        .subcommand(Command::new("audio-devices").about("List audio output IDs and names"))
        .mut_subcommand("run", options::arguments)
        .mut_subcommand("run", persistence::arguments)
        .mut_subcommand("run", sound::arguments)
        .mut_subcommand("run", controls::arguments)
        .mut_subcommand("run", recording::arguments)
        .mut_subcommand("run", profiles::arguments)
        .mut_subcommand("run", native::arguments)
}

fn main() -> ExitCode {
    let mut cli = cli();
    let matches = cli.get_matches_mut();
    let Some((command, args)) = matches.subcommand() else {
        return match cli.print_help() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: {error}");
                ExitCode::FAILURE
            }
        };
    };
    if command == "ui" {
        return match launcher::run(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: {error}");
                ExitCode::FAILURE
            }
        };
    }
    if command == "audio-devices" {
        return match retroflux_audio::output_devices() {
            Ok(devices) => {
                for (id, name) in devices {
                    println!("{id}\t{name}");
                }
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("error: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let native = command == "run" && args.get_flag("native");
    let path = args
        .get_one::<PathBuf>(if native { "content" } else { "core" })
        .expect("required by clap");
    let result = match command {
        "info" => open(path).and_then(inspect).map_err(Into::into),
        "run" if native => native::run(path, args),
        "run" => profiles::run(args),
        _ => unreachable!("unknown subcommand rejected by clap"),
    };
    if let Err(error) = result {
        eprintln!("error: {}: {}", path.display(), describe(error.as_ref()));
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn open(path: &Path) -> Result<LibretroCore, CoreError> {
    #[allow(unsafe_code)]
    // SAFETY: --core names a trusted, ABI-conforming native plugin.
    unsafe {
        LibretroCore::open(path)
    }
}

fn describe(error: &(dyn Error + 'static)) -> String {
    if let Some(CoreError::Load(loader)) = error.downcast_ref::<CoreError>()
        && let Some(detail) = loader.source()
    {
        return format!("{error}\n  {detail}");
    }
    error.to_string()
}

fn inspect(core: LibretroCore) -> Result<(), CoreError> {
    let info = core.system_info()?;
    let yes_no = |flag| if flag { "Yes" } else { "No" };
    println!("Core:              {}", info.name);
    println!("Version:           {}", info.version);
    println!("Libretro API:      {}", info.api_version);
    println!("Extensions:        {}", info.extensions.join(", "));
    println!("Requires path:     {}", yes_no(info.need_fullpath));
    println!("Block extraction:  {}", yes_no(info.block_extract));
    Ok(())
}

// Headless runs only report presentation counts; avoid copying pixels.
#[derive(Default)]
struct VideoCount(usize);

impl VideoSink for VideoCount {
    fn submit_frame(&mut self, _frame: VideoFrame<'_>) {
        self.0 += 1;
    }

    fn supports_repeat(&self) -> bool {
        true
    }

    fn repeat_frame(&mut self) -> bool {
        if self.0 == 0 {
            return false;
        }
        self.0 += 1;
        true
    }
}

// Count source frames independently of device-rate output.
#[derive(Default)]
struct AudioCount(u64);

impl AudioSink for AudioCount {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        self.0 += samples.len() as u64;
        samples.len()
    }
}

// Headless and windowed playback restore and validate recording limits before
// the first step or device startup. Recording and replay sessions have isolated persistence.
fn prepare_playback(
    session: &mut retroflux_libretro::LibretroSession,
    host: &mut Host<'_>,
    args: &LaunchConfig,
) -> AppResult<(
    persistence::Persistence,
    recording::RecordingMode,
    Option<usize>,
)> {
    let saves = persistence::Persistence::restore(session, host, args)?;
    let recording = recording::RecordingMode::start(args.recording.as_ref(), session)?;
    if let recording::RecordingMode::Play(replay) = &recording {
        if replay.single_pad {
            session.set_single_pad(host)?;
        }
        // Watching a Lab recording reproduces the original reference run.
        for &(port, device) in &replay.layout.reference {
            session.set_controller(host, port, device)?;
        }
    }
    let budget = recording.budget(args.frames)?;
    Ok((saves, recording, budget))
}

fn run(mut config: LaunchConfig) -> AppResult<()> {
    // Recording and replay must never see user saves or preferences. Keep
    // the isolated directory alive through worker shutdown.
    let isolated = config
        .recording
        .is_some()
        .then(tempfile::tempdir)
        .transpose()?;
    if let Some(dir) = &isolated {
        config.directories.save = dir.path().to_owned();
    }
    let args = &config;
    if args.mode == Mode::Windowed {
        return windowed::run(args);
    }
    let mut video = VideoCount::default();
    let mut audio = AudioCount::default();
    let mut av = AvHistory::default();
    let mut host = Host {
        video: &mut video,
        audio: &mut audio,
        input: if isolated.is_some() {
            &mut recording::Frame::default()
        } else {
            &mut ScriptedInput::default()
        },
        av: &mut av,
    };
    let (mut session, prefs) = options::start(&mut host, args)?;
    if matches!(args.mode, Mode::ListOptions | Mode::ListControllers) {
        if args.mode == Mode::ListOptions {
            prefs.list(&session);
        } else {
            controls::list(&session);
        }
        return Ok(session.close(&mut host)?);
    }
    let result = (|| -> AppResult<_> {
        let (saves, mut recording, budget) = prepare_playback(&mut session, &mut host, args)?;
        let frames = count_frames(budget.unwrap_or(0), || -> AppResult<Step> {
            if let Some(mut frame) = recording.advance(host.input)? {
                Ok(session.step(&mut Host {
                    input: &mut frame,
                    audio: host.audio,
                    video: host.video,
                    av: host.av,
                })?)
            } else {
                Ok(session.step(&mut host)?)
            }
        })?;
        let mut pending = saves.capture(&mut session, &mut host, frames);
        if matches!(recording, recording::RecordingMode::Off) {
            pending.options = Some(prefs.capture(&session));
        }
        Ok((frames, pending, recording))
    })();
    let (frames, pending, recording) = finish(result, session.close(&mut host))?;
    recording.finish(frames)?;
    pending.commit()?;
    summary(frames, video.0, audio, av.changes().last().copied());
    Ok(())
}

fn finish<T>(result: AppResult<T>, close: Result<(), CoreError>) -> AppResult<T> {
    if let (Err(_), Err(error)) = (&result, &close) {
        eprintln!("error: teardown also failed: {error}");
    }
    let value = result?;
    close?;
    Ok(value)
}

fn summary(frames: usize, video: usize, audio: AudioCount, av: Option<AvInfo>) {
    println!("Frames: {frames}");
    println!("Video: {video} presentations");
    println!("Audio: {} stereo frames", audio.0);
    if let Some(info) = av {
        println!(
            "AV: {}x{} at {} fps, {} Hz",
            info.geometry.width, info.geometry.height, info.frames_per_second, info.sample_rate_hz
        );
    }
}

// Video callbacks aren't a frame clock: a step can present nothing or request shutdown.
fn count_frames<E>(budget: usize, mut step: impl FnMut() -> Result<Step, E>) -> Result<usize, E> {
    for frames in 1..=budget {
        if step()? == Step::Shutdown {
            return Ok(frames);
        }
    }
    Ok(budget)
}

#[test]
fn shutdown_counts_the_final_step_even_without_video() {
    struct Quit;
    impl Session for Quit {
        type Error = ();

        fn step(&mut self, _: &mut Host<'_>) -> Result<Step, Self::Error> {
            Ok(Step::Shutdown)
        }
    }

    let mut host = Host {
        video: &mut VideoCount::default(),
        audio: &mut AudioCount::default(),
        input: &mut ScriptedInput::default(),
        av: &mut AvHistory::default(),
    };
    assert_eq!(count_frames(10, || Quit.step(&mut host)), Ok(1));
}

#[test]
fn headless_video_count_supports_repeats_only_after_first_frame() {
    let mut video = VideoCount::default();
    assert!(video.supports_repeat());
    assert!(!video.repeat_frame());
    video.submit_frame(VideoFrame {
        data: &[0; 2],
        width: 1,
        height: 1,
        pitch: 2,
        format: retroflux_core::PixelFormat::Rgb565,
    });
    assert!(video.repeat_frame());
    assert_eq!(video.0, 2);
}
