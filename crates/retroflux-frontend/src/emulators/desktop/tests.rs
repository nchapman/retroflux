use super::*;
use retroflux_library::System;

fn game(system: &str, file: &str) -> Game {
    let root = Path::new("roms").join(system);
    Game::new(root.join(file), System::new(root, "data".into()).into())
}

fn resolver(path: &Path) -> AppResult<Resolver> {
    let root = Root::open(path)?;
    Resolver::new(&root, root.path().join("package/Cores"))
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
fn game_overrides_system_for_exact_relative_path() {
    let dir = tempfile::tempdir().unwrap();
    let preferences = dir.path().join("retroflux.toml");
    fs::write(
        &preferences,
        "[systems]\ngb = 'custom-1'\n[games]\n'gb/Homebrew/--core Something.gb' = 'other_2'",
    )
    .unwrap();
    let resolver = resolver(dir.path()).unwrap();
    install(dir.path(), "gambatte");
    let system_core = install(dir.path(), "custom-1");
    let game_core = install(dir.path(), "other_2");
    for (path, core) in [
        ("Homebrew/--core Something.gb", game_core),
        ("--core Something.gb", system_core),
    ] {
        let game = game("gb", path);
        assert_eq!(resolver.resolve(&game).unwrap().core, core);
    }
}

#[test]
fn missing_cores_report_candidate_names_including_pulse() {
    let dir = tempfile::tempdir().unwrap();
    let resolver = resolver(dir.path()).unwrap();
    let pulse = resolver.resolve(&game("pulse", "Test.pulse")).unwrap_err();
    assert!(pulse.contains("retroflux_pulse_libretro"));
    let nes = resolver.resolve(&game("nes", "Test.zip")).unwrap_err();
    assert!(nes.contains("Cores") && nes.contains("nestopia"));
}

#[test]
fn published_cores_take_priority_only_for_matching_cartridges() {
    let dir = tempfile::tempdir().unwrap();
    let resolver = resolver(dir.path()).unwrap();
    for (system, name, id, alternative) in [
        ("gbc", "Game.zip", "retroflux_gb", "gambatte"),
        ("gba", "Game.ZIP", "retroflux_gba", "mgba"),
        ("nes", "Game.zip", "retroflux_nes", "nestopia"),
        ("snes", "Game.zip", "retroflux_snes", "snes9x"),
        ("snes", "Other.7Z", "retroflux_snes", "snes9x"),
        ("megadrive", "Game.MD", "retroflux_genesis", "picodrive"),
        ("mastersystem", "Game.sms", "retroflux_genesis", "picodrive"),
        ("gamegear", "Game.gg", "retroflux_genesis", "picodrive"),
    ] {
        install(dir.path(), alternative);
        let path = install(dir.path(), id);
        assert_eq!(resolver.core(&game(system, name)).unwrap(), path);
    }
    for (system, name, id) in [
        ("nes", "Disk.fds", "nestopia"),
        ("snes", "Other.bml", "snes9x"),
        ("segacd", "Disc.cue", "picodrive"),
    ] {
        let path = install(dir.path(), id);
        assert_eq!(resolver.core(&game(system, name)).unwrap(), path);
    }
}

#[test]
fn bundled_cores_match_raw_content_only_for_supported_systems_and_formats() {
    let dir = tempfile::tempdir().unwrap();
    let resolver = resolver(dir.path()).unwrap();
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
        assert_eq!(resolver.core(&game(system, name)).unwrap(), path);
    }
    install(&package, "pcsx_rearmed");
    assert!(resolver.core(&game("psx", "Game.pbp")).is_err());
    assert!(resolver.core(&game("nes", "Game.fds")).is_err());
}

#[test]
fn root_defaults_precede_bundle_but_explicit_id_wins_across_directories() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let gb = game("gb", "Game.gb");
    let bundled = install(&root.join("package"), "retroflux_gb");
    let installed = install(root, "gambatte");
    let resolve = || resolver(root).unwrap().core(&gb);
    assert_eq!(resolve().unwrap(), installed);
    let config = root.join("retroflux.toml");
    fs::write(&config, "[systems]\ngb = 'retroflux_gb'").unwrap();
    assert_eq!(resolve().unwrap(), bundled);
    let local = install(root, "retroflux_gb");
    assert_eq!(resolve().unwrap(), local);
    install(&root.join("package"), "custom");
    fs::write(config, "[systems]\ngb = 'custom'").unwrap();
    assert!(resolve().unwrap_err().contains("custom_libretro"));
}

#[cfg(unix)]
#[test]
fn bundled_directory_and_core_must_not_redirect() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let resolver = resolver(dir.path()).unwrap();
    let path = install(&dir.path().join("ROMs"), "retroflux_pulse");
    let pulse = game("pulse", "test.pulse");
    fs::create_dir(dir.path().join("package")).unwrap();
    symlink(path.parent().unwrap(), &resolver.bundled).unwrap();
    assert!(resolver.core(&pulse).is_err());
    fs::remove_file(&resolver.bundled).unwrap();
    fs::create_dir(&resolver.bundled).unwrap();
    symlink(&path, resolver.bundled.join(path.file_name().unwrap())).unwrap();
    assert!(resolver.core(&pulse).is_err());
}

#[test]
fn only_probe_known_defaults_in_order_for_the_system() {
    let dir = tempfile::tempdir().unwrap();
    let resolver = resolver(dir.path()).unwrap();
    let gb = game("gb", "Game.zip");
    install(dir.path(), "gb");
    assert!(resolver.core(&gb).unwrap_err().contains("gambatte"));
    let fallback = install(dir.path(), "sameboy");
    assert_eq!(resolver.core(&gb).unwrap(), fallback);
    let first = install(dir.path(), "gambatte");
    assert_eq!(resolver.core(&gb).unwrap(), first);
    for system in ["gambatte", "Game Boy (gambatte)"] {
        assert!(
            resolver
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
    )
    .unwrap();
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

    let resolver = resolver(dir.path()).unwrap();
    install(dir.path(), "other");
    let expected = install(dir.path(), "gambatte");
    assert_eq!(resolver.core(game).unwrap(), expected);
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
    assert!(resolver(root).is_err());
    fs::remove_file(config).unwrap();

    let running = resolver(root).unwrap();
    symlink(roms.join("Cores"), root.join("Cores")).unwrap();
    assert!(resolver(root).is_err());
    assert!(running.resolve(&game("gb", "Game.zip")).is_err());
}

#[cfg(unix)]
#[test]
fn recheck_storage_before_a_launch() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let running = resolver(dir.path()).unwrap();
    for name in ["Saves", "BIOS"] {
        let path = dir.path().join(name);
        std::os::unix::fs::symlink(other.path(), &path).unwrap();
        let err = running.resolve(&game("gb", "Game.gb")).unwrap_err();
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
        assert!(resolver(dir.path()).is_err(), "{id}");
    }
    for key in ["Game.gb", "/gb/Game.gb", "gb/../Game.gb", "gb//Game.gb"] {
        fs::write(&path, format!("[games]\n'{key}' = 'gb'")).unwrap();
        assert!(resolver(dir.path()).is_err(), "{key}");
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
    let resolver = resolver(dir.path()).unwrap();
    let game = game("gb", "Game.gb");
    let rejected = || {
        assert!(
            resolver
                .core(&game)
                .unwrap_err()
                .contains("chosen_libretro")
        )
    };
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
