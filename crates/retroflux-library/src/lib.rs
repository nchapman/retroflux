//! Read-only discovery of one level of a game library at a time.
//!
//! [`read_root`] groups system folders. Open a returned [`Folder`] with
//! [`Folder::read`] when needed. Both calls are blocking: the host decides
//! when and where to run them, what extensions to show, and which emulator
//! identifiers (if any) correspond to trusted installations.

pub mod collections;
mod names;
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

/// One candidate file. Discovery never opens it, even for ZIPs or playlists.
/// Keep `path` for identity; `name` may change when siblings are added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub name: String,
    pub path: PathBuf,
    pub emulator: Option<String>,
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
    let source = Source {
        path: root.as_ref().to_owned(),
        emulator: None,
    };
    read(&[source], extensions, true)
}

impl Folder {
    /// Read one level, inheriting each source's emulator through subfolders.
    /// A failed source fails the listing rather than silently omitting games.
    pub fn read(&self, extensions: &[&str]) -> io::Result<Vec<Entry>> {
        read(&self.sources, extensions, false)
    }
}

fn read(sources: &[Source], extensions: &[&str], root: bool) -> io::Result<Vec<Entry>> {
    let mut folders: BTreeMap<String, Vec<Source>> = BTreeMap::new();
    let mut games = Vec::new();
    for source in sources {
        for child in fs::read_dir(&source.path)? {
            let child = child?;
            let file_name = child.file_name();
            let name = file_name.to_string_lossy();
            if hidden(&name) {
                continue;
            }
            let kind = child.file_type()?;
            if kind.is_dir() {
                let (label, hint) = if root {
                    names::system(&name)
                } else {
                    (name.as_ref(), None)
                };
                folders.entry(label.to_owned()).or_default().push(Source {
                    path: child.path(),
                    emulator: hint.map(str::to_owned).or_else(|| source.emulator.clone()),
                });
            } else if kind.is_file() && supported(Path::new(&file_name), extensions) {
                games.push(game(child.path(), source.emulator.clone()));
            }
        }
    }

    let mut entries: Vec<_> = folders
        .into_iter()
        .map(|(name, mut sources)| {
            sources.sort_by(|a, b| a.path.cmp(&b.path));
            Entry::Folder(Folder { name, sources })
        })
        .collect();
    entries.sort_by_cached_key(|e| names::sort_key(e.name()));
    names::label_games(&mut games);
    entries.extend(games.into_iter().map(Entry::Game));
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
    }
}

#[cfg(test)]
mod tests;
