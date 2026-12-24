//! Complete controller snapshots with optional fresh button presses.
use retroflux_core::Button;

use super::{AppResult, Frame};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Gesture {
    lead: Frame,
    lead_frames: u32,
    down: Frame,
    sustained: Frame,
    end: Frame,
}

impl Gesture {
    pub fn new(name: &str, hold: u32) -> AppResult<Self> {
        // An optional burst of taps shares the same turn as the final chord.
        let (lead, lead_frames, chord) = if let Some((prefix, chord)) = name.split_once('>') {
            let (button, count) = prefix.split_once('*').ok_or("expected button*N>chord")?;
            if button.contains(['+', '=', '!', '~']) || button == "idle" {
                return Err("tap burst requires one digital button".into());
            }
            let count = count
                .parse::<u32>()
                .map_err(|_| "expected a positive tap count")?;
            if count == 0 || count > hold.saturating_sub(2) / 2 {
                return Err("tap burst must leave room for a release and final chord".into());
            }
            (parse(button)?, 2 * count + 1, chord)
        } else {
            (Frame::default(), 0, name)
        };
        let hold = hold - lead_frames;
        let pads = parse_pads(chord)?;
        let mut down = Frame::default();
        for (pad, bytes) in pads.iter().zip(down.0.as_chunks_mut::<10>().0) {
            if pad.fresh != 0 && hold < 3 {
                return Err("fresh presses require --hold of at least 3".into());
            }
            bytes[..2].copy_from_slice(&pad.buttons.to_le_bytes());
            for (value, axis) in pad.axes.iter().zip(bytes[2..].as_chunks_mut::<2>().0) {
                *axis = value.unwrap_or_default().to_le_bytes();
            }
        }
        let mut sustained = down;
        for (pad, bytes) in pads.iter().zip(sustained.0.as_chunks_mut::<10>().0) {
            bytes[..2].copy_from_slice(&(pad.buttons & !pad.tap).to_le_bytes());
        }
        let mut end = down;
        for (pad, bytes) in pads.iter().zip(end.0.as_chunks_mut::<10>().0) {
            bytes[..2].copy_from_slice(&(pad.buttons & !pad.fresh).to_le_bytes());
        }
        // A single tap followed by neutral is also spelled button~.
        if lead_frames == 3 && down == Frame::default() {
            return Ok(Self {
                lead: Frame::default(),
                lead_frames: 0,
                down: lead,
                sustained,
                end,
            });
        }
        Ok(Self {
            lead,
            lead_frames,
            down,
            sustained,
            end,
        })
    }

    pub fn held(self, previous: Frame) -> bool {
        self.lead_frames == 0 && self.down == self.end && self.down == previous
    }

    pub fn frames(self, previous: Frame, hold: u32) -> impl Iterator<Item = Frame> {
        // Taps are always up on frame one, even if previously released.
        let hold = hold - self.lead_frames;
        let previous = if self.lead_frames == 0 {
            previous
        } else {
            Frame::default()
        };
        let mut first = self.sustained;
        // Release only marked buttons that were already down, including at
        // the end of a prefix. Unmarked buttons and stick axes never flicker.
        if self.down != self.end {
            for (i, byte) in first.0.iter_mut().enumerate() {
                *byte &= !previous.0[i] | self.end.0[i];
            }
        }
        let burst = (0..self.lead_frames).map(move |i| {
            if i % 2 == 1 {
                self.lead
            } else {
                Frame::default()
            }
        });
        burst.chain((0..hold).map(move |i| match i {
            0 => first,
            _ if i == hold - 1 => self.end,
            1 => self.down,
            _ => self.sustained,
        }))
    }
}

#[derive(Default)]
struct Pad {
    buttons: u16,
    fresh: u16,
    tap: u16,
    // Explicit zero still counts as an assignment.
    axes: [Option<i16>; 4],
}

impl Pad {
    fn assign(&mut self, control: &str) -> AppResult<()> {
        if let Some((axis, value)) = control.split_once('=') {
            let index = ["lx", "ly", "rx", "ry"]
                .iter()
                .position(|name| name.eq_ignore_ascii_case(axis))
                .ok_or_else(|| format!("unknown axis {axis:?}; expected lx, ly, rx or ry"))?;
            let value = value
                .parse::<i16>()
                .map_err(|_| format!("expected an integer from -32768 to 32767 in {control:?}"))?;
            if let Some(previous) = self.axes[index] {
                let problem = if previous == value {
                    "duplicate"
                } else {
                    "conflicting"
                };
                return Err(format!("{problem} assignment for axis {axis}").into());
            }
            self.axes[index] = Some(value);
        } else {
            let button = control.strip_suffix(['!', '~']).unwrap_or(control);
            let bit = 1 << button.parse::<Button>()? as usize;
            if self.buttons & bit != 0 {
                return Err(format!("duplicate button {control}").into());
            }
            self.buttons |= bit;
            if button != control {
                self.fresh |= bit;
                if control.ends_with('~') {
                    self.tap |= bit;
                }
            }
        }
        Ok(())
    }
}

pub(super) fn parse(name: &str) -> AppResult<Frame> {
    Ok(Gesture::new(name, 1)?.down)
}

fn parse_pads(name: &str) -> AppResult<[Pad; 4]> {
    let mut pads: [Pad; 4] = Default::default();
    if name == "idle" {
        return Ok(pads);
    }
    for term in name.split('+') {
        let (port, control) = term.split_once(':').unwrap_or(("p1", term));
        let index = match port.as_bytes() {
            [b'p' | b'P', digit @ b'1'..=b'4'] => usize::from(digit - b'1'),
            _ => return Err(format!("invalid port {port:?} in {name:?}; expected p1–p4").into()),
        };
        pads[index]
            .assign(control)
            .map_err(|err| format!("{err} in choice {name:?}"))?;
    }
    Ok(pads)
}
