use super::Host;
use android_activity::input::{Axis, InputEvent, KeyAction, Keycode, MotionAction, Source};
use android_activity::{AndroidApp, InputStatus};
use retroflux_frontend::Event;
use retroflux_input::Button;
use std::time::Instant;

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
        match event {
            InputEvent::KeyEvent(key) => {
                let code = key.key_code();
                if matches!(code, Keycode::Back | Keycode::ButtonMode | Keycode::F10) {
                    if !self.frontend.can_go_back() {
                        return Unhandled;
                    }
                    if key.action() == KeyAction::Up {
                        self.dispatch(app, Event::Back);
                    }
                    return Handled;
                }
                let Some(b) = button(code) else {
                    return Unhandled;
                };
                // The frontend owns repeat timing. In particular, an OS repeat
                // after focus loss isn't a new press on the cleared pad.
                if key.action() == KeyAction::Down && key.repeat_count() > 0 {
                    return Handled;
                }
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
        self.pad(app);
        Handled
    }

    pub(super) fn pad(&mut self, app: &AndroidApp) {
        let pad = self.controls.pad;
        if let Some(game) = self.frontend.game() {
            self.dirty |= game.pad(pad);
        } else if let Some(event) = self.frontend.poll(Instant::now(), pad) {
            self.dispatch(app, event);
        }
    }

    fn touch(&mut self, app: &AndroidApp, action: MotionAction, x: f32, y: f32) {
        match action {
            MotionAction::Cancel | MotionAction::PointerDown => self.frontend.cancel_pointer(),
            MotionAction::Down | MotionAction::Up => self.dispatch(
                app,
                Event::Pointer {
                    down: action == MotionAction::Down,
                    x,
                    y,
                },
            ),
            _ => (),
        }
    }
}
