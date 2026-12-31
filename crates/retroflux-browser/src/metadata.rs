//! The browser supplies physical games in presentation order. The service
//! owns the scroll delay, deduplication, network and publication workers.
#[cfg(test)]
mod tests;

use super::*;
use retroflux_metadata::{Mode, Service};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

const MAX_VIEWPORT: usize = 256;

#[derive(Default)]
pub(super) struct Downloads {
    service: Option<Service>,
    retry_start: Option<Instant>,
    library: bool,
    // Avoid cloning game metadata on every layout of an unchanged viewport.
    paths: Vec<PathBuf>,
    visible: usize,
    changes: Vec<PathBuf>,
}

impl Downloads {
    pub(super) fn pending(&self) -> bool {
        self.service.as_ref().is_some_and(Service::pending)
    }
}

#[derive(Clone, Copy)]
enum Window<'a> {
    Selected,
    Nearby,
    Library(&'a [usize]),
}

impl Page {
    fn metadata_games(&self, window: Window<'_>) -> (Vec<&Game>, usize) {
        let Listing::Ready(entries) = &self.listing else {
            return (vec![], 0);
        };
        let indices = match window {
            Window::Library(indices) => indices,
            // A scoped request from a folder doesn't authorize its neighbours.
            _ if !matches!(self.selected(), Some(Entry::Game(_))) => return (vec![], 0),
            _ => &[],
        };
        let mut seen = HashSet::new();
        let mut game = |index: usize| match entries.get(index) {
            Some(Entry::Game(game)) if seen.insert(&game.path) => Some(game),
            _ => None,
        };
        let mut games: Vec<_> = std::iter::once(self.index)
            .chain(indices.iter().copied())
            .filter_map(&mut game)
            .take(MAX_VIEWPORT)
            .collect();
        let visible = games.len();
        // Never speculate through a folder or wrap to a distant end. Layout
        // may still explicitly report wrapped carousel items above.
        if !matches!(window, Window::Selected) {
            let adjacent = [Some(self.index + 1), self.index.checked_sub(1)];
            games.extend(
                adjacent
                    .into_iter()
                    .flatten()
                    .filter_map(game)
                    .take(MAX_VIEWPORT - visible),
            );
        }
        (games, visible)
    }
}

impl Browser {
    /// Request automatic Retroflux DB metadata for the selected game only.
    /// Call when visibility or selection changes. This authorizes sending the
    /// system ID and filename stem and adding missing data to the shared ES-DE
    /// library. Poll while [loading](Self::loading) and at
    /// [retry deadlines](Self::metadata_deadline). Browsers that never request
    /// metadata stay entirely local.
    pub fn request_metadata(&mut self, visible: bool) {
        self.schedule_metadata(visible, Window::Selected);
    }

    /// Like [Self::request_metadata], also authorizing the immediately following
    /// and preceding game rows. The selected game has priority after scrolling.
    pub fn request_nearby_metadata(&mut self, visible: bool) {
        self.schedule_metadata(visible, Window::Nearby);
    }

    /// Authorize library-wide acquisition and job restoration, even at the root.
    /// Report current-page row indices after layout. `false` pauses dispatch;
    /// subsequent scoped requests do not revoke library-wide authorization.
    pub fn request_library_metadata(&mut self, visible: bool, indices: &[usize]) {
        self.schedule_metadata(visible, Window::Library(indices));
    }

    fn schedule_metadata(&mut self, visible: bool, window: Window<'_>) {
        let downloads = &mut self.metadata;
        if !visible {
            if let Some(service) = &mut downloads.service {
                service.set_active(false);
                service.viewport(Vec::new());
            }
            downloads.retry_start = None;
            downloads.paths.clear();
            downloads.visible = 0;
            return;
        }
        let library = matches!(window, Window::Library(_));
        let (games, count) = self.page.metadata_games(window);
        if downloads.service.is_none() {
            if !library && games.is_empty() {
                downloads.retry_start = None;
                return;
            }
            if downloads.retry_start.is_some_and(|at| at > Instant::now()) {
                return;
            }
            let Ok(service) = Service::new(
                self.catalog.clone(),
                self.root.clone(),
                self.base.clone(),
                self.extensions.clone(),
                if library { Mode::Library } else { Mode::Scoped },
            ) else {
                downloads.retry_start = Some(Instant::now() + Duration::from_secs(60));
                return;
            };
            downloads.retry_start = None;
            downloads.service = Some(service);
            downloads.library = library;
        }
        let Some(service) = &mut downloads.service else {
            return;
        };
        if library && !downloads.library {
            service.enable_library();
            downloads.library = true;
        }
        downloads.visible = count;
        if !downloads.paths.iter().eq(games.iter().map(|g| &g.path)) {
            downloads.paths = games.iter().map(|g| g.path.clone()).collect();
            service.viewport(games.into_iter().cloned().collect());
        }
        service.set_active(true);
    }

    /// The existing session for explicit jobs, without implicitly starting one.
    pub fn metadata_service(&self) -> Option<&Service> {
        self.metadata.service.as_ref()
    }

    /// Wake for deferred retries or background notifications when idle.
    pub fn metadata_deadline(&self) -> Option<Instant> {
        self.metadata
            .retry_start
            .or_else(|| self.metadata.service.as_ref()?.deadline())
    }

    /// Physical game paths to invalidate after [`Update::Metadata`], including
    /// off-screen cached misses. Valid until the next poll.
    pub fn metadata_changes(&self) -> &[PathBuf] {
        &self.metadata.changes
    }

    /// Whether the latest metadata notification affects a reported visible row.
    pub(super) fn metadata_visible(&self) -> bool {
        self.metadata.paths[..self.metadata.visible]
            .iter()
            .any(|path| self.metadata.changes.contains(path))
    }

    pub(super) fn poll_metadata(&mut self) -> Option<Update> {
        self.metadata.changes.clear();
        // Install a delayed listing before merging notifications that could
        // have committed after the read took its snapshot.
        if matches!(self.page.listing, Listing::Reading) {
            return None;
        }
        if !self.metadata.library
            && let Some(path) = self.metadata.paths.first()
            && !matches!(self.page.selected(), Some(Entry::Game(game)) if &game.path == path)
        {
            self.request_metadata(false);
        }
        // A steady stream of background commits must not starve a new read.
        if matches!(self.page.listing, Listing::Queued) {
            return None;
        }
        let service = self.metadata.service.as_mut()?;
        let changes = service.changes();
        if service.take_overflow() {
            // A dropped notification could also have affected a cached parent.
            for page in &mut self.parents {
                page.listing = Listing::Queued;
                page.index = 0;
            }
            self.details = None;
            self.reload();
            return Some(Update::Listing);
        }
        if changes.is_empty() {
            return None;
        }
        // Don't bump the structural revision: that would invalidate unrelated
        // theme scenes and restart scrolling even on off-screen commits.
        for game in &changes {
            self.artwork.invalidate(game);
        }
        self.merge_descriptions(&changes);
        self.metadata
            .changes
            .extend(changes.into_iter().map(|g| g.path));
        Some(Update::Metadata)
    }

    // Walk each snapshot once per batch, never sorting or replacing activity.
    fn merge_descriptions(&mut self, changes: &[Game]) {
        let by_path: HashMap<_, _> = changes.iter().map(|g| (&g.path, g)).collect();
        let merge = |game: &mut Game| {
            if let Some(saved) = by_path.get(&game.path) {
                game.merge_descriptions(saved);
            }
        };
        let link = |location: &mut Location| {
            if let Location::Folder(folder) = location
                && let Some(game) = folder.linked_game.as_deref_mut()
            {
                merge(game);
            }
        };
        if let Some(game) = &mut self.details {
            merge(game);
        }
        for page in self.parents.iter_mut().chain([&mut self.page]) {
            link(&mut page.location);
            if let Listing::Ready(entries) = &mut page.listing {
                for entry in entries {
                    match entry {
                        Entry::Game(game) => merge(game),
                        Entry::Folder(location) => link(location),
                    }
                }
            }
        }
    }
}
