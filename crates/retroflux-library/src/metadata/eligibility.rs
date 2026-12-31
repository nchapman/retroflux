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

/// A path may come last. Keep just the current record's descriptive fields,
/// and one decision per requested game, not a second index of the whole list.
pub(crate) fn inspect(
    path: &Path,
    meta: Option<&fs::Metadata>,
    root: &Path,
    games: &[&Path],
) -> io::Result<Vec<Probe>> {
    let mut probes = vec![Probe::default(); games.len()];
    let Some(meta) = meta.filter(|m| m.len() > 0) else {
        return Ok(probes);
    };
    if meta.len() > MAX_BYTES {
        return Err(stream::invalid("gamelist too large"));
    }
    let mut targets = [HashMap::<&Path, Vec<usize>>::new(), HashMap::new()];
    for (i, game) in games.iter().enumerate() {
        for key in game.ancestors() {
            targets[usize::from(key != *game)]
                .entry(key)
                .or_default()
                .push(i);
        }
    }
    let mut matches = None;
    let mut paths = 0;
    let mut blocked = false;
    let mut record = stream::Record::default();
    stream::walk(
        BufReader::new(fs::File::open(path)?),
        |folder, depth, event, _, value| {
            let (Some(folder), Event::End(end)) = (folder, event) else {
                return Ok(());
            };
            if depth == 3 {
                let field = std::str::from_utf8(end).map_err(stream::invalid)?;
                if field == "path" {
                    paths += 1;
                    if let Some(key) = relative_key(value, root)
                        && let Some(indices) = targets[usize::from(folder)].get(key.as_path())
                    {
                        if paths == 1 {
                            matches = Some(indices);
                        } else {
                            for &i in indices {
                                probes[i].blocked = true;
                            }
                        }
                    }
                } else if !folder && DESCRIPTIONS.contains(&field) {
                    blocked |= !record.insert(field_index(field, false).unwrap(), value);
                } else {
                    // Includes explicit media references, custom sort titles and
                    // suppression flags, none of which a receipt can override.
                    blocked |= prevents_enrichment(field, value, folder, "");
                }
            } else if depth == 2 {
                if let Some(indices) = matches.take() {
                    for &i in indices {
                        let probe = &mut probes[i];
                        probe.blocked |= blocked || paths != 1;
                        if !folder {
                            probe.blocked |= probe.saved.is_some();
                            let stem = crate::content_stem(games[i]).unwrap().to_str().unwrap();
                            let metadata = record.metadata(false);
                            probe.curated = metadata.curated(stem);
                            probe.saved = Some(metadata.description_hash());
                        }
                    }
                }
                record.clear_fields();
                paths = 0;
                blocked = false;
            }
            Ok(())
        },
    )?;
    Ok(probes)
}
