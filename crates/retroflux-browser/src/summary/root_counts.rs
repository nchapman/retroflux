//! Stock root tiles share the survey lease, not the theme's selection or media demand.
use super::*;
use history::location_key;
use retroflux_library::{GameOrder, GameScope};
use std::collections::HashMap;

// Shortcuts can be inserted before an existing tile. Like RetroArch's staged
// rows (menu_displaylist.c:6710, 4e43908), validate identity, not just offset.
type Cache = HashMap<blake3::Hash, Option<usize>>;

struct Pending {
    key: blake3::Hash,
    revision: u64,
    result: Receiver<io::Result<usize>>,
}

#[derive(Default)]
pub(crate) struct RootCounts {
    visible: Vec<usize>,
    cache: Cache,
    pending: Option<Pending>,
}

impl RootCounts {
    pub(crate) fn loading(&self) -> bool {
        !self.visible.is_empty() && self.pending.is_some()
    }

    pub(crate) fn invalidate(&mut self) {
        // Keep the receiver: even repeated reloads cannot pile up blocked reads.
        self.visible.clear();
        self.cache.clear();
    }

    pub(crate) fn activity_changed(&mut self, action: Action) {
        let shortcut = match action {
            Action::Favorite(_) => Location::Favorites,
            Action::Started(_) | Action::Finished(..) => Location::Recent,
        };
        self.cache.remove(&location_key(&shortcut));
    }
}

impl Browser {
    fn root_tile(&self, index: usize) -> Option<&Location> {
        match (self.location(), self.listing().get(index)) {
            (Location::Root, Some(Entry::Folder(location))) => Some(location),
            _ => None,
        }
    }

    /// Replace stock root tile demand after layout. Request rows separately;
    /// missing window rows become eligible when they arrive. Pass `&[]` to park.
    /// Completions use [`Update::Rows`]; they never replace the listing.
    pub fn request_root_counts(&mut self, visible: &[usize]) {
        self.root_counts.visible.clear();
        if !visible.is_empty() && self.location() == &Location::Root {
            self.root_counts
                .visible
                .extend(visible.iter().take(indexed::MAX_VISIBLE));
            self.start_root_count();
        }
    }

    /// A complete total for a resident root tile. Unrequested, pending and
    /// failed reads have no number. A successful empty result is `Some(0)`.
    /// Collections sums playlist memberships, including repeats across lists.
    /// [`Self::reload`] clears cached totals and retries failed reads on demand.
    pub fn root_game_count(&self, index: usize) -> Option<usize> {
        let key = location_key(self.root_tile(index)?);
        self.root_counts.cache.get(&key).copied().flatten()
    }

    pub(crate) fn start_root_count(&mut self) {
        if self.root_counts.visible.is_empty()
            || self.root_counts.pending.is_some()
            || self.saves.as_ref().is_some_and(Saves::busy)
        {
            return;
        }
        // Finish visible systems first: a cold All Games can reuse their totals.
        let next = self
            .root_counts
            .visible
            .iter()
            .filter_map(|&i| {
                let tile = self.root_tile(i)?;
                let key = location_key(tile);
                (!self.root_counts.cache.contains_key(&key)).then_some((key, tile))
            })
            .min_by_key(|(_, tile)| match tile {
                Location::Folder(_) => 0,
                Location::AllGames => 2,
                _ => 1,
            });
        let Some((key, tile)) = next else { return };
        let known = if *tile == Location::AllGames {
            self.root_counts.cache.clone()
        } else {
            Cache::new()
        };
        let survey = self.survey_for(tile);
        if let Ok(result) = self.wake.read(move || survey.tile_count(known)) {
            self.root_counts.pending = Some(Pending {
                key,
                revision: self.revision,
                result,
            });
        } else {
            self.root_counts.cache.insert(key, None);
        }
    }

    pub(crate) fn poll_root_counts(&mut self) -> Option<Update> {
        let read = self.root_counts.pending.as_ref()?;
        let count = match read.result.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
            Ok(result) => result.ok(),
        };
        let key = read.key;
        let current = read.revision == self.revision;
        self.root_counts.pending = None;
        let visible = || {
            self.root_counts
                .visible
                .iter()
                .filter_map(|&i| self.root_tile(i).map(location_key))
        };
        let changed = current && count.is_some() && visible().any(|k| k == key);
        if current {
            if self.root_counts.cache.len() >= indexed::MAX_VISIBLE {
                let keep: HashSet<_> = visible().collect();
                self.root_counts.cache.retain(|k, _| keep.contains(k));
            }
            self.root_counts.cache.insert(key, count);
        }
        // A failed or obsolete reply produces no update but must advance demand.
        if !changed {
            self.start_root_count();
        }
        changed.then_some(Update::Rows)
    }
}

impl Survey {
    fn tile_count(self, known: Cache) -> io::Result<usize> {
        if matches!(self.location, Location::Folder(_)) {
            return self
                .run(&[], true)?
                .counts
                .map(|c| c.games)
                .ok_or(io::ErrorKind::InvalidData.into());
        }
        let lease = self.source.acquire()?;
        let catalog = &lease.catalog;
        let extensions: Vec<_> = self.extensions.iter().map(String::as_str).collect();
        let extensions = extensions.as_slice();
        // Explicit indexed sessions must never fall back to portable files.
        // Use scope membership, not All Games' favorite flag count: a grouped
        // disc can still be independently favorited or played.
        if self.location != Location::Collections && catalog.defers_publication() {
            let view = match &self.managed {
                Some(index) => index.current(catalog, extensions)?,
                None => Some(catalog.all_games_view(extensions, 16)?),
            };
            if let Some(view) = view {
                let scope = match self.location {
                    Location::Recent => GameScope::Recent(RECENT_LIMIT),
                    Location::Favorites => GameScope::Favorites,
                    _ => GameScope::All,
                };
                return Ok(view.query(scope, GameOrder::Default)?.len());
            }
        }
        let complete = |report: CollectionRead| {
            (report.skipped_systems == 0)
                .then_some(report.games.len())
                .ok_or(io::ErrorKind::InvalidData.into())
        };
        match self.location {
            Location::Recent => complete(catalog.recent_report(extensions, RECENT_LIMIT)?),
            Location::Favorites => complete(catalog.favorites_report(extensions)?),
            Location::Collections => {
                let mut total = 0;
                for list in catalog.discover_collections()? {
                    total += complete(catalog.read_collection_report(&list, extensions)?)?;
                }
                Ok(total)
            }
            Location::AllGames => {
                let mut total = 0;
                for entry in catalog.read_root(extensions)? {
                    let Physical::Folder(folder) = entry else {
                        continue;
                    };
                    let tile = Location::Folder(folder);
                    if let Some(count) = known.get(&location_key(&tile)) {
                        total += count.ok_or(io::ErrorKind::InvalidData)?;
                    } else if let Location::Folder(folder) = tile {
                        catalog.visit_tree(&folder, extensions, |entry| {
                            if matches!(entry, Physical::Game(game) if !game.metadata.flag("nogamecount")) {
                                total += 1;
                            }
                            true
                        })?;
                    }
                }
                Ok(total)
            }
            _ => unreachable!("only root shortcuts"),
        }
    }
}
