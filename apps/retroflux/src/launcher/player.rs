use retroflux_frontend::emulators::desktop::Resolver;
use retroflux_frontend::environment::Root;
use retroflux_library::Game;

use crate::config::{CorePath, LaunchConfig, ResumePolicy};

pub(super) struct Player {
    resolver: Resolver,
}

impl Player {
    pub fn new(root: &Root) -> crate::AppResult<Self> {
        let executable = std::env::current_exe()?.canonicalize()?;
        let parent = executable.parent().ok_or("Missing executable directory")?;
        Ok(Self {
            resolver: Resolver::new(root, parent.join("Cores"))?,
        })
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
        let paths = self.resolver.resolve(game)?;
        let mut args =
            LaunchConfig::launcher(CorePath::Library(paths.core), game.path.clone(), policy)?;
        args.directories.system = paths.system;
        args.directories.save = paths.save;
        Ok(args)
    }
}

#[test]
fn launcher_preserves_content_and_resume_policy() {
    use retroflux_library::System;
    use std::{env::consts::DLL_SUFFIX, fs, path::Path};

    let dir = tempfile::tempdir().unwrap();
    let root = Root::open(dir.path()).unwrap();
    let cores = root.path().join("Cores");
    fs::create_dir(&cores).unwrap();
    fs::write(
        root.path().join("retroflux.toml"),
        "[systems]\ngb = 'custom-1'\n[games]\n'gb/Homebrew/--core Something.gb' = 'other_2'",
    )
    .unwrap();
    let player = Player::new(&root).unwrap();
    for (path, id) in [
        ("Homebrew/--core Something.gb", "other_2"),
        ("--core Something.gb", "custom-1"),
    ] {
        let core = cores.join(format!("{id}_libretro{DLL_SUFFIX}"));
        fs::write(&core, []).unwrap();
        let system = System::new(Path::new("roms").join("gb"), "data".into());
        let game = Game::new(system.root.join(path), system.into());
        let args = player.settings(&game).unwrap();
        assert_eq!(args.core, CorePath::Library(core));
        assert_eq!(args.content.as_ref(), Some(&game.path));
        assert!(args.game_menu);
        assert_eq!(args.resume, ResumePolicy::Resume);
        let fresh = player.settings_with_resume(&game, false).unwrap();
        assert_eq!(fresh.resume, ResumePolicy::Fresh);
    }
}

#[cfg(all(test, debug_assertions))]
mod resume;
