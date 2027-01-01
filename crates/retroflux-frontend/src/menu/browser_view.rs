//! Launcher-specific labels, shoulder jumps and scroll positions.
use super::{Message, Movement, systems};
use retroflux_browser::{Arrange, Browser, Entry, Listing, Location, Notice};
use retroflux_ui::ListState;
use std::borrow::Cow;

mod preview;
pub(super) use preview::{last_played, play_time};
use retroflux_ui::clean::{Header, Hint, Icon, Row as CleanRow, Screen, Trailing};

pub(super) fn entry_name(entry: &Entry) -> &str {
    match entry {
        Entry::Folder(location) => location_name(location),
        Entry::Game(game) => &game.name,
    }
}

pub(super) fn location_name(location: &Location) -> &str {
    location.label()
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
        Notice::Publication => "Could not export library changes",
        Notice::ReadOnly => "Library storage unavailable — browsing only",
    }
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

    pub(super) fn navigate(
        &mut self,
        browser: &mut Browser,
        movement: Movement,
        repeat: bool,
    ) -> bool {
        let listing = browser.listing();
        let Some(count) = listing.count() else {
            return false;
        };
        let cursor = self.cursor(browser);
        if cursor.selected().is_none() || count == 0 || browser.details().is_some() {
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
            Movement::PreviousGroup | Movement::NextGroup => {
                return browser.jump_group(matches!(movement, Movement::NextGroup));
            }
        }
        browser.select(cursor.selected().unwrap())
    }

    pub fn draw(
        &mut self,
        screen: &mut Screen<'_, Message>,
        browser: &Browser,
        play: bool,
        header: Header<'_>,
        image: Option<retroflux_browser::Image>,
        visible: &mut Vec<usize>,
    ) -> Option<retroflux_ui::clean::SystemGrid> {
        let title = match browser.location() {
            Location::Folder(folder)
                if browser.depth() == 1
                    && matches!(folder.system.id.as_str(), "snes" | "snesna") =>
            {
                "Super Nintendo Entertainment System"
            }
            location => location_name(location),
        };
        screen.header(Header {
            title,
            context: "Retroflux",
            icon: Icon::Layers,
            ..header
        });
        let filtered = *browser.arrangement() != Arrange::Default;
        let help = if let Some(notice) = browser.notice() {
            notice_label(notice)
        } else if filtered {
            browser.arrangement().label()
        } else {
            ""
        };
        let mut hints = vec![Hint::new("+", "Settings", Message::Settings)];
        if browser.can_go_back() && browser.details().is_none() {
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
            listing if listing.count() == Some(0) => {
                screen.list(&mut ListState::default(), 1, |_| {
                    if filtered {
                        CleanRow::new("No matches", Message::Back).icon(Icon::Back)
                    } else {
                        CleanRow::new(empty_message(browser.location()), Message::Retry)
                            .icon(Icon::Reset)
                    }
                });
            }
            entries if browser.location() == &Location::Root => {
                return Some(screen.systems(
                    self.cursor(browser),
                    entries.count().unwrap(),
                    systems::PAGES,
                    |i| {
                        visible.push(i);
                        systems::tile(entries.get(i), i, browser.root_game_count(i))
                    },
                ));
            }
            entries => {
                if !matches!(browser.location(), Location::Collections)
                    && let Some(selected) = entries.get(browser.index())
                {
                    #[cfg(feature = "artwork-bench")]
                    if image.is_some()
                        && let Some(report) = super::ARTWORK_BOUND.get()
                    {
                        report(browser.index());
                    }
                    preview::draw(screen, selected, image, browser.artwork_pending());
                }
                let compact = !screen.stacked_preview();
                screen.list(self.cursor(browser), entries.count().unwrap(), |i| {
                    visible.push(i);
                    match entries.get(i) {
                        Some(entry) => entry_row(browser, entry, i, compact),
                        None => CleanRow::new("…", Message::PendingRow),
                    }
                });
            }
        }
        None
    }
}

fn action_label(browser: &Browser, play: bool) -> Option<&'static str> {
    match browser.listing() {
        Listing::Queued | Listing::Reading => None,
        Listing::Failed(_) => Some("Retry"),
        listing if listing.count() == Some(0) => {
            Some(if *browser.arrangement() == Arrange::Default {
                "Refresh"
            } else {
                "Clear"
            })
        }
        listing if listing.get(browser.index()).is_none() => None,
        _ if play && browser.game_selected() => Some("Play"),
        _ => Some("Open"),
    }
}

fn system_label(system: &retroflux_library::System, compact: bool) -> Cow<'_, str> {
    if !compact || system.id == system.name {
        return system.name.as_str().into();
    }
    systems::compact(&system.id)
        .map_or_else(|| system.id.to_ascii_uppercase().into(), Cow::Borrowed)
}

fn entry_row<'a>(
    browser: &Browser,
    entry: &'a Entry,
    index: usize,
    compact: bool,
) -> CleanRow<'a, Message> {
    let (icon, trailing) = match entry {
        Entry::Game(game) => {
            let collection = matches!(
                browser.location(),
                Location::AllGames | Location::Recent | Location::Favorites | Location::Playlist(_)
            );
            let favorite = !matches!(browser.location(), Location::Favorites) && game.is_favorite();
            let system = if collection {
                system_label(&game.system, compact)
            } else {
                "".into()
            };
            (Icon::Cartridge, Trailing::Game { system, favorite })
        }
        Entry::Folder(Location::Folder(folder)) if folder.linked_game.is_some() => {
            (Icon::Folder, Trailing::Value("Play link".into()))
        }
        Entry::Folder(Location::Folder(folder)) if folder.metadata.is_favorite() => (
            Icon::Folder,
            Trailing::Game {
                system: "".into(),
                favorite: true,
            },
        ),
        Entry::Folder(Location::Recent) => (Icon::Clock, Trailing::Chevron),
        Entry::Folder(Location::Favorites) => (Icon::Heart, Trailing::Chevron),
        Entry::Folder(Location::AllGames | Location::Collections) => {
            (Icon::Layers, Trailing::Chevron)
        }
        Entry::Folder(_) => (Icon::Folder, Trailing::Chevron),
    };
    CleanRow::new(preview::bounded(entry_name(entry)), Message::Browse(index))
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
    match browser.listing().get(browser.index()) {
        Some(Entry::Game(game)) => (&game.name, &game.system.name),
        Some(Entry::Folder(Location::Folder(folder))) => (&folder.name, &folder.system.name),
        _ => ("Library", "Retroflux"),
    }
}

#[cfg(test)]
mod tests;
