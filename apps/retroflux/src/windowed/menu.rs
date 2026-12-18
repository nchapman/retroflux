//! The display owns the menu. The session owner only forwards button edges
//! and executes ordinary playback commands, even when no frames are due.

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use super::preview::{Preview, Slot};
use retroflux_input::{Button, Pad};
use retroflux_ui::{
    Color, Element, ListState, Navigation, Ui, Viewport, column, image, list, row, spacer, text,
};

use super::{AppResult, Command, Display, KeyCode, Presenter, Window};
use crate::launcher::{
    FONT,
    graphics::Graphics,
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
                (Button::Left, KeyCode::ArrowLeft),
                (Button::Right, KeyCode::ArrowRight),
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
    graphics: Graphics,
    cursor: ListState,
    confirming: bool,
    pub slot: Slot,
}

impl Menu {
    fn new() -> Self {
        Self {
            ui: Ui::with_font("Inter Tight", FONT.to_vec()),
            graphics: Graphics::default(),
            cursor: ListState::default(),
            confirming: false,
            slot: Slot::default(),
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

    fn selecting_slot(&self) -> bool {
        self.cursor
            .selected()
            .is_some_and(|i| matches!(ITEMS[i].0, Action::Save | Action::Load))
    }

    fn preview<'a>(&self, width: f32) -> Element<'a, Action> {
        let content = match &self.slot.preview {
            Preview::Image(w, h, pixels) => {
                let scale = ((width - 24.0) / *w as f32).min(176.0 / *h as f32);
                image(*w, *h, pixels.clone())
                    .width(*w as f32 * scale)
                    .height(*h as f32 * scale)
            }
            Preview::Legacy => text("No preview", 20.0),
            Preview::Unavailable => text("Unavailable", 20.0),
            Preview::Empty => text("Empty", 20.0),
            Preview::Pending => text("…", 20.0),
        };
        column([
            row([spacer(), content, spacer()]).height(180.0),
            row([
                spacer(),
                text(format!("‹    Slot {}    ›", self.slot.number), 22.0),
                spacer(),
            ])
            .height(36.0),
        ])
        .width(width)
        .padding(12.0)
        .background(Color([10, 12, 11, 233]))
        .radius(18.0)
    }

    pub fn draw(
        &mut self,
        presenter: &mut Presenter,
        window: &Window,
        status: Option<&str>,
        frames: &mut super::FrameReceiver,
    ) -> AppResult<()> {
        let size = window.inner_size();
        let height = 480.0_f32.max(440.0 * size.height as f32 / size.width.max(1) as f32);
        let Some(viewport) = Viewport::new(size.width, size.height, height, 1.0) else {
            return Ok(());
        };
        let confirming = self.confirming;
        let width = viewport.logical_size().0;
        let preview = self
            .selecting_slot()
            .then(|| self.preview((width - 260.0).min(304.0)));
        let actions = list(&mut self.cursor, ITEMS.len(), 48.0, move |i, selected| {
            let (action, label) = ITEMS[i];
            let label = if action == Action::Reset && confirming {
                "Confirm Reset"
            } else {
                label
            };
            item(label, selected, "").on_click(action)
        });
        let mut middle = vec![column([actions]).width(216.0).height(240.0), spacer()];
        if let Some(preview) = preview {
            middle.push(preview);
        }
        let body = column([
            title(status.unwrap_or("Paused")).color(PAPER),
            spacer(),
            row(middle).height(240.0),
            spacer(),
            row([spacer(), hint("B", "Resume"), hint("A", "Select")])
                .gap(8.0)
                .height(48.0),
        ])
        .padding(20.0)
        .color(PAPER)
        .bold()
        .background(Color([0, 0, 0, 224]));
        let frame = self.ui.layout(viewport, body);
        self.graphics
            .draw(presenter, window, &mut self.ui, &frame, frames.latest())
    }
}

impl Display {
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
        let selecting = menu.selecting_slot();
        if selecting && matches!(code, KeyCode::ArrowLeft | KeyCode::ArrowRight) {
            menu.slot.preview = Preview::Pending;
            return self
                .control
                .command(Command::Slot(code == KeyCode::ArrowRight));
        }
        match menu.key(code) {
            Some(Action::Resume) => (),
            Some(Action::Reset) => self.control.command(Command::Reset),
            Some(Action::Save) => return self.control.command(Command::Save),
            Some(Action::Load) => return self.control.command(Command::Load),
            Some(Action::Quit) => return self.control.command(Command::Quit),
            None => {
                if !selecting && menu.selecting_slot() {
                    menu.slot.preview = Preview::Pending;
                    self.control.command(Command::Preview);
                }
                return;
            }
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
        assert!(pad.sample(&mut buttons(&[Button::Left]), true));
        assert!(pad.sample(&mut buttons(&[Button::Right]), true));
        assert!(pad.sample(&mut buttons(&[Button::A]), true));
        assert_eq!(
            keys.try_iter().collect::<Vec<_>>(),
            [
                KeyCode::ArrowDown,
                KeyCode::ArrowLeft,
                KeyCode::ArrowRight,
                KeyCode::Enter
            ]
        );
        pad.resume();
        let mut held = buttons(&[Button::A]);
        assert!(!pad.sample(&mut held, false));
        assert_eq!(held, Pad::default());
    }
}
