//! Automatic and custom collections. See ES-DE CollectionSystemsManager.cpp
//! (0b2897d7d266607cf239138e0a374a4f69a814ed). Resolve only nominated paths;
//! a ten-game collection should not require crawling the entire ROM tree.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;

use super::*;
use discovery::{Filter, disabled, sort_games};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collection {
    pub name: String,
    pub path: PathBuf,
}

/// A virtual page can still be useful when one system's gamelist fails.
/// Never fall back to unfiltered paths: the missing metadata may hide games.
#[derive(Debug, Default)]
pub struct CollectionRead {
    pub games: Vec<Game>,
    pub skipped_systems: usize,
}

fn collection_name(path: &Path) -> Option<&str> {
    let name = path
        .file_name()?
        .to_str()?
        .strip_prefix("custom-")?
        .strip_suffix(".cfg")?;
    (!name.is_empty()).then_some(name)
}

impl Game {
    /// Sort newest first, including imported ES-DE timestamps. Path order
    /// breaks ties consistently between an open Recent page and a fresh read.
    pub fn recent_key(&self) -> (Reverse<&str>, &Path) {
        (
            Reverse(self.metadata.get("lastplayed").unwrap_or("0")),
            &self.path,
        )
    }
}

impl Catalog {
    /// Visit a physical system in folder-sized batches. Return false from
    /// the visitor to stop early (for example, after locating artwork).
    pub fn visit_tree(
        &self,
        root: &Folder,
        extensions: &[&str],
        mut visit: impl FnMut(Entry) -> bool,
    ) -> io::Result<()> {
        let mut pending = vec![root.clone()];
        while let Some(folder) = pending.pop() {
            for entry in self.read_folder(&folder, extensions)? {
                if let Entry::Folder(child) = &entry {
                    pending.push(child.clone());
                }
                if !visit(entry) {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// ES-DE AUTO_ALL_GAMES, including games with no stored metadata. Read
    /// only when opened, using the same visibility and playlist rules as browsing.
    pub fn all_games_report(&self, extensions: &[&str]) -> io::Result<CollectionRead> {
        let mut result = CollectionRead::default();
        for root in self.read_root(extensions)? {
            let Entry::Folder(folder) = root else {
                continue;
            };
            let start = result.games.len();
            let read = self.visit_tree(&folder, extensions, |entry| {
                if let Entry::Game(game) = entry
                    && !game.metadata.flag("nogamecount")
                {
                    result.games.push(game);
                }
                true
            });
            if read.is_err() {
                result.games.truncate(start);
                result.skipped_systems += 1;
            }
        }
        sort_games(&mut result.games, false);
        Ok(result)
    }

    pub fn discover_collections(&self) -> io::Result<Vec<Collection>> {
        let dir = self.data.join("collections");
        let mut lists = Vec::new();
        if directory(&dir)? {
            for item in fs::read_dir(dir)? {
                let item = item?;
                let path = item.path();
                if let Some(name) = collection_name(&path)
                    && item.file_type()?.is_file()
                {
                    lists.push(Collection {
                        name: name.into(),
                        path,
                    });
                }
            }
        }
        #[cfg(feature = "sqlite-catalog")]
        if let Some(store) = &self.working {
            store.observe_collections(self, &lists)?;
        }
        lists.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(lists)
    }

    /// Skip unreadable gamelists. Use [`Self::read_collection_report`] to detect omissions.
    pub fn read_collection(&self, list: &Collection, extensions: &[&str]) -> io::Result<Vec<Game>> {
        Ok(self.read_collection_report(list, extensions)?.games)
    }

    /// Resolve a custom collection and report skipped systems.
    pub fn read_collection_report(
        &self,
        list: &Collection,
        extensions: &[&str],
    ) -> io::Result<CollectionRead> {
        if list.path.parent() != Some(&self.data.join("collections"))
            || collection_name(&list.path).is_none()
            || regular(&self.data, list.path.strip_prefix(&self.data).unwrap())?.is_none()
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        let content = text(&list.path)?;
        let canonical = self.root.canonicalize()?;
        let paths = content
            .trim_start_matches('\u{feff}')
            .lines()
            .filter_map(|line| {
                if let Some(path) = line.strip_prefix("%ROMPATH%/") {
                    return Some(PathBuf::from(path.trim_start_matches('/')));
                }
                let absolute = Path::new(line);
                if !absolute.is_absolute() {
                    return None;
                }
                absolute
                    .strip_prefix(&self.root)
                    .or_else(|_| absolute.strip_prefix(&canonical))
                    .ok()
                    .map(Path::to_owned)
            })
            .collect::<Vec<_>>();
        #[cfg(feature = "sqlite-catalog")]
        if let Some(store) = &self.working {
            // The actual file name, not a caller-supplied display label.
            store.observe_members(self, collection_name(&list.path).unwrap(), &paths)?;
        }
        let mut result = self.resolve_report(&paths, extensions, false)?;
        result
            .games
            .retain(|game| !game.metadata.flag("nogamecount"));
        sort_games(&mut result.games, true);
        Ok(result)
    }

    /// Skip unreadable gamelists. Use [`Self::favorites_report`] to detect omissions.
    pub fn favorites(&self, extensions: &[&str]) -> io::Result<Vec<Game>> {
        Ok(self.favorites_report(extensions)?.games)
    }

    /// Like ES-DE's AUTO_FAVORITES, exclude favorites not counted as games.
    pub fn favorites_report(&self, extensions: &[&str]) -> io::Result<CollectionRead> {
        let mut games = Vec::new();
        let skipped_systems = self.visit_gamelists(extensions, |system, list, filter| {
            let mut entries = DirectoryIndex::new(&system.root, list.favorites());
            for relative in list.favorites() {
                if let Some(game) = entries.resolve_game(system, list, filter, relative)?
                    && game.is_favorite()
                    && !game.metadata.flag("nogamecount")
                {
                    games.push(game);
                }
            }
            Ok(())
        })?;
        sort_games(&mut games, false);
        Ok(CollectionRead {
            games,
            skipped_systems,
        })
    }

    /// Newest visible games by gamelist `lastplayed`, including imported timestamps.
    pub fn recent_report(&self, extensions: &[&str], limit: usize) -> io::Result<CollectionRead> {
        if limit == 0 {
            return Ok(CollectionRead::default());
        }
        // FileSorts::compareLastPlayed compares ISO strings directly. Break ties
        // by path so the cutoff doesn't depend on directory or hash map order.
        let mut recent = BTreeMap::<(Reverse<String>, PathBuf), Game>::new();
        let skipped_systems = self.visit_gamelists(extensions, |system, list, filter| {
            let mut entries =
                DirectoryIndex::new(&system.root, list.played().map(|(path, _)| path));
            for (relative, played) in list.played() {
                if recent.len() == limit
                    && let Some(((Reverse(oldest), _), _)) = recent.last_key_value()
                    && played < oldest.as_str()
                {
                    continue;
                }
                if let Some(game) = entries.resolve_game(system, list, filter, relative)? {
                    let (Reverse(time), path) = game.recent_key();
                    recent.insert((Reverse(time.to_owned()), path.to_owned()), game);
                    if recent.len() > limit {
                        recent.pop_last();
                    }
                }
            }
            Ok(())
        })?;
        Ok(CollectionRead {
            games: recent.into_values().collect(),
            skipped_systems,
        })
    }

    // Resolve each system from one snapshot before the single-system cache turns over.
    fn visit_gamelists(
        &self,
        extensions: &[&str],
        mut visit: impl FnMut(&Arc<System>, &Gamelist, &Filter<'_>) -> io::Result<()>,
    ) -> io::Result<usize> {
        let mut skipped_systems = 0;
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let folder = entry.file_name();
            if !entry.file_type()?.is_dir()
                || !visible(Path::new(&folder))
                || folder.to_str().is_none()
            {
                continue;
            }
            let system = Arc::new(System::new(entry.path(), self.data.clone()));
            if disabled(&system.root) {
                continue;
            }
            let Ok(list) = self.gamelist(&system) else {
                skipped_systems += 1;
                continue;
            };
            visit(&system, &list, &Filter::new(&system, extensions))?;
        }
        Ok(skipped_systems)
    }

    /// Skip unreadable gamelists. Use [`Self::resolve_report`] to detect omissions.
    pub fn resolve(
        &self,
        paths: &[PathBuf],
        extensions: &[&str],
        sorted: bool,
    ) -> io::Result<Vec<Game>> {
        Ok(self.resolve_report(paths, extensions, sorted)?.games)
    }

    /// Group reads by system to avoid reparsing alternating gamelists with the
    /// single-system cache. Preserve input order unless sorting was requested.
    pub fn resolve_report(
        &self,
        paths: &[PathBuf],
        extensions: &[&str],
        sorted: bool,
    ) -> io::Result<CollectionRead> {
        let mut skipped_systems = 0;
        let mut groups = BTreeMap::new();
        let mut seen = HashSet::new();
        for (index, path) in paths.iter().enumerate() {
            if visible(path) && seen.insert(path) {
                let mut parts = path.components();
                let folder = parts.next().unwrap().as_os_str();
                if folder.to_str().is_some() && parts.next().is_some() {
                    groups
                        .entry(folder)
                        .or_insert_with(Vec::new)
                        .push((index, path));
                }
            }
        }
        let mut found = Vec::new();
        let mut systems = DirectoryIndex::new(&self.root, groups.keys().copied().map(Path::new));
        for (folder, group) in groups {
            let root = self.root.join(folder);
            if !systems
                .kind(&self.root, folder)?
                .is_some_and(|kind| kind.is_dir())
                || disabled(&root)
            {
                continue;
            }
            let system = Arc::new(System::new(root, self.data.clone()));
            let filter = Filter::new(&system, extensions);
            let Ok(list) = self.gamelist(&system) else {
                skipped_systems += 1;
                continue;
            };
            let mut entries = DirectoryIndex::new(
                &system.root,
                group
                    .iter()
                    .map(|(_, path)| path.strip_prefix(folder).unwrap()),
            );
            for (index, path) in group {
                let relative = path.strip_prefix(folder).unwrap();
                if let Some(game) = entries.resolve_game(&system, &list, &filter, relative)? {
                    found.push((index, game));
                }
            }
        }
        if !sorted {
            found.sort_unstable_by_key(|(index, _)| *index);
        }
        let mut games = found.into_iter().map(|(_, game)| game).collect::<Vec<_>>();
        if sorted {
            sort_games(&mut games, false);
        }
        Ok(CollectionRead {
            games,
            skipped_systems,
        })
    }
}

// A successful stat can refer to a case alias. Match actual directory names
// for metadata and save identity, scanning each nominated parent once per system.
#[derive(Default)]
struct Directory<'a> {
    scanned: bool,
    wanted: HashMap<&'a OsStr, Option<fs::FileType>>,
}

struct DirectoryIndex<'a>(HashMap<PathBuf, Directory<'a>>);

impl<'a> DirectoryIndex<'a> {
    fn new(root: &Path, paths: impl Iterator<Item = &'a Path>) -> Self {
        let mut directories = HashMap::<PathBuf, Directory>::new();
        // Bound storage by nominated components, not the size of the ROM tree.
        // Only read a directory once its ancestors have been validated.
        for relative in paths {
            let mut parent = root.to_owned();
            for name in relative {
                directories
                    .entry(parent.clone())
                    .or_default()
                    .wanted
                    .insert(name, None);
                parent.push(name);
            }
        }
        Self(directories)
    }

    fn kind(&mut self, parent: &Path, name: &OsStr) -> io::Result<Option<fs::FileType>> {
        let directory = self.0.get_mut(parent).expect("nominated parent");
        if !directory.scanned {
            directory.scanned = true;
            let items = match fs::read_dir(parent) {
                Ok(items) => items,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound
                            | io::ErrorKind::NotADirectory
                            | io::ErrorKind::PermissionDenied
                    ) =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(e),
            };
            for item in items {
                let item = item?;
                if let Some(kind) = directory.wanted.get_mut(item.file_name().as_os_str()) {
                    *kind = item.file_type().ok();
                }
            }
        }
        Ok(directory.wanted.get(name).copied().flatten())
    }

    fn resolve_game(
        &mut self,
        system: &Arc<System>,
        list: &Gamelist,
        filter: &Filter<'_>,
        relative: &Path,
    ) -> io::Result<Option<Game>> {
        if !visible(relative) || !filter.accepts(relative) {
            return Ok(None);
        }
        let metadata = list.get(relative, false).cloned().unwrap_or_default();
        if metadata.flag("hidden") {
            return Ok(None);
        }
        let mut path = system.root.clone();
        let mut parts = relative.iter().peekable();
        while let Some(name) = parts.next() {
            let Some(kind) = self.kind(&path, name)? else {
                return Ok(None);
            };
            path.push(name);
            if parts.peek().is_none() {
                return Ok(kind
                    .is_file()
                    .then(|| Game::with_metadata(path, system.clone(), metadata)));
            }
            let prefix = path.strip_prefix(&system.root).unwrap();
            if !kind.is_dir()
                || disabled(&path)
                || list.get(prefix, true).is_some_and(|m| m.flag("hidden"))
            {
                return Ok(None);
            }
        }
        Ok(None)
    }
}
