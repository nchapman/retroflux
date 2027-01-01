//! Only the worker holds the active order. SQL pages use ranks; directories,
//! playlists and partial reports retain one ordered discovery snapshot instead.
use super::*;
use retroflux_library::{GameScope, System};

enum View {
    Sql(Box<AllGamesView>),
    Snapshot(Vec<Entry>),
}

pub(super) fn spawn(
    browser: &Browser,
    managed: Option<ManagedIndex>,
) -> io::Result<Worker<Target, Batch>> {
    let catalog = browser.catalog.clone();
    let extensions = browser.extensions.clone();
    let base = browser.base.clone();
    let mut current = None;
    let tasks = browser.wake.clone();
    Worker::spawn(browser.wake.clone(), move |mut target, _| {
        let mut partial = false;
        let mut local = None;
        if let Target::Open(open) = &mut target {
            // Drop the old order before allocating the next (including Back).
            drop(current.take());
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
                View::Sql(Box::new(view))
            } else {
                let read = open
                    .location
                    .clone()
                    .read(
                        catalog.root(),
                        matches!(open.anchor, Anchor::First).then_some((base.as_path(), &tasks)),
                        &extensions,
                        &catalog,
                    )?
                    .arranged(&open.arrange);
                partial = read.partial;
                local = read.local;
                if let Some((key, descend)) = local
                    .as_mut()
                    .and_then(|l| l.history.as_mut())
                    .and_then(History::take_step)
                {
                    open.anchor = Anchor::History(key, descend);
                }
                View::Snapshot(read.entries)
            });
        }
        let view = current.as_mut().ok_or(io::ErrorKind::WouldBlock)?;
        view.read(&catalog, target, partial, local)
    })
}

impl View {
    fn position(&mut self, catalog: &Catalog, anchor: &Anchor) -> io::Result<usize> {
        let root = catalog.root();
        let index = match (self, anchor) {
            (_, Anchor::First) => return Ok(0),
            (_, Anchor::Removed(index)) => return Ok(*index),
            (Self::Sql(view), Anchor::Identity(path)) => {
                let mut parts = path
                    .strip_prefix(root)
                    .map_err(|_| io::ErrorKind::InvalidInput)?
                    .components();
                let system = System::new(
                    root.join(parts.next().ok_or(io::ErrorKind::InvalidInput)?),
                    catalog.data_dir().to_owned(),
                );
                view.position(&system.id, parts.as_path())?
            }
            (Self::Sql(view), Anchor::History(key, _)) => {
                view.find_path(|path| history::game_key(path) == *key)?
            }
            (Self::Snapshot(entries), Anchor::Identity(path)) => {
                entries.iter().position(|entry| entry.path() == Some(path))
            }
            (Self::Snapshot(entries), Anchor::History(key, descend)) => {
                entries.iter().position(|entry| {
                    (!descend || matches!(entry, Entry::Folder(_)))
                        && History::key(root, entry) == *key
                })
            }
        };
        Ok(index.unwrap_or_default())
    }

    fn read(
        &mut self,
        catalog: &Catalog,
        target: Target,
        partial: bool,
        local: Option<Local>,
    ) -> io::Result<Batch> {
        let descend = match &target {
            Target::Open(open) => match open.anchor {
                Anchor::History(key, true) => Some(key),
                _ => None,
            },
            _ => None,
        };
        let (total, revision) = match self {
            Self::Sql(view) => (view.len(), view.revision()),
            Self::Snapshot(entries) => (entries.len(), 0),
        };
        let focus = match &target {
            Target::Open(open) => Some(
                self.position(catalog, &open.anchor)?
                    .min(total.saturating_sub(1)),
            ),
            Target::Group { index, .. } if *index >= total => {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            Target::Group { index, forward } => Some(match self {
                Self::Sql(view) => view.title_group(*index, *forward)?,
                Self::Snapshot(entries) => title_group(entries, *index, *forward),
            }),
            Target::Fill(_) => None,
        };
        // Preserve synchronous navigation on small discovery pages. A partial
        // report may be expensive to reproduce; allow a modestly larger cap.
        if matches!(target, Target::Open(_))
            && let Self::Snapshot(entries) = self
            && total <= if partial { 256 } else { 64 }
        {
            // A filter may have retained just a few rows in a huge allocation.
            entries.shrink_to_fit();
            return Ok(Batch {
                local,
                descend,
                focus,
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
            Self::Snapshot(entries) => {
                for index in indices {
                    let entry = entries.get(index).ok_or(io::ErrorKind::WouldBlock)?;
                    window.rows.insert(index, entry.clone());
                }
            }
            Self::Sql(view) => {
                // Cards determine identity. Artwork, metadata, actions and
                // launch must all see the same exact game snapshot.
                let mut remaining = indices.as_slice();
                while let Some(&first) = remaining.first() {
                    let count = remaining.partition_point(|&i| i - first < HALO);
                    let (screen, rest) = remaining.split_at(count);
                    let games = view.games_at(screen)?;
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
            listing: Listing::Window(window),
            partial,
        })
    }
}

#[test]
fn obsolete_offsets_cannot_fill_or_jump_after_a_small_page_was_handed_off() {
    let catalog = Catalog::new(PathBuf::from("roms"), Default::default());
    let mut view = View::Snapshot(vec![Entry::Folder(Location::AllGames)]);
    let open = Target::Open(Box::new(Open {
        location: Location::Root,
        arrange: Arrange::Default,
        anchor: Anchor::First,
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
