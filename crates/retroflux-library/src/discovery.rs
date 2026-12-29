//! SystemData::populateFolder, FileData::getSortName and FileSorts at ES-DE
//! 0b2897d7d266607cf239138e0a374a4f69a814ed. Probe just the top level at
//! startup rather than materializing an entire tree of FileData objects.

use super::*;
use std::io::Write as _;
use systems::Definition;

pub(super) struct Filter<'a> {
    definition: Option<&'static Definition>,
    extensions: &'a [&'a str],
}

impl<'a> Filter<'a> {
    pub(super) fn new(system: &System, extensions: &'a [&'a str]) -> Self {
        Self {
            definition: systems::lookup(&system.id),
            extensions,
        }
    }

    pub(super) fn accepts(&self, path: &Path) -> bool {
        match self.definition {
            Some(def) => {
                content_extension(path).is_some_and(|s| def.supports(s))
                    && (self.extensions.contains(&"*") || supported(path, self.extensions))
            }
            None => supported(path, self.extensions),
        }
    }
}

pub(super) fn disabled(path: &Path) -> bool {
    path.join("noload.txt").is_file()
}

impl Catalog {
    /// Walk the physical library in browsing order, descending into folders.
    /// Each step yields a complete game, including defaults, or a discovery
    /// error. Continue after an error to skip the affected subtree. No reads
    /// happen before the first step; unopened folders are never materialized.
    pub fn games(&self, extensions: &[&str]) -> impl Iterator<Item = io::Result<Game>> {
        let mut start = true;
        let mut stack = Vec::new();
        std::iter::from_fn(move || {
            if std::mem::take(&mut start) {
                match self.read_root(extensions) {
                    Ok(entries) => stack.push(entries.into_iter()),
                    Err(error) => return Some(Err(error)),
                }
            }
            loop {
                match stack.last_mut()?.next() {
                    Some(Entry::Game(game)) => return Some(Ok(game)),
                    Some(Entry::Folder(folder)) => match self.read_folder(&folder, extensions) {
                        Ok(entries) => stack.push(entries.into_iter()),
                        Err(error) => return Some(Err(error)),
                    },
                    None => {
                        stack.pop();
                    }
                }
            }
        })
    }

    /// Discover systems with a candidate file or visible subfolder. Pass
    /// extensions without dots. `*` enables all registered extensions, never
    /// arbitrary files in unregistered folders. An empty list enables none.
    pub fn read_root(&self, extensions: &[&str]) -> io::Result<Vec<Entry>> {
        let mut folders = Vec::new();
        for item in fs::read_dir(&self.root)? {
            let item = item?;
            if !item.file_type()?.is_dir()
                || !visible(Path::new(&item.file_name()))
                || item.file_name().to_str().is_none()
            {
                continue;
            }
            let path = item.path();
            if disabled(&path) {
                continue;
            }
            let system = Arc::new(System::new(path.clone(), self.data.clone()));
            let filter = Filter::new(&system, extensions);
            let mut candidates = match fs::read_dir(&path) {
                Ok(candidates) => candidates,
                // One private or damaged folder must not hide the others.
                Err(error) => {
                    let _ = writeln!(
                        io::stderr(),
                        "warning: skipping {}: {error}",
                        path.display()
                    );
                    continue;
                }
            };
            if candidates.any(|entry| {
                entry.is_ok_and(|file| {
                    visible(Path::new(&file.file_name()))
                        && file.file_type().is_ok_and(|kind| {
                            (kind.is_file() && filter.accepts(&file.path()))
                                || (kind.is_dir() && !disabled(&file.path()))
                        })
                })
            }) {
                folders.push(Folder {
                    name: system.name.clone(),
                    path,
                    system,
                    metadata: Metadata::empty(true),
                    linked_game: None,
                });
            }
        }
        sort_folders(&mut folders);
        Ok(folders.into_iter().map(Entry::Folder).collect())
    }

    /// Read one physical folder, or a flattened system if explicitly requested
    /// by `flatten.txt`. Keep actual paths for launches and media in both cases.
    pub fn read_folder(&self, folder: &Folder, extensions: &[&str]) -> io::Result<Vec<Entry>> {
        let system = &folder.system;
        let relative = folder
            .path
            .strip_prefix(&system.root)
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        if system.root.parent() != Some(self.root.as_path())
            || system.root.file_name().is_none()
            || !visible(Path::new(&system.id))
            || !directory(&system.root)?
            || disabled(&system.root)
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        let list = self.gamelist(system)?;
        if !relative.as_os_str().is_empty() && !accessible(system, relative, &list)? {
            return Err(io::ErrorKind::NotFound.into());
        }
        let flatten = folder.path == system.root && system.root.join("flatten.txt").is_file();
        let filter = Filter::new(system, extensions);
        let mut pending = vec![folder.path.clone()];
        let mut folders = Vec::new();
        let mut games = Vec::new();
        let mut siblings = Vec::new();
        while let Some(dir) = pending.pop() {
            for item in fs::read_dir(dir)? {
                let item = item?;
                if !visible(Path::new(&item.file_name())) {
                    continue;
                }
                let kind = item.file_type()?;
                let path = item.path();
                if !kind.is_dir() && !(kind.is_file() && filter.accepts(&path)) {
                    continue;
                }
                let relative = path.strip_prefix(&system.root).unwrap();
                let metadata = list
                    .get(relative, kind.is_dir())
                    .cloned()
                    .unwrap_or_else(|| Metadata::empty(kind.is_dir()));
                if metadata.flag("hidden") {
                    continue;
                }
                if kind.is_file() {
                    siblings.push(Game::with_metadata(path, system.clone(), metadata));
                } else if !disabled(&path) {
                    if flatten {
                        pending.push(path);
                    } else {
                        let mut child = Folder::with_metadata(path, system.clone(), metadata);
                        child.linked_game = folder_link(&child, &list, &filter).map(Box::new);
                        folders.push(child);
                    }
                }
            }
            playlists::group(&mut siblings);
            games.append(&mut siblings);
        }
        sort_folders(&mut folders);
        sort_games(&mut games, false);
        Ok(folders
            .into_iter()
            .map(Entry::Folder)
            .chain(games.into_iter().map(Entry::Game))
            .collect())
    }
}

// GamelistBase::input at ES-DE 0b2897d matches a child path exactly after
// normalizing backslashes. Walk only that branch, matching real entry names
// so case aliases cannot bypass hidden metadata on case-insensitive volumes.
fn folder_link(folder: &Folder, list: &Gamelist, filter: &Filter<'_>) -> Option<Game> {
    let link = folder.metadata.get("folderlink")?;
    if link.is_empty() || link.contains(':') {
        return None;
    }
    let link = link.replace('\\', "/");
    if !visible(Path::new(&link)) || !filter.accepts(Path::new(&link)) {
        return None;
    }
    let mut path = folder.path.clone();
    let mut parts = link.split('/').peekable();
    while let Some(name) = parts.next() {
        let entry = fs::read_dir(&path)
            .ok()?
            .filter_map(Result::ok)
            .find(|item| item.file_name() == name)?;
        let kind = entry.file_type().ok()?;
        path = entry.path();
        let relative = path.strip_prefix(&folder.system.root).ok()?;
        let metadata = list.get(relative, kind.is_dir());
        if metadata.is_some_and(|m| m.flag("hidden")) {
            return None;
        }
        if parts.peek().is_none() {
            return kind.is_file().then(|| {
                Game::with_metadata(
                    path,
                    folder.system.clone(),
                    metadata.cloned().unwrap_or_default(),
                )
            });
        }
        if !kind.is_dir() || disabled(&path) {
            return None;
        }
    }
    None
}

pub(super) fn accessible(system: &System, relative: &Path, list: &Gamelist) -> io::Result<bool> {
    if !visible(relative) {
        return Ok(false);
    }
    let mut prefix = PathBuf::new();
    for component in relative {
        prefix.push(component);
        let path = system.root.join(&prefix);
        if !directory(&path)?
            || disabled(&path)
            || list.get(&prefix, true).is_some_and(|m| m.flag("hidden"))
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn sort_folders(folders: &mut [Folder]) {
    folders.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    folders.sort_by_cached_key(|f| f.name.to_uppercase());
}

pub(super) fn sort_games(games: &mut [Game], collection: bool) {
    games.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    games.sort_by_cached_key(|game| {
        game.metadata
            .get("collectionsortname")
            .filter(|s| collection && !s.is_empty())
            .unwrap_or_else(|| game.sort_title())
            .to_uppercase()
    });
}
