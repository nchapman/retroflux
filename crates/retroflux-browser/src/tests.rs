use super::*;

fn page(listing: Listing) -> Page {
    Page {
        location: Location::Root,
        index: 0,
        listing,
    }
}

#[test]
fn backing_out_drops_the_pending_result_not_the_parent() {
    let temp = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let mut browser = Browser {
        parents: vec![page(Listing::Ready(vec![]))],
        page: page(Listing::Reading),
        pending: Some(rx),
        ..start(temp.path())
    };
    assert!(!browser.update());
    browser.back();
    tx.send(Err(io::ErrorKind::NotFound.into())).unwrap();
    assert!(!browser.update());
    assert!(!browser.loading());
    assert!(!browser.can_go_back());
    assert!(matches!(browser.listing(), Listing::Ready(entries) if entries.is_empty()));
}

#[test]
fn a_new_folder_waits_for_an_abandoned_read_without_blocking_navigation() {
    let temp = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    games(temp.path(), "gb", &["Next.gb"]);
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    browser.open(0, false);
    let mut browser = Browser {
        page: page(Listing::Reading),
        pending: Some(rx),
        ..browser
    };
    browser.back();
    browser.open(0, false);
    assert!(!browser.update());
    assert!(matches!(browser.listing(), Listing::Queued));
    // Still tracking the original operation: no second worker may start yet.
    assert!(tx.send(Err(io::ErrorKind::NotFound.into())).is_ok());
    browser.update();
    assert!(matches!(browser.listing(), Listing::Reading));
    browser.back();
    assert!(!browser.loading());
}

#[test]
fn failed_reads_report_the_error_instead_of_an_empty_listing() {
    let temp = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let mut browser = Browser {
        parents: vec![],
        page: page(Listing::Reading),
        pending: Some(rx),
        ..start(temp.path())
    };
    tx.send(Err(io::ErrorKind::PermissionDenied.into()))
        .unwrap();
    assert!(browser.update());
    assert!(matches!(
        browser.listing(),
        Listing::Failed(io::ErrorKind::PermissionDenied)
    ));
}

const EXTENSIONS: &[&str] = &["gb", "chd", "m3u"];

fn start(base: &Path) -> Browser {
    Browser::new(
        base.join("roms"),
        base.to_owned(),
        EXTENSIONS,
        ListingOptions::default(),
    )
}

fn wait_for_page(browser: &mut Browser) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !browser.update() {
        assert!(std::time::Instant::now() < deadline, "listing timed out");
        thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn enter(browser: &mut Browser, index: usize) {
    let depth = browser.depth();
    assert!(browser.open(index, false).is_none());
    wait_for_page(browser);
    assert_eq!(browser.depth(), depth + 1);
    assert!(matches!(browser.listing(), Listing::Ready(_)));
}

fn games(base: &Path, system: &str, names: &[&str]) -> PathBuf {
    let folder = base.join("roms").join(system);
    std::fs::create_dir_all(&folder).unwrap();
    for name in names {
        std::fs::write(folder.join(name), []).unwrap();
    }
    folder
}

#[test]
fn only_games_matching_both_system_and_host_can_launch() {
    let temp = tempfile::tempdir().unwrap();
    let system = games(temp.path(), "gb", &["A.GB", "B.chd", "C.gbc"]);
    std::fs::write(temp.path().join("roms/loose.gb"), []).unwrap();
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    assert!(matches!(browser.listing(), Listing::Ready(entries) if entries.len() == 1));
    enter(&mut browser, 0);
    let game = browser.open(0, true).unwrap();
    assert_eq!(game.path, system.join("A.GB"));
    assert_eq!(browser.system_label(&game), "Nintendo Game Boy");
    assert!(browser.open(1, true).is_none());
}

#[test]
fn selecting_without_layout_tracks_the_same_game_through_a_pending_favorite_save() {
    let temp = tempfile::tempdir().unwrap();
    let system = games(temp.path(), "gb", &["A.gb", "B.gb"]);
    let mut browser = start(temp.path());
    assert!(!browser.select(1));
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    browser.toggle_favorite();
    assert!(browser.select(1));
    wait_for_page(&mut browser);
    assert_eq!(browser.index(), 1);
    assert_eq!(browser.favorite_selected(), Some(false));
    assert_eq!(
        browser.open(browser.index(), true).unwrap().path,
        system.join("B.gb")
    );
    assert!(browser.select(0));
    assert_eq!(browser.favorite_selected(), Some(true));
    browser.back();
    assert_eq!(browser.index(), 0);
}

#[test]
fn show_discs_keeps_direct_launch_and_favorites_available_beside_the_playlist() {
    let dir = tempfile::tempdir().unwrap();
    let system = dir.path().join("roms/Console (test)");
    std::fs::create_dir_all(&system).unwrap();
    std::fs::write(system.join("A.chd"), []).unwrap();
    std::fs::write(system.join("B.chd"), []).unwrap();
    std::fs::write(system.join("Set.m3u"), "A.chd\nB.chd\n").unwrap();

    let mut browser = Browser::new(
        dir.path().join("roms"),
        dir.path().to_owned(),
        EXTENSIONS,
        ListingOptions {
            show_discs: true,
            ..Default::default()
        },
    );
    wait_for_page(&mut browser);
    browser.open(0, false);
    wait_for_page(&mut browser);
    let disc = browser.open(0, true).unwrap();
    assert_eq!(disc.path, system.join("A.chd"));
    assert_eq!(browser.system_label(&disc), "Console (test)");
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(browser.open(2, true).unwrap().path, system.join("Set.m3u"));
    drop(browser);

    let mut browser = start(dir.path());
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true).unwrap().path, system.join("Set.m3u"));
    assert!(browser.open(1, true).is_none());
    browser.back();
    browser.open(1, false);
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true).unwrap().path, disc.path);
}

#[test]
fn startup_unavailable_storage_warns_about_history_without_blocking_browsing() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb"]);
    std::fs::write(base.join(".retroflux"), []).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::LocalUnavailable));
    enter(&mut browser, 0);
    assert_eq!(browser.open(0, true).unwrap().name, "A");
}

#[test]
fn startup_history_writer_reports_failure_without_losing_zoom() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    std::fs::create_dir(base.join("roms")).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    std::fs::write(base.join(".retroflux"), []).unwrap();
    browser.set_zoom(120);
    assert!(browser.polling_history());
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::ZoomSave));
    assert_eq!(browser.zoom(), Some(120));
}

#[test]
fn recents_are_bounded_and_missing_games_do_not_block_the_list() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let system = games(base, "gb", &[]);
    for i in 0..25 {
        std::fs::write(system.join(format!("{i:02}.gb")), []).unwrap();
    }
    let mut browser = start(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    for i in 0..25 {
        assert!(browser.open(i, true).is_some());
        browser.played();
    }
    drop(browser);
    std::fs::remove_file(system.join("23.gb")).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    browser.back();
    enter(&mut browser, 0);
    assert_eq!(browser.open(0, true).unwrap().name, "24");
    assert_eq!(browser.open(1, true).unwrap().name, "22");
    assert_eq!(browser.open(22, true).unwrap().name, "01");
    assert!(browser.open(23, true).is_none());
}

#[test]
fn unreadable_favorites_warn_without_blocking_browsing_or_overwriting_the_file() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb"]);
    let root = base.join("roms");
    let file = history::LocalDir::new(&root, base, &base.join("ES-DE"))
        .unwrap()
        .path("favorites");
    std::fs::create_dir(file.parent().unwrap()).unwrap();
    std::fs::write(&file, [0xff]).unwrap();

    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::FavoritesUnavailable));
    enter(&mut browser, 0);
    assert_eq!(browser.open(0, true).unwrap().name, "A");
    browser.toggle_favorite();
    assert!(!browser.loading());
    assert_eq!(std::fs::read(file).unwrap(), [0xff]);
}

#[test]
fn failed_favorite_write_keeps_the_existing_listing() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb"]);
    let root = base.join("roms");
    let mut browser = start(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    std::fs::create_dir_all(
        history::LocalDir::new(&root, base, &base.join("ES-DE"))
            .unwrap()
            .path("favorites"),
    )
    .unwrap();
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::FavoritesSave));
    assert_eq!(browser.favorite_selected(), Some(false));
    assert!(matches!(browser.page.selected(), Some(Entry::Game(game)) if game.name == "A"));
}

#[test]
fn stale_and_unreadable_breadcrumbs_stop_at_the_last_readable_parent() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let folder = base.join("roms/System/Series");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("A.gb"), []).unwrap();
    std::fs::write(base.join("roms/System/B.gb"), []).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    browser.open(0, false);
    wait_for_page(&mut browser);
    browser.open(0, false);
    drop(browser);

    std::fs::remove_dir_all(&folder).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.depth(), 1);
    assert!(matches!(browser.listing(), Listing::Ready(entries) if entries.len() == 1));
    drop(browser);

    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("A.gb"), []).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.depth(), 2);
    std::fs::remove_dir_all(&folder).unwrap();
    wait_for_page(&mut browser);
    assert_eq!(browser.depth(), 1);
    assert!(matches!(browser.listing(), Listing::Ready(entries) if !entries.is_empty()));
}

#[test]
fn never_write_history_inside_the_library() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb"]);
    let root = base.join("roms");
    let mut browser = Browser::new(
        root.clone(),
        root.clone(),
        EXTENSIONS,
        ListingOptions::default(),
    );
    wait_for_page(&mut browser);
    browser.open(0, false);
    drop(browser);
    assert!(!root.join(".retroflux").exists());

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&root, base.join(".retroflux")).unwrap();
        let mut browser = start(base);
        wait_for_page(&mut browser);
        browser.open(0, false);
        drop(browser);
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
    }
}

#[test]
fn back_cancels_the_remaining_restore_even_if_the_same_folder_is_reopened() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "System/Series", &["A.gb"]);
    let mut browser = start(base);
    wait_for_page(&mut browser);
    browser.open(0, false);
    wait_for_page(&mut browser);
    browser.open(0, false);
    drop(browser);

    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert!(browser.loading());
    browser.update();
    browser.back();
    assert!(!browser.loading());
    browser.open(0, false);
    wait_for_page(&mut browser);
    assert!(!browser.loading());
    assert_eq!(browser.depth(), 1);
}

#[test]
fn custom_extensions_and_local_base_are_independent_of_the_library() {
    let files = tempfile::tempdir().unwrap();
    let base = tempfile::tempdir().unwrap();
    let root = files.path().join("roms");
    games(files.path(), "Custom", &["A.gb", "B.CUSTOM"]);
    let new = || {
        Browser::new(
            root.clone(),
            base.path().to_owned(),
            &["custom"],
            ListingOptions::default(),
        )
    };
    let mut browser = new();
    browser.set_zoom(10);
    wait_for_page(&mut browser);
    assert_eq!(browser.zoom(), Some(75));
    enter(&mut browser, 0);
    assert_eq!(browser.open(0, true).unwrap().name, "B");
    assert!(browser.open(1, true).is_none());
    browser.set_zoom(999);
    assert_eq!(browser.zoom(), Some(125));
    browser.set_zoom(113);
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    drop(browser);
    assert!(base.path().join(".retroflux").is_dir());
    assert!(!files.path().join(".retroflux").exists());
    let mut browser = new();
    wait_for_page(&mut browser);
    assert_eq!(browser.zoom(), Some(110));
    wait_for_page(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(true));
    browser.back();
    enter(&mut browser, 1);
    assert_eq!(browser.open(0, true).unwrap().name, "B");
}

#[test]
fn navigation_survives_restart_but_corrupt_state_and_other_roots_are_ignored() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    for root in ["roms", "other"] {
        for name in ["A", "B"] {
            let folder = base.join(root).join(name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("game.gb"), []).unwrap();
        }
    }
    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(browser.index(), 0);
    assert!(!browser.select(2));
    assert!(browser.select(1));
    assert_eq!(browser.index(), 1);
    drop(browser);
    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(browser.index(), 1);
    drop(browser);

    let mut other = Browser::new(
        base.join("other"),
        base.to_owned(),
        EXTENSIONS,
        ListingOptions::default(),
    );
    wait_for_page(&mut other);
    assert_eq!(other.index(), 0);
    let state = std::fs::read_dir(base.join(".retroflux"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(state, "../other/B.gb").unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(browser.index(), 0);
    assert!(!browser.can_go_back());
}

fn es_de(base: &Path) -> Browser {
    Browser::new(
        base.join("roms"),
        base.to_owned(),
        EXTENSIONS,
        ListingOptions {
            data_dir: Some(base.join("custom-data")),
            ..Default::default()
        },
    )
}

fn gamelist(base: &Path, contents: &str) -> PathBuf {
    let dir = base.join("custom-data/gamelists/gb");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("gamelist.xml");
    std::fs::write(&path, format!("<gameList>{contents}</gameList>")).unwrap();
    path
}

#[test]
fn imported_favorites_are_discovered_when_opened_not_at_startup() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb"]);
    gamelist(base, "");
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    gamelist(
        base,
        "<game><path>./A.gb</path><favorite>true</favorite></game>",
    );
    enter(&mut browser, 1);
    assert_eq!(browser.location(), &Location::Favorites);
    assert_eq!(browser.open(0, true).unwrap().name, "A");
}

#[test]
fn imported_favorites_can_be_removed_locally_without_copying_the_gamelist() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb", "B.gb", "C.gb"]);
    let first = "<game><path>./A.gb</path><favorite>true</favorite></game>";
    let second = "<game><path>./B.gb</path><favorite>true</favorite></game>";
    let path = gamelist(base, &format!("{first}{second}"));
    let original = std::fs::read(&path).unwrap();
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 1);
    assert_eq!(browser.location(), &Location::Favorites);
    assert_eq!(browser.open(0, true).unwrap().name, "A");
    assert_eq!(browser.favorite_selected(), Some(true));
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true).unwrap().name, "B");
    browser.back();
    enter(&mut browser, 0);
    assert_eq!(browser.favorite_selected(), Some(false));
    assert!(browser.select(2));
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    drop(browser);
    assert_eq!(std::fs::read(path).unwrap(), original);

    // A local exclusion wins, C is locally added, and B follows ES-DE.
    gamelist(base, first);
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(true));
    browser.back();
    enter(&mut browser, 1);
    assert_eq!(browser.open(0, true).unwrap().name, "C");
    assert!(browser.open(1, true).is_none());
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(browser.location(), &Location::Root);
    assert!(matches!(browser.listing(), Listing::Ready(entries) if entries.len() == 2));
}

#[test]
fn imported_favorites_are_readable_with_unavailable_local_storage() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb"]);
    gamelist(
        base,
        "<game><path>./A.gb</path><favorite>true</favorite></game>",
    );
    let data = base.join("custom-data");
    let mut browser = Browser::new(
        base.join("roms"),
        data.clone(),
        EXTENSIONS,
        ListingOptions {
            data_dir: Some(data.clone()),
            ..Default::default()
        },
    );
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::LocalUnavailable));
    enter(&mut browser, 1);
    assert_eq!(browser.location(), &Location::Favorites);
    assert_eq!(browser.favorite_selected(), Some(true));
    browser.toggle_favorite();
    assert_eq!(browser.notice(), Some(Notice::FavoritesUnavailable));
    assert!(!browser.loading());
    drop(browser);
    assert!(!data.join(".retroflux").exists());
}

#[test]
fn restored_folder_and_game_follow_physical_paths_after_metadata_changes() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let dir = games(base, "gb/Series", &["A.gb", "B.gb"]);
    gamelist(
        base,
        "<folder><path>./Series</path><name>Old</name></folder>",
    );
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    enter(&mut browser, 0);
    assert!(browser.select(1));
    drop(browser);

    gamelist(
        base,
        "<folder><path>./Series</path><name>New</name></folder>
        <game><path>./Series/B.gb</path><name>Renamed</name></game>",
    );
    let mut browser = es_de(base);
    for _ in 0..3 {
        wait_for_page(&mut browser);
    }
    assert!(matches!(browser.location(), Location::Folder(folder) if folder.name == "New"));
    let game = browser.open(browser.index(), true).unwrap();
    assert_eq!(game.path, dir.join("B.gb"));
    assert_eq!(game.name, "Renamed");
}

#[test]
fn custom_collection_opens_details_and_launches_the_discovered_game() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let system = games(base, "gb", &["A.gb"]);
    let lists = base.join("custom-data/collections");
    std::fs::create_dir_all(&lists).unwrap();
    std::fs::write(lists.join("custom-Weekend.cfg"), "%ROMPATH%/gb/A.gb\n").unwrap();
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    assert_eq!(browser.location(), &Location::Collections);
    enter(&mut browser, 0);
    assert!(matches!(browser.location(), Location::Playlist(list) if list.name == "Weekend"));
    assert!(browser.open(0, false).is_none());
    assert_eq!(browser.details().unwrap().path, system.join("A.gb"));
    browser.back();
    assert!(browser.details().is_none());
    let game = browser.open(0, true).unwrap();
    assert_eq!(browser.system_label(&game), "Nintendo Game Boy");
    assert_eq!(game.path, system.join("A.gb"));
}

mod virtual_pages;
