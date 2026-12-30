//! Private same-executable protocol on an anonymous socket. Child stdin is
//! duplex, so a plugin printing to stdout cannot corrupt observations.

use std::io::{self, BufReader, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use clap::ArgMatches;
use retroflux_core::{Rtc, SaveRam, SaveState, Session, Step};
use retroflux_libretro::{CoreError, Directories, LibretroSession, MemoryRegion};
use rustix::time::{ClockId, clock_gettime};

use super::super::{finish, open};
use super::{
    AppResult, Channel, Frame,
    capture::{Capture, Snapshot},
    recording,
};
use crate::firmware::Firmware;

const STEP: u8 = 1;
const INSPECT: u8 = 2;
const CLOSE: u8 = 3;
const SCREEN: u8 = 4;
const CHECKPOINT: u8 = 5;
const RESTORE: u8 = 6;
const OPTIONS: u8 = 7;
const RESET: u8 = 8;
const READ_RAM: u8 = 9;
const RESTORE_RAM: u8 = 10;
const CHECK_SAVES: u8 = 11;
const REFRESH: u8 = 12;
const GAME_TIME: u8 = 13;
const EXPORT: u8 = 14;
const IMPORT: u8 = 15;
const VISIBLE: u8 = 16;
const TIMED_STEP: u8 = 17;
const STEP_NS: u8 = 18;

// Bill CPU used by all threads in this worker, not descheduling or IPC.
#[cfg(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    target_os = "freebsd"
))]
pub(super) const WORK_CLOCK: ClockId = ClockId::ProcessCPUTime;
#[cfg(not(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    target_os = "freebsd"
)))]
pub(super) const WORK_CLOCK: ClockId = ClockId::Monotonic;

// Private, in-memory transfer between trusted workers; never a file format.
pub(super) struct Context {
    state: Vec<u8>,
    ram: Vec<u8>,
    rtc: Vec<u8>,
    pub screen: Vec<u8>,
}

pub(super) enum SaveCheck {
    Absent,
    Preserved,
    Changed,
    Unchanged,
}
// Reply header: status, unavailable mask. Instead of hashes, an invalid
// block ends the run with a channel index and length-prefixed loader reason.
const INVALID_MEMORY: u8 = 2;
const TIMEOUT: Duration = Duration::from_secs(30);

// Read a whole step or summary in one syscall when available. Keep the
// reader across commands: it may also have prefetched e.g. a RAM payload.
// Writes must reach the other process immediately to preserve lockstep.
struct Socket(BufReader<UnixStream>);

impl Socket {
    fn new(stream: UnixStream) -> Self {
        Self(BufReader::new(stream))
    }

    fn read_exact(&mut self, bytes: &mut [u8]) -> io::Result<()> {
        self.0.read_exact(bytes).map_err(|error| {
            // On blocking Unix sockets, EAGAIN means SO_RCVTIMEO elapsed.
            if error.kind() == io::ErrorKind::WouldBlock {
                io::ErrorKind::TimedOut.into()
            } else {
                error
            }
        })
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.get_mut().write_all(bytes)
    }

    fn read_bytes(&mut self) -> AppResult<Vec<u8>> {
        let mut len = [0; 4];
        self.read_exact(&mut len)?;
        let size = u32::from_le_bytes(len) as usize;
        if size > 256 * 1024 * 1024 + 12 {
            return Err("oversized worker observation".into());
        }
        let mut bytes = vec![0; size];
        self.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    fn write_bytes(&mut self, bytes: &[u8]) -> AppResult<()> {
        self.write_all(&u32::try_from(bytes.len())?.to_le_bytes())?;
        self.write_all(bytes)?;
        Ok(())
    }

    fn step(&mut self, input: Frame) -> io::Result<()> {
        let mut request = [0; 3 + retroflux_recording::FRAME_BYTES];
        request[0] = STEP;
        request[3..].copy_from_slice(&input.0);
        self.write_all(&request)
    }
}

pub(super) struct Peer {
    side: &'static str,
    child: Child,
    socket: Socket,
    count: usize,
    _directory: tempfile::TempDir,
}

// One unavailable bit per selected channel, in request order.
const _: () = assert!(super::CHANNELS.len() <= u8::BITS as usize);

#[derive(PartialEq, Eq)]
pub(super) struct Summary {
    pub content: Option<[u8; 32]>,
    pub invalid: Option<(usize, String)>,
    pub shutdown: bool,
    pub unavailable: u8,
    pub hashes: Vec<[u8; 32]>,
}

#[derive(Default)]
pub(super) struct WorkerSettings<'a> {
    pub devices: &'a [(u32, u32)],
    pub recording: bool,
    pub audio_probe: bool,
    pub private: bool,
    pub single_pad: bool,
    // None leaves the loader default intact for non-suite commands.
    pub verbose_core_logs: Option<bool>,
}

impl Peer {
    pub fn spawn(
        args: &ArgMatches,
        side: &'static str,
        firmware: &Firmware,
        replay: Option<&super::Replay>,
        devices: &[(u32, u32)],
    ) -> AppResult<Self> {
        Self::launch(
            side,
            args.get_one::<PathBuf>(side).unwrap(),
            args.get_many::<String>(&format!("{side}-option"))
                .into_iter()
                .flatten(),
            args.get_one::<PathBuf>("content"),
            args.get_one::<Vec<Channel>>("compare").unwrap(),
            WorkerSettings {
                devices,
                recording: replay.is_some()
                    || args.contains_id("reference-controller")
                    || args.contains_id("candidate-controller")
                    || args
                        .get_one::<Vec<Channel>>("compare")
                        .unwrap()
                        .contains(&Channel::Rumble),
                single_pad: replay.is_some_and(super::Replay::single_pad),
                ..Default::default()
            },
            firmware,
        )
    }

    pub fn oracle(
        args: &ArgMatches,
        label: &'static str,
        firmware: &Firmware,
        devices: &[(u32, u32)],
    ) -> AppResult<Self> {
        // Video first: playtest uses observation 0 for novelty.
        Self::launch(
            label,
            args.get_one::<PathBuf>("core").unwrap(),
            args.get_many::<String>("set-option").into_iter().flatten(),
            args.get_one::<PathBuf>("content"),
            if args.get_flag("rumble") {
                &[Channel::Video, Channel::Audio, Channel::Av, Channel::Rumble]
            } else {
                &[Channel::Video, Channel::Audio, Channel::Av]
            },
            WorkerSettings {
                devices,
                recording: true,
                single_pad: args.get_flag("single-pad"),
                ..Default::default()
            },
            firmware,
        )
    }

    pub(super) fn launch<'a>(
        side: &'static str,
        core: &Path,
        options: impl Iterator<Item = &'a String>,
        content: Option<&PathBuf>,
        channels: &[Channel],
        settings: WorkerSettings<'_>,
        firmware: &Firmware,
    ) -> AppResult<Self> {
        let (socket, remote) = UnixStream::pair()?;
        socket.set_read_timeout(Some(TIMEOUT))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
        let directory = firmware.worker_dir()?;
        let mut command = Command::new(std::env::current_exe()?);
        command
            .arg("diff-worker")
            .arg("--core")
            .arg(core)
            .arg("--work")
            .arg(directory.path())
            .arg("--compare")
            .arg(
                channels
                    .iter()
                    .map(|c| c.name())
                    .collect::<Vec<_>>()
                    .join(","),
            )
            .stdin(OwnedFd::from(remote))
            .stdout(Stdio::null());
        if settings.private {
            // Plugin diagnostics and loader errors can include private paths.
            command.stderr(Stdio::null());
        }
        if let Some(verbose) = settings.verbose_core_logs {
            command.arg("--verbose-core-logs").arg(verbose.to_string());
        }
        for &(port, device) in settings.devices {
            command
                .arg("--controller")
                .arg(format!("{}={device}", port + 1));
        }
        if settings.single_pad {
            command.arg("--single-pad");
        }
        if settings.audio_probe {
            command.arg("--audio-probe");
        }
        if settings.recording {
            command.arg("--recording");
        }
        for value in options {
            command.arg("--set-option").arg(value);
        }
        if let Some(path) = content {
            command.arg("--").arg(path);
        }
        let child = command
            .spawn()
            .map_err(|e| format!("starting {side}: {e}"))?;
        let mut peer = Self {
            side,
            child,
            socket: Socket::new(socket),
            count: channels.len(),
            _directory: directory,
        };
        // Surface device errors in machine-readable suite reports, not just
        // the child's stderr. An unavailable device must never look like EOF.
        if !settings.devices.is_empty() {
            let mut status = [0];
            peer.socket
                .read_exact(&mut status)
                .map_err(|e| format!("{side} worker selecting controllers: {e}"))?;
            if status[0] != 0 {
                let (port, device) = settings
                    .devices
                    .get(usize::from(status[0]) - 1)
                    .ok_or("invalid worker controller response")?;
                return Err(format!("{side} failed to select controller P{} device {device}; check advertised devices",port+1).into());
            }
        }
        Ok(peer)
    }

    pub fn receive(&mut self, frame: u64) -> AppResult<Summary> {
        self.receive_summary(frame, frame == 0)
    }

    fn receive_summary(&mut self, frame: u64, initial: bool) -> AppResult<Summary> {
        let mut content = initial.then_some([0; 32]);
        let mut status = [0; 2];
        let mut hashes = vec![[0; 32]; self.count];
        let mut invalid = None;
        let mut read = || -> io::Result<()> {
            if let Some(digest) = &mut content {
                self.socket.read_exact(digest)?;
            }
            self.socket.read_exact(&mut status)?;
            if status[0] == INVALID_MEMORY {
                let mut detail = [0; 2];
                self.socket.read_exact(&mut detail)?;
                let [index, len] = detail.map(usize::from);
                if index >= self.count {
                    return Err(io::Error::other("invalid memory channel index"));
                }
                let mut reason = vec![0; len];
                self.socket.read_exact(&mut reason)?;
                invalid = Some((index, String::from_utf8(reason).map_err(io::Error::other)?));
                return Ok(());
            }
            self.socket.read_exact(hashes.as_flattened_mut())
        };
        read().map_err(|e| format!("{} worker at frame {frame}: {e}", self.side))?;
        Ok(Summary {
            content,
            shutdown: status[0] == 1,
            unavailable: status[1],
            invalid,
            hashes,
        })
    }

    pub fn refresh(&mut self, frame: u64) -> AppResult<Summary> {
        self.socket.write_all(&[REFRESH, 0, 0])?;
        // The content identity is only sent on the initial observation.
        self.receive_summary(frame, false)
    }

    pub fn step(&mut self, input: Frame) -> AppResult<()> {
        self.socket.step(input)?;
        Ok(())
    }

    pub fn checkpoint(&mut self) -> AppResult<bool> {
        self.state_command(CHECKPOINT)
    }

    pub fn restore(&mut self) -> AppResult<bool> {
        self.state_command(RESTORE)
    }

    fn state_command(&mut self, command: u8) -> AppResult<bool> {
        self.socket.write_all(&[command, 0, 0])?;
        let mut status = [0];
        self.socket.read_exact(&mut status)?;
        match status {
            [0] => Ok(false),
            [1] => Ok(true),
            _ => Err("invalid worker checkpoint response".into()),
        }
    }

    // Timings are measured inside the worker, excluding IPC and hashing.
    fn read_ns(&mut self) -> AppResult<u64> {
        let mut bytes = [0; 8];
        self.socket.read_exact(&mut bytes)?;
        Ok(u64::from_le_bytes(bytes))
    }

    pub fn measured_checkpoint(&mut self, full_context: bool) -> AppResult<Option<(u64, u64)>> {
        self.socket
            .write_all(&[CHECKPOINT, 1, u8::from(full_context)])?;
        let mut status = [0];
        self.socket.read_exact(&mut status)?;
        match status {
            [1] => Ok(Some((self.read_ns()?, self.read_ns()?))),
            [2] => Ok(None),
            [3] => Err("save RAM or RTC capture failed".into()),
            _ => Err("state capture failed".into()),
        }
    }

    pub fn measured_restore(&mut self) -> AppResult<u64> {
        self.socket.write_all(&[RESTORE, 1, 0])?;
        let mut status = [0];
        self.socket.read_exact(&mut status)?;
        match status {
            [1] => self.read_ns(),
            [3] => Err("save RAM or RTC restore failed".into()),
            _ => Err("state restore failed".into()),
        }
    }

    pub(super) fn check_saves(mut self) -> AppResult<SaveCheck> {
        self.socket.write_all(&[CHECK_SAVES, 0, 0])?;
        let mut status = [0];
        self.socket.read_exact(&mut status)?;
        self.close()?;
        match status {
            [0] => Ok(SaveCheck::Absent),
            [1] => Ok(SaveCheck::Preserved),
            [2] => Ok(SaveCheck::Changed),
            [3] => Ok(SaveCheck::Unchanged),
            [4] => Err("state restore failed".into()),
            [5] => Err("save RAM or RTC read failed".into()),
            _ => Err("invalid save ownership response".into()),
        }
    }

    pub fn reset(&mut self) -> AppResult<u64> {
        self.socket.write_all(&[RESET, 0, 0])?;
        self.read_ns()
    }

    pub fn battery(&mut self, restore: Option<&[u8]>) -> AppResult<(u64, Vec<u8>)> {
        if let Some(bytes) = restore {
            self.socket.write_all(&[RESTORE_RAM, 0, 0])?;
            self.socket
                .write_all(&u32::try_from(bytes.len())?.to_le_bytes())?;
            self.socket.write_all(bytes)?;
        } else {
            self.socket.write_all(&[READ_RAM, 0, 0])?;
        }
        Ok((self.read_ns()?, self.socket.read_bytes()?))
    }

    pub fn inspect(&mut self, index: usize) -> AppResult<Vec<u8>> {
        self.request_bytes([INSPECT, index as u8, 0])
    }

    pub fn options(&mut self) -> AppResult<std::collections::BTreeMap<String, String>> {
        Ok(serde_json::from_slice(
            &self.request_bytes([OPTIONS, 0, 0])?,
        )?)
    }

    pub fn game_seconds(&mut self) -> AppResult<f64> {
        let bytes = self.request_bytes([GAME_TIME, 0, 0])?;
        let seconds = f64::from_le_bytes(bytes.try_into().map_err(|_| "invalid game time")?);
        if !seconds.is_finite() || seconds < 0.0 {
            return Err("invalid game time".into());
        }
        Ok(seconds)
    }

    pub fn screen(&mut self) -> AppResult<Vec<u8>> {
        self.request_bytes([SCREEN, 0, 0])
    }

    fn request_bytes(&mut self, request: [u8; 3]) -> AppResult<Vec<u8>> {
        self.socket.write_all(&request)?;
        self.socket.read_bytes()
    }

    pub fn export(&mut self) -> AppResult<Context> {
        let screen = self.request_bytes([VISIBLE, 0, 0])?;
        self.socket.write_all(&[EXPORT, 0, 0])?;
        Ok(Context {
            state: self.socket.read_bytes()?,
            ram: self.socket.read_bytes()?,
            rtc: self.socket.read_bytes()?,
            screen,
        })
    }

    pub fn import(&mut self, context: &Context) -> AppResult<()> {
        self.socket.write_all(&[IMPORT, 0, 0])?;
        for bytes in [&context.state, &context.ram, &context.rtc] {
            self.socket.write_bytes(bytes)?;
        }
        self.socket.read_exact(&mut [0])?;
        Ok(())
    }

    pub fn timed_step(&mut self, input: Frame, frame: u64) -> AppResult<(Summary, u64)> {
        self.socket.write_all(&[TIMED_STEP, 0, 0])?;
        self.socket.write_all(&input.0)?;
        let summary = self.receive(frame)?;
        let bytes = self.request_bytes([STEP_NS, 0, 0])?;
        Ok((
            summary,
            u64::from_le_bytes(bytes.try_into().map_err(|_| "invalid worker time")?),
        ))
    }

    pub fn close(self) -> AppResult<()> {
        self.finish_close(false)
    }

    pub fn close_bounded(self) -> AppResult<()> {
        self.finish_close(true)
    }

    fn finish_close(mut self, bound_exit: bool) -> AppResult<()> {
        self.socket.write_all(&[CLOSE, 0, 0])?;
        // Wait for teardown before accepting even a clean match.
        self.socket
            .read_exact(&mut [0])
            .map_err(|e| format!("{} teardown: {e}", self.side))?;
        if bound_exit {
            // The ACK precedes library unload and process exit. A stalled
            // destructor must not hold up the rest of a boot batch.
            let start = Instant::now();
            while self.child.try_wait()?.is_none() {
                if start.elapsed() >= TIMEOUT {
                    return Err("worker exit timed out".into());
                }
                std::thread::sleep(Duration::from_micros(250));
            }
        }
        let status = self.child.wait()?;
        if !status.success() {
            return Err(format!("{} worker: {status}", self.side).into());
        }
        Ok(())
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        // Error/timeout on either side must not leave a blocked peer behind.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn worker(path: &Path, args: &ArgMatches) -> AppResult<()> {
    let mut socket = Socket::new(UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?));
    let work = args.get_one::<PathBuf>("work").unwrap();
    let dirs = Directories {
        system: work.join("system"),
        save: work.join("save"),
    };
    let content = args.get_one::<PathBuf>("content").map(PathBuf::as_path);
    let channels = args.get_one::<Vec<Channel>>("compare").unwrap();
    let requested = retroflux_libretro::parse_option_overrides(
        args.get_many::<String>("set-option")
            .into_iter()
            .flatten()
            .map(String::as_str),
    )?;
    let mut capture = Capture::new(
        args.get_flag("recording"),
        channels,
        args.get_flag("audio-probe"),
    )?;
    let mut core = open(path)?;
    if let Some(&verbose) = args.get_one::<bool>("verbose-core-logs") {
        core.set_log_level(super::suite::replay_log_level(verbose));
    }
    let mut session =
        core.start_with_options(&mut capture.host(), content, dirs, requested.clone())?;
    let result = (|| {
        session.validate_options(&requested)?;
        if args.get_flag("single-pad") {
            session.set_single_pad(&mut capture.host())?;
        }
        let devices =
            super::controllers::parse(args.get_many::<String>("controller").into_iter().flatten())?;
        if !devices.is_empty() {
            for (index, &(port, device)) in devices.iter().enumerate() {
                if let Err(error) = session.set_controller(&mut capture.host(), port, device) {
                    socket.write_all(&[index as u8 + 1])?;
                    return Err(error.into());
                }
            }
            socket.write_all(&[0])?;
        }
        serve(&mut socket, &mut session, &mut capture, channels)
    })();
    finish(result, session.close(&mut capture.host()))?;
    socket.write_all(&[CLOSE])?;
    Ok(())
}

// Ordinary transition checkpoints stay in this worker. Keep the frontend's history alongside
// them: a core can skip video or repeat the previous picture after restore.
#[derive(Default)]
struct Checkpoint(Option<Saved>);

struct Saved {
    state: Vec<u8>,
    capture: Capture,
    persistence: Option<(Vec<u8>, Vec<u8>)>,
}

impl Saved {
    fn size(&self) -> u64 {
        let persistent = self
            .persistence
            .as_ref()
            .map_or(0, |(ram, rtc)| ram.len() + rtc.len());
        (self.state.len() + persistent) as u64
    }
}

fn persistence(
    session: &mut LibretroSession,
    capture: &mut Capture,
) -> Result<(Vec<u8>, Vec<u8>), CoreError> {
    Ok((
        session.read_memory(&mut capture.host(), MemoryRegion::SaveRam)?,
        session.read_memory(&mut capture.host(), MemoryRegion::Rtc)?,
    ))
}

impl Checkpoint {
    fn check_saves(
        &mut self,
        session: &mut LibretroSession,
        capture: &mut Capture,
    ) -> Result<SaveCheck, CoreError> {
        // Keep checkpoint storage for comparison only. The restore must
        // not supply it to the core or overwrite the newer live bytes.
        let original = self
            .0
            .as_mut()
            .and_then(|saved| saved.persistence.take())
            .ok_or(CoreError::SaveState("missing persistent checkpoint"))?;
        let before = persistence(session, capture)?;
        self.apply(RESTORE, false, session, capture)?;
        let after = persistence(session, capture)?;
        Ok(if before != after {
            SaveCheck::Changed
        } else if before != original {
            SaveCheck::Preserved
        } else if before.0.is_empty() && before.1.is_empty() {
            SaveCheck::Absent
        } else {
            SaveCheck::Unchanged
        })
    }

    fn apply(
        &mut self,
        command: u8,
        full_context: bool,
        session: &mut LibretroSession,
        capture: &mut Capture,
    ) -> Result<u64, CoreError> {
        let elapsed = match command {
            CHECKPOINT => {
                let start = Instant::now();
                let state = session.capture_state(&mut capture.host())?;
                let persistence = if full_context {
                    Some(persistence(session, capture)?)
                } else {
                    None
                };
                let elapsed = start.elapsed();
                self.0 = Some(Saved {
                    state,
                    capture: capture.clone(),
                    persistence,
                });
                elapsed
            }
            RESTORE => {
                let saved = self
                    .0
                    .as_ref()
                    .ok_or(CoreError::SaveState("missing checkpoint"))?;
                *capture = saved.capture.clone();
                let start = Instant::now();
                // Match startup order. Even empty regions must still have the same size.
                if let Some((ram, rtc)) = &saved.persistence {
                    session.restore_save_ram(&mut capture.host(), ram)?;
                    session.restore_rtc(&mut capture.host(), rtc)?;
                }
                session.restore_state(&mut capture.host(), &saved.state)?;
                start.elapsed()
            }
            _ => unreachable!("only checkpoint commands"),
        };
        Ok(elapsed.as_nanos() as u64)
    }
}

fn battery(
    socket: &mut Socket,
    session: &mut LibretroSession,
    capture: &mut Capture,
    restore: bool,
) -> AppResult<()> {
    let size = session.save_ram_size(&mut capture.host())?;
    let mut bytes = vec![0; size];
    let elapsed = if restore {
        let mut length = [0; 4];
        socket.read_exact(&mut length)?;
        if u32::from_le_bytes(length) as usize != size || size == 0 {
            return Err("save RAM size changed across restart".into());
        }
        socket.read_exact(&mut bytes)?;
        let start = Instant::now();
        session.restore_save_ram(&mut capture.host(), &bytes)?;
        let elapsed = start.elapsed();
        session.read_save_ram(&mut capture.host(), &mut bytes)?;
        elapsed
    } else {
        let start = Instant::now();
        if size != 0 {
            session.read_save_ram(&mut capture.host(), &mut bytes)?;
        }
        start.elapsed()
    };
    socket.write_all(&(elapsed.as_nanos() as u64).to_le_bytes())?;
    socket.write_all(&u32::try_from(size)?.to_le_bytes())?;
    socket.write_all(&bytes)?;
    Ok(())
}

fn import(
    socket: &mut Socket,
    session: &mut LibretroSession,
    capture: &mut Capture,
) -> AppResult<()> {
    let state = socket.read_bytes()?;
    let ram = socket.read_bytes()?;
    let rtc = socket.read_bytes()?;
    session.restore_save_ram(&mut capture.host(), &ram)?;
    session.restore_rtc(&mut capture.host(), &rtc)?;
    session.restore_state(&mut capture.host(), &state)?;
    // The coordinator owns the visible image across this timeline change.
    capture.snapshot(session, &[])?;
    socket.write_all(&[1])?;
    Ok(())
}

fn serve(
    socket: &mut Socket,
    session: &mut LibretroSession,
    capture: &mut Capture,
    channels: &[Channel],
) -> AppResult<()> {
    // Two cores can select different ZIP members from the same path.
    socket.write_all(&recording::content_id(session)?)?;
    let mut step = Step::Continue;
    let mut summary = Vec::with_capacity(2 + channels.len() * 32);
    let mut checkpoint = Checkpoint::default();
    let mut step_ns = [0; 8];
    loop {
        let game_time = capture.game_seconds.to_le_bytes();
        let (snapshot, unavailable, screen) = match capture.snapshot(session, channels)? {
            Snapshot::Data {
                data,
                unavailable,
                screen,
            } => (data, unavailable, screen),
            Snapshot::InvalidMemory {
                unavailable,
                index,
                reason,
            } => {
                socket.write_all(&[
                    INVALID_MEMORY,
                    unavailable,
                    index as u8,
                    u8::try_from(reason.len())?,
                ])?;
                socket.write_all(reason.as_bytes())?;
                let mut request = [0; 3];
                socket.read_exact(&mut request)?;
                if request != [CLOSE, 0, 0] {
                    return Err("expected close after invalid memory".into());
                }
                return Ok(());
            }
        };
        summary.clear();
        summary.push(u8::from(step == Step::Shutdown));
        summary.push(unavailable);
        for (channel, bytes) in channels.iter().zip(&snapshot) {
            // A transition probe may need the original levels after restore,
            // when INSPECT can no longer fetch them. They fit in a digest slot.
            if *channel == Channel::Rumble {
                summary.extend_from_slice(bytes);
                summary.resize(summary.len() + (32 - bytes.len()), 0);
            } else {
                summary.extend_from_slice(blake3::hash(bytes).as_bytes());
            }
        }
        socket.write_all(&summary)?;
        let command = loop {
            let mut request = [0; 3];
            socket.read_exact(&mut request)?;
            let options;
            let screenshot;
            let bytes: &[u8] = match request {
                [OPTIONS, 0, 0] => {
                    let values: std::collections::BTreeMap<_, _> = session
                        .options()
                        .iter()
                        .map(|o| (&o.key, &o.value))
                        .collect();
                    options = serde_json::to_vec(&values)?;
                    &options
                }
                [CLOSE, _, _] => return Ok(()),
                [
                    STEP | CHECKPOINT | RESTORE | RESET | READ_RAM | RESTORE_RAM,
                    _,
                    0,
                ] => break request,
                [CHECKPOINT, 1, 1] | [CHECK_SAVES | EXPORT | IMPORT | TIMED_STEP, 0, 0] => {
                    break request;
                }
                [STEP_NS, 0, 0] => &step_ns,
                [VISIBLE, 0, 0] => screen,
                [SCREEN, 0, 0] => {
                    screenshot =
                        retroflux_compare::capture::screenshot(screen, session.rotation())?;
                    &screenshot
                }
                [GAME_TIME, 0, 0] => &game_time,
                [INSPECT, index, _] => snapshot
                    .get(index as usize)
                    .ok_or("invalid channel index")?,
                _ => return Err("invalid worker command".into()),
            };
            socket.write_all(&u32::try_from(bytes.len())?.to_le_bytes())?;
            socket.write_all(bytes)?;
        };
        drop(snapshot);
        let [op, measured, full_context] = command;
        let mut timed = op == TIMED_STEP;
        if !matches!(op, STEP | TIMED_STEP) {
            // Never inspect a stale snapshot: refresh must capture new data.
            let ready = match op {
                EXPORT => {
                    let state = session.capture_state(&mut capture.host())?;
                    let (ram, rtc) = persistence(session, capture)?;
                    for bytes in [state, ram, rtc] {
                        socket.write_bytes(&bytes)?;
                    }
                    true
                }
                IMPORT => {
                    import(socket, session, capture)?;
                    true
                }
                RESET => {
                    let start = Instant::now();
                    session.reset(&mut capture.host())?;
                    socket.write_all(&(start.elapsed().as_nanos() as u64).to_le_bytes())?;
                    true
                }
                CHECK_SAVES => {
                    let status = match checkpoint.check_saves(session, capture) {
                        Ok(SaveCheck::Absent) => 0,
                        Ok(SaveCheck::Preserved) => 1,
                        Ok(SaveCheck::Changed) => 2,
                        Ok(SaveCheck::Unchanged) => 3,
                        Err(CoreError::SaveState(_)) => 4,
                        Err(CoreError::Memory(..) | CoreError::SaveRam(_)) => 5,
                        Err(error) => return Err(error.into()),
                    };
                    socket.write_all(&[status])?;
                    false
                }
                READ_RAM | RESTORE_RAM => {
                    battery(socket, session, capture, op == RESTORE_RAM)?;
                    true
                }
                _ => {
                    let result = checkpoint.apply(op, full_context == 1, session, capture);
                    let status = match result {
                        Ok(_) => 1,
                        Err(CoreError::SaveState(
                            "serialization is unsupported"
                            | "single-session states cannot be persisted",
                        )) if measured == 1 => 2,
                        Err(CoreError::SaveState(_)) => 0,
                        Err(CoreError::Memory(..) | CoreError::SaveRam(_)) => 3,
                        Err(error) => return Err(error.into()),
                    };
                    socket.write_all(&[status])?;
                    if measured == 1
                        && let Ok(ns) = result
                    {
                        socket.write_all(&ns.to_le_bytes())?;
                        if op == CHECKPOINT {
                            let size = checkpoint.0.as_ref().unwrap().size();
                            socket.write_all(&size.to_le_bytes())?;
                        }
                    }
                    status == 1
                }
            };
            let mut next = [0; 3];
            socket.read_exact(&mut next)?;
            match next {
                [CLOSE, 0, 0] => return Ok(()),
                [REFRESH, 0, 0] if ready && op == RESTORE => continue,
                [STEP, 0, 0] if ready => (),
                [TIMED_STEP, 0, 0] if ready => timed = true,
                _ => return Err("invalid command after checkpoint operation".into()),
            }
        }
        let mut input = Frame::default();
        socket.read_exact(&mut input.0)?;
        capture.begin(input);
        let start = timed.then(|| clock_gettime(WORK_CLOCK));
        step = session.step(&mut capture.host())?;
        if let Some(start) = start {
            let elapsed = Duration::try_from(clock_gettime(WORK_CLOCK) - start)?;
            step_ns = (elapsed.as_nanos() as u64).to_le_bytes();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_preserves_every_frame_byte_and_the_following_command() {
        let (sender, receiver) = UnixStream::pair().unwrap();
        let mut sender = Socket::new(sender);
        let mut receiver = Socket::new(receiver);
        let frame = Frame(std::array::from_fn(|i| i as u8));
        sender.step(frame).unwrap();
        sender.write_all(&[CLOSE, 0, 0]).unwrap();
        drop(sender);

        let mut command = [0; 3];
        receiver.read_exact(&mut command).unwrap();
        assert_eq!(command, [STEP, 0, 0]);
        let mut input = Frame::default();
        receiver.read_exact(&mut input.0).unwrap();
        assert_eq!(input.0, frame.0);
        receiver.read_exact(&mut command).unwrap();
        assert_eq!(command, [CLOSE, 0, 0]);
    }

    #[test]
    fn stalled_worker_read_reports_a_timeout() {
        let (_sender, receiver) = UnixStream::pair().unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_millis(10)))
            .unwrap();
        let error = Socket::new(receiver).read_exact(&mut [0]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn truncated_summary_is_not_a_complete_hash() {
        let (mut sender, receiver) = UnixStream::pair().unwrap();
        let mut receiver = Socket::new(receiver);
        sender.write_all(&[0; 2 + 31]).unwrap();
        drop(sender);
        receiver.read_exact(&mut [0; 2]).unwrap();
        let error = receiver.read_exact(&mut [0; 32]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }
}
