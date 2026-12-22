use super::*;
#[cfg(feature = "gb")]
use crate::config::Builtin;
use crate::config::CorePath;
use retroflux_library::Catalog;
use std::env::consts::DLL_SUFFIX;
use std::fs;

/// Select the first system and game through the actual desktop CLI and browser.
pub(crate) fn first_game(path: &std::path::Path) -> crate::config::LaunchConfig {
    use retroflux_frontend::menu::Message;
    use std::time::{Duration, Instant};
    let args = command()
        .try_get_matches_from(["ui", path.to_str().unwrap()])
        .unwrap();
    let (mut menu, player) = setup(&args).unwrap();
    let player = player.unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    for _ in 0..2 {
        while menu.loading() {
            assert!(Instant::now() < deadline);
            menu.update();
            std::thread::yield_now();
        }
        if let Some(game) = menu.apply(Message::Browse(0)) {
            return player.settings(&game).unwrap();
        }
    }
    panic!("no launchable game")
}

#[test]
fn discovered_games_use_compiled_or_installed_defaults_and_only_trusted_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    for path in ["roms/gb", "bios", "ES-DE/gamelists/gb"] {
        fs::create_dir_all(base.join(path)).unwrap();
    }
    fs::write(base.join("roms/gb/Game.gb"), []).unwrap();
    fs::write(base.join("ES-DE/gamelists/gb/gamelist.xml"),
        "<gameList><game><path>./Game.gb</path><name>My game</name><altemulator>custom</altemulator></game></gameList>").unwrap();
    for path in ["roms", "ES-DE"] {
        fs::write(
            base.join(path).join("retroflux.toml"),
            "[systems]\ngb = 'custom'",
        )
        .unwrap();
    }
    let root = Root::open(&base).unwrap();
    let library = root.library(true).unwrap();
    assert!(library.options.show_discs);
    let catalog = Catalog::new(library.root, library.options);
    let game = catalog.games(EXTENSIONS).next().unwrap().unwrap();
    assert_eq!(game.name, "My game");
    let launch = || {
        let root = Root::open(&base).unwrap();
        player::Player::new(&root).unwrap().settings(&game).unwrap()
    };
    #[cfg(feature = "gb")]
    let expected = CorePath::Native(Builtin::GameBoy);
    #[cfg(not(feature = "gb"))]
    let expected = {
        fs::create_dir(base.join("cores")).unwrap();
        let gb = base.join(format!("cores/retroflux_gb_libretro{DLL_SUFFIX}"));
        fs::write(&gb, []).unwrap();
        CorePath::Library(gb)
    };
    let args = launch();
    assert_eq!(args.core, expected);
    assert_eq!(args.directories.system, base.join("bios"));
    assert_eq!(args.directories.save, base.join("Saves"));
    assert_eq!(args.content.as_ref(), Some(&game.path));
    fs::create_dir_all(base.join("cores")).unwrap();
    let custom = base.join(format!("cores/custom_libretro{DLL_SUFFIX}"));
    fs::write(&custom, []).unwrap();
    fs::write(
        base.join(format!("cores/gambatte_libretro{DLL_SUFFIX}")),
        [],
    )
    .unwrap();
    assert_eq!(launch().core, expected);
    fs::write(
        base.join("retroflux.toml"),
        "[games]\n'gb/Game.gb' = 'custom'",
    )
    .unwrap();
    assert_eq!(launch().core, CorePath::Library(custom));
}

#[test]
fn demo_and_browse_only_do_not_enable_playback() {
    let args = command().try_get_matches_from(["ui"]).unwrap();
    assert!(setup(&args).unwrap().1.is_none());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::create_dir(path.join("ROMs")).unwrap();
    fs::write(path.join("retroflux.toml"), "[invalid").unwrap();
    fs::write(path.join("Cores"), []).unwrap();
    let args = command()
        .try_get_matches_from(["ui", path.to_str().unwrap(), "--browse-only"])
        .unwrap();
    assert!(setup(&args).unwrap().1.is_none());
}

#[test]
fn theme_options_accept_the_automatic_theme_or_an_explicit_override() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::create_dir(path.join("ROMs")).unwrap();
    let root = path.to_str().unwrap();
    let args = command()
        .try_get_matches_from(["ui", root, "--variant", "full"])
        .unwrap();
    assert!(setup(&args).is_err());
    fs::create_dir(path.join("Theme")).unwrap();
    let plain = command().try_get_matches_from(["ui", root]).unwrap();
    assert!(setup(&plain).unwrap().1.is_some());
    assert!(setup(&args).is_err());
    fs::write(path.join("Theme/capabilities.xml"), r#"<themeCapabilities><variant name="full"><selectable>true</selectable></variant></themeCapabilities>"#).unwrap();
    assert!(setup(&args).unwrap().1.is_some());
    let other = path.join("Other");
    fs::rename(path.join("Theme"), &other).unwrap();
    // Explicit themes must still work when automatic discovery is unsafe.
    fs::write(path.join("Theme"), []).unwrap();
    fs::write(path.join("Themes"), []).unwrap();
    let args = command()
        .try_get_matches_from([
            "ui",
            root,
            "--variant",
            "full",
            "--theme",
            other.to_str().unwrap(),
        ])
        .unwrap();
    assert!(setup(&args).unwrap().1.is_some());
}

#[test]
fn ambiguous_layout_names_are_rejected_on_case_sensitive_filesystems() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::create_dir(path.join("ROMs")).unwrap();
    if path.join("roms").exists() {
        return;
    }
    let args = command()
        .try_get_matches_from(["ui", path.to_str().unwrap()])
        .unwrap();
    for name in ["ROMs", "BIOS", "Cores", "Theme", "Themes", "ES-DE", "Saves"] {
        fs::create_dir_all(path.join(name)).unwrap();
        let duplicate = path.join(name.to_ascii_lowercase());
        fs::create_dir(&duplicate).unwrap();
        let error = setup(&args).err().unwrap();
        assert!(error.to_string().contains("Ambiguous"), "{error}");
        fs::remove_dir(duplicate).unwrap();
        if name != "ROMs" {
            fs::remove_dir(path.join(name)).unwrap();
        }
    }
}
