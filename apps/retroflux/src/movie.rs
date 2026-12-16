//! A movie records one virtual controller frame per emulation step, never
//! keyboard events, presentation times or a core's input polling schedule.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgGroup, ArgMatches, Command, value_parser};
use retroflux_core::{Control, Device, InputSource, Joypad};
use retroflux_input::PLAYERS;
use retroflux_libretro::LibretroSession;
use tempfile::NamedTempFile;

use super::AppResult;

const MAGIC: &[u8; 8] = b"RFXINPT\x01";
const HEADER: u64 = 8 + 32;
const FOOTER: u64 = 32;
const BYTES: usize = 10 * PLAYERS;

pub(super) fn replay_arg() -> Arg {
    Arg::new("replay-input")
        .long("replay-input")
        .value_name("PATH")
        .value_parser(value_parser!(PathBuf))
        .help("Replay inputs from power-on without user saves or preferences; stop at end")
}

pub(super) fn arguments(run: Command) -> Command {
    run.arg(
        Arg::new("record-input")
            .long("record-input")
            .value_name("PATH")
            .value_parser(value_parser!(PathBuf))
            .help("Record controls to a new file from power-on (no user saves or preferences)"),
    )
    .arg(replay_arg().conflicts_with_all(["bind", "bind-pad"]))
    .group(
        ArgGroup::new("movie")
            .args(["record-input", "replay-input"])
            .conflicts_with_all([
                "inspection",
                "load-state",
                "save-state",
                "save-dir",
                "reset-options",
                "controller",
            ]),
    )
    .group(
        ArgGroup::new("limit")
            .multiple(true)
            .args(["frames", "replay-input"]),
    )
}

/// Hash the selected archive member, distinguishing no content from an empty file.
pub(super) fn content_id(session: &LibretroSession) -> AppResult<[u8; 32]> {
    let mut hash = blake3::Hasher::new();
    if let Some(reader) = session.content_reader()? {
        hash.update(&[1]);
        hash.update_reader(reader)?;
    }
    Ok(*hash.finalize().as_bytes())
}

// One mask and both (X,Y) stick pairs per player. The bytes are also the wire
// format between the coordinator and its workers, independent of host layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Frame(pub [u8; BYTES]);

impl Default for Frame {
    fn default() -> Self {
        Self([0; BYTES])
    }
}

impl Frame {
    fn sample(input: &mut dyn InputSource) -> Self {
        input.poll();
        let mut frame = Self::default();
        for (port, pad) in frame.0.as_chunks_mut::<10>().0.iter_mut().enumerate() {
            let port = port as u32;
            pad[..2].copy_from_slice(&input.joypad(port).0.to_le_bytes());
            for (i, axis) in pad[2..].as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let control = Control {
                    device: Device::Analog,
                    index: i as u32 / 2,
                    id: i as u32 % 2,
                };
                axis.copy_from_slice(&input.state(port, control).to_le_bytes());
            }
        }
        frame
    }
}

impl InputSource for Frame {
    fn poll(&mut self) {}
    fn supported_devices(&self) -> &[Device] {
        &[Device::Joypad, Device::Analog]
    }
    fn max_users(&self) -> Option<u32> {
        Some(PLAYERS as u32)
    }
    fn joypad(&self, port: u32) -> Joypad {
        if port >= PLAYERS as u32 {
            return Joypad(0);
        }
        let i = port as usize * 10;
        Joypad(u16::from_le_bytes([self.0[i], self.0[i + 1]]))
    }
    fn state(&self, port: u32, control: Control) -> i16 {
        if port >= PLAYERS as u32 {
            return 0;
        }
        match (control.device, control.index, control.id) {
            (Device::Joypad, 0, id @ 0..16) | (Device::Analog, 2, id @ 0..16) => {
                let pressed = self.joypad(port).0 & (1 << id) != 0;
                if control.device == Device::Analog {
                    i16::from(pressed) * i16::MAX
                } else {
                    i16::from(pressed)
                }
            }
            (Device::Analog, stick @ 0..2, axis @ 0..2) => {
                let i = port as usize * 10 + 2 + (stick * 4 + axis * 2) as usize;
                i16::from_le_bytes([self.0[i], self.0[i + 1]])
            }
            _ => 0,
        }
    }
}

pub(super) struct Replay {
    input: BufReader<File>,
    content: [u8; 32],
    pub frames: u64,
}

impl Replay {
    pub fn open(path: &Path) -> AppResult<Self> {
        let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let size = file.metadata()?.len();
        if size <= HEADER + FOOTER || !(size - HEADER - FOOTER).is_multiple_of(BYTES as u64) {
            return Err("empty or invalid input recording length".into());
        }
        let mut magic = [0; 8];
        file.read_exact(&mut magic)?;
        if magic != *MAGIC {
            return Err("not a Retroflux input recording v1".into());
        }
        let mut content = [0; 32];
        file.read_exact(&mut content)?;
        // Verify the entire stream even when playing only a short prefix.
        file.rewind()?;
        let mut hash = blake3::Hasher::new();
        hash.update_reader((&mut file).take(size - FOOTER))?;
        let mut checksum = [0; 32];
        file.read_exact(&mut checksum)?;
        if hash.finalize().as_bytes() != &checksum {
            return Err("input recording checksum mismatch".into());
        }
        file.seek(SeekFrom::Start(HEADER))?;
        Ok(Self {
            input: BufReader::new(file),
            content,
            frames: (size - HEADER - FOOTER) / BYTES as u64,
        })
    }

    pub fn check_content(&self, actual: [u8; 32]) -> AppResult<()> {
        if self.content != actual {
            return Err("input recording is for different content".into());
        }
        Ok(())
    }

    pub fn next(&mut self) -> AppResult<Frame> {
        let mut frame = Frame::default();
        self.input.read_exact(&mut frame.0)?;
        Ok(frame)
    }
}

pub(super) struct Recording {
    file: BufWriter<NamedTempFile>,
    path: PathBuf,
    checksum: blake3::Hasher,
}

impl Recording {
    pub fn create(path: &Path, content: [u8; 32]) -> AppResult<Self> {
        if path.try_exists()? {
            return Err(format!("{} already exists", path.display()).into());
        }
        let mut file = BufWriter::new(NamedTempFile::new_in(
            path.parent().ok_or("expected a recording filename")?,
        )?);
        let mut checksum = blake3::Hasher::new();
        for bytes in [MAGIC.as_slice(), &content] {
            file.write_all(bytes)?;
            checksum.update(bytes);
        }
        Ok(Self {
            file,
            path: path.to_owned(),
            checksum,
        })
    }

    fn push(&mut self, frame: Frame) -> AppResult<()> {
        self.file.write_all(&frame.0)?;
        self.checksum.update(&frame.0);
        Ok(())
    }

    fn publish(mut self, steps: usize) -> AppResult<()> {
        if steps == 0 {
            return Err("no input recorded: no frames ran".into());
        }
        self.file.write_all(self.checksum.finalize().as_bytes())?;
        self.file.into_inner()?.persist_noclobber(&self.path)?;
        println!("Recorded {steps} input frames: {}", self.path.display());
        Ok(())
    }
}

#[derive(Default)]
pub(super) enum Movie {
    #[default]
    Off,
    Record(Box<Recording>),
    Play(Replay),
}

impl Movie {
    pub fn start(args: &ArgMatches, session: &LibretroSession) -> AppResult<Self> {
        if let Some(path) = args.get_one::<PathBuf>("record-input") {
            Ok(Self::Record(Box::new(Recording::create(
                path,
                content_id(session)?,
            )?)))
        } else if let Some(path) = args.get_one::<PathBuf>("replay-input") {
            let replay = Replay::open(path)?;
            replay.check_content(content_id(session)?)?;
            Ok(Self::Play(replay))
        } else {
            Ok(Self::Off)
        }
    }

    pub fn budget(&self, limit: Option<usize>) -> AppResult<Option<usize>> {
        if let Self::Play(replay) = self {
            let frames = usize::try_from(replay.frames)?;
            return Ok(Some(limit.unwrap_or(frames).min(frames)));
        }
        Ok(limit)
    }

    pub fn advance(&mut self, live: &mut dyn InputSource) -> AppResult<Option<Frame>> {
        match self {
            Self::Off => Ok(None),
            Self::Play(replay) => Ok(Some(replay.next()?)),
            Self::Record(out) => {
                let frame = Frame::sample(live);
                out.push(frame)?;
                Ok(Some(frame))
            }
        }
    }

    pub fn finish(self, steps: usize) -> AppResult<()> {
        match self {
            Self::Record(out) => out.publish(steps)?,
            Self::Play(replay) => println!("Replayed {steps} of {} input frames", replay.frames),
            Self::Off => {}
        }
        Ok(())
    }
}
