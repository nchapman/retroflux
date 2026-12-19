use retroflux_frontend::ui;
use retroflux_ui::{
    Color, Frame, ListState, Navigation, Press, Ui, Viewport, column, row, spacer, text,
};

use super::{Game, Result, Surface};
use crate::playback::Command;

#[derive(Clone, Copy, PartialEq)]
pub enum Action {
    Resume,
    Quit,
}

#[derive(Default)]
pub struct Pause {
    list: ListState,
    frame: Option<Frame<Action>>,
    pub press: Option<Press<Action>>,
}

impl Pause {
    pub fn navigate(&mut self, direction: Navigation) {
        self.list.navigate_wrapping(direction);
    }

    pub fn confirm(&self) -> Option<Action> {
        self.frame.as_ref()?.confirm().copied()
    }

    pub fn touch(&mut self, down: bool, x: f32, y: f32) -> Option<Action> {
        let frame = self.frame.as_ref()?;
        if down {
            self.press = frame.press(x, y);
            None
        } else {
            self.press.take()?.release(frame, x, y)
        }
    }

    pub fn draw(
        &mut self,
        surface: &mut Surface,
        size: (u32, u32),
        ui: &mut Ui,
        title: &str,
        core: &str,
    ) -> Result<bool> {
        let Some(viewport) = Viewport::new(size.0, size.1, 480.0, 1.0) else {
            return Ok(false);
        };
        let view = column([
            ui::title(title),
            ui::menu_list(&mut self.list, 2, 48.0, |index, selected| {
                let (label, action) = if index == 0 {
                    ("Resume", Action::Resume)
                } else {
                    ("Quit Game", Action::Quit)
                };
                ui::item(label, selected, "").on_click(action)
            }),
            text(
                if core == "Pulse" {
                    "Hold B to reverse the bar. Tap the screen or press Back to pause."
                } else {
                    "Retroflux GB · D-pad, A, B, Start, Select. Press both sticks to pause."
                },
                16.0,
            )
            .color(ui::MUTED),
            row([
                spacer(),
                ui::hint_group([ui::hint("B", "Resume", false).on_click(Action::Resume)]),
            ])
            .height(ui::HINT_HEIGHT),
        ])
        .padding(20.0)
        .gap(10.0)
        .color(ui::PAPER)
        .bold()
        .background(Color::BLACK);
        let frame = ui.layout(viewport, view);
        let retry = surface
            .graphics
            .draw(&mut surface.presenter, size, ui, &frame, None, || {})?;
        self.frame = Some(frame);
        Ok(retry)
    }
}

impl Game {
    pub fn action(&mut self, action: Action) {
        match action {
            Action::Resume => self.pause = None,
            Action::Quit => {
                self.stopping = true;
                self.player.send(Command::Stop);
            }
        }
    }
}
