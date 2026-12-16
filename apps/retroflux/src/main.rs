mod controls;
mod sound;
mod windowed;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_core::{AudioSink, AvInfo, Host, SaveRam, Session, Step, StereoSample};
use retroflux_input::ScriptedInput;
use retroflux_libretro::{CoreError, Directories, LibretroCore, LibretroSession};
use retroflux_runtime::{AvHistory, SaveFile, run_steps};
use retroflux_video::FrameRecorder;

type AppResult<T> = Result<T, Box<dyn Error>>;

fn cli() -> Command {
    let core = Arg::new("core")
        .long("core")
        .required(true)
        .value_name("PATH")
        .value_parser(value_parser!(PathBuf))
        .help("Trusted libretro library (executes native code in this process)");
    Command::new("retroflux")
        .version(env!("CARGO_PKG_VERSION"))
        .about("A clean-room libretro frontend")
        .subcommand(
            Command::new("info")
                .about("Inspect a trusted core without initializing it or loading content")
                .arg(core.clone()),
        )
        .subcommand(
            Command::new("run")
                .about("Run a trusted core in a window (Esc exits, F11 toggles fullscreen) or headlessly")
                .arg(core)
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
                        .requires("frames")
                        .help("Run unpaced without a display; requires --frames"),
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
                        .default_value(".retroflux/system")
                        .help("Directory for firmware and other system files"),
                )
                .arg(
                    Arg::new("no-save-ram")
                        .long("no-save-ram")
                        .action(ArgAction::SetTrue)
                        .help("Skip frontend save RAM loading and saving"),
                )
                .arg(
                    Arg::new("save-dir")
                        .long("save-dir")
                        .value_name("PATH")
                        .value_parser(value_parser!(PathBuf))
                        .default_value(".retroflux/saves")
                        .help("Directory for core saves"),
                ),
        )
        .subcommand(Command::new("audio-devices").about("List audio output IDs and names"))
        .mut_subcommand("run", sound::arguments)
        .mut_subcommand("run", controls::arguments)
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
    let path = args.get_one::<PathBuf>("core").expect("required by clap");
    let result = match command {
        "info" => open(path).and_then(inspect).map_err(Into::into),
        "run" => run(path, args),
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
    // SAFETY: --core is an explicit request to execute a trusted, ABI-conforming
    // native plugin. We never infer this path from content or discover plugins.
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

// Count source frames independently of device-rate output.
#[derive(Default)]
struct AudioCount(u64);

impl AudioSink for AudioCount {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        self.0 += samples.len() as u64;
        samples.len()
    }
}

fn run(path: &Path, args: &ArgMatches) -> AppResult<()> {
    let budget = args.get_one::<usize>("frames").copied();
    let content = args.get_one::<PathBuf>("content").map(PathBuf::as_path);
    let directories = Directories {
        system: args.get_one::<PathBuf>("system-dir").unwrap().clone(),
        save: args.get_one::<PathBuf>("save-dir").unwrap().clone(),
    };
    if !args.get_flag("headless") {
        return windowed::run(path, content, directories, budget, args);
    }
    let core = open(path)?;
    let budget = budget.expect("--headless requires --frames");
    let mut video = FrameRecorder::default();
    let mut audio = AudioCount::default();
    let mut av = AvHistory::default();
    let mut host = Host {
        video: &mut video,
        audio: &mut audio,
        input: &mut ScriptedInput::default(),
        av: &mut av,
    };
    let mut session = core.start(&mut host, content, directories)?;
    let result = (|| -> AppResult<_> {
        let save = load_save(&mut session, &mut host, args)?;
        let frames = count_frames(&mut session, &mut host, budget)?;
        let pending = save
            .map(|file| file.capture(&mut session, &mut host))
            .transpose()?;
        Ok((frames, pending))
    })();
    let (frames, pending) = finish(result, session.close(&mut host))?;
    if let Some(pending) = pending {
        pending.commit()?;
    }
    summary(
        frames,
        video.presentations(),
        audio,
        av.changes().last().copied(),
    );
    Ok(())
}

fn load_save(
    session: &mut LibretroSession,
    host: &mut Host<'_>,
    args: &ArgMatches,
) -> AppResult<Option<SaveFile>> {
    if args.get_flag("no-save-ram")
        || !args.contains_id("content")
        || args.get_one::<usize>("frames") == Some(&0)
    {
        return Ok(None);
    }
    let size = session.save_ram_size(host)?;
    if size == 0 {
        return Ok(None);
    }
    let file = SaveFile::open(
        args.get_one::<PathBuf>("save-dir").unwrap(),
        session.core_name(),
        session.content_reader()?.ok_or("missing loaded content")?,
        size,
    )
    .map_err(|e| format!("loading save RAM: {e}"))?;
    file.restore(session, host)?;
    println!("Save RAM: {size} bytes at {}", file.path().display());
    Ok(Some(file))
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
fn count_frames<S: Session>(
    session: &mut S,
    host: &mut Host<'_>,
    budget: usize,
) -> Result<usize, S::Error> {
    for frames in 1..=budget {
        if run_steps(session, host, 1)? == Step::Shutdown {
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
        video: &mut FrameRecorder::default(),
        audio: &mut AudioCount::default(),
        input: &mut ScriptedInput::default(),
        av: &mut AvHistory::default(),
    };
    assert_eq!(count_frames(&mut Quit, &mut host, 10), Ok(1));
}
