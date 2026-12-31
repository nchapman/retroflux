use retroflux_frontend::DeviceKey;
use retroflux_input::{Button, Pad, Trigger};
use sdl2::{event::Event, joystick::HatState, keyboard::Keycode};

use crate::Device;

use retroflux_handheld::Action;

pub(super) struct Controls {
    device: Device,
    pub device_keys: bool,
    keyboard: Pad,
    joystick: Pad,
    volume: [bool; 2],
    menu_pending: bool,
}

impl Controls {
    pub fn new(device: Device) -> Self {
        Self {
            device,
            device_keys: false,
            keyboard: Pad::default(),
            joystick: Pad::default(),
            volume: [false; 2],
            menu_pending: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self {
            device_keys: self.device_keys,
            ..Self::new(self.device)
        };
    }

    pub fn handle(&mut self, event: &Event, joystick: Option<u32>) -> Option<Action> {
        let before = self.pad();
        match *event {
            Event::KeyDown {
                keycode: Some(key),
                repeat: false,
                ..
            }
            | Event::KeyUp {
                keycode: Some(key), ..
            } => {
                let down = matches!(event, Event::KeyDown { .. });
                let button = match key {
                    Keycode::Escape | Keycode::F1 => return down.then_some(Action::Menu),
                    Keycode::F10 => return down.then_some(Action::Quit),
                    Keycode::Up => Button::Up,
                    Keycode::Down => Button::Down,
                    Keycode::Left => Button::Left,
                    Keycode::Right => Button::Right,
                    Keycode::Z => Button::A,
                    Keycode::X => Button::B,
                    Keycode::A => Button::X,
                    Keycode::S => Button::Y,
                    Keycode::Q => Button::L,
                    Keycode::W => Button::R,
                    Keycode::Return => Button::Start,
                    Keycode::Backspace => Button::Select,
                    _ => return None,
                };
                self.keyboard.buttons[button as usize] = down;
            }
            Event::JoyButtonDown {
                which, button_idx, ..
            }
            | Event::JoyButtonUp {
                which, button_idx, ..
            } if Some(which) == joystick => {
                let down = matches!(event, Event::JoyButtonDown { .. });
                // Raw SDL joystick indices, not GameController bindings. ANBERNIC-keys
                // reports A/B/Y/X as Linux codes 304..307 and L2/R2 as buttons.
                let button = match button_idx {
                    0 if self.device == Device::Rg40xxV => Button::A,
                    1 if self.device == Device::Rg40xxV => Button::B,
                    0 => Button::B,
                    1 => Button::A,
                    2 => Button::Y,
                    3 => Button::X,
                    4 => Button::L,
                    5 => Button::R,
                    6 => Button::Select,
                    7 => Button::Start,
                    // SDL 2.26.1 Linux enumerates codes >= BTN_JOYSTICK first,
                    // then ESC, VOLUMEDOWN and VOLUMEUP on this 17-button pad.
                    8 if self.device_keys => return Some(Action::Device(DeviceKey::Menu, down)),
                    15 if self.device_keys => {
                        return Some(Action::Device(DeviceKey::VolumeDown, down));
                    }
                    16 if self.device_keys => {
                        return Some(Action::Device(DeviceKey::VolumeUp, down));
                    }
                    8 if self.device == Device::Rg40xxV => return down.then_some(Action::Menu),
                    8 => {
                        // Wait for release: LessUI owns Menu + volume for brightness.
                        if down {
                            self.menu_pending = !self.volume.contains(&true);
                            return None;
                        }
                        return std::mem::take(&mut self.menu_pending).then_some(Action::Menu);
                    }
                    9 => Button::L3,
                    10 if self.device == Device::Rg40xxV => Button::L2,
                    11 if self.device == Device::Rg40xxV => Button::R2,
                    10 => Button::R3,
                    13 | 14 if self.device == Device::Brick => {
                        self.volume[(button_idx - 13) as usize] = down;
                        if down {
                            self.menu_pending = false;
                        }
                        return None;
                    }
                    _ => return None,
                };
                self.joystick.buttons[button as usize] = down;
            }
            Event::JoyHatMotion {
                which,
                hat_idx: 0,
                state,
                ..
            } if Some(which) == joystick => {
                for (direction, button) in [
                    (HatState::Up, Button::Up),
                    (HatState::Down, Button::Down),
                    (HatState::Left, Button::Left),
                    (HatState::Right, Button::Right),
                ] {
                    self.joystick.buttons[button as usize] =
                        state.to_raw() & direction.to_raw() != 0;
                }
            }
            Event::JoyAxisMotion {
                which,
                axis_idx,
                value,
                ..
            } if Some(which) == joystick && self.device == Device::Brick => {
                let trigger = match axis_idx {
                    2 => Trigger::Left,
                    5 => Trigger::Right,
                    _ => return None,
                };
                // Brick uses the positive half of the signed SDL axis.
                let travel = f32::from(value.max(0)) / f32::from(i16::MAX);
                self.joystick.set_trigger_axis(trigger, travel);
            }
            _ => return None,
        }
        let pad = self.pad();
        (pad != before).then_some(Action::Pad(pad))
    }

    fn pad(&self) -> Pad {
        let mut pad = self.joystick;
        for (button, key) in pad.buttons.iter_mut().zip(self.keyboard.buttons) {
            *button |= key;
        }
        pad
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdl2::keyboard::Mod;

    fn pad(buttons: &[Button]) -> Option<Action> {
        pad_with_travel(buttons, [0; 2])
    }

    fn pad_with_travel(buttons: &[Button], triggers: [i16; 2]) -> Option<Action> {
        let mut pad = Pad {
            triggers,
            ..Pad::default()
        };
        for &button in buttons {
            pad.buttons[button as usize] = true;
        }
        Some(Action::Pad(pad))
    }

    fn press(button_idx: u8) -> Event {
        Event::JoyButtonDown {
            timestamp: 0,
            which: 42,
            button_idx,
        }
    }

    fn release(button_idx: u8) -> Event {
        Event::JoyButtonUp {
            timestamp: 0,
            which: 42,
            button_idx,
        }
    }

    fn key(keycode: Keycode, repeat: bool) -> Event {
        Event::KeyDown {
            timestamp: 0,
            window_id: 0,
            keycode: Some(keycode),
            scancode: None,
            keymod: Mod::NOMOD,
            repeat,
        }
    }

    #[test]
    fn overlapping_inputs_release_only_when_both_sources_let_go() {
        let mut controls = Controls::new(Device::Brick);
        assert_eq!(controls.handle(&press(1), None), None);
        assert_eq!(controls.handle(&press(1), Some(0)), None);
        assert_eq!(
            controls.handle(&key(Keycode::Z, false), None),
            pad(&[Button::A])
        );
        assert_eq!(controls.handle(&press(1), Some(42)), None);
        let up = Event::KeyUp {
            timestamp: 0,
            window_id: 0,
            keycode: Some(Keycode::Z),
            scancode: None,
            keymod: Mod::NOMOD,
            repeat: false,
        };
        assert_eq!(controls.handle(&up, Some(42)), None);
        assert_eq!(controls.handle(&release(1), Some(42)), pad(&[]));
    }

    #[test]
    fn brick_maps_face_buttons_shoulders_and_system_buttons() {
        use Button::*;
        let mut controls = Controls::new(Device::Brick);
        for (index, button) in [B, A, Y, X, L, R, Select, Start].into_iter().enumerate() {
            assert_eq!(
                controls.handle(&press(index as u8), Some(42)),
                pad(&[button])
            );
            assert_eq!(controls.handle(&release(index as u8), Some(42)), pad(&[]));
        }
    }

    #[test]
    fn hat_replaces_both_directions_without_disturbing_triggers() {
        let mut controls = Controls::new(Device::Brick);
        let mut send = |event| controls.handle(&event, Some(42));
        let hat = |state| Event::JoyHatMotion {
            timestamp: 0,
            which: 42,
            hat_idx: 0,
            state,
        };
        let axis = |axis_idx, value| Event::JoyAxisMotion {
            timestamp: 0,
            which: 42,
            axis_idx,
            value,
        };
        assert_eq!(send(axis(2, i16::MIN)), None);
        assert_eq!(
            send(axis(2, 16384)),
            pad_with_travel(&[Button::L2], [16384, 0])
        );
        assert_eq!(send(axis(2, 9830)), pad_with_travel(&[], [9830, 0]));
        assert_eq!(send(axis(2, 9830)), None);
        let held = [9830, 22937];
        assert_eq!(send(axis(5, 22937)), pad_with_travel(&[Button::R2], held));
        assert_eq!(
            send(hat(HatState::LeftUp)),
            pad_with_travel(&[Button::Left, Button::Up, Button::R2], held)
        );
        assert_eq!(
            send(hat(HatState::Right)),
            pad_with_travel(&[Button::Right, Button::R2], held)
        );
        assert_eq!(
            send(hat(HatState::Centered)),
            pad_with_travel(&[Button::R2], held)
        );
        assert_eq!(
            send(axis(5, i16::MAX)),
            pad_with_travel(&[Button::R2], [9830, i16::MAX])
        );
        assert_eq!(
            send(axis(2, 0)),
            pad_with_travel(&[Button::R2], [0, i16::MAX])
        );
        assert_eq!(send(axis(5, 0)), pad(&[]));
    }

    #[test]
    fn anbernic_keys_use_a_hat_digital_triggers_and_dedicated_menu() {
        let mut controls = Controls::new(Device::Rg40xxV);
        let mut send = |event| controls.handle(&event, Some(42));
        for (index, button) in [
            (0, Button::A),
            (1, Button::B),
            (2, Button::Y),
            (3, Button::X),
            (4, Button::L),
            (5, Button::R),
            (6, Button::Select),
            (7, Button::Start),
            (9, Button::L3),
            (10, Button::L2),
            (11, Button::R2),
        ] {
            assert_eq!(send(press(index)), pad(&[button]));
            assert_eq!(send(release(index)), pad(&[]));
        }
        assert_eq!(
            send(Event::JoyHatMotion {
                timestamp: 0,
                which: 42,
                hat_idx: 0,
                state: HatState::RightDown
            }),
            pad(&[Button::Down, Button::Right])
        );
        assert_eq!(
            send(Event::JoyAxisMotion {
                timestamp: 0,
                which: 42,
                axis_idx: 2,
                value: i16::MAX
            }),
            None
        );
        assert_eq!(send(press(13)), None);
        assert_eq!(send(press(8)), Some(Action::Menu));
        assert_eq!(send(release(8)), None);
    }

    #[test]
    fn supervised_anbernic_keys_only_forward_edges_from_the_known_pad() {
        use retroflux_frontend::DeviceKey::*;
        let mut controls = Controls::new(Device::Rg40xxV);
        controls.device_keys = true;
        for (index, key) in [(8, Menu), (15, VolumeDown), (16, VolumeUp)] {
            assert_eq!(controls.handle(&press(index), Some(43)), None);
            assert_eq!(
                controls.handle(&press(index), Some(42)),
                Some(Action::Device(key, true))
            );
            assert_eq!(
                controls.handle(&release(index), Some(42)),
                Some(Action::Device(key, false))
            );
        }
        for index in [13, 14] {
            assert_eq!(controls.handle(&press(index), Some(42)), None);
        }
        assert_eq!(controls.handle(&press(0), Some(42)), pad(&[Button::A]));
        assert_eq!(controls.handle(&release(0), Some(42)), pad(&[]));
    }

    #[test]
    fn brightness_chords_cancel_menu_in_either_order() {
        let mut controls = Controls::new(Device::Brick);
        let mut send = |event| controls.handle(&event, Some(42));
        for event in [
            press(8),
            press(13),
            release(13),
            release(8),
            press(14),
            press(8),
            release(8),
            release(14),
        ] {
            assert_eq!(send(event), None);
        }
        assert_eq!(send(press(8)), None);
        assert_eq!(send(release(8)), Some(Action::Menu));
        assert_eq!(send(release(8)), None);
    }

    #[test]
    fn desktop_shortcuts_ignore_repeat() {
        let mut controls = Controls::new(Device::Brick);
        for (code, action) in [
            (Keycode::Escape, Action::Menu),
            (Keycode::F1, Action::Menu),
            (Keycode::F10, Action::Quit),
        ] {
            assert_eq!(controls.handle(&key(code, false), None), Some(action));
            assert_eq!(controls.handle(&key(code, true), None), None);
        }
    }
}
