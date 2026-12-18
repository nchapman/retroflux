//! The display owns the menu. The session owner only forwards button edges
//! and executes ordinary playback commands, even when no frames are due.

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use retroflux_input::{Button, Pad};
use retroflux_ui::{
    Color, ListState, Navigation, Renderer, Ui, Viewport, column, list, row, spacer,
};
use retroflux_window::Application;

use super::{AppResult, Command, Display, KeyCode, Presenter, Window};
use crate::launcher::{
    FONT,
    graphics::render,
    menu::{PAPER, hint, item, title},
};

pub(super) fn channel() -> (MenuPad, Receiver<KeyCode>) {
    let (tx, rx) = sync_channel(8);
    (
        MenuPad {
            tx,
            last: None,
            wait_release: true,
        },
        rx,
    )
}

pub(super) struct MenuPad {
    tx: SyncSender<KeyCode>,
    last: Option<KeyCode>,
    wait_release: bool,
}

impl MenuPad {
    pub fn resume(&mut self) {
        self.wait_release = true;
    }

    pub fn sample(&mut self, pad: &mut Pad, paused: bool) -> bool {
        // Don't pass the button used to start or resume a game to the core.
        if self.wait_release {
            self.wait_release = pad.buttons.iter().any(|&down| down);
            *pad = Pad::default();
            self.last = None;
            return false;
        }
        let down = |button: Button| pad.buttons[button as usize];
        let key = if down(Button::L3) && down(Button::R3) {
            *pad = Pad::default();
            Some(KeyCode::F1)
        } else if paused {
            [
                (Button::Up, KeyCode::ArrowUp),
                (Button::Down, KeyCode::ArrowDown),
                (Button::A, KeyCode::Enter),
                (Button::B, KeyCode::Backspace),
            ]
            .into_iter()
            .find(|(button, _)| down(*button))
            .map(|(_, key)| key)
        } else {
            None
        };
        let changed = self.last != key;
        self.last = key;
        changed && key.is_some_and(|key| self.tx.try_send(key).is_ok())
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Resume,
    Save,
    Load,
    Reset,
    Quit,
}

const ITEMS: [(Action, &str); 5] = [
    (Action::Resume, "Resume"),
    (Action::Save, "Save State"),
    (Action::Load, "Load State"),
    (Action::Reset, "Reset"),
    (Action::Quit, "Quit Game"),
];

pub(super) struct Menu {
    ui: Ui,
    renderer: Option<Renderer>,
    cursor: ListState,
    confirming: bool,
}

impl Menu {
    fn new() -> Self {
        Self {
            ui: Ui::with_font("Inter Tight", FONT.to_vec()),
            renderer: None,
            cursor: ListState::default(),
            confirming: false,
        }
    }

    fn key(&mut self, code: KeyCode) -> Option<Action> {
        match code {
            KeyCode::F1 | KeyCode::Backspace => return Some(Action::Resume),
            KeyCode::Enter | KeyCode::Space => {
                let action = ITEMS[self.cursor.selected()?].0;
                if action == Action::Reset && !self.confirming {
                    self.confirming = true;
                    return None;
                }
                return Some(action);
            }
            KeyCode::ArrowUp => self.cursor.navigate(Navigation::Up),
            KeyCode::ArrowDown => self.cursor.navigate(Navigation::Down),
            _ => return None,
        };
        self.confirming = false;
        None
    }

    pub fn draw(
        &mut self,
        presenter: &mut Presenter,
        window: &Window,
        status: Option<&str>,
    ) -> AppResult<()> {
        let size = window.inner_size();
        let Some(viewport) = Viewport::new(size.width, size.height, 480.0, 1.0) else {
            return Ok(());
        };
        let confirming = self.confirming;
        let body = column([
            title(status.unwrap_or("Paused")),
            list(&mut self.cursor, ITEMS.len(), 48.0, move |i, selected| {
                let (action, label) = ITEMS[i];
                let label = if action == Action::Reset && confirming {
                    "Confirm Reset"
                } else {
                    label
                };
                item(label, selected, "").on_click(action)
            }),
            row([spacer(), hint("B", "Resume"), hint("A", "Select")])
                .gap(8.0)
                .height(48.0),
        ])
        .padding(12.0)
        .color(PAPER)
        .bold()
        .background(Color::BLACK);
        let frame = self.ui.layout(viewport, body);
        presenter.draw_custom(
            size.into(),
            |device, queue, format, view| {
                let renderer = self
                    .renderer
                    .get_or_insert_with(|| Renderer::new(device, format));
                Ok(render(renderer, device, queue, view, &mut self.ui, &frame)?)
            },
            || window.pre_present_notify(),
        )?;
        Ok(())
    }
}

impl Display<'_> {
    pub(super) fn menu_key(&mut self, code: KeyCode) {
        self.window.request_redraw();
        let Some(menu) = &mut self.menu else {
            if code == KeyCode::F1 {
                self.focus(false);
                self.paused = true;
                self.control.set_paused(true);
                self.menu = Some(Menu::new());
            }
            return;
        };
        match menu.key(code) {
            Some(Action::Resume) => (),
            Some(Action::Reset) => self.control.command(Command::Reset),
            Some(Action::Save) => return self.control.command(Command::Save),
            Some(Action::Load) => return self.control.command(Command::Load),
            Some(Action::Quit) => return self.control.command(Command::Quit),
            None => return,
        }
        self.menu = None;
        self.focus(self.window.has_focus());
        self.paused = false;
        self.control.set_paused(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buttons(held: &[Button]) -> Pad {
        let mut pad = Pad::default();
        for button in held {
            pad.buttons[*button as usize] = true;
        }
        pad
    }

    #[test]
    fn menu_consumes_the_chord_and_held_confirm_until_release() {
        let (mut pad, keys) = channel();
        let mut launch = buttons(&[Button::A]);
        assert!(!pad.sample(&mut launch, false));
        assert_eq!(launch, Pad::default());
        pad.sample(&mut Pad::default(), false);
        let mut game = buttons(&[Button::A]);
        assert!(!pad.sample(&mut game, false));
        assert_eq!(game, buttons(&[Button::A]));
        let mut chord = buttons(&[Button::L3, Button::R3]);
        let mut opening = chord;
        assert!(pad.sample(&mut opening, false));
        assert_eq!(opening, Pad::default());
        assert_eq!(keys.try_recv().unwrap(), KeyCode::F1);
        assert!(!pad.sample(&mut chord, true));
        pad.sample(&mut Pad::default(), true);
        assert!(pad.sample(&mut buttons(&[Button::Down]), true));
        assert!(!pad.sample(&mut buttons(&[Button::Down]), true));
        assert!(pad.sample(&mut buttons(&[Button::A]), true));
        assert_eq!(
            keys.try_iter().collect::<Vec<_>>(),
            [KeyCode::ArrowDown, KeyCode::Enter]
        );
        pad.resume();
        let mut held = buttons(&[Button::A]);
        assert!(!pad.sample(&mut held, false));
        assert_eq!(held, Pad::default());
    }
}
