//! ES-DE gamelists. References at ES-DE 0b2897d (MIT), es-app/src:
//! MetaData.cpp (declarations and createFromXML), GamelistFileParser.cpp
//! (parseGamelist), FileData.cpp (flag comparisons and sort-name fallback).

use std::collections::HashMap;
use std::fs;
use std::io::{self, BufReader};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

mod stream;
mod write;
pub(crate) use write::{Edit, rewrite};

const MAX_BYTES: u64 = 96 * 1024 * 1024;

enum Scope {
    Both,
    Game,
    Folder,
}

// Keep raw strings (including leading zeros and player ranges), not converted
// numbers. Declaration order doubles as the index into each packed record.
use Scope::*;
const FIELDS: &[(&str, &str, Scope)] = &[
    ("name", "", Both),
    ("sortname", "", Game),
    ("collectionsortname", "", Game),
    ("desc", "", Both),
    ("rating", "0", Both),
    ("releasedate", "19700101T000000", Both),
    ("developer", "unknown", Both),
    ("publisher", "unknown", Both),
    ("genre", "unknown", Both),
    ("players", "unknown", Both),
    ("favorite", "false", Both),
    ("completed", "false", Both),
    ("kidgame", "false", Both),
    ("hidden", "false", Both),
    ("broken", "false", Both),
    ("nogamecount", "false", Game),
    ("nomultiscrape", "false", Both),
    ("hidemetadata", "false", Both),
    ("controller", "", Both),
    ("altemulator", "", Game),
    ("screen", "", Game),
    ("playcount", "0", Game),
    ("playtime", "0", Game),
    ("lastplayed", "0", Both),
    ("folderlink", "", Folder),
];

fn field_index(field: &str, folder: bool) -> Option<usize> {
    FIELDS.iter().position(|(name, _, scope)| {
        *name == field
            && match scope {
                Both => true,
                Game => !folder,
                Folder => folder,
            }
    })
}

/// Shared metadata for one game or folder. Default is a game without overrides.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metadata {
    folder: bool,
    values: Option<Arc<Values>>,
}

// One contiguous string per entry rather than separate allocations for every
// key and value. An empty range means the ES-DE default. Offsets fit in u32
// because even the entire input is bounded to less than 4 GiB.
#[derive(Debug, PartialEq, Eq)]
struct Values {
    text: Box<str>,
    ends: [u32; FIELDS.len()],
}

impl Metadata {
    pub(super) fn empty(folder: bool) -> Self {
        Self {
            folder,
            values: None,
        }
    }

    fn value(&self, index: usize) -> &str {
        if let Some(values) = &self.values {
            let start = if index == 0 {
                0
            } else {
                values.ends[index - 1]
            };
            let end = values.ends[index];
            if start != end {
                return &values.text[start as usize..end as usize];
            }
        }
        FIELDS[index].1
    }

    pub fn description(&self) -> Option<&str> {
        self.get("desc").filter(|s| !s.is_empty())
    }

    pub fn developer(&self) -> Option<&str> {
        self.known("developer")
    }

    pub fn publisher(&self) -> Option<&str> {
        self.known("publisher")
    }

    pub fn genre(&self) -> Option<&str> {
        self.known("genre")
    }

    pub fn players(&self) -> Option<&str> {
        self.known("players")
    }

    fn known(&self, field: &str) -> Option<&str> {
        self.get(field).filter(|s| !s.is_empty() && *s != "unknown")
    }

    /// Normalized score in the range 0–1.
    pub fn rating(&self) -> f32 {
        self.get("rating")
            .and_then(|s| s.parse::<f32>().ok())
            .filter(|s| s.is_finite())
            .unwrap_or_default()
            .clamp(0., 1.)
    }

    pub(super) fn play_count(&self) -> u64 {
        self.get("playcount")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    pub fn is_favorite(&self) -> bool {
        self.flag("favorite")
    }

    pub fn is_suppressed(&self) -> bool {
        self.flag("hidemetadata")
    }

    /// Dynamic field lookup for theme bindings. For display and sorting use
    /// the materialized entry's name and sort title instead.
    pub fn get(&self, field: &str) -> Option<&str> {
        field_index(field, self.folder).map(|index| self.value(index))
    }

    /// Only the literal `true` enables an ES-DE boolean field.
    pub fn flag(&self, field: &str) -> bool {
        field_index(field, self.folder)
            .is_some_and(|index| FIELDS[index].1 == "false" && self.value(index) == "true")
    }
}

#[derive(Default)]
pub(crate) struct Gamelist {
    games: HashMap<PathBuf, Metadata>,
    folders: HashMap<PathBuf, Metadata>,
}

impl Gamelist {
    pub(crate) fn load(path: &Path, system_root: &Path) -> io::Result<Self> {
        let info = match fs::symlink_metadata(path) {
            Ok(info) => info,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        if !info.is_file() || info.len() > MAX_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a regular gamelist of at most 96 MiB",
            ));
        }
        if info.len() == 0 {
            return Ok(Self::default());
        }
        Self::parse(BufReader::new(fs::File::open(path)?), system_root)
    }

    // Validate the entire replacement, but retain only changed records. This
    // keeps verification independent of the size of the active catalog index.
    pub(crate) fn verify(
        input: impl io::Read,
        root: &Path,
        edits: &[Edit<'_>],
    ) -> io::Result<Self> {
        let mut changed = Self::default();
        for item in stream::records(BufReader::new(input), root) {
            let (key, value) = item?;
            if edits
                .iter()
                .any(|e| e.path == key && e.folder == value.folder)
            {
                let entries = if value.folder {
                    &mut changed.folders
                } else {
                    &mut changed.games
                };
                entries.insert(key, value);
            }
        }
        for edit in edits {
            let default = Metadata::empty(edit.folder);
            let record = changed.get(edit.path, edit.folder).unwrap_or(&default);
            if edit.increment.is_some()
                || edit
                    .fields
                    .iter()
                    .any(|(name, value)| record.get(name) != Some(value.as_str()))
            {
                return Err(stream::invalid("game update did not round-trip"));
            }
        }
        Ok(changed)
    }

    pub(crate) fn get(&self, relative: &Path, folder: bool) -> Option<&Metadata> {
        if folder { &self.folders } else { &self.games }.get(relative)
    }

    pub(crate) fn played(&self) -> impl Iterator<Item = (&Path, &str)> {
        self.games.iter().filter_map(|(path, metadata)| {
            let when = metadata.get("lastplayed")?;
            (metadata.play_count() > 0 && !metadata.flag("nogamecount"))
                .then_some((path.as_path(), when))
        })
    }

    pub(crate) fn favorites(&self) -> impl Iterator<Item = &Path> {
        self.games
            .iter()
            .filter(|(_, metadata)| metadata.flag("favorite"))
            .map(|(path, _)| path.as_path())
    }
}

// Lexical keys only: parsing never opens a path from XML. The scanner remains
// responsible for checking physical entries (including symlinks) before use.
fn relative_key(raw: &str, system_root: &Path) -> Option<PathBuf> {
    let normalized = raw.replace('\\', "/");
    let path = Path::new(&normalized);
    let relative = if path.has_root() {
        path.strip_prefix(system_root).ok()?
    } else {
        path
    };
    let mut key = PathBuf::new();
    for component in relative.components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(part) if !part.to_str()?.contains(':') => key.push(part),
            _ => return None,
        }
    }
    (!key.as_os_str().is_empty()).then_some(key)
}

fn prevents_enrichment(field: &str, value: &str, folder: bool, stem: &str) -> bool {
    match field {
        "hidden" | "hidemetadata" | "nomultiscrape" => value == "true",
        _ if folder || value.is_empty() => false,
        "name" => value != stem,
        "desc" | "rating" | "releasedate" | "developer" | "publisher" | "genre" | "players"
        | "sortname" | "collectionsortname" => {
            value != FIELDS[field_index(field, false).unwrap()].1
        }
        "image" | "thumbnail" | "marquee" | "video" => true,
        _ => false,
    }
}

impl Metadata {
    // An already curated row doesn't need a second pass over a large XML file.
    // A bare row is not evidence of absence: still check the current file.
    pub(super) fn curated(&self, stem: &str) -> bool {
        FIELDS.iter().enumerate().any(|(index, (field, _, _))| {
            prevents_enrichment(field, self.value(index), false, stem)
        })
    }
}

/// Scan the current source, not a cached index. Check every matching record
/// and field, including duplicates the display index would collapse. A path
/// may come last, so only retain the decision for the current record.
pub(super) fn can_enrich(
    path: &Path,
    meta: &fs::Metadata,
    root: &Path,
    relative: &Path,
) -> io::Result<bool> {
    use quick_xml::events::Event;
    if meta.len() > MAX_BYTES {
        return Err(stream::invalid("gamelist too large"));
    }
    let stem = crate::content_stem(relative)
        .and_then(|s| s.to_str())
        .unwrap();
    let mut eligible = true;
    let mut seen = false;
    let mut target = false;
    let mut paths = 0;
    let mut excluded = false;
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
                    if let Some(key) = relative_key(value, root) {
                        target |= if folder {
                            relative != key && relative.starts_with(key)
                        } else {
                            relative == key
                        };
                    }
                } else {
                    excluded |= prevents_enrichment(field, value, folder, stem);
                }
            } else if depth == 2 {
                if target {
                    eligible &= !excluded && paths == 1 && (folder || !seen);
                    seen |= !folder;
                }
                target = false;
                paths = 0;
                excluded = false;
            }
            Ok(())
        },
    )?;
    Ok(eligible)
}

#[cfg(test)]
mod tests;
