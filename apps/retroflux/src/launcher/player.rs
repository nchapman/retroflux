use std::collections::BTreeMap;
use std::env::consts::DLL_SUFFIX;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use retroflux_library::Game;

use super::{Root, directory_exists};
use crate::config::{CorePath, LaunchConfig, ResumePolicy};

pub(super) struct Player {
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
    fn read(path: &Path) -> crate::AppResult<Self> {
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

fn probe(directory: &Path, ids: &[&str]) -> Result<Option<CorePath>, String> {
    if ids.is_empty() || !directory_exists(directory)? {
        return Ok(None);
    }
    for id in ids {
        let core = directory.join(format!("{id}_libretro{DLL_SUFFIX}"));
        match fs::symlink_metadata(&core) {
            Ok(meta) if meta.is_file() => return Ok(Some(CorePath::Library(core))),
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

impl Player {
    pub fn new(root: &Root) -> crate::AppResult<Self> {
        let executable = std::env::current_exe()?.canonicalize()?;
        let parent = executable.parent().ok_or("Missing executable directory")?;
        Self::with_bundle(root, parent.join("Cores"))
    }

    fn with_bundle(root: &Root, bundled: PathBuf) -> crate::AppResult<Self> {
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

    fn core(&self, game: &Game) -> Result<CorePath, String> {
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
                retroflux_libretro::bundled_core(system, &ext)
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
        if retroflux_libretro::is_bundled_id(id)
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

    pub fn settings(&self, game: &Game) -> Result<LaunchConfig, String> {
        self.settings_with_resume(game, true)
    }

    /// Pass false for a deliberate fresh start. Battery saves still load and a
    /// clean exit after playing will establish a new resume point.
    pub fn settings_with_resume(&self, game: &Game, resume: bool) -> Result<LaunchConfig, String> {
        let policy = if resume {
            ResumePolicy::Resume
        } else {
            ResumePolicy::Fresh
        };
        // A missing directory can appear after startup. Check again before
        // passing paths to a worker that can create files there.
        directory_exists(&self.system)?;
        directory_exists(&self.save)?;
        let mut args = LaunchConfig::launcher(self.core(game)?, game.path.clone(), policy)?;
        args.directories.system = self.system.clone();
        args.directories.save = self.save.clone();
        Ok(args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_library::System;

    fn game(system: &str, file: &str) -> Game {
        let root = Path::new("roms").join(system);
        Game::new(root.join(file), System::new(root, "data".into()).into())
    }

    fn player(path: &Path) -> crate::AppResult<Player> {
        let root = Root::open(path)?;
        Player::with_bundle(&root, root.path.join("package/Cores"))
    }

    fn install(directory: &Path, id: &str) -> PathBuf {
        let directory = directory.join("Cores");
        fs::create_dir_all(&directory).unwrap();
        let core = directory
            .canonicalize()
            .unwrap()
            .join(format!("{id}_libretro{DLL_SUFFIX}"));
        fs::write(&core, []).unwrap();
        core
    }

    #[test]
    fn game_overrides_system_and_preserves_content_and_resume_policy() {
        let dir = tempfile::tempdir().unwrap();
        let preferences = dir.path().join("retroflux.toml");
        fs::write(
            &preferences,
            "[systems]\ngb = 'custom-1'\n[games]\n'gb/Homebrew/--core Something.gb' = 'other_2'",
        )
        .unwrap();
        let player = player(dir.path()).unwrap();
        install(dir.path(), "gambatte");
        let system_core = install(dir.path(), "custom-1");
        let game_core = install(dir.path(), "other_2");
        for (path, core) in [
            ("Homebrew/--core Something.gb", game_core),
            ("--core Something.gb", system_core),
        ] {
            let game = game("gb", path);
            let args = player.settings(&game).unwrap();
            assert_eq!(args.core, crate::config::CorePath::Library(core));
            assert_eq!(args.content.as_ref(), Some(&game.path));
            assert!(args.game_menu);
            assert_eq!(args.resume, ResumePolicy::Resume);
            let fresh = player.settings_with_resume(&game, false).unwrap();
            assert_eq!(fresh.resume, ResumePolicy::Fresh);
        }
    }

    #[test]
    fn missing_cores_report_candidate_names_including_pulse() {
        let dir = tempfile::tempdir().unwrap();
        let player = player(dir.path()).unwrap();
        let pulse = player.settings(&game("pulse", "Test.pulse")).unwrap_err();
        assert!(pulse.contains("retroflux_pulse_libretro"));
        let nes = player.settings(&game("nes", "Test.zip")).unwrap_err();
        assert!(nes.contains("Cores") && nes.contains("nestopia"));
    }

    #[test]
    fn published_cores_take_priority_only_for_matching_cartridges() {
        let dir = tempfile::tempdir().unwrap();
        let player = player(dir.path()).unwrap();
        for (system, name, id, alternative) in [
            ("gbc", "Game.zip", "retroflux_gb", "gambatte"),
            ("gba", "Game.ZIP", "retroflux_gba", "mgba"),
            ("nes", "Game.zip", "retroflux_nes", "nestopia"),
            ("snes", "Game.zip", "retroflux_snes", "snes9x"),
            ("megadrive", "Game.MD", "retroflux_genesis", "picodrive"),
            ("mastersystem", "Game.sms", "retroflux_genesis", "picodrive"),
            ("gamegear", "Game.gg", "retroflux_genesis", "picodrive"),
        ] {
            install(dir.path(), alternative);
            let path = install(dir.path(), id);
            assert_eq!(
                player.core(&game(system, name)).unwrap(),
                CorePath::Library(path)
            );
        }
        for (system, name, id) in [
            ("nes", "Disk.fds", "nestopia"),
            ("snes", "Other.7z", "snes9x"),
            ("segacd", "Disc.cue", "picodrive"),
        ] {
            let path = install(dir.path(), id);
            assert_eq!(
                player.core(&game(system, name)).unwrap(),
                CorePath::Library(path)
            );
        }
    }

    #[test]
    fn bundled_cores_match_raw_content_only_for_supported_systems_and_formats() {
        let dir = tempfile::tempdir().unwrap();
        let player = player(dir.path()).unwrap();
        let package = dir.path().join("package");
        for (system, name, id) in [
            ("pulse", "Demo.PULSE", "retroflux_pulse"),
            ("gb", "Game.GB", "retroflux_gb"),
            ("gba", "Game.gba", "retroflux_gba"),
            ("famicom", "Game.nes", "retroflux_nes"),
            ("sfc", "Game.sfc", "retroflux_snes"),
            ("genesis", "Game.md", "retroflux_genesis"),
            ("psx", "Disc.CHD", "retroflux_psx"),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            ("psx", "Disc.cue", "retroflux_psx"),
            ("psx", "Disc.bin", "retroflux_psx"),
        ] {
            let path = install(&package, id);
            assert_eq!(
                player.core(&game(system, name)).unwrap(),
                CorePath::Library(path)
            );
        }
        install(&package, "pcsx_rearmed");
        assert!(player.core(&game("psx", "Game.pbp")).is_err());
        assert!(player.core(&game("nes", "Game.fds")).is_err());
    }

    #[test]
    fn root_defaults_precede_bundle_but_explicit_id_wins_across_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let gb = game("gb", "Game.gb");
        let bundled = install(&root.join("package"), "retroflux_gb");
        let installed = install(root, "gambatte");
        let resolve = || player(root).unwrap().core(&gb);
        assert_eq!(resolve().unwrap(), CorePath::Library(installed));
        let config = root.join("retroflux.toml");
        fs::write(&config, "[systems]\ngb = 'retroflux_gb'").unwrap();
        assert_eq!(resolve().unwrap(), CorePath::Library(bundled));
        let local = install(root, "retroflux_gb");
        assert_eq!(resolve().unwrap(), CorePath::Library(local));
        install(&root.join("package"), "custom");
        fs::write(config, "[systems]\ngb = 'custom'").unwrap();
        assert!(resolve().unwrap_err().contains("custom_libretro"));
    }

    #[cfg(unix)]
    #[test]
    fn bundled_directory_and_core_must_not_redirect() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let player = player(dir.path()).unwrap();
        let path = install(&dir.path().join("ROMs"), "retroflux_pulse");
        let pulse = game("pulse", "test.pulse");
        fs::create_dir(dir.path().join("package")).unwrap();
        symlink(path.parent().unwrap(), &player.bundled).unwrap();
        assert!(player.core(&pulse).is_err());
        fs::remove_file(&player.bundled).unwrap();
        fs::create_dir(&player.bundled).unwrap();
        symlink(&path, player.bundled.join(path.file_name().unwrap())).unwrap();
        assert!(player.core(&pulse).is_err());
    }

    #[test]
    fn only_probe_known_defaults_in_order_for_the_system() {
        let dir = tempfile::tempdir().unwrap();
        let player = player(dir.path()).unwrap();
        let gb = game("gb", "Game.zip");
        install(dir.path(), "gb");
        assert!(player.core(&gb).unwrap_err().contains("gambatte"));
        let fallback = install(dir.path(), "sameboy");
        assert_eq!(player.core(&gb).unwrap(), CorePath::Library(fallback));
        let first = install(dir.path(), "gambatte");
        assert_eq!(player.core(&gb).unwrap(), CorePath::Library(first));
        for system in ["gambatte", "Game Boy (gambatte)"] {
            assert!(
                player
                    .core(&game(system, "Game.gb"))
                    .unwrap_err()
                    .contains("retroflux.toml")
            );
        }
    }

    #[test]
    fn gamelist_emulator_labels_do_not_choose_native_code() {
        use retroflux_library::{Catalog, Entry, ListingOptions};

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("roms");
        let data = dir.path().join("data");
        fs::create_dir_all(root.join("gb")).unwrap();
        fs::write(root.join("gb/Game.zip"), []).unwrap();
        fs::create_dir_all(data.join("gamelists/gb")).unwrap();
        fs::write(
            data.join("gamelists/gb/gamelist.xml"),
            "<gameList><game><path>./Game.zip</path><altemulator>other</altemulator></game></gameList>",
        ).unwrap();
        let catalog = Catalog::new(
            root,
            ListingOptions {
                data_dir: Some(data),
                ..Default::default()
            },
        );
        let systems = catalog.read_root(&["zip"]).unwrap();
        let [Entry::Folder(folder)] = &systems[..] else {
            panic!()
        };
        let games = catalog.read_folder(folder, &["zip"]).unwrap();
        let [Entry::Game(game)] = &games[..] else {
            panic!()
        };
        assert_eq!(game.metadata.get("altemulator"), Some("other"));

        let player = player(dir.path()).unwrap();
        install(dir.path(), "other");
        let expected = install(dir.path(), "gambatte");
        assert_eq!(player.core(game).unwrap(), CorePath::Library(expected));
    }

    #[cfg(unix)]
    #[test]
    fn never_follow_links_to_rom_config_or_cores_even_after_startup() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let roms = root.join("ROMs");
        install(&roms, "gambatte");
        fs::write(roms.join("retroflux.toml"), "[systems]\ngb = 'gambatte'").unwrap();
        let config = root.join("retroflux.toml");
        symlink(roms.join("retroflux.toml"), &config).unwrap();
        assert!(player(root).is_err());
        fs::remove_file(config).unwrap();

        let running = player(root).unwrap();
        symlink(roms.join("Cores"), root.join("Cores")).unwrap();
        assert!(player(root).is_err());
        assert!(running.settings(&game("gb", "Game.zip")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn recheck_storage_before_a_launch() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let running = player(dir.path()).unwrap();
        for name in ["Saves", "BIOS"] {
            let path = dir.path().join(name);
            std::os::unix::fs::symlink(other.path(), &path).unwrap();
            let err = running.settings(&game("gb", "Game.gb")).unwrap_err();
            assert!(err.contains(name), "{err}");
            fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn invalid_preferences_fail_at_startup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("retroflux.toml");
        for id in ["", "./gb", "../gb", "other/gb", "other\\gb", "a b", "gb.so"] {
            fs::write(&path, format!("[systems]\ngb = '{id}'")).unwrap();
            assert!(player(dir.path()).is_err(), "{id}");
        }
        for key in ["Game.gb", "/gb/Game.gb", "gb/../Game.gb", "gb//Game.gb"] {
            fs::write(&path, format!("[games]\n'{key}' = 'gb'")).unwrap();
            assert!(player(dir.path()).is_err(), "{key}");
        }
    }

    #[test]
    fn missing_and_indirect_preferences_never_fall_back() {
        let dir = tempfile::tempdir().unwrap();
        let core = install(dir.path(), "gambatte");
        let path = dir.path().join("retroflux.toml");
        fs::write(
            &path,
            "[systems]\ngb = 'gambatte'\n[games]\n'gb/Game.gb' = 'chosen'",
        )
        .unwrap();
        let player = player(dir.path()).unwrap();
        let game = game("gb", "Game.gb");
        let rejected = || assert!(player.core(&game).unwrap_err().contains("chosen_libretro"));
        rejected();
        let chosen = core.with_file_name(format!("chosen_libretro{DLL_SUFFIX}"));
        fs::create_dir(&chosen).unwrap();
        rejected();
        #[cfg(unix)]
        {
            fs::remove_dir(&chosen).unwrap();
            std::os::unix::fs::symlink(core, chosen).unwrap();
            rejected();
        }
    }
}

#[cfg(all(test, debug_assertions))]
mod resume;
