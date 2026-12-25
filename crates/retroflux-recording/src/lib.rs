//! Streaming recording and verified replay of virtual controller input (docs/recordings.md).

use std::error::Error;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use retroflux_core::{Control, Device, InputSource, Joypad};
use tempfile::NamedTempFile;

mod blocks;

const RFR_MAGIC: &[u8; 8] = b"RFXRECD\x01";
const RFR_V2: &[u8; 8] = b"RFXRECD\x02";
const RFR_V3: &[u8; 8] = b"RFXRECD\x03";
const SINGLE_PAD: u8 = 1;
const ZSTD: u8 = 1;
const RFR_FOOTER: u64 = FOOTER + 8;

/// Legacy wire prefix, also the domain separator for logical input identity.
pub const MAGIC: &[u8; 8] = b"RFXINPT\x01";
/// Maximum length of new recordings. Older raw inputs remain readable.
pub const MAX_STEPS: u64 = 1 << 24;
const PLAYERS: usize = 4;
pub const FRAME_BYTES: usize = 10 * PLAYERS;
const HEADER: u64 = 8 + 32;
const FOOTER: u64 = 32;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Per-side overrides as (zero-based port, raw libretro device ID) pairs.
/// Omitted ports retain core defaults; device zero explicitly disconnects a port.
#[derive(Clone, Default, Debug, Eq, PartialEq)]
pub struct ControllerLayout {
    pub reference: Vec<(u32, u32)>,
    pub candidate: Vec<(u32, u32)>,
}

impl ControllerLayout {
    pub fn is_empty(&self) -> bool {
        self.reference.is_empty() && self.candidate.is_empty()
    }

    // V3: reference then candidate, each a port mask followed by one little-endian
    // device ID per set bit in ascending port order. V1/v2 have no explicit overrides.
    fn encode(&self, single_pad: bool) -> io::Result<Vec<u8>> {
        if self.is_empty() {
            return Ok(if single_pad {
                vec![SINGLE_PAD]
            } else {
                Vec::new()
            });
        }
        if single_pad {
            return Err(invalid(
                "single_pad conflicts with explicit controller overrides",
            ));
        }
        let mut bytes = Vec::new();
        for side in [&self.reference, &self.candidate] {
            let mut devices = [None; PLAYERS];
            let mut mask = 0;
            for &(port, device) in side {
                let slot = devices
                    .get_mut(port as usize)
                    .ok_or_else(|| invalid("controller port out of range"))?;
                if slot.replace(device).is_some() {
                    return Err(invalid("duplicate controller port"));
                }
                mask |= 1 << port;
            }
            bytes.push(mask);
            for device in devices.into_iter().flatten() {
                bytes.extend_from_slice(&device.to_le_bytes());
            }
        }
        Ok(bytes)
    }

    fn read(input: &mut impl Read) -> io::Result<Self> {
        let mut layout = Self::default();
        for side in [&mut layout.reference, &mut layout.candidate] {
            let mut mask = [0];
            input.read_exact(&mut mask)?;
            if mask[0] >> PLAYERS != 0 {
                return Err(invalid("controller port out of range"));
            }
            for port in 0..PLAYERS as u32 {
                if mask[0] & (1 << port) != 0 {
                    let mut device = [0; 4];
                    input.read_exact(&mut device)?;
                    side.push((port, u32::from_le_bytes(device)));
                }
            }
        }
        if layout.is_empty() {
            return Err(invalid(
                "v3 recording requires explicit controller overrides",
            ));
        }
        Ok(layout)
    }
}

fn identity(content: &[u8; 32], magic: &[u8; 8], controllers: &[u8]) -> blake3::Hasher {
    let mut hash = blake3::Hasher::new();
    // The logical checksum domain follows the wire version for both raw and Zstd.
    hash.update(b"RFXINPT");
    hash.update(&magic[7..]);
    hash.update(content);
    hash.update(controllers);
    hash
}

/// Hash the loaded bytes, distinguishing no content from an empty file.
pub fn content_id(content: Option<impl Read>) -> io::Result<[u8; 32]> {
    let mut hash = blake3::Hasher::new();
    if let Some(reader) = content {
        hash.update(&[1]);
        hash.update_reader(reader)?;
    }
    Ok(*hash.finalize().as_bytes())
}

/// One joypad mask and both (X,Y) stick pairs per player in v1 wire order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame(pub [u8; FRAME_BYTES]);

impl Default for Frame {
    fn default() -> Self {
        Self([0; FRAME_BYTES])
    }
}

impl Frame {
    pub fn sample(input: &mut dyn InputSource) -> Self {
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

/// A verified recording whose identity and controller configuration are read-only.
///
/// ```compile_fail
/// fn rewrite_identity(replay: &mut retroflux_recording::Replay) {
///     replay.checksum[0] ^= 1;
/// }
/// ```
/// ```compile_fail
/// fn change_length(replay: &mut retroflux_recording::Replay) {
///     replay.frames = 1;
/// }
/// ```
/// ```compile_fail
/// fn change_controllers(replay: &mut retroflux_recording::Replay) {
///     replay.single_pad = false;
/// }
/// ```
/// ```compile_fail
/// fn remove_overrides(replay: &mut retroflux_recording::Replay) {
///     replay.layout.reference.clear();
/// }
/// ```
pub struct Replay {
    input: BufReader<File>,
    decoder: Option<blocks::Decoder>,
    remaining: u64,
    content: [u8; 32],
    single_pad: bool,
    layout: ControllerLayout,
    checksum: [u8; 32],
    frames: u64,
}

impl Replay {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
        let size = file.metadata()?.len();
        if size <= HEADER + FOOTER {
            return Err(invalid("empty or invalid input recording length"));
        }
        let mut magic = [0; 8];
        file.read_exact(&mut magic)?;
        let mut content = [0; 32];
        file.read_exact(&mut content)?;
        let single_pad = magic == *RFR_V2;
        let mut layout = ControllerLayout::default();
        let mut hash;
        // Verify the entire logical input even when replaying only a prefix.
        let (frames, start, decoder) = if magic == *MAGIC {
            let bytes = size - HEADER - FOOTER;
            if !bytes.is_multiple_of(FRAME_BYTES as u64) {
                return Err(invalid("empty or invalid input recording length"));
            }
            hash = identity(&content, &magic, &[]);
            hash.update_reader((&mut file).take(bytes))?;
            (bytes / FRAME_BYTES as u64, HEADER, None)
        } else if magic == *RFR_MAGIC || single_pad || magic == *RFR_V3 {
            let mut encoding = [0];
            file.read_exact(&mut encoding)?;
            if encoding != [ZSTD] {
                return Err(invalid("unsupported recording encoding"));
            }
            if single_pad {
                let mut pin = [0];
                file.read_exact(&mut pin)?;
                if pin != [SINGLE_PAD] {
                    return Err(invalid("unsupported recording controller layout"));
                }
            } else if magic == *RFR_V3 {
                layout = ControllerLayout::read(&mut file)?;
            }
            hash = identity(&content, &magic, &layout.encode(single_pad)?);
            let header = file.stream_position()?;
            if size <= header + RFR_FOOTER {
                return Err(invalid("invalid recording length"));
            }
            file.seek(SeekFrom::Start(size - RFR_FOOTER))?;
            let mut count = [0; 8];
            file.read_exact(&mut count)?;
            let frames = u64::from_le_bytes(count);
            if !(1..=MAX_STEPS).contains(&frames) {
                return Err(invalid("invalid recording step count"));
            }
            file.seek(SeekFrom::Start(header))?;
            let mut payload = (&mut file).take(size - header - RFR_FOOTER);
            let mut decoder = blocks::Decoder::new()?;
            let mut remaining = frames;
            while remaining > 0 {
                let raw = decoder.block(&mut payload, remaining)?;
                hash.update(raw);
                remaining -= (raw.len() / FRAME_BYTES) as u64;
            }
            if payload.limit() != 0 {
                return Err(invalid("trailing recording data"));
            }
            file.seek(SeekFrom::Start(size - FOOTER))?;
            (frames, header, Some(blocks::Decoder::new()?))
        } else {
            return Err(invalid("not a supported Retroflux input recording"));
        };
        let mut checksum = [0; 32];
        file.read_exact(&mut checksum)?;
        if hash.finalize().as_bytes() != &checksum {
            return Err(invalid("input recording checksum mismatch"));
        }
        file.seek(SeekFrom::Start(start))?;
        Ok(Self {
            input: BufReader::new(file),
            content,
            single_pad,
            layout,
            checksum,
            frames,
            decoder,
            remaining: frames,
        })
    }

    /// Select a digital joypad on port one and disconnect port two before stepping.
    pub fn single_pad(&self) -> bool {
        self.single_pad
    }

    /// Explicit overrides in ascending port order, empty for legacy, v1 and v2.
    pub fn layout(&self) -> &ControllerLayout {
        &self.layout
    }

    /// Verified logical recording identity.
    pub fn checksum(&self) -> [u8; 32] {
        self.checksum
    }

    /// Total number of input steps, including those already consumed.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Number of whole input steps not yet consumed.
    pub fn remaining_frames(&self) -> u64 {
        self.remaining
    }

    pub fn content(&self) -> [u8; 32] {
        self.content
    }

    pub fn encoding(&self) -> &'static str {
        if self.decoder.is_some() {
            "zstd"
        } else {
            "raw"
        }
    }

    pub fn check_controllers(&self, single_pad: bool) -> io::Result<()> {
        self.check_layout(single_pad, &ControllerLayout::default())
    }

    pub fn check_layout(&self, single_pad: bool, layout: &ControllerLayout) -> io::Result<()> {
        if self.single_pad != single_pad {
            return Err(invalid(
                "recording controller layout does not match requested single_pad setting",
            ));
        }
        if self.layout.encode(self.single_pad)? != layout.encode(single_pad)? {
            return Err(invalid(
                "recording controller layout does not match requested overrides",
            ));
        }
        Ok(())
    }

    pub fn check_content(&self, actual: [u8; 32]) -> io::Result<()> {
        if self.content != actual {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "input recording is for different content",
            ));
        }
        Ok(())
    }

    pub fn read_frame(&mut self) -> io::Result<[u8; FRAME_BYTES]> {
        if self.remaining == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "end of recording",
            ));
        }
        let frame = if let Some(decoder) = &mut self.decoder {
            decoder.read(&mut self.input, self.remaining)?
        } else {
            let mut frame = [0; FRAME_BYTES];
            self.input.read_exact(&mut frame)?;
            frame
        };
        self.remaining -= 1;
        Ok(frame)
    }
}

type RecordingResult<T> = Result<T, Box<dyn Error>>;

pub struct Recording {
    file: BufWriter<NamedTempFile>,
    path: PathBuf,
    checksum: blake3::Hasher,
    encoder: Option<blocks::Encoder>,
    steps: u64,
}

impl Recording {
    pub fn create(path: &Path, content: [u8; 32]) -> RecordingResult<Self> {
        Self::create_with_controllers(path, content, false)
    }

    /// Opt in to a pinned P1 joypad and disconnected P2; otherwise retain core defaults.
    pub fn create_with_controllers(
        path: &Path,
        content: [u8; 32],
        single_pad: bool,
    ) -> RecordingResult<Self> {
        Self::create_with_layout(path, content, single_pad, &ControllerLayout::default())
    }

    /// Explicit overrides select v3 and cannot be combined with the v2 single-pad pin.
    pub fn create_with_layout(
        path: &Path,
        content: [u8; 32],
        single_pad: bool,
        layout: &ControllerLayout,
    ) -> RecordingResult<Self> {
        let controllers = layout.encode(single_pad)?;
        if path.try_exists()? {
            return Err(format!("{} already exists", path.display()).into());
        }
        let mut file = BufWriter::new(NamedTempFile::new_in(
            path.parent().ok_or("expected a recording filename")?,
        )?);
        let legacy = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("rfm"));
        let magic = if legacy {
            if !controllers.is_empty() {
                return Err("legacy .rfm cannot pin controllers; use .rfr".into());
            }
            MAGIC
        } else if single_pad {
            RFR_V2
        } else if !layout.is_empty() {
            RFR_V3
        } else {
            RFR_MAGIC
        };
        file.write_all(magic)?;
        file.write_all(&content)?;
        let encoder = if legacy {
            None
        } else {
            file.write_all(&[ZSTD])?;
            file.write_all(&controllers)?;
            Some(blocks::Encoder::new()?)
        };
        let checksum = identity(&content, magic, &controllers);
        Ok(Self {
            file,
            encoder,
            steps: 0,
            path: path.to_owned(),
            checksum,
        })
    }

    /// Destination of the completed recording.
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn push(&mut self, frame: Frame) -> RecordingResult<()> {
        if self.steps == MAX_STEPS {
            return Err(format!("recording exceeds {MAX_STEPS} steps").into());
        }
        if let Some(encoder) = &mut self.encoder {
            encoder.push(&mut self.file, &frame.0)?;
        } else {
            self.file.write_all(&frame.0)?;
        }
        self.steps += 1;
        self.checksum.update(&frame.0);
        Ok(())
    }

    /// Verify the finalized temporary recording before making it visible at its destination.
    pub fn publish(
        mut self,
        steps: usize,
        verify: impl FnOnce(&Path) -> RecordingResult<()>,
    ) -> RecordingResult<()> {
        if steps == 0 {
            return Err("no input recorded: no frames ran".into());
        }
        if self.steps != steps as u64 {
            return Err("recording step count mismatch".into());
        }
        if let Some(encoder) = &mut self.encoder {
            encoder.flush(&mut self.file)?;
            self.file.write_all(&self.steps.to_le_bytes())?;
        }
        self.file.write_all(self.checksum.finalize().as_bytes())?;
        let file = self.file.into_inner()?;
        verify(file.path())?;
        file.persist_noclobber(&self.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v1_distinguishes_absent_and_empty_content() -> io::Result<()> {
        assert_eq!(content_id(None::<&[u8]>)?, *blake3::hash(&[]).as_bytes());
        assert_eq!(content_id(Some(&[][..]))?, *blake3::hash(&[1]).as_bytes());
        Ok(())
    }

    #[test]
    fn records_and_replays_four_players_in_v1_wire_order() -> RecordingResult<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("legacy.rfm");
        let id = content_id(Some(&b"rom"[..]))?;
        let mut recording = Recording::create(&path, id)?;
        let mut frame = Frame::default();
        frame.0[30..].copy_from_slice(&[0x34, 0x12, 1, 0, 0, 128, 255, 127, 255, 255]);
        assert_eq!(frame.joypad(3).0, 0x1234);
        recording.push(Frame::sample(&mut frame))?;
        recording.publish(1, |tmp| {
            assert!(!path.exists());
            let mut replay = Replay::open(tmp)?;
            replay.check_content(id)?;
            assert_eq!(replay.frames(), 1);
            assert_eq!(replay.read_frame()?, frame.0);
            Ok(())
        })?;
        let bytes = std::fs::read(path)?;
        assert_eq!(&bytes[..8], b"RFXINPT\x01");
        assert_eq!(&bytes[8..40], blake3::hash(b"\x01rom").as_bytes());
        assert_eq!(&bytes[40..80], &frame.0);
        assert_eq!(&bytes[80..], blake3::hash(&bytes[..80]).as_bytes());
        Ok(())
    }

    #[test]
    fn new_legacy_output_must_also_fit_in_rfr() -> RecordingResult<()> {
        let dir = tempfile::tempdir()?;
        let mut writer = Recording::create(&dir.path().join("new.rfm"), [0; 32])?;
        writer.steps = MAX_STEPS;
        assert!(writer.push(Frame::default()).is_err());
        Ok(())
    }

    #[test]
    fn failed_verification_does_not_publish() -> RecordingResult<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("legacy.rfm");
        let mut recording = Recording::create(&path, [0; 32])?;
        recording.push(Frame::default())?;
        let result = recording.publish(1, |_| Err("verification failed".into()));
        assert_eq!(result.unwrap_err().to_string(), "verification failed");
        assert!(!path.exists());
        Ok(())
    }
}
