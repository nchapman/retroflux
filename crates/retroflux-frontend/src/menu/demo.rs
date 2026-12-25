//! Use the same generated catalog for Clean and installed theme previews.
use super::{
    CleanRow, Header, Hint, Icon, Menu, Message, Movement, SYSTEMS, Screen, Trailing, demo_name,
    panels,
};
use retroflux_library::{Game, System};

pub(super) const GAME_COUNT: usize = 10_000;

impl Menu {
    pub(super) fn demo_tab(&self) -> usize {
        self.system.unwrap_or_default()
    }

    pub(super) fn select_demo(&mut self, index: usize) {
        if index < SYSTEMS.len() {
            self.system = Some(index);
            self.systems.select(index);
        }
    }

    pub(super) fn navigate_demo(&mut self, movement: Movement, repeat: bool) -> bool {
        if self.demo_details.is_some() {
            return false;
        }
        let tab = self.demo_tab();
        if let Some(index) = movement.tab(tab, SYSTEMS.len()) {
            self.select_demo(index);
            return true;
        }
        movement.apply(&mut self.games[tab], repeat)
    }

    pub(super) fn demo_index(&self) -> usize {
        self.games[self.demo_tab()].selected().unwrap_or_default()
    }

    pub(super) fn open_demo(&mut self, index: usize) {
        if index < GAME_COUNT {
            let tab = self.demo_tab();
            self.games[tab].select(index);
            let system = System::new(SYSTEMS[tab].0.into(), Default::default());
            self.demo_details = Some(Game::new(
                format!("{}.demo", demo_name(index)).into(),
                system.into(),
            ));
        }
    }

    pub(super) fn favorite_demo(&mut self, tab: usize, index: usize) {
        let Some(cursor) = self.games.get_mut(tab) else {
            return;
        };
        cursor.select(index);
        if !self.favorites.insert((tab, index)) {
            self.favorites.remove(&(tab, index));
        }
    }

    pub(super) fn draw_demo(&mut self, screen: &mut Screen<'_, Message>, header: Header<'_>) {
        screen.header(Header {
            title: "Library",
            ..header
        });
        let tab = self.demo_tab();
        let stock = self.theme.is_none();
        let settings = Hint::new("+", "Settings", Message::Settings);
        if stock {
            let names = SYSTEMS.map(|(id, _)| super::browser_view::system_label(id));
            screen.tabs(
                &names.each_ref().map(String::as_str),
                tab,
                Message::SystemTab,
            );
            screen.footer(
                "",
                [
                    settings,
                    Hint::new("Y", "Actions", Message::Actions),
                    Hint::new("A", "Details", Message::Confirm),
                ],
            );
        } else if self.system.is_some() {
            screen.footer(SYSTEMS[tab].1, super::controls("Favorite"));
        } else {
            // Fallback for an installed theme without a usable primary layer.
            screen.footer("", [settings, Hint::new("A", "Open", Message::Confirm)]);
            screen.list(&mut self.systems, SYSTEMS.len(), |i| {
                CleanRow::new(SYSTEMS[i].1, Message::Open(i))
                    .icon(Icon::Controller)
                    .trailing(Trailing::Chevron)
            });
            return;
        }
        screen.list(&mut self.games[tab], GAME_COUNT, |i| {
            let action = if stock {
                Message::Demo(i)
            } else {
                Message::Favorite(tab, i)
            };
            CleanRow::new(demo_name(i), action)
                .icon(Icon::Cartridge)
                .trailing(if self.favorites.contains(&(tab, i)) {
                    Trailing::Value("★".into())
                } else {
                    Trailing::Chevron
                })
        });
        let index = self.demo_index();
        if let Some(game) = &self.demo_details {
            panels::details(screen, game, false);
        } else if let Some(cursor) = &mut self.actions {
            let favorite = self.favorites.contains(&(tab, index));
            panels::actions(
                screen,
                cursor,
                &demo_name(index),
                SYSTEMS[tab].1,
                &[
                    ("Details", Icon::Info, Message::Details),
                    (
                        if favorite { "Unfavorite" } else { "Favorite" },
                        Icon::Heart,
                        Message::ToggleFavorite,
                    ),
                    ("Settings", Icon::Gear, Message::Settings),
                ],
            );
        }
    }
}
