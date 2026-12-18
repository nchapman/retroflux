use std::env::{self, consts::DLL_SUFFIX};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use retroflux_library::Game;

pub(super) struct Player {
    directory: PathBuf,
    program: PathBuf,
}

impl Player {
    pub fn new(directory: &Path) -> crate::AppResult<Self> {
        if !directory.is_dir() {
            return Err(format!("not an emulator directory: {}", directory.display()).into());
        }
        Ok(Self {
            directory: directory.canonicalize()?,
            program: env::current_exe()?,
        })
    }

    fn command(&self, game: &Game) -> Result<Command, String> {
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
        let mut command = Command::new(&self.program);
        command
            .arg("run")
            .arg("--game-menu")
            .arg("--core")
            .arg(core)
            .arg("--")
            .arg(&game.path);
        Ok(command)
    }

    pub fn launch(&self, game: &Game) -> Result<Child, String> {
        self.command(game)?
            .spawn()
            .map_err(|e| format!("Cannot start player: {e}"))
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
            let command = player.command(&game).unwrap();
            let cli = crate::cli()
                .try_get_matches_from(
                    std::iter::once(command.get_program()).chain(command.get_args()),
                )
                .unwrap();
            let args = cli.subcommand_matches("run").unwrap();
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
                name: "Game".into(),
                path: "test.gb".into(),
            };
            assert!(player.command(&game).is_err());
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
