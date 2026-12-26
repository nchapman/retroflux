use retroflux_handheld::Action;
use retroflux_input::{Button, Pad};

// SDL 1.2 SDLKey values, not scancodes. Both Linux and the Mini use the
// mapping in LessUI 0a55d5c1 workspace/miyoomini/platform/platform.h.
pub const SPACE: i32 = 32;
pub const ESCAPE: i32 = 27;
const ENTER: i32 = 13;
const RIGHT_CTRL: i32 = 305;
const VOLUME_DOWN: i32 = 311;
const VOLUME_UP: i32 = 312;

#[derive(Default)]
enum Tap {
    #[default]
    Up,
    Pending,
    Chord,
}

impl Tap {
    fn press(&mut self, chord: bool) {
        if matches!(self, Self::Up) {
            *self = if chord { Self::Chord } else { Self::Pending };
        }
    }

    fn cancel(&mut self) {
        if matches!(self, Self::Pending) {
            *self = Self::Chord;
        }
    }

    fn release(&mut self) -> bool {
        matches!(std::mem::take(self), Self::Pending)
    }
}

#[derive(Default)]
pub struct Controls {
    physical: [bool; 16],
    pad: Pad,
    volume: [bool; 2],
    menu: Tap,
    start: Tap,
}

impl Controls {
    pub fn key(
        &mut self,
        key: i32,
        down: bool,
        volume_keys: bool,
        in_library: bool,
    ) -> Option<Action> {
        let button = match key {
            ESCAPE => {
                // Menu + volume belongs to the Plus brightness controller.
                if !down {
                    return self.menu.release().then_some(Action::Menu);
                }
                self.menu.press(self.volume.contains(&true));
                return None;
            }
            VOLUME_DOWN | VOLUME_UP => {
                self.volume[(key - VOLUME_DOWN) as usize] = down;
                if down {
                    self.menu.cancel();
                }
                return None;
            }
            291 => return down.then_some(Action::Quit), // F10
            273 => Button::Up,
            274 => Button::Down,
            275 => Button::Right,
            276 => Button::Left,
            SPACE => Button::A,
            306 => Button::B, // left Ctrl
            304 => Button::X, // left Shift
            308 => Button::Y, // left Alt
            101 => Button::L, // E
            116 => Button::R, // T
            9 => Button::L2,  // Tab
            8 => Button::R2,  // Backspace
            RIGHT_CTRL => Button::Select,
            ENTER => Button::Start,
            _ => return None,
        };
        // Keep physical edges separate from the reported pad so a masked key
        // can't reappear on repeat or when its chord partner is released.
        let held = &mut self.physical[button as usize];
        if *held == down {
            return None;
        }
        *held = down;

        // Original Mini: LessUI keymon owns Start/Select + shoulders.
        const MODIFIERS: [Button; 2] = [Button::Start, Button::Select];
        const SHOULDERS: [Button; 4] = [Button::L, Button::R, Button::L2, Button::R2];
        if !volume_keys
            && down
            && (MODIFIERS.contains(&button) || SHOULDERS.contains(&button))
            && MODIFIERS.iter().any(|&b| self.physical[b as usize])
            && SHOULDERS.iter().any(|&b| self.physical[b as usize])
        {
            self.start.cancel();
            let previous = self.pad;
            for b in MODIFIERS.into_iter().chain(SHOULDERS) {
                self.pad.buttons[b as usize] = false;
            }
            return (self.pad != previous).then_some(Action::Pad(self.pad));
        }
        if !volume_keys && button == Button::Start {
            if down && in_library {
                self.start.press(false);
                return None;
            }
            if !down && self.start.release() && in_library {
                return Some(Action::LibrarySize);
            }
        }
        let held = &mut self.pad.buttons[button as usize];
        if *held == down {
            return None;
        }
        *held = down;
        Some(Action::Pad(self.pad))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plus_brightness_never_exits_the_library() {
        for keys in [[ESCAPE, VOLUME_UP], [VOLUME_DOWN, ESCAPE]] {
            let mut controls = Controls::default();
            for down in [true, false] {
                for key in keys {
                    assert_eq!(controls.key(key, down, true, true), None);
                }
            }
            assert_eq!(controls.key(ESCAPE, true, true, true), None);
            assert_eq!(controls.key(ESCAPE, false, true, true), Some(Action::Menu));
        }
    }

    #[test]
    fn mini_brightness_suppresses_library_size_and_navigation() {
        let mut controls = Controls::default();
        for (key, down) in [
            (ENTER, true),
            (101, true),
            (101, false),
            (116, true),
            (116, false),
            (ENTER, false),
        ] {
            assert_eq!(controls.key(key, down, false, true), None);
        }
        assert_eq!(controls.key(ENTER, true, false, true), None);
        assert_eq!(
            controls.key(ENTER, false, false, true),
            Some(Action::LibrarySize)
        );
    }

    #[test]
    fn mini_shoulder_before_start_cancels_library_size() {
        let mut controls = Controls::default();
        controls.key(101, true, false, true);
        controls.key(ENTER, true, false, true);
        controls.key(101, false, false, true);
        assert_eq!(controls.key(ENTER, false, false, true), None);
    }

    #[test]
    fn mini_system_chords_release_both_buttons_until_each_is_lifted() {
        for shoulder in [101, 116, 9, 8] {
            for modifier in [ENTER, RIGHT_CTRL] {
                for [first, second] in [[shoulder, modifier], [modifier, shoulder]] {
                    for [up, last] in [[first, second], [second, first]] {
                        let mut controls = Controls::default();
                        let mut pad = Pad::default();
                        pad.buttons[Button::A as usize] = true;
                        controls.key(SPACE, true, false, false);
                        controls.key(first, true, false, false);
                        assert_eq!(
                            controls.key(second, true, false, false),
                            Some(Action::Pad(pad))
                        );
                        assert_eq!(controls.key(up, false, false, false), None);
                        assert_eq!(controls.key(last, true, false, false), None);
                        assert_eq!(controls.key(last, false, false, false), None);
                        assert!(controls.key(last, true, false, false).is_some());
                    }
                }
            }
        }
    }

    #[test]
    fn plus_keeps_shoulder_shortcuts() {
        let mut controls = Controls::default();
        controls.key(101, true, true, false);
        let mut pad = Pad::default();
        pad.buttons[Button::L as usize] = true;
        pad.buttons[Button::Select as usize] = true;
        assert_eq!(
            controls.key(RIGHT_CTRL, true, true, false),
            Some(Action::Pad(pad))
        );
    }

    #[test]
    fn physical_buttons_preserve_other_held_keys_and_ignore_repeats() {
        let mut controls = Controls::default();
        for (key, button) in [
            (SPACE, Button::A),
            (306, Button::B),
            (304, Button::X),
            (308, Button::Y),
            (101, Button::L),
            (116, Button::R),
            (9, Button::L2),
            (8, Button::R2),
            (ENTER, Button::Start),
            (RIGHT_CTRL, Button::Select),
        ] {
            let mut pad = Pad::default();
            pad.buttons[Button::Left as usize] = true;
            assert_eq!(
                controls.key(276, true, false, false),
                Some(Action::Pad(pad))
            );
            pad.buttons[button as usize] = true;
            assert_eq!(
                controls.key(key, true, false, false),
                Some(Action::Pad(pad))
            );
            assert_eq!(controls.key(key, true, false, false), None);
            pad.buttons[Button::Left as usize] = false;
            assert_eq!(
                controls.key(276, false, false, false),
                Some(Action::Pad(pad))
            );
            assert_eq!(
                controls.key(key, false, false, false),
                Some(Action::Pad(Pad::default()))
            );
        }
    }
}
