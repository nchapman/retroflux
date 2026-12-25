use super::*;
use retroflux_frontend::menu::Message;
use retroflux_library::Catalog;
use std::env::consts::DLL_SUFFIX;
use std::fs;

#[test]
fn discovered_games_use_installed_defaults_and_only_trusted_overrides() {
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
    use retroflux_frontend::environment::catalog::{Mode, Policy};
    let policy = Policy::new(Mode::RequestLaunch, []);
    let library = root.library(&policy).unwrap();
    assert!(library.options.show_discs);
    let catalog = Catalog::new(library.root, library.options);
    let game = catalog.games(&["gb"]).next().unwrap().unwrap();
    assert_eq!(game.name, "My game");
    let launch = || {
        let root = Root::open(&base).unwrap();
        resolver(&root).unwrap().resolve(&game).unwrap()
    };
    let expected = {
        fs::create_dir(base.join("cores")).unwrap();
        let gb = base.join(format!("cores/retroflux_gb_libretro{DLL_SUFFIX}"));
        fs::write(&gb, []).unwrap();
        gb
    };
    let args = launch();
    assert_eq!(args.path(), expected);
    fs::create_dir_all(base.join("cores")).unwrap();
    let custom = base.join(format!("cores/custom_libretro{DLL_SUFFIX}"));
    fs::write(&custom, []).unwrap();
    fs::write(
        base.join(format!("cores/gambatte_libretro{DLL_SUFFIX}")),
        [],
    )
    .unwrap();
    assert_eq!(launch().path(), expected);
    fs::write(
        base.join("retroflux.toml"),
        "[games]\n'gb/Game.gb' = 'custom'",
    )
    .unwrap();
    assert_eq!(launch().path(), custom);
}

fn settle(menu: &mut Menu) {
    use std::time::{Duration, Instant};
    let end = Instant::now() + Duration::from_secs(5);
    while menu.loading() {
        assert!(Instant::now() < end);
        menu.update();
        std::thread::yield_now();
    }
}

#[test]
fn unconfirmed_disc_switching_keeps_direct_saves_accessible_unless_grouping_is_requested() {
    let dir = tempfile::tempdir().unwrap();
    let system = dir.path().join("ROMs/psx");
    fs::create_dir_all(&system).unwrap();
    fs::write(system.join("First.chd"), []).unwrap();
    fs::write(system.join("Second.chd"), []).unwrap();
    fs::write(system.join("Set.m3u"), "First.chd\nSecond.chd\n").unwrap();
    let names = |flags: &[&str]| {
        let args = command()
            .try_get_matches_from(
                ["ui", dir.path().to_str().unwrap()]
                    .into_iter()
                    .chain(flags.iter().copied()),
            )
            .unwrap();
        let (mut menu, _) = setup(&args).unwrap();
        settle(&mut menu);
        (0..)
            .map_while(|i| menu.apply(Message::Browse(i)).map(|game| game.name))
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&["--show-discs"]), ["First", "Second", "Set"]);
    assert_eq!(names(&[]), ["First", "Second", "Set"]);
    assert_eq!(names(&["--group-discs"]), ["Set"]);
}

#[test]
fn demo_and_browse_only_do_not_enable_playback() {
    let args = command().try_get_matches_from(["ui"]).unwrap();
    assert!(setup(&args).unwrap().1.is_none());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::create_dir_all(path.join("ROMs/psx")).unwrap();
    fs::write(path.join("ROMs/psx/Game.cbn"), []).unwrap();
    fs::write(path.join("retroflux.toml"), "[invalid").unwrap();
    fs::write(path.join("Cores"), []).unwrap();
    let args = command()
        .try_get_matches_from(["ui", path.to_str().unwrap(), "--browse-only"])
        .unwrap();
    let (mut menu, resolver) = setup(&args).unwrap();
    assert!(resolver.is_none());
    settle(&mut menu);
    assert!(!menu.playable());
    assert!(menu.apply(Message::Browse(0)).is_none());
    assert!(menu.can_go_back(), "confirm opened details");
    assert!(menu.apply(Message::PlayDetails).is_none());
    assert!(menu.apply(Message::StartFresh).is_none());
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
