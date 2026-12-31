mod config;
mod controls;
mod launcher;
mod options;
mod persistence;
mod recording;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgGroup, Command, value_parser};
use config::{LaunchConfig, Mode};
use retroflux_core::{
    AudioSink, AvInfo, AvSink, Control, Device, Host, InputSource, Session, Step, StereoSample,
    VideoFrame, VideoSink,
};
use retroflux_libretro::{CoreError, LibretroCore};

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
                .about("Test a core headlessly; use `retroflux ui` for interactive play")
                .arg(core.required(true))
                .group(
                    ArgGroup::new("inspection")
                        .args(["list-options", "list-controllers"])
                        .conflicts_with_all([
                            "controller", "set-option", "reset-options", "frames",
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
                    Arg::new("subsystem")
                        .long("subsystem")
                        .value_name("IDENT")
                        .requires("component")
                        .conflicts_with("content")
                        .help("Load a named libretro subsystem instead of ordinary content"),
                )
                .arg(
                    Arg::new("component")
                        .long("component")
                        .value_name("PATH")
                        .requires("subsystem")
                        .action(ArgAction::Append)
                        .value_parser(value_parser!(PathBuf))
                        .help("Repeat once per subsystem slot, in order; use - for an empty optional slot"),
                )
                .arg(
                    Arg::new("headless")
                        .long("headless")
                        .action(ArgAction::SetTrue)
                        .required(true)
                        .help("Run without a display or pacing; playback requires --frames or --replay-input"),
                )
                .arg(
                    Arg::new("frames")
                        .long("frames")
                        .value_name("N")
                        .value_parser(value_parser!(usize))
                        .required_unless_present_any(["replay-input", "list-options", "list-controllers"])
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
                        .help("Skip frontend battery saves, including RTC and subsystem memory"),
                )
                .arg(
                    Arg::new("save-dir")
                        .long("save-dir")
                        .value_name("PATH")
                        .value_parser(value_parser!(PathBuf))
                        .default_value(config::SAVE_DIR)
                        .help("Directory for saves, states and core options"),
                ),
        )
        .mut_subcommand("run", options::arguments)
        .mut_subcommand("run", persistence::arguments)
        .mut_subcommand("run", controls::arguments)
        .mut_subcommand("run", recording::arguments)
}

fn main() -> ExitCode {
    let mut cli = cli();
    let matches = cli.get_matches_mut();
    let Some((command, args)) = matches.subcommand() else {
        #[cfg(target_os = "macos")]
        if launcher::in_app_bundle() {
            return match launcher::run_app() {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("error: {error}");
                    ExitCode::FAILURE
                }
            };
        }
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
    let path = args.get_one::<PathBuf>("core").expect("required by clap");
    let result = match command {
        "info" => open(path).and_then(inspect).map_err(Into::into),
        "run" => LaunchConfig::from_cli(args).and_then(run),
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

    fn accepts_without_pixels(&self) -> bool {
        true
    }
    fn submit_without_pixels(&mut self) {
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

// Restore and validate recording limits before the first step.
fn prepare_playback(
    session: &mut retroflux_libretro::LibretroSession,
    host: &mut Host<'_>,
    args: &LaunchConfig,
) -> AppResult<(persistence::Persistence, recording::RecordingMode, usize)> {
    let saves = persistence::Persistence::restore(session, host, args)?;
    let recording = recording::RecordingMode::start(args.recording.as_ref(), session)?;
    if let recording::RecordingMode::Play(replay) = &recording {
        if replay.single_pad() {
            session.set_single_pad(host)?;
        }
        // Watching a Lab recording reproduces the original reference run.
        for &(port, device) in &replay.layout().reference {
            session.set_controller(host, port, device)?;
        }
    }
    let budget = recording.budget(args.frames)?;
    Ok((saves, recording, budget))
}

// Non-recording headless runs advertise the same ports and devices as before.
struct NeutralInput;

impl InputSource for NeutralInput {
    fn supported_devices(&self) -> &[Device] {
        &[
            Device::Joypad,
            Device::Analog,
            Device::Mouse,
            Device::Keyboard,
            Device::Pointer,
            Device::LightGun,
        ]
    }

    fn max_users(&self) -> Option<u32> {
        Some(retroflux_input::PLAYERS as u32)
    }

    fn poll(&mut self) {}

    fn state(&self, _: u32, _: Control) -> i16 {
        0
    }
}

#[derive(Default)]
struct LatestAv(Option<AvInfo>);

impl AvSink for LatestAv {
    fn configure(&mut self, info: AvInfo) -> bool {
        if !info.is_valid() {
            return false;
        }
        self.0 = Some(info);
        true
    }
}

#[test]
fn headless_input_preserves_empty_script_capabilities() {
    let script = retroflux_test_host::ScriptedInput::default();
    assert_eq!(NeutralInput.supported_devices(), script.supported_devices());
    assert_eq!(NeutralInput.max_users(), script.max_users());
    assert_eq!(NeutralInput.joypad(0), script.joypad(0));
}

#[test]
fn headless_summary_keeps_the_last_accepted_mode() {
    let mut av = LatestAv::default();
    let info = AvInfo {
        geometry: retroflux_core::Geometry {
            width: 1,
            height: 1,
            aspect_ratio: None,
        },
        frames_per_second: 60.0,
        sample_rate_hz: 48_000.0,
    };
    assert!(av.configure(info));
    let changed = AvInfo {
        frames_per_second: 50.0,
        ..info
    };
    assert!(av.configure(changed));
    assert!(!av.configure(AvInfo {
        sample_rate_hz: f64::NAN,
        ..info
    }));
    assert_eq!(av.0, Some(changed));
}

fn run(mut config: LaunchConfig) -> AppResult<()> {
    // Recording and replay must never see user saves or preferences. Keep
    // the isolated directory alive through session teardown.
    let isolated = config
        .recording
        .is_some()
        .then(tempfile::tempdir)
        .transpose()?;
    if let Some(dir) = &isolated {
        config.directories.save = dir.path().to_owned();
    }
    let args = &config;
    let mut video = VideoCount::default();
    let mut audio = AudioCount::default();
    let mut av = LatestAv::default();
    let mut host = Host {
        video: &mut video,
        audio: &mut audio,
        input: if isolated.is_some() {
            &mut recording::Frame::default()
        } else {
            &mut NeutralInput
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
        let frames = count_frames(budget, || -> AppResult<Step> {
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
    summary(frames, video.0, audio, av.0);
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
        input: &mut NeutralInput,
        av: &mut LatestAv::default(),
    };
    assert_eq!(count_frames(10, || Quit.step(&mut host)), Ok(1));
}

#[test]
fn headless_video_counts_hardware_without_pixels_and_allows_repeats() {
    let mut video = VideoCount::default();
    assert!(!video.repeat_frame());
    assert!(video.accepts_without_pixels());
    video.submit_without_pixels();
    assert!(video.repeat_frame());
    assert_eq!(video.0, 2);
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
