//! Automatic lookups must check all matching XML, including records and
//! fields that would be collapsed in the catalog's display index.
use super::*;
use quick_xml::events::Event;

const DESCRIPTIONS: &[&str] = &[
    "name",
    "desc",
    "rating",
    "releasedate",
    "developer",
    "publisher",
    "genre",
    "players",
];

impl crate::Game {
    /// Apply only automatically supplied fields from another snapshot of this game.
    pub fn merge_descriptions(&mut self, source: &Self) {
        if self.path == source.path {
            self.name.clone_from(&source.name);
            self.metadata.merge(&source.metadata, DESCRIPTIONS);
        }
    }

    /// Apply only favorites and play history, preserving any newer description.
    pub fn merge_activity(&mut self, source: &Self) {
        if self.path == source.path {
            self.metadata.merge(
                &source.metadata,
                &["favorite", "playcount", "playtime", "lastplayed"],
            );
        }
    }
}

impl Metadata {
    fn merge(&mut self, source: &Self, fields: &[&str]) {
        let mut record = stream::Record::default();
        for (i, (key, _, _)) in FIELDS.iter().enumerate() {
            let value = if fields.contains(key) {
                source.value(i)
            } else {
                self.value(i)
            };
            record.insert(i, value);
        }
        *self = record.metadata(false);
    }

    pub(crate) fn description_hash(&self) -> blake3::Hash {
        let mut hash = blake3::Hasher::new();
        for field in DESCRIPTIONS {
            hash.update(self.get(field).unwrap().as_bytes());
            hash.update(b"\0"); // NUL is not valid XML.
        }
        hash.finalize()
    }
}

#[derive(Default, Clone)]
pub(crate) struct Probe {
    pub blocked: bool,
    pub saved: Option<blake3::Hash>,
    curated: bool,
}

impl Probe {
    pub fn eligible(&self) -> bool {
        !self.blocked && !self.curated
    }
}

// Never use the display cache to authorize writes. It collapses duplicates,
// discards unknown media fields, and accepts a size/mtime match.
#[derive(PartialEq, Eq)]
enum Stamp {
    #[cfg(unix)]
    File(u64, u64, u64, i64, i64, i64, i64),
    Content(blake3::Hash),
    #[cfg(feature = "sqlite-catalog")]
    Session,
}

impl Stamp {
    fn precise(meta: &fs::Metadata) -> Option<Self> {
        #[cfg(not(unix))]
        let _ = meta;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // Include inode and status change time: copying back the original
            // mtime must not hide either a rename or an in-place edit.
            if meta.ino() != 0 && meta.ctime_nsec() % 1_000_000 != 0 {
                return Some(Self::File(
                    meta.dev(),
                    meta.ino(),
                    meta.len(),
                    meta.ctime(),
                    meta.ctime_nsec(),
                    meta.mtime(),
                    meta.mtime_nsec(),
                ));
            }
        }
        None
    }

    fn read(file: &mut fs::File) -> io::Result<Self> {
        use std::io::{Read, Seek};
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return Err(stream::invalid("invalid gamelist file"));
        }
        if let Some(stamp) = Self::precise(&meta) {
            return Ok(stamp);
        }
        // Coarse removable filesystems and platforms without a change stamp:
        // check bytes rather than trusting metadata they cannot provide.
        let mut hash = blake3::Hasher::new();
        file.rewind()?;
        if io::copy(&mut (&mut *file).take(MAX_BYTES + 1), &mut hash)? != meta.len() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        file.rewind()?;
        #[cfg(feature = "metadata-bench")]
        crate::acquisition_stats::digested(meta.len());
        Ok(Self::Content(hash.finalize()))
    }
}

pub(crate) struct Eligibility {
    root: PathBuf,
    generation: usize,
    stamp: Stamp,
    games: HashMap<blake3::Hash, Probe>,
    blocked_folders: HashSet<blake3::Hash>,
}

// Bound retained key size independently of the XML token length. Match
// Path equality (including redundant separators and internal "." components).
fn key_hash(path: &Path) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    for component in path {
        hash.update(component.as_encoded_bytes());
        hash.update(b"/");
    }
    hash.finalize()
}

impl crate::Catalog {
    // Called under the writer. Keep decisions for just the last system;
    // publication and explicit reload both advance the shared generation.
    pub(crate) fn inspect(
        &self,
        path: &Path,
        meta: Option<&fs::Metadata>,
        root: &Path,
        games: &[&Path],
    ) -> io::Result<Vec<Probe>> {
        let Some(meta) = meta.filter(|m| m.len() > 0) else {
            return Ok(vec![Probe::default(); games.len()]);
        };
        let generation = self
            .ownership()?
            .generation
            .load(std::sync::atomic::Ordering::Acquire);
        let mut cache = self.eligibility.lock().unwrap();
        let current = |index: &Eligibility| index.generation == generation && index.root == root;
        if let Some(index) = cache.as_ref().filter(|i| current(i))
            && Stamp::precise(meta).as_ref() == Some(&index.stamp)
        {
            let latest = path.symlink_metadata()?;
            if !latest.is_file() || Stamp::precise(&latest).as_ref() != Some(&index.stamp) {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            return Ok(index.probes(games));
        }

        let mut file = fs::File::open(path)?;
        let stamp = Stamp::read(&mut file)?;
        if cache
            .as_ref()
            .is_none_or(|index| !current(index) || index.stamp != stamp)
        {
            *cache = None;
            let mut index = Eligibility {
                root: root.into(),
                generation,
                stamp,
                games: HashMap::new(),
                blocked_folders: HashSet::new(),
            };
            #[cfg(test)]
            (self.on_save)(crate::edits::SavePoint::Inspecting(path));
            index.load(&mut file)?;
            // Never attach a decision to another file's stamp. Check both
            // in-place edits and a replacement at the original path.
            let latest = path.symlink_metadata()?;
            if !latest.is_file()
                || latest.len() != meta.len()
                || latest.modified().ok() != meta.modified().ok()
                || Stamp::read(&mut file)? != index.stamp
                || match Stamp::precise(&latest) {
                    Some(current) => current != index.stamp,
                    None => Stamp::read(&mut fs::File::open(path)?)? != index.stamp,
                }
            {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            *cache = Some(index);
        }
        Ok(cache.as_ref().unwrap().probes(games))
    }
}

impl Eligibility {
    // The working catalog owns XML exclusively. Its file gate protects this
    // scan; import and publication explicitly discard the previous decisions.
    #[cfg(feature = "sqlite-catalog")]
    pub(crate) fn working(
        catalog: &crate::Catalog,
        root: &Path,
        source: Option<&Path>,
        paths: &[&Path],
    ) -> io::Result<Vec<Probe>> {
        let Some(path) = source else {
            return Ok(vec![Probe::default(); paths.len()]);
        };
        let mut cache = catalog.eligibility.lock().unwrap();
        if let Some(index) = cache
            .as_ref()
            .filter(|index| index.root == root && index.stamp == Stamp::Session)
        {
            return Ok(index.probes(paths));
        }
        *cache = None;
        let mut index = Self {
            root: root.into(),
            generation: 0,
            stamp: Stamp::Session,
            games: HashMap::new(),
            blocked_folders: HashSet::new(),
        };
        index.load(&mut fs::File::open(path)?)?;
        let probes = index.probes(paths);
        *cache = Some(index);
        Ok(probes)
    }

    fn probes(&self, games: &[&Path]) -> Vec<Probe> {
        games
            .iter()
            .map(|game| {
                let mut probe = self.games.get(&key_hash(game)).cloned().unwrap_or_default();
                probe.blocked |= game
                    .ancestors()
                    .skip(1)
                    .any(|p| self.blocked_folders.contains(&key_hash(p)));
                probe
            })
            .collect()
    }

    fn block(&mut self, key: PathBuf, folder: bool) {
        let key = key_hash(&key);
        if folder {
            self.blocked_folders.insert(key);
        } else {
            self.games.entry(key).or_default().blocked = true;
        }
    }

    // A path may come last. Retain only decisions and receipt fingerprints,
    // never the full description strings or the XML tree.
    fn load(&mut self, file: &mut fs::File) -> io::Result<()> {
        #[cfg(test)]
        ELIGIBILITY_READS.with(|count| count.set(count.get() + 1));
        let mut first = None;
        let mut paths = 0;
        let mut blocked = false;
        let mut record = stream::Record::default();
        stream::walk(BufReader::new(file), |folder, depth, event, _, value| {
            let (Some(folder), Event::End(end)) = (folder, event) else {
                return Ok(());
            };
            if depth == 3 {
                let field = std::str::from_utf8(end).map_err(stream::invalid)?;
                if field == "path" {
                    paths += 1;
                    if let Some(key) = relative_key(value, &self.root) {
                        if paths == 1 {
                            first = Some(key);
                        } else {
                            self.block(key, folder);
                        }
                    }
                } else if !folder && DESCRIPTIONS.contains(&field) {
                    blocked |= !record.insert(field_index(field, false).unwrap(), value);
                } else {
                    blocked |= prevents_enrichment(field, value, folder, "");
                }
            } else if depth == 2 {
                if let Some(key) = first.take() {
                    if blocked || paths != 1 {
                        self.block(key, folder);
                    } else if !folder {
                        let stem = crate::content_stem(&key)
                            .and_then(|s| s.to_str())
                            .unwrap_or_default();
                        let metadata = record.metadata(false);
                        let curated = metadata.curated(stem);
                        let probe = self.games.entry(key_hash(&key)).or_default();
                        probe.blocked |= probe.saved.is_some();
                        probe.curated = curated;
                        probe.saved = Some(metadata.description_hash());
                    }
                }
                record.clear_fields();
                paths = 0;
                blocked = false;
            }
            // Also bound malformed records with many distinct <path>s.
            if self.games.len() + self.blocked_folders.len() > stream::MAX_ENTRIES {
                return Err(stream::invalid("too many gamelist paths"));
            }
            Ok(())
        })
    }
}
