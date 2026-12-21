//! Deferred theme bindings. A request owns only a catalog handle and a
//! location, never a copy of the visible rows or a second persistent index.
use super::*;
use retroflux_library::Entry as Physical;

pub struct Survey {
    catalog: Catalog,
    extensions: Arc<[String]>,
    location: Location,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counts {
    pub games: usize,
    pub favorites: usize,
}

#[derive(Default)]
pub struct Summary {
    /// Absent for early-exit media probes; a partial count is never a total.
    pub counts: Option<Counts>,
    pub media: Vec<String>,
}

impl Browser {
    /// Cheap to construct. Run the survey on a worker only if the selected
    /// view actually binds game counts or requests a media override.
    pub fn survey(&self) -> Option<Survey> {
        let location = match self.location() {
            Location::Root => match self.page.selected()? {
                Entry::Folder(location) => location,
                Entry::Game(_) => return None,
            },
            Location::Folder(_) => self.system()?,
            location => location,
        };
        Some(Survey {
            catalog: self.catalog.clone(),
            extensions: self.extensions.clone(),
            location: location.clone(),
        })
    }
}

impl Survey {
    /// Blocking. Counts follow ES-DE FileData::sort; media triggers follow
    /// ViewController::getGamelistView (0b2897d), including folder artwork.
    /// Media-only walks can stop once all requested types have been found.
    pub fn run(self, kinds: &[String], counts: bool) -> io::Result<Summary> {
        let extensions: Vec<_> = self.extensions.iter().map(String::as_str).collect();
        let mut summary = Summary {
            counts: counts.then(Counts::default),
            media: Vec::new(),
        };
        let visit = |summary: &mut Summary, entry: Physical| {
            if let Some(totals) = &mut summary.counts
                && let Physical::Game(game) = &entry
                && !game.metadata.flag("nogamecount")
            {
                totals.games += 1;
                totals.favorites += usize::from(game.is_favorite());
            }
            for kind in kinds {
                if summary.media.contains(kind) {
                    continue;
                }
                if (match &entry {
                    Physical::Game(game) => game.media(kind),
                    Physical::Folder(folder) => folder.media(kind),
                })
                .and_then(|media| media.resolve())
                .is_some()
                {
                    summary.media.push(kind.clone());
                }
            }
            counts || summary.media.len() < kinds.len()
        };
        let catalog = self.catalog;
        match self.location {
            Location::Folder(folder) => {
                if counts
                    || kinds
                        .iter()
                        .any(|kind| folder.system.has_media_directory(kind))
                {
                    catalog.visit_tree(&folder, &extensions, |entry| visit(&mut summary, entry))?;
                }
            }
            Location::Root => unreachable!("root surveys select a system"),
            Location::Collections => {
                'lists: for list in catalog.discover_collections()? {
                    for game in catalog.read_collection(&list, &extensions)? {
                        if !visit(&mut summary, Physical::Game(game)) {
                            break 'lists;
                        }
                    }
                }
            }
            Location::AllGames => {
                for root in catalog.read_root(&extensions)? {
                    let Physical::Folder(folder) = root else {
                        continue;
                    };
                    if !counts
                        && !kinds
                            .iter()
                            .any(|kind| folder.system.has_media_directory(kind))
                    {
                        continue;
                    }
                    // Mirror all_games_report: only actual collection rows
                    // may trigger media, and a failed system contributes none.
                    let before = (summary.counts, summary.media.len());
                    let mut done = false;
                    let read = catalog.visit_tree(&folder, &extensions, |entry| {
                        if !done && matches!(&entry, Physical::Game(g) if !g.metadata.flag("nogamecount")) {
                            done = !visit(&mut summary, entry);
                        }
                        // Validate the rest of this system before accepting it.
                        true
                    });
                    if read.is_err() {
                        summary.counts = before.0;
                        summary.media.truncate(before.1);
                    } else if done {
                        break;
                    }
                }
            }
            location => {
                let read = match location {
                    Location::Playlist(list) => {
                        catalog.read_collection_report(&list, &extensions)?
                    }
                    Location::Favorites => catalog.favorites_report(&extensions)?,
                    Location::Recent => catalog.recent_report(&extensions, RECENT_LIMIT)?,
                    _ => unreachable!(),
                };
                for game in read.games {
                    if !visit(&mut summary, Physical::Game(game)) {
                        break;
                    }
                }
            }
        }
        Ok(summary)
    }
}
