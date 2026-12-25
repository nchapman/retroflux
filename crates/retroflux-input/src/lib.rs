//! Physical controls mapped onto virtual ports, plus device-free replay.

#[cfg(feature = "gamepads")]
mod gamepads;
mod live;

#[cfg(feature = "gamepads")]
pub use gamepads::Gamepads;
pub use live::{Bindings, Button, Keyboard, LiveInput, PLAYERS, Pad, StickDpad, Trigger};

use std::collections::{HashMap, VecDeque};

use retroflux_core::{Control, Device, InputSource};

pub type Snapshot = HashMap<(u32, Control), i16>;

/// Each poll consumes one snapshot. Missing controls and exhausted scripts are neutral.
#[derive(Default)]
pub struct ScriptedInput {
    highest_port: u32,
    current: Snapshot,
    pending: VecDeque<Snapshot>,
}

impl ScriptedInput {
    pub fn push(&mut self, snapshot: Snapshot) {
        // Preserve live replay's port range, but never hide a higher scripted port.
        for &(port, _) in snapshot.keys() {
            self.highest_port = self.highest_port.max(port);
        }
        self.pending.push_back(snapshot);
    }
}

impl InputSource for ScriptedInput {
    fn supported_devices(&self) -> &[Device] {
        &[
            Device::Joypad,
            Device::Analog,
            Device::Mouse,
            Device::Keyboard,
            Device::Pointer,
            Device::LightGun,
        ]
    }

    fn max_users(&self) -> Option<u32> {
        self.highest_port
            .checked_add(1)
            .map(|n| n.max(PLAYERS as u32))
    }

    fn poll(&mut self) {
        self.current = self.pending.pop_front().unwrap_or_default();
    }

    fn state(&self, port: u32, control: Control) -> i16 {
        self.current.get(&(port, control)).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_can_address_any_device_and_extend_the_live_port_range() {
        let mut input = ScriptedInput::default();
        assert_eq!(input.max_users(), Some(PLAYERS as u32));
        assert!(input.supported_devices().contains(&Device::Keyboard));
        let key = Control {
            device: Device::Keyboard,
            index: 0,
            id: 1,
        };
        input.push(Snapshot::from([((7, key), 1)]));
        assert_eq!(input.max_users(), Some(8));
        input.poll();
        assert_eq!(input.state(7, key), 1);
        input.push(Snapshot::from([((u32::MAX, key), 1)]));
        assert_eq!(input.max_users(), None);
    }

    #[test]
    fn queries_distinguish_port_device_index_and_control() {
        let left = Control {
            device: Device::Analog,
            index: 0,
            id: 0,
        };
        let right = Control { index: 1, ..left };
        let mut input = ScriptedInput::default();
        input.push(Snapshot::from([((0, left), 42), ((0, right), -42)]));

        input.poll();
        assert_eq!(input.state(0, left), 42);
        assert_eq!(input.state(0, right), -42);
        assert_eq!(input.state(1, left), 0);
        assert_eq!(input.state(0, Control { id: 1, ..left }), 0);
        assert_eq!(
            input.state(
                0,
                Control {
                    device: Device::Joypad,
                    ..left
                }
            ),
            0
        );
    }

    #[test]
    fn virtual_buttons_match_joypad_bits_across_polls() {
        use super::Button;
        let mut input = ScriptedInput::default();
        input.push(
            [
                ((1, Button::A.control()), 1),
                ((1, Button::R3.control()), 1),
            ]
            .into(),
        );
        input.poll();
        let pad = input.joypad(1);
        assert_eq!(pad.0, 0x8100);
        assert!(pad.pressed(Button::R3));
        assert!(!pad.pressed(Button::B));
        assert_eq!(input.joypad(0).0, 0);
        input.poll();
        assert_eq!(input.joypad(1).0, 0);
    }

    #[test]
    fn polling_advances_the_script_and_releases_stale_controls() {
        let key = Control {
            device: Device::Keyboard,
            index: 0,
            id: 1,
        };
        let mut input = ScriptedInput::default();
        input.push(Snapshot::from([((0, key), 1)]));
        assert_eq!(input.state(0, key), 0);
        input.poll();
        assert_eq!(input.state(0, key), 1);
        assert_eq!(input.state(0, key), 1);
        input.poll();
        assert_eq!(input.state(0, key), 0);
    }
}
