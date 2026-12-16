use gilrs::{Axis, Button as Physical, GamepadId, Gilrs};

use crate::{Button, PLAYERS, Pad};

/// A single device context for the lifetime of windowed playback.
pub struct Gamepads {
    devices: Gilrs,
    slots: [Option<GamepadId>; PLAYERS],
    connected: Vec<GamepadId>,
}

impl Gamepads {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            devices: Gilrs::new().map_err(|e| e.to_string())?,
            slots: [None; PLAYERS],
            connected: Vec::new(),
        })
    }

    pub fn sample(&mut self) -> [Pad; PLAYERS] {
        // next_event updates gilrs' cached buttons and axes, including D-pad
        // conversion, trigger thresholds and device-specific stick dead zones.
        while self.devices.next_event().is_some() {}
        self.devices.inc();
        self.connected.clear();
        self.connected
            .extend(self.devices.gamepads().map(|(id, _)| id));
        assign(&mut self.slots, &self.connected);
        self.slots.map(|slot| {
            slot.and_then(|id| self.devices.connected_gamepad(id))
                .map(|pad| read_pad(|button| pad.is_pressed(button), |axis| pad.value(axis)))
                .unwrap_or_default()
        })
    }
}

// Preserve surviving players even when the OS reorders its enumeration.
fn assign<T: Eq + Copy>(slots: &mut [Option<T>; PLAYERS], connected: &[T]) {
    for slot in slots.iter_mut() {
        if slot.is_some_and(|id| !connected.contains(&id)) {
            *slot = None;
        }
    }
    for &id in connected {
        if !slots.contains(&Some(id))
            && let Some(free) = slots.iter_mut().find(|s| s.is_none())
        {
            *free = Some(id);
        }
    }
}

fn read_pad(pressed: impl Fn(Physical) -> bool, value: impl Fn(Axis) -> f32) -> Pad {
    let buttons = Button::ALL.map(|button| {
        pressed(match button {
            Button::B => Physical::South,
            Button::A => Physical::East,
            Button::X => Physical::North,
            Button::Y => Physical::West,
            Button::Select => Physical::Select,
            Button::Start => Physical::Start,
            Button::Up => Physical::DPadUp,
            Button::Down => Physical::DPadDown,
            Button::Left => Physical::DPadLeft,
            Button::Right => Physical::DPadRight,
            Button::L => Physical::LeftTrigger,
            Button::R => Physical::RightTrigger,
            Button::L2 => Physical::LeftTrigger2,
            Button::R2 => Physical::RightTrigger2,
            Button::L3 => Physical::LeftThumb,
            Button::R3 => Physical::RightThumb,
        })
    });
    // gilrs normalizes Y to positive up. The virtual controller is positive down.
    let stick = |x, y| [axis(value(x)), axis(-value(y))];
    Pad {
        buttons,
        sticks: [
            stick(Axis::LeftStickX, Axis::LeftStickY),
            stick(Axis::RightStickX, Axis::RightStickY),
        ],
    }
}

fn axis(value: f32) -> i16 {
    if !value.is_finite() {
        return 0;
    }
    // The saturating cast maps positive full travel to 32767, negative to -32768.
    (value * 32768.0).round() as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_slots_are_reused_without_renumbering_survivors() {
        let mut slots = [None; PLAYERS];
        assign(&mut slots, &[11, 22]);
        assign(&mut slots, &[22]);
        assert_eq!(slots, [None, Some(22), None, None]);
        assign(&mut slots, &[33, 44, 22, 55, 66]);
        assert_eq!(slots, [Some(33), Some(22), Some(44), Some(55)]);
        assign(&mut slots, &[66, 33, 55, 44]);
        assert_eq!(slots, [Some(33), Some(66), Some(44), Some(55)]);
        assign(&mut slots, &[]);
        assert_eq!(slots, [None; PLAYERS]);
    }

    #[test]
    fn physical_positions_and_stick_signs_match_virtual_controls() {
        let pad = read_pad(
            |b| {
                matches!(
                    b,
                    Physical::South | Physical::West | Physical::LeftTrigger2 | Physical::DPadRight
                )
            },
            |a| match a {
                Axis::LeftStickX => -0.5,
                Axis::LeftStickY => 1.0,
                Axis::RightStickX => 1.0,
                Axis::RightStickY => -0.25,
                _ => unreachable!(),
            },
        );
        assert_eq!(pad.sticks, [[-16384, i16::MIN], [i16::MAX, 8192]]);
        assert_eq!(
            pad.buttons,
            Button::ALL.map(|b| matches!(b, Button::B | Button::Y | Button::L2 | Button::Right))
        );
        assert_eq!(axis(f32::NAN), 0);
        assert_eq!(axis(0.0), 0);
    }
}
