use android_activity::input::{Axis, InputEvent, KeyAction, Keycode, MotionAction, Source};
use android_activity::{AndroidApp, InputStatus};
use retroflux_frontend::menu::{Message, Movement};
use retroflux_input::Button;
use retroflux_ui::Navigation;

use super::{Command, Host, pause::Action};

fn button(key: Keycode) -> Option<Button> {
    use Keycode::*;
    Some(match key {
        DpadUp => Button::Up,
        DpadDown => Button::Down,
        DpadLeft => Button::Left,
        DpadRight => Button::Right,
        ButtonA | DpadCenter | Enter => Button::A,
        ButtonB => Button::B,
        ButtonX => Button::X,
        ButtonY => Button::Y,
        ButtonStart => Button::Start,
        ButtonSelect => Button::Select,
        ButtonL1 => Button::L,
        ButtonR1 => Button::R,
        ButtonL2 => Button::L2,
        ButtonR2 => Button::R2,
        ButtonThumbl => Button::L3,
        ButtonThumbr => Button::R3,
        _ => return None,
    })
}

impl Host {
    pub(super) fn input(&mut self, app: &AndroidApp, event: &InputEvent) -> InputStatus {
        use InputStatus::{Handled, Unhandled};
        if !self.focused || !self.resumed || self.surface.is_none() {
            return Unhandled;
        }
        let previous = self.controls.pad;
        let chord = self.controls.menu_chord();
        match event {
            InputEvent::KeyEvent(key) => {
                let code = key.key_code();
                if matches!(code, Keycode::Back | Keycode::ButtonMode | Keycode::F10) {
                    if self.game.is_none() && !self.menu.can_go_back() {
                        return Unhandled;
                    }
                    if key.action() == KeyAction::Up {
                        self.back(app);
                    }
                    return Handled;
                }
                let Some(b) = button(code) else {
                    return Unhandled;
                };
                self.controls.key(b, key.action() == KeyAction::Down);
            }
            InputEvent::MotionEvent(motion) if motion.source() == Source::Joystick => {
                let Some(pointer) = motion.pointers().next() else {
                    return Unhandled;
                };
                let axis = |a| pointer.axis_value(a);
                use Axis::*;
                self.controls.motion(
                    [[axis(X), axis(Y)], [axis(Z), axis(Rz)]],
                    [axis(HatX), axis(HatY)],
                    [
                        axis(Ltrigger).max(axis(Brake)),
                        axis(Rtrigger).max(axis(Gas)),
                    ],
                );
            }
            InputEvent::MotionEvent(motion) if motion.source() == Source::Touchscreen => {
                let Some(p) = motion.pointers().next() else {
                    return Unhandled;
                };
                self.touch(
                    app,
                    motion.action(),
                    p.axis_value(Axis::X),
                    p.axis_value(Axis::Y),
                );
                return Handled;
            }
            _ => return Unhandled,
        }
        if let Some(game) = &self.game {
            if !chord && self.controls.menu_chord() {
                self.back(app);
                return Handled;
            }
            if game.pause.is_none() {
                game.player.send(Command::Pad(self.controls.pad));
                return Handled;
            }
        }
        if let Some(b) = self.controls.pressed(previous) {
            self.menu_button(app, b);
        }
        Handled
    }

    fn back(&mut self, app: &AndroidApp) {
        if let Some(game) = &mut self.game {
            if game.pause.take().is_none() {
                game.pause = Some(Default::default());
            }
            self.dirty = true;
        } else {
            self.activate(app, Message::Back);
        }
    }

    fn menu_button(&mut self, app: &AndroidApp, button: Button) {
        use Button::*;
        if let Some(game) = &mut self.game {
            let Some(pause) = &mut game.pause else { return };
            match button {
                Up => pause.navigate(Navigation::Up),
                Down => pause.navigate(Navigation::Down),
                A => {
                    if let Some(action) = pause.confirm() {
                        game.action(action)
                    }
                }
                B => game.action(Action::Resume),
                _ => return,
            }
            self.dirty = true;
            return;
        }
        let movement = match button {
            Up => Movement::List(Navigation::Up),
            Down => Movement::List(Navigation::Down),
            Left | L2 => Movement::List(Navigation::PageUp),
            Right | R2 => Movement::List(Navigation::PageDown),
            L => Movement::PreviousGroup,
            R => Movement::NextGroup,
            A | X => return self.activate(app, Message::Confirm),
            B => return self.activate(app, Message::Back),
            Y => return self.activate(app, Message::ToggleFavorite),
            Start => return self.activate(app, Message::Sizes),
            _ => return,
        };
        self.dirty |= self.menu.navigate(movement, false);
    }

    fn touch(&mut self, app: &AndroidApp, action: MotionAction, x: f32, y: f32) {
        let down = action == MotionAction::Down;
        if action == MotionAction::Cancel || action == MotionAction::PointerDown {
            self.press = None;
            if let Some(pause) = self.game.as_mut().and_then(|g| g.pause.as_mut()) {
                pause.press = None;
            }
            return;
        }
        if !down && action != MotionAction::Up {
            return;
        }
        if let Some(game) = &mut self.game {
            if let Some(pause) = &mut game.pause {
                if let Some(action) = pause.touch(down, x, y) {
                    game.action(action);
                    self.dirty = true;
                }
            } else if !down {
                self.back(app);
            }
        } else if let Some(frame) = &self.frame {
            if down {
                self.press = frame.press(x, y);
            } else if let Some(action) = self.press.take().and_then(|p| p.release(frame, x, y)) {
                self.activate(app, action);
            }
        }
    }
}
