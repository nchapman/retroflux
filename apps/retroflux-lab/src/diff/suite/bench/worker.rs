//! One fresh process per trial. As in `diff-worker`, stdin is a private duplex
//! socket, not stdout (which a native core may write to).

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{self, Stdio};
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_core::{
    AudioSink, AvInfo, AvSink, Host, Session, Step, StereoSample, VideoFrame, VideoSink,
};
use retroflux_libretro::Directories;
use serde::{Deserialize, Serialize};

use crate::{
    AppResult, describe, finish, open,
    recording::{self, Frame, Replay},
};

pub(super) struct Request {
    pub rumble: bool,
    pub reference: bool,
    pub core: PathBuf,
    pub options: Vec<String>,
    pub content: Option<PathBuf>,
    pub recording: PathBuf,
    pub recording_checksum: String,
    pub recording_frames: u64,
    pub content_id: String,
    pub expected_options: Option<BTreeMap<String, String>>,
    pub from_frame: u64,
    pub frames: u64,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Measurement {
    pub pid: u32,
    pub options: BTreeMap<String, String>,
    pub elapsed_ns: u64,
    pub frame_ns: Vec<u64>,
    pub pre_roll: u64,
    pub shutdown: bool,
}

// Keep paths on argv (including the explicit trust decision --core). The
// frozen metadata and interval travel together as one JSON line.
#[derive(Deserialize, Serialize)]
struct Interval {
    rumble: bool,
    reference: bool,
    recording_checksum: String,
    recording_frames: u64,
    content_id: String,
    expected_options: Option<BTreeMap<String, String>>,
    from_frame: u64,
    frames: u64,
}

pub(crate) fn command() -> Command {
    let path = |name: &'static str| {
        Arg::new(name)
            .long(name)
            .value_parser(value_parser!(PathBuf))
    };
    Command::new("bench-worker")
        .hide(true)
        .arg(path("core").required(true))
        .arg(path("work").required(true))
        .arg(path("recording").required(true))
        .arg(path("content"))
        .arg(
            Arg::new("set-option")
                .long("set-option")
                .action(ArgAction::Append),
        )
        .arg(
            Arg::new("verbose-core-logs")
                .long("verbose-core-logs")
                .action(ArgAction::SetTrue),
        )
        .arg(Arg::new("wait").long("wait").action(ArgAction::SetTrue))
}

fn trial_socket(timeout: Duration) -> io::Result<(UnixStream, UnixStream)> {
    let (socket, remote) = UnixStream::pair()?;
    socket.set_read_timeout(Some(timeout))?;
    socket.set_write_timeout(Some(timeout))?;
    Ok((socket, remote))
}

#[test]
fn silent_worker_cannot_stall_the_batch() {
    let (mut socket, _silent) = trial_socket(Duration::from_millis(10)).unwrap();
    // Don't let a regression hang the test itself.
    assert!(socket.read_timeout().unwrap().is_some());
    assert!(matches!(
        socket.read_exact(&mut [0]).unwrap_err().kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ));
}

pub(super) fn measure(
    request: &Request,
    wait: bool,
    verbose: bool,
    firmware: &crate::firmware::Firmware,
) -> AppResult<Measurement> {
    let directory = firmware.worker_dir()?;
    // Unlike diff, the worker is silent for the entire replay. Allow five
    // minutes plus one second per ten steps, including untimed pre-roll.
    let timeout = Duration::from_secs(300 + (request.from_frame - 1 + request.frames) / 10);
    let (mut socket, remote) = trial_socket(timeout)?;
    let mut command = process::Command::new(std::env::current_exe()?);
    command
        .arg("bench-worker")
        .arg("--core")
        .arg(&request.core)
        .arg("--work")
        .arg(directory.path())
        .arg("--recording")
        .arg(&request.recording)
        .stdin(OwnedFd::from(remote))
        .stdout(Stdio::null());
    if let Some(path) = &request.content {
        command.arg("--content").arg(path);
    }
    for value in &request.options {
        command.arg("--set-option").arg(value);
    }
    if verbose {
        command.arg("--verbose-core-logs");
    }
    if wait {
        command.arg("--wait");
    }
    let mut child = command.spawn()?;
    drop(command);
    let exchange = || -> AppResult<String> {
        let interval = Interval {
            rumble: request.rumble,
            reference: request.reference,
            recording_checksum: request.recording_checksum.clone(),
            recording_frames: request.recording_frames,
            content_id: request.content_id.clone(),
            expected_options: request.expected_options.clone(),
            from_frame: request.from_frame,
            frames: request.frames,
        };
        writeln!(socket, "{}", serde_json::to_string(&interval)?)?;
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        let read_error = |error: io::Error| match error.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
                format!(
                    "benchmark worker timed out after {} seconds",
                    timeout.as_secs()
                )
            }
            _ => error.to_string(),
        };
        if wait {
            reader.read_line(&mut line).map_err(read_error)?;
        }
        // A blank line means ready to profile. Failure or early shutdown
        // during pre-roll instead sends the final result directly.
        if wait && line == "\n" {
            line.clear();
            if io::stdin().read_line(&mut line)? == 0 {
                return Err("expected Enter on stdin to start benchmark".into());
            }
            reader.get_mut().write_all(b"\n")?;
            line.clear();
        }
        // Wait for EOF under the socket timeout before child.wait(): a native
        // plugin can also hang during process teardown.
        reader.read_to_string(&mut line).map_err(read_error)?;
        Ok(line)
    };
    let result = exchange();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let line = result?;
    if !status.success() {
        return Err(format!("benchmark worker: {status}").into());
    }
    serde_json::from_str::<Result<Measurement, String>>(&line)?.map_err(Into::into)
}

pub(crate) fn run(args: &ArgMatches) -> AppResult<()> {
    let mut socket = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut line = String::new();
    BufReader::new(&socket).read_line(&mut line)?;
    let result = replay(args, serde_json::from_str(&line)?, &mut socket)
        .map_err(|error| describe(error.as_ref()));
    writeln!(socket, "{}", serde_json::to_string(&result)?)?;
    Ok(())
}

#[derive(Default)]
struct Video {
    presented: bool,
}

impl VideoSink for Video {
    fn submit_frame(&mut self, _: VideoFrame<'_>) {
        self.presented = true;
    }
    fn accepts_without_pixels(&self) -> bool {
        true
    }
    fn submit_without_pixels(&mut self) {
        self.presented = true;
    }
    fn supports_repeat(&self) -> bool {
        true
    }
    fn repeat_frame(&mut self) -> bool {
        self.presented
    }
}

#[test]
fn benchmark_discards_hardware_pixels_without_losing_repeat_support() {
    let mut video = Video::default();
    assert!(!video.repeat_frame());
    assert!(video.accepts_without_pixels());
    video.submit_without_pixels();
    assert!(video.repeat_frame());
}

struct Discard;

impl AudioSink for Discard {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        samples.len()
    }
}

impl AvSink for Discard {
    fn configure(&mut self, _: AvInfo) -> bool {
        true
    }
}

fn replay(
    args: &ArgMatches,
    interval: Interval,
    socket: &mut UnixStream,
) -> AppResult<Measurement> {
    let path = |name| args.get_one::<PathBuf>(name).unwrap();
    let mut recording = Replay::open(path("recording"))?;
    if recording.frames() != interval.recording_frames
        || blake3::Hash::from(recording.checksum()).to_string() != interval.recording_checksum
    {
        return Err("recording differs from frozen lock".into());
    }
    let pre_roll = interval
        .from_frame
        .checked_sub(1)
        .ok_or("frames start at 1")?;
    if interval.frames == 0
        || pre_roll
            .checked_add(interval.frames)
            .is_none_or(|end| end > recording.frames())
    {
        return Err("invalid benchmark interval for recording".into());
    }
    let dirs = Directories {
        system: path("work").join("system"),
        save: path("work").join("save"),
    };
    let mut capture = retroflux_compare::capture::Capture::with_rumble(interval.rumble);
    let mut input = Frame::default();
    let output = capture.host(&mut input);
    let mut host = Host {
        input: output.input,
        video: &mut Video::default(),
        audio: &mut Discard,
        av: if interval.rumble {
            output.av
        } else {
            &mut Discard
        },
    };
    let requested = retroflux_libretro::parse_option_overrides(
        args.get_many::<String>("set-option")
            .into_iter()
            .flatten()
            .map(String::as_str),
    )?;
    let content = args.get_one::<PathBuf>("content").map(PathBuf::as_path);
    let mut core = open(path("core"))?;
    core.set_log_level(super::super::replay_log_level(
        args.get_flag("verbose-core-logs"),
    ));
    let mut session = core.start_with_options(&mut host, content, dirs, requested.clone())?;
    let result = (|| -> AppResult<_> {
        session.validate_options(&requested)?;
        let id = recording::content_id(&session)?;
        recording.check_content(id)?;
        if recording.single_pad() {
            session.set_single_pad(&mut host)?;
        }
        let devices = if interval.reference {
            &recording.layout().reference
        } else {
            &recording.layout().candidate
        };
        for &(port, device) in devices {
            session.set_controller(&mut host, port, device)?;
        }
        if interval.rumble && !session.rumble_available() {
            return Err("rumble unavailable at frame 0".into());
        }
        if blake3::Hash::from(id).to_string() != interval.content_id {
            return Err("content changed since freeze".into());
        }
        let options = session
            .options()
            .iter()
            .map(|o| (o.key.clone(), o.value.clone()))
            .collect();
        if interval
            .expected_options
            .is_some_and(|expected| expected != options)
        {
            return Err("effective core options differ from expected options".into());
        }
        let mut measurement = Measurement {
            pid: process::id(),
            options,
            elapsed_ns: 0,
            frame_ns: Vec::new(),
            pre_roll: 0,
            shutdown: false,
        };
        let mut step = |input: &mut Frame| {
            session.step(&mut Host {
                input,
                audio: host.audio,
                video: host.video,
                av: host.av,
            })
        };
        for _ in 0..pre_roll {
            let status = step(&mut Frame(recording.read_frame()?))?;
            measurement.pre_roll += 1;
            if status == Step::Shutdown {
                measurement.shutdown = true;
                return Ok(measurement);
            }
        }
        let count = usize::try_from(interval.frames)?;
        let mut inputs = Vec::with_capacity(count);
        for _ in 0..count {
            inputs.push(Frame(recording.read_frame()?));
        }
        measurement.frame_ns.reserve_exact(count);
        if args.get_flag("wait") {
            eprintln!(
                "Benchmark worker PID {} ready; press Enter to start timing",
                measurement.pid
            );
            socket.write_all(b"\n")?;
            socket.read_exact(&mut [0])?;
        }
        // Whole-loop time includes iteration, clock reads and storing samples;
        // individual samples surround just the unpaced step and its callbacks.
        let start = Instant::now();
        for input in &mut inputs {
            let frame = Instant::now();
            let status = step(input)?;
            measurement.frame_ns.push(frame.elapsed().as_nanos() as u64);
            if status == Step::Shutdown {
                measurement.shutdown = true;
                break;
            }
        }
        measurement.elapsed_ns = start.elapsed().as_nanos() as u64;
        Ok(measurement)
    })();
    finish(result, session.close(&mut host))
}
