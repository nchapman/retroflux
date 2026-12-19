//! Controller-first pause screens. Each level keeps its own viewport and cursor.
mod pad;
mod pages;
#[cfg(test)]
mod tests;

use super::preview::{Preview, SLOT_COUNT, Slot};
use super::settings::{Edit, Field, Snapshot};
use super::{AppResult, Command, Display, KeyCode, Presenter, Window};
pub(super) use pad::{Input, MenuPad, channel};
use pages::{Page, Row, Target};
use retroflux_frontend::ui::{
    self, Graphics, HINT_HEIGHT, INK, PAPER, hint, hint_group, menu_list,
};
use retroflux_libretro::DiscStatus;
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
    ChangeDisc(u32),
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
const PAUSE_HEIGHT: f32 = HINT_HEIGHT;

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
            ui: ui::new(),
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
        self.settings = Some(settings);
        if self.panel.rows.is_empty() && self.disc_picker().is_none() {
            self.back();
        }
    }

    fn disc_picker(&self) -> Option<DiscStatus> {
        if self.panel.page != Page::Discs {
            return None;
        }
        self.settings.as_ref()?.disc_picker()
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
        if self.panel.page == Page::Discs && accept && !repeat {
            let index = self.panel.cursor.selected()?;
            self.back();
            return Some(Action::ChangeDisc(index as u32));
        }
        let row = self.panel.selected()?;
        match &row.target {
            Target::Open(page) if accept => {
                let rows = pages::rows(page, self.settings.as_deref(), self.player);
                let selected = if *page == Page::Discs {
                    self.settings.as_ref()?.disc_picker()?.current.unwrap_or(0) as usize
                } else {
                    0
                };
                self.open(page.clone(), rows, selected);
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

    // Only resume and a confirmed reset return control to gameplay.
    fn dispatch(
        &mut self,
        code: KeyCode,
        repeat: bool,
        control: &super::StopPlayback<Command>,
    ) -> bool {
        let selecting = self.selecting_slot();
        if selecting && matches!(code, KeyCode::ArrowLeft | KeyCode::ArrowRight) {
            self.slot.preview = Preview::Pending;
            control.command(Command::Slot(code == KeyCode::ArrowRight));
            return false;
        }
        match self.key(code, repeat) {
            Some(Action::Resume) => return true,
            Some(Action::Reset) => {
                control.command(Command::Reset);
                return true;
            }
            Some(Action::Save) => control.command(Command::Save),
            Some(Action::Load) => control.command(Command::Load),
            Some(Action::Quit) => control.command(Command::Quit),
            Some(Action::ChangeDisc(index)) => control.command(Command::ChangeDisc(index)),
            Some(Action::Edit(edit)) => control.command(Command::Edit(edit)),
            None if !selecting && self.selecting_slot() => {
                self.slot.preview = Preview::Pending;
                control.command(Command::Preview);
            }
            None => (),
        }
        false
    }

    fn selecting_slot(&self) -> bool {
        matches!(
            self.panel.selected().map(|r| &r.target),
            Some(Target::Run(Action::Save | Action::Load))
        )
    }

    fn preview<'a>(&self, width: f32) -> Element<'a, Action> {
        let inner = width - 16.0;
        let height = inner * 0.75;
        let content = match &self.slot.preview {
            Preview::Image(w, h, pixels) => {
                let scale = (inner / *w as f32).min(height / *h as f32);
                image(*w, *h, pixels.clone())
                    .width(*w as f32 * scale)
                    .height(*h as f32 * scale)
            }
            Preview::Legacy => text("No Preview", 24.0),
            Preview::Unavailable => text("Unavailable", 24.0),
            Preview::Empty => text("Empty Slot", 24.0),
            Preview::Pending => text("…", 24.0),
        };
        let picture = row([spacer(), content, spacer()])
            .height(height)
            .background(Color::BLACK);
        // Keep each marker in its own cell so changing slots never shifts the strip.
        let indicator = if inner >= 240.0 {
            row((0..SLOT_COUNT).map(|i| {
                let mark = if i == self.slot.number {
                    text(i.to_string(), 17.0)
                        .center_text()
                        .width(22.0)
                        .height(22.0)
                        .color(Color::BLACK)
                        .background(PAPER)
                        .pill()
                } else {
                    row([])
                        .width(7.0)
                        .height(7.0)
                        .background(Color::rgb(132, 139, 134))
                        .pill()
                };
                row([spacer(), mark, spacer()]).width(22.0)
            }))
        } else {
            text(format!("Slot {}", self.slot.number), 20.0)
        };
        column([
            picture,
            row([
                text("‹", 26.0),
                spacer(),
                indicator,
                spacer(),
                text("›", 26.0),
            ])
            .height(32.0),
        ])
        .width(width)
        .gap(4.0)
        .padding(8.0)
        .background(INK)
        .radius(14.0)
    }

    fn layout(&mut self, viewport: Viewport, status: Option<&str>) -> retroflux_ui::Frame<Action> {
        let (width, height) = viewport.logical_size();
        let paused = self.panel.page == Page::Pause;
        let preview = (self.selecting_slot() && width >= 440.0)
            .then(|| self.preview((width - 260.0).min(304.0)));
        let discs = self.disc_picker();
        let panel = &mut self.panel;
        let row_height = if paused { PAUSE_HEIGHT } else { OPTION_HEIGHT };
        let notice = status.filter(|label| *label != "Paused");
        let selected = panel.selected();
        let help = if discs.is_some() {
            "Press A to insert this disc or B to cancel.".into()
        } else {
            selected.map_or(String::new(), |r| r.help.clone())
        };
        let confirming = self.confirming;
        let confirm_width = selected
            .filter(|_| confirming && !paused)
            .map_or(0.0, |entry| {
                self.ui
                    .text_width(&format!("Confirm {}", entry.label), LABEL, true)
                    + PAD * 2.0
            });
        let rows = &panel.rows;
        let count = discs.map_or(rows.len(), |d| d.count as usize);
        let actions = menu_list(&mut panel.cursor, count, row_height, move |i, selected| {
            if let Some(DiscStatus { current, .. }) = discs {
                let value = if Some(i as u32) == current {
                    "Current"
                } else {
                    ""
                };
                return option_row(format!("Disc {}", i + 1), value, selected);
            }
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
        });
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
            let mut footer = Vec::new();
            if let Some(message) = notice {
                footer.push(
                    text(message, 18.0)
                        .padding_x(16.0)
                        .height(PAUSE_HEIGHT)
                        .background(Color::BLACK)
                        .pill(),
                );
            }
            let (back, accept) = if confirming {
                ("Cancel", "Confirm")
            } else {
                ("Back", "Okay")
            };
            footer.push(spacer());
            footer.push(
                hint_group([hint("B", back, false), hint("A", accept, false)])
                    .background(Color::BLACK),
            );
            body.push(row(footer).gap(8.0).height(PAUSE_HEIGHT));
        } else {
            let group_width = *panel.width.get_or_insert_with(|| {
                if discs.is_some() {
                    self.ui.text_width(&format!("Disc {count}"), LABEL, true)
                        + self.ui.text_width("Current", VALUE, true)
                        + PAD * 4.0
                } else {
                    option_width(&mut self.ui, rows)
                }
            });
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
                        .height((count as f32 * row_height).min(height)),
                    spacer(),
                ])
                .grow(),
            );
            // Settings reserve the bottom edge for the selected row's help.
            let help = if confirming {
                "Press A to confirm or B to cancel.".to_owned()
            } else {
                help
            };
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
        if self.graphics.draw(
            presenter,
            size.into(),
            &mut self.ui,
            &frame,
            background,
            || window.pre_present_notify(),
        )? {
            window.request_redraw();
        }
        Ok(())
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
        if !menu.dispatch(code, repeat, &self.control) {
            return;
        }
        self.menu = None;
        self.focus(self.window.has_focus());
        self.paused = false;
        self.control.set_paused(false);
    }
}
