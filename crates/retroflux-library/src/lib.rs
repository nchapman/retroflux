//! Read-only discovery of one level of a game library at a time.
//!
//! [`read_root`] groups system folders. Open a returned [`Folder`] with
//! [`Folder::read`] when needed. Both calls are blocking: the host decides
//! when and where to run them, what extensions to show, and which emulator
//! identifiers (if any) correspond to trusted installations.

pub mod collections;
mod metadata;
mod names;
mod playlists;
pub use names::game_title;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

/// A physical directory. The optional identifier is a hint, never a path to load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub path: PathBuf,
    pub emulator: Option<String>,
}

/// A logical folder can span several physical sources. Construct one directly
/// to assign a name and emulator without relying on folder naming conventions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub name: String,
    pub sources: Vec<Source>,
}

/// One candidate file. Discovery may read M3U playlists, not the games inside.
/// Keep `path` for identity; `name` may change when siblings are added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub name: String,
    pub path: PathBuf,
    pub emulator: Option<String>,
    /// Visible root folder alias captured when resolving a cross-system list.
    pub system_alias: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Folder(Folder),
    Game(Game),
}

impl Entry {
    pub fn name(&self) -> &str {
        match self {
            Self::Folder(folder) => &folder.name,
            Self::Game(game) => &game.name,
        }
    }
}

/// Discover system folders and loose games. Only immediate children named
/// `System (identifier)` supply an emulator hint. Pass extensions without a
/// leading dot; an empty allowlist returns directories only.
pub fn read_root(root: impl AsRef<Path>, extensions: &[&str]) -> io::Result<Vec<Entry>> {
    ListingOptions::default().read_root(root.as_ref(), extensions)
}

impl Folder {
    /// Read one level, inheriting each source's emulator through subfolders.
    /// A failed source fails the listing rather than silently omitting games.
    pub fn read(&self, extensions: &[&str]) -> io::Result<Vec<Entry>> {
        ListingOptions::default().read_folder(self, extensions)
    }
}

/// Options for physical folder listings. Explicit lists always keep their own targets.
#[derive(Clone, Copy, Debug, Default)]
pub struct ListingOptions {
    /// Keep individual disc images alongside M3U playlists.
    pub show_discs: bool,
}

impl ListingOptions {
    pub fn read_root(self, root: &Path, extensions: &[&str]) -> io::Result<Vec<Entry>> {
        let source = Source {
            path: root.to_owned(),
            emulator: None,
        };
        read(&[source], extensions, true, self)
    }

    pub fn read_folder(self, folder: &Folder, extensions: &[&str]) -> io::Result<Vec<Entry>> {
        read(&folder.sources, extensions, false, self)
    }
}

fn read(
    sources: &[Source],
    extensions: &[&str],
    root: bool,
    options: ListingOptions,
) -> io::Result<Vec<Entry>> {
    let mut folders = BTreeMap::new();
    let mut games = Vec::new();
    for source in sources {
        let children = fs::read_dir(&source.path)?;
        let aliases = metadata::Aliases::read(&source.path).unwrap_or_default();
        let mut siblings = Vec::new();
        for child in children {
            let child = child?;
            let file_name = child.file_name();
            let name = file_name.to_string_lossy();
            let alias = aliases.get(Path::new(&file_name));
            if hidden(&name) || alias.is_some_and(|s| s.starts_with('.')) {
                continue;
            }
            let kind = child.file_type()?;
            if kind.is_dir() {
                let (label, hint) = if root {
                    names::system(&name)
                } else {
                    (name.as_ref(), None)
                };
                let name = alias.unwrap_or(label);
                let label = names::unprefixed(name).to_owned();
                // Merged folders take the earliest position among their sources.
                let (order, sources) = folders
                    .entry(label)
                    .or_insert_with(|| (name.to_owned(), Vec::new()));
                if order != name && names::sort_key(name) < names::sort_key(order) {
                    name.clone_into(order);
                }
                sources.push(Source {
                    path: child.path(),
                    emulator: hint.map(str::to_owned).or_else(|| source.emulator.clone()),
                });
            } else if kind.is_file()
                && !file_name.eq_ignore_ascii_case("map.txt")
                && supported(Path::new(&file_name), extensions)
            {
                siblings.push(names::Candidate::new(
                    game(child.path(), source.emulator.clone()),
                    alias,
                ));
            }
        }
        if !options.show_discs {
            playlists::group(&mut siblings);
        }
        games.extend(siblings);
    }

    let mut folders: Vec<_> = folders.into_iter().collect();
    folders.sort_by_cached_key(|(_, (order, _))| names::sort_key(order));
    let mut entries: Vec<_> = folders
        .into_iter()
        .map(|(name, (_, mut sources))| {
            sources.sort_by(|a, b| a.path.cmp(&b.path));
            Entry::Folder(Folder { name, sources })
        })
        .collect();
    games.sort_by(|a, b| a.game.path.cmp(&b.game.path));
    entries.extend(names::label_games(games, true).into_iter().map(Entry::Game));
    Ok(entries)
}

fn hidden(name: &str) -> bool {
    name.starts_with('.') || name == "__MACOSX" || name.ends_with(".disabled")
}

fn supported(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            extensions
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

fn game(path: PathBuf, emulator: Option<String>) -> Game {
    Game {
        name: path
            .file_stem()
            .expect("file with extension")
            .to_string_lossy()
            .into_owned(),
        path,
        emulator,
        system_alias: None,
    }
}

#[cfg(test)]
mod tests;
