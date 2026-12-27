//! Physical keyboard facts in, frontend actions out. The host performs native
//! window operations and supplies the current keyboard pad snapshot.
use crate::{Command, Event, pause::Key};
use retroflux_input::{Button, Pad};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Space,
    Escape,
    Backspace,
    ShiftRight,
    Equal,
    Minus,
    Digit0,
    KeyA,
    KeyE,
    KeyF,
    KeyH,
    KeyL,
    KeyP,
    KeyQ,
    KeyS,
    KeyW,
    KeyX,
    KeyY,
    KeyZ,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
}

enum Action {
    Menu(Event),
    Pause(Key),
    Shortcut(Command),
    Fullscreen,
    Resize(u32, u32),
}

enum Context {
    Library,
    Playing,
    Paused,
}

impl Code {
    fn pad(self) -> Option<Button> {
        use Code::*;
        Some(match self {
            KeyZ => Button::B,
            KeyA => Button::Y,
            ShiftRight => Button::Select,
            Enter => Button::Start,
            KeyX => Button::A,
            KeyS => Button::X,
            KeyQ => Button::L,
            KeyW => Button::R,
            ArrowUp => Button::Up,
            ArrowDown => Button::Down,
            ArrowLeft => Button::Left,
            ArrowRight => Button::Right,
            _ => return None,
        })
    }

    fn action(
        self,
        context: Context,
        keys: &mut Pad,
        down: bool,
        repeat: bool,
        synthetic: bool,
    ) -> Option<Action> {
        use Code::*;
        if synthetic && down {
            return None;
        }
        if matches!(context, Context::Library) {
            return down.then(|| self.library(repeat)).flatten();
        }
        if repeat && down {
            return None;
        }
        if let Some(button) = self.pad() {
            keys.buttons[button as usize] = down && matches!(context, Context::Playing);
        }
        if self == KeyL {
            return Some(Action::Shortcut(Command::HoldFast(down)));
        }
        if !down {
            return None;
        }
        match self {
            Escape => return Some(Action::Shortcut(Command::Quit)),
            F1 | KeyP => return Some(Action::Pause(Key::Toggle)),
            _ => (),
        }
        if matches!(context, Context::Paused) {
            return Some(Action::Pause(match self {
                Backspace => Key::Back,
                ArrowUp => Key::Up,
                ArrowDown => Key::Down,
                ArrowLeft => Key::Left,
                ArrowRight => Key::Right,
                PageUp | KeyQ => Key::PageUp,
                PageDown | KeyE => Key::PageDown,
                Home => Key::First,
                End => Key::Last,
                Enter | Space => Key::Accept,
                KeyX => Key::Clear,
                _ => return None,
            }));
        }
        Some(Action::Shortcut(match self {
            KeyF => return Some(Action::Fullscreen),
            KeyH => Command::Reset,
            Space => Command::ToggleFast,
            F9 => Command::Mute,
            F2 => Command::Save,
            F4 => Command::Load,
            F6 => Command::Slot(false),
            F7 => Command::Slot(true),
            _ => return None,
        }))
    }

    fn library(self, repeat: bool) -> Option<Action> {
        use Code::*;
        let button = |b| Event::Button(b, repeat);
        Some(Action::Menu(match self {
            ArrowUp => button(Button::Up),
            ArrowDown => button(Button::Down),
            ArrowLeft => button(Button::Left),
            ArrowRight => button(Button::Right),
            PageUp => button(Button::L2),
            PageDown => button(Button::R2),
            KeyQ => button(Button::L),
            KeyE => button(Button::R),
            Home => Event::First,
            End => Event::Last,
            Equal => Event::Zoom(5),
            Minus => Event::Zoom(-5),
            Digit0 => Event::Zoom(0),
            _ if repeat => return None,
            Enter | Space => button(Button::A),
            Escape | Backspace => Event::Back,
            KeyS => button(Button::Start),
            KeyY => button(Button::Y),
            KeyX => button(Button::X),
            KeyF => return Some(Action::Fullscreen),
            F1 => return Some(Action::Resize(320, 240)),
            F2 => return Some(Action::Resize(640, 480)),
            F3 => return Some(Action::Resize(720, 720)),
            F4 => return Some(Action::Resize(720, 480)),
            F5 => return Some(Action::Resize(1280, 720)),
            F6 => return Some(Action::Resize(1280, 800)),
            F7 => return Some(Action::Resize(1920, 1080)),
            F8 => return Some(Action::Resize(3840, 2160)),
            _ => return None,
        }))
    }
}

pub enum Response {
    Library(Event),
    Redraw,
    Fullscreen,
    Resize(u32, u32),
}

impl crate::Application<crate::playback::Game> {
    pub fn keyboard(
        &mut self,
        code: Code,
        down: bool,
        repeat: bool,
        synthetic: bool,
    ) -> Option<Response> {
        let mut empty = Pad::default();
        let (context, keys) = match self.game() {
            None => (Context::Library, &mut empty),
            Some(game) => {
                let context = if game.menu_open() {
                    Context::Paused
                } else {
                    Context::Playing
                };
                (context, &mut game.keys)
            }
        };
        match code.action(context, keys, down, repeat, synthetic)? {
            Action::Menu(event) => return Some(Response::Library(event)),
            Action::Fullscreen => return Some(Response::Fullscreen),
            Action::Resize(w, h) => return Some(Response::Resize(w, h)),
            Action::Pause(key) => self.game()?.menu_key(key),
            Action::Shortcut(command) => self.game()?.shortcut(command),
        }
        Some(Response::Redraw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Code::*;
    use Context::*;

    #[test]
    fn gameplay_keys_combine_and_release_independently_across_pause() {
        let mut pad = Pad::default();
        let mut expected = Pad::default();
        for (key, button) in [
            (KeyZ, Button::B),
            (KeyA, Button::Y),
            (KeyX, Button::A),
            (KeyS, Button::X),
            (ShiftRight, Button::Select),
            (Enter, Button::Start),
            (KeyQ, Button::L),
            (KeyW, Button::R),
            (ArrowUp, Button::Up),
            (ArrowDown, Button::Down),
            (ArrowLeft, Button::Left),
            (ArrowRight, Button::Right),
        ] {
            assert!(key.action(Playing, &mut pad, true, false, false).is_none());
            expected.buttons[button as usize] = true;
            assert_eq!(pad, expected, "{key:?}");
            assert!(key.action(Paused, &mut pad, false, false, true).is_none());
            expected.buttons[button as usize] = false;
            assert_eq!(pad, expected, "{key:?}");
            key.action(Playing, &mut pad, true, false, false);
            expected.buttons[button as usize] = true;
        }
    }

    #[test]
    fn pause_navigation_never_dispatches_game_shortcuts_or_latches_buttons() {
        let mut pad = Pad::default();
        for (code, key) in [
            (Backspace, Key::Back),
            (ArrowUp, Key::Up),
            (ArrowDown, Key::Down),
            (ArrowLeft, Key::Left),
            (ArrowRight, Key::Right),
            (PageUp, Key::PageUp),
            (KeyQ, Key::PageUp),
            (PageDown, Key::PageDown),
            (KeyE, Key::PageDown),
            (Home, Key::First),
            (End, Key::Last),
            (Enter, Key::Accept),
            (Space, Key::Accept),
            (KeyX, Key::Clear),
        ] {
            assert!(
                matches!(code.action(Paused, &mut pad, true, false, false),
                Some(Action::Pause(actual)) if actual == key),
                "{code:?}"
            );
            assert_eq!(pad, Pad::default());
        }
        for code in [KeyH, KeyF, F2, F4, F6, F7, F9] {
            assert!(code.action(Paused, &mut pad, true, false, false).is_none());
        }
    }

    #[test]
    fn game_shortcuts_fire_once_per_physical_press_without_touching_the_pad() {
        let mut pad = Pad::default();
        for (code, expected) in [
            (Escape, Command::Quit),
            (KeyH, Command::Reset),
            (F9, Command::Mute),
            (F6, Command::Slot(false)),
            (F7, Command::Slot(true)),
        ] {
            assert!(matches!(code.action(Playing, &mut pad, true, false, false),
                Some(Action::Shortcut(command)) if command == expected));
            assert!(code.action(Playing, &mut pad, true, true, false).is_none());
            assert!(code.action(Playing, &mut pad, true, false, true).is_none());
            assert!(
                code.action(Playing, &mut pad, false, false, false)
                    .is_none()
            );
            assert_eq!(pad, Pad::default());
        }
    }

    #[test]
    fn library_repeats_navigation_and_zoom_but_not_actions_or_resizes() {
        use crate::{Application, Platform, menu::Menu, playback::Game};
        let mut app = Application::<Game>::new(Platform::Desktop, Menu::default());
        let mut press = |code, repeat| app.keyboard(code, true, repeat, false);
        for (key, button) in [
            (ArrowUp, Button::Up),
            (ArrowDown, Button::Down),
            (KeyQ, Button::L),
            (KeyE, Button::R),
        ] {
            assert!(
                matches!(press(key, true), Some(Response::Library(Event::Button(b, true))) if b == button)
            );
        }
        for (key, step) in [(Equal, 5), (Minus, -5), (Digit0, 0)] {
            assert!(
                matches!(press(key, true), Some(Response::Library(Event::Zoom(s))) if s == step)
            );
        }
        assert!(matches!(
            press(Home, true),
            Some(Response::Library(Event::First))
        ));
        assert!(matches!(
            press(End, true),
            Some(Response::Library(Event::Last))
        ));
        assert!(matches!(
            press(Escape, false),
            Some(Response::Library(Event::Back))
        ));
        assert!(matches!(press(KeyF, false), Some(Response::Fullscreen)));
        for (key, button) in [(KeyS, Button::Start), (KeyY, Button::Y), (KeyX, Button::X)] {
            assert!(
                matches!(press(key, false), Some(Response::Library(Event::Button(b, false))) if b == button)
            );
            assert!(press(key, true).is_none());
        }
        for (key, size) in [
            (F3, (720, 720)),
            (F4, (720, 480)),
            (F5, (1280, 720)),
            (F6, (1280, 800)),
            (F7, (1920, 1080)),
            (F8, (3840, 2160)),
        ] {
            assert!(matches!(press(key, false), Some(Response::Resize(w, h)) if (w,h) == size));
            assert!(press(key, true).is_none());
        }
        assert!(press(F9, false).is_none());
    }

    #[test]
    fn page_keys_use_list_paging_even_on_horizontal_themes() {
        for (code, expected) in [
            (PageUp, Button::L2),
            (PageDown, Button::R2),
            (ArrowLeft, Button::Left),
            (ArrowRight, Button::Right),
        ] {
            assert!(
                matches!(code.action(Library, &mut Pad::default(), true, true, false), Some(Action::Menu(Event::Button(b, true))) if b == expected)
            );
        }
    }

    #[test]
    fn context_changes_do_not_retrigger_hotkeys_or_strand_held_inputs() {
        let mut pad = Pad::default();
        assert!(matches!(
            Space.action(Library, &mut pad, true, false, false),
            Some(Action::Menu(Event::Button(Button::A, false)))
        ));
        assert!(matches!(
            Space.action(Playing, &mut pad, true, false, false),
            Some(Action::Shortcut(Command::ToggleFast))
        ));
        assert!(matches!(
            Space.action(Paused, &mut pad, true, false, false),
            Some(Action::Pause(Key::Accept))
        ));
        assert!(Space.action(Playing, &mut pad, true, true, false).is_none());
        assert!(KeyZ.action(Playing, &mut pad, true, false, true).is_none());
        assert_eq!(pad, Pad::default());
        KeyZ.action(Playing, &mut pad, true, false, false);
        assert!(pad.buttons[Button::B as usize]);
        KeyZ.action(Paused, &mut pad, false, false, true);
        assert_eq!(pad, Pad::default());
        assert!(matches!(
            KeyL.action(Paused, &mut pad, false, false, true),
            Some(Action::Shortcut(Command::HoldFast(false)))
        ));
    }
}
