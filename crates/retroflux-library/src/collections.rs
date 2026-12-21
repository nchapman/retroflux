//! Read-only custom collections. See ES-DE CollectionSystemsManager.cpp
//! (0b2897d7d266607cf239138e0a374a4f69a814ed). Resolve only nominated paths;
//! a ten-game collection should not require crawling the entire ROM tree.

use std::collections::{BTreeMap, HashSet};

use super::*;
use discovery::{Filter, accessible, disabled, sort_games};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collection {
    pub name: String,
    pub path: PathBuf,
}

fn collection_name(path: &Path) -> Option<&str> {
    let name = path
        .file_name()?
        .to_str()?
        .strip_prefix("custom-")?
        .strip_suffix(".cfg")?;
    (!name.is_empty()).then_some(name)
}

impl Catalog {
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
        lists.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(lists)
    }

    pub fn read_collection(&self, list: &Collection, extensions: &[&str]) -> io::Result<Vec<Game>> {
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
        let mut games = self.resolve(&paths, extensions, false)?;
        games.retain(|game| !game.metadata.flag("nogamecount"));
        sort_games(&mut games, true);
        Ok(games)
    }

    /// Merge a local overlay with imported favorites only on demand. Resolve
    /// each system while its gamelist is hot; never retain the entire library.
    pub fn favorites(
        &self,
        overrides: &BTreeMap<PathBuf, bool>,
        extensions: &[&str],
    ) -> io::Result<Vec<Game>> {
        let mut games = Vec::new();
        let mut additions = BTreeMap::new();
        for (path, &favorite) in overrides {
            if favorite
                && visible(path)
                && let Some(folder) = path.iter().next()
            {
                additions
                    .entry(folder)
                    .or_insert_with(Vec::new)
                    .push(path.clone());
            }
        }
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let folder = entry.file_name();
            if !entry.file_type()?.is_dir()
                || !visible(Path::new(&folder))
                || folder.to_str().is_none()
            {
                continue;
            }
            let system = System::new(entry.path(), self.data.clone());
            if disabled(&system.root) {
                continue;
            }
            let mut paths = additions.remove(folder.as_os_str()).unwrap_or_default();
            if let Ok(list) = self.gamelist(&system) {
                paths.extend(
                    list.favorites()
                        .map(|path| Path::new(&folder).join(path))
                        .filter(|path| !overrides.contains_key(path)),
                );
            }
            if !paths.is_empty() {
                games.extend(self.resolve(&paths, extensions, false)?);
            }
        }
        sort_games(&mut games, false);
        Ok(games)
    }

    /// Resolve local favorites or ordered recents. Group reads by system to
    /// avoid reparsing alternating gamelists with the single-system cache.
    pub fn resolve(
        &self,
        paths: &[PathBuf],
        extensions: &[&str],
        sorted: bool,
    ) -> io::Result<Vec<Game>> {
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
        for (folder, group) in groups {
            let root = self.root.join(folder);
            if !directory(&root)? || disabled(&root) {
                continue;
            }
            let system = Arc::new(System::new(root, self.data.clone()));
            let filter = Filter::new(&system, extensions);
            let list = self.gamelist(&system)?;
            for (index, path) in group {
                let relative = path.strip_prefix(folder).unwrap();
                if !filter.accepts(relative) {
                    continue;
                }
                let metadata = list.get(relative, false).cloned().unwrap_or_default();
                if metadata.flag("hidden") {
                    continue;
                }
                let parent = relative.parent().unwrap();
                if !parent.as_os_str().is_empty() && !accessible(&system, parent, &list)? {
                    continue;
                }
                let path = self.root.join(path);
                if path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                    found.push((index, Game::with_metadata(path, system.clone(), metadata)));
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
        Ok(games)
    }
}
