//! Launcher-specific labels, shoulder jumps and scroll positions.
use super::{Message, Movement, controls};
use retroflux_browser::{Arrange, Browser, Entry, Listing, Location, Notice};
use retroflux_library::System;
use retroflux_ui::clean::{Header, Hint, Icon, Row as CleanRow, Screen, Trailing};
use retroflux_ui::{ListState, Viewport};
use std::sync::Arc;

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
    systems: Vec<Arc<System>>,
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

    // The browser owns the parent listing. Retain only system identities, not
    // root indices: playing a game can insert new shortcuts before the systems.
    pub fn remember_systems(&mut self, browser: &Browser) {
        if browser.depth() == 0
            && let Listing::Ready(entries) = browser.listing()
        {
            self.systems = entries
                .iter()
                .filter_map(|entry| match entry {
                    Entry::Folder(Location::Folder(folder)) => Some(folder.system.clone()),
                    _ => None,
                })
                .collect();
        }
    }

    fn active_system(&self, browser: &Browser) -> Option<usize> {
        if self.systems.len() < 2
            || browser.depth() != 1
            || browser.details().is_some()
            || *browser.arrangement() != Arrange::Default
        {
            return None;
        }
        let Location::Folder(folder) = browser.location() else {
            return None;
        };
        self.systems
            .iter()
            .position(|system| system.root == folder.system.root)
    }

    pub fn navigate_listing(
        &mut self,
        browser: &mut Browser,
        movement: Movement,
        repeat: bool,
        tabs: bool,
    ) -> bool {
        // The tab strip labels L/R. Keep initial jumps on the D-pad while it
        // is visible. Explicit PageUp/PageDown remain available on L2/R2.
        let movement = if tabs && let Some(active) = self.active_system(browser) {
            let count = self.systems.len();
            match movement {
                Movement::PreviousGroup => {
                    return self.switch_system(browser, (active + count - 1) % count);
                }
                Movement::NextGroup => return self.switch_system(browser, (active + 1) % count),
                Movement::Left => Movement::PreviousGroup,
                Movement::Right => Movement::NextGroup,
                Movement::List(_) => movement,
            }
        } else {
            movement
        };
        self.navigate(browser, movement, repeat)
    }

    pub fn switch_system(&mut self, browser: &mut Browser, index: usize) -> bool {
        if self
            .active_system(browser)
            .is_none_or(|active| active == index)
        {
            return false;
        }
        let Some(target) = self.systems.get(index) else {
            return false;
        };
        browser.back();
        if let Listing::Ready(entries) = browser.listing()
            && let Some(row) = entries.iter().position(|entry| {
                matches!(entry,
                Entry::Folder(Location::Folder(folder)) if folder.system.root == target.root)
            })
        {
            browser.open(row, false);
        }
        self.cursors.truncate(1);
        true
    }

    pub fn draw(
        &mut self,
        screen: &mut Screen<'_, Message>,
        browser: &mut Browser,
        viewport: Viewport,
        play: bool,
        header: Header<'_>,
        tabs: bool,
    ) {
        let artwork =
            browser.artwork(browser.details().is_none() && viewport.logical_size().0 >= 480.);
        if let Some(game) = browser.details() {
            screen.header(Header {
                title: &game.name,
                context: &game.system.name,
                icon: Icon::Cartridge,
                ..header
            });
            let filename = game.path.file_name().unwrap_or_default().to_string_lossy();
            screen.footer(&filename, [Hint::new("B", "Back", Message::Back)]);
            let metadata = &game.metadata;
            let mut fields = Vec::new();
            if !metadata.is_suppressed() {
                let mut summary: Vec<_> = [metadata.developer(), metadata.genre()]
                    .into_iter()
                    .flatten()
                    .map(str::to_owned)
                    .collect();
                let stars = rating(metadata);
                if stars > 0. {
                    summary.push(format!("{stars}/5 ★"));
                }
                if !summary.is_empty() {
                    fields.push(summary.join(" · "));
                }
                let plays = game.play_count();
                let minutes = game.play_time().as_secs() / 60;
                let state = if metadata.flag("completed") {
                    "Completed"
                } else if plays == 0 {
                    "Unplayed"
                } else {
                    "In progress"
                };
                fields.push(format!(
                    "{state} · Plays: {plays} · {}h {}m",
                    minutes / 60,
                    minutes % 60
                ));
                if let Some(last) = game.last_played() {
                    fields.push(format!("Last played: {}", last.date()));
                }
                if let Some(desc) = metadata.description() {
                    fields.push(desc.to_owned());
                }
            }
            if fields.is_empty() {
                fields.push("No metadata available".to_owned());
            }
            screen.message(&fields.join("\n"));
            return;
        }
        let active = tabs.then(|| self.active_system(browser)).flatten();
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
        if let Some(active) = active {
            let labels: Vec<_> = self
                .systems
                .iter()
                .map(|system| system.id.as_str())
                .collect();
            screen.tabs(&labels, active, Message::SystemTab);
        }
        let filtered = *browser.arrangement() != Arrange::Default;
        let help = if let Some(notice) = browser.notice() {
            notice_label(notice)
        } else if filtered {
            browser.arrangement().label()
        } else if active.is_some() {
            location
        } else {
            ""
        };
        let mut hints = vec![Hint::new("+", "Settings", Message::Settings)];
        if browser.can_go_back() {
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
                if artwork.is_some() {
                    screen.preview(entry_name(&entries[browser.index()]), artwork, "");
                }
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
                (false, false) => Trailing::None,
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

pub(super) fn action_rows(browser: &Browser, play: bool) -> Vec<(&'static str, Icon, Message)> {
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
    }
    rows.push(("Sort & filter", Icon::Sliders, Message::Organize));
    rows.push(("App Settings", Icon::Settings, Message::Settings));
    rows
}

pub(super) fn actions(
    screen: &mut Screen<'_, Message>,
    cursor: &mut ListState,
    browser: &Browser,
    play: bool,
    header: Header<'_>,
) {
    let context = match browser.listing() {
        Listing::Ready(entries) => entries.get(browser.index()).map(entry_name),
        _ => None,
    }
    .unwrap_or("Library");
    screen.header(Header {
        title: "Game Actions",
        context,
        icon: Icon::Cartridge,
        ..header
    });
    let rows = action_rows(browser, play);
    screen.footer("", controls("Select"));
    screen.list(cursor, rows.len(), |i| {
        let (label, icon, action) = rows[i];
        let trailing = match action {
            Message::StartFresh | Message::ToggleFavorite => Trailing::None,
            _ => Trailing::Chevron,
        };
        CleanRow::new(label, action).icon(icon).trailing(trailing)
    });
}

#[cfg(test)]
mod tests;
