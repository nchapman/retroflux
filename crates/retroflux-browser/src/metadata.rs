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
    error: Option<io::ErrorKind>,
    active: bool,
    library: bool,
    // Avoid cloning game metadata on every layout of an unchanged viewport.
    paths: Vec<PathBuf>,
    visible: usize,
    changes: Vec<PathBuf>,
    refilter: bool,
}

impl Downloads {
    pub(super) fn begin_shutdown(self) -> Option<Receiver<io::Result<()>>> {
        self.service.map(Service::begin_shutdown)
    }

    pub(super) fn pending(&self) -> bool {
        self.refilter
            || self.service.as_ref().is_some_and(|service| {
                service.pending() || (self.active && service.error().is_some())
            })
    }

    fn start(
        &mut self,
        catalog: &Catalog,
        root: &Path,
        base: &Path,
        extensions: &Arc<[String]>,
        wake: Wake,
    ) {
        match Service::new(
            catalog.clone(),
            root.to_owned(),
            base.to_owned(),
            extensions.clone(),
            if self.library {
                Mode::Library
            } else {
                Mode::Scoped
            },
        ) {
            Ok(mut service) => {
                service.set_waker(move || wake.post());
                self.retry_start = None;
                self.error = None;
                self.service = Some(service);
            }
            Err(error) => self.failed(error.kind()),
        }
    }

    fn failed(&mut self, error: io::ErrorKind) {
        self.service = None;
        self.error = Some(error);
        self.retry_start = Some(Instant::now() + Duration::from_secs(60));
    }
}

#[derive(Clone, Copy)]
enum Window<'a> {
    Selected,
    Nearby,
    Library(&'a [usize]),
}

impl Page {
    // Poll-only embedders may not send another layout after a failure.
    // Replay only the exact physical paths still in the current page.
    fn retry_games(&self, paths: &[PathBuf]) -> Vec<Game> {
        let entries: &mut dyn Iterator<Item = &Entry> = match &self.listing {
            Listing::Ready(entries) => &mut entries.iter(),
            Listing::Window(window) => &mut window.rows.values(),
            _ => return vec![],
        };
        if paths.is_empty() {
            return vec![];
        }
        let mut wanted: HashMap<_, _> = paths.iter().map(|path| (path, None)).collect();
        for entry in entries {
            if let Entry::Game(game) = entry
                && let Some(row) = wanted.get_mut(&game.path)
            {
                *row = Some(game);
            }
        }
        paths
            .iter()
            .filter_map(|path| wanted[path].cloned())
            .collect()
    }

    fn metadata_games(&self, window: Window<'_>) -> (Vec<&Game>, usize) {
        let entries = &self.listing;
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
        if visible && !self.writable() {
            return;
        }
        let downloads = &mut self.metadata;
        if !visible {
            if let Some(service) = &mut downloads.service {
                service.set_active(false);
                service.viewport(Vec::new());
            }
            downloads.active = false;
            downloads.paths.clear();
            downloads.visible = 0;
            return;
        }
        let (games, count) = self.page.metadata_games(window);
        if matches!(window, Window::Library(_)) && !downloads.library {
            // Authorization belongs to the browser, not a particular worker.
            downloads.library = true;
            if let Some(service) = &mut downloads.service {
                service.enable_library();
            }
        }
        downloads.active = downloads.library || !games.is_empty();
        downloads.visible = count;
        let changed = !downloads.paths.iter().eq(games.iter().map(|g| &g.path));
        if changed {
            downloads.paths = games.iter().map(|g| g.path.clone()).collect();
        }
        let starting = downloads.service.is_none();
        if starting
            && downloads.active
            && downloads.retry_start.is_none_or(|at| at <= Instant::now())
        {
            downloads.start(
                &self.catalog,
                &self.root,
                &self.base,
                &self.extensions,
                self.wake.clone(),
            );
        }
        if let Some(service) = &mut downloads.service {
            if changed || starting {
                service.viewport(games.into_iter().cloned().collect());
            }
            service.set_active(true);
        }
    }

    /// The existing session for explicit jobs, without implicitly starting one.
    pub fn metadata_service(&self) -> Option<&Service> {
        self.metadata.service.as_ref()
    }

    /// The last startup or terminal service failure, or a nonfatal problem
    /// restoring saved jobs. Automatic downloads can continue in the latter case.
    pub fn metadata_error(&self) -> Option<io::ErrorKind> {
        let service = self.metadata_service();
        self.metadata
            .error
            .or_else(|| service?.error())
            .or_else(|| service?.recovery_error())
    }

    /// Wake for deferred retries or background notifications when idle.
    pub fn metadata_deadline(&self) -> Option<Instant> {
        // Listing polls already have a cadence. A past service wake cannot
        // advance until we can drain it against the installed snapshot.
        if !self.metadata.active || matches!(self.page.listing, Listing::Queued | Listing::Reading)
        {
            return None;
        }
        if self.wake.connected() {
            // The service runs its own retry timer. Only startup retries
            // require the owner to act without a completion.
            self.metadata.retry_start
        } else {
            self.metadata
                .retry_start
                .or_else(|| self.metadata.service.as_ref()?.deadline())
        }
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
        // Deliver cache invalidations as Metadata first. Only a Listing
        // update may move focus or replace the game underneath an overlay.
        if std::mem::take(&mut self.metadata.refilter) && self.refilter_search() {
            return Some(Update::Listing);
        }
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
        let downloads = &mut self.metadata;
        if downloads.active && downloads.retry_start.is_some_and(|at| at <= Instant::now()) {
            downloads.start(
                &self.catalog,
                &self.root,
                &self.base,
                &self.extensions,
                self.wake.clone(),
            );
            if let Some(service) = &mut downloads.service {
                service.viewport(self.page.retry_games(&downloads.paths));
            }
        }
        let service = downloads.service.as_mut()?;
        // Observe terminal state *before* draining: it guarantees there can
        // be no later commits. A racing failure is handled on the next poll.
        let error = service.error();
        let changes = service.changes();
        let overflow = service.take_overflow();
        if let Some(error) = error {
            downloads.failed(error);
        }
        if overflow {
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
        self.merge_descriptions(
            changes
                .iter()
                .filter_map(|change| change.descriptions.as_ref()),
        );
        if changes.iter().any(|change| change.descriptions.is_some()) {
            self.refresh_indexed();
        }
        for change in changes {
            if change.artwork {
                self.artwork.invalidate(&change.path);
            }
            self.metadata.changes.push(change.path);
        }
        Some(Update::Metadata)
    }

    // Walk each snapshot once per batch, never sorting or replacing activity.
    fn merge_descriptions<'a>(&mut self, changes: impl IntoIterator<Item = &'a Game>) {
        let by_path: HashMap<_, _> = changes.into_iter().map(|g| (&g.path, g)).collect();
        if by_path.is_empty() {
            return;
        }
        let merge = |game: &mut Game| {
            let Some(saved) = by_path.get(&game.path) else {
                return false;
            };
            game.merge_descriptions(saved);
            true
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
            let resident_search = matches!(page.listing, Listing::Ready(_))
                && matches!(page.arrange, Arrange::Search(_));
            let entries: &mut dyn Iterator<Item = &mut Entry> = match &mut page.listing {
                Listing::Ready(entries) => &mut entries.iter_mut(),
                Listing::Window(window) => &mut window.rows.values_mut(),
                _ => continue,
            };
            for entry in entries {
                match entry {
                    Entry::Game(game) => {
                        if merge(game) && resident_search && page.arrange.excludes(game) {
                            self.metadata.refilter = true;
                        }
                    }
                    Entry::Folder(location) => link(location),
                }
            }
        }
    }
}
