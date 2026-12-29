//! Launcher-specific labels, shoulder jumps and scroll positions.
use super::{Message, Movement};
use retroflux_browser::{Arrange, Browser, Entry, Listing, Location, Notice};
use retroflux_ui::ListState;
use retroflux_ui::clean::{Header, Hint, Icon, Row as CleanRow, Screen, Trailing};

pub(super) fn entry_name(entry: &Entry) -> &str {
    match entry {
        Entry::Folder(location) => location_name(location),
        Entry::Game(game) => &game.name,
    }
}

pub(super) fn location_name(location: &Location) -> &str {
    match location {
        Location::Root => "Library",
        Location::Folder(folder) => &folder.name,
        Location::AllGames => "All Games",
        Location::Recent => "Recently Played",
        Location::Favorites => "Favorites",
        Location::Collections => "Collections",
        Location::Playlist(list) => &list.name,
    }
}

// ES-DE 0b2897d RatingComponent::getRatingValue uses half-star increments.
pub(super) fn rating(metadata: &retroflux_library::Metadata) -> f32 {
    (metadata.rating() * 10.).round() * 0.5
}

fn empty_message(location: &Location) -> &'static str {
    match location {
        Location::Root => "No systems found",
        Location::Folder(_) => "Empty folder",
        Location::Collections => "No collections",
        Location::Playlist(_) => "No games in this collection",
        Location::AllGames => "No games available",
        Location::Favorites => "No favorites available",
        Location::Recent => "No recent games available",
    }
}

fn notice_label(notice: Notice) -> &'static str {
    match notice {
        Notice::NavigationSave => "Could not save library position",
        Notice::RecentSave => "Could not save play statistics",
        Notice::ZoomSave => "Could not save UI size",
        Notice::FavoritesSave => "Could not save favorites",
        Notice::HistoryUnavailable => "History and UI size won't save",
        Notice::PartialRead => "Some gamelists could not be read",
    }
}

// Folders and games are sorted independently. Adjacent non-letter initials
// (including numbers) share a group within each section.
fn group(entry: &Entry) -> (bool, Option<char>) {
    let title = match entry {
        Entry::Game(game) => game.sort_title(),
        Entry::Folder(location) => location_name(location),
    };
    let letter = title
        .chars()
        .next()
        .filter(|c| c.is_alphabetic())
        .and_then(|c| c.to_lowercase().next());
    (!matches!(entry, Entry::Game(_)), letter)
}

#[derive(Default)]
pub(super) struct BrowserView {
    // Retain the parent viewport on Back, without putting layout state in history.
    cursors: Vec<ListState>,
}

impl BrowserView {
    pub(super) fn cursor(&mut self, browser: &Browser) -> &mut ListState {
        self.cursors
            .resize_with(browser.depth() + 1, ListState::default);
        let cursor = self.cursors.last_mut().unwrap();
        let index = browser.index();
        // New shortcuts and cleared filters can put the selection beyond
        // the old layout's range. Never confirm a clamped, unrelated row.
        if cursor.selected() != Some(index) {
            cursor.select(index);
            if cursor.selected() != Some(index) {
                *cursor = ListState::new(index);
            }
        }
        cursor
    }

    fn navigate(&mut self, browser: &mut Browser, movement: Movement, repeat: bool) -> bool {
        let Listing::Ready(entries) = browser.listing() else {
            return false;
        };
        let cursor = self.cursor(browser);
        let Some(index) = cursor.selected() else {
            return false;
        };
        if entries.is_empty() || browser.details().is_some() {
            return false;
        }
        match movement {
            _ if browser.arrangement().is_sorted()
                || matches!(
                    browser.location(),
                    Location::Recent | Location::Collections | Location::Playlist(_)
                ) =>
            {
                // Collections and history use page jumps rather than title initials.
                movement.apply(cursor, repeat);
            }
            Movement::List(_) | Movement::Left | Movement::Right => {
                movement.apply(cursor, repeat);
            }
            Movement::PreviousGroup if index > 0 => {
                // The previous row belongs to the group we want in both cases:
                // inside a group and already at its first row.
                let key = group(&entries[index - 1]);
                let first = entries[..index]
                    .iter()
                    .rposition(|e| group(e) != key)
                    .map_or(0, |i| i + 1);
                cursor.select(first);
            }
            Movement::PreviousGroup => {}
            Movement::NextGroup => {
                let key = group(&entries[index]);
                if let Some(next) = (index + 1..entries.len()).find(|&i| group(&entries[i]) != key)
                {
                    cursor.select(next);
                }
            }
        }
        browser.select(cursor.selected().unwrap())
    }

    pub fn enter_library(browser: &mut Browser) {
        if browser.depth() == 0
            && let Some((entries, selected)) = browser.root_listing()
        {
            // A new library may have empty Recents ahead of its first system.
            // A restored child, on the other hand, is already open.
            let index = if selected == 0 {
                entries
                    .iter()
                    .position(|entry| matches!(entry, Entry::Folder(Location::Folder(_))))
                    .unwrap_or(selected)
            } else {
                selected
            };
            browser.enter_root(index);
        }
    }

    fn tabs(browser: &Browser) -> Option<(&[Entry], usize)> {
        (browser.depth() == 1 && *browser.arrangement() == Arrange::Default)
            .then(|| browser.root_listing())
            .flatten()
    }

    pub fn can_back(browser: &Browser, stock: bool) -> bool {
        browser.details().is_some()
            || (browser.can_go_back() && (!stock || Self::tabs(browser).is_none()))
    }

    pub fn navigate_listing(
        &mut self,
        browser: &mut Browser,
        movement: Movement,
        repeat: bool,
        stock: bool,
    ) -> bool {
        if stock
            && let Some((entries, active)) = Self::tabs(browser)
            && let Some(index) = movement.tab(active, entries.len())
        {
            return self.switch_system(browser, index);
        }
        self.navigate(browser, movement, repeat)
    }

    pub fn switch_system(&mut self, browser: &mut Browser, index: usize) -> bool {
        let Some((entries, active)) = Self::tabs(browser) else {
            return false;
        };
        if index == active || index >= entries.len() || browser.details().is_some() {
            return false;
        }
        browser.back();
        browser.open(index, false);
        self.cursors.truncate(1);
        true
    }

    pub fn draw(
        &mut self,
        screen: &mut Screen<'_, Message>,
        browser: &Browser,
        play: bool,
        header: Header<'_>,
        tabs: bool,
    ) {
        let active = tabs.then(|| Self::tabs(browser)).flatten();
        let location = location_name(browser.location());
        let title = if active.is_some() {
            "Library"
        } else {
            location
        };
        screen.header(Header {
            title,
            context: "Retroflux",
            icon: Icon::Layers,
            ..header
        });
        if let Some((entries, index)) = active {
            let labels: Vec<_> = entries.iter().map(tab_label).collect();
            let names: Vec<_> = labels.iter().map(String::as_str).collect();
            screen.tabs(&names, index, Message::SystemTab);
        }
        let filtered = *browser.arrangement() != Arrange::Default;
        let help = if let Some(notice) = browser.notice() {
            notice_label(notice)
        } else if filtered {
            browser.arrangement().label()
        } else {
            ""
        };
        let mut hints = vec![Hint::new("+", "Settings", Message::Settings)];
        if Self::can_back(browser, tabs) && browser.details().is_none() {
            hints.push(Hint::new(
                "B",
                if filtered { "Clear" } else { "Back" },
                Message::Back,
            ));
        }
        if browser.game_selected() {
            hints.push(Hint::new("Y", "Actions", Message::Actions));
        }
        if let Some(label) = action_label(browser, play) {
            hints.push(Hint::new("A", label, Message::Confirm));
        }
        screen.footer(help, hints);
        match browser.listing() {
            Listing::Queued | Listing::Reading => screen.message("Loading…"),
            Listing::Failed(kind) => {
                screen.list(&mut ListState::default(), 1, |_| {
                    CleanRow::new(format!("Could not open folder: {kind}"), Message::Retry)
                        .icon(Icon::Reset)
                });
            }
            Listing::Ready(entries) if entries.is_empty() => {
                screen.list(&mut ListState::default(), 1, |_| {
                    if filtered {
                        CleanRow::new("No matches", Message::Back).icon(Icon::Back)
                    } else {
                        CleanRow::new(empty_message(browser.location()), Message::Retry)
                            .icon(Icon::Reset)
                    }
                });
            }
            Listing::Ready(entries) => {
                screen.list(self.cursor(browser), entries.len(), |i| {
                    entry_row(browser, &entries[i], i)
                });
            }
        }
    }
}

fn action_label(browser: &Browser, play: bool) -> Option<&'static str> {
    match browser.listing() {
        Listing::Queued | Listing::Reading => None,
        Listing::Failed(_) => Some("Retry"),
        Listing::Ready(entries) if entries.is_empty() => {
            Some(if *browser.arrangement() == Arrange::Default {
                "Refresh"
            } else {
                "Clear"
            })
        }
        Listing::Ready(_) if play && browser.game_selected() => Some("Play"),
        Listing::Ready(_) => Some("Open"),
    }
}

fn entry_row<'a>(browser: &Browser, entry: &'a Entry, index: usize) -> CleanRow<'a, Message> {
    let (icon, trailing) = match entry {
        Entry::Game(game) => {
            let collection = matches!(
                browser.location(),
                Location::AllGames | Location::Recent | Location::Favorites | Location::Playlist(_)
            );
            let favorite = !matches!(browser.location(), Location::Favorites) && game.is_favorite();
            let trailing = match (collection, favorite) {
                (true, true) => Trailing::Value(format!("{}  ★", game.system.name).into()),
                (true, false) => Trailing::Value(game.system.name.as_str().into()),
                (false, true) => Trailing::Value("★".into()),
                (false, false) => Trailing::Chevron,
            };
            (Icon::Cartridge, trailing)
        }
        Entry::Folder(Location::Folder(_)) if browser.depth() == 0 => {
            (Icon::Controller, Trailing::Chevron)
        }
        Entry::Folder(Location::Folder(folder)) if folder.linked_game.is_some() => {
            (Icon::Folder, Trailing::Value("Play link".into()))
        }
        Entry::Folder(Location::Folder(folder)) if folder.metadata.is_favorite() => {
            (Icon::Folder, Trailing::Value("★".into()))
        }
        Entry::Folder(Location::Recent) => (Icon::Clock, Trailing::Chevron),
        Entry::Folder(Location::Favorites) => (Icon::Heart, Trailing::Chevron),
        Entry::Folder(Location::AllGames | Location::Collections) => {
            (Icon::Layers, Trailing::Chevron)
        }
        Entry::Folder(_) => (Icon::Folder, Trailing::Chevron),
    };
    CleanRow::new(entry_name(entry), Message::Browse(index))
        .icon(icon)
        .trailing(trailing)
}

pub(super) fn action_rows(
    browser: &Browser,
    play: bool,
    emulator: bool,
) -> Vec<(&'static str, Icon, Message)> {
    let details = if browser.linked_selected() {
        ("Open folder", Icon::Folder)
    } else {
        ("Details", Icon::Info)
    };
    let mut rows = vec![(details.0, details.1, Message::Details)];
    if let Some(starred) = browser.favorite_selected() {
        rows.push((
            if starred { "Unfavorite" } else { "Favorite" },
            Icon::Heart,
            Message::ToggleFavorite,
        ));
    }
    if play {
        rows.push(("Start Fresh", Icon::Reset, Message::StartFresh));
        if emulator {
            rows.push(("Emulator", Icon::Controller, Message::Emulator));
        }
    }
    rows.push(("Sort & filter", Icon::Sliders, Message::Organize));
    rows.push(("Settings", Icon::Gear, Message::Settings));
    rows
}

pub(super) fn action_title(browser: &Browser) -> (&str, &str) {
    if let Listing::Ready(entries) = browser.listing() {
        match entries.get(browser.index()) {
            Some(Entry::Game(game)) => return (&game.name, &game.system.name),
            Some(Entry::Folder(Location::Folder(folder))) => {
                return (&folder.name, &folder.system.name);
            }
            _ => {}
        }
    }
    ("Library", "Retroflux")
}

pub(super) fn system_label(id: &str) -> String {
    // Keep the system and variant recognizable even in a full tab strip.
    match id {
        "amiga1200" => "A1200",
        "amiga600" => "A600",
        "amigacd32" => "CD32",
        "amstradcpc" => "CPC",
        "androidapps" => "A-APPS",
        "androidgames" => "A-GAME",
        "apple2gs" => "A2GS",
        "archimedes" => "ARCH",
        "arduboy" => "ARDU",
        "astrocde" => "BALLY",
        "atari2600" => "A2600",
        "atari5200" => "A5200",
        "atari7800" => "A7800",
        "atari800" => "A800",
        "atarijaguar" => "JAG",
        "atarijaguarcd" => "JAG CD",
        "atarilynx" => "LYNX",
        "atomiswave" => "AW",
        "bbcmicro" => "BBC",
        "cdimono1" => "CD-I",
        "chailove" => "CHAI",
        "channelf" => "CH F",
        "colecovision" => "COLECO",
        "consolearcade" => "C-ARC",
        "crvision" => "CRV",
        "dragon32" => "D32",
        "dreamcast" => "DC",
        "electron" => "ELK",
        "emulators" => "EMUS",
        "famicom" => "FC",
        "fmtowns" => "TOWNS",
        "fpinball" => "FPIN",
        "gameandwatch" => "G&W",
        "gamecom" => "G.COM",
        "gamegear" => "GG",
        "gmaster" => "GMSTR",
        "intellivision" => "INTV",
        "laserdisc" => "LD",
        "lcdgames" => "LCD",
        "lowresnx" => "LR NX",
        "macintosh" => "MAC",
        "mame-advmame" => "ADVM",
        "mastersystem" => "SMS",
        "megacd" => "MCD",
        "megacdjp" => "MCD JP",
        "megadrive" => "MD",
        "megadrivejp" => "MD JP",
        "megaduck" => "DUCK",
        "msxturbor" => "MSX TR",
        "multivision" => "OMV",
        "naomigd" => "NAO GD",
        "neogeocd" => "NGCD",
        "neogeocdjp" => "NGCD JP",
        "odyssey2" => "O2",
        "openbor" => "BOR",
        "pcarcade" => "PC ARC",
        "pcengine" => "PCE",
        "pcenginecd" => "PCE CD",
        "pico8" => "PICO-8",
        "pokemini" => "PKMINI",
        "psx" => "PS1",
        "samcoupe" => "SAM",
        "satellaview" => "BS-X",
        "saturnjp" => "SAT JP",
        "scummvm" => "SCUMM",
        "sega32x" => "32X",
        "sega32xjp" => "32X JP",
        "sega32xna" => "32X NA",
        "solarus" => "SOL",
        "spectravideo" => "SVI",
        "supergrafx" => "SGX",
        "supervision" => "SV",
        "supracan" => "A'CAN",
        "tanodragon" => "TANO",
        "triforce" => "TRI",
        "videopac" => "VPAC",
        "vircon32" => "V32",
        "virtualboy" => "VB",
        "vpinball" => "VPIN",
        "windows" => "WIN",
        "windows3x" => "WIN 3X",
        "windows9x" => "WIN 9X",
        "wonderswan" => "WS",
        "wonderswancolor" => "WSC",
        "xbox360" => "X360",
        "xboxone" => "XB1",
        "zmachine" => "Z-MACH",
        "zxspectrum" => "ZX",
        id => return id.to_uppercase(),
    }
    .into()
}

fn tab_label(entry: &Entry) -> String {
    match entry {
        Entry::Folder(Location::Folder(folder)) => system_label(&folder.system.id),
        Entry::Folder(Location::Recent) => "Recent".into(),
        _ => entry_name(entry).into(),
    }
}

#[cfg(test)]
mod tests;
