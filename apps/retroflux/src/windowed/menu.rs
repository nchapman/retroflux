//! Controller-first pause screens. Each level keeps its own viewport and cursor.
mod pad;
mod pages;
#[cfg(test)]
mod tests;

use super::preview::{Preview, Slot};
use super::settings::{Edit, Field, Snapshot};
use super::{AppResult, Command, Display, KeyCode, Presenter, Window};
use crate::launcher::{
    FONT,
    graphics::Graphics,
    menu::{INK, PAPER, hint, hint_group, menu_list},
};
pub(super) use pad::{Input, MenuPad, channel};
use pages::{Page, Row, Target};
use retroflux_ui::{
    Color, Element, ListState, Navigation, Ui, Viewport, column, image, paragraph, row, spacer,
    text,
};
use std::sync::Arc;

#[derive(Clone, PartialEq, Debug)]
enum Action {
    Resume,
    Save,
    Load,
    Reset,
    Quit,
    Edit(Edit),
}

struct Panel {
    name: String,
    page: Page,
    rows: Vec<Row>,
    cursor: ListState,
    width: Option<f32>,
}

impl Panel {
    fn selected(&self) -> Option<&Row> {
        let index = self.cursor.selected().unwrap_or(0);
        self.rows.get(index)
    }

    fn rebuild(&mut self, settings: &Snapshot, player: usize) {
        let rows = pages::rows(&self.page, Some(settings), player);
        // Dependencies may insert or hide rows above the setting that changed.
        if let Some(selected) = self.selected() {
            let index = rows
                .iter()
                .position(|r| match (&r.target, &selected.target) {
                    (Target::Choose(a), Target::Choose(b)) => a.field == b.field,
                    (Target::Open(a), Target::Open(b)) => a == b,
                    _ => r.label == selected.label,
                });
            if let Some(index) = index
                && Some(index) != self.cursor.selected()
            {
                self.cursor = ListState::new(index);
            }
        }
        self.rows = rows;
        self.width = None;
    }
}

pub(super) struct Menu {
    ui: Ui,
    graphics: Graphics,
    panel: Panel,
    parents: Vec<Panel>,
    settings: Option<Arc<Snapshot>>,
    player: usize,
    confirming: bool,
    pub slot: Slot,
}

// Six actions, a title and a footer leave two 12-unit gaps at 480p.
const PAUSE_HEIGHT: f32 = 52.0;

fn pause_label<'a>(label: impl Into<std::borrow::Cow<'a, str>>) -> Element<'a, Action> {
    text(label, 30.0)
        .height(PAUSE_HEIGHT)
        .padding_x(20.0)
        .pill()
}

const OPTION_HEIGHT: f32 = 40.0;
const LABEL: f32 = 26.0;
const VALUE: f32 = 22.0;
const PAD: f32 = 16.0;

// Size the whole group, not the current selection. Changing a value or
// scrolling past the widest label shouldn't shift the columns.
fn option_width(ui: &mut Ui, rows: &[Row]) -> f32 {
    let mut label = 0.0_f32;
    let mut values = std::collections::BTreeSet::new();
    for entry in rows {
        if let Target::Choose(choice) = &entry.target {
            if matches!(choice.field, Field::Core(_)) {
                return f32::INFINITY;
            }
            values.extend(choice.values.iter().map(|(_, v)| v.as_str()));
        } else if !entry.value.is_empty() {
            values.insert(entry.value.as_str());
        }
        label = label.max(ui.text_width(&entry.label, LABEL, true));
    }
    let value = values
        .into_iter()
        .map(|v| ui.text_width(v, VALUE, true) + PAD * 2.0)
        .fold(0.0, f32::max);
    (label + PAD * 2.0 + value).ceil()
}

fn option_row(label: String, value: &str, selected: bool) -> Element<'_, Action> {
    let mut name = text(label, LABEL).padding_x(PAD).height(OPTION_HEIGHT);
    if selected {
        name = name.background(PAPER).color(Color::BLACK).pill();
    }
    if value.is_empty() {
        return row([name, spacer()]);
    }
    let mut line = row([name, spacer(), text(value, VALUE).padding_x(PAD)]);
    if selected {
        line = line.background(INK).pill();
    }
    line
}

impl Menu {
    fn new(game_title: &str) -> Self {
        Self {
            ui: Ui::with_font("Inter Tight", FONT.to_vec()),
            graphics: Graphics::default(),
            panel: Panel {
                name: game_title.into(),
                page: Page::Pause,
                rows: pages::rows(&Page::Pause, None, 0),
                cursor: ListState::default(),
                width: None,
            },
            parents: Vec::new(),
            settings: None,
            player: 0,
            confirming: false,
            slot: Slot::default(),
        }
    }

    pub fn update(&mut self, settings: Arc<Snapshot>) {
        if self
            .settings
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(s, &settings))
        {
            return;
        }
        for panel in self.parents.iter_mut().chain([&mut self.panel]) {
            if !matches!(panel.page, Page::Values(_)) {
                panel.rebuild(&settings, self.player);
            }
        }
        if self.panel.rows.is_empty() {
            self.back();
        }
        self.settings = Some(settings);
    }

    fn back(&mut self) -> Option<Action> {
        if let Some(parent) = self.parents.pop() {
            self.panel = parent;
            None
        } else {
            Some(Action::Resume)
        }
    }

    fn open(&mut self, page: Page, rows: Vec<Row>, selected: usize) {
        let name = self.panel.selected().unwrap().label.clone();
        let next = Panel {
            name,
            page,
            rows,
            cursor: ListState::new(selected),
            width: None,
        };
        self.parents.push(std::mem::replace(&mut self.panel, next));
    }

    fn key(&mut self, code: KeyCode, repeat: bool) -> Option<Action> {
        use KeyCode::*;
        let confirming = std::mem::take(&mut self.confirming);
        let movement = match code {
            F1 => return Some(Action::Resume),
            Backspace if confirming => return None,
            Backspace => return self.back(),
            ArrowUp => Some(Navigation::Up),
            ArrowDown => Some(Navigation::Down),
            PageUp | KeyQ => Some(Navigation::PageUp),
            PageDown | KeyE => Some(Navigation::PageDown),
            Home => Some(Navigation::First),
            End => Some(Navigation::Last),
            _ => None,
        };
        if let Some(movement) = movement {
            if repeat {
                self.panel.cursor.navigate(movement);
            } else {
                self.panel.cursor.navigate_wrapping(movement);
            }
            return None;
        }
        let accept = matches!(code, Enter | Space);
        let adjust = matches!(code, ArrowLeft | ArrowRight);
        let forward = code != ArrowLeft;
        let row = self.panel.selected()?;
        match &row.target {
            Target::Open(page) if accept => {
                let rows = pages::rows(page, self.settings.as_deref(), self.player);
                self.open(page.clone(), rows, 0);
            }
            Target::Choose(c) if accept => {
                self.open(
                    Page::Values(c.field.clone()),
                    pages::picker(row, c),
                    c.current,
                );
            }
            Target::Choose(c) if code == KeyX => {
                return Some(Action::Edit(Edit::Set(c.field.clone(), c.reset.clone())));
            }
            Target::Choose(c) if adjust => {
                let count = c.values.len();
                let next = (c.current + if forward { 1 } else { count - 1 }) % count;
                if !repeat
                    || (if forward {
                        next > c.current
                    } else {
                        next < c.current
                    })
                {
                    return Some(c.set(next));
                }
            }
            Target::Player if adjust || accept => {
                self.player = pages::next_player(self.player, forward);
                self.panel.rebuild(self.settings.as_ref()?, self.player);
            }
            Target::Run(action) if accept => {
                if matches!(action, Action::Reset | Action::Edit(Edit::Restore)) && !confirming {
                    self.confirming = true;
                    return None;
                }
                let action = action.clone();
                if matches!(self.panel.page, Page::Values(_)) {
                    self.back();
                }
                return Some(action);
            }
            _ => (),
        }
        None
    }

    fn selecting_slot(&self) -> bool {
        matches!(
            self.panel.selected().map(|r| &r.target),
            Some(Target::Run(Action::Save | Action::Load))
        )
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

    fn layout(&mut self, viewport: Viewport, status: Option<&str>) -> retroflux_ui::Frame<Action> {
        let width = viewport.logical_size().0;
        let paused = self.panel.page == Page::Pause;
        let preview = self
            .selecting_slot()
            .then(|| self.preview((width - 260.0).min(304.0)));
        let panel = &mut self.panel;
        let row_height = if paused { PAUSE_HEIGHT } else { OPTION_HEIGHT };
        let notice = status.filter(|label| *label != "Paused");
        let mut footer = Vec::new();
        if paused && let Some(message) = notice {
            footer.push(
                text(message, 18.0)
                    .padding_x(16.0)
                    .height(PAUSE_HEIGHT)
                    .background(Color::BLACK)
                    .pill(),
            );
        }
        let selected = panel.selected();
        let help = selected.map_or(String::new(), |r| r.help.clone());
        let mut confirm = if self.confirming { "Confirm" } else { "Select" };
        if let Some(Target::Choose(choice)) = selected.map(|r| &r.target) {
            let clear = matches!(choice.field, Field::Pad(..) | Field::Shortcut(_));
            footer.push(hint_group([hint(
                "X",
                if clear { "Clear" } else { "Reset" },
                false,
            )]));
            confirm = "Choose";
        }
        footer.push(spacer());
        let mut primary = vec![hint(
            "B",
            if self.confirming {
                "Cancel"
            } else if paused {
                "Resume"
            } else {
                "Back"
            },
            false,
        )];
        if !matches!(selected.map(|r| &r.target), Some(Target::Empty)) {
            primary.push(hint("A", confirm, false));
        }
        let group = hint_group(primary);
        footer.push(if paused {
            group.height(PAUSE_HEIGHT).background(Color::BLACK)
        } else {
            group
        });
        let confirming = self.confirming;
        let confirm_width = selected
            .filter(|_| confirming && !paused)
            .map_or(0.0, |entry| {
                self.ui
                    .text_width(&format!("Confirm {}", entry.label), LABEL, true)
                    + PAD * 2.0
            });
        let rows = &panel.rows;
        let actions = menu_list(
            &mut panel.cursor,
            rows.len(),
            row_height,
            move |i, selected| {
                let entry = &rows[i];
                let label = if confirming && selected {
                    format!("Confirm {}", entry.label)
                } else {
                    entry.label.clone()
                };
                if paused {
                    let mut action = pause_label(label);
                    if selected {
                        action = action.background(PAPER).color(Color::BLACK);
                    }
                    return row([action, spacer()]);
                }
                option_row(label, &entry.value, selected)
            },
        );
        let mut body = Vec::new();
        if paused {
            let game = pause_label(&panel.name).background(Color::BLACK);
            body.push(row([game, spacer()]));
            let height = rows.len() as f32 * row_height;
            let mut middle = vec![column([actions]).grow().height(height)];
            if let Some(preview) = preview {
                middle.push(preview);
            }
            body.extend([spacer(), row(middle).height(height), spacer()]);
        } else {
            let group_width = *panel
                .width
                .get_or_insert_with(|| option_width(&mut self.ui, rows));
            let inset = ((width - 40.0 - group_width.max(confirm_width)) / 2.0).max(0.0);
            let heading = if panel.page == Page::Options {
                ""
            } else {
                &panel.name
            };
            body.push(
                text(notice.unwrap_or(heading), 22.0)
                    .center_text()
                    .height(48.0),
            );
            body.push(
                column([
                    spacer(),
                    column([actions])
                        .padding_x(inset)
                        .height(rows.len() as f32 * row_height),
                    spacer(),
                ])
                .grow(),
            );
            body.push(
                paragraph(
                    help,
                    19.0,
                    if matches!(panel.page, Page::Values(Field::Core(_))) {
                        5
                    } else {
                        2
                    },
                )
                .center_text()
                .color(Color::rgb(205, 211, 206)),
            );
        }
        body.push(
            row(footer)
                .gap(8.0)
                .height(if paused { PAUSE_HEIGHT } else { 48.0 }),
        );
        let mut body = column(body).padding(20.0).color(PAPER).bold();
        if paused {
            body = body.background(Color([0, 0, 0, 224]));
        }
        self.ui.layout(viewport, body)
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
        let frame = self.layout(viewport, status);
        let background = if self.panel.page == Page::Pause {
            frames.latest()
        } else {
            None
        };
        self.graphics
            .draw(presenter, window, &mut self.ui, &frame, background)
    }
}

impl Display {
    pub(super) fn menu_key(&mut self, code: KeyCode) {
        self.menu_input(code, false);
    }

    pub(super) fn menu_input(&mut self, code: KeyCode, repeat: bool) {
        self.window.request_redraw();
        let Some(menu) = &mut self.menu else {
            if code == KeyCode::F1 {
                self.focus(false);
                self.paused = true;
                self.control.set_paused(true);
                self.menu = Some(Menu::new(&self.game_title));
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
        match menu.key(code, repeat) {
            Some(Action::Resume) => (),
            Some(Action::Reset) => self.control.command(Command::Reset),
            Some(Action::Save) => return self.control.command(Command::Save),
            Some(Action::Load) => return self.control.command(Command::Load),
            Some(Action::Quit) => return self.control.command(Command::Quit),
            Some(Action::Edit(edit)) => return self.control.command(Command::Edit(edit)),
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
