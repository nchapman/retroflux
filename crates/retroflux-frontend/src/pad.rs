use crate::repeat::Held;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::time::Instant;

use retroflux_input::{Button, Pad};

use crate::{
    Command,
    pause::Key,
    settings::{SHORTCUTS, Shortcuts},
};

#[derive(Debug, PartialEq, Eq)]
pub enum Input {
    Key(Key, bool),
    Shortcut(Command),
}

pub fn channel() -> (MenuPad, Receiver<Input>) {
    let (tx, rx) = sync_channel(8);
    (
        MenuPad {
            tx,
            pending_chord: None,
            held: None,
            wait_release: true,
            shortcuts: Shortcuts::default(),
        },
        rx,
    )
}

pub struct MenuPad {
    tx: SyncSender<Input>,
    pending_chord: Option<Input>,
    held: Option<Held<Key>>,
    wait_release: bool,
    pub shortcuts: Shortcuts,
}

impl MenuPad {
    /// Event-driven hosts only need timers while a navigation key repeats.
    pub fn deadline(&self) -> Option<Instant> {
        let held = self.held.as_ref()?;
        (!self.wait_release && !matches!(held.button, Key::Accept | Key::Back | Key::Clear))
            .then(|| held.deadline())
    }

    #[cfg(feature = "playback")]
    pub(crate) fn reset(&mut self) {
        self.pending_chord = None;
        self.suppress(&Pad::default());
    }

    pub fn resume(&mut self) {
        self.held = None;
        self.wait_release = true;
    }

    /// On event-driven devices there may not be another sample until the
    /// next press. Only wait for a release if a menu button is still held.
    pub fn resume_from_events(&mut self) {
        if self.held.is_some() {
            self.resume();
        }
    }

    /// Ignore transition input, but remember a release: the next event may
    /// already be a gameplay press. Never dispatch a chord here.
    pub(crate) fn suppress(&mut self, pad: &Pad) {
        self.held = None;
        self.wait_release = pad.buttons.iter().any(|&down| down);
    }

    pub fn sample(&mut self, pad: &mut Pad, paused: bool) -> bool {
        self.sample_at(pad, paused, Instant::now())
    }

    // Don't block emulation when the window stalls. Keep one chord until
    // the display drains the queue; disconnection means the game is closing.
    fn send_chord(&mut self, input: Input) -> bool {
        match self.tx.try_send(input) {
            Ok(()) => true,
            Err(TrySendError::Full(input)) => {
                self.pending_chord = Some(input);
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    fn sample_at(&mut self, pad: &mut Pad, paused: bool, now: Instant) -> bool {
        use Button::*;

        if self.wait_release {
            self.suppress(pad);
            *pad = Pad::default();
            if let Some(input) = self.pending_chord.take() {
                self.wait_release = true;
                return self.send_chord(input);
            }
            return false;
        }
        let down = |button: Button| pad.buttons[button as usize];
        // Both sticks always work, even if the optional handheld chord changes.
        let chord = if down(L3) && down(R3)
            || self.shortcuts.start_select && down(Button::Select) && down(Start)
        {
            Some(Input::Key(Key::Toggle, false))
        } else if !paused && down(Button::Select) {
            self.shortcuts
                .buttons
                .iter()
                .position(|button| button.is_some_and(down))
                .map(|i| Input::Shortcut(SHORTCUTS[i].1.clone()))
        } else {
            None
        };
        if let Some(input) = chord {
            self.wait_release = true;
            *pad = Pad::default();
            return self.send_chord(input);
        }
        if !paused {
            self.held = None;
            return false;
        }
        let Some((_, key)) = [
            (A, Key::Accept),
            (B, Key::Back),
            (X, Key::Clear),
            (Up, Key::Up),
            (Down, Key::Down),
            (Left, Key::Left),
            (Right, Key::Right),
            (L, Key::PageUp),
            (R, Key::PageDown),
            (L2, Key::PageUp),
            (R2, Key::PageDown),
        ]
        .into_iter()
        .find(|(button, _)| down(*button)) else {
            self.held = None;
            return false;
        };
        let Some(repeat) = crate::repeat::sample(
            &mut self.held,
            key,
            !matches!(key, Key::Accept | Key::Back | Key::Clear),
            now,
        ) else {
            return false;
        };
        self.tx.try_send(Input::Key(key, repeat)).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Button::*;
    use std::time::Duration;

    fn buttons(held: &[Button]) -> Pad {
        let mut pad = Pad::default();
        for button in held {
            pad.buttons[*button as usize] = true;
        }
        pad
    }

    #[test]
    fn launch_resume_and_shortcut_chords_are_consumed_until_release() {
        let (mut menu, keys) = channel();
        let mut held = buttons(&[A]);
        assert!(!menu.sample(&mut held, false));
        assert_eq!(held, Pad::default());
        menu.sample(&mut Pad::default(), false);
        let mut game = buttons(&[A]);
        assert!(!menu.sample(&mut game, false));
        assert_eq!(game, buttons(&[A]));
        let mut chord = buttons(&[L3, R3]);
        assert!(menu.sample(&mut chord, false));
        assert_eq!(chord, Pad::default());
        assert_eq!(keys.try_recv().unwrap(), Input::Key(Key::Toggle, false));
        assert!(!menu.sample(&mut buttons(&[L3, R3]), true));
        menu.sample(&mut Pad::default(), true);
        menu.resume();
        let mut held = buttons(&[A]);
        assert!(!menu.sample(&mut held, false));
        assert_eq!(held, Pad::default());
        menu.sample(&mut Pad::default(), false);
        menu.shortcuts.buttons[0] = Some(L);
        let mut chord = buttons(&[Select, L]);
        assert!(menu.sample(&mut chord, false));
        assert_eq!(chord, Pad::default());
        assert_eq!(keys.try_recv().unwrap(), Input::Shortcut(Command::Save));
        assert!(!menu.sample(&mut buttons(&[Select, L]), false));
    }

    #[test]
    fn chord_survives_a_full_event_queue_without_leaking_into_the_game() {
        let (mut menu, keys) = channel();
        menu.sample(&mut Pad::default(), false);
        for _ in 0..8 {
            menu.tx.try_send(Input::Key(Key::Down, true)).unwrap();
        }
        menu.shortcuts.start_select = true;
        let mut chord = buttons(&[Start, Select]);
        assert!(!menu.sample(&mut chord, false));
        assert_eq!(chord, Pad::default());
        assert_eq!(keys.try_iter().count(), 8);
        assert!(menu.sample(&mut Pad::default(), false));
        assert_eq!(keys.try_recv().unwrap(), Input::Key(Key::Toggle, false));
        assert!(!menu.sample(&mut Pad::default(), false));
    }

    #[test]
    fn leaving_pause_disarms_a_held_navigation_timer() {
        let (mut pad, _keys) = channel();
        pad.sample(&mut Pad::default(), true);
        assert!(pad.sample(&mut buttons(&[Down]), true));
        assert!(pad.deadline().is_some());
        pad.sample(&mut buttons(&[Down]), false);
        assert!(pad.deadline().is_none());
    }

    #[test]
    fn only_navigation_repeats() {
        let (mut menu, keys) = channel();
        let start = Instant::now();
        menu.sample(&mut Pad::default(), true);
        let mut send = |button, ms| {
            menu.sample_at(
                &mut buttons(&[button]),
                true,
                start + Duration::from_millis(ms),
            )
        };
        assert!(send(Down, 0));
        assert!(!send(Down, 299));
        assert!(send(Down, 300));
        assert!(send(A, 350));
        assert!(!send(A, 1800));
        assert_eq!(
            keys.try_iter().collect::<Vec<_>>(),
            [
                Input::Key(Key::Down, false),
                Input::Key(Key::Down, true),
                Input::Key(Key::Accept, false)
            ]
        );
    }
}
