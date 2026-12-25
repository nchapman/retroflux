//! Interactive desktop emulator preferences and installed core selection.

use std::collections::BTreeMap;
use std::env::consts::DLL_SUFFIX;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use retroflux_library::Game;

use crate::AppResult;
use crate::emulators::{bundled_core, is_bundled_id};
use crate::environment::{Root, directory_exists};

/// Paths for the host's playback adapter. Resolution does not load native code.
#[derive(Debug)]
pub struct Resolved {
    pub core: PathBuf,
    pub system: PathBuf,
    pub save: PathBuf,
}

pub struct Resolver {
    directory: PathBuf,
    bundled: PathBuf,
    system: PathBuf,
    save: PathBuf,
    preferences: Preferences,
}

#[derive(Default, serde::Deserialize)]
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

    fn emulator(&self, game: &Game) -> Option<&str> {
        game.system
            .root
            .parent()
            .and_then(|root| game.path.strip_prefix(root).ok())
            .and_then(|key| self.games.get(key))
            .or_else(|| self.systems.get(&game.system.id))
            .map(String::as_str)
    }
}

fn probe(directory: &Path, ids: &[&str]) -> Result<Option<PathBuf>, String> {
    if ids.is_empty() || !directory_exists(directory)? {
        return Ok(None);
    }
    for id in ids {
        let core = directory.join(format!("{id}_libretro{DLL_SUFFIX}"));
        match fs::symlink_metadata(&core) {
            Ok(meta) if meta.is_file() => return Ok(Some(core)),
            Ok(_) => return Err(format!("Not a regular file: {}", core.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Err(error) => return Err(format!("{}: {error}", core.display())),
        }
    }
    Ok(None)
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
            directory,
            bundled,
            system,
            save,
            preferences,
        })
    }

    fn core(&self, game: &Game) -> Result<PathBuf, String> {
        let preferred = self.preferences.emulator(game);
        let system = &game.system.id;
        let candidates: Vec<_> = match preferred {
            Some(id) => vec![id],
            None => {
                let ext = game
                    .path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                bundled_core(system, &ext)
                    .into_iter()
                    .chain(defaults(system).iter().copied())
                    .collect()
            }
        };
        if candidates.is_empty() {
            return Err(format!(
                "No default emulator for {system}; set a mapping in retroflux.toml."
            ));
        }
        // Exhaust the trusted root first, even its third-party defaults.
        // Explicit mappings never fall back to a different identifier.
        if let Some(core) = probe(&self.directory, &candidates)? {
            return Ok(core);
        }
        let id = candidates[0];
        if is_bundled_id(id)
            && let Some(core) = probe(&self.bundled, &[id])?
        {
            return Ok(core);
        }
        let tried = candidates
            .iter()
            .map(|id| format!("{id}_libretro{DLL_SUFFIX}"))
            .collect::<Vec<_>>();
        Err(format!(
            "No installed emulator for {system} (tried {} in Cores/); set a mapping in retroflux.toml.",
            tried.join(", ")
        ))
    }

    pub fn resolve(&self, game: &Game) -> Result<Resolved, String> {
        // A missing directory can appear after startup. Check again before
        // passing paths to a worker that can create files there.
        directory_exists(&self.system)?;
        directory_exists(&self.save)?;
        Ok(Resolved {
            core: self.core(game)?,
            system: self.system.clone(),
            save: self.save.clone(),
        })
    }
}

#[cfg(test)]
mod tests;
