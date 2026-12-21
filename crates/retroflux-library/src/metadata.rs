//! Read-only ES-DE gamelists. References at ES-DE 0b2897d (MIT), es-app/src:
//! MetaData.cpp (declarations and createFromXML), GamelistFileParser.cpp
//! (parseGamelist), FileData.cpp (flag comparisons and sort-name fallback).

use std::collections::HashMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::{fs, io};

use roxmltree::{Document, Node, ParsingOptions};

const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_NODES: u32 = 500_000;

// ES-DE stores even ratings, player counts/ranges and dates as strings. The
// declaration determines the default, not a conversion of nonempty XML text.
fn default_value(field: &str, folder: bool) -> Option<&'static str> {
    Some(match field {
        "name" | "desc" | "controller" => "",
        "sortname" | "collectionsortname" | "screen" | "altemulator" if !folder => "",
        "folderlink" if folder => "",
        "rating" | "lastplayed" => "0",
        "playcount" | "playtime" if !folder => "0",
        "releasedate" => "19700101T000000",
        "developer" | "publisher" | "genre" | "players" => "unknown",
        "favorite" | "completed" | "kidgame" | "hidden" | "broken" | "nomultiscrape"
        | "hidemetadata" => "false",
        "nogamecount" if !folder => "false",
        _ => return None,
    })
}

/// Shared metadata for one game or folder. Default is a game without overrides.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metadata {
    folder: bool,
    fields: Arc<[(Box<str>, Box<str>)]>,
}

impl Metadata {
    pub(super) fn empty(folder: bool) -> Self {
        Self {
            folder,
            ..Default::default()
        }
    }

    fn parse(node: Node<'_, '_>, folder: bool) -> Self {
        let mut fields = Vec::new();
        for child in node.children().filter(Node::is_element) {
            let tag = child.tag_name();
            let key = tag.name();
            if tag.namespace().is_none()
                && let Some(default) = default_value(key, folder)
                && !fields.iter().any(|&(name, _)| name == key)
            {
                // First child wins, including when it's empty.
                fields.push((key, child_text(child).unwrap_or(default)));
            }
        }
        fields.retain(|&(key, value)| Some(value) != default_value(key, folder));
        fields.sort_unstable_by_key(|&(key, _)| key);
        Self {
            folder,
            fields: fields
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        }
    }

    /// XML text or the ES-DE default. Undeclared fields return `None`.
    /// Empty `name` and `sortname` leave display and sort fallbacks to the caller.
    pub fn get(&self, field: &str) -> Option<&str> {
        match self
            .fields
            .binary_search_by(|(key, _)| key.as_ref().cmp(field))
        {
            Ok(index) => Some(&self.fields[index].1),
            Err(_) => default_value(field, self.folder),
        }
    }

    /// Only the literal `true` enables an ES-DE boolean field.
    pub fn flag(&self, field: &str) -> bool {
        default_value(field, self.folder) == Some("false") && self.get(field) == Some("true")
    }
}

fn child_text<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.children()
        .filter(Node::is_text)
        .filter_map(|child| child.text())
        .find(|text| !text.trim().is_empty())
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
                "expected a regular gamelist of at most 16 MiB",
            ));
        }
        // Leave room for the fragment wrapper without doubling the input buffer.
        let mut xml = String::with_capacity(info.len() as usize + 32);
        fs::File::open(path)?
            .take(MAX_BYTES + 1)
            .read_to_string(&mut xml)?;
        if xml.len() as u64 > MAX_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "gamelist exceeds 16 MiB",
            ));
        }
        if xml.is_empty() {
            return Ok(Self::default());
        }
        Self::parse(xml, system_root)
    }

    fn parse(mut xml: String, system_root: &Path) -> io::Result<Self> {
        // ES-DE also writes alternativeEmulator as a sibling of gameList.
        // Wrap the fragment after any XML declaration; neither system labels
        // nor commands are game metadata, regardless of their placement.
        let body = xml.trim_start_matches('\u{feff}');
        let mut start = xml.len() - body.len();
        if body.starts_with("<?xml")
            && let Some(end) = body.find("?>")
        {
            start += end + 2;
        }
        xml.insert_str(start, "<fragment>");
        xml.push_str("</fragment>");
        let doc = Document::parse_with_options(
            &xml,
            ParsingOptions {
                nodes_limit: MAX_NODES,
                ..ParsingOptions::default()
            },
        )
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let mut root = None;
        for node in doc.root_element().children() {
            if node.has_tag_name("gameList") && root.is_none() {
                root = Some(node);
            } else if (node.is_element() && !node.has_tag_name("alternativeEmulator"))
                || (node.is_text() && !node.text().unwrap_or_default().trim().is_empty())
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected gamelist content",
                ));
            }
        }
        let root =
            root.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing gameList"))?;
        let mut list = Self::default();
        for node in root.children() {
            let folder = node.has_tag_name("folder");
            if !folder && !node.has_tag_name("game") {
                continue;
            }
            let Some(path) = node
                .children()
                .find(|child| child.has_tag_name("path"))
                .and_then(child_text)
                .and_then(|raw| relative_key(raw, system_root))
            else {
                continue;
            };
            let entries = if folder {
                &mut list.folders
            } else {
                &mut list.games
            };
            entries.insert(path, Metadata::parse(node, folder));
        }
        Ok(list)
    }

    pub(crate) fn get(&self, relative: &Path, folder: bool) -> Option<&Metadata> {
        if folder { &self.folders } else { &self.games }.get(relative)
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

#[cfg(test)]
mod tests;
