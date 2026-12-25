//! Shared launch policy. A location determines which IDs may be opened and
//! how to locate them, never how to rank them.

use std::collections::BTreeMap;
use std::env::consts::DLL_SUFFIX;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use retroflux_library::Game;

use super::{Mapping, bundled_core, is_bundled_id, metadata};
use crate::AppResult;
use crate::environment::{Root, directory_exists};

/// Selection is pure with respect to native code: only the worker may open it.
#[derive(Debug)]
pub struct SelectedCore {
    pub(crate) path: PathBuf,
    pub(crate) storage: Storage,
    #[cfg(feature = "playback")]
    pub(crate) extension: Option<String>,
}

impl SelectedCore {
    pub fn saves(&self) -> &Path {
        match &self.storage {
            Storage::Library { save, .. } | Storage::Managed(save) => save,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Storage {
    Library { system: PathBuf, save: PathBuf },
    Managed(PathBuf),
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
    fn find(&self, id: &str, automatic_extension: Option<&str>) -> Result<Option<PathBuf>, String> {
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
            && let Some(ext) = automatic_extension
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
    game.path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

impl Resolver {
    /// The host authorizes the root and supplies the trusted installation's
    /// Cores directory beside the canonical executable.
    pub fn new(root: &Root, bundled: PathBuf) -> AppResult<Self> {
        let directory = root.child("Cores")?;
        let system = root.child("BIOS")?;
        let save = root.child("Saves")?;
        for path in [&directory, &system, &save] {
            directory_exists(path)?;
        }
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
            storage: Storage::Library { system, save },
            preferences,
            extra: None,
        })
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
            storage: Storage::Managed(saves.to_owned()),
            preferences: Preferences::default(),
            extra,
        }
    }

    fn save_root(&self) -> &Path {
        match &self.storage {
            Storage::Library { save, .. } | Storage::Managed(save) => save,
        }
    }

    fn selections(&self) -> Result<retroflux_runtime::OptionFile, String> {
        let root = self.save_root();
        directory_exists(root)?;
        retroflux_runtime::OptionFile::open_emulators(root).map_err(|e| e.to_string())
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
            if !self.choices(game)?.iter().any(|candidate| candidate == id) {
                return Err(format!("Not an installed compatible emulator: {id}"));
            }
            values.insert(key, id.to_owned());
            if !directory_exists(self.save_root())? {
                fs::create_dir(self.save_root()).map_err(|e| e.to_string())?;
                directory_exists(self.save_root())?;
            }
        } else {
            values.remove(&key);
        }
        file.commit(&values).map_err(|e| e.to_string())
    }

    // A writable save file can narrow the automatic list, never expand
    // executable authority beyond the trusted mapping and built-in policy.
    pub fn choices(&self, game: &Game) -> Result<Vec<String>, String> {
        let extension = extension(game);
        let system = &game.system.id;
        let ids = bundled_core(system, &extension)
            .into_iter()
            .chain(defaults(system).iter().copied())
            .chain(self.preferences.systems.get(system).map(String::as_str));
        let mut result = Vec::new();
        for source in &self.sources {
            if directory_exists(&source.directory)? {
                for id in ids.clone() {
                    if !result.iter().any(|known| known == id)
                        && source.find(id, Some(&extension))?.is_some()
                    {
                        result.push(id.to_owned());
                    }
                }
            }
        }
        Ok(result)
    }

    pub fn resolve(&self, game: &Game) -> Result<SelectedCore, String> {
        if let Storage::Library { system, save } = &self.storage {
            directory_exists(system)?;
            directory_exists(save)?;
        }
        let file = self.selections()?;
        let saved_game = file.values().get(&Self::key(game, false));
        let saved_system = file.values().get(&Self::key(game, true));
        let configured_game = self.preferences.game(game);
        let saved =
            saved_game.or_else(|| configured_game.is_none().then_some(saved_system).flatten());
        if let Some(id) = saved
            && !self.choices(game)?.contains(id)
        {
            return Err("Saved emulator unavailable. Change or clear it in Game Actions.".into());
        }
        let preferred = saved.map(String::as_str).or(configured_game).or_else(|| {
            self.preferences
                .systems
                .get(&game.system.id)
                .map(String::as_str)
        });
        let system = &game.system.id;
        let extension = extension(game);
        let builtin = bundled_core(system, &extension);
        let candidates: Vec<_> = match preferred {
            Some(id) => vec![id],
            None => builtin
                .into_iter()
                .chain(defaults(system).iter().copied())
                .collect(),
        };
        let selected = |path| SelectedCore {
            path,
            storage: self.storage.clone(),
            // An explicit per-game/system choice can intentionally use an
            // unadvertised format, e.g. a playlist handled by a mapped core.
            #[cfg(feature = "playback")]
            extension: (preferred.is_none() || saved.is_some()).then(|| extension.clone()),
        };
        let mut missing_firmware = None;
        for source in &self.sources {
            if !directory_exists(&source.directory)? {
                continue;
            }
            for &id in &candidates {
                if let Some(path) = source.find(
                    id,
                    (preferred.is_none() || saved.is_some()).then_some(extension.as_str()),
                )? {
                    if let (Layout::Library, Storage::Library { system, .. }) =
                        (&source.layout, &self.storage)
                        && let Err(error) = metadata::check_firmware(&path, system)
                    {
                        if preferred.is_some() {
                            return Err(error);
                        }
                        // Still in preflight: no core has been opened.
                        missing_firmware.get_or_insert(error);
                        continue;
                    }
                    return Ok(selected(path));
                }
            }
        }
        if preferred.is_none()
            && builtin.is_none()
            && let Some(mapping) = &self.extra
            && mapping.extensions().any(|ext| ext == extension)
        {
            return Ok(selected(mapping.path.clone()));
        }
        if let Some(error) = missing_firmware {
            return Err(error);
        }
        if candidates.is_empty() {
            return Err(format!(
                "No default emulator for {system}; set a mapping in retroflux.toml."
            ));
        }
        Err(format!(
            "No compatible installed emulator for {system} .{extension} (tried {} in trusted Cores/ locations)",
            candidates
                .iter()
                .map(|id| format!("{id}_libretro{DLL_SUFFIX}"))
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
}

#[cfg(test)]
mod tests;
