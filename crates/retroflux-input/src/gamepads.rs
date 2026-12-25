use gilrs::ff::{BaseEffect, BaseEffectType, Effect, EffectBuilder};
use gilrs::{Axis, Button as Physical, EventType, GamepadId, Gilrs};
use retroflux_core::RumbleMotor;

use crate::{Button, PLAYERS, Pad};

/// A single device context for the lifetime of windowed playback.
pub struct Gamepads {
    motors: [[Option<Motor>; 2]; PLAYERS],
    paused: bool,
    devices: Gilrs,
    slots: [Option<GamepadId>; PLAYERS],
    connected: Vec<GamepadId>,
}

impl Gamepads {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            motors: Default::default(),
            paused: false,
            devices: Gilrs::new().map_err(|e| e.to_string())?,
            slots: [None; PLAYERS],
            connected: Vec::new(),
        })
    }

    pub fn sample(&mut self) -> [Pad; PLAYERS] {
        // next_event updates gilrs' cached buttons and axes, including D-pad
        // conversion, trigger thresholds and device-specific stick dead zones.
        while let Some(event) = self.devices.next_event() {
            route_event(&self.slots, &mut self.motors, event.id, event.event);
        }
        self.devices.inc();
        self.connected.clear();
        self.connected
            .extend(self.devices.gamepads().map(|(id, _)| id));
        sample_ports(&mut self.slots, &self.connected, |id| {
            self.devices.connected_gamepad(id).map(|pad| {
                read_pad(
                    |button| pad.is_pressed(button),
                    |axis| pad.value(axis),
                    |button| pad.button_data(button).map_or(0.0, |data| data.value()),
                )
            })
        })
    }

    /// Target the same physical controller that supplies this port's input.
    pub fn set_rumble(&mut self, port: u32, motor: RumbleMotor, strength: u16) -> bool {
        let port = port as usize;
        let Some(&Some(id)) = self.slots.get(port) else {
            return false;
        };
        let (index, kind) = motor_effect(motor);
        let slot = &mut self.motors[port][index];
        let active = match slot {
            Some(active) => active,
            None => {
                if !self
                    .devices
                    .connected_gamepad(id)
                    .is_some_and(|pad| pad.is_ff_supported())
                {
                    return false;
                }
                if strength == 0 {
                    return true;
                }
                let Ok(effect) = EffectBuilder::new()
                    .gamepads(&[id])
                    .add_effect(BaseEffect {
                        kind,
                        ..Default::default()
                    })
                    .finish(&mut self.devices)
                else {
                    return false;
                };
                slot.insert(Motor {
                    effect,
                    strength: 0,
                    requested: 0,
                })
            }
        };
        active.requested = strength;
        active.apply(self.paused).is_ok()
    }

    /// Cores may send only strength changes. Keep the latest request while
    /// paused (including frame advances), but do not run the physical effect.
    pub fn pause_rumble(&mut self, paused: bool) {
        self.paused = paused;
        for motor in self.motors.iter_mut().flatten().flatten() {
            let _ = motor.apply(paused);
        }
    }

    pub fn stop_rumble(&mut self) {
        self.motors = Default::default();
    }
}

fn motor_effect(motor: RumbleMotor) -> (usize, BaseEffectType) {
    let magnitude = u16::MAX;
    match motor {
        RumbleMotor::Weak => (0, BaseEffectType::Weak { magnitude }),
        RumbleMotor::Strong => (1, BaseEffectType::Strong { magnitude }),
    }
}

// Reuse one continuous effect per motor. Cores may repeat the same request every frame.
struct Motor {
    effect: Effect,
    strength: u16,
    requested: u16,
}

impl Motor {
    fn apply(&mut self, paused: bool) -> Result<(), gilrs::ff::Error> {
        let strength = if paused { 0 } else { self.requested };
        if strength == self.strength {
            return Ok(());
        }
        if strength == 0 {
            self.effect.stop()?;
        } else {
            self.effect
                .set_gain(f32::from(strength) / f32::from(u16::MAX))?;
            if self.strength == 0 {
                self.effect.play()?;
            }
        }
        self.strength = strength;
        Ok(())
    }
}

impl Drop for Motor {
    fn drop(&mut self) {
        let _ = self.apply(true);
    }
}

// A reconnect can reuse the same ID within one poll. Enumeration alone
// cannot tell us that both effects belong to a now-disconnected device.
fn route_event<T: Eq, M>(
    slots: &[Option<T>; PLAYERS],
    motors: &mut [[Option<M>; 2]; PLAYERS],
    id: T,
    event: EventType,
) {
    if matches!(event, EventType::Disconnected)
        && let Some(port) = slots.iter().position(|slot| slot.as_ref() == Some(&id))
    {
        motors[port] = [None, None];
    }
}

fn sample_ports<T: Eq + Copy>(
    slots: &mut [Option<T>; PLAYERS],
    connected: &[T],
    read: impl Fn(T) -> Option<Pad>,
) -> [Pad; PLAYERS] {
    assign(slots, connected);
    slots.map(|slot| slot.and_then(&read).unwrap_or_default())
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

fn read_pad(
    pressed: impl Fn(Physical) -> bool,
    value: impl Fn(Axis) -> f32,
    travel: impl Fn(Physical) -> f32,
) -> Pad {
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
        triggers: [Physical::LeftTrigger2, Physical::RightTrigger2].map(|button| {
            let value = travel(button);
            if value.is_finite() {
                (value.clamp(0.0, 1.0) * f32::from(i16::MAX)).round() as i16
            } else {
                0
            }
        }),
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
    fn rumble_motors_have_independent_full_scale_effects() {
        let (weak, low) = motor_effect(RumbleMotor::Weak);
        let (strong, high) = motor_effect(RumbleMotor::Strong);
        assert_ne!(weak, strong);
        assert_eq!(
            low,
            BaseEffectType::Weak {
                magnitude: u16::MAX
            }
        );
        assert_eq!(
            high,
            BaseEffectType::Strong {
                magnitude: u16::MAX
            }
        );
    }

    #[test]
    fn reconnect_in_one_poll_keeps_the_port_but_drops_both_old_effects() {
        let mut slots = [None; PLAYERS];
        assign(&mut slots, &[11, 22]);
        let mut motors = [[None; 2]; PLAYERS];
        motors[0] = [Some(10), Some(20)];
        motors[1] = [Some(30), Some(40)];

        route_event(&slots, &mut motors, 99, EventType::Disconnected);
        route_event(&slots, &mut motors, 22, EventType::Disconnected);
        route_event(&slots, &mut motors, 22, EventType::Connected);
        assign(&mut slots, &[22, 11]);
        assert_eq!(slots, [Some(11), Some(22), None, None]);
        assert_eq!(motors[0], [Some(10), Some(20)]);
        assert_eq!(motors[1], [None, None]);
    }

    #[test]
    fn reconnect_samples_fresh_controls_without_moving_the_surviving_player() {
        use crate::{Bindings, LiveInput};
        use retroflux_core::{Control, Device, InputSource};

        let mut slots = [None; PLAYERS];
        let mut input = LiveInput::<char>::new(std::array::from_fn(|_| Bindings::default()));
        input.bind_pad(0, Button::A, Some(Button::B));
        let mut poll = |connected: &[u8], first: Option<Physical>| {
            input.set_pads(sample_ports(&mut slots, connected, |id| {
                let down = if id == 11 { first? } else { Physical::South };
                Some(read_pad(|button| button == down, |_| 0.0, |_| 0.0))
            }));
            input.poll();
            let pressed = |port, button: Button| {
                input.state(
                    port,
                    Control {
                        device: Device::Joypad,
                        index: 0,
                        id: button as u32,
                    },
                )
            };
            [
                pressed(0, Button::A),
                pressed(0, Button::X),
                pressed(1, Button::B),
            ]
        };
        assert_eq!(poll(&[11, 22], Some(Physical::South)), [1, 0, 1]);
        // The device can disappear between enumeration and the state read.
        assert_eq!(poll(&[11, 22], None), [0, 0, 1]);
        assert_eq!(poll(&[22], None), [0, 0, 1]);
        assert_eq!(poll(&[22, 11], Some(Physical::North)), [0, 1, 1]);
        assert_eq!(poll(&[22, 11], Some(Physical::South)), [1, 0, 1]);
    }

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
    fn trigger_travel_is_unipolar_and_independent_of_pressed_state() {
        let sample = |left, right| {
            read_pad(
                |button| button == Physical::RightTrigger2,
                |_| 0.0,
                |button| match button {
                    Physical::LeftTrigger2 => left,
                    Physical::RightTrigger2 => right,
                    _ => unreachable!(),
                },
            )
        };
        let pad = sample(0.25, 0.75);
        assert_eq!(pad.triggers, [8192, 24575]);
        assert!(!pad.buttons[Button::L2 as usize]);
        assert!(pad.buttons[Button::R2 as usize]);
        assert_eq!(sample(-1.0, 1.1).triggers, [0, i16::MAX]);
        assert_eq!(sample(f32::NAN, f32::INFINITY).triggers, [0, 0]);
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
            |_| 0.0,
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
