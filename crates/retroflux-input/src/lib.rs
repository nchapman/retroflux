//! Physical controls mapped onto virtual ports, plus device-free replay.

mod gamepads;
mod live;

pub use gamepads::Gamepads;
pub use live::{Bindings, Button, Keyboard, LiveInput, PLAYERS, Pad};

use std::collections::{HashMap, VecDeque};

use retroflux_core::{Control, InputSource};

pub type Snapshot = HashMap<(u32, Control), i16>;

/// Each poll consumes one snapshot. Missing controls and exhausted scripts are neutral.
#[derive(Default)]
pub struct ScriptedInput {
    current: Snapshot,
    pending: VecDeque<Snapshot>,
}

impl ScriptedInput {
    pub fn push(&mut self, snapshot: Snapshot) {
        self.pending.push_back(snapshot);
    }
}

impl InputSource for ScriptedInput {
    fn poll(&mut self) {
        self.current = self.pending.pop_front().unwrap_or_default();
    }

    fn state(&self, port: u32, control: Control) -> i16 {
        self.current.get(&(port, control)).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use retroflux_core::Device;

    use super::*;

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
