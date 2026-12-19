use retroflux_input::{Button, Pad};

/// A single built-in pad. Some firmwares emit both key and axis events for
/// the same control. Keep the sources separate until sampling their union.
#[derive(Default)]
pub struct Controls {
    keys: [bool; 16],
    axes: Pad,
    pub pad: Pad,
}

fn stick(value: f32) -> i16 {
    (value * i16::MAX as f32).round() as i16
}

impl Controls {
    pub fn key(&mut self, button: Button, down: bool) {
        self.keys[button as usize] = down;
        self.merge();
    }

    pub fn motion(&mut self, sticks: [[f32; 2]; 2], hat: [f32; 2], triggers: [f32; 2]) {
        self.axes.sticks = sticks.map(|pair| pair.map(stick));
        let buttons = &mut self.axes.buttons;
        buttons[Button::Left as usize] = hat[0] < -0.5;
        buttons[Button::Right as usize] = hat[0] > 0.5;
        buttons[Button::Up as usize] = hat[1] < -0.5;
        buttons[Button::Down as usize] = hat[1] > 0.5;
        buttons[Button::L2 as usize] = triggers[0] >= 0.5;
        buttons[Button::R2 as usize] = triggers[1] >= 0.5;
        self.merge();
    }

    fn merge(&mut self) {
        self.pad.sticks = self.axes.sticks;
        self.pad.buttons = std::array::from_fn(|i| self.keys[i] || self.axes.buttons[i]);
    }

    pub fn pressed(&self, previous: Pad) -> Option<Button> {
        Button::ALL.into_iter().find(|&b| {
            let i = b as usize;
            self.pad.buttons[i] && !previous.buttons[i]
        })
    }

    pub fn menu_chord(&self) -> bool {
        self.pad.buttons[Button::L3 as usize] && self.pad.buttons[Button::R3 as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hat_and_key_report_a_single_press_until_both_release() {
        let mut controls = Controls::default();
        controls.motion([[0.0; 2]; 2], [0.0, -1.0], [0.0; 2]);
        assert_eq!(controls.pressed(Pad::default()), Some(Button::Up));
        let held = controls.pad;
        controls.key(Button::Up, true);
        controls.motion([[0.0; 2]; 2], [0.0; 2], [0.0; 2]);
        assert_eq!(controls.pad, held);
        assert_eq!(controls.pressed(held), None);
        controls.key(Button::Up, false);
        assert_eq!(controls.pad, Pad::default());
    }

    #[test]
    fn motion_keeps_stick_orientation_and_does_not_clear_clicks() {
        let mut controls = Controls::default();
        controls.key(Button::L3, true);
        controls.key(Button::R3, true);
        controls.motion([[1.0, -1.0], [0.0, 0.5]], [-1.0, 1.0], [0.3, 0.9]);
        assert!(controls.menu_chord());
        assert_eq!(controls.pad.sticks, [[32767, -32767], [0, 16384]]);
        for b in [Button::Left, Button::Down, Button::R2] {
            assert!(controls.pad.buttons[b as usize]);
        }
        assert!(!controls.pad.buttons[Button::L2 as usize]);
    }
}
