use super::*;

fn page(listing: Listing) -> Page {
    Page {
        listing,
        ..Page::new(Location::Root)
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
fn drained_listing_does_not_schedule_an_empty_turn() {
    let temp = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let mut browser = Browser {
        page: page(Listing::Reading),
        pending: Some(rx),
        ..start(temp.path())
    };
    let (wake, turns) = mpsc::channel();
    browser.set_waker(move || wake.send(()).unwrap());
    turns.try_recv().unwrap();
    tx.send(Err(io::ErrorKind::PermissionDenied.into()))
        .unwrap();
    let mut updates = Vec::new();
    browser.drain_updates(|_, update| updates.push(update));
    assert_eq!(updates, [Update::Listing]);
    assert!(turns.try_recv().is_err());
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
    assert!(matches!(browser.listing(), Listing::Ready(entries) if entries.len() == 2));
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
fn a_direct_disc_favorite_still_opens_the_image_after_adding_a_playlist() {
    let dir = tempfile::tempdir().unwrap();
    let system = dir.path().join("roms/Console (test)");
    std::fs::create_dir_all(&system).unwrap();
    std::fs::write(system.join("A.chd"), []).unwrap();
    std::fs::write(system.join("B.chd"), []).unwrap();
    let mut browser = start(dir.path());
    wait_for_page(&mut browser);
    browser.open(0, false);
    wait_for_page(&mut browser);
    let disc = browser.open(0, true).unwrap();
    assert_eq!(disc.path, system.join("A.chd"));
    assert_eq!(browser.system_label(&disc), "Console (test)");
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    drop(browser);

    std::fs::write(system.join("Set.m3u"), "A.chd\nB.chd\n").unwrap();

    let mut browser = start(dir.path());
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true).unwrap().path, system.join("Set.m3u"));
    assert!(browser.open(1, true).is_none());
    browser.back();
    browser.open(2, false);
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true).unwrap().path, disc.path);
}

#[test]
fn managed_favorites_and_recent_keep_the_disc_after_adding_a_playlist() {
    let home = tempfile::tempdir().unwrap();
    let base = home.path();
    let system = games(base, "psx", &["A.chd", "B.chd"]);
    let start = || {
        let mut browser = Browser::managed(
            base.join("roms"),
            base.into(),
            EXTENSIONS,
            Default::default(),
        );
        wait_for_page(&mut browser);
        assert!(browser.manages_catalog());
        browser
    };
    let mut browser = start();
    enter(&mut browser, 0);
    let disc = browser.open(0, true).unwrap();
    assert_eq!(disc.path, system.join("A.chd"));
    browser.toggle_favorite();
    browser.played();
    browser.back();
    browser.shutdown().unwrap();

    std::fs::write(system.join("Set.m3u"), "A.chd\nB.chd\n").unwrap();
    let mut browser = start();
    for (index, location, name) in [
        (3, Location::AllGames, "Set.m3u"),
        (2, Location::Favorites, "A.chd"),
        (0, Location::Recent, "A.chd"),
    ] {
        browser.open(index, false);
        wait_for_page(&mut browser);
        assert_eq!(browser.location(), &location);
        assert!(matches!(browser.listing(), Listing::Window(_)));
        assert_eq!(browser.listing().count(), Some(1), "{location:?}");
        let game = browser.open(0, true).unwrap();
        assert_eq!(game.path, system.join(name));
        assert_eq!(game.is_favorite(), game.path == disc.path);
        assert_eq!(game.play_count(), u64::from(game.path == disc.path));
        browser.back();
    }
    browser.shutdown().unwrap();
}

#[test]
fn startup_unavailable_storage_warns_about_history_without_blocking_browsing() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb"]);
    std::fs::write(base.join(".retroflux"), []).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::HistoryUnavailable));
    enter(&mut browser, 0);
    assert_eq!(browser.open(0, true).unwrap().name, "A");
}

#[test]
fn ignored_navigation_preserves_the_visible_storage_warning() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb"]);
    std::fs::write(temp.path().join(".retroflux"), []).unwrap();
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::HistoryUnavailable));

    assert!(!browser.jump_group(false));
    assert_eq!(browser.notice(), Some(Notice::HistoryUnavailable));
    assert!(browser.open(usize::MAX, true).is_none());
    assert_eq!(browser.notice(), Some(Notice::HistoryUnavailable));
    browser.back();
    assert_eq!(browser.notice(), Some(Notice::HistoryUnavailable));

    assert!(browser.select(1));
    assert_eq!(browser.notice(), None);
}

#[test]
fn root_reload_restores_the_latest_unflushed_cursor() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb"]);
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    assert!(browser.select(1));
    browser.reload();
    wait_for_page(&mut browser);
    assert_eq!(browser.index(), 1);
}

#[test]
fn flushed_cursor_failure_is_reported_without_another_move() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb"]);
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    std::fs::write(temp.path().join(".retroflux"), []).unwrap();
    assert!(browser.select(1));
    browser.flush_navigation();
    assert!(browser.polling_history());
    assert!(browser.history_deadline().is_some());
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::NavigationSave));
    assert!(browser.history_deadline().is_none());
    assert!(!browser.polling_history());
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
    for i in 0..52 {
        std::fs::write(system.join(format!("{i:02}.gb")), []).unwrap();
    }
    let data = base.join("ES-DE/gamelists/gb");
    std::fs::create_dir_all(&data).unwrap();
    let entries: String = (0..52).map(|i| format!("<game><path>./{i:02}.gb</path><playcount>1</playcount><lastplayed>20251101T1200{i:02}</lastplayed></game>")).collect();
    std::fs::write(
        data.join("gamelist.xml"),
        format!("<gameList>{entries}</gameList>"),
    )
    .unwrap();
    std::fs::remove_file(system.join("49.gb")).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    assert_eq!(browser.open(0, true).unwrap().name, "51");
    assert_eq!(browser.open(1, true).unwrap().name, "50");
    assert_eq!(browser.open(49, true).unwrap().name, "01");
    assert!(browser.open(50, true).is_none());
}

#[test]
fn failed_favorite_write_keeps_the_existing_listing() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb"]);
    let mut browser = start(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    let path = base.join("ES-DE/gamelists/gb/gamelist.xml");
    std::fs::create_dir_all(&path).unwrap();
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::FavoritesSave));
    assert_eq!(browser.favorite_selected(), Some(false));
    assert!(matches!(browser.page.selected(), Some(Entry::Game(game)) if game.name == "A"));

    // A failed immediate edit must not survive in the in-memory catalog.
    std::fs::remove_dir(&path).unwrap();
    browser.reload();
    wait_for_page(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(false));
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(true));
    assert!(
        std::fs::read_to_string(path)
            .unwrap()
            .contains("<favorite>true</favorite>")
    );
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
    enter(&mut browser, 2);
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
    assert!(!browser.select(3));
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
    enter(&mut browser, 2);
    assert_eq!(browser.location(), &Location::Favorites);
    assert_eq!(browser.open(0, true).unwrap().name, "A");
}

#[test]
fn imported_favorites_are_updated_in_place_and_follow_later_external_edits() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb", "B.gb", "C.gb"]);
    let first = "<game><path>./A.gb</path><favorite>true</favorite></game>";
    let second = "<game><path>./B.gb</path><favorite>true</favorite></game>";
    let path = gamelist(base, &format!("{first}{second}"));
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 2);
    assert_eq!(browser.location(), &Location::Favorites);
    assert_eq!(browser.open(0, true).unwrap().name, "A");
    assert_eq!(browser.favorite_selected(), Some(true));
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true).unwrap().name, "B");
    browser.back();
    enter(&mut browser, 1);
    assert_eq!(browser.favorite_selected(), Some(false));
    assert!(browser.select(2));
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    // An ad-hoc browser publishes before reporting success, not at shutdown.
    assert!(!browser.catalog.defers_publication());
    assert!(!browser.catalog.publication_pending().unwrap());
    let saved = std::fs::read_to_string(path).unwrap();
    assert!(!saved.contains("./A.gb"));
    assert!(saved.contains(second) && saved.contains("./C.gb"));
    browser.shutdown().unwrap();
    gamelist(base, first);
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(false));
    browser.back();
    enter(&mut browser, 2);
    assert_eq!(browser.open(0, true).unwrap().name, "A");
    assert!(browser.open(1, true).is_none());
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(browser.location(), &Location::Root);
    assert!(matches!(browser.listing(), Listing::Ready(entries) if entries.len() == 4));
}

#[test]
fn imported_favorites_are_readable_with_unavailable_local_storage() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb"]);
    let path = gamelist(
        base,
        "<game><path>./A.gb</path><favorite>true</favorite></game>",
    );
    let original = std::fs::read(&path).unwrap();
    let data = base.join("custom-data");
    let mut browser = Browser::managed(
        base.join("roms"),
        data.clone(),
        EXTENSIONS,
        ListingOptions {
            data_dir: Some(data.clone()),
        },
    );
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::HistoryUnavailable));
    enter(&mut browser, 2);
    assert_eq!(browser.location(), &Location::Favorites);
    assert_eq!(browser.favorite_selected(), Some(true));
    assert_eq!(browser.notice(), Some(Notice::ReadOnly));
    browser.toggle_favorite();
    assert_eq!(browser.favorite_selected(), Some(true));
    assert_eq!(browser.notice(), Some(Notice::FavoritesSave));
    browser.shutdown().unwrap();
    assert_eq!(std::fs::read(path).unwrap(), original);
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
    enter(&mut browser, 1);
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

#[test]
fn all_games_discovers_nested_games_and_surveys_only_visible_counted_rows() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb", "Hidden.gb", "Extra.gb"]);
    games(base, "gb/Set", &["Z.gb"]);
    gamelist(
        base,
        "<game><path>./A.gb</path><favorite>true</favorite></game>
        <game><path>./Hidden.gb</path><hidden>true</hidden></game>
        <game><path>./Extra.gb</path><nogamecount>true</nogamecount></game>",
    );
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    games(base, "gb", &["New.gb"]);
    assert!(browser.select(3));
    let counts = |b: &Browser| b.survey().unwrap().run(&[], true).unwrap().counts.unwrap();
    assert_eq!(
        counts(&browser),
        Counts {
            games: 3,
            favorites: 1
        }
    );
    enter(&mut browser, 3);
    assert_eq!(*browser.location(), Location::AllGames);
    assert_eq!(browser.open(1, true).unwrap().name, "New");
    assert_eq!(browser.open(2, true).unwrap().name, "Z");
    assert!(browser.open(3, true).is_none());
    let before = browser.revision();
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_ne!(browser.revision(), before);
    assert_eq!(counts(&browser).favorites, 2);
    browser.back();
    assert!(browser.select(1));
    assert_eq!(
        counts(&browser),
        Counts {
            games: 3,
            favorites: 2
        }
    );
}

#[test]
fn all_games_survey_skips_failed_systems_and_art_outside_the_collection() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["Extra.gb"]);
    games(base, "gb/Set", &["A.gb"]);
    gamelist(
        base,
        "<game><path>./Extra.gb</path><nogamecount>true</nogamecount></game>",
    );
    let covers = base.join("custom-data/downloaded_media/gb/covers");
    std::fs::create_dir_all(&covers).unwrap();
    for name in ["Extra.png", "Set.png"] {
        std::fs::write(covers.join(name), []).unwrap();
    }
    games(base, "psx", &["Unreadable.chd"]);
    let bad = base.join("custom-data/gamelists/psx");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::write(bad.join("gamelist.xml"), "<gameList>").unwrap();
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    let cover = ["cover".to_owned()];
    assert!(browser.select(1));
    assert_eq!(
        browser.survey().unwrap().run(&cover, false).unwrap().media,
        cover
    );
    assert!(browser.select(4));
    let summary = browser.survey().unwrap().run(&cover, true).unwrap();
    assert_eq!(summary.counts.unwrap().games, 1);
    assert!(summary.media.is_empty());
    enter(&mut browser, 4);
    assert_eq!(browser.notice(), Some(Notice::PartialRead));
    assert_eq!(browser.open(0, true).unwrap().name, "A");
    assert!(browser.open(1, true).is_none());
}

#[test]
fn reentry_and_temporary_views_follow_game_identity_after_insertions_and_launch() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["B.gb", "C.gb"]);
    gamelist(
        base,
        "<game><path>./C.gb</path><rating>0.9</rating><completed>true</completed></game>",
    );
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 1);
    assert!(browser.select(1));
    browser.back();
    games(base, "gb", &["A.gb"]);
    enter(&mut browser, 1);
    assert_eq!(browser.index(), 2);
    browser.arrange(Arrange::Rating);
    wait_for_page(&mut browser);
    assert_eq!(browser.index(), 0);
    assert_eq!(browser.open(0, true).unwrap().name, "C");
    browser.arrange(Arrange::Completed);
    wait_for_page(&mut browser);
    assert!(browser.open(1, true).is_none());
    browser.arrange(Arrange::Unplayed);
    wait_for_page(&mut browser);
    assert_eq!(browser.open(browser.index(), true).unwrap().name, "C");
    browser.played();
    wait_for_page(&mut browser);
    assert_eq!(browser.open(browser.index(), true).unwrap().name, "B");
    browser.finished_playing(Duration::from_secs(7));
    wait_for_page(&mut browser);
    browser.back();
    wait_for_page(&mut browser);
    assert_eq!(browser.open(2, true).unwrap().play_time().as_secs(), 7);
}

#[test]
fn folderlink_only_plays_on_request_and_keeps_the_folder_selected() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let set = games(base, "gb/Set", &["A.GB"]);
    games(base, "gb/Broken", &["B.gb"]);
    gamelist(
        base,
        "<folder><path>./Set</path><folderlink>A.GB</folderlink></folder>
         <folder><path>./Broken</path><folderlink>../Set/A.GB</folderlink></folder>
         <game><path>./Set/A.GB</path><name>Alpha</name></game>",
    );
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 1);
    assert!(browser.open(0, true).is_none());
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true).unwrap().name, "B");
    browser.back();
    enter(&mut browser, 1);
    browser.back();
    let game = browser.open(1, true).unwrap();
    assert_eq!(game.path, set.join("A.GB"));
    assert_eq!(game.name, "Alpha");
    assert_eq!(game.play_count(), 0);
    browser.played();
    browser.finished_playing(Duration::from_secs(12));
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!((browser.depth(), browser.index()), (1, 1));
    let replay = browser.open(1, true).unwrap();
    assert_eq!(replay.play_count(), 1);
    assert_eq!(replay.play_time(), Duration::from_secs(12));
    browser.back();
    enter(&mut browser, 0);
    assert_eq!(browser.open(0, true), Some(replay));
}

#[test]
fn folderlink_in_a_cached_ancestor_tracks_the_committed_descendant() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb/Set/Sub", &["A.gb"]);
    gamelist(
        base,
        r"<folder><path>./Set</path><folderlink>Sub\A.gb</folderlink></folder>",
    );
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 1);
    enter(&mut browser, 0);
    enter(&mut browser, 0);
    browser.open(0, true).unwrap();
    browser.played();
    wait_for_page(&mut browser);
    browser.back();
    browser.back();
    assert_eq!(browser.open(0, true).unwrap().play_count(), 1);
}

#[test]
fn nested_links_and_details_share_commits_without_retargeting_the_cached_root() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb/Set/Sub", &["A.gb"]);
    let mut b = es_de(base);
    wait_for_page(&mut b);
    assert_eq!(b.listing().count(), Some(2));
    // Discover the links after caching a root with no activity shortcuts.
    gamelist(
        base,
        r"<folder><path>./Set</path><folderlink>Sub\A.gb</folderlink></folder>
        <folder><path>./Set/Sub</path><folderlink>A.gb</folderlink></folder>",
    );
    enter(&mut b, 0);
    enter(&mut b, 0);
    enter(&mut b, 0);
    let mut description = b.selected_game().unwrap().clone();
    description.name = "Downloaded".into();
    b.toggle_favorite();
    b.played();
    b.open(0, false);
    b.merge_descriptions(&[description]);
    wait_for_page(&mut b);
    wait_for_page(&mut b);
    let expected = b.details().unwrap().clone();
    assert_eq!(expected.play_count(), 1);
    assert!(expected.is_favorite());
    assert_eq!(expected.name, "Downloaded");
    for _ in 0..3 {
        b.back();
        assert_eq!(b.selected_game(), Some(&expected));
    }
    b.back();
    assert_eq!(b.index(), 1);
    assert!(matches!(
        b.listing().get(0),
        Some(Entry::Folder(Location::Recent))
    ));
    assert!(matches!(
        b.listing().get(1),
        Some(Entry::Folder(Location::Folder(_)))
    ));
    assert!(matches!(
        b.listing().get(2),
        Some(Entry::Folder(Location::Favorites))
    ));
}

#[test]
fn favorite_selected_tracks_unpolled_toggles_by_path() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb", "B.gb"]);
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    for expected in [true, false, true] {
        browser.toggle_favorite();
        assert_eq!(browser.favorite_selected(), Some(expected));
        browser.select(1);
        assert_eq!(browser.favorite_selected(), Some(false));
        browser.select(0);
    }
    assert_eq!(browser.favorite_selected(), Some(true));
}

#[test]
fn reload_reads_external_metadata_with_unchanged_size_and_timestamp() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb"]);
    let path = gamelist(base, "<game><path>./A.gb</path><name>Old</name></game>");
    let modified = path.metadata().unwrap().modified().unwrap();
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 1);
    assert_eq!(browser.open(0, true).unwrap().name, "Old");
    gamelist(base, "<game><path>./A.gb</path><name>New</name></game>");
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    browser.reload();
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true).unwrap().name, "New");
}

#[test]
fn sorted_refresh_preserves_ties_and_follows_selection_across_moves() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb", "B.gb", "C.gb", "D.gb"]);
    gamelist(
        base,
        "<game><path>./B.gb</path><favorite>true</favorite></game>",
    );
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 1);
    browser.arrange(Arrange::FavoritesFirst);
    wait_for_page(&mut browser);
    browser.select(3);
    browser.toggle_favorite();
    browser.select(2);
    wait_for_page(&mut browser);
    assert_eq!(browser.index(), 3);
    assert_eq!(browser.open(3, true).unwrap().name, "C");
    assert_eq!(browser.open(0, true).unwrap().name, "B");
    assert_eq!(browser.open(1, true).unwrap().name, "D");
    browser.played();
    wait_for_page(&mut browser);
    assert_eq!(browser.index(), 1);
    assert_eq!(browser.open(1, true).unwrap().play_count(), 1);
    browser.select(0);
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(browser.index(), 1);
    assert_eq!(browser.open(1, true).unwrap().name, "B");
    assert_eq!(browser.open(2, true).unwrap().name, "A");
}

impl Browser {
    pub(super) fn saved(&mut self, saved: retroflux_library::Committed, action: Action) {
        self.complete_activity(saves::Completion {
            path: saved.game.path.clone(),
            action,
            result: Ok(saved),
        });
    }

    pub(super) fn merge_descriptions<'a>(&mut self, games: impl IntoIterator<Item = &'a Game>) {
        self.complete_metadata(
            games
                .into_iter()
                .map(|game| retroflux_metadata::Change {
                    path: game.path.clone(),
                    descriptions: Some(game.clone()),
                    artwork: false,
                })
                .collect(),
        );
    }
}
