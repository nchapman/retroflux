//! Readable names for one game's saves, so a player can find, copy and back
//! them up. Bookkeeping stays in a separate private folder.
//!
//! ```text
//! Saves/gb/Homebrew/Moon Garden.srm
//! States/gb/retroflux_gb/Homebrew/Moon Garden.state1
//! ```

use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::{Component, Path, PathBuf};

use blake3::{Hash, Hasher};

use crate::{SaveFile, StateSlots, SubsystemIdentity, storage};

/// Longest suffix added to a game's name, and the usual file name limit.
const LONGEST_SUFFIX: usize = ".state.auto.lock".len();
const NAME_LIMIT: usize = 255;

/// The bytes a game was loaded from, independent of its path and archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentId(Hash);

impl ContentId {
    /// Stream the content once. No content is distinct from an empty game.
    pub fn new(content: Option<impl Read>) -> io::Result<Self> {
        let mut id = Hasher::new();
        id.update(&[u8::from(content.is_some())]);
        if let Some(reader) = content {
            id.update_reader(reader)?;
        }
        Ok(Self(id.finalize()))
    }

    pub(crate) fn as_bytes(&self) -> &[u8; blake3::OUT_LEN] {
        self.0.as_bytes()
    }
}

impl From<SubsystemIdentity> for ContentId {
    fn from(identity: SubsystemIdentity) -> Self {
        Self(identity.content_id().into())
    }
}

/// The folders shared by every game in one library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveFolders {
    /// Battery RAM and clocks, grouped by system.
    pub saves: PathBuf,
    /// Save states, grouped by system and then emulator.
    pub states: PathBuf,
    /// Locks, ownership records and settings. Nothing a player needs to copy.
    pub private: PathBuf,
}

impl SaveFolders {
    pub fn within(root: &Path) -> Self {
        Self {
            saves: root.join("Saves"),
            states: root.join("States"),
            private: root.join(".retroflux"),
        }
    }

    pub fn settings(&self) -> PathBuf {
        self.private.join("settings")
    }

    /// Name one game's files. `name` is its path within the system folder
    /// without an extension. A headless run may not know the system.
    pub fn game(&self, system: Option<&str>, name: &Path, emulator: &str) -> io::Result<GameFiles> {
        let invalid = |what: &str| {
            io::Error::new(
                ErrorKind::InvalidInput,
                format!("{} {what}", name.display()),
            )
        };
        let plain = |path: &Path| {
            path.components()
                .all(|part| matches!(part, Component::Normal(_)))
        };
        let single = |part: &str| plain(Path::new(part)) && Path::new(part).iter().count() == 1;
        let Some(file) = name.file_name().filter(|_| plain(name)) else {
            return Err(invalid("can't be used to name save files"));
        };
        if !system.is_none_or(single) || !single(emulator) {
            return Err(invalid("has an invalid system or emulator name"));
        }
        if file.len() + LONGEST_SUFFIX > NAME_LIMIT {
            return Err(invalid("is too long a name for its save files"));
        }
        let system = Path::new(system.unwrap_or_default());
        Ok(GameFiles {
            save: self.saves.join(system).join(name),
            save_record: self.private.join("saves").join(system).join(name),
            states: self.states.join(system),
            state_records: self.private.join("states").join(system),
            name: name.to_owned(),
            emulator: emulator.to_owned(),
        })
    }
}

/// Where one game's saves go with one emulator.
#[derive(Clone, Debug)]
pub struct GameFiles {
    save: PathBuf,
    save_record: PathBuf,
    states: PathBuf,
    state_records: PathBuf,
    name: PathBuf,
    emulator: String,
}

impl GameFiles {
    pub fn ram(&self, size: usize) -> io::Result<SaveFile> {
        self.battery("srm", size)
    }

    /// Find the battery save without locking it.
    pub fn ram_path(&self) -> PathBuf {
        with_suffix(&self.save, "srm")
    }

    pub fn rtc(&self, size: usize) -> io::Result<SaveFile> {
        self.battery("rtc", size)
    }

    fn battery(&self, extension: &str, size: usize) -> io::Result<SaveFile> {
        SaveFile::open(
            with_suffix(&self.save, extension),
            &with_suffix(&self.save_record, extension),
            size,
        )
    }

    pub fn states(&self, core: &str, version: &str, content: ContentId) -> io::Result<StateSlots> {
        let name = Path::new(&self.emulator).join(&self.name);
        StateSlots::open(
            self.states.join(&name),
            self.state_records.join(name),
            core,
            version,
            content,
        )
    }

    /// Two games can share a name, such as `Tetris.gb` and `Tetris.zip`.
    /// Remember which one these files belong to and return `None` if they
    /// belong to another. Files without a record, such as saves copied from
    /// elsewhere, go to the first game that asks. `adopt` takes them anyway.
    ///
    /// Fails while another session is using this name.
    pub fn claim(&self, content: ContentId, adopt: bool) -> io::Result<Option<Claim>> {
        let record = with_suffix(&self.save_record, "game");
        fs::create_dir_all(record.parent().expect("record has a directory"))?;
        // Lock before reading: a running game may not have saved anything yet.
        let lock = storage::lock_with(&record, &self.save)?;
        // A damaged record still shows that the files belong to some game.
        let owner = match fs::read(&record) {
            Ok(bytes) => Some(Hash::from_hex(bytes.trim_ascii()).ok()),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let recorded = owner == Some(Some(content.0));
        if owner.is_some() && !recorded && !adopt && self.exist()? {
            return Ok(None);
        }
        Ok(Some(Claim {
            _lock: lock,
            record,
            content,
            recorded,
        }))
    }

    /// Whether any emulator has saved something under this name.
    fn exist(&self) -> io::Result<bool> {
        for extension in ["srm", "srm.prev", "rtc", "rtc.prev"] {
            if with_suffix(&self.save, extension).try_exists()? {
                return Ok(true);
            }
        }
        let emulators = match fs::read_dir(&self.states) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            other => other?,
        };
        for emulator in emulators {
            let stem = emulator?.path().join(&self.name);
            for slot in (0..=9).chain([StateSlots::RESUME]) {
                match with_suffix(&stem, &StateSlots::extension(slot)).symlink_metadata() {
                    Ok(_) => return Ok(true),
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::NotFound | ErrorKind::NotADirectory
                        ) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(false)
    }
}

/// Exclusive use of one name's files. Hold it until the last save is written.
#[derive(Debug)]
pub struct Claim {
    _lock: storage::Lock,
    record: PathBuf,
    content: ContentId,
    recorded: bool,
}

impl Claim {
    /// Record this game as the owner, once its saves are known to work and
    /// before writing any. Dropping the claim instead changes nothing.
    pub fn commit(&mut self) -> io::Result<()> {
        if !self.recorded {
            let id = self.content.0.to_hex();
            storage::publish(&self.record, &[id.as_bytes()], || Ok(()))?;
            self.recorded = true;
        }
        Ok(())
    }
}

/// Unlike `with_extension`, keep names such as `Game v1.1` whole.
pub(crate) fn with_suffix(stem: &Path, extension: &str) -> PathBuf {
    let mut path = stem.as_os_str().to_owned();
    path.push(".");
    path.push(extension);
    path.into()
}

#[cfg(test)]
mod tests;
