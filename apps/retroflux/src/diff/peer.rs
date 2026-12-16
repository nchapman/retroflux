//! Private same-executable protocol on an anonymous socket. Child stdin is
//! duplex, so a plugin printing to stdout cannot corrupt observations.

use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use clap::ArgMatches;
use retroflux_core::{Session, Step};
use retroflux_libretro::{Directories, LibretroSession};

use super::super::{finish, open, options};
use super::{
    AppResult, Channel, Frame,
    capture::{Capture, Snapshot},
    movie,
};

const STEP: u8 = 1;
const INSPECT: u8 = 2;
const CLOSE: u8 = 3;
const SCREEN: u8 = 4;
// Reply header: status, unavailable mask. Instead of hashes, an invalid
// block ends the run with a channel index and length-prefixed loader reason.
const INVALID_MEMORY: u8 = 2;
const TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct Peer {
    side: &'static str,
    child: Child,
    socket: UnixStream,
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

impl Peer {
    pub fn spawn(args: &ArgMatches, side: &'static str) -> AppResult<Self> {
        Self::launch(
            args,
            side,
            side,
            &format!("{side}-option"),
            args.get_one::<Vec<Channel>>("compare").unwrap(),
            args.contains_id("replay-input"),
        )
    }

    pub fn oracle(args: &ArgMatches, label: &'static str) -> AppResult<Self> {
        // Video first: playtest uses observation 0 for novelty.
        Self::launch(
            args,
            label,
            "core",
            "set-option",
            &[Channel::Video, Channel::Audio, Channel::Av],
            true,
        )
    }

    fn launch(
        args: &ArgMatches,
        side: &'static str,
        core: &str,
        options: &str,
        channels: &[Channel],
        movie: bool,
    ) -> AppResult<Self> {
        let (socket, remote) = UnixStream::pair()?;
        socket.set_read_timeout(Some(TIMEOUT))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
        let directory = tempfile::tempdir()?;
        let mut command = Command::new(std::env::current_exe()?);
        command
            .arg("diff-worker")
            .arg("--core")
            .arg(args.get_one::<PathBuf>(core).unwrap())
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
        if movie {
            command.arg("--movie");
        }
        for value in args.get_many::<String>(options).into_iter().flatten() {
            command.arg("--set-option").arg(value);
        }
        if let Some(path) = args.get_one::<PathBuf>("content") {
            command.arg("--").arg(path);
        }
        let child = command
            .spawn()
            .map_err(|e| format!("starting {side}: {e}"))?;
        Ok(Self {
            side,
            child,
            socket,
            count: channels.len(),
            _directory: directory,
        })
    }

    pub fn receive(&mut self, frame: u64) -> AppResult<Summary> {
        let mut content = (frame == 0).then_some([0; 32]);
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

    pub fn step(&mut self, input: Frame) -> AppResult<()> {
        self.socket.write_all(&[STEP, 0, 0])?;
        self.socket.write_all(&input.0)?;
        Ok(())
    }

    pub fn inspect(&mut self, index: usize) -> AppResult<Vec<u8>> {
        self.request_bytes([INSPECT, index as u8, 0])
    }

    pub fn screen(&mut self) -> AppResult<Vec<u8>> {
        self.request_bytes([SCREEN, 0, 0])
    }

    fn request_bytes(&mut self, request: [u8; 3]) -> AppResult<Vec<u8>> {
        self.socket.write_all(&request)?;
        let mut len = [0; 4];
        self.socket.read_exact(&mut len)?;
        let size = u32::from_le_bytes(len) as usize;
        if size > 256 * 1024 * 1024 + 12 {
            return Err("oversized worker observation".into());
        }
        let mut bytes = vec![0; size];
        self.socket.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    pub fn close(mut self) -> AppResult<()> {
        self.socket.write_all(&[CLOSE, 0, 0])?;
        // Wait for teardown before accepting even a clean match.
        self.socket
            .read_exact(&mut [0])
            .map_err(|e| format!("{} teardown: {e}", self.side))?;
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
    let mut socket = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    let work = args.get_one::<PathBuf>("work").unwrap();
    let dirs = Directories {
        system: work.join("system"),
        save: work.join("save"),
    };
    let content = args.get_one::<PathBuf>("content").map(PathBuf::as_path);
    let channels = args.get_one::<Vec<Channel>>("compare").unwrap();
    let requested = options::overrides(args)?;
    let mut capture = Capture::new(args.get_flag("movie"));
    let mut session =
        open(path)?.start_with_options(&mut capture.host(), content, dirs, requested.clone())?;
    let result = options::validate(&session, requested)
        .and_then(|()| serve(&mut socket, &mut session, &mut capture, channels));
    finish(result, session.close(&mut capture.host()))?;
    socket.write_all(&[CLOSE])?;
    Ok(())
}

fn serve(
    socket: &mut UnixStream,
    session: &mut LibretroSession,
    capture: &mut Capture,
    channels: &[Channel],
) -> AppResult<()> {
    // Two cores can select different ZIP members from the same path.
    socket.write_all(&movie::content_id(session)?)?;
    let mut step = Step::Continue;
    loop {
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
        let mut summary = vec![u8::from(step == Step::Shutdown), unavailable];
        for bytes in &snapshot {
            summary.extend(blake3::hash(bytes).as_bytes());
        }
        socket.write_all(&summary)?;
        let mut input = Frame::default();
        loop {
            let mut request = [0; 3];
            socket.read_exact(&mut request)?;
            let bytes: &[u8] = match request {
                [CLOSE, _, _] => return Ok(()),
                [STEP, _, _] => {
                    socket.read_exact(&mut input.0)?;
                    break;
                }
                [SCREEN, 0, 0] => screen,
                [INSPECT, index, _] => snapshot
                    .get(index as usize)
                    .ok_or("invalid channel index")?,
                _ => return Err("invalid worker command".into()),
            };
            socket.write_all(&u32::try_from(bytes.len())?.to_le_bytes())?;
            socket.write_all(bytes)?;
        }
        drop(snapshot);
        capture.begin(input);
        step = session.step(&mut capture.host())?;
    }
}
