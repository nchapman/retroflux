use retroflux_compare::capture::Capture as OutputCapture;
use retroflux_core::{Control, Device, Host, InputSource, Joypad};
use retroflux_libretro::{CoreError, LibretroSession, MemoryRegion};

use super::{AppResult, ByteDifference, Channel, Difference, Frame, rumble};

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
    output: OutputCapture,
    pub game_seconds: f64,
    feedback: Option<rumble::Feedback>,
    probe: Option<super::audio_probe::Clock>,
}

impl Capture {
    pub fn new(recording: bool, channels: &[Channel], audio_probe: bool) -> Self {
        Self {
            recording: recording.then(Frame::default),
            probe: audio_probe.then(Default::default),
            feedback: channels.contains(&Channel::Rumble).then(Default::default),
            ..Self::default()
        }
    }

    pub fn host(&mut self) -> Host<'_> {
        let mut host = self.output.host(match &mut self.recording {
            Some(frame) => frame,
            None => &mut self.input,
        });
        if let Some(feedback) = &mut self.feedback {
            host.av = feedback;
        } else if let Some(clock) = &mut self.probe {
            host.av = clock;
        }
        host
    }

    pub fn begin(&mut self, input: Frame) {
        if let Some(frame) = &mut self.recording {
            *frame = input;
        } else {
            self.input.0 = input.joypad(0).0;
        }
        // A mode change during this step sets the cadence for the next step.
        self.game_seconds += self.output.frame_seconds();
        self.output.begin();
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
        // Use the shared AV encoder even when feedback owns the host AV sink.
        if let Some(mode) = self.feedback.as_mut().and_then(|f| f.mode.take())
            && !self.output.host(&mut self.input).av.configure(mode)
        {
            return Err("invalid AV mode".into());
        }
        let output = self.output.finish()?;
        for (data_index, (&channel, value)) in channels.iter().zip(&mut data).enumerate() {
            *value = match channel {
                Channel::Video => Cow::Borrowed(output.video),
                Channel::Audio => Cow::Borrowed(output.audio),
                Channel::Av => Cow::Borrowed(match &self.probe {
                    Some(clock) => clock.bytes()?,
                    None => output.av.ok_or("missing AV mode")?,
                }),
                Channel::Rumble => {
                    if !session.rumble_available() {
                        unavailable |= 1 << data_index;
                    }
                    Cow::Borrowed(&self.feedback.as_ref().unwrap().levels)
                }
                Channel::Memory(_) => continue,
            };
        }
        Ok(Snapshot::Data {
            unavailable,
            data,
            screen: output.screen,
        })
    }
}

pub(super) fn difference(channel: Channel, a: &[u8], b: &[u8]) -> Difference {
    use retroflux_compare::Channel as Shared;
    let kind = match channel {
        Channel::Rumble => return rumble::difference(a, b),
        Channel::Video => Shared::Video,
        Channel::Audio => Shared::Audio,
        Channel::Av => Shared::Av,
        Channel::Memory(MemoryRegion::SystemRam) => Shared::System,
        Channel::Memory(MemoryRegion::VideoRam) => Shared::Vram,
        Channel::Memory(MemoryRegion::SaveRam) => Shared::Save,
        Channel::Memory(MemoryRegion::Rtc) => Shared::Rtc,
    };
    let diff = retroflux_compare::difference(kind, a, b).expect("different channel hashes");
    Difference {
        channel: channel.name(),
        byte: diff.byte.map(|byte| ByteDifference {
            offset: byte.offset,
            reference: byte.reference,
            candidate: byte.candidate,
        }),
        rumble: None,
        detail: diff.detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_time_follows_the_current_mode_across_rate_changes() {
        let mut capture = Capture::default();
        for fps in [50.0, 60.0] {
            assert!(capture.host().av.configure(retroflux_core::AvInfo {
                geometry: retroflux_core::Geometry {
                    width: 1,
                    height: 1,
                    aspect_ratio: None
                },
                frames_per_second: fps,
                sample_rate_hz: 48000.0,
            }));
            for _ in 0..fps as usize {
                capture.begin(Frame::default());
            }
        }
        assert!((capture.game_seconds - 2.0).abs() < 1e-10);
    }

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
