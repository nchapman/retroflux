use super::*;

#[test]
fn lists_only_read_custom_cfgs_and_resolve_visible_games_inside_the_root() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(
        home.path(),
        &[
            "gb/A.gb",
            "gb/Aux.gb",
            "gb/B.gb",
            "gb/Hidden/C.gb",
            "gb/D.gb",
            "gb/.dot.gb",
            "gb/Foreign.nes",
            "gb/Skip/noload.txt",
            "gb/Skip/E.gb",
            "Outside.gb",
        ],
    );
    gamelist(home.path(), "<game><path>./A.gb</path><favorite>true</favorite><collectionsortname>Zulu</collectionsortname></game>
        <game><path>./Aux.gb</path><nogamecount>true</nogamecount></game>
        <folder><path>./Hidden</path><hidden>true</hidden></folder>
        <game><path>./D.gb</path><hidden>true</hidden></game>");
    let dir = home.path().join("ES-DE/collections");
    files(
        &dir,
        &["custom-.cfg", "custom-Test.cfg", "custom-X.txt", "raw.cfg"],
    );
    fs::write(dir.join("custom-Test.cfg"), format!("\u{feff}%ROMPATH%/gb/A.gb\r\n{}\r\n%ROMPATH%/gb/Hidden/C.gb\n%ROMPATH%/gb/D.gb\n%ROMPATH%/gb/.dot.gb\n%ROMPATH%/gb/Skip/E.gb\n%ROMPATH%/gb/Foreign.nes\n%ROMPATH%/gb/Aux.gb\n%ROMPATH%/gb/../Outside.gb\n%ROMPATH%/gb/Missing.gb\n%ROMPATH%/gb/A.gb\n", catalog.root.join("gb/B.gb").display())).unwrap();
    let lists = catalog.discover_collections().unwrap();
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0].name, "Test");
    let games = catalog.read_collection(&lists[0], &["gb", "nes"]).unwrap();
    assert_eq!(
        games.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
        ["B", "A"]
    );
    assert_eq!(
        catalog
            .favorites(&["gb"])
            .unwrap()
            .into_iter()
            .map(|game| game.path)
            .collect::<Vec<_>>(),
        [catalog.root.join("gb/A.gb")]
    );
}

#[test]
fn resolving_a_stale_collection_after_removing_the_root_skips_missing_games() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    fs::remove_dir_all(&catalog.root).unwrap();
    let report = catalog
        .resolve_report(&["gb/A.gb".into()], &["gb"], false)
        .unwrap();
    assert!(report.games.is_empty());
}

#[test]
fn input_order_survives_system_grouping_and_missing_or_duplicate_paths() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb", "nes/B.nes", "gb/C.gb"]);
    let paths = [
        "gb/C.gb",
        "nes/B.nes",
        "gb/missing.gb",
        "gb/A.gb",
        "gb/C.gb",
        "../A.gb",
        "loose.gb",
    ]
    .map(PathBuf::from);
    let names = |sorted| {
        catalog
            .resolve(&paths, &["*"], sorted)
            .unwrap()
            .into_iter()
            .map(|g| g.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(false), ["C", "B", "A"]);
    assert_eq!(names(true), ["A", "B", "C"]);
}

#[cfg(unix)]
#[test]
fn links_never_authorize_collection_rom_or_gamelist_reads() {
    use std::os::unix::fs::symlink;
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let external = home.path().join("elsewhere");
    files(&external, &["X.gb", "custom-Sneaky.cfg", "gb/gamelist.xml"]);
    fs::write(external.join("gb/gamelist.xml"), "<malformed>").unwrap();
    fs::create_dir(&catalog.data).unwrap();
    for link in ["collections", "gamelists"] {
        symlink(&external, catalog.data.join(link)).unwrap();
    }
    symlink(&external, catalog.root.join("gb/sub")).unwrap();
    symlink(&external, catalog.root.join("other")).unwrap();
    symlink(external.join("X.gb"), catalog.root.join("gb/Link.gb")).unwrap();
    assert!(catalog.discover_collections().unwrap().is_empty());
    let paths = ["gb/sub/X.gb", "other/X.gb", "gb/Link.gb", "gb/A.gb"].map(PathBuf::from);
    let games = catalog.resolve(&paths, &["gb"], false).unwrap();
    assert_eq!(games.len(), 1);
    assert_eq!(games[0].name, "A");
}

#[test]
fn non_games_keep_the_favorite_flag_but_are_excluded_from_virtual_pages() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    gamelist(
        home.path(),
        "<game><path>./A.gb</path><favorite>true</favorite><nogamecount>true</nogamecount>
            <playcount>1</playcount><lastplayed>20250101T000000</lastplayed></game>",
    );
    let games = catalog
        .resolve(&["gb/A.gb".into()], &["gb"], false)
        .unwrap();
    assert!(games[0].is_favorite());
    assert!(catalog.favorites(&["gb"]).unwrap().is_empty());
    assert!(catalog.recent_report(&["gb"], 10).unwrap().games.is_empty());
}

#[test]
fn imported_recents_limit_visible_games_across_systems_newest_first() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(
        home.path(),
        &[
            "gb/A.gb",
            "gb/B.gb",
            "gb/C.gb",
            "gb/Cleared.gb",
            "gb/Hidden.gb",
            "gb/Secret/D.gb",
            "gb/Disabled/noload.txt",
            "gb/Disabled/E.gb",
            "nes/Z.nes",
        ],
    );
    gamelist(home.path(), "
        <game><path>./A.gb</path><playcount>1</playcount><lastplayed>20240101T000000</lastplayed></game>
        <game><path>./B.gb</path><playcount>1</playcount><lastplayed>20250101T000001</lastplayed></game>
        <game><path>./C.gb</path><playcount>1</playcount><lastplayed>20250101T000001</lastplayed></game>
        <game><path>./Cleared.gb</path><playcount>4</playcount><lastplayed>0</lastplayed></game>
        <game><path>./Missing.gb</path><playcount>1</playcount><lastplayed>20260101T000000</lastplayed></game>
        <game><path>./Hidden.gb</path><hidden>true</hidden><playcount>1</playcount><lastplayed>20260101T000000</lastplayed></game>
        <folder><path>./Secret</path><hidden>true</hidden></folder>
        <game><path>./Secret/D.gb</path><playcount>1</playcount><lastplayed>20260101T000000</lastplayed></game>
        <game><path>./Disabled/E.gb</path><playcount>1</playcount><lastplayed>20260101T000000</lastplayed></game>");
    let nes = catalog.data.join("gamelists/nes");
    fs::create_dir_all(&nes).unwrap();
    fs::write(
        nes.join("gamelist.xml"),
        "<gameList><game><path>./Z.nes</path>
        <playcount>1</playcount><lastplayed>20250101T000002</lastplayed></game></gameList>",
    )
    .unwrap();
    let names = |extensions: &[&str], limit| {
        let read = catalog.recent_report(extensions, limit).unwrap();
        assert_eq!(read.skipped_systems, 0);
        read.games.into_iter().map(|g| g.name).collect::<Vec<_>>()
    };
    assert!(names(&["*"], 0).is_empty());
    assert_eq!(names(&["*"], 2), ["Z", "B"]);
    assert_eq!(names(&["*"], 10), ["Z", "B", "C", "A", "Cleared"]);
    assert_eq!(names(&["gb"], 10), ["B", "C", "A", "Cleared"]);
}

#[test]
fn virtual_pages_skip_unreadable_systems() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb", "nes/B.nes", "snes/C.sfc"]);
    gamelist(
        home.path(),
        "<game><path>./A.gb</path><favorite>true</favorite><playcount>1</playcount><lastplayed>20250101T000000</lastplayed></game>",
    );
    files(
        &catalog.data,
        &[
            "gamelists/nes/gamelist.xml",
            "gamelists/snes/gamelist.xml",
            "collections/custom-Mixed.cfg",
        ],
    );
    fs::write(catalog.data.join("gamelists/nes/gamelist.xml"), "<broken>").unwrap();
    fs::File::create(catalog.data.join("gamelists/snes/gamelist.xml"))
        .unwrap()
        .set_len(96 * 1024 * 1024 + 1)
        .unwrap();
    let list = catalog.discover_collections().unwrap().pop().unwrap();
    fs::write(
        &list.path,
        "%ROMPATH%/nes/B.nes\n%ROMPATH%/gb/A.gb\n%ROMPATH%/snes/C.sfc\n",
    )
    .unwrap();
    let paths = ["nes/B.nes", "gb/A.gb", "snes/C.sfc"].map(PathBuf::from);
    for result in [
        catalog.favorites_report(&["*"]),
        catalog.recent_report(&["*"], 10),
        catalog.resolve_report(&paths, &["*"], false),
        catalog.read_collection_report(&list, &["*"]),
    ] {
        let read = result.unwrap();
        assert_eq!(read.skipped_systems, 2);
        assert_eq!(read.games.len(), 1);
        assert_eq!(read.games[0].name, "A");
    }
    for entry in catalog.read_root(&["*"]).unwrap() {
        let folder = folder(&entry);
        if folder.system.id != "gb" {
            assert_eq!(
                catalog.read_folder(folder, &["*"]).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }
}

#[test]
fn collections_require_physical_spelling_from_system_to_playlist() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(
        home.path(),
        &["psx/Set/Game.m3u", "psx/Hidden/Disc.m3u", "psx/Secret.m3u"],
    );
    let dir = catalog.data.join("gamelists/psx");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("gamelist.xml"),
        "<gameList>
        <game><path>./Set/Game.m3u</path><name>Title</name></game>
        <folder><path>./Hidden</path><hidden>true</hidden></folder>
        <game><path>./Secret.m3u</path><hidden>true</hidden></game>
        <game><path>./Set/game.m3u</path><favorite>true</favorite><playcount>1</playcount></game>
        </gameList>",
    )
    .unwrap();
    let paths = [
        "PSX/Set/Game.m3u",
        "psx/set/Game.m3u",
        "psx/Set/game.m3u",
        "psx/hidden/Disc.m3u",
        "psx/secret.m3u",
        "psx/Set/./Game.m3u",
        "psx/Set/Game.m3u",
    ]
    .map(PathBuf::from);
    let games = catalog.resolve(&paths, &["m3u"], false).unwrap();
    assert_eq!(games.len(), 1);
    assert_eq!(games[0].name, "Title");
    assert_eq!(
        games[0].path.as_os_str(),
        catalog
            .root
            .join("psx")
            .join("Set")
            .join("Game.m3u")
            .as_os_str()
    );
    assert!(catalog.favorites(&["m3u"]).unwrap().is_empty());
    assert!(
        catalog
            .recent_report(&["m3u"], 10)
            .unwrap()
            .games
            .is_empty()
    );
}

#[test]
fn recents_use_numeric_play_counts_without_rewriting_imported_text() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb", "gb/B.gb", "gb/C.gb"]);
    gamelist(
        home.path(),
        "
        <game><path>./A.gb</path><playcount>000</playcount></game>
        <game><path>./B.gb</path><playcount>oops</playcount></game>
        <game><path>./C.gb</path><playcount>007</playcount></game>",
    );
    let games = catalog
        .games(&["gb"])
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    for (game, (raw, count)) in games.iter().zip([("000", 0), ("oops", 0), ("007", 7)]) {
        assert_eq!(game.metadata.get("playcount"), Some(raw));
        assert_eq!(game.play_count(), count);
    }
    assert_eq!(
        catalog.recent_report(&["gb"], 10).unwrap().games,
        games[2..]
    );
}
