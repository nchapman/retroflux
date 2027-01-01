//! Rank physical games synchronously, then replace foreground interest on
//! changes only. The service owns the single scroll timer and background jobs.
#[cfg(test)]
mod tests;

use super::*;
use retroflux_metadata::{Mode, Service};
use rxrust::observer::FnMutObserver;
use rxrust::prelude::{
    Local, Observable, ObservableFactory, Observer, Shared, SharedSubjectMutRef,
};
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::time::Instant;

const MAX_VIEWPORT: usize = 256;

// One subscription per worker. The observer borrows the browser only while
// the layout is current; no listing or service handle escapes to a worker.
type Foreground = SharedSubjectMutRef<'static, Browser, Infallible>;

fn foreground() -> Foreground {
    let source: Foreground = Shared::subject_mut_ref();
    source
        .clone()
        .distinct_until_key_changed(|browser| {
            let d = &browser.metadata;
            // A prefetched row becoming visible changes repaint eligibility,
            // but must not restart settlement if priority didn't change.
            (d.active, d.library, d.paths.clone())
        })
        .subscribe(Browser::replace_foreground);
    source
}

#[derive(Default)]
pub(super) struct Downloads {
    service: Option<Service>,
    retry_start: Option<Instant>,
    error: Option<io::ErrorKind>,
    active: bool,
    library: bool,
    foreground: Option<Foreground>,
    rows: Vec<usize>,
    paths: Arc<[PathBuf]>,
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
                service.pending() || (self.demanded() && service.error().is_some())
            })
    }

    // A visible scoped folder can drain a previous commit but never starts work.
    fn demanded(&self) -> bool {
        self.active && (self.library || !self.paths.is_empty())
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
        self.foreground = None;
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
    fn retry_rows(&self, downloads: &mut Downloads) {
        if downloads.paths.is_empty() {
            return;
        }
        let mut wanted: HashMap<_, _> = downloads.paths.iter().map(|path| (path, None)).collect();
        let mut locate = |index, entry: &Entry| {
            if let Entry::Game(game) = entry
                && let Some(row) = wanted.get_mut(&game.path)
            {
                *row = Some(index);
            }
        };
        match &self.listing {
            Listing::Ready(entries) => {
                for (index, entry) in entries.iter().enumerate() {
                    locate(index, entry);
                }
            }
            Listing::Window(window) => {
                for (&index, entry) in &window.rows {
                    locate(index, entry);
                }
            }
            _ => (),
        }
        downloads.rows.clear();
        let visible = std::mem::take(&mut downloads.visible);
        downloads.paths = downloads
            .paths
            .iter()
            .enumerate()
            .filter_map(|(rank, path)| {
                downloads.rows.push(wanted[path]?);
                downloads.visible += usize::from(rank < visible);
                Some(path.clone())
            })
            .collect();
    }

    fn metadata_rows(&self, window: Window<'_>, rows: &mut Vec<usize>) -> (Arc<[PathBuf]>, usize) {
        let indices = match window {
            Window::Library(indices) => indices,
            // A scoped request from a folder doesn't authorize its neighbours.
            _ if !matches!(self.selected(), Some(Entry::Game(_))) => return (Arc::default(), 0),
            _ => &[],
        };
        enum Priority {
            Selected,
            Visible(usize),
            Nearby(usize),
        }
        // Only layout can authorize wrapped items. Neighbours never wrap.
        let nearby = match window {
            Window::Selected => [None, None],
            _ => [self.index.checked_add(1), self.index.checked_sub(1)],
        };
        let priority = std::iter::once(Priority::Selected)
            .chain((0..indices.len()).map(Priority::Visible))
            .chain(nearby.into_iter().flatten().map(Priority::Nearby));
        let mut paths = Vec::new();
        let mut count = 0;
        let mut seen = HashSet::new();
        Local::from_iter(priority)
            .filter_map(|rank| {
                let (index, visible) = match rank {
                    Priority::Selected => (self.index, true),
                    Priority::Visible(offset) => (indices[offset], true),
                    Priority::Nearby(index) => (index, false),
                };
                match self.listing.get(index) {
                    Some(Entry::Game(game)) if seen.insert(&game.path) => {
                        Some((index, visible, &game.path))
                    }
                    _ => None,
                }
            })
            .take(MAX_VIEWPORT)
            .subscribe_with(FnMutObserver(
                |(index, visible, path): (usize, bool, &PathBuf)| {
                    rows.push(index);
                    paths.push(path.clone());
                    count += usize::from(visible);
                },
            ));
        (paths.into(), count)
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
        downloads.rows.clear();
        (downloads.paths, downloads.visible) = if visible {
            downloads.library |= matches!(window, Window::Library(_));
            self.page.metadata_rows(window, &mut downloads.rows)
        } else {
            (Arc::default(), 0)
        };
        downloads.active = visible;
        self.publish_foreground();
    }

    fn publish_foreground(&mut self) {
        let downloads = &mut self.metadata;
        if downloads.service.is_none()
            && downloads.demanded()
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
        if downloads.service.is_some() {
            downloads
                .foreground
                .get_or_insert_with(foreground)
                .clone()
                .next(self);
        }
    }

    fn replace_foreground(&mut self) {
        let downloads = &mut self.metadata;
        let Some(service) = &mut downloads.service else {
            return;
        };
        if !downloads.active {
            service.set_active(false);
            service.viewport(Vec::new());
            return;
        }
        if downloads.library {
            service.enable_library();
        }
        let games = downloads
            .rows
            .iter()
            .filter_map(|&index| match self.page.listing.get(index) {
                Some(Entry::Game(game)) => Some(game.clone()),
                _ => None,
            })
            .collect();
        service.viewport(games);
        service.set_active(true);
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
        if !self.metadata.demanded()
            || matches!(self.page.listing, Listing::Queued | Listing::Reading)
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
        if downloads.demanded() && downloads.retry_start.is_some_and(|at| at <= Instant::now()) {
            self.page.retry_rows(downloads);
            self.publish_foreground();
        }
        let downloads = &mut self.metadata;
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
        if changes.iter().any(|change| {
            change.descriptions.is_some() && self.page.location.contains_games_from(&change.path)
        }) {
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
