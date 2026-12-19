//! Read-only lists alongside a chosen ROM directory. As for folder browsing,
//! the configured location is trusted; checks don't guard against concurrent
//! replacement of files or directories.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::{fs, io};

use crate::metadata::{Aliases, kind, text};
use crate::names::Candidate;
use crate::{Game, game, hidden, names, supported};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collection {
    pub name: String,
    pub path: PathBuf,
}

fn directory(root: &Path) -> io::Result<PathBuf> {
    if root.file_name().is_some() {
        Ok(root.with_file_name("Collections"))
    } else {
        // A root such as `.` has no lexical final component to replace.
        Ok(root.canonicalize()?.with_file_name("Collections"))
    }
}

fn list_file(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        !hidden(&name.to_string_lossy()) && !name.eq_ignore_ascii_case("map.txt")
    }) && supported(path, &["txt"])
}

/// List direct text files in the sibling `Collections` directory, if present.
pub fn discover(root: &Path) -> io::Result<Vec<Collection>> {
    let dir = directory(root)?;
    let mut lists = Vec::new();
    if !kind(&dir)?.is_some_and(|k| k.is_dir()) {
        return Ok(lists);
    }
    let aliases = Aliases::read(&dir)?;
    for child in fs::read_dir(dir)? {
        let child = child?;
        let path = child.path();
        if !list_file(&path) || !child.file_type()?.is_file() {
            continue;
        }
        let name = match aliases.get(&path) {
            Some(label) if label.starts_with('.') => continue,
            Some(label) => label.to_owned(),
            None => path.file_stem().unwrap().to_string_lossy().into_owned(),
        };
        lists.push(Collection { name, path });
    }
    lists.sort_by_cached_key(|list| (names::sort_key(&list.name), list.path.clone()));
    let mut used = HashSet::new();
    for list in &mut lists {
        let title = names::unprefixed(&list.name);
        let mut name = title.to_owned();
        let mut n = 2;
        while !used.insert(name.clone()) {
            name = format!("{title} #{n}");
            n += 1;
        }
        list.name = name;
    }
    Ok(lists)
}

impl Collection {
    /// Read `/Roms/` entries relative to `root`. Preserve order and duplicates
    /// unless a visible ROM alias calls for sorting by display name.
    pub fn read(&self, root: &Path, extensions: &[&str]) -> io::Result<Vec<Game>> {
        let dir = directory(root)?;
        if self.path.parent() != Some(dir.as_path())
            || !list_file(&self.path)
            || !fs::symlink_metadata(&dir)?.is_dir()
            || !fs::symlink_metadata(&self.path)?.is_file()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid collection path",
            ));
        }
        let aliases = Aliases::read(&dir)?;
        let contents = text(&self.path)?;
        let paths = contents
            .lines()
            .filter_map(|line| line.strip_prefix("/Roms/").map(Path::new));
        let games = resolve(root, paths, extensions, Some(&aliases))?;
        let renamed = games.iter().any(|g| g.explicit);
        Ok(names::label_games(games, renamed))
    }
}

/// Resolve only the listed relative paths. Missing or ineligible entries are
/// omitted from this view, not removed from the caller's saved paths.
pub fn favorites(root: &Path, paths: &[PathBuf], extensions: &[&str]) -> io::Result<Vec<Game>> {
    let mut games = resolve(root, paths.iter().map(PathBuf::as_path), extensions, None)?;
    games.sort_by(|a, b| a.game.path.cmp(&b.game.path));
    Ok(names::label_games(games, true))
}

/// Like [`favorites`], but retain the caller's order, including duplicates.
pub fn recent(root: &Path, paths: &[PathBuf], extensions: &[&str]) -> io::Result<Vec<Game>> {
    let games = resolve(root, paths.iter().map(PathBuf::as_path), extensions, None)?;
    Ok(names::label_games(games, false))
}

fn resolve<'a>(
    root: &Path,
    paths: impl Iterator<Item = &'a Path>,
    extensions: &[&str],
    collection: Option<&Aliases>,
) -> io::Result<Vec<Candidate>> {
    if !fs::symlink_metadata(root)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid ROM directory",
        ));
    }
    let mut games = Vec::new();
    let mut maps = HashMap::new();
    for relative in paths {
        if supported(relative, extensions)
            && !relative
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("map.txt"))
            && !supported(relative, &["so", "dll", "dylib"])
            && let Some(path) = regular_file(root, relative)?
        {
            let emulator = system(relative).and_then(|s| names::system(&s).1.map(str::to_owned));
            let aliases = match collection {
                Some(shared) => shared,
                None => {
                    let dir = path.parent().unwrap();
                    maps.entry(dir.to_owned())
                        .or_insert_with(|| Aliases::read(dir).unwrap_or_default())
                }
            };
            let alias = aliases.get(&path);
            if !alias.is_some_and(|s| s.starts_with('.')) {
                games.push(Candidate::new(game(path, emulator), alias));
            }
        }
    }
    Ok(games)
}

fn regular_file(root: &Path, relative: &Path) -> io::Result<Option<PathBuf>> {
    // Check the raw segments too: components() normalizes away interior `.`
    // and trailing separators. Never follow an unchecked directory.
    if relative
        .to_string_lossy()
        .split(std::path::is_separator)
        .any(|part| {
            part.is_empty()
                || hidden(part)
                || part.contains(['\\', ':', '\0'])
                || supported(Path::new(part), &["pak"])
        })
    {
        return Ok(None);
    }
    let mut path = root.to_owned();
    let mut components = relative.components().peekable();
    while let Some(Component::Normal(name)) = components.next() {
        path.push(name);
        let Some(kind) = kind(&path)? else {
            return Ok(None);
        };
        if components.peek().is_none() {
            return Ok(kind.is_file().then_some(path));
        }
        if !kind.is_dir() {
            return Ok(None);
        }
    }
    Ok(None)
}

fn system(relative: &Path) -> Option<std::borrow::Cow<'_, str>> {
    let mut parts = relative.components();
    let Component::Normal(first) = parts.next()? else {
        return None;
    };
    parts.next()?;
    Some(first.to_string_lossy())
}

/// The top-level system name without its emulator hint, or empty for loose files.
pub fn system_label(root: &Path, game: &Game) -> String {
    game.path
        .strip_prefix(root)
        .ok()
        .and_then(system)
        .map(|s| names::unprefixed(names::system(&s).0).to_owned())
        .unwrap_or_default()
}
