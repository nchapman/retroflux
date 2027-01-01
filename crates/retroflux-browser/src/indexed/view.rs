//! Only the worker holds the active order. SQL pages use ranks; directories,
//! playlists and partial reports retain one ordered discovery snapshot instead.
use super::*;
use retroflux_library::{GameScope, System};
use std::collections::{HashMap, HashSet};

enum View {
    Sql {
        order: i64,
        view: Box<AllGamesView>,
    },
    Snapshot {
        entries: Vec<Entry>,
        excluded: HashSet<PathBuf>,
    },
}

// A download racing a screen read can stale its cards without changing
// any ranks. Retry just that screen, not the entire viewport or title jump.
fn sql<T>(
    view: &mut AllGamesView,
    mut read: impl FnMut(&mut AllGamesView) -> io::Result<T>,
) -> io::Result<T> {
    for _ in 0..2 {
        match read(view) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => view.refresh_descriptions()?,
            result => return result,
        }
    }
    read(view)
}

pub(super) fn spawn(
    browser: &Browser,
    managed: Option<ManagedIndex>,
) -> io::Result<Worker<Target, Reply>> {
    let catalog = browser.catalog.clone();
    let extensions = browser.extensions.clone();
    let base = browser.base.clone();
    let mut current = None;
    let mut arrange = Arrange::Default;
    let tasks = browser.wake.clone();
    Worker::spawn(browser.wake.clone(), move |mut target, _| {
        let mut partial = false;
        let mut local = None;
        if let Target::Open(open) = &mut target {
            // Drop the old order before allocating the next (including Back).
            drop(current.take());
            arrange = open.arrange.clone();
            let extensions: Vec<_> = extensions.iter().map(String::as_str).collect();
            let scope = match open.location {
                Location::AllGames => Some(GameScope::All),
                Location::Recent => Some(GameScope::Recent(RECENT_LIMIT)),
                Location::Favorites => Some(GameScope::Favorites),
                Location::Folder(_)
                | Location::Playlist(_)
                | Location::Root
                | Location::Collections => None,
            };
            let sql = if let Some(scope) = scope {
                let view = match &managed {
                    Some(index) => index.open(&catalog, &extensions)?,
                    None => Some(catalog.all_games_view(&extensions, HALO)?),
                };
                view.map(|v| v.query(scope, (&open.arrange).into()))
                    .transpose()?
            } else {
                None
            };
            current = Some(if let Some(view) = sql {
                View::Sql {
                    order: view.revision(),
                    view: Box::new(view),
                }
            } else {
                let mut read = open.location.clone().read(
                    catalog.root(),
                    matches!(open.anchor, Anchor::First).then_some((base.as_path(), &tasks)),
                    &extensions,
                    &catalog,
                )?;
                let mut excluded = HashSet::new();
                arrange.apply(&mut read.entries, |path| {
                    excluded.insert(path);
                });
                if !excluded.is_empty() {
                    read.entries.shrink_to_fit();
                }
                partial = read.partial;
                local = read.local.map(Box::new);
                if let Some((key, descend)) = local
                    .as_mut()
                    .and_then(|l| l.history.as_mut())
                    .and_then(History::take_step)
                {
                    open.anchor = Anchor::History(key, descend);
                }
                View::Snapshot {
                    entries: read.entries,
                    excluded,
                }
            });
        }
        let view = current.as_mut().ok_or(io::ErrorKind::WouldBlock)?;
        if let Target::Descriptions(changes) = target {
            let refilter = view.descriptions(&arrange, &changes)?;
            return Ok(Reply::Descriptions { refilter });
        }
        view.read(&catalog, target, partial, local).map(Reply::Rows)
    })
}

impl View {
    fn descriptions(&mut self, arrange: &Arrange, changes: &[Game]) -> io::Result<bool> {
        match self {
            Self::Sql { view, .. } => {
                // Check the complete catalog delta, not just this (possibly
                // partial) notification. Unchanged membership keeps its ranks.
                match view.refresh_descriptions() {
                    Ok(()) => Ok(false),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(true),
                    Err(error) => Err(error),
                }
            }
            Self::Snapshot { entries, excluded } => {
                let by_path: HashMap<_, _> = changes.iter().map(|g| (&g.path, g)).collect();
                for entry in entries {
                    let target = match entry {
                        Entry::Game(game) => Some(game),
                        Entry::Folder(Location::Folder(folder)) => {
                            folder.linked_game.as_deref_mut()
                        }
                        _ => None,
                    };
                    if let Some(game) = target
                        && let Some(saved) = by_path.get(&game.path)
                    {
                        game.merge_descriptions(saved);
                        if matches!(arrange, Arrange::Search(_)) && arrange.excludes(game) {
                            return Ok(true);
                        }
                    }
                }
                Ok(changes
                    .iter()
                    .any(|game| excluded.contains(&game.path) && !arrange.excludes(game)))
            }
        }
    }

    fn search_scope_contains(&mut self, root: &Path, path: &Path) -> io::Result<bool> {
        match self {
            Self::Sql { view, .. } => {
                let relative = path
                    .strip_prefix(root)
                    .map_err(|_| io::ErrorKind::InvalidInput)?;
                sql(view, |v| v.search_scope_contains(relative))
            }
            Self::Snapshot { excluded, .. } => Ok(excluded.contains(path)),
        }
    }

    fn position(&mut self, catalog: &Catalog, anchor: &Anchor) -> io::Result<Option<usize>> {
        let root = catalog.root();
        let index = match (self, anchor) {
            (_, Anchor::First) => return Ok(Some(0)),
            (_, Anchor::Removed(index)) => return Ok(Some(*index)),
            (Self::Sql { view, .. }, Anchor::Identity(path)) => {
                let mut parts = path
                    .strip_prefix(root)
                    .map_err(|_| io::ErrorKind::InvalidInput)?
                    .components();
                let system = System::new(
                    root.join(parts.next().ok_or(io::ErrorKind::InvalidInput)?),
                    catalog.data_dir().to_owned(),
                );
                sql(view, |v| v.position(&system.id, parts.as_path()))?
            }
            (Self::Sql { view, .. }, Anchor::History(key, _)) => sql(view, |v| {
                v.find_path(|path| history::game_key(path) == *key)
            })?,
            (Self::Snapshot { entries, .. }, Anchor::Identity(path)) => {
                entries.iter().position(|entry| entry.path() == Some(path))
            }
            (Self::Snapshot { entries, .. }, Anchor::History(key, descend)) => {
                entries.iter().position(|entry| {
                    (!descend || matches!(entry, Entry::Folder(_)))
                        && History::key(root, entry) == *key
                })
            }
        };
        Ok(index)
    }

    fn read(
        &mut self,
        catalog: &Catalog,
        target: Target,
        partial: bool,
        local: Option<Box<Local>>,
    ) -> io::Result<Batch> {
        let descend = match &target {
            Target::Open(open) => match open.anchor {
                Anchor::History(key, true) => Some(key),
                _ => None,
            },
            _ => None,
        };
        let (total, revision) = match self {
            Self::Sql { order, view } => (view.len(), Some(*order)),
            Self::Snapshot { entries, .. } => (entries.len(), None),
        };
        let mut filtered = false;
        let focus = match &target {
            Target::Open(open) => {
                let index = self.position(catalog, &open.anchor)?;
                // A batch may already be committed when only its first
                // notification is visible. Prove the exact physical path is
                // still eligible before treating a missing match as a rename.
                if index.is_none()
                    && matches!(open.arrange, Arrange::Search(_))
                    && let Anchor::Identity(path) = &open.anchor
                {
                    filtered = self.search_scope_contains(catalog.root(), path)?;
                }
                Some(
                    index
                        .unwrap_or(if filtered { open.fallback } else { 0 })
                        .min(total.saturating_sub(1)),
                )
            }
            Target::Group { index, .. } if *index >= total => {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            Target::Group { index, forward } => Some(match self {
                Self::Sql { view, .. } => sql(view, |v| v.title_group(*index, *forward))?,
                Self::Snapshot { entries, .. } => title_group(entries, *index, *forward),
            }),
            Target::Fill(_) => None,
            Target::Descriptions(_) => unreachable!(),
        };
        // Preserve synchronous navigation on small discovery pages. A partial
        // report may be expensive to reproduce; allow a modestly larger cap.
        if matches!(target, Target::Open(_))
            && let Self::Snapshot { entries, excluded } = self
            // Even an empty search can gain a match. Keep its excluded
            // physical identities on the worker to recognize such fills.
            && excluded.is_empty()
            && total <= if partial { 256 } else { 64 }
        {
            // A filter may have retained just a few rows in a huge allocation.
            entries.shrink_to_fit();
            return Ok(Batch {
                local,
                descend,
                focus,
                filtered,
                listing: Listing::Ready(std::mem::take(entries)),
                partial,
            });
        }
        let indices = match target {
            Target::Fill(indices) => indices,
            _ => halo(focus.unwrap(), total, HALO).collect(),
        };
        let mut window = Window {
            total,
            revision,
            rows: Default::default(),
        };
        match self {
            Self::Snapshot { entries, .. } => {
                for index in indices {
                    let entry = entries.get(index).ok_or(io::ErrorKind::WouldBlock)?;
                    window.rows.insert(index, entry.clone());
                }
            }
            Self::Sql { view, .. } => {
                // Cards determine identity. Artwork, metadata, actions and
                // launch must all see the same exact game snapshot.
                let mut remaining = indices.as_slice();
                while let Some(&first) = remaining.first() {
                    let count = remaining.partition_point(|&i| i - first < HALO);
                    let (screen, rest) = remaining.split_at(count);
                    let games = sql(view, |v| v.games_at(screen))?;
                    for (&index, game) in screen.iter().zip(games) {
                        window.rows.insert(index, Entry::Game(game));
                    }
                    remaining = rest;
                }
            }
        }
        Ok(Batch {
            local,
            descend,
            focus,
            filtered,
            listing: Listing::Window(window),
            partial,
        })
    }
}

#[test]
fn obsolete_offsets_cannot_fill_or_jump_after_a_small_page_was_handed_off() {
    let catalog = Catalog::new(PathBuf::from("roms"), Default::default());
    let mut view = View::Snapshot {
        entries: vec![Entry::Folder(Location::AllGames)],
        excluded: HashSet::new(),
    };
    let open = Target::Open(Box::new(Open {
        location: Location::Root,
        arrange: Arrange::Default,
        anchor: Anchor::First,
        fallback: 0,
    }));
    assert!(matches!(
        view.read(&catalog, open, false, None).unwrap().listing,
        Listing::Ready(_)
    ));
    for target in [
        Target::Fill(vec![90]),
        Target::Group {
            index: 90,
            forward: true,
        },
    ] {
        assert!(
            matches!(view.read(&catalog, target, false, None), Err(e) if e.kind() == io::ErrorKind::WouldBlock)
        );
    }
}

// Match the clean menu's contiguous groups, including the folder/game boundary.
pub(super) fn title_group(entries: &[Entry], index: usize, forward: bool) -> usize {
    let group = |entry: &Entry| {
        let title = match entry {
            Entry::Game(game) => game.sort_title(),
            Entry::Folder(location) => location.label(),
        };
        let initial = title
            .chars()
            .next()
            .filter(|c| c.is_alphabetic())
            .and_then(|c| c.to_lowercase().next());
        (matches!(entry, Entry::Folder(_)), initial)
    };
    if forward {
        let key = group(&entries[index]);
        (index + 1..entries.len())
            .find(|&i| group(&entries[i]) != key)
            .unwrap_or(index)
    } else {
        let key = group(&entries[index.saturating_sub(1)]);
        entries[..index]
            .iter()
            .rposition(|e| group(e) != key)
            .map_or(0, |i| i + 1)
    }
}
