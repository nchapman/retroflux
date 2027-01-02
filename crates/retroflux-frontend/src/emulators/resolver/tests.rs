use super::*;
use retroflux_library::System;

#[test]
fn p8_prefers_the_new_core_but_keeps_installed_pico_selections() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let legacy = install(root, "retroflux_pico");
    let cart = game("pico8", "cart.p8.png");
    let host = resolver(root).unwrap();
    assert_eq!(host.resolve(&cart).unwrap().path(), legacy);
    let p8 = install(root, "retroflux_p8");
    assert_eq!(host.resolve(&cart).unwrap().path(), p8);
    assert_eq!(
        host.choices(&cart).unwrap(),
        ["retroflux_p8", "retroflux_pico"]
    );
    host.choose(&cart, true, Some("retroflux_pico")).unwrap();
    assert_eq!(host.resolve(&cart).unwrap().path(), legacy);
    assert!(host.resolve(&game("pico8", "cart.p8")).is_err());
}

#[test]
fn md_prefers_the_new_core_but_keeps_installed_genesis_selections() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let legacy = install(root, "retroflux_genesis");
    let games = [
        game("megadrive", "Game.md"),
        game("mastersystem", "Game.sms"),
        game("gamegear", "Game.gg"),
    ];
    let host = resolver(root).unwrap();
    for game in &games {
        assert_eq!(host.resolve(game).unwrap().path(), legacy);
    }
    let md = install(root, "retroflux_md");
    for game in &games {
        assert_eq!(host.resolve(game).unwrap().path(), md);
        assert_eq!(
            host.choices(game).unwrap(),
            ["retroflux_md", "retroflux_genesis"]
        );
        host.choose(game, true, Some("retroflux_genesis")).unwrap();
        assert_eq!(host.resolve(game).unwrap().path(), legacy);
    }
    // Neither name plays Sega CD automatically.
    assert!(host.resolve(&game("segacd", "Disc.chd")).is_err());
}

#[test]
fn an_app_with_the_previous_md_release_still_plays_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let package = root.join("package");
    fs::create_dir(&package).unwrap();
    let legacy = package.join("libretroflux_genesis_libretro.so");
    fs::write(&legacy, []).unwrap();
    let app = Resolver::package(&package, &root);
    let played = app.resolve(&game("megadrive", "Game.md")).unwrap();
    assert_eq!(played.path, legacy);
}

#[test]
fn menu_selections_are_scoped_persistent_and_cannot_authorize_new_libraries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir(root.join("ROMs")).unwrap();
    let automatic = install(&root, "gambatte");
    let other = install(&root, "sameboy");
    install(&root, "unknown");
    let a = game("gb", "a.gb");
    let b = game("gb", "b.gb");
    let r = resolver(&root).unwrap();
    assert_eq!(r.choices(&a).unwrap(), ["gambatte", "sameboy"]);
    assert!(r.choose(&a, false, Some("unknown")).is_err());
    assert!(!root.join(".retroflux").exists());
    r.choose(&a, true, Some("sameboy")).unwrap();
    r.choose(&a, false, Some("gambatte")).unwrap();
    let r = resolver(&root).unwrap();
    assert_eq!(r.resolve(&a).unwrap().path(), automatic);
    assert_eq!(r.resolve(&b).unwrap().path(), other);
    r.choose(&a, false, None).unwrap();
    assert_eq!(r.resolve(&a).unwrap().path(), other);
    fs::write(
        root.join(".retroflux/settings/emulators.toml"),
        r#""system:gb" = "../unknown""#,
    )
    .unwrap();
    assert!(r.resolve(&a).unwrap_err().contains("unavailable"));
    r.choose(&a, true, None).unwrap();
    assert_eq!(r.resolve(&a).unwrap().path(), automatic);
}

#[test]
fn game_scope_precedes_system_and_clearing_menu_choices_reveals_config() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("retroflux.toml"),
        "[systems]\ngb = 'system_core'\n[games]\n'gb/nested/a.gb' = 'game_core'",
    )
    .unwrap();
    let configured_system = install(root, "system_core");
    let configured_game = install(root, "game_core");
    let menu_system = install(root, "sameboy");
    let menu_game = install(root, "gambatte");
    let a = game("gb", "nested/a.gb");
    let b = game("gb", "a.gb");
    let menu = resolver(root).unwrap();
    let launcher = resolver(root).unwrap();

    assert_eq!(
        menu.choices(&a).unwrap(),
        ["gambatte", "sameboy", "system_core"]
    );
    assert!(menu.choose(&a, true, Some("game_core")).is_err());
    menu.choose(&b, true, Some("sameboy")).unwrap();
    assert_eq!(launcher.resolve(&a).unwrap().path(), configured_game);
    assert_eq!(launcher.resolve(&b).unwrap().path(), menu_system);
    menu.choose(&a, false, Some("gambatte")).unwrap();
    assert_eq!(launcher.resolve(&a).unwrap().path(), menu_game);
    assert_eq!(launcher.resolve(&b).unwrap().path(), menu_system);

    menu.choose(&a, false, None).unwrap();
    menu.choose(&b, true, None).unwrap();
    assert_eq!(launcher.resolve(&a).unwrap().path(), configured_game);
    assert_eq!(launcher.resolve(&b).unwrap().path(), configured_system);
}

#[test]
fn a_desktop_choice_cannot_authorize_an_unbundled_core_on_managed_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let roms = root.join("ROMs");
    let package = root.join("apk");
    let card = root.join("card");
    for folder in [&roms, &package, &card.join("Cores")] {
        fs::create_dir_all(folder).unwrap();
    }
    let target = game("gb", "a.gb");
    install(&root, "sameboy");
    let desktop = resolver(&root).unwrap();
    for (host, directory, prefix) in [
        (Resolver::package(&package, &root), package, "lib"),
        (
            Resolver::beside_executable(&card.join("host"), &roms, &root, None),
            card.join("Cores"),
            "",
        ),
    ] {
        for id in ["sameboy", "retroflux_gb"] {
            fs::write(directory.join(format!("{prefix}{id}_libretro.so")), []).unwrap();
        }
        desktop.choose(&target, false, Some("sameboy")).unwrap();
        assert_eq!(host.choices(&target).unwrap(), ["retroflux_gb"]);
        assert!(host.resolve(&target).unwrap_err().contains("unavailable"));
        assert!(host.choose(&target, false, Some("sameboy")).is_err());
        assert_eq!(
            host.choice(&target, false).unwrap().as_deref(),
            Some("sameboy")
        );
        host.choose(&target, false, None).unwrap();
        assert_eq!(
            host.resolve(&target).unwrap().path(),
            directory.join(format!("{prefix}retroflux_gb_libretro.so"))
        );
    }
}

#[test]
fn malformed_menu_preferences_neither_fall_back_nor_get_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let target = game("gb", "a.gb");
    install(root, "gambatte");
    fs::create_dir_all(root.join(".retroflux/settings")).unwrap();
    let path = root.join(".retroflux/settings/emulators.toml");
    let damaged = "unclosed = [";
    fs::write(&path, damaged).unwrap();

    let host = resolver(root).unwrap();
    assert!(host.resolve(&target).is_err());
    assert!(host.choose(&target, true, Some("gambatte")).is_err());
    assert!(host.choose(&target, true, None).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), damaged);
}

#[test]
fn automatic_firmware_preflight_can_skip_a_core_but_explicit_choices_cannot() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir(root.join("ROMs")).unwrap();
    let first = install(&root, "gambatte");
    fs::write(
        first.with_extension("info"),
        r#"firmware_count = "1"
firmware0_path = "required.bin"
firmware0_opt = "false""#,
    )
    .unwrap();
    let target = game("gb", "a.gb");
    let r = resolver(&root).unwrap();
    assert!(r.resolve(&target).unwrap_err().contains("required.bin"));
    let second = install(&root, "sameboy");
    assert_eq!(r.resolve(&target).unwrap().path(), second);
    let choices = r.candidates(&target).unwrap();
    assert_eq!(choices[0].id, "gambatte");
    assert!(
        choices[0]
            .missing_firmware
            .as_deref()
            .unwrap()
            .contains("required.bin")
    );
    assert_eq!(choices[1].id, "sameboy");
    assert!(choices[1].missing_firmware.is_none());
    r.choose(&target, false, Some("gambatte")).unwrap();
    assert!(r.resolve(&target).unwrap_err().contains("required.bin"));
    fs::write(
        root.join("retroflux.toml"),
        "[games]\n'gb/b.gb' = 'gambatte'",
    )
    .unwrap();
    let configured = resolver(&root).unwrap();
    assert!(
        configured
            .resolve(&game("gb", "b.gb"))
            .unwrap_err()
            .contains("required.bin")
    );
    fs::create_dir(root.join("BIOS")).unwrap();
    fs::write(root.join("BIOS/required.bin"), []).unwrap();
    assert_eq!(r.resolve(&target).unwrap().path(), first);
}

#[test]
fn picker_reports_the_copy_a_manual_choice_will_use_not_an_automatic_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let local = install(&root, "retroflux_gb");
    let bundled = install(&root.join("package"), "retroflux_gb");
    fs::write(
        local.with_extension("info"),
        "firmware_count = \"1\"\nfirmware0_path = \"local.bin\"\nfirmware0_opt = \"false\"",
    )
    .unwrap();
    let target = game("gb", "a.gb");
    let resolver = resolver(&root).unwrap();
    assert_eq!(resolver.resolve(&target).unwrap().path(), bundled);
    let choices = resolver.candidates(&target).unwrap();
    assert_eq!(choices.len(), 1);
    let reason = choices[0].missing_firmware.as_ref().unwrap();
    resolver
        .choose(&target, false, Some(&choices[0].id))
        .unwrap();
    assert_eq!(&resolver.resolve(&target).unwrap_err(), reason);
}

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
fn equivalent_installations_choose_the_same_core_and_restrict_native_roots() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let saves = root.join("Saves");
    let roms = root.join("ROMs");
    let package = root.join("apk");
    let card = root.join("card");
    for folder in [&roms, &package, &card.join("Cores")] {
        fs::create_dir_all(folder).unwrap();
    }
    let library = resolver(&root).unwrap();
    let managed = Resolver::package(&package, &root);
    let beside = Resolver::beside_executable(&card.join("host"), &roms, &root, None);
    let library_file = install(&root, "retroflux_gb");
    let packaged = package.join("libretroflux_gb_libretro.so");
    let installed = card.join("Cores/retroflux_gb_libretro.so");
    for file in [&packaged, &installed] {
        fs::write(file, []).unwrap();
    }
    for (resolver, expected) in [
        (&library, &library_file),
        (&managed, &packaged),
        (&beside, &installed),
    ] {
        for name in ["game.GB", "game.zip", "game.7Z", "game.gb.ZST"] {
            let choice = resolver.resolve(&game("gb", name)).unwrap();
            assert_eq!(choice.path(), expected);
            assert_eq!(choice.saves(), saves);
        }
        assert!(resolver.resolve(&game("psx", "game.7z")).is_err());
        assert!(resolver.resolve(&game("gb", "game.zst")).is_err());
    }
    // An arbitrary default present next to packaged libraries is not authorized.
    fs::remove_file(&packaged).unwrap();
    fs::write(package.join("libgambatte_libretro.so"), []).unwrap();
    assert!(managed.resolve(&game("gb", "game.gb")).is_err());
    let unsafe_root = Resolver::beside_executable(&card.join("host"), &card, &root, None);
    assert!(unsafe_root.resolve(&game("gb", "game.gb")).is_err());
    #[cfg(unix)]
    {
        // A redirected ancestor must fail even when its leaf is a regular file.
        let alias = root.join("alias");
        std::os::unix::fs::symlink(&card, &alias).unwrap();
        let redirected = Resolver::beside_executable(&alias.join("host"), &roms, &root, None);
        assert!(redirected.resolve(&game("gb", "game.gb")).is_err());
        std::os::unix::fs::symlink(&library_file, &packaged).unwrap();
        assert!(managed.resolve(&game("gb", "game.gb")).is_err());
        fs::remove_file(&installed).unwrap();
        std::os::unix::fs::symlink(&library_file, &installed).unwrap();
        assert!(beside.resolve(&game("gb", "game.gb")).is_err());
    }
}

#[test]
fn trusted_extension_mapping_only_supplements_the_known_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let roms = root.join("ROMs");
    fs::create_dir(&roms).unwrap();
    let extra = install(&root, "custom_dc");
    let mapping = Mapping::new(&extra, "gdi,gb", &roms).unwrap();
    let resolver = Resolver::beside_executable(&root.join("host"), &roms, &root, Some(&mapping));
    assert_eq!(
        resolver
            .resolve(&game("dreamcast", "disc.GDI"))
            .unwrap()
            .path(),
        extra
    );
    assert!(resolver.resolve(&game("gb", "game.gb")).is_err());
    assert!(resolver.resolve(&game("dreamcast", "game.cdi")).is_err());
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
        assert_eq!(resolver.resolve(&game).unwrap().path, core);
    }
}

#[test]
fn automatic_selection_skips_known_format_mismatches_but_not_archives_or_preferences() {
    let dir = tempfile::tempdir().unwrap();
    let first = install(dir.path(), "gambatte");
    let second = install(dir.path(), "sameboy");
    fs::write(
        first.with_extension("info"),
        "supported_extensions = \"gbc\"",
    )
    .unwrap();
    let choose = |name| {
        resolver(dir.path())
            .unwrap()
            .resolve(&game("gb", name))
            .unwrap()
            .path
    };
    assert_eq!(choose("Test.GB"), second);
    assert_eq!(choose("Test.gbc"), first);
    assert_eq!(choose("Test.gb.zst"), second);
    assert_eq!(choose("Test.gbc.zst"), first);
    assert_eq!(choose("Test.7Z"), first);
    assert_eq!(choose("Test.zip"), first);
    fs::write(
        dir.path().join("retroflux.toml"),
        "[systems]\ngb = 'gambatte'",
    )
    .unwrap();
    assert_eq!(choose("Test.gb"), first);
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
fn published_cores_take_priority_only_for_matching_formats() {
    let dir = tempfile::tempdir().unwrap();
    let resolver = resolver(dir.path()).unwrap();
    for (system, name, id, alternative) in [
        ("gbc", "Game.zip", "retroflux_gb", "gambatte"),
        ("gba", "Game.ZIP", "retroflux_gba", "mgba"),
        ("nes", "Game.zip", "retroflux_nes", "nestopia"),
        ("snes", "Game.zip", "retroflux_snes", "snes9x"),
        ("snes", "Other.7Z", "retroflux_snes", "snes9x"),
        ("megadrive", "Game.MD", "retroflux_md", "picodrive"),
        ("mastersystem", "Game.sms", "retroflux_md", "picodrive"),
        ("gamegear", "Game.gg", "retroflux_md", "picodrive"),
        ("dreamcast", "Game.CHD", "retroflux_dc", "flycast"),
    ] {
        install(dir.path(), alternative);
        let path = install(dir.path(), id);
        assert_eq!(resolver.resolve(&game(system, name)).unwrap().path, path);
    }
    for (system, name, id) in [
        ("nes", "Disk.fds", "nestopia"),
        ("snes", "Other.bml", "snes9x"),
        ("segacd", "Disc.cue", "picodrive"),
        ("dreamcast", "Set.m3u", "flycast"),
    ] {
        let path = install(dir.path(), id);
        assert_eq!(resolver.resolve(&game(system, name)).unwrap().path, path);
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
        ("genesis", "Game.md", "retroflux_md"),
        ("psx", "Disc.CHD", "retroflux_psx"),
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        ("psx", "Disc.cue", "retroflux_psx"),
        ("psx", "Disc.bin", "retroflux_psx"),
    ] {
        let path = install(&package, id);
        assert_eq!(resolver.resolve(&game(system, name)).unwrap().path, path);
    }
    install(&package, "pcsx_rearmed");
    assert!(resolver.resolve(&game("psx", "Game.pbp")).is_err());
    assert!(resolver.resolve(&game("nes", "Game.fds")).is_err());
}

#[test]
fn trusted_library_can_supply_xemu_without_a_desktop_bundle_pin() {
    let dir = tempfile::tempdir().unwrap();
    let path = install(dir.path(), "xemu");
    let resolver = resolver(dir.path()).unwrap();
    assert_eq!(
        resolver.resolve(&game("xbox", "Disc.xiso")).unwrap().path,
        path
    );
    assert!(resolver.resolve(&game("xbox360", "Disc.iso")).is_err());
}

#[test]
fn curated_card_formats_resolve_with_only_the_shipped_cores() {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::open(dir.path()).unwrap();
    let apk = root.path().join("apk");
    let desktop = root.path().join("desktop");
    fs::create_dir(&apk).unwrap();
    for line in include_str!("../../../../../tools/bundled-cores.lock")
        .lines()
        .skip(1)
    {
        let mut fields = line.split_ascii_whitespace();
        let (target, id) = (fields.next().unwrap(), fields.next().unwrap());
        match target {
            "android-arm64" => fs::write(apk.join(format!("lib{id}_libretro.so")), []).unwrap(),
            "macos-arm64" => {
                install(&desktop, id);
            }
            _ => panic!("unknown target {target}"),
        }
    }
    let package = Resolver::installed(&InstalledCores::Package(apk), &root).unwrap();
    let bundle =
        Resolver::installed(&InstalledCores::Bundled(desktop.join("Cores")), &root).unwrap();

    // Edition 03 folders and formats, including the planned PS2 shelf.
    // These inert files exercise selection, not emulation or firmware.
    for (system, file, expected) in [
        ("3do", "Game.chd", "opera"),
        ("atari2600", "Game.a26.zst", "stella"),
        ("atarilynx", "Game.lyx.zst", "handy"),
        ("dreamcast", "Game.chd", "retroflux_dc"),
        ("fbneo", "Game.zip", "fbneo"),
        ("gamegear", "Game.gg.zst", "retroflux_md"),
        ("gb", "Game.gb.zst", "retroflux_gb"),
        ("gba", "Game.gba.zst", "retroflux_gba"),
        ("gbc", "Game.gbc.zst", "retroflux_gb"),
        ("gc", "Game.rvz", "dolphin"),
        ("gc", "Game.m3u", "dolphin"),
        ("genesis", "Game.md.zst", "retroflux_md"),
        ("mastersystem", "Game.sms.zst", "retroflux_md"),
        ("n64", "Game.z64.zst", "parallel_n64"),
        ("nds", "Game.nds.zst", "melondsds"),
        ("neogeo", "Game.zip", "fbneo"),
        ("nes", "Game.nes.zst", "retroflux_nes"),
        ("ngpc", "Game.ngc.zst", "mednafen_ngp"),
        ("pcengine", "Game.pce.zst", "mednafen_pce"),
        ("pcenginecd", "Game.chd", "mednafen_pce"),
        ("pico8", "Game.p8.png", "retroflux_p8"),
        ("ps2", "Game.chd", "pcee2"),
        ("ps2", "Game.ciso", "pcsx2"),
        ("psp", "Game.chd", "ppsspp"),
        ("psx", "Game.chd", "retroflux_psx"),
        ("saturn", "Game.chd", "mednafen_saturn"),
        ("saturn", "Game.m3u", "mednafen_saturn"),
        ("sega32x", "Game.32x.zst", "picodrive"),
        ("segacd", "Game.chd", "genesis_plus_gx"),
        ("snes", "Game.sfc.zst", "retroflux_snes"),
        ("virtualboy", "Game.vb.zst", "mednafen_vb"),
        ("wonderswancolor", "Game.wsc.zst", "mednafen_wswan"),
    ] {
        let target = game(system, file);
        for resolver in [&package, &bundle] {
            assert_eq!(
                resolver.resolve(&target).unwrap().name,
                expected,
                "{system}/{file}"
            );
        }
    }

    for resolver in [&package, &bundle] {
        let disc = game("ps2", "Game.iso");
        assert_eq!(resolver.choices(&disc).unwrap(), ["pcee2", "pcsx2"]);
        resolver.choose(&disc, true, Some("pcsx2")).unwrap();
        assert_eq!(resolver.resolve(&disc).unwrap().name, "pcsx2");
    }

    // Even a file copied into the desktop bundle isn't an approved desktop pin.
    install(&desktop, "xemu");
    for name in ["Game.xiso", "Game.iso", "Game.chd"] {
        let disc = game("xbox", name);
        assert_eq!(package.resolve(&disc).unwrap().name, "xemu");
        assert!(bundle.resolve(&disc).is_err());
    }

    // DC v0.1.0 opens standalone CHDs, not the card's five playlists.
    for resolver in [&package, &bundle] {
        assert!(resolver.resolve(&game("dreamcast", "Set.m3u")).is_err());
    }

    // Android needs the software Beetle core for multi-disc PlayStation.
    let playlist = game("psx", "Set.m3u");
    for resolver in [&package, &bundle] {
        assert!(
            resolver
                .choices(&playlist)
                .unwrap()
                .iter()
                .any(|id| id == "mednafen_psx")
        );
        let expected = if cfg!(any(target_os = "macos", target_os = "linux")) {
            "retroflux_psx"
        } else {
            "mednafen_psx"
        };
        assert_eq!(resolver.resolve(&playlist).unwrap().name, expected);
    }
}

#[test]
fn apps_play_other_systems_with_the_emulators_they_ship() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let package = root.join("package");
    fs::create_dir(&package).unwrap();
    let install = |id: &str| {
        let path = package.join(format!("lib{id}_libretro.so"));
        fs::write(&path, []).unwrap();
        path
    };
    let app = Resolver::package(&package, &root);
    for (system, name, id) in [
        ("arcade", "game.zip", "mame2003_plus"),
        ("neogeo", "game.zip", "fbneo"),
        ("neogeocd", "Disc.chd", "neocd"),
        ("segacd", "Disc.chd", "genesis_plus_gx"),
        ("sega32x", "Game.32x", "picodrive"),
        ("pcengine", "Game.pce", "mednafen_pce"),
        ("supergrafx", "Game.sgx", "mednafen_pce"),
        ("ngpc", "Game.ngc", "mednafen_ngp"),
        ("wonderswan", "Game.ws", "mednafen_wswan"),
        ("virtualboy", "Game.vb", "mednafen_vb"),
        ("atarilynx", "Game.lnx", "handy"),
        ("pokemini", "Game.min", "pokemini"),
        ("atari2600", "Game.a26", "stella"),
        ("atari5200", "Game.a52", "a5200"),
        ("atari7800", "Game.a78", "prosystem"),
    ] {
        let path = install(id);
        assert_eq!(app.resolve(&game(system, name)).unwrap().path, path);
    }
    // Shipping it for Sega CD doesn't replace ours.
    let md = install("retroflux_md");
    let path = |name| app.resolve(&game("megadrive", name)).unwrap().path;
    assert_eq!(path("Game.md"), md);
    // A file that isn't in the list never runs, even from the package.
    install("snes9x");
    assert!(app.resolve(&game("snes", "Game.sfc")).is_err());
}

#[test]
fn root_defaults_precede_bundle_but_explicit_id_wins_across_directories() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let gb = game("gb", "Game.gb");
    let bundled = install(&root.join("package"), "retroflux_gb");
    let installed = install(root, "gambatte");
    let resolve = || resolver(root).unwrap().resolve(&gb).map(|c| c.path);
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
    symlink(path.parent().unwrap(), &resolver.sources[1].directory).unwrap();
    assert!(resolver.resolve(&pulse).is_err());
    fs::remove_file(&resolver.sources[1].directory).unwrap();
    fs::create_dir(&resolver.sources[1].directory).unwrap();
    symlink(
        &path,
        resolver.sources[1]
            .directory
            .join(path.file_name().unwrap()),
    )
    .unwrap();
    assert!(resolver.resolve(&pulse).is_err());
}

#[test]
fn only_probe_known_defaults_in_order_for_the_system() {
    let dir = tempfile::tempdir().unwrap();
    let resolver = resolver(dir.path()).unwrap();
    let gb = game("gb", "Game.zip");
    install(dir.path(), "gb");
    assert!(resolver.resolve(&gb).unwrap_err().contains("gambatte"));
    let fallback = install(dir.path(), "sameboy");
    assert_eq!(resolver.resolve(&gb).unwrap().path, fallback);
    let first = install(dir.path(), "gambatte");
    assert_eq!(resolver.resolve(&gb).unwrap().path, first);
    for system in ["gambatte", "Game Boy (gambatte)"] {
        assert!(
            resolver
                .resolve(&game(system, "Game.gb"))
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
    assert_eq!(resolver.resolve(game).unwrap().path, expected);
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
    for name in ["Saves", "States", ".retroflux", "BIOS"] {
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
                .resolve(&game)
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

#[test]
fn saved_selection_only_probes_the_requested_core() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let target = game("gb", "a.gb");
    let selected = install(root, "sameboy");
    let r = resolver(root).unwrap();
    r.choose(&target, true, Some("sameboy")).unwrap();
    let broken = selected.with_file_name(format!("gambatte_libretro{DLL_SUFFIX}"));
    fs::create_dir(&broken).unwrap();
    assert_eq!(r.resolve(&target).unwrap().path(), selected);
    r.choose(&target, false, Some("sameboy")).unwrap();
    assert!(r.choose(&target, false, Some("gambatte")).is_err());
    assert_eq!(r.resolve(&target).unwrap().path(), selected);
    fs::write(
        selected.with_extension("info"),
        "supported_extensions = gbc",
    )
    .unwrap();
    assert!(r.resolve(&target).unwrap_err().contains("unavailable"));
}

#[test]
fn core_ids_ignore_platform_file_names() {
    for (file, id) in [
        ("retroflux_gb_libretro.dylib", "retroflux_gb"),
        ("libretroflux_gb_libretro.so", "retroflux_gb"),
        ("custom.so", "custom"),
    ] {
        assert_eq!(super::super::core_id(Path::new(file)), id);
    }
}
