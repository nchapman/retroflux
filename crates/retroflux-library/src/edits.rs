//! ES-DE 0b2897d, FileData::setPlayMetadata and GamelistFileParser::updateGamelist.
//! Mutations target the physical game, never its display title or collection.

use super::*;
use chrono::{DateTime, Local};
use std::io::{BufWriter, Write};
use std::time::Duration;
use tempfile::NamedTempFile;

pub(super) const TIMESTAMP: &str = "%Y%m%dT%H%M%S";

enum Change {
    Favorite(bool),
    Started(SystemTime),
    Finished(SystemTime, Duration),
}

impl Catalog {
    /// Return the committed game snapshot. Existing snapshots remain immutable.
    pub fn set_favorite(&self, game: &Game, favorite: bool) -> io::Result<Game> {
        self.change(game, Change::Favorite(favorite))
    }

    /// Count a successful launch, independent of how long the game runs.
    pub fn record_play(&self, game: &Game, when: SystemTime) -> io::Result<Game> {
        self.change(game, Change::Started(when))
    }

    /// Update the end time and accumulate whole seconds without counting another launch.
    pub fn finish_play(
        &self,
        game: &Game,
        when: SystemTime,
        elapsed: Duration,
    ) -> io::Result<Game> {
        self.change(game, Change::Finished(when, elapsed))
    }

    fn change(&self, game: &Game, change: Change) -> io::Result<Game> {
        let _writer = self.writer.lock().unwrap();
        let system = &game.system;
        let relative = game
            .path
            .strip_prefix(&system.root)
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        // Public game values can be constructed by callers. Derive the destination
        // from the validated physical directory, not an arbitrary system ID.
        if system.root.parent() != Some(&self.root)
            || System::new(system.root.clone(), self.data.clone()) != **system
            || !visible(Path::new(&system.id))
            || !visible(relative)
            || !relative.iter().all(|part| {
                part.to_str().is_some_and(|s| {
                    !s.contains([':', '\\', '\r', '\n']) && !s.chars().any(char::is_control)
                })
            })
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if !directory(&system.root)? || regular(&system.root, relative)?.is_none() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let dir = self.writable_directory(&system.id)?;
        let path = dir.join("gamelist.xml");
        let existing = match path.symlink_metadata() {
            Ok(meta) if !meta.is_file() || meta.permissions().readonly() => {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(meta) => Some(meta),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let current = if matches!(change, Change::Favorite(_)) {
            None
        } else {
            Some(self.gamelist(system)?)
        };
        let fields = change.fields(current.as_ref().and_then(|list| list.get(relative, false)))?;
        drop(current);
        let updates: Vec<_> = fields
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        let mut edits = vec![(relative, false, updates.as_slice())];
        if let Some(parent) = relative.parent().filter(|p| !p.as_os_str().is_empty())
            && updates[0].0 == "lastplayed"
        {
            edits.push((parent, true, &updates[..1]));
        }
        let source = existing
            .as_ref()
            .filter(|m| m.len() > 0)
            .map(|_| fs::File::open(&path))
            .transpose()?;
        let mut temp = NamedTempFile::new_in(&dir)?;
        {
            let mut out = BufWriter::new(&mut temp);
            metadata::rewrite(source, &mut out, &system.root, &edits)?;
            out.flush()?;
        }
        // Never replace a readable library with a document we cannot reopen.
        let changes = Gamelist::verify(temp.path(), &system.root, &edits)?;
        let updated = changes.get(relative, false).cloned().unwrap_or_default();
        if let Some(meta) = &existing {
            temp.as_file().set_permissions(meta.permissions())?;
        }
        temp.as_file().sync_all()?;
        let info = temp.as_file().metadata()?;
        let mut cache = self.cache.lock().unwrap();
        if let Some(meta) = &existing {
            let latest = path.symlink_metadata()?;
            if !latest.is_file()
                || latest.len() != meta.len()
                || latest.modified().ok() != meta.modified().ok()
            {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "library changed while saving",
                ));
            }
            temp.persist(path)?;
        } else {
            temp.persist_noclobber(path)?;
        }
        // Only patch a matching, exclusively owned index. A reader holding an
        // older snapshot may finish normally; the next read builds a fresh one.
        if let Some(entry) = cache.as_mut().filter(|entry| entry.root == system.root) {
            if let Ok(modified) = info.modified()
                && existing.as_ref().is_some_and(|old| {
                    old.modified().ok() == Some(entry.modified) && old.len() == entry.len
                })
                && let Some(index) = Arc::get_mut(&mut entry.list)
            {
                index.apply(changes, relative);
                entry.modified = modified;
                entry.len = info.len();
            } else {
                *cache = None;
            }
        }
        Ok(Game::with_metadata(
            game.path.clone(),
            system.clone(),
            updated,
        ))
    }

    fn writable_directory(&self, id: &str) -> io::Result<PathBuf> {
        let library = self.root.canonicalize()?;
        let mut dir = self.data.clone();
        let mut ancestor = dir.as_path();
        while !ancestor.as_os_str().is_empty() && !ancestor.try_exists()? {
            ancestor = ancestor.parent().ok_or(io::ErrorKind::InvalidInput)?;
        }
        let ancestor = if ancestor.as_os_str().is_empty() {
            Path::new(".")
        } else {
            ancestor
        };
        if ancestor.canonicalize()?.starts_with(&library) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        fs::create_dir_all(&dir)?;
        for component in ["gamelists", id] {
            dir.push(component);
            match fs::create_dir(&dir) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && directory(&dir)? => (),
                Err(e) => return Err(e),
            }
        }
        if dir.canonicalize()?.starts_with(library) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(dir)
    }
}

impl Change {
    fn fields(&self, current: Option<&Metadata>) -> io::Result<Vec<(&'static str, String)>> {
        let (when, counter, increment) = match *self {
            Self::Favorite(value) => return Ok(vec![("favorite", value.to_string())]),
            Self::Started(when) => (when, "playcount", 1),
            Self::Finished(when, elapsed) => (when, "playtime", elapsed.as_secs()),
        };
        // SystemTime may represent dates outside the four-digit ES-DE range
        // (and outside chrono's supported years).
        if !when
            .duration_since(SystemTime::UNIX_EPOCH)
            .is_ok_and(|d| d.as_secs() <= 253_402_300_799)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let timestamp = DateTime::<Local>::from(when).format(TIMESTAMP).to_string();
        if timestamp.len() != 15 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut fields = vec![("lastplayed", timestamp)];
        if increment > 0 {
            let value = current
                .and_then(|m| m.get(counter))
                .unwrap_or("0")
                .parse::<u64>()
                .ok()
                .and_then(|n| n.checked_add(increment))
                .ok_or(io::ErrorKind::InvalidData)?;
            fields.push((counter, value.to_string()));
        }
        Ok(fields)
    }
}
