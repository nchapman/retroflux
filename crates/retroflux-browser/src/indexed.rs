//! Default All Games is a leaf. Keep one worker per browser (not per visit),
//! and only the visible rows and a small navigation halo on the UI side.
use super::*;
use retroflux_library::{AllGamesView, System};
use std::collections::BTreeMap;
use virtual_list::Worker;

#[cfg(all(test, unix))]
mod tests;

const HALO: usize = 16;
// The largest theme grid is 32x32 plus a partially clipped row.
const MAX_VISIBLE: usize = 32 * 33;

#[derive(Clone)]
enum Anchor {
    First,
    Identity(String, PathBuf),
    History(blake3::Hash),
}

#[derive(Clone)]
enum Target {
    Open(Anchor),
    Group { index: usize, forward: bool },
    Fill(Vec<usize>),
}

struct Batch {
    focus: Option<usize>,
    window: Window,
}

pub(super) struct Indexed {
    worker: Worker<Target, Batch>,
    pending: Option<Target>,
    last: Anchor,
    visible: Vec<usize>,
}

fn halo(index: usize, total: usize, radius: usize) -> std::ops::Range<usize> {
    index.saturating_sub(radius)..(index + radius + 1).min(total)
}

fn read(view: &mut AllGamesView, target: Target) -> io::Result<Batch> {
    let total = view.len();
    let mut window = Window {
        total,
        revision: view.revision(),
        rows: BTreeMap::new(),
    };
    let focus = match &target {
        Target::Open(anchor) => Some(match anchor {
            Anchor::First => 0,
            Anchor::Identity(system, path) => view.position(system, path)?.unwrap_or(0),
            Anchor::History(key) => view
                .find_path(|path| history::game_key(path) == *key)?
                .unwrap_or(0),
        }),
        Target::Group { index, forward } => Some(view.title_group(*index, *forward)?),
        Target::Fill(_) => None,
    };
    let indices = match target {
        Target::Fill(indices) => indices,
        _ => halo(focus.unwrap(), total, HALO).collect(),
    };
    // Cards determine identity. Materialize only missing rows so that artwork,
    // metadata, actions and launch all see the same exact game snapshot.
    let mut remaining = indices.as_slice();
    while let Some(&first) = remaining.first() {
        let cards = view.show(first)?.to_vec();
        if cards.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        while let Some(&index) = remaining.first()
            && let Some(card) = cards.get(index - first)
        {
            window.rows.insert(index, Entry::Game(view.game(card)?));
            remaining = &remaining[1..];
        }
    }
    Ok(Batch { focus, window })
}

impl Indexed {
    fn submit(&mut self, target: Target) {
        let reopen = matches!(target, Target::Open(_));
        self.worker.submit(target.clone(), reopen);
        self.pending = Some(target);
    }
}

impl Browser {
    /// Use an already open working catalog for every read and edit. Default
    /// All Games requires a complete index for `extensions`; no implicit scan
    /// or XML fallback. The caller owns maintenance and final publication.
    pub fn indexed(catalog: Catalog, local_base: PathBuf, extensions: &[&str]) -> io::Result<Self> {
        if !catalog.defers_publication() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let worker = Worker::new(catalog.clone(), extensions, HALO, read)?;
        let mut browser = Self::with_catalog(catalog, local_base, extensions);
        browser.indexed = Some(Indexed {
            worker,
            pending: None,
            last: Anchor::First,
            visible: Vec::new(),
        });
        Ok(browser)
    }

    fn indexed_page(&self) -> bool {
        self.indexed.is_some()
            && self.page.location == Location::AllGames
            && self.page.arrange == Arrange::Default
    }

    pub(super) fn indexed_loading(&self) -> bool {
        self.indexed_page()
            && self
                .indexed
                .as_ref()
                .is_some_and(|state| state.pending.is_some())
    }

    pub(super) fn start_indexed(&mut self) -> bool {
        if !self.indexed_page() {
            return false;
        }
        let key = history::location_key(&Location::AllGames);
        let saved = self
            .history
            .as_mut()
            .and_then(History::take_game_cursor)
            .map(Anchor::History);
        let anchor = saved
            .or_else(|| {
                let (_, path) = self.cursors.iter().find(|(k, _)| *k == key)?;
                let mut parts = path.strip_prefix(&self.root).ok()?.components();
                let system = System::new(
                    self.root.join(parts.next()?),
                    self.catalog.data_dir().to_owned(),
                );
                Some(Anchor::Identity(system.id, parts.as_path().to_owned()))
            })
            .unwrap_or(Anchor::First);
        let state = self.indexed.as_mut().unwrap();
        state.last = anchor.clone();
        state.submit(Target::Open(anchor));
        self.page.listing = Listing::Reading;
        true
    }

    fn anchor(&mut self) {
        if let Some(Entry::Game(game)) = self.page.selected()
            && let Some(state) = &mut self.indexed
        {
            state.last = Anchor::Identity(
                game.system.id.clone(),
                game.path
                    .strip_prefix(&game.system.root)
                    .unwrap()
                    .to_owned(),
            );
        }
    }

    pub(super) fn moved(&mut self) {
        if !matches!(self.page.listing, Listing::Window(_)) {
            return;
        }
        self.anchor();
        // A direct move supersedes a group jump. A fill never moves focus.
        let state = self.indexed.as_mut().unwrap();
        match state.pending {
            Some(Target::Group { .. }) => state.pending = None,
            Some(Target::Open(_)) => state.submit(Target::Open(state.last.clone())),
            _ => (),
        }
        self.prefetch(&[]);
    }

    pub(super) fn prefetch(&mut self, visible: &[usize]) {
        let Listing::Window(window) = &self.page.listing else {
            return;
        };
        let state = self.indexed.as_mut().unwrap();
        let missing = |i: &usize| *i < window.total && !window.rows.contains_key(i);
        let visible = &visible[..visible.len().min(MAX_VISIBLE)];
        if !visible.iter().any(missing)
            && !halo(self.page.index, window.total, HALO / 2).any(|i| missing(&i))
        {
            return;
        }
        match &state.pending {
            Some(Target::Fill(indices))
                if missing(&self.page.index)
                    && indices.binary_search(&self.page.index).is_err() => {}
            Some(_) => return,
            None => (),
        }
        state.visible.clear();
        state.visible.extend_from_slice(visible);
        state.visible.sort_unstable();
        let mut indices: Vec<_> = halo(self.page.index, window.total, HALO)
            .chain(visible.iter().copied())
            .filter(missing)
            .collect();
        indices.sort_unstable();
        indices.dedup();
        state.submit(Target::Fill(indices));
    }

    pub(super) fn seek_group(&mut self, forward: bool) -> bool {
        let Listing::Window(window) = &self.page.listing else {
            return false;
        };
        let index = self.page.index;
        if self.details.is_some() || window.total == 0 || (!forward && index == 0) {
            return false;
        }
        let state = self.indexed.as_mut().unwrap();
        if matches!(state.pending, Some(Target::Open(_))) {
            return false;
        }
        state.submit(Target::Group { index, forward });
        true
    }

    pub(super) fn refresh_indexed(&mut self) {
        if let Listing::Window(_) = self.page.listing {
            let state = self.indexed.as_mut().unwrap();
            state.submit(Target::Open(state.last.clone()));
        }
    }

    pub(super) fn poll_indexed(&mut self) -> Option<Update> {
        if !self.indexed_loading()
            || !matches!(self.page.listing, Listing::Reading | Listing::Window(_))
        {
            return None;
        }
        let state = self.indexed.as_mut().unwrap();
        let reply = state.worker.poll()?;
        let target = state.pending.take()?;
        let batch = match reply {
            Ok(batch) => batch,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                state.submit(Target::Open(state.last.clone()));
                return None;
            }
            Err(error) => {
                self.details = None;
                self.failed(error.kind());
                return Some(Update::Listing);
            }
        };
        if let Some(index) = batch.focus {
            let initial = matches!(self.page.listing, Listing::Reading);
            // A missing cursor on entry can fall back to the first row.
            // A live selection, possibly behind a details or action overlay,
            // must never silently retarget another game.
            if !initial
                && let Target::Open(Anchor::Identity(system, path)) = &target
                && !matches!(batch.window.rows.get(&index), Some(Entry::Game(g))
                    if g.system.id == *system && g.path == g.system.root.join(path))
            {
                self.details = None;
                self.failed(io::ErrorKind::NotFound);
                return Some(Update::Listing);
            }
            self.restoring = false;
            self.page.index = index;
            self.page.listing = Listing::Window(batch.window);
            self.anchor();
            if !initial {
                self.remember();
            }
            return Some(Update::Listing);
        }
        let Listing::Window(window) = &mut self.page.listing else {
            return None;
        };
        if batch.window.revision != window.revision {
            state.submit(Target::Open(state.last.clone()));
            return None;
        }
        debug_assert!(matches!(target, Target::Fill(_)));
        let unresolved = !window.rows.contains_key(&self.page.index);
        window.rows.extend(batch.window.rows);
        let keep = halo(self.page.index, window.total, HALO);
        window
            .rows
            .retain(|i, _| keep.contains(i) || state.visible.binary_search(i).is_ok());
        if unresolved && self.page.selected().is_some() {
            self.anchor();
            self.remember();
        }
        Some(Update::Rows)
    }
}
