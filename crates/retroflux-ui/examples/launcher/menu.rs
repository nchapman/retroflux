use std::collections::HashSet;
use std::path::PathBuf;

mod browser;
use browser::Browser;

use retroflux_ui::{Color, Element, ListState, Navigation, column, list, row, spacer, text};

const SYSTEMS: [&str; 10] = [
    "Game Boy",
    "Game Boy Advance",
    "Game Boy Color",
    "Genesis",
    "Neo Geo",
    "Nintendo",
    "PlayStation",
    "Super Nintendo",
    "TurboGrafx-16",
    "WonderSwan",
];
const INK: Color = Color::rgb(30, 33, 31);
const PAPER: Color = Color::rgb(247, 249, 246);
const MUTED: Color = Color::rgb(156, 161, 157);

type View<'a> = Element<'a, Message>;

#[derive(Clone, Copy, PartialEq)]
pub enum Message {
    Browse(usize),
    Retry,
    Open(usize),
    Favorite(usize, usize),
    Sizes,
    Zoom(u16),
    Back,
    Confirm,
}

#[derive(Default)]
pub struct Menu {
    browser: Option<Browser>,
    systems: ListState,
    games: ListState,
    system: Option<usize>,
    favorites: HashSet<(usize, usize)>,
    sizes: Option<ListState>,
    zoom_steps: i16,
}

impl Menu {
    pub fn new(root: Option<PathBuf>) -> Self {
        Self {
            browser: root.map(Browser::new),
            ..Self::default()
        }
    }

    pub fn loading(&self) -> bool {
        self.browser.as_ref().is_some_and(Browser::loading)
    }

    pub fn update(&mut self) -> bool {
        self.browser.as_mut().is_some_and(Browser::update)
    }

    pub fn percent(&self) -> u16 {
        (100 + self.zoom_steps * 5) as u16
    }

    pub fn navigate(&mut self, movement: Navigation) -> bool {
        let state = match (&mut self.sizes, &mut self.browser, self.system) {
            (Some(sizes), _, _) => sizes,
            (_, Some(browser), _) => return browser.navigate(movement),
            (_, _, Some(_)) => &mut self.games,
            _ => &mut self.systems,
        };
        state.navigate(movement)
    }

    pub fn apply(&mut self, message: Message) {
        match message {
            Message::Browse(index) => self.browser.as_mut().unwrap().open(index),
            Message::Retry => self.browser.as_mut().unwrap().reload(),
            Message::Open(system) => {
                self.systems.select(system);
                self.system = Some(system);
                self.games = ListState::default();
            }
            Message::Favorite(system, index) => {
                self.games.select(index);
                if !self.favorites.insert((system, index)) {
                    self.favorites.remove(&(system, index));
                }
            }
            Message::Sizes => {
                self.sizes = Some(ListState::new((self.zoom_steps + 5) as usize));
            }
            Message::Zoom(percent) => {
                self.zoom_steps = (percent.clamp(75, 125) as i16 - 100) / 5;
                self.sizes = None;
            }
            Message::Back => {
                if self.sizes.take().is_some() {
                    return;
                }
                if let Some(browser) = &mut self.browser {
                    browser.back();
                } else {
                    self.system = None;
                }
            }
            Message::Confirm => unreachable!("the host resolves confirm to a row action"),
        }
    }

    pub fn view(&mut self) -> View<'_> {
        let percent = self.percent();
        let show_sizes = self.sizes.is_none();
        let show_back = self.system.is_some()
            || !show_sizes
            || self.browser.as_ref().is_some_and(Browser::can_go_back);
        let mut body = Vec::new();
        let action;
        if let Some(sizes) = &mut self.sizes {
            body.push(title("UI Size"));
            body.push(list(sizes, 11, 42.0, move |i, selected| {
                let value = 75 + i as u16 * 5;
                let status = if value == percent {
                    "Current"
                } else if value == 100 {
                    "Default"
                } else {
                    ""
                };
                item(format!("{value}%"), selected, status).on_click(Message::Zoom(value))
            }));
            action = Some("Apply");
        } else if let Some(browser) = &mut self.browser {
            let (view, label) = browser.view();
            body.push(view);
            action = label;
        } else if let Some(system) = self.system {
            let favorites = &self.favorites;
            body.push(title(SYSTEMS[system]));
            body.push(list(
                &mut self.games,
                10_000,
                48.0,
                move |index, selected| {
                    let name = match index {
                        0 => "Moon Garden".into(),
                        1 => "L'été à Kyoto · 京都の夏".into(),
                        2 => "The Clockwork Observatory and the Very Long Journey Home".into(),
                        3 => "قطار الليل".into(),
                        _ => format!("Cartridge {:05}", index + 1),
                    };
                    let status = if favorites.contains(&(system, index)) {
                        "Saved"
                    } else {
                        ""
                    };
                    item(name, selected, status).on_click(Message::Favorite(system, index))
                },
            ));
            action = Some("Favorite");
        } else {
            body.push(list(
                &mut self.systems,
                SYSTEMS.len(),
                48.0,
                |index, selected| item(SYSTEMS[index], selected, "").on_click(Message::Open(index)),
            ));
            action = Some("Open");
        }
        let mut footer = Vec::new();
        if show_sizes {
            footer.push(hint("START", &format!("{percent}%")).on_click(Message::Sizes));
        }
        footer.push(spacer());
        if show_back {
            footer.push(hint("B", "Back").on_click(Message::Back));
        }
        if let Some(action) = action {
            footer.push(hint("A", action).on_click(Message::Confirm));
        }
        body.push(row(footer).gap(8.0).height(48.0));
        column(body)
            .padding(12.0)
            .color(PAPER)
            .bold()
            .background(Color::BLACK)
    }
}

fn title(name: &str) -> View<'_> {
    row([text(name, 22.0)])
        .height(48.0)
        .padding_x(16.0)
        .color(MUTED)
}

fn item<'a>(
    name: impl Into<std::borrow::Cow<'a, str>>,
    selected: bool,
    status: &'static str,
) -> View<'a> {
    let mut pill = row([text(name, 28.0)]).padding_x(16.0).padding_y(3.0);
    if selected {
        pill = pill.background(PAPER).color(Color::BLACK).pill();
    }
    row([pill, spacer(), text(status, 18.0).color(MUTED)]).gap(6.0)
}

fn hint<'a>(key: &'static str, label: &str) -> View<'a> {
    let badge = text(key, 16.0)
        .color(INK)
        .background(PAPER)
        .pill()
        .padding_x(9.0)
        .padding_y(5.0);
    row([badge, text(label.to_uppercase(), 18.0)])
        .gap(8.0)
        .padding(8.0)
        .background(INK)
        .pill()
}
