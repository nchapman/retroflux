use retroflux_input::{Button, Pad, Trigger};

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
        self.axes.set_trigger_axis(Trigger::Left, triggers[0]);
        self.axes.set_trigger_axis(Trigger::Right, triggers[1]);
        self.merge();
    }

    fn merge(&mut self) {
        self.pad = self.axes;
        self.pad.buttons = std::array::from_fn(|i| self.keys[i] || self.axes.buttons[i]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hat_and_key_report_a_single_press_until_both_release() {
        let mut controls = Controls::default();
        controls.motion([[0.0; 2]; 2], [0.0, -1.0], [0.0; 2]);
        assert!(controls.pad.buttons[Button::Up as usize]);
        let held = controls.pad;
        controls.key(Button::Up, true);
        controls.motion([[0.0; 2]; 2], [0.0; 2], [0.0; 2]);
        assert_eq!(controls.pad, held);
        controls.key(Button::Up, false);
        assert_eq!(controls.pad, Pad::default());
    }

    #[test]
    fn trigger_keys_and_axes_release_independently() {
        let mut controls = Controls::default();
        controls.key(Button::L2, true);
        controls.motion([[0.0; 2]; 2], [0.0; 2], [0.3, 0.7]);
        assert_eq!(controls.pad.triggers, [9830, 22937]);
        assert!(controls.pad.buttons[Button::L2 as usize]);
        controls.key(Button::L2, false);
        assert_eq!(controls.pad.triggers, [9830, 22937]);
        assert!(!controls.pad.buttons[Button::L2 as usize]);
        assert!(controls.pad.buttons[Button::R2 as usize]);

        controls.key(Button::R2, true);
        controls.motion([[0.0; 2]; 2], [0.0; 2], [0.0; 2]);
        assert_eq!(controls.pad.triggers, [0; 2]);
        assert!(controls.pad.buttons[Button::R2 as usize]);
        controls.key(Button::R2, false);
        assert_eq!(controls.pad, Pad::default());
    }

    #[test]
    fn motion_keeps_stick_orientation_and_does_not_clear_clicks() {
        let mut controls = Controls::default();
        controls.key(Button::L3, true);
        controls.key(Button::R3, true);
        controls.motion([[1.0, -1.0], [0.0, 0.5]], [-1.0, 1.0], [0.3, 0.9]);
        assert!(controls.pad.buttons[Button::L3 as usize]);
        assert!(controls.pad.buttons[Button::R3 as usize]);
        assert_eq!(controls.pad.sticks, [[32767, -32767], [0, 16384]]);
        for b in [Button::Left, Button::Down, Button::R2] {
            assert!(controls.pad.buttons[b as usize]);
        }
        assert!(!controls.pad.buttons[Button::L2 as usize]);
    }
}
