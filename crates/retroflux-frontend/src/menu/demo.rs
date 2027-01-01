//! Use the same generated catalog for Clean and installed theme previews.
use super::{
    CleanRow, Header, Hint, Icon, Menu, Message, SYSTEMS, Screen, Trailing, demo_name, panels,
};
use retroflux_library::{Game, System};

pub(super) const GAME_COUNT: usize = 10_000;

impl Menu {
    pub(super) fn select_demo(&mut self, index: usize) {
        if index < SYSTEMS.len() {
            self.system = Some(index);
            self.systems.select(index);
        }
    }

    pub(super) fn demo_index(&self, system: usize) -> usize {
        self.games[system].selected().unwrap_or_default()
    }

    pub(super) fn open_demo(&mut self, index: usize) {
        if let Some(system) = self.system
            && index < GAME_COUNT
        {
            self.games[system].select(index);
            let system = System::new(SYSTEMS[system].0.into(), Default::default());
            self.demo_details = Some(Game::new(
                format!("{}.demo", demo_name(index)).into(),
                system.into(),
            ));
        }
    }

    pub(super) fn favorite_demo(&mut self, system: usize, index: usize) {
        let Some(cursor) = self.games.get_mut(system) else {
            return;
        };
        cursor.select(index);
        if !self.favorites.insert((system, index)) {
            self.favorites.remove(&(system, index));
        }
    }

    pub(super) fn draw_demo(&mut self, screen: &mut Screen<'_, Message>, header: Header<'_>) {
        screen.header(Header {
            title: self.system.map_or("Library", |i| SYSTEMS[i].1),
            ..header
        });
        let settings = Hint::new("+", "Settings", Message::Settings);
        let Some(system) = self.system else {
            screen.footer("", [settings, Hint::new("A", "Open", Message::Confirm)]);
            screen.list(&mut self.systems, SYSTEMS.len(), |i| {
                CleanRow::new(SYSTEMS[i].1, Message::Open(i))
                    .icon(Icon::Controller)
                    .trailing(Trailing::Chevron)
            });
            return;
        };
        let stock = self.theme.is_none();
        let index = self.demo_index(system);
        if stock {
            screen.footer(
                "",
                [
                    settings,
                    Hint::new("B", "Back", Message::Back),
                    Hint::new("Y", "Actions", Message::Actions),
                    Hint::new("A", "Details", Message::Confirm),
                ],
            );
            screen.game_preview(retroflux_ui::clean::GamePreview {
                title: &demo_name(index),
                history: "Not yet played",
                ..Default::default()
            });
        } else {
            screen.footer("", super::controls("Favorite"));
        }
        screen.list(&mut self.games[system], GAME_COUNT, |i| {
            let action = if stock {
                Message::Demo(i)
            } else {
                Message::Favorite(system, i)
            };
            CleanRow::new(demo_name(i), action)
                .icon(Icon::Cartridge)
                .trailing(Trailing::Game {
                    system: "".into(),
                    favorite: self.favorites.contains(&(system, i)),
                })
        });
        if let Some(game) = &self.demo_details {
            panels::details(screen, game, false);
        } else if let Some(cursor) = &mut self.actions {
            let favorite = self.favorites.contains(&(system, index));
            panels::actions(
                screen,
                &mut cursor.cursor,
                &demo_name(index),
                SYSTEMS[system].1,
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
