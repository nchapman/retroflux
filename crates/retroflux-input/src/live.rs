use std::cell::Cell;
use std::collections::HashSet;
use std::hash::Hash;

use retroflux_core::{Control, Device, InputSource};

use crate::Snapshot;

pub const PLAYERS: usize = 4;

pub use retroflux_core::Button;

/// One physical pad normalized to the default button layout, before rebinding.
/// Sticks are left then right, each with X (right positive) and Y (down positive).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pad {
    pub buttons: [bool; 16],
    /// L2 and R2 travel (0..=32767), independent of the digital press threshold.
    pub triggers: [i16; 2],
    pub sticks: [[i16; 2]; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Left,
    Right,
}

pub(crate) fn trigger_pressure(value: f32) -> i16 {
    if value.is_finite() {
        (value.clamp(0.0, 1.0) * f32::from(i16::MAX)).round() as i16
    } else {
        0
    }
}

impl Pad {
    /// Sample a unipolar axis (0 released, 1 fully down) without a driver-supplied
    /// press state. Merge any separate digital buttons after sampling the axes.
    pub fn set_trigger_axis(&mut self, trigger: Trigger, value: f32) {
        let button = match trigger {
            Trigger::Left => Button::L2,
            Trigger::Right => Button::R2,
        };
        let pressure = trigger_pressure(value);
        self.triggers[trigger as usize] = pressure;
        self.buttons[button as usize] = pressure > i16::MAX / 2;
    }
}

/// One player's mappings. The application provides the physical keyboard key
/// type, so replay and controller code need no window-system dependency.
#[derive(Clone, Debug)]
pub struct Bindings<K> {
    keys: [Option<K>; 16],
    buttons: [Option<Button>; 16],
}

impl<K> Default for Bindings<K> {
    fn default() -> Self {
        Self {
            keys: [const { None }; 16],
            buttons: Button::ALL.map(Some),
        }
    }
}

impl<K: Eq> Bindings<K> {
    pub fn bind_key(&mut self, target: Button, key: Option<K>) {
        replace(&mut self.keys, target, key);
    }

    pub fn bind_pad(&mut self, target: Button, source: Option<Button>) {
        replace(&mut self.buttons, target, source);
    }
}

// Moving a physical input should not silently fire its original action too.
fn replace<T: Eq>(map: &mut [Option<T>; 16], target: Button, source: Option<T>) {
    if source.is_some()
        && let Some(old) = map.iter_mut().find(|slot| **slot == source)
    {
        *old = None;
    }
    map[target as usize] = source;
}

/// Pending keyboard state. Send complete snapshots across an event-loop boundary
/// so coalescing a key release or focus loss cannot leave a stuck button.
#[derive(Clone)]
pub struct Keyboard<K> {
    held: HashSet<K>,
    focused: bool,
}

impl<K> Default for Keyboard<K> {
    fn default() -> Self {
        Self {
            held: HashSet::new(),
            focused: true,
        }
    }
}

impl<K: Eq + Hash> Keyboard<K> {
    pub fn key(&mut self, key: K, pressed: bool) {
        if self.focused && pressed {
            self.held.insert(key);
        } else {
            self.held.remove(&key);
        }
    }

    pub fn focus(&mut self, focused: bool) {
        self.focused = focused;
        if !focused {
            self.held.clear();
        }
    }
}

/// Automatic mappings yield to stick-aware cores. Forced mappings reserve
/// just the chosen stick for directions, leaving the other analog controls live.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StickDpad {
    #[default]
    Off,
    Left,
    Right,
    ForceLeft,
    ForceRight,
}

impl StickDpad {
    fn mapping(self, requested: bool) -> Option<(usize, bool)> {
        match self {
            Self::Left if !requested => Some((0, false)),
            Self::Right if !requested => Some((1, false)),
            Self::ForceLeft => Some((0, true)),
            Self::ForceRight => Some((1, true)),
            _ => None,
        }
    }
}

/// Physical changes are pending until the core polls. No operating-system
/// functions are called from the input callbacks.
pub struct LiveInput<K> {
    bindings: [Bindings<K>; PLAYERS],
    keyboard: Keyboard<K>,
    pads: [Pad; PLAYERS],
    current: Snapshot,
    stick_dpad: [StickDpad; PLAYERS],
    stick_requested: [Cell<bool>; PLAYERS],
}

impl<K: Eq + Hash> LiveInput<K> {
    pub fn new(bindings: [Bindings<K>; PLAYERS]) -> Self {
        Self {
            bindings,
            keyboard: Keyboard::default(),
            pads: [Pad::default(); PLAYERS],
            current: Snapshot::new(),
            stick_dpad: Default::default(),
            stick_requested: Default::default(),
        }
    }

    /// Whether any player currently binds this key to a controller button.
    pub fn uses_key(&self, key: &K) -> bool {
        self.bindings
            .iter()
            .any(|player| player.keys.iter().flatten().any(|k| k == key))
    }

    pub fn key(&mut self, key: K, pressed: bool) {
        self.keyboard.key(key, pressed);
    }

    pub fn set_keyboard(&mut self, keyboard: Keyboard<K>) {
        self.keyboard = keyboard;
        if !self.keyboard.focused {
            self.pads = [Pad::default(); PLAYERS];
        }
    }

    /// Read the gameplay map independently of the host's menu controls.
    pub fn pad_bindings(&self, port: usize) -> &[Option<Button>; 16] {
        &self.bindings[port].buttons
    }

    pub fn bind_pad(&mut self, port: usize, target: Button, source: Option<Button>) {
        self.bindings[port].bind_pad(target, source);
    }

    pub fn set_stick_dpad(&mut self, port: usize, mode: StickDpad) {
        self.stick_dpad[port] = mode;
    }

    pub fn set_pads(&mut self, pads: [Pad; PLAYERS]) {
        if self.keyboard.focused {
            self.pads = pads;
        }
    }

    pub fn focus(&mut self, focused: bool) {
        self.keyboard.focus(focused);
        if !focused {
            self.pads = [Pad::default(); PLAYERS];
        }
    }

    /// Clone this after a poll to replay the same responses with `ScriptedInput`.
    pub fn snapshot(&self) -> &Snapshot {
        &self.current
    }
}

impl<K: Eq + Hash> InputSource for LiveInput<K> {
    fn supported_devices(&self) -> &[Device] {
        &[Device::Joypad, Device::Analog]
    }

    fn max_users(&self) -> Option<u32> {
        Some(PLAYERS as u32)
    }

    fn poll(&mut self) {
        self.current.clear();
        for (port, (bindings, pad)) in self.bindings.iter().zip(&self.pads).enumerate() {
            let mut record = |device, index, id, value| {
                if value != 0 {
                    self.current
                        .insert((port as u32, Control { device, index, id }), value);
                }
            };
            for button in Button::ALL {
                let i = button as usize;
                let key = bindings.keys[i]
                    .as_ref()
                    .is_some_and(|k| self.keyboard.held.contains(k));
                let source = bindings.buttons[i];
                let pressed = source.is_some_and(|b| pad.buttons[b as usize]);
                if key || pressed {
                    record(Device::Joypad, 0, i as u32, 1);
                }
                // Pressure follows the physical binding, even below the digital threshold.
                let travel = match source {
                    Some(Button::L2) => pad.triggers[0],
                    Some(Button::R2) => pad.triggers[1],
                    _ => 0,
                };
                if key || (pressed && travel <= 0) {
                    record(Device::Analog, 2, i as u32, i16::MAX);
                } else if travel > 0 {
                    record(Device::Analog, 2, i as u32, travel);
                }
            }
            let mapping = self.stick_dpad[port].mapping(self.stick_requested[port].get());
            if let Some((stick, _)) = mapping {
                let [x, y] = pad.sticks[stick];
                const HALF: i16 = i16::MAX / 2;
                for (button, pressed) in [
                    (Button::Left, x < -HALF),
                    (Button::Right, x > HALF),
                    (Button::Up, y < -HALF),
                    (Button::Down, y > HALF),
                ] {
                    if pressed {
                        record(Device::Joypad, 0, button as u32, 1);
                    }
                }
            }
            for (stick, axes) in pad.sticks.iter().enumerate() {
                if mapping == Some((stick, true)) {
                    continue;
                }
                for (axis, &value) in axes.iter().enumerate() {
                    record(Device::Analog, stick as u32, axis as u32, value);
                }
            }
        }
    }

    fn state(&self, port: u32, control: Control) -> i16 {
        // RetroArch 69a4f0e input_driver.c:6497–6502. Take effect at
        // the next poll so the current snapshot stays replayable.
        if control.device == Device::Analog
            && control.index < 2
            && control.id < 2
            && let Some(requested) = self.stick_requested.get(port as usize)
        {
            requested.set(true);
        }
        self.current.get(&(port, control)).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn stick_mapping_is_per_port_and_only_stick_queries_disable_automatic_conversion() {
        let mut input = LiveInput::<()>::new(Default::default());
        let mut pads = [Pad::default(); PLAYERS];
        for pad in &mut pads {
            pad.sticks = [[i16::MIN, 16384], [i16::MAX, -16383]];
            pad.buttons[Button::Up as usize] = true;
        }
        input.set_pads(pads);
        input.set_stick_dpad(0, StickDpad::Left);
        input.set_stick_dpad(1, StickDpad::Right);
        input.set_stick_dpad(2, StickDpad::ForceLeft);
        let axis = |index| Control {
            device: Device::Analog,
            index,
            id: 0,
        };
        input.poll();
        assert_eq!(input.state(3, Button::Left.control()), 0);
        assert_eq!(input.state(0, Button::Left.control()), 1);
        assert_eq!(input.state(0, Button::Down.control()), 1);
        assert_eq!(input.state(1, Button::Right.control()), 1);
        assert_eq!(input.state(1, axis(2)), 0);
        assert_eq!(input.state(0, axis(0)), i16::MIN);
        assert_eq!(input.state(2, axis(0)), 0);
        assert_eq!(input.state(2, axis(1)), i16::MAX);
        // Within one snapshot neither read order nor repeated reads change the mask.
        assert_eq!(input.state(0, Button::Left.control()), 1);
        input.poll();
        assert_eq!(input.state(0, Button::Left.control()), 0);
        assert_eq!(input.state(0, Button::Up.control()), 1);
        assert_eq!(input.state(1, Button::Right.control()), 1);
        assert_eq!(input.state(2, Button::Left.control()), 1);
        input.poll();
        assert_eq!(input.state(0, Button::Left.control()), 0);
        input.focus(false);
        input.poll();
        assert!(input.snapshot().is_empty());
    }

    use super::*;
    use retroflux_test_host::ScriptedInput;

    const B: Control = Control {
        device: Device::Joypad,
        index: 0,
        id: 0,
    };
    const A: Control = Control { id: 8, ..B };

    fn bindings() -> [Bindings<char>; PLAYERS] {
        let mut players = std::array::from_fn(|_| Bindings::default());
        players[0].bind_key(Button::B, Some('z'));
        players
    }

    #[test]
    fn advertises_virtual_controls_even_without_connected_pads() {
        let live = LiveInput::new(bindings());
        assert_eq!(live.supported_devices(), &[Device::Joypad, Device::Analog]);
        assert_eq!(live.max_users(), Some(PLAYERS as u32));
    }

    #[test]
    fn state_changes_only_on_poll_and_can_be_replayed() {
        let mut live = LiveInput::new(bindings());
        let mut replay = ScriptedInput::default();
        live.key('z', true);
        assert_eq!(live.state(0, B), 0);
        live.poll();
        replay.push(live.snapshot().clone());
        live.key('z', false);
        assert_eq!(live.state(0, B), 1);
        live.poll();
        assert_eq!(live.state(0, B), 0);
        replay.push(live.snapshot().clone());
        replay.poll();
        assert_eq!(replay.state(0, B), 1);
        replay.poll();
        assert_eq!(replay.state(0, B), 0);
    }

    #[test]
    fn keyboard_and_pad_holds_are_independent_and_clear_on_focus_loss() {
        let mut input = LiveInput::new(bindings());
        let mut pads = [Pad::default(); PLAYERS];
        pads[0].buttons[Button::B as usize] = true;
        pads[0].set_trigger_axis(Trigger::Left, 0.3);
        input.key('z', true);
        input.set_pads(pads);
        input.key('z', false);
        input.poll();
        assert_eq!(input.state(0, B), 1);
        input.key('z', true);
        input.set_pads([Pad::default(); PLAYERS]);
        input.poll();
        assert_eq!(input.state(0, B), 1);
        input.set_pads(pads);
        input.focus(false);
        input.key('z', true);
        input.set_pads(pads);
        input.poll();
        assert!(input.snapshot().is_empty());
        input.focus(true);
        input.poll();
        assert!(input.snapshot().is_empty());
    }

    #[test]
    fn moving_and_unbinding_sources_does_not_duplicate_actions_or_cross_ports() {
        let mut players = bindings();
        players[0].bind_key(Button::A, Some('z'));
        players[1].bind_pad(Button::B, Some(Button::A));
        players[2].bind_pad(Button::A, None);
        let mut input = LiveInput::new(players);
        input.key('z', true);
        let mut pads = [Pad::default(); PLAYERS];
        for pad in &mut pads[1..] {
            pad.buttons[Button::A as usize] = true;
        }
        input.set_pads(pads);
        input.poll();
        for (port, (a, b)) in [(1, 0), (0, 1), (0, 0), (1, 0), (0, 0)]
            .into_iter()
            .enumerate()
        {
            assert_eq!(input.state(port as u32, A), a);
            assert_eq!(input.state(port as u32, B), b);
            assert_eq!(
                input.state(
                    port as u32,
                    Control {
                        device: Device::Analog,
                        index: 2,
                        id: 8
                    }
                ),
                a * i16::MAX
            );
        }
    }

    #[test]
    fn trigger_travel_follows_bindings_without_changing_digital_presses() {
        let mut input = LiveInput::new(bindings());
        input.bind_pad(0, Button::B, Some(Button::L2));
        let mut pads = [Pad::default(); PLAYERS];
        pads[0].set_trigger_axis(Trigger::Left, 0.3);
        pads[0].set_trigger_axis(Trigger::Right, 0.7);
        input.set_pads(pads);
        input.poll();
        let analog = |button: Button| Control {
            device: Device::Analog,
            index: 2,
            id: button as u32,
        };
        assert_eq!(input.state(0, analog(Button::B)), 9830);
        assert_eq!(input.state(0, B), 0);
        assert_eq!(input.state(0, analog(Button::L2)), 0);
        assert_eq!(input.state(0, analog(Button::R2)), 22937);
        assert_eq!(
            input.state(
                0,
                Control {
                    id: Button::R2 as u32,
                    ..B
                }
            ),
            1
        );
        assert_eq!(input.snapshot().len(), 3);
        let mut replay = ScriptedInput::default();
        replay.push(input.snapshot().clone());
        // A second report from the same pad adds a press, not full pressure.
        pads[0].buttons[Button::L2 as usize] = true;
        input.set_pads(pads);
        input.poll();
        assert_eq!(input.state(0, B), 1);
        assert_eq!(input.state(0, analog(Button::B)), 9830);
        input.key('z', true);
        input.poll();
        assert_eq!(input.state(0, analog(Button::B)), i16::MAX);
        assert_eq!(input.state(0, B), 1);
        input.key('z', false);
        input.bind_pad(0, Button::B, None);
        pads[0].triggers[1] = 0;
        input.set_pads(pads);
        input.poll();
        assert_eq!(input.state(0, analog(Button::B)), 0);
        assert_eq!(input.state(0, analog(Button::R2)), i16::MAX);
        replay.poll();
        assert_eq!(replay.state(0, analog(Button::B)), 9830);
        assert_eq!(replay.state(0, B), 0);
        assert_eq!(replay.state(0, analog(Button::R2)), 22937);
    }

    #[test]
    fn both_sticks_keep_axis_identity_and_clear_on_disconnect() {
        let mut input = LiveInput::new(bindings());
        let mut pads = [Pad::default(); PLAYERS];
        pads[2].sticks = [[-123, 456], [i16::MAX, i16::MIN]];
        input.set_pads(pads);
        input.poll();
        for (index, id, value) in [
            (0, 0, -123),
            (0, 1, 456),
            (1, 0, i16::MAX),
            (1, 1, i16::MIN),
        ] {
            let axis = Control {
                device: Device::Analog,
                index,
                id,
            };
            assert_eq!(input.state(2, axis), value);
            assert_eq!(input.state(1, axis), 0);
        }
        assert_eq!(input.snapshot().len(), 4);
        input.set_pads([Pad::default(); PLAYERS]);
        input.poll();
        assert!(input.snapshot().is_empty());
    }
}
