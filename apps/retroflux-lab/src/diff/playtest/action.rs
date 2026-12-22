//! A choice describes one complete snapshot, not changes to the previous input.
use retroflux_core::Button;

use super::{AppResult, Frame};

#[cfg(test)]
mod tests;

#[derive(Default)]
struct Pad {
    buttons: u16,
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
            let bit = 1 << control.parse::<Button>()? as usize;
            if self.buttons & bit != 0 {
                return Err(format!("duplicate button {control}").into());
            }
            self.buttons |= bit;
        }
        Ok(())
    }
}

pub(super) fn parse(name: &str) -> AppResult<Frame> {
    let mut frame = Frame::default();
    if name == "idle" {
        return Ok(frame);
    }
    let mut pads: [Pad; 4] = Default::default();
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
    for (pad, bytes) in pads.iter().zip(frame.0.as_chunks_mut::<10>().0) {
        bytes[..2].copy_from_slice(&pad.buttons.to_le_bytes());
        for (value, axis) in pad.axes.iter().zip(bytes[2..].as_chunks_mut::<2>().0) {
            *axis = value.unwrap_or_default().to_le_bytes();
        }
    }
    Ok(frame)
}
