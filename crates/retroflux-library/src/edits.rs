//! ES-DE 0b2897d, FileData::setPlayMetadata and GamelistFileParser::updateGamelist.
//! Mutations target the physical game, never its display title or collection.

use super::*;
use chrono::{DateTime, Local};
use metadata::Edit;
use std::io::{BufWriter, Write};
use std::time::Duration;
use tempfile::NamedTempFile;

// Per-catalog test hooks let a child process stop at a precise file boundary
// without races, timers, or replacing any of the filesystem operations.
#[cfg(test)]
pub(super) enum SavePoint<'a> {
    Written(&'a Path),
    Verified(&'a Path),
    Replaced,
}

pub(super) const TIMESTAMP: &str = "%Y%m%dT%H%M%S";

/// A single operation on the current on-disk game, not a replacement snapshot.
#[derive(Clone, Copy)]
pub enum Change {
    Favorite(bool),
    Started(SystemTime),
    Finished(SystemTime, Duration),
}

/// All snapshots affected by a successful change. Playing a nested game
/// updates its immediate physical parent as well as the game.
pub struct Committed {
    pub game: Game,
    pub parent: Option<Folder>,
}

// Check the exact byte stream as it crosses each buffered I/O boundary.
// Parsing and comparing only the edited fields can't detect damage elsewhere
// that still leaves a valid document.
struct Checked<T> {
    inner: T,
    hash: blake3::Hasher,
}

impl<T> Checked<T> {
    fn new(inner: T) -> Self {
        Self {
            inner,
            hash: blake3::Hasher::new(),
        }
    }
}

impl<T: Write> Write for Checked<T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(bytes)?;
        self.hash.update(&bytes[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<T: Read> Read for Checked<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }
}

impl Catalog {
    /// Return the committed game snapshot. Existing snapshots remain immutable.
    pub fn set_favorite(&self, game: &Game, favorite: bool) -> io::Result<Game> {
        Ok(self.commit(game, Change::Favorite(favorite))?.game)
    }

    /// Count a successful launch, independent of how long the game runs.
    pub fn record_play(&self, game: &Game, when: SystemTime) -> io::Result<Game> {
        Ok(self.commit(game, Change::Started(when))?.game)
    }

    /// Update the end time and accumulate whole seconds without counting another launch.
    pub fn finish_play(
        &self,
        game: &Game,
        when: SystemTime,
        elapsed: Duration,
    ) -> io::Result<Game> {
        Ok(self.commit(game, Change::Finished(when, elapsed))?.game)
    }

    /// Commit a change and return both snapshots for consumers caching folder listings.
    pub fn commit(&self, game: &Game, change: Change) -> io::Result<Committed> {
        let _writer = self.writer.lock().unwrap();
        let system = &game.system;
        let relative = self.check_game(game)?;
        let mut edits = change.edits(relative)?;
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
        let (temp, changes) = self.stage(&path, existing.as_ref(), &system.root, &mut edits)?;
        let updated = changes.get(relative, false).cloned().unwrap_or_default();
        let parent = edits.iter().find(|edit| edit.folder).map(|edit| {
            let metadata = changes
                .get(edit.path, true)
                .expect("verified folder timestamp");
            Folder::with_metadata(
                system.root.join(edit.path),
                system.clone(),
                metadata.clone(),
            )
        });
        #[cfg(test)]
        (self.on_save)(SavePoint::Verified(temp.path()));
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
            persist_new(temp, &path)?;
        }
        #[cfg(test)]
        (self.on_save)(SavePoint::Replaced);
        // Rename is the commit point. Even a size/mtime match can't prove
        // that the other records in a cached index came from this file.
        if cache
            .as_ref()
            .is_some_and(|entry| entry.root == system.root)
        {
            *cache = None;
        }
        drop(cache);
        sync_directory(&dir);
        Ok(Committed {
            game: Game::with_metadata(game.path.clone(), system.clone(), updated),
            parent,
        })
    }

    fn stage(
        &self,
        path: &Path,
        existing: Option<&fs::Metadata>,
        root: &Path,
        edits: &mut [Edit<'_>],
    ) -> io::Result<(NamedTempFile, Gamelist)> {
        let source = existing
            .filter(|m| m.len() > 0)
            .map(|_| fs::File::open(path))
            .transpose()?;
        let temp = NamedTempFile::new_in(path.parent().expect("gamelist directory"))?;
        let mut written = Checked::new(temp.as_file());
        {
            let mut out = BufWriter::new(&mut written);
            metadata::rewrite(source, &mut out, root, edits)?;
            out.flush()?;
        }
        #[cfg(test)]
        (self.on_save)(SavePoint::Written(temp.path()));
        if let Some(meta) = existing {
            temp.as_file().set_permissions(meta.permissions())?;
        }
        temp.as_file().sync_all()?;
        let mut readback = Checked::new(fs::File::open(temp.path())?);
        let changes = Gamelist::verify(&mut readback, root, edits)?;
        if written.hash.finalize() != readback.hash.finalize() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "staged gamelist changed",
            ));
        }
        Ok((temp, changes))
    }

    fn check_game<'a>(&self, game: &'a Game) -> io::Result<&'a Path> {
        let system = &game.system;
        let relative = game
            .path
            .strip_prefix(&system.root)
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        // Public game values can be constructed by callers. Derive the destination
        // from the validated physical directory, not an arbitrary system ID.
        if system.root.parent() != Some(&self.root)
            || System::new(system.root.clone(), self.data.clone()) != **system
            || system.root.file_name().and_then(|s| s.to_str()).is_none()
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
        // Registered system IDs are case-insensitive, but the ROM filesystem
        // may contain distinct gb/ and GB/ trees. Neither owns the shared XML.
        if systems::lookup(&system.id).is_some() {
            let mut found = false;
            for entry in fs::read_dir(&self.root)? {
                let entry = entry?;
                if entry.file_name().eq_ignore_ascii_case(&system.id) && entry.file_type()?.is_dir()
                {
                    if found {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "ambiguous system directory",
                        ));
                    }
                    found = true;
                }
            }
        }
        Ok(relative)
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
        if ancestor != dir {
            fs::create_dir_all(&dir)?;
            for parent in dir.ancestors().skip(1) {
                sync_directory(parent);
                if parent == ancestor || parent.as_os_str().is_empty() {
                    break;
                }
            }
        }
        for component in ["gamelists", id] {
            dir.push(component);
            match fs::create_dir(&dir) {
                Ok(()) => sync_directory(dir.parent().unwrap()),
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

// The rename has already committed by the time we sync its directory. An
// error here is a durability warning, never a reason to retry an increment.
fn sync_directory(dir: &Path) {
    #[cfg(unix)]
    {
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        };
        if let Err(error) = fs::File::open(dir).and_then(|file| file.sync_all()) {
            let _ = writeln!(
                io::stderr(),
                "Retroflux: library directory sync failed; changes may not survive power loss: {error}"
            );
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

impl Change {
    fn edits(self, path: &Path) -> io::Result<Vec<Edit<'_>>> {
        let mut game = Edit {
            path,
            folder: false,
            fields: Vec::new(),
            increment: None,
        };
        let (when, counter, increment) = match self {
            Self::Favorite(value) => {
                game.fields.push(("favorite", value.to_string()));
                return Ok(vec![game]);
            }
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
        if increment > 0 {
            game.increment = Some((counter, increment));
        }
        game.fields.push(("lastplayed", timestamp.clone()));
        let mut edits = vec![game];
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            edits.push(Edit {
                path: parent,
                folder: true,
                fields: vec![("lastplayed", timestamp)],
                increment: None,
            });
        }
        Ok(edits)
    }
}
/// Create a list without replacing one that appeared meanwhile.
fn persist_new(temp: NamedTempFile, path: &Path) -> io::Result<()> {
    let Err(failed) = temp.persist_noclobber(path) else {
        return Ok(());
    };
    // Shared storage on some Android versions has neither an exclusive rename
    // nor hard links: AOSP android14-release, MediaProvider FuseDaemon.cpp.
    // Checking first leaves the same small race as updating an existing list.
    if cfg!(target_os = "android") && matches!(path.try_exists(), Ok(false)) {
        failed.file.persist(path)?;
        return Ok(());
    }
    Err(failed.error)
}
