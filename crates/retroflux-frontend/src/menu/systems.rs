//! Stock Library root. Keep one navigation policy for demo and real catalogs.
use super::{Menu, Message, Movement, Navigation, Overlay, SYSTEMS};
use retroflux_browser::{Entry, Location};
use retroflux_ui::clean::{SystemGrid, SystemIcon, SystemTile};

pub(super) const PAGES: [Message; 2] = [Message::SystemPage(false), Message::SystemPage(true)];

fn identity(id: &str) -> Option<(&'static str, SystemIcon)> {
    use SystemIcon::*;
    Some(match id {
        "gb" => ("Game Boy", GameBoy),
        "gbc" => ("GBC", GameBoy),
        "gba" => ("GBA", GameBoyAdvance),
        "gc" => ("GameCube", GameCube),
        "n64" => ("N64", N64),
        "nes" => ("NES", Nes),
        "snes" | "snesna" => ("SNES", Snes),
        "pico8" => ("PICO-8", Pico8),
        "dreamcast" => ("Dreamcast", Dreamcast),
        "genesis" => ("Genesis", Genesis),
        "megadrive" | "megadrivejp" => ("Mega Drive", Genesis),
        "saturn" | "saturnjp" => ("Saturn", Saturn),
        "psx" => ("PS1", PlayStation),
        _ => return None,
    })
}

pub(super) fn compact(id: &str) -> Option<&'static str> {
    identity(id).map(|(name, _)| name)
}

pub(super) fn demo(index: usize) -> SystemTile<'static, Message> {
    let (id, full) = SYSTEMS[index];
    let (name, icon) = identity(id).unwrap_or((full, SystemIcon::Generic));
    SystemTile {
        name: name.into(),
        icon,
        games: Some(super::demo::GAME_COUNT),
        action: Message::Open(index),
    }
}

pub(super) fn tile(
    entry: Option<&Entry>,
    index: usize,
    games: Option<usize>,
) -> SystemTile<'_, Message> {
    use SystemIcon::*;
    let mut action = Message::Browse(index);
    let (name, icon) = match entry {
        Some(Entry::Folder(Location::Folder(folder))) => {
            let system = &folder.system;
            identity(&system.id).unwrap_or_else(|| {
                // Keep user-defined directories literal, abbreviate known long names.
                let name = if system.name.chars().count() > 12 {
                    &system.id
                } else {
                    &system.name
                };
                (name, Generic)
            })
        }
        Some(Entry::Folder(Location::AllGames)) => ("All Games", AllGames),
        Some(Entry::Folder(Location::Recent)) => ("Recent", Recent),
        Some(Entry::Folder(Location::Favorites)) => ("Favorites", Favorites),
        Some(Entry::Folder(Location::Collections)) => ("Collections", Collections),
        Some(other) => (super::browser_view::entry_name(other), Generic),
        None => {
            action = Message::PendingRow;
            ("…", Generic)
        }
    };
    SystemTile {
        name: name[..name.floor_char_boundary(1024)].into(),
        icon,
        games,
        action,
    }
}

impl Menu {
    pub(super) fn move_grid(&mut self, movement: Movement, repeat: bool) -> Option<bool> {
        let grid = self.grid?;
        if self.overlay() != Overlay::None {
            return None;
        }
        if let Some(browser) = &mut self.browser {
            if browser.location() != &Location::Root {
                return None;
            }
            let count = browser.listing().count()?;
            let next = destination(grid, browser.index(), count, movement, repeat);
            Some(browser.select(next))
        } else if self.system.is_none() {
            let from = self.systems.selected()?;
            let next = destination(grid, from, SYSTEMS.len(), movement, repeat);
            self.systems.select(next);
            Some(next != from)
        } else {
            None
        }
    }
}

pub(super) fn page(forward: bool) -> Movement {
    if forward {
        Movement::NextGroup
    } else {
        Movement::PreviousGroup
    }
}

fn destination(
    grid: SystemGrid,
    from: usize,
    count: usize,
    movement: Movement,
    repeat: bool,
) -> usize {
    use Movement::*;
    use Navigation::*;
    if count < 2 || from >= count {
        return from;
    }
    let columns = grid.columns;
    let size = grid.capacity();
    // Taps wrap; a held direction and a swipe stop at the boundary.
    let step = |i: usize, len: usize, forward: bool| match (forward, i) {
        (true, i) if i + 1 < len => i + 1,
        (false, i) if i > 0 => i - 1,
        _ if repeat => i,
        (true, _) => 0,
        (false, _) => len - 1,
    };
    match movement {
        List(First) => 0,
        List(Last) => count - 1,
        Left | Right => step(from, count, matches!(movement, Right)),
        List(Up | Down) => {
            let forward = matches!(movement, List(Down));
            if count <= columns {
                return step(from, count, forward);
            }
            let row = step(from / columns, count.div_ceil(columns), forward);
            (row * columns + from % columns).min(count - 1)
        }
        PreviousGroup | NextGroup | List(PageUp | PageDown) => {
            let forward = matches!(movement, NextGroup | List(PageDown));
            let start = step(from / size, count.div_ceil(size), forward) * size;
            // Prefer the same column on a short page, even if its final
            // row doesn't reach that column. Clamp only if no row has it.
            let column = (from % columns).min(count - start - 1);
            let last_row = (count - start - 1 - column) / columns;
            let row = (from % size / columns).min(last_row);
            start + row * columns + column
        }
    }
}
