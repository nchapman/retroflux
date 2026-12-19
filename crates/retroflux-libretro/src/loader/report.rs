use std::collections::BTreeMap;
use std::fmt::{self, Display};

use retroflux_core::{AvInfo, PixelFormat};
use retroflux_libretro_sys::{RETRO_DEVICE_ID_JOYPAD_MASK, RETRO_DEVICE_JOYPAD, environment_name};

const MAX_COMMANDS: usize = 256;

/// Aggregate evidence, not a prediction of compatibility. In particular a false
/// return can indicate a missing variable, unsupported command or rejected value.
/// We never record command payloads, file paths, input values or option choices.
#[derive(Default)]
pub struct CompatibilityReport {
    commands: BTreeMap<u32, [u64; 2]>,
    omitted: u64,
    pub(super) av: Option<(AvInfo, PixelFormat)>,
    pub(super) video: u64,
    pub(super) repeats: u64,
    pub(super) gpu_frames: u64,
    pub(super) transfer_time: std::time::Duration,
    pub(super) readbacks: u64,
    pub(super) samples: u64,
    pub(super) polls: u64,
    queries: u64,
    masks: u64,
    pub(super) descriptors: usize,
    pub(super) controllers: usize,
    pub(super) options: usize,
    pub(super) ram: Option<usize>,
    pub(super) rtc: Option<usize>,
    pub(super) state: Option<usize>,
}

impl CompatibilityReport {
    pub(super) fn command(&mut self, id: u32, accepted: bool) {
        if self.commands.len() >= MAX_COMMANDS && !self.commands.contains_key(&id) {
            self.omitted += 1;
            return;
        }
        self.commands.entry(id).or_default()[usize::from(accepted)] += 1;
    }

    pub(super) fn input(&mut self, device: u32, id: u32) {
        self.queries += 1;
        if device == RETRO_DEVICE_JOYPAD && id == RETRO_DEVICE_ID_JOYPAD_MASK {
            self.masks += 1;
        }
    }
}

impl Display for CompatibilityReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Compatibility report (observed calls; false includes rejected values and probes):"
        )?;
        for (&id, &[no, yes]) in &self.commands {
            let name = environment_name(id).unwrap_or("UNKNOWN");
            writeln!(f, "  {name} ({id:#x}): true={yes} false={no}")?;
        }
        if self.omitted != 0 {
            writeln!(f, "  Omitted requests: {}", self.omitted)?;
        }
        if let Some((av, format)) = self.av {
            writeln!(
                f,
                "  Last AV: {}x{} {format:?}, {} fps, {} Hz",
                av.geometry.width, av.geometry.height, av.frames_per_second, av.sample_rate_hz
            )?;
        }
        writeln!(
            f,
            "  Output: {} frames, {} repeats, {} stereo samples",
            self.video, self.repeats, self.samples
        )?;
        if self.gpu_frames + self.readbacks > 0 {
            writeln!(
                f,
                "  Transfer: {} GPU frames, {} readbacks, {:.3} ms/callback",
                self.gpu_frames,
                self.readbacks,
                self.transfer_time.as_secs_f64() * 1000.0
                    / (self.gpu_frames + self.readbacks) as f64
            )?;
        }
        writeln!(
            f,
            "  Input: {} polls, {} queries, {} joypad masks",
            self.polls, self.queries, self.masks
        )?;
        writeln!(
            f,
            "  Registrations: {} options, {} input descriptors, {} controller choices",
            self.options, self.descriptors, self.controllers
        )?;
        for (name, size) in [
            ("Save RAM", self.ram),
            ("RTC", self.rtc),
            ("State", self.state),
        ] {
            if let Some(size) = size {
                writeln!(f, "  {name}: {size} bytes")?;
            }
        }
        Ok(())
    }
}

#[test]
fn caps_distinct_ids_without_losing_counts_for_tracked_requests() {
    let mut report = CompatibilityReport::default();
    for id in 0..300 {
        report.command(id, false);
    }
    report.command(3, true);
    let summary = report.to_string();
    assert!(summary.contains("GET_CAN_DUPE (0x3): true=1 false=1"));
    assert!(summary.contains("Omitted requests: 44"));
}
