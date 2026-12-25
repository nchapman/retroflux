//! Recording-driven traces. Input is sampled once per frontend step, not per fetch.

use std::io::{self, Write};
use std::path::Path;

use super::{Format, Model, Record, TraceHeader, TraceWriter, invalid};
use retroflux_recording::{Replay, content_id};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    /// Verified logical input checksum across all players and steps.
    pub checksum: [u8; 32],
    /// One-based first step to trace. Earlier steps still run.
    pub first: u32,
    pub frames: u32,
}

impl Window {
    pub(super) fn validate(self) -> io::Result<()> {
        if self.first == 0 || self.first > self.frames {
            return Err(invalid("starting frame is outside the input recording"));
        }
        Ok(())
    }
}

/// Player one's Game Boy inputs and the verified recording's trace identity.
pub struct Recording {
    window: Window,
    rom_hash: [u8; 32],
    buttons: Vec<u8>,
}

impl Recording {
    /// Map inputs with the pinned Gambatte defaults.
    pub fn open(path: &Path, rom: &[u8], first: u32) -> io::Result<Self> {
        let mut turbo = [0; 2];
        Self::open_with_mapper(path, rom, first, |mask| map_buttons(mask, &mut turbo))
    }

    /// Verify the recording, ROM and one-based start, then map player one's raw
    /// virtual joypad mask once per step in order, including all pre-roll.
    /// Return the Game Boy bits described by [`Self::buttons`]. The trace
    /// identifies the original recording, not the mapped bytes.
    pub fn open_with_mapper(
        path: &Path,
        rom: &[u8],
        first: u32,
        mut mapper: impl FnMut(u16) -> u8,
    ) -> io::Result<Self> {
        let mut replay = Replay::open(path)?;
        replay.check_controllers(false)?;
        replay.check_content(content_id(Some(rom))?)?;
        if replay.frames() > 10_000_000 {
            return Err(invalid("trace input exceeds 10 million frames"));
        }
        let window = Window {
            checksum: replay.checksum(),
            first,
            frames: replay.frames() as u32,
        };
        window.validate()?;
        let mut buttons = Vec::with_capacity(window.frames as usize);
        for _ in 0..window.frames {
            let frame = replay.read_frame()?;
            buttons.push(mapper(u16::from_le_bytes([frame[0], frame[1]])));
        }
        Ok(Self {
            window,
            rom_hash: *blake3::hash(rom).as_bytes(),
            buttons,
        })
    }

    /// All steps, including pre-roll. Bits 0..7: A B Select Start Right Left Up Down.
    pub fn buttons(&self) -> &[u8] {
        &self.buttons
    }

    pub fn header(&self, format: Format, model: Model, count: u32) -> TraceHeader {
        TraceHeader {
            format,
            model,
            count,
            rom_hash: self.rom_hash,
            recording: Some(self.window),
        }
    }
}

fn map_buttons(mask: u16, turbo: &mut [u8; 2]) -> u8 {
    let mut buttons = 0;
    for (bit, source) in [8, 0, 2, 3, 7, 6, 4, 5].into_iter().enumerate() {
        if mask & (1 << source) != 0 {
            buttons |= 1 << bit;
        }
    }
    // Opposing directions cancel. X/Y repeat A/B for two steps on, two off.
    for pair in [0x30, 0xc0] {
        if buttons & pair == pair {
            buttons &= !pair;
        }
    }
    for (i, source) in [9, 1].into_iter().enumerate() {
        if mask & (1 << source) == 0 {
            turbo[i] = 0;
        } else {
            if turbo[i] < 2 {
                buttons |= 1 << i;
            }
            turbo[i] = (turbo[i] + 1) % 4;
        }
    }
    buttons
}

/// Native writer for both recording-driven trace kinds. Supply the original step number
/// and CPU time since power-on's first fetch, even when omitting a prefix.
pub struct Writer<W>(TraceWriter<W>);

impl<W: Write> Writer<W> {
    pub fn new(
        out: W,
        recording: &Recording,
        format: Format,
        model: Model,
        count: u32,
    ) -> io::Result<Self> {
        TraceWriter::new(out, recording.header(format, model, count)).map(Self)
    }

    pub fn push(&mut self, frame: u32, record: Record) -> io::Result<()> {
        self.0.push_frame(Some(frame), record)
    }

    pub fn finish(self) -> io::Result<W> {
        self.0.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn maps_virtual_controls_and_resets_turbo_on_release() {
        for (bit, expected) in [2, 2, 4, 8, 64, 128, 32, 16, 1, 1, 0, 0, 0, 0, 0, 0]
            .into_iter()
            .enumerate()
        {
            assert_eq!(map_buttons(1 << bit, &mut [0; 2]), expected);
        }
        assert_eq!(map_buttons(0xf0, &mut [0; 2]), 0);
        let mut turbo = [0; 2];
        let steps = [0x200, 0x202, 0x202, 0x202, 0x202, 0, 0x202];
        assert_eq!(
            steps.map(|mask| map_buttons(mask, &mut turbo)),
            [1, 3, 2, 0, 1, 0, 3]
        );
    }
}
