use clap::ArgMatches;
use std::env::consts::DLL_SUFFIX;
use std::fs;
use std::path::{Path, PathBuf};

use retroflux_library::Game;

pub(super) struct Player {
    directory: PathBuf,
}

impl Player {
    pub fn new(directory: &Path) -> crate::AppResult<Self> {
        if !directory.is_dir() {
            return Err(format!("not an emulator directory: {}", directory.display()).into());
        }
        Ok(Self {
            directory: directory.canonicalize()?,
        })
    }

    pub fn settings(&self, game: &Game) -> Result<ArgMatches, String> {
        self.settings_with_resume(game, true)
    }

    /// Pass false for a deliberate fresh start. Battery saves still load and a
    /// clean exit after playing will establish a new resume point.
    pub fn settings_with_resume(&self, game: &Game, resume: bool) -> Result<ArgMatches, String> {
        // The ROM tree supplies an identifier, never a path. Only accept direct,
        // regular files in the trusted directory, not links to other locations.
        let id = game
            .emulator
            .as_deref()
            .ok_or("Use a System (id) folder to choose an emulator.")?;
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err("Invalid emulator identifier.".into());
        }
        let name = format!("{id}_libretro{DLL_SUFFIX}");
        let core = self.directory.join(&name);
        match fs::symlink_metadata(&core) {
            Ok(meta) if meta.is_file() => (),
            Ok(_) => return Err(format!("Not a regular file: {name}")),
            Err(error) => return Err(format!("{name}: {}", error.kind())),
        }
        // Share playback defaults and validation with run. Both paths are
        // individual OS strings; content can never supply a flag.
        let mut matches = crate::cli()
            // Only the launcher parser knows this setting. `run --game-menu`
            // enables controls, not automatic persistence.
            .mut_subcommand("run", |run| {
                run.arg(
                    clap::Arg::new("ui-resume")
                        .long("ui-resume")
                        .value_parser(clap::value_parser!(bool))
                        .default_value(if resume { "true" } else { "false" }),
                )
            })
            .try_get_matches_from([
                "retroflux".as_ref(),
                "run".as_ref(),
                "--game-menu".as_ref(),
                "--core".as_ref(),
                core.as_os_str(),
                "--".as_ref(),
                game.path.as_os_str(),
            ])
            .map_err(|e| e.to_string())?;
        Ok(matches.remove_subcommand().unwrap().1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_library::{Entry, read_root};

    #[test]
    fn merged_sources_select_their_own_core_and_keep_content_as_one_argument() {
        let root = tempfile::tempdir().unwrap();
        let emulators = tempfile::tempdir().unwrap();
        let player = Player::new(emulators.path()).unwrap();
        for id in ["gb", "other_2"] {
            let system = root.path().join(format!("Game Boy ({id})/Homebrew"));
            fs::create_dir_all(&system).unwrap();
            fs::write(system.join("--core Something.zip"), []).unwrap();
            fs::write(
                player.directory.join(format!("{id}_libretro{DLL_SUFFIX}")),
                [],
            )
            .unwrap();
        }
        let entries = read_root(root.path(), &["zip"]).unwrap();
        let [Entry::Folder(system)] = &entries[..] else {
            panic!()
        };
        let subfolders = system.read(&["zip"]).unwrap();
        let [Entry::Folder(homebrew)] = &subfolders[..] else {
            panic!()
        };
        let games = homebrew.read(&["zip"]).unwrap();
        assert_eq!(games.len(), 2);
        for entry in games {
            let Entry::Game(game) = entry else { panic!() };
            let args = player.settings(&game).unwrap();
            let id = if game.path.starts_with(root.path().join("Game Boy (gb)")) {
                "gb"
            } else {
                "other_2"
            };
            assert_eq!(
                args.get_one::<PathBuf>("core").unwrap(),
                &player.directory.join(format!("{id}_libretro{DLL_SUFFIX}"))
            );
            assert_eq!(args.get_one::<PathBuf>("content"), Some(&game.path));
            assert!(args.get_flag("game-menu"));
            assert!(args.get_flag("ui-resume"));
            let fresh = player.settings_with_resume(&game, false).unwrap();
            assert!(!fresh.get_flag("ui-resume"));
        }
    }

    #[test]
    fn missing_invalid_and_indirect_emulators_never_fall_back() {
        let dir = tempfile::tempdir().unwrap();
        let player = Player::new(dir.path()).unwrap();
        let file = dir.path().join(format!("gb_libretro{DLL_SUFFIX}"));
        fs::write(&file, []).unwrap();
        fs::create_dir(dir.path().join(format!("folder_libretro{DLL_SUFFIX}"))).unwrap();
        let rejected = |id: Option<&str>| {
            let game = Game {
                emulator: id.map(String::from),
                system_alias: None,
                name: "Game".into(),
                path: "test.gb".into(),
            };
            assert!(player.settings(&game).is_err());
        };
        rejected(None);
        for id in [
            "",
            "./gb",
            "../gb",
            "other/gb",
            "other\\gb",
            "folder",
            "absent",
        ] {
            rejected(Some(id));
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                &file,
                dir.path().join(format!("link_libretro{DLL_SUFFIX}")),
            )
            .unwrap();
            rejected(Some("link"));
        }
    }
}

#[cfg(all(test, debug_assertions))]
mod resume;
