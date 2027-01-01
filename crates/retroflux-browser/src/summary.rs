//! Deferred theme bindings. A request owns only a catalog handle and a
//! location, never a copy of the visible rows or a second persistent index.
use super::*;
use retroflux_library::Entry as Physical;

// A queued survey owns no lease. Revoke queued requests without holding a
// lock across a walk; the last active request signals release by disconnect.
#[derive(Clone)]
pub(super) struct SurveySource(Arc<std::sync::Mutex<Option<Arc<Lease>>>>);

struct Lease {
    catalog: Catalog,
    _alive: mpsc::Sender<()>,
}

impl SurveySource {
    pub(super) fn new(catalog: Catalog) -> (Self, Receiver<()>) {
        let (alive, drained) = mpsc::channel();
        let lease = Arc::new(Lease {
            catalog,
            _alive: alive,
        });
        (Self(Arc::new(std::sync::Mutex::new(Some(lease)))), drained)
    }

    #[cfg(feature = "sqlite-catalog")]
    pub(super) fn revoke(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

pub struct Survey {
    source: SurveySource,
    extensions: Arc<[String]>,
    location: Location,
    #[cfg(feature = "sqlite-catalog")]
    managed: Option<indexed::ManagedIndex>,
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
    fn survey_source(&self) -> SurveySource {
        #[cfg(feature = "sqlite-catalog")]
        if let Some(session::Managed::Ready(source, _)) = &self.managed {
            return source.clone();
        }
        SurveySource::new(self.catalog.clone()).0
    }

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
            source: self.survey_source(),
            extensions: self.extensions.clone(),
            location: location.clone(),
            #[cfg(feature = "sqlite-catalog")]
            managed: self
                .indexed
                .as_ref()
                .and_then(|index| index.managed.clone()),
        })
    }
}

impl Survey {
    /// Blocking. Counts follow ES-DE FileData::sort; media triggers follow
    /// ViewController::getGamelistView (0b2897d), including folder artwork.
    /// Media-only walks can stop once all requested types have been found.
    pub fn run(self, kinds: &[String], counts: bool) -> io::Result<Summary> {
        let lease = self
            .source
            .0
            .lock()
            .map_err(|_| io::ErrorKind::Other)?
            .clone()
            .ok_or(io::ErrorKind::NotConnected)?;
        let catalog = &lease.catalog;
        let extensions: Vec<_> = self.extensions.iter().map(String::as_str).collect();
        #[cfg(feature = "sqlite-catalog")]
        if self.location == Location::AllGames && catalog.defers_publication() {
            let read = || self.indexed_summary(catalog, &extensions, kinds, counts);
            let result = match read() {
                Err(error)
                    if self.managed.is_some() && error.kind() == io::ErrorKind::WouldBlock =>
                {
                    read()
                }
                result => result,
            };
            if let Some(summary) = result? {
                return Ok(summary);
            }
        }
        let mut summary = Summary {
            counts: counts.then(Counts::default),
            media: Vec::new(),
        };
        // A system without videos needn't stat every game's video path just
        // because it also has covers (or because we're counting games).
        let local_kinds = |folder: &Folder, summary: &Summary| {
            kinds
                .iter()
                .filter(|kind| {
                    !summary.media.contains(kind)
                        && (matches!(kind.as_str(), "image" | "manual" | "custom")
                            || folder.system.has_media_directory(kind))
                })
                .collect::<Vec<_>>()
        };
        let visit = |summary: &mut Summary, entry: Physical, remaining: &mut Vec<&String>| {
            if let Some(totals) = &mut summary.counts
                && let Physical::Game(game) = &entry
                && !game.metadata.flag("nogamecount")
            {
                totals.games += 1;
                totals.favorites += usize::from(game.is_favorite());
            }
            remaining.retain(|&kind| {
                if summary.media.contains(kind) {
                    return false;
                }
                if (match &entry {
                    Physical::Game(game) => game.media(kind),
                    Physical::Folder(folder) => folder.media(kind),
                })
                .and_then(|media| media.resolve())
                .is_some()
                {
                    summary.media.push(kind.clone());
                    return false;
                }
                true
            });
            counts || !remaining.is_empty()
        };
        match self.location {
            Location::Folder(folder) => {
                let mut local = local_kinds(&folder, &summary);
                if counts || !local.is_empty() {
                    catalog.visit_tree(&folder, &extensions, |entry| {
                        visit(&mut summary, entry, &mut local)
                    })?;
                }
            }
            Location::Root => unreachable!("root surveys select a system"),
            Location::Collections => {
                let mut remaining = kinds.iter().collect();
                'lists: for list in catalog.discover_collections()? {
                    for game in catalog.read_collection(&list, &extensions)? {
                        if !visit(&mut summary, Physical::Game(game), &mut remaining) {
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
                    let mut local = local_kinds(&folder, &summary);
                    if !counts && local.is_empty() {
                        continue;
                    }
                    // Mirror all_games_report: only actual collection rows
                    // may trigger media, and a failed system contributes none.
                    let before = (summary.counts, summary.media.len());
                    let read = catalog.visit_tree(&folder, &extensions, |entry| {
                        if (counts || !local.is_empty())
                            && let Physical::Game(game) = &entry
                            && !game.metadata.flag("nogamecount")
                        {
                            visit(&mut summary, entry, &mut local);
                        }
                        // Validate the rest of this system before accepting it.
                        true
                    });
                    if read.is_err() {
                        summary.counts = before.0;
                        summary.media.truncate(before.1);
                    } else if !counts && summary.media.len() == kinds.len() {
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
                let mut remaining = kinds.iter().collect();
                for game in read.games {
                    if !visit(&mut summary, Physical::Game(game), &mut remaining) {
                        break;
                    }
                }
            }
        }
        Ok(summary)
    }

    #[cfg(feature = "sqlite-catalog")]
    fn indexed_summary(
        &self,
        catalog: &Catalog,
        extensions: &[&str],
        kinds: &[String],
        counts: bool,
    ) -> io::Result<Option<Summary>> {
        let mut view = if let Some(index) = &self.managed {
            let Some(view) = index.open(catalog, extensions)? else {
                return Ok(None);
            };
            view
        } else {
            catalog.all_games_view(extensions, 16)?
        };
        let mut summary = Summary::default();
        if counts {
            summary.counts = Some(Counts {
                games: view.len(),
                favorites: view.favorites()?,
            });
        }
        // Only explicit media overrides need physical probes. Do not
        // rediscover eligibility or import XML to answer a binding.
        let mut remaining = kinds.iter().collect::<Vec<_>>();
        let mut first = 0;
        while !remaining.is_empty() && first < view.len() {
            let cards = view.show(first)?.to_vec();
            first += cards.len();
            for card in cards {
                let game = view.game(&card)?;
                remaining.retain(|kind| {
                    if game.media(kind).and_then(|media| media.resolve()).is_some() {
                        summary.media.push((*kind).clone());
                        false
                    } else {
                        true
                    }
                });
                if remaining.is_empty() {
                    break;
                }
            }
        }
        Ok(Some(summary))
    }
}

#[test]
fn all_games_probes_only_local_kinds_without_losing_counts_or_later_systems() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("roms");
    for (id, game, art) in [
        ("gb", "A.gb", Some("covers/A.png")),
        ("nes", "A.nes", None),
        ("psx", "A.chd", Some("videos/A.mp4")),
    ] {
        std::fs::create_dir_all(root.join(id)).unwrap();
        std::fs::write(root.join(id).join(game), []).unwrap();
        if let Some(art) = art {
            let path = dir.path().join("ES-DE/downloaded_media").join(id).join(art);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, []).unwrap();
        }
    }
    let catalog = Catalog::new(root, Default::default());
    let kinds = ["cover".to_owned(), "video".to_owned()];
    for counts in [false, true] {
        let survey = Survey {
            source: SurveySource::new(catalog.clone()).0,
            extensions: ["gb".to_owned(), "nes".to_owned(), "chd".to_owned()].into(),
            location: Location::AllGames,
            #[cfg(feature = "sqlite-catalog")]
            managed: None,
        };
        let mut summary = survey.run(&kinds, counts).unwrap();
        summary.media.sort();
        assert_eq!(summary.media, kinds);
        assert_eq!(summary.counts.map(|c| c.games), counts.then_some(3));
    }
}
