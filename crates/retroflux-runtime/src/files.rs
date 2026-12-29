//! Readable names for one game's saves, so a player can find, copy and back
//! them up. Bookkeeping stays in a separate private folder.
//!
//! ```text
//! Saves/gb/Homebrew/Moon Garden.srm
//! States/gb/retroflux_gb/Homebrew/Moon Garden.rtc
//! States/gb/retroflux_gb/Homebrew/Moon Garden.state1
//! ```

use std::fs;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

use blake3::{Hash, Hasher};

use crate::{SaveFile, ShorterSaves, StateSlots, SubsystemIdentity, storage};

/// Longest suffix added to a game's name, and the usual file name limit.
const LONGEST_SUFFIX: usize = ".state.auto.lock".len();
const NAME_LIMIT: usize = 255;

/// Reading a whole disc from an SD card takes up to a minute. Sample anything
/// larger than this, which no cartridge up to the GBA's exceeds.
const WHOLE: u64 = 32 * 1024 * 1024;
const SAMPLES: u64 = 64;
/// Enough for the first to include a disc's volume name and dates, which start
/// 16 sectors in.
const SAMPLE: u64 = 64 * 1024;

/// The bytes a game was loaded from, independent of its path and archive.
/// This tells apart games that share a name. It doesn't prove that every byte
/// of a large image is the same, unlike a recording's content ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentId(Hash);

impl ContentId {
    /// Read small content once, and samples of a disc along with its size. No
    /// content is distinct from an empty game.
    pub fn new(content: Option<impl Read + Seek>) -> io::Result<Self> {
        let mut id = Hasher::new();
        let Some(mut content) = content else {
            return Ok(Self(id.update(&[0]).finalize()));
        };
        let size = content.seek(SeekFrom::End(0))?;
        if size <= WHOLE {
            content.rewind()?;
            id.update(&[1]).update_reader(content)?;
            return Ok(Self(id.finalize()));
        }
        id.update(&[3]).update(&size.to_le_bytes());
        // Evenly spaced, from the header to the very end.
        let last = size - SAMPLE;
        let mut sample = vec![0; SAMPLE as usize];
        for index in 0..SAMPLES {
            let start = match index {
                index if index == SAMPLES - 1 => last,
                index => last / (SAMPLES - 1) * index,
            };
            content.seek(SeekFrom::Start(start))?;
            content.read_exact(&mut sample)?;
            id.update(&sample);
        }
        Ok(Self(id.finalize()))
    }

    /// A playlist or disc sheet. These are short texts that players edit, for
    /// example to add a disc or fix a file name, without it being another game.
    /// Two of them with one name are taken to be the same game.
    pub fn sheet() -> Self {
        Self(blake3::hash(&[2]))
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
    /// Battery RAM and files that cores write, grouped by system.
    pub saves: PathBuf,
    /// Save states and clocks, grouped by system and then emulator.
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

    /// Prove that this storage can hold saves, the same way a game writes them:
    /// creating a file isn't enough, since locking or replacing can still fail.
    pub fn check(&self) -> io::Result<()> {
        fs::create_dir_all(&self.saves)?;
        fs::create_dir_all(&self.private)?;
        let path = self.saves.join(".retroflux-check");
        let _lock = storage::lock_with(&self.private.join("check"), &path)?;
        let result = (0..2).try_for_each(|attempt| {
            storage::publish(&path, &[&[attempt]], || Ok(()))?;
            if fs::read(&path)? != [attempt] {
                return Err(io::Error::other("saved data reads back differently"));
            }
            Ok(())
        });
        match fs::remove_file(&path) {
            Err(error) if error.kind() != ErrorKind::NotFound => result.and(Err(error)),
            _ => result,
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
        let state = Path::new(emulator).join(name);
        Ok(GameFiles {
            save: self.saves.join(system).join(name),
            save_record: self.private.join("saves").join(system).join(name),
            state: self.states.join(system).join(&state),
            state_record: self.private.join("states").join(system).join(state),
            states: self.states.join(system),
            name: name.to_owned(),
        })
    }
}

/// Where one game's saves go with one emulator.
#[derive(Clone, Debug)]
pub struct GameFiles {
    save: PathBuf,
    save_record: PathBuf,
    state: PathBuf,
    state_record: PathBuf,
    /// Every emulator's states for the system, to find others for this game.
    states: PathBuf,
    name: PathBuf,
}

impl GameFiles {
    pub fn ram(&self, size: usize) -> io::Result<SaveFile> {
        self.ram_accepting(size, None)
    }

    /// Some cores also continue saves shorter than the region they offer.
    pub fn ram_accepting(
        &self,
        size: usize,
        shorter: Option<ShorterSaves>,
    ) -> io::Result<SaveFile> {
        let record = with_suffix(&self.save_record, "srm");
        SaveFile::open(self.ram_path(), &record, size, shorter)
    }

    /// Find the battery save without locking it.
    pub fn ram_path(&self) -> PathBuf {
        with_suffix(&self.save, "srm")
    }

    /// Where a core keeps files of its own, such as memory cards. Many name
    /// them after the game, so games in different folders need separate ones.
    pub fn core_folder(&self) -> &Path {
        self.save.parent().expect("save has a directory")
    }

    /// Battery RAM has a common raw format, but each emulator stores its clock
    /// differently. Keep clocks apart so that switching can't mix them up.
    pub fn rtc(&self, size: usize) -> io::Result<SaveFile> {
        let record = with_suffix(&self.state_record, "rtc");
        SaveFile::open(with_suffix(&self.state, "rtc"), &record, size, None)
    }

    pub fn states(&self, core: &str, content: ContentId) -> io::Result<StateSlots> {
        StateSlots::open(self.state.clone(), self.state_record.clone(), core, content)
    }

    /// Identify the battery files on disk, including any the core wrote itself.
    /// A resume state only continues the progress it was saved with: file times
    /// can't show that, since copying a save usually keeps its old time.
    pub fn battery_id(&self) -> io::Result<BatteryId> {
        let mut id = Hasher::new();
        for path in [
            self.ram_path(),
            with_suffix(&self.save, "rtc"),
            with_suffix(&self.state, "rtc"),
        ] {
            match fs::File::open(path) {
                Ok(file) => {
                    let mut content = Hasher::new();
                    content.update_reader(file)?;
                    id.update(&[1]).update(content.finalize().as_bytes());
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    id.update(&[0]);
                }
                Err(error) => return Err(error),
            }
        }
        Ok(BatteryId(id.finalize()))
    }

    /// The disc to insert at the next launch, if it isn't the first.
    pub fn disc(&self) -> Option<Disc> {
        let text = fs::read_to_string(with_suffix(&self.state_record, "disc")).ok()?;
        let (index, path) = text.split_once('\n')?;
        Some(Disc {
            index: index.parse().ok()?,
            path: path.to_owned(),
        })
    }

    pub fn save_disc(&self, disc: &Disc) -> io::Result<()> {
        let record = with_suffix(&self.state_record, "disc");
        fs::create_dir_all(record.parent().expect("record has a directory"))?;
        let text = format!("{}\n{}", disc.index, disc.path);
        storage::publish(&record, &[text.as_bytes()], || Ok(()))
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
        for extension in ["srm", "srm.prev"] {
            if with_suffix(&self.save, extension).try_exists()? {
                return Ok(true);
            }
        }
        let extensions: Vec<_> = (0..=9)
            .chain([StateSlots::RESUME])
            .map(StateSlots::extension)
            .chain(["state.auto.prev", "rtc", "rtc.prev"].map(String::from))
            .collect();
        let emulators = match fs::read_dir(&self.states) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            other => other?,
        };
        for emulator in emulators {
            let stem = emulator?.path().join(&self.name);
            for extension in &extensions {
                match with_suffix(&stem, extension).symlink_metadata() {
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

/// The battery files that a resume state was saved with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryId(Hash);

impl BatteryId {
    pub(crate) fn as_bytes(&self) -> &[u8; blake3::OUT_LEN] {
        self.0.as_bytes()
    }
}

/// An inserted disc. The core's path for it, if known, shows whether the
/// index still means the same disc after the playlist changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disc {
    pub index: u32,
    pub path: String,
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
