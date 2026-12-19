use super::Library;
use std::collections::HashSet;

mod browser;
use browser::Browser;

use retroflux_ui::{
    Color, Element, ListState, Navigation, column, list, paragraph, row, spacer, text,
};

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
pub(crate) const INK: Color = Color::rgb(30, 33, 31);
pub(crate) const PAPER: Color = Color::rgb(247, 249, 246);
const MUTED: Color = Color::rgb(156, 161, 157);

type View<'a> = Element<'a, Message>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Message {
    Browse(usize),
    Retry,
    Open(usize),
    Favorite(usize, usize),
    ToggleFavorite,
    Sizes,
    Zoom(u16),
    Back,
    Confirm,
    Fresh,
}

#[derive(Clone, Copy)]
pub(super) enum Movement {
    List(Navigation),
    PreviousGroup,
    NextGroup,
}

impl Movement {
    fn apply(self, state: &mut ListState, repeat: bool) -> bool {
        // The demo and size picker have no alphabetic index. Keep shoulder paging.
        let direction = match self {
            Self::List(direction) => direction,
            Self::PreviousGroup => Navigation::PageUp,
            Self::NextGroup => Navigation::PageDown,
        };
        if repeat {
            state.navigate(direction)
        } else {
            state.navigate_wrapping(direction)
        }
    }
}

#[derive(Default)]
pub struct Menu {
    browser: Option<Browser>,
    play: bool,
    error: Option<String>,
    systems: ListState,
    games: ListState,
    system: Option<usize>,
    favorites: HashSet<(usize, usize)>,
    sizes: Option<(ListState, u16)>,
    zoom: Option<u16>,
    power: super::power::Monitor,
}

impl Menu {
    pub(super) fn new(library: Option<Library>, play: bool) -> Self {
        Self {
            browser: library.map(|library| {
                let mut browser = Browser::new(library.root);
                browser.options = library.options;
                browser
            }),
            play,
            ..Self::default()
        }
    }

    pub fn playable(&self) -> bool {
        self.play
            && self.sizes.is_none()
            && self.error.is_none()
            && self.browser.as_ref().is_some_and(Browser::game_selected)
    }

    pub fn loading(&self) -> bool {
        self.browser
            .as_ref()
            .is_some_and(|browser| browser.loading() || browser.polling_history())
    }

    pub fn update(&mut self) -> bool {
        let Some(browser) = &mut self.browser else {
            return false;
        };
        let changed = self.power.update(std::time::Instant::now());
        browser.update() || changed
    }

    pub fn deadline(&self) -> Option<std::time::Instant> {
        self.power.deadline()
    }

    fn starting(&self) -> bool {
        self.sizes.is_none() && self.browser.as_ref().is_some_and(Browser::starting)
    }

    pub fn layout_percent(&self) -> u16 {
        if self.starting() { 100 } else { self.percent() }
    }

    pub fn percent(&self) -> u16 {
        // Keep an already open picker stable if discovery returns a saved size.
        self.sizes
            .as_ref()
            .map(|(_, percent)| *percent)
            .or(self.zoom)
            .or_else(|| self.browser.as_ref().and_then(Browser::zoom))
            .unwrap_or(100)
    }

    pub fn played(&mut self) {
        if let Some(browser) = &mut self.browser {
            browser.played();
        }
    }

    pub(super) fn navigate(&mut self, movement: Movement, repeat: bool) -> bool {
        if self.error.is_some() {
            return false;
        }
        let state = match (&mut self.sizes, &mut self.browser, self.system) {
            (Some((sizes, _)), _, _) => sizes,
            (_, Some(browser), _) => return browser.navigate(movement, repeat),
            (_, _, Some(_)) => &mut self.games,
            _ => &mut self.systems,
        };
        movement.apply(state, repeat)
    }

    pub fn failed(&mut self, message: String) {
        eprintln!("Launch failed: {message}");
        self.error = Some(message);
    }

    pub fn apply(&mut self, message: Message) -> Option<retroflux_library::Game> {
        if self.error.is_some() {
            if message == Message::Back {
                self.error = None;
            }
            return None;
        }
        match message {
            Message::Browse(index) => return self.browser.as_mut()?.open(index, self.play),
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
            Message::ToggleFavorite => {
                if self.sizes.is_none() {
                    self.browser.as_mut()?.toggle_favorite();
                }
            }
            Message::Sizes => {
                let percent = self.percent();
                self.sizes = Some((ListState::new(usize::from((percent - 75) / 5)), percent));
            }
            Message::Zoom(percent) => {
                let percent = percent.clamp(75, 125) / 5 * 5;
                self.zoom = Some(percent);
                if let Some(browser) = &mut self.browser {
                    browser.set_zoom(percent);
                }
                self.sizes = None;
            }
            Message::Back => {
                if self.sizes.take().is_some() {
                    return None;
                }
                if let Some(browser) = &mut self.browser {
                    browser.back();
                } else {
                    self.system = None;
                }
            }
            Message::Confirm | Message::Fresh => {
                unreachable!("the host resolves confirm to a row action")
            }
        }
        None
    }

    pub fn view(&mut self, width: f32) -> View<'_> {
        if self.starting() {
            return column([
                spacer(),
                text("Loading library…", 26.0).center_text(),
                spacer(),
            ])
            .color(PAPER)
            .bold()
            .background(Color::BLACK);
        }
        let favorite = if self.sizes.is_none() {
            self.browser.as_ref().and_then(Browser::favorite_selected)
        } else {
            None
        };
        let compact = width < 510.0;
        let button = |key, label: &str| hint(key, label, compact);
        if let Some(message) = &self.error {
            return column([
                title("Could not play game"),
                spacer(),
                paragraph(message.as_str(), 22.0, 4)
                    .center_text()
                    .padding_x(16.0),
                spacer(),
                row([
                    spacer(),
                    hint_group([button("B", "Back").on_click(Message::Back).focused(true)]),
                ])
                .height(HINT_HEIGHT),
            ])
            .padding(20.0)
            .color(PAPER)
            .bold()
            .background(Color::BLACK);
        }
        let percent = self.percent();
        let show_back = self.system.is_some()
            || self.sizes.is_some()
            || self.browser.as_ref().is_some_and(Browser::can_go_back);
        let mut body = Vec::new();
        let action;
        if let Some((sizes, _)) = &mut self.sizes {
            body.push(title("UI Size"));
            body.push(menu_list(sizes, 11, 42.0, move |i, selected| {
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
            let play = self.play && browser.game_selected();
            let (view, label) = browser.view(width, self.power.battery);
            body.push(view);
            action = if play { Some("Play") } else { label };
        } else if let Some(system) = self.system {
            let favorites = &self.favorites;
            body.push(title(SYSTEMS[system]));
            body.push(menu_list(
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
            body.push(menu_list(
                &mut self.systems,
                SYSTEMS.len(),
                48.0,
                |index, selected| item(SYSTEMS[index], selected, "").on_click(Message::Open(index)),
            ));
            action = Some("Open");
        }
        let secondary = favorite.map(|starred| {
            button("Y", if starred { "Unfavorite" } else { "Favorite" })
                .on_click(Message::ToggleFavorite)
        });
        let mut primary = Vec::new();
        if show_back {
            primary.push(button("B", "Back").on_click(Message::Back));
        }
        if let Some(action) = action {
            primary.push(button("A", action).on_click(Message::Confirm));
        }
        body.push(
            row([hint_group(secondary), spacer(), hint_group(primary)])
                .gap(4.0)
                .height(HINT_HEIGHT),
        );
        column(body)
            .padding(20.0)
            .color(PAPER)
            .bold()
            .background(Color::BLACK)
    }
}

/// Keep scroll cues in the same place for every library and settings list.
pub(crate) fn menu_list<'a, M>(
    state: &'a mut ListState,
    count: usize,
    height: f32,
    build: impl FnMut(usize, bool) -> Element<'a, M> + 'a,
) -> Element<'a, M> {
    let marker = |up: bool| {
        let bars = (0..6).map(|i| {
            let width = 5.0 + 7.0 * if up { i } else { 5 - i } as f32;
            let bar = row([])
                .width(width)
                .height(1.0)
                .background(Color::rgb(68, 73, 69));
            row([spacer(), bar, spacer()])
        });
        column(bars).padding_y(1.0)
    };
    list(state, count, height, build).scroll_indicators(8.0, marker(true), marker(false))
}

pub(crate) fn title<M>(name: &str) -> Element<'_, M> {
    row([text(name, 22.0)])
        .height(48.0)
        .padding_x(16.0)
        .color(MUTED)
}

pub(crate) fn item<'a, M>(
    name: impl Into<std::borrow::Cow<'a, str>>,
    selected: bool,
    status: impl Into<std::borrow::Cow<'a, str>>,
) -> Element<'a, M> {
    let mut pill = row([text(name, 28.0)]).padding_x(16.0).padding_y(3.0);
    if selected {
        pill = pill.background(PAPER).color(Color::BLACK).pill();
    }
    row([pill, spacer(), text(status, 18.0).color(MUTED)]).gap(6.0)
}

pub(crate) const HINT_HEIGHT: f32 = 52.0;

pub(crate) fn hint<'a, M>(key: &'static str, label: &str, compact: bool) -> Element<'a, M> {
    // Center the badge with equal top, bottom and leading insets.
    let (height, size) = if compact {
        (36.0, 15.0)
    } else {
        (HINT_HEIGHT, 21.0)
    };
    let gap = (height / 6.0).round();
    let diameter = height - 2.0 * gap;
    let badge = text(key, size + 3.0)
        .width(diameter)
        .height(diameter)
        .center_text()
        .color(MUTED)
        .background(PAPER)
        .pill();
    row([badge, text(label.to_uppercase(), size).padding_x(gap)])
        .padding_x(gap)
        .height(height)
}

pub(crate) fn hint_group<'a, M>(
    buttons: impl IntoIterator<Item = Element<'a, M>>,
) -> Element<'a, M> {
    row(buttons).background(INK).pill()
}

#[test]
fn demo_shoulders_page_and_size_navigation_leaves_the_game_cursor_alone() {
    use Movement::{List, NextGroup, PreviousGroup};
    use retroflux_ui::{Ui, Viewport};

    let mut menu = Menu::default();
    let mut ui = Ui::with_font("Inter Tight", super::FONT.to_vec());
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    menu.apply(Message::Open(0));
    ui.layout(viewport, menu.view(viewport.logical_size().0));
    let page = menu.games.visible().len();
    assert!(menu.navigate(NextGroup, false));
    assert_eq!(menu.games.selected(), Some(page));
    assert!(menu.navigate(PreviousGroup, false));
    assert!(!menu.navigate(List(Navigation::Up), true));
    assert!(menu.navigate(List(Navigation::Up), false));
    let visible = menu.games.visible();
    menu.apply(Message::Sizes);
    ui.layout(viewport, menu.view(viewport.logical_size().0));
    assert!(menu.navigate(List(Navigation::First), false));
    menu.apply(Message::Back);
    ui.layout(viewport, menu.view(viewport.logical_size().0));
    assert_eq!(menu.games.selected(), Some(9999));
    assert_eq!(menu.games.visible(), visible);
}
