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
            Some(_) => {
                self.registered(path)
                    && (self.extensions.contains(&"*") || supported(path, self.extensions))
            }
            None => supported(path, self.extensions),
        }
    }

    fn registered(&self, path: &Path) -> bool {
        self.definition
            .is_some_and(|def| content_extension(path).is_some_and(|s| def.supports(s)))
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
        self.walk_games(extensions, move || self.read_root(extensions))
    }

    /// Lazily walk all physical systems or just the exact discovered `System::id`.
    /// A missing or excluded system yields `NotFound`; a visible system with no
    /// matching games is empty. Continue after a folder error to visit siblings.
    pub fn metadata_games<'a>(
        &'a self,
        extensions: &'a [&'a str],
        system: Option<&str>,
    ) -> impl Iterator<Item = io::Result<Game>> + Send + 'a + use<'a> {
        // Unlike the browser, don't probe for candidates: read_folder will
        // list each system on demand and surface any discovery errors.
        let system = system.map(str::to_owned);
        self.walk_games(extensions, move || {
            self.system_entries(system.as_deref(), |_| true)
        })
    }

    pub(crate) fn walk_games(
        &self,
        extensions: &[&str],
        start: impl FnOnce() -> io::Result<Vec<Entry>> + Send,
    ) -> impl Iterator<Item = io::Result<Game>> + Send {
        let mut start = Some(start);
        let mut stack = Vec::new();
        std::iter::from_fn(move || {
            if let Some(start) = start.take() {
                match start() {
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
        self.system_entries(None, |system| {
            let path = &system.root;
            let filter = Filter::new(system, extensions);
            let mut candidates = match fs::read_dir(path) {
                Ok(candidates) => candidates,
                // One private or damaged folder must not hide the others.
                Err(error) => {
                    let _ = writeln!(
                        io::stderr(),
                        "warning: skipping {}: {error}",
                        path.display()
                    );
                    return false;
                }
            };
            candidates.any(|entry| {
                entry.is_ok_and(|file| {
                    visible(Path::new(&file.file_name()))
                        && file.file_type().is_ok_and(|kind| {
                            (kind.is_file() && filter.accepts(&file.path()))
                                || (kind.is_dir() && !disabled(&file.path()))
                        })
                })
            })
        })
    }

    pub(crate) fn system_entries(
        &self,
        scope: Option<&str>,
        include: impl Fn(&System) -> bool,
    ) -> io::Result<Vec<Entry>> {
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
            let system = System::new(path.clone(), self.data.clone());
            if scope.is_some_and(|id| id != system.id) || disabled(&path) {
                continue;
            }
            if include(&system) {
                folders.push(Folder {
                    name: system.name.clone(),
                    path,
                    system: Arc::new(system),
                    metadata: Metadata::empty(true),
                    linked_game: None,
                });
            }
        }
        if let Some(id) = scope
            && folders.is_empty()
        {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("system not found: {id}"),
            ));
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
        #[cfg(feature = "sqlite-catalog")]
        let mut scan = if let Some(store) = &self.working {
            store.begin_scan(system, relative)?
        } else {
            None
        };
        let flatten = folder.path == system.root && system.root.join("flatten.txt").is_file();
        let filter = Filter::new(system, extensions);
        let mut pending = vec![folder.path.clone()];
        let mut folders = Vec::new();
        let mut games = Vec::new();
        let mut siblings = Vec::new();
        while let Some(dir) = pending.pop() {
            #[cfg(feature = "sqlite-catalog")]
            if let Some(scan) = &mut scan {
                scan.listed(dir.strip_prefix(&system.root).unwrap());
                if dir == system.root {
                    scan.set_flatten(flatten);
                }
            }
            for item in fs::read_dir(dir)? {
                let item = item?;
                if !visible(Path::new(&item.file_name())) {
                    continue;
                }
                let kind = item.file_type()?;
                let path = item.path();
                let game = kind.is_file() && filter.accepts(&path);
                let relative = path.strip_prefix(&system.root).unwrap();
                #[cfg(feature = "sqlite-catalog")]
                if let Some(scan) = &mut scan {
                    if kind.is_dir() {
                        scan.folder(relative);
                    } else if kind.is_file() {
                        // A browser filter isn't a change to the system's inventory.
                        scan.file(relative, game || filter.registered(&path));
                    }
                }
                if !kind.is_dir() && !game {
                    continue;
                }
                let metadata = list
                    .get(relative, kind.is_dir())
                    .cloned()
                    .unwrap_or_else(|| Metadata::empty(kind.is_dir()));
                if metadata.flag("hidden") {
                    continue;
                }
                if kind.is_file() {
                    siblings.push(Game::with_metadata(path, system.clone(), metadata));
                } else if disabled(&path) {
                    #[cfg(feature = "sqlite-catalog")]
                    if let Some(scan) = &mut scan {
                        scan.exclude(relative);
                    }
                } else if flatten {
                    pending.push(path);
                } else {
                    let mut child = Folder::with_metadata(path, system.clone(), metadata);
                    child.linked_game = folder_link(&child, &list, &filter).map(Box::new);
                    folders.push(child);
                }
            }
            playlists::group(&mut siblings, |_playlist, _disc| {
                #[cfg(feature = "sqlite-catalog")]
                if let Some(scan) = &mut scan {
                    scan.disc(_playlist.path.strip_prefix(&system.root).unwrap(), _disc);
                }
            });
            games.append(&mut siblings);
        }
        #[cfg(feature = "sqlite-catalog")]
        if let Some(store) = &self.working
            && let Some(scan) = scan
        {
            store.observe(self, system, scan)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_scope_matches_discovered_ids_and_distinguishes_empty_from_missing() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("ROMs");
        let catalog = Catalog::new(root.clone(), ListingOptions::default());
        let mut games = catalog.metadata_games(&["gb"], Some("gb"));
        for dir in ["GB/Set", "Pocket", ".hidden", "disabled"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(root.join("disabled/noload.txt"), []).unwrap();
        fs::write(root.join("GB/Set/First.gb"), []).unwrap();
        fs::write(root.join("Pocket/Other.gb"), []).unwrap();
        let unrelated = catalog.data_dir().join("gamelists/broken");
        fs::create_dir_all(&unrelated).unwrap();
        fs::write(unrelated.join("gamelist.xml"), "<bad>").unwrap();
        fs::create_dir(root.join("broken")).unwrap();
        fs::write(root.join("broken/Game.gb"), []).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("GB"), root.join("alias")).unwrap();

        assert_eq!(
            games.next().unwrap().unwrap().path,
            root.join("GB/Set/First.gb")
        );
        assert!(games.next().is_none());
        let mut all = catalog.metadata_games(&["gb"], None);
        assert_eq!(
            all.next().unwrap().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(all.next().unwrap().unwrap().system.id, "gb");
        assert!(
            catalog
                .metadata_games(&["nes"], Some("Pocket"))
                .next()
                .is_none()
        );
        for id in [
            "GB",
            "pocket",
            "GB/Set",
            "../ROMs/Pocket",
            ".hidden",
            "disabled",
            "alias",
        ] {
            let mut games = catalog.metadata_games(&["gb"], Some(id));
            assert_eq!(
                games.next().unwrap().unwrap_err().kind(),
                io::ErrorKind::NotFound,
                "{id}"
            );
            assert!(games.next().is_none());
        }
    }

    #[test]
    fn metadata_walk_uses_folder_visibility_flattening_and_deferred_system_reads() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("ROMs");
        let catalog = Catalog::new(root.clone(), ListingOptions::default());
        for file in [
            "gb/flatten.txt",
            "gb/A/Z.gb",
            "gb/B.gb",
            "gb/C.gb",
            "gb/Skip/noload.txt",
            "gb/Skip/D.gb",
            "snes/E.sfc",
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, []).unwrap();
        }
        let xml = catalog.data_dir().join("gamelists/gb");
        fs::create_dir_all(&xml).unwrap();
        fs::write(
            xml.join("gamelist.xml"),
            "<gameList><game><path>./C.gb</path><hidden>true</hidden></game></gameList>",
        )
        .unwrap();
        let mut games = catalog.metadata_games(&["*"], None);
        assert_eq!(games.next().unwrap().unwrap().name, "B");
        assert_eq!(games.next().unwrap().unwrap().path, root.join("gb/A/Z.gb"));
        fs::write(root.join("snes/F.sfc"), []).unwrap();
        assert_eq!(games.next().unwrap().unwrap().name, "E");
        assert_eq!(games.next().unwrap().unwrap().name, "F");
        assert!(games.next().is_none());
    }
}
