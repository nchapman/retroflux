//! Read-only lists alongside a chosen ROM directory. As for folder browsing,
//! the configured location is trusted; checks don't guard against concurrent
//! replacement of files or directories.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::{fs, io};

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

fn kind(path: &Path) -> io::Result<Option<fs::FileType>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta.file_type())),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidFilename
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn list_file(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        !hidden(&name.to_string_lossy()) && !name.eq_ignore_ascii_case("map.txt")
    }) && supported(path, &["txt"])
}

fn text(path: &Path) -> io::Result<String> {
    const LIMIT: u64 = 1024 * 1024;
    let mut text = String::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "collection text exceeds 1 MiB",
        ));
    }
    Ok(text)
}

#[derive(Default)]
struct Aliases(HashMap<String, String>);

impl Aliases {
    fn read(dir: &Path) -> io::Result<Self> {
        let path = dir.join("map.txt");
        if !kind(&path)?.is_some_and(|k| k.is_file()) {
            return Ok(Self::default());
        }
        let mut aliases = Self::default();
        for line in text(&path)?.lines() {
            // One label can be expanded many times in a list with duplicates.
            if let Some((file, label)) = line.split_once('\t')
                && !label.is_empty()
                && label.len() <= 1024
            {
                aliases.0.insert(file.to_owned(), label.to_owned());
            }
        }
        Ok(aliases)
    }

    fn get(&self, path: &Path) -> Option<&str> {
        self.0.get(path.file_name()?.to_str()?).map(String::as_str)
    }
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
        let mut games = resolve(root, paths, extensions)?;
        games.retain(|g| {
            !aliases
                .get(&g.path)
                .is_some_and(|label| label.starts_with('.'))
        });
        names::label_in_place(&mut games);
        let mut renamed = false;
        for game in &mut games {
            if let Some(label) = aliases.get(&game.path) {
                game.name = label.to_owned();
                renamed = true;
            }
        }
        if renamed {
            games.sort_by_cached_key(|g| names::sort_key(g.sort_title()));
        }
        Ok(games)
    }
}

/// Resolve only the listed relative paths. Missing or ineligible entries are
/// omitted from this view, not removed from the caller's saved paths.
pub fn favorites(root: &Path, paths: &[PathBuf], extensions: &[&str]) -> io::Result<Vec<Game>> {
    let mut games = resolve(root, paths.iter().map(PathBuf::as_path), extensions)?;
    names::label_games(&mut games);
    Ok(games)
}

fn resolve<'a>(
    root: &Path,
    paths: impl Iterator<Item = &'a Path>,
    extensions: &[&str],
) -> io::Result<Vec<Game>> {
    if !fs::symlink_metadata(root)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid ROM directory",
        ));
    }
    let mut games = Vec::new();
    for relative in paths {
        if supported(relative, extensions)
            && !supported(relative, &["so", "dll", "dylib"])
            && let Some(path) = regular_file(root, relative)?
        {
            let emulator = system(relative).and_then(|s| names::system(&s).1.map(str::to_owned));
            games.push(game(path, emulator));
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
        .map(|s| names::system(&s).0.to_owned())
        .unwrap_or_default()
}
