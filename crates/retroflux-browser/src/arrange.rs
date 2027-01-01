//! One temporary view of a listing. Re-read the underlying page when the
//! view changes rather than retaining a second copy of a large collection.
use super::*;
use std::cmp::{Ordering, Reverse};

/// Local presentation choices, never written into the shared ES-DE library.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Arrange {
    #[default]
    Default,
    FavoritesFirst,
    RecentlyPlayed,
    MostPlayed,
    PlayTime,
    Rating,
    Completed,
    Unplayed,
    Search(String),
}

impl From<&Arrange> for retroflux_library::GameOrder {
    fn from(mode: &Arrange) -> Self {
        match mode {
            Arrange::Default => Self::Default,
            Arrange::FavoritesFirst => Self::FavoritesFirst,
            Arrange::RecentlyPlayed => Self::RecentlyPlayed,
            Arrange::MostPlayed => Self::MostPlayed,
            Arrange::PlayTime => Self::PlayTime,
            Arrange::Rating => Self::Rating,
            Arrange::Completed => Self::Completed,
            Arrange::Unplayed => Self::Unplayed,
            Arrange::Search(term) => Self::Search(term.clone()),
        }
    }
}

fn title_matches(game: &Game, query: &str) -> bool {
    game.name.to_uppercase().contains(query)
}

impl Arrange {
    pub fn label(&self) -> &str {
        match self {
            Self::Default => "Default order",
            Self::FavoritesFirst => "Favorites first",
            Self::RecentlyPlayed => "Last played",
            Self::MostPlayed => "Most played",
            Self::PlayTime => "Play time",
            Self::Rating => "Highest rated",
            Self::Completed => "Completed only",
            Self::Unplayed => "Unplayed only",
            Self::Search(_) => "Search titles",
        }
    }

    pub fn is_sorted(&self) -> bool {
        matches!(
            self,
            Self::FavoritesFirst
                | Self::RecentlyPlayed
                | Self::MostPlayed
                | Self::PlayTime
                | Self::Rating
        )
    }

    pub(super) fn apply(&self, entries: &mut Vec<Entry>, mut excluded: impl FnMut(PathBuf)) {
        match self {
            Self::Default => (),
            Self::Completed | Self::Unplayed => {
                entries.retain(|e| matches!(e, Entry::Game(g) if !self.excludes(g)))
            }
            Self::Search(term) => {
                let query = term.to_uppercase();
                entries.retain_mut(|entry| {
                    let Entry::Game(game) = entry else {
                        return false;
                    };
                    if title_matches(game, &query) {
                        return true;
                    }
                    excluded(std::mem::take(&mut game.path));
                    false
                });
            }
            _ => self.sort(entries),
        }
    }

    pub(super) fn excludes(&self, game: &Game) -> bool {
        match self {
            Self::Completed => !game.metadata.flag("completed"),
            Self::Unplayed => game.play_count() > 0,
            Self::Search(term) => !title_matches(game, &term.to_uppercase()),
            _ => false,
        }
    }

    fn numeric_key(&self, game: &Game) -> Reverse<u64> {
        Reverse(match self {
            Self::FavoritesFirst => u64::from(game.is_favorite()),
            Self::MostPlayed => game.play_count(),
            Self::PlayTime => game.play_time().as_secs(),
            Self::Rating => u64::from(game.metadata.rating().abs().to_bits()),
            _ => 0,
        })
    }

    pub(super) fn order_changed(&self, old: &Game, new: &Game) -> bool {
        match self {
            Self::RecentlyPlayed => old.recent_key() != new.recent_key(),
            _ => self.numeric_key(old) != self.numeric_key(new),
        }
    }

    // Folder rows always precede games. Stable sorting preserves the catalog's
    // title/collection order for equal values on the initial read.
    pub(super) fn sort(&self, entries: &mut [Entry]) {
        let games = entries.partition_point(|e| matches!(e, Entry::Folder(_)));
        let games = &mut entries[games..];
        let key = |entry: &Entry| {
            let Entry::Game(game) = entry else {
                unreachable!()
            };
            self.numeric_key(game)
        };
        match self {
            Self::RecentlyPlayed => games.sort_by(|a, b| match (a, b) {
                (Entry::Game(a), Entry::Game(b)) => a.recent_key().cmp(&b.recent_key()),
                _ => Ordering::Equal,
            }),
            Self::FavoritesFirst | Self::MostPlayed | Self::PlayTime | Self::Rating => {
                games.sort_by_cached_key(key)
            }
            _ => (),
        }
    }
}

#[derive(PartialEq, Eq)]
pub(super) enum Refilter {
    Remove,
    // A newly matching game needs a discovery read. Keep the old listing
    // interactive until its replacement lands, as with a window refresh.
    Reopen,
    Reading,
}

impl Browser {
    pub fn arrangement(&self) -> &Arrange {
        &self.page.arrange
    }

    /// Apply a local game filter or ordering to this page. Back restores the
    /// normal listing. The All Games page gives a library-wide title search.
    pub fn arrange(&mut self, mode: Arrange) {
        if self.details.is_some()
            || matches!(self.location(), Location::Root | Location::Collections)
        {
            return;
        }
        self.remember_cursor();
        self.page = Page::new(self.page.location.clone());
        self.page.arrange = mode;
    }

    // A resident search has no worker order to refresh. Keep the selected
    // game when earlier matches leave, otherwise prefer the following row.
    pub(super) fn refilter_search(&mut self) -> bool {
        if self.page.refilter != Some(Refilter::Remove) {
            return false;
        }
        self.page.refilter = None;
        let (Arrange::Search(term), Listing::Ready(entries)) =
            (&self.page.arrange, &mut self.page.listing)
        else {
            return false;
        };
        let query = term.to_uppercase();
        let before = entries.len();
        let mut row = 0;
        entries.retain_mut(|entry| {
            if let Entry::Game(game) = entry {
                if title_matches(game, &query) {
                    row += 1;
                    return true;
                }
                // Later description commits can qualify the same path again.
                self.page.excluded.insert(std::mem::take(&mut game.path));
            }
            self.page.index -= usize::from(row < self.page.index);
            false
        });
        if entries.len() == before {
            return false;
        }
        self.page.index = self.page.index.min(entries.len().saturating_sub(1));
        self.remember();
        true
    }

    pub(super) fn remember_cursor(&mut self) {
        let Some(entry) = self.page.selected() else {
            return;
        };
        let Some(path) = entry.path() else { return };
        // Remember identities, not offsets or snapshots, across folder re-entry.
        let Some(key) = self.page.location.cursor_key() else {
            return;
        };
        self.cursors.retain(|(k, _)| *k != key);
        self.cursors.push_front((key, path.to_owned()));
        self.cursors.truncate(32);
    }
}

impl Location {
    pub(super) fn cursor_key(&self) -> Option<blake3::Hash> {
        match self {
            Self::Root => None,
            Self::Folder(folder) => Some(blake3::hash(folder.path.as_os_str().as_encoded_bytes())),
            _ => Some(history::location_key(self)),
        }
    }
}

impl Entry {
    pub(super) fn path(&self) -> Option<&Path> {
        match self {
            Self::Game(game) => Some(&game.path),
            Self::Folder(Location::Folder(folder)) => Some(&folder.path),
            Self::Folder(Location::Playlist(list)) => Some(&list.path),
            _ => None,
        }
    }
}

impl PageRead {
    pub(super) fn arranged(mut self, mode: &Arrange) -> Self {
        mode.apply(&mut self.entries, |path| {
            self.excluded.insert(path);
        });
        if !self.excluded.is_empty() {
            self.entries.shrink_to_fit();
        }
        self
    }
}
