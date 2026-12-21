//! Launcher-specific labels, shoulder jumps and scroll positions.
use retroflux_ui::{ListState, column, image, paragraph, row, spacer, text};

use super::{Message, Movement, View};
use crate::power::Battery;
use crate::ui::{MUTED, item, menu_list, title};
use retroflux_browser::{Browser, Entry, Listing, Location, Notice};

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

    pub fn navigate(&mut self, browser: &mut Browser, movement: Movement, repeat: bool) -> bool {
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

    pub fn view<'a>(
        &'a mut self,
        browser: &'a mut Browser,
        width: f32,
        battery: Option<Battery>,
    ) -> (View<'a>, Option<&'static str>) {
        let artwork = browser.artwork(browser.details().is_none() && width >= 480.0);
        let browser = &*browser;
        let cursor = self.cursor(browser);
        if let Some(game) = browser.details() {
            let filename = game.path.file_name().unwrap_or_default().to_string_lossy();
            let mut fields = vec![
                title(&game.name),
                text(game.system.name.as_str(), 22.0),
                text(filename, 18.0).color(MUTED),
            ];
            let metadata = &game.metadata;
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
                    fields.push(text(summary.join(" · "), 20.0));
                }
                if let Some(desc) = metadata.description() {
                    fields.push(paragraph(desc, 18., 4).color(MUTED));
                }
            }
            let details = column(fields).gap(8.0).padding_x(16.0).grow();
            return (details, None);
        }
        let heading = browser.notice().map(notice_label).unwrap_or_else(|| {
            if *browser.arrangement() == retroflux_browser::Arrange::Default {
                location_name(browser.location())
            } else {
                browser.arrangement().label()
            }
        });
        let message = |label| column([spacer(), text(label, 26.0).center_text(), spacer()]).grow();
        let (content, action) = match browser.listing() {
            Listing::Queued | Listing::Reading => (message("Loading…"), None),
            Listing::Failed(kind) => (
                column([
                    spacer(),
                    text("Could not open folder", 26.0).center_text(),
                    text(kind.to_string(), 20.0).center_text().color(MUTED),
                    spacer(),
                ])
                .gap(8.0)
                .grow()
                .on_click(Message::Retry)
                .focused(true),
                Some("Retry"),
            ),
            Listing::Ready(entries)
                if entries.is_empty()
                    && *browser.arrangement() != retroflux_browser::Arrange::Default =>
            {
                (
                    message("No matches").on_click(Message::Back).focused(true),
                    Some("Clear"),
                )
            }
            Listing::Ready(entries) if entries.is_empty() => (
                message(empty_message(browser.location()))
                    .on_click(Message::Retry)
                    .focused(true),
                Some("Refresh"),
            ),
            Listing::Ready(entries) => {
                let rows = menu_list(cursor, entries.len(), 48.0, move |i, selected| {
                    let status = match &entries[i] {
                        Entry::Game(game) => {
                            let mut status = String::new();
                            if matches!(
                                browser.location(),
                                Location::AllGames
                                    | Location::Recent
                                    | Location::Favorites
                                    | Location::Playlist(_)
                            ) {
                                status = browser.system_label(game);
                            }
                            if !matches!(browser.location(), Location::Favorites)
                                && game.is_favorite()
                            {
                                if !status.is_empty() {
                                    status.push_str("  ");
                                }
                                status.push('★');
                            }
                            status
                        }
                        Entry::Folder(Location::Folder(folder)) if folder.linked_game.is_some() => {
                            "Play link".into()
                        }
                        Entry::Folder(Location::Folder(folder))
                            if folder.metadata.is_favorite() =>
                        {
                            "Folder  ★".into()
                        }
                        _ => "Folder".into(),
                    };
                    item(entry_name(&entries[i]), selected, status).on_click(Message::Browse(i))
                });
                let content = if let Some((w, h, pixels)) = artwork {
                    let scale = (width * 0.33 / w as f32).min(230.0 / h as f32);
                    let cover = image(w, h, pixels)
                        .width(w as f32 * scale)
                        .height(h as f32 * scale);
                    row([rows, cover]).gap(16.0).grow()
                } else {
                    rows
                };
                (content, Some("Open"))
            }
        };
        let header = if let Some(battery) = battery {
            row([title(heading).grow(), battery.badge()])
        } else {
            title(heading)
        };
        (column([header, content]).grow(), action)
    }
}

#[cfg(test)]
mod tests;
