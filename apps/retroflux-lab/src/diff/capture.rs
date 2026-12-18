use retroflux_core::{
    AudioSink, AvInfo, AvSink, Control, Device, Host, InputSource, Joypad, StereoSample,
};
use retroflux_libretro::{CoreError, LibretroSession};
use retroflux_video::SoftwareVideo;

use super::{AppResult, ByteDifference, Channel, Difference, Frame};

// The coordinator advances this mask once per step, not once per poll. A
// difference in polling frequency must not shift the rest of the input script.
#[derive(Clone, Default)]
struct Pad(u16);

impl InputSource for Pad {
    fn poll(&mut self) {}
    fn supported_devices(&self) -> &[Device] {
        &[Device::Joypad]
    }
    fn max_users(&self) -> Option<u32> {
        Some(1)
    }
    fn joypad(&self, port: u32) -> Joypad {
        Joypad(if port == 0 { self.0 } else { 0 })
    }
    fn state(&self, port: u32, control: Control) -> i16 {
        i16::from(
            control.device == Device::Joypad
                && control.index == 0
                && control.id < 16
                && self.joypad(port).0 & (1 << control.id) != 0,
        )
    }
}

#[derive(Clone, Default)]
struct Audio {
    bytes: Vec<u8>,
    overflow: bool,
}

impl AudioSink for Audio {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        if samples.len() > (16 * 1024 * 1024 - self.bytes.len()) / 4 {
            self.overflow = true;
            return 0;
        }
        self.bytes.reserve(samples.len() * 4);
        for sample in samples {
            let [l0, l1] = sample.left.to_le_bytes();
            let [r0, r1] = sample.right.to_le_bytes();
            self.bytes.extend_from_slice(&[l0, l1, r0, r1]);
        }
        samples.len()
    }
}

#[derive(Clone, Default)]
struct Mode(Option<Vec<u8>>);

impl AvSink for Mode {
    fn configure(&mut self, info: AvInfo) -> bool {
        self.0 = Some(format!("{info:?}").into_bytes());
        true
    }
}

pub(super) enum Snapshot<'a> {
    Data {
        unavailable: u8,
        data: Vec<std::borrow::Cow<'a, [u8]>>,
        // Still visible on a skipped step, unlike the per-step video channel.
        screen: &'a [u8],
    },
    InvalidMemory {
        unavailable: u8,
        index: usize,
        reason: &'static str,
    },
}

#[derive(Clone, Default)]
pub(super) struct Capture {
    input: Pad,
    recording: Option<Frame>,
    audio: Audio,
    av: Mode,
    video: SoftwareVideo,
    presentations: usize,
    image: Vec<u8>,
}

impl Capture {
    pub fn new(recording: bool) -> Self {
        Self {
            recording: recording.then(Frame::default),
            ..Self::default()
        }
    }

    pub fn host(&mut self) -> Host<'_> {
        Host {
            input: match &mut self.recording {
                Some(frame) => frame,
                None => &mut self.input,
            },
            audio: &mut self.audio,
            video: &mut self.video,
            av: &mut self.av,
        }
    }

    pub fn begin(&mut self, input: Frame) {
        if let Some(frame) = &mut self.recording {
            *frame = input;
        } else {
            self.input.0 = input.joypad(0).0;
        }
        self.audio.bytes.clear();
    }

    pub fn snapshot<'a>(
        &'a mut self,
        session: &mut LibretroSession,
        channels: &[Channel],
    ) -> AppResult<Snapshot<'a>> {
        use std::borrow::Cow;
        let mut data = Vec::with_capacity(channels.len());
        let mut unavailable = 0;
        for (index, &channel) in channels.iter().enumerate() {
            if let Channel::Memory(region) = channel {
                let bytes = match session.read_memory(&mut self.host(), region) {
                    Ok(bytes) => bytes,
                    // The loader poisons the session on a bad block. Stop
                    // reading now, but let the coordinator report both sides.
                    Err(CoreError::Memory(_, reason)) => {
                        return Ok(Snapshot::InvalidMemory {
                            unavailable,
                            index,
                            reason,
                        });
                    }
                    Err(error) => return Err(error.into()),
                };
                if bytes.is_empty() {
                    unavailable |= 1 << index;
                }
                data.push(Cow::Owned(bytes));
            } else {
                data.push(Cow::Borrowed(&[][..]));
            }
        }
        if self.audio.overflow {
            return Err("audio exceeds 16 MiB in one step".into());
        }
        let count = self.video.presentations() - self.presentations;
        self.presentations += count;
        // Compare the final visible image, including a repeat of a prior frame,
        // not pitch padding, unused X bits, or the original packing format.
        if let Some((width, height, rgba)) = self.video.take_upload()? {
            self.image.clear();
            self.image.extend(width.to_le_bytes());
            self.image.extend(height.to_le_bytes());
            self.image.extend([0; 4]);
            self.image.extend(rgba);
        }
        if count > 0 {
            self.image[8..12].copy_from_slice(&u32::try_from(count)?.to_le_bytes());
        }
        for (&channel, value) in channels.iter().zip(&mut data) {
            *value = match channel {
                Channel::Video if count > 0 => Cow::Borrowed(&self.image),
                Channel::Audio => Cow::Borrowed(&self.audio.bytes),
                Channel::Av => Cow::Borrowed(self.av.0.as_deref().ok_or("missing AV mode")?),
                _ => continue,
            };
        }
        Ok(Snapshot::Data {
            unavailable,
            data,
            screen: &self.image,
        })
    }
}

pub(super) fn difference(channel: Channel, a: &[u8], b: &[u8]) -> Difference {
    let offset = a.iter().zip(b).position(|(x, y)| x != y);
    Difference {
        channel: channel.name(),
        byte: match (channel, offset) {
            (Channel::Memory(_), Some(offset)) => Some(ByteDifference {
                offset,
                reference: a[offset],
                candidate: b[offset],
            }),
            _ => None,
        },
        detail: detail(channel, a, b, offset),
    }
}

fn detail(channel: Channel, a: &[u8], b: &[u8], offset: Option<usize>) -> String {
    match channel {
        Channel::Av => format!(
            "{} vs {}",
            String::from_utf8_lossy(a),
            String::from_utf8_lossy(b)
        ),
        Channel::Video => {
            fn header(data: &[u8]) -> [u32; 3] {
                if data.is_empty() {
                    return [0; 3];
                }
                std::array::from_fn(|i| {
                    u32::from_le_bytes(data[4 * i..4 * i + 4].try_into().unwrap())
                })
            }
            let [w, h, n] = header(a);
            let [other_w, other_h, other_n] = header(b);
            if [w, h, n] != [other_w, other_h, other_n] {
                return format!(
                    "{w}x{h} ({n} presentations) vs {other_w}x{other_h} ({other_n} presentations)"
                );
            }
            let pixel = (offset.unwrap() - 12) / 4;
            let start = 12 + pixel * 4;
            let rgb = |bytes: &[u8]| {
                format!(
                    "#{:02x}{:02x}{:02x}",
                    bytes[start],
                    bytes[start + 1],
                    bytes[start + 2]
                )
            };
            format!(
                "pixel ({}, {}): {} vs {}",
                pixel % w as usize,
                pixel / w as usize,
                rgb(a),
                rgb(b)
            )
        }
        Channel::Audio => match offset {
            None => format!("{} vs {} stereo samples", a.len() / 4, b.len() / 4),
            Some(i) => {
                let sample = |bytes: &[u8]| {
                    i16::from_le_bytes(bytes[i / 2 * 2..i / 2 * 2 + 2].try_into().unwrap())
                };
                let side = if i % 4 < 2 { "left" } else { "right" };
                format!("sample {} {side}: {} vs {}", i / 4, sample(a), sample(b))
            }
        },
        Channel::Memory(_) => match offset {
            None => format!("{} vs {} bytes", a.len(), b.len()),
            Some(i) => format!("offset {i:#06x}: {:#04x} vs {:#04x}", a[i], b[i]),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_libretro::MemoryRegion;

    #[test]
    fn memory_length_alone_has_no_changed_byte() {
        let diff = difference(Channel::Memory(MemoryRegion::SaveRam), &[1], &[1, 2]);
        assert_eq!(diff.to_string(), "save: 1 vs 2 bytes");
        assert_eq!(
            serde_json::json!(diff),
            serde_json::json!({"channel": "save"})
        );
    }
}
