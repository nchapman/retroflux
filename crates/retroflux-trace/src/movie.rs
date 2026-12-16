//! Verified, streaming reader for Retroflux input movies (docs/movies.md).
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

pub const MAGIC: &[u8; 8] = b"RFXINPT\x01";
pub const FRAME_BYTES: usize = 40;
const HEADER: u64 = 8 + 32;
const FOOTER: u64 = 32;

pub struct Replay {
    input: BufReader<File>,
    content: [u8; 32],
    pub checksum: [u8; 32],
    pub frames: u64,
}

impl Replay {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
        let size = file.metadata()?.len();
        if size <= HEADER + FOOTER || !(size - HEADER - FOOTER).is_multiple_of(FRAME_BYTES as u64) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "empty or invalid input recording length",
            ));
        }
        let mut magic = [0; 8];
        file.read_exact(&mut magic)?;
        if magic != *MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not a Retroflux input recording v1",
            ));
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
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "input recording checksum mismatch",
            ));
        }
        file.seek(SeekFrom::Start(HEADER))?;
        Ok(Self {
            input: BufReader::new(file),
            content,
            checksum,
            frames: (size - HEADER - FOOTER) / FRAME_BYTES as u64,
        })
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
        let mut frame = [0; FRAME_BYTES];
        self.input.read_exact(&mut frame)?;
        Ok(frame)
    }
}
