use retroflux_compare::capture::Capture as OutputCapture;
use retroflux_core::{Control, Device, Host, InputSource, Joypad};
use retroflux_libretro::{CoreError, LibretroSession, MemoryRegion};

use super::{AppResult, ByteDifference, Channel, Difference, Frame, RumbleDifference};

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
    probe: Option<super::audio_probe::Clock>,
}

impl Capture {
    pub fn new(recording: bool, channels: &[Channel], audio_probe: bool) -> AppResult<Self> {
        let rumble = channels.contains(&Channel::Rumble);
        if audio_probe && rumble {
            return Err("the audio probe replaces the AV sink and cannot capture rumble".into());
        }
        Ok(Self {
            recording: recording.then(Frame::default),
            probe: audio_probe.then(Default::default),
            output: OutputCapture::with_rumble(rumble),
            ..Self::default()
        })
    }

    pub fn host(&mut self) -> Host<'_> {
        let mut host = self.output.host(match &mut self.recording {
            Some(frame) => frame,
            None => &mut self.input,
        });
        if let Some(clock) = &mut self.probe {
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
                    Cow::Borrowed(output.rumble.ok_or("rumble not enabled")?)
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
        Channel::Rumble => Shared::Rumble,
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
        rumble: diff.rumble.map(|change| RumbleDifference {
            port: change.port,
            motor: change.motor,
            reference: change.reference,
            candidate: change.candidate,
        }),
        detail: diff.detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_probe_cannot_silently_mask_motor_output() {
        assert!(Capture::new(true, &[Channel::Audio, Channel::Av], true).is_ok());
        assert!(Capture::new(true, &[Channel::Audio, Channel::Rumble], true).is_err());
    }

    #[test]
    fn game_time_follows_the_current_mode_across_rate_changes() {
        let mut capture = Capture::new(true, &[Channel::Av, Channel::Rumble], false).unwrap();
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
        assert_eq!(capture.output.finish().unwrap().configurations, 2);
        assert!((capture.game_seconds - 2.0).abs() < 1e-10);
    }

    #[test]
    fn rumble_json_reports_the_first_motor_from_a_worker_summary() {
        let mut levels = [0; 32];
        levels[6..8].copy_from_slice(&u16::MAX.to_le_bytes());
        levels[8] = 1;
        let diff = difference(Channel::Rumble, &levels, &[0; 32]);
        assert_eq!(
            serde_json::json!(diff),
            serde_json::json!({"channel":"rumble", "port":1, "motor":"strong", "reference":65535, "candidate":0})
        );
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
