//! The frontend searches the trusted library before the bundle, ranking
//! automatic candidates within each source. An explicit ID restricts the
//! search across sources. Layouts specify naming and authorization only.

use std::collections::BTreeMap;
use std::env::consts::DLL_SUFFIX;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use retroflux_library::Game;
use retroflux_runtime::SaveFolders;

use super::{Mapping, bundled_core, is_bundled_id, metadata};
use crate::AppResult;
use crate::environment::{Root, directory_exists};

/// Selection is pure with respect to native code: only the worker may open it.
#[derive(Debug)]
pub struct SelectedCore {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(crate) storage: Storage,
    #[cfg(feature = "playback")]
    pub(crate) format: Option<Format>,
}

/// What an automatically chosen core must be able to open.
#[cfg(feature = "playback")]
#[derive(Debug)]
pub(crate) struct Format {
    pub(crate) extension: String,
    /// The extension describes the content of a `.zst` file.
    pub(crate) compressed: bool,
}

impl SelectedCore {
    pub fn saves(&self) -> &Path {
        &self.storage.folders.saves
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Storage {
    pub(crate) folders: SaveFolders,
    /// Firmware, supplied by the player or by the core itself.
    pub(crate) system: PathBuf,
    /// Whether a core's path identifies its options. An update or a moved app
    /// changes the paths of its own cores, so they can't identify anything.
    pub(crate) by_path: bool,
}

impl Storage {
    fn library(root: &Root, by_path: bool) -> AppResult<Self> {
        let folders = SaveFolders {
            saves: root.child("Saves")?,
            states: root.child("States")?,
            ..SaveFolders::within(root.path())
        };
        let system = root.child("BIOS")?;
        let storage = Self {
            folders,
            system,
            by_path,
        };
        storage.check()?;
        Ok(storage)
    }

    /// Never follow a link out of the library, even one added after startup.
    fn check(&self) -> AppResult<()> {
        let folders = &self.folders;
        for path in [
            &folders.saves,
            &folders.states,
            &folders.private,
            &self.system,
        ] {
            directory_exists(path)?;
        }
        Ok(())
    }

    fn managed(root: &Path) -> Self {
        Self {
            folders: SaveFolders::within(root),
            system: root.join("Libretro/system"),
            by_path: false,
        }
    }
}

/// The installation's own cores, never a location that the player's library or
/// another app can write to. The variants differ only in file names.
#[derive(Clone, Debug)]
pub enum InstalledCores {
    /// Extracted by the Android package installer.
    Package(PathBuf),
    /// Shipped with a desktop build.
    Bundled(PathBuf),
}

#[derive(Clone)]
pub struct Resolver {
    sources: Vec<Source>,
    storage: Storage,
    preferences: Preferences,
    extra: Option<Mapping>,
}

#[derive(Clone)]
struct Source {
    directory: PathBuf,
    layout: Layout,
}

#[derive(Clone)]
enum Layout {
    // Only a trusted user library permits arbitrary configured identifiers.
    Library,
    Bundled,
    Package,
    BesideExecutable { roms: PathBuf },
}

#[derive(Clone, Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Preferences {
    systems: BTreeMap<String, String>,
    games: BTreeMap<PathBuf, String>,
}

impl Preferences {
    fn read(path: &Path) -> AppResult<Self> {
        match path.symlink_metadata() {
            Ok(meta) if meta.is_file() => (),
            Ok(_) => return Err("not a direct regular file".into()),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error.into()),
        }
        let text = fs::read_to_string(path)?;
        let preferences: Self = toml::from_str(&text)?;
        for key in preferences.games.keys() {
            let name = key.to_str().unwrap(); // TOML keys are UTF-8.
            if !key.is_relative()
                || !name.contains('/')
                || name.contains('\\')
                || name.split('/').any(|part| matches!(part, "" | "." | ".."))
            {
                return Err(format!(
                    "invalid [games] key {name:?}; use a ROM-relative path like gb/Homebrew/Game.gb"
                )
                .into());
            }
        }
        for id in preferences
            .systems
            .values()
            .chain(preferences.games.values())
        {
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            {
                return Err(format!(
                    "invalid emulator identifier {id:?}; use ASCII letters, digits, '_' or '-'"
                )
                .into());
            }
        }
        Ok(preferences)
    }

    fn game(&self, game: &Game) -> Option<&str> {
        game.system
            .root
            .parent()
            .and_then(|root| game.path.strip_prefix(root).ok())
            .and_then(|key| self.games.get(key))
            .map(String::as_str)
    }
}

impl Source {
    fn find(&self, id: &str, checked_extension: Option<&str>) -> Result<Option<PathBuf>, String> {
        if !matches!(self.layout, Layout::Library) && !is_bundled_id(id) {
            return Ok(None);
        }
        let name = match self.layout {
            Layout::Package => format!("lib{id}_libretro.so"),
            Layout::BesideExecutable { .. } => format!("{id}_libretro.so"),
            _ => format!("{id}_libretro{DLL_SUFFIX}"),
        };
        let path = self.directory.join(name);
        match path.symlink_metadata() {
            Ok(meta) if meta.is_file() => (),
            Ok(_) => return Err(format!("Not a regular file: {}", path.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
        if let Layout::BesideExecutable { roms } = &self.layout
            && path.starts_with(roms.canonicalize().map_err(|e| e.to_string())?)
        {
            return Err(format!(
                "Expected a regular core outside ROMs: {}",
                path.display()
            ));
        }
        // An archive can supply a matching inner extension. A sidecar cannot
        // rule it out just because the core doesn't accept the container.
        if matches!(self.layout, Layout::Library)
            && let Some(ext) = checked_extension
            && !matches!(ext, "zip" | "7z")
            && metadata::supports(&path, ext) == Some(false)
        {
            return Ok(None);
        }
        Ok(Some(path))
    }
}

// Retroflux policy. Unlike ES-DE 0b2897d (FileData.cpp::launchGame), we
// never resolve metadata labels to commands. Probe only these IDs in order.
fn defaults(system: &str) -> &'static [&'static str] {
    match system {
        "gb" | "gbc" => &["gambatte", "sameboy", "mgba"],
        "gba" => &["mgba", "gpsp", "vba_next"],
        "nes" | "famicom" | "fds" => &["nestopia", "fceumm", "mesen"],
        "snes" | "sfc" | "snesna" => &["snes9x", "bsnes", "snes9x2010"],
        "genesis" | "megadrive" | "megadrivejp" | "mastersystem" | "mark3" | "gamegear"
        | "segacd" | "megacd" | "megacdjp" => &["genesis_plus_gx", "picodrive"],
        "sega32x" | "sega32xjp" | "sega32xna" => &["picodrive"],
        "psx" => &["pcsx_rearmed", "mednafen_psx_sw", "swanstation"],
        "dreamcast" | "naomi" | "atomiswave" => &["flycast"],
        "pcengine" | "pcenginecd" | "tg16" | "tg-cd" => &["mednafen_pce_fast", "mednafen_pce"],
        "arcade" | "neogeo" | "fbneo" | "cps1" | "cps2" | "cps3" => &["fbneo"],
        "atari2600" => &["stella", "stella2014"],
        "n64" => &["mupen64plus_next", "parallel_n64"],
        "nds" => &["melonds", "desmume"],
        "psp" => &["ppsspp"],
        _ => &[],
    }
}

fn extension(game: &Game) -> String {
    retroflux_library::content_extension(&game.path)
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// The first matching installation for a manual choice. A saved choice
/// never falls through to another installation when firmware is missing.
pub struct Candidate {
    pub id: String,
    pub missing_firmware: Option<String>,
}

enum Probe<'a> {
    List(&'a mut Vec<Candidate>),
    Installed(&'a str),
    Saved(&'a str),
    Configured(&'a str),
    Automatic,
}

impl Resolver {
    /// The host authorizes the root and supplies the trusted installation's
    /// Cores directory beside the canonical executable.
    pub fn new(root: &Root, bundled: PathBuf) -> AppResult<Self> {
        let directory = root.child("Cores")?;
        directory_exists(&directory)?;
        let storage = Storage::library(root, true)?;
        let path = root.child("retroflux.toml")?;
        let preferences = Preferences::read(&path)
            .map_err(|error| format!("emulator preferences {}: {error}", path.display()))?;
        Ok(Self {
            sources: vec![
                Source {
                    directory,
                    layout: Layout::Library,
                },
                Source {
                    directory: bundled,
                    layout: Layout::Bundled,
                },
            ],
            storage,
            preferences,
            extra: None,
        })
    }

    /// Play a library that was chosen in the app. Choosing a folder of games
    /// doesn't authorize native code or preferences found inside it.
    pub(crate) fn installed(cores: &InstalledCores, root: &Root) -> AppResult<Self> {
        let storage = Storage::library(root, false)?;
        let (directory, layout) = match cores {
            InstalledCores::Package(path) => (path, Layout::Package),
            InstalledCores::Bundled(path) => (path, Layout::Bundled),
        };
        Ok(Self {
            sources: vec![Source {
                directory: directory.clone(),
                layout,
            }],
            storage,
            preferences: Preferences::default(),
            extra: None,
        })
    }

    /// Whether any source has a usable core with this ID. Never opens it.
    pub(crate) fn has(&self, id: &str) -> bool {
        self.sources
            .iter()
            .any(|source| matches!(source.find(id, None), Ok(Some(_))))
    }

    pub fn package(directory: &Path, saves: &Path) -> Self {
        Self::managed(directory.to_owned(), Layout::Package, saves, None)
    }

    pub fn beside_executable(
        executable: &Path,
        roms: &Path,
        saves: &Path,
        extra: Option<&Mapping>,
    ) -> Self {
        Self::managed(
            executable.with_file_name("Cores"),
            Layout::BesideExecutable {
                roms: roms.to_owned(),
            },
            saves,
            extra.cloned(),
        )
    }

    fn managed(directory: PathBuf, layout: Layout, saves: &Path, extra: Option<Mapping>) -> Self {
        Self {
            sources: vec![Source { directory, layout }],
            storage: Storage::managed(saves),
            preferences: Preferences::default(),
            extra,
        }
    }

    fn selections(&self) -> Result<retroflux_runtime::OptionFile, String> {
        directory_exists(&self.storage.folders.private)?;
        let settings = self.storage.folders.settings();
        directory_exists(&settings)?;
        retroflux_runtime::OptionFile::open_emulators(&settings).map_err(|e| e.to_string())
    }

    fn key(game: &Game, system: bool) -> String {
        if system {
            return format!("system:{}", game.system.id);
        }
        let relative = game
            .path
            .strip_prefix(&game.system.root)
            .unwrap_or(&game.path);
        let hash = blake3::hash(relative.as_os_str().as_encoded_bytes());
        format!("game:{}:{hash}", game.system.id)
    }

    pub fn choice(&self, game: &Game, system: bool) -> Result<Option<String>, String> {
        Ok(self
            .selections()?
            .values()
            .get(&Self::key(game, system))
            .cloned())
    }

    pub fn choose(&self, game: &Game, system: bool, id: Option<&str>) -> Result<(), String> {
        let file = self.selections()?;
        let key = Self::key(game, system);
        let mut values = file.values().clone();
        if let Some(id) = id {
            self.evaluate(game, Probe::Installed(id))?;
            values.insert(key, id.to_owned());
            fs::create_dir_all(self.storage.folders.settings()).map_err(|e| e.to_string())?;
        } else {
            values.remove(&key);
        }
        file.commit(&values).map_err(|e| e.to_string())
    }

    pub fn choices(&self, game: &Game) -> Result<Vec<String>, String> {
        Ok(self.candidates(game)?.into_iter().map(|c| c.id).collect())
    }

    pub fn candidates(&self, game: &Game) -> Result<Vec<Candidate>, String> {
        let mut choices = Vec::new();
        self.evaluate(game, Probe::List(&mut choices))?;
        Ok(choices)
    }

    pub fn resolve(&self, game: &Game) -> Result<SelectedCore, String> {
        self.storage.check().map_err(|e| e.to_string())?;
        let file = self.selections()?;
        let probe = if let Some(id) = file.values().get(&Self::key(game, false)) {
            Probe::Saved(id)
        } else if let Some(id) = self.preferences.game(game) {
            Probe::Configured(id)
        } else if let Some(id) = file.values().get(&Self::key(game, true)) {
            Probe::Saved(id)
        } else if let Some(id) = self.preferences.systems.get(&game.system.id) {
            Probe::Configured(id)
        } else {
            Probe::Automatic
        };
        self.evaluate(game, probe)?
            .ok_or_else(|| "No emulator selected".into())
    }

    // Only an automatic launch may pass over a known missing requirement.
    fn evaluate(&self, game: &Game, mut probe: Probe<'_>) -> Result<Option<SelectedCore>, String> {
        let system = &game.system.id;
        let extension = extension(game);
        let builtin = bundled_core(system, &extension);
        // Keep the old ID selectable only for the same PICO-8 PNGs.
        let legacy = (builtin == Some("retroflux_p8")).then_some("retroflux_pico");
        let automatic = builtin
            .into_iter()
            .chain(legacy)
            .chain(defaults(system).iter().copied());
        // A writable save can narrow the chooser's trusted IDs, never add one.
        let mut menu = automatic
            .clone()
            .chain(self.preferences.systems.get(system).map(String::as_str));
        let ids: Vec<_> = match probe {
            Probe::List(_) => menu.collect(),
            Probe::Installed(id) | Probe::Saved(id) => {
                menu.find(|&known| known == id).into_iter().collect()
            }
            Probe::Configured(id) => vec![id],
            Probe::Automatic => automatic.collect(),
        };
        // Only trusted mappings may intentionally use an unadvertised format.
        let checked_extension =
            (!matches!(probe, Probe::Configured(_))).then_some(extension.as_str());
        let selected = |path, name| {
            Some(SelectedCore {
                name,
                path,
                storage: self.storage.clone(),
                #[cfg(feature = "playback")]
                format: checked_extension.map(|ext| Format {
                    extension: ext.to_owned(),
                    compressed: retroflux_library::is_compressed(&game.path),
                }),
            })
        };
        let mut missing_firmware = None;
        for source in &self.sources {
            if !directory_exists(&source.directory)? {
                continue;
            }
            for &id in &ids {
                if let Probe::List(choices) = &probe
                    && choices.iter().any(|known| known.id == id)
                {
                    continue;
                }
                let Some(path) = source.find(id, checked_extension)? else {
                    continue;
                };
                if matches!(probe, Probe::Installed(_)) {
                    return Ok(None);
                }
                let missing = match source.layout {
                    Layout::Library => metadata::check_firmware(&path, &self.storage.system).err(),
                    _ => None,
                };
                if let Probe::List(choices) = &mut probe {
                    choices.push(Candidate {
                        id: id.to_owned(),
                        missing_firmware: missing,
                    });
                    continue;
                }
                if let Some(error) = missing {
                    if !matches!(probe, Probe::Automatic) {
                        return Err(error);
                    }
                    missing_firmware.get_or_insert(error);
                    continue;
                }
                return Ok(selected(path, id.to_owned()));
            }
        }
        match probe {
            Probe::List(_) => return Ok(None),
            Probe::Installed(id) => {
                return Err(format!("Not an installed compatible emulator: {id}"));
            }
            Probe::Saved(_) => {
                return Err(
                    "Saved emulator unavailable. Change or clear it in Game Actions.".into(),
                );
            }
            Probe::Configured(_) | Probe::Automatic => {}
        }
        if let Some(error) = missing_firmware {
            return Err(error);
        }
        if matches!(probe, Probe::Automatic)
            && builtin.is_none()
            && let Some(mapping) = &self.extra
            && mapping.extensions().any(|ext| ext == extension)
        {
            return Ok(selected(
                mapping.path.clone(),
                super::core_id(&mapping.path),
            ));
        }
        if ids.is_empty() {
            return Err(format!(
                "No default emulator for {system}; set a mapping in retroflux.toml."
            ));
        }
        Err(format!(
            "No compatible installed emulator for {system} .{extension} (tried {} in trusted Cores/ locations)",
            ids.iter()
                .map(|id| format!("{id}_libretro{DLL_SUFFIX}"))
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
}

#[cfg(test)]
mod tests;
