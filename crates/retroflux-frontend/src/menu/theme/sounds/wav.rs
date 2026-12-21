use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::time::Duration;

const MAX_BYTES: u64 = 2 * 1024 * 1024;
const MAX_FRAMES: usize = 192_000;

pub(super) struct Clip {
    pub rate: u32,
    pub frames: Vec<[f32; 2]>,
}

impl Clip {
    pub fn duration(&self) -> Duration {
        Duration::from_secs_f64(self.frames.len() as f64 / f64::from(self.rate))
    }
}

pub(super) fn load(path: &Path) -> Option<Clip> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_BYTES as usize {
        return None;
    }
    decode(&bytes)
}

fn word(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
}

// Art Book Next d772d07 includes signed 32-bit PCM, not float, and FLLR
// between fmt and data. Walk padded RIFF chunks within the actual file.
pub(super) fn decode(bytes: &[u8]) -> Option<Clip> {
    if bytes.get(..4)? != b"RIFF" {
        return None;
    }
    let riff = bytes.get(8..)?.get(..word(&bytes[4..])? as usize)?;
    if riff.get(..4)? != b"WAVE" {
        return None;
    }
    let mut chunks = &riff[4..];
    let mut format = None;
    let mut data = None;
    while !chunks.is_empty() {
        let id = chunks.get(..4)?;
        let size = word(&chunks[4..])? as usize;
        let (chunk, rest) = chunks[8..].split_at_checked(size)?;
        match id {
            b"fmt " => format = Some(chunk.get(..16)?),
            b"data" => data = Some(chunk),
            _ => (),
        }
        chunks = rest.get(size % 2..)?;
    }
    let fmt = format?;
    let data = data?;
    let field = |i| u16::from_le_bytes([fmt[i], fmt[i + 1]]);
    let channels = usize::from(field(2));
    let rate = word(&fmt[4..])?;
    let bits = field(14);
    if !matches!(channels, 1 | 2) || !(8_000..=192_000).contains(&rate) {
        return None;
    }
    let sample: fn(&[u8]) -> f32 = match (field(0), bits) {
        (1, 8) => |s| (f32::from(s[0]) - 128.) / 128.,
        (1, 16) => |s| f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.,
        // Pad the low byte: the 24-bit sign bit becomes bit 31.
        (1, 24) => |s| i32::from_le_bytes([0, s[0], s[1], s[2]]) as f32 / 2147483648.,
        (1, 32) => |s| i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2147483648.,
        (3, 32) => |s| f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
        _ => return None,
    };
    let width = usize::from(bits / 8);
    let stride = channels * width;
    let count = data.len() / stride;
    if usize::from(field(12)) != stride
        || !data.len().is_multiple_of(stride)
        || count == 0
        || count > MAX_FRAMES.min(rate as usize * 4)
    {
        return None;
    }
    let mut frames = Vec::with_capacity(count);
    for frame in data.chunks_exact(stride) {
        let pair = [sample(frame), sample(&frame[stride - width..])];
        if !pair.iter().all(|x| x.is_finite()) {
            return None;
        }
        frames.push(pair.map(|x| x.clamp(-1., 1.)));
    }
    Some(Clip { rate, frames })
}
