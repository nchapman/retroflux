use super::*;

#[test]
fn non_game_favorite_flag_is_distinct_from_collection_eligibility() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb"]);
    gamelist(
        temp.path(),
        "<game><path>./A.gb</path><favorite>true</favorite><nogamecount>true</nogamecount></game>",
    );
    let mut browser = es_de(temp.path());
    wait_for_page(&mut browser);
    enter(&mut browser, 1);
    assert_eq!(browser.favorite_selected(), Some(true));
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(false));
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    browser.back();
    enter(&mut browser, 2);
    assert_eq!(browser.favorite_selected(), None);
}

#[test]
fn virtual_pages_warn_but_keep_the_healthy_games() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb"]);
    games(base, "Other", &["B.gb"]);
    gamelist(base, "");
    let lists = base.join("custom-data/collections");
    std::fs::create_dir_all(&lists).unwrap();
    std::fs::write(
        lists.join("custom-Mix.cfg"),
        "%ROMPATH%/gb/A.gb\n%ROMPATH%/Other/B.gb",
    )
    .unwrap();
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 2); // gb
    browser.played();
    wait_for_page(&mut browser);
    browser.back();
    gamelist(base, "<broken>");
    enter(&mut browser, 3); // Other, after Recent was added
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    browser.played();
    wait_for_page(&mut browser);
    browser.back();
    for index in [4, 0, 1] {
        enter(&mut browser, index);
        if index == 1 {
            enter(&mut browser, 0);
        }
        assert_eq!(browser.notice(), Some(Notice::PartialRead));
        assert_eq!(browser.open(0, true).unwrap().name, "B");
        assert!(browser.open(1, true).is_none());
        while browser.can_go_back() {
            browser.back();
        }
    }
}

#[test]
fn pending_save_allows_unrelated_reads_but_virtual_pages_wait_for_commit() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb"]);
    games(temp.path(), "nes", &["B.gb"]);
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    browser.toggle_favorite();
    let saves = browser.saves.as_ref().unwrap();
    let mut unrelated = match browser.location() {
        Location::Folder(folder) => folder.clone(),
        _ => unreachable!(),
    };
    Arc::make_mut(&mut unrelated.system).id = "nes".into();
    assert!(!saves.affects(&Location::Folder(unrelated)));
    for location in [
        browser.location(),
        &Location::Root,
        &Location::Favorites,
        &Location::Recent,
    ] {
        assert!(saves.affects(location));
    }
    wait_for_page(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(true));
}

#[test]
fn play_and_favorite_writes_drain_in_order_without_browser_polling() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb", "B.gb"]);
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    browser.toggle_favorite();
    browser.played();
    browser.select(1);
    browser.finished_playing(Duration::from_secs(60));
    browser.finished_playing(Duration::from_secs(60));
    drop(browser);
    let catalog = Catalog::new(temp.path().join("roms"), Default::default());
    let games = catalog.recent_report(&["gb"], 24).unwrap().games;
    assert_eq!(games.len(), 1);
    assert_eq!(games[0].name, "A");
    assert_eq!(games[0].play_count(), 1);
    assert_eq!(games[0].play_time().as_secs(), 60);
    assert!(games[0].is_favorite());
}

#[test]
fn rapid_favorites_have_bounded_backpressure_and_keep_the_last_accepted_value() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb"]);
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    let mut accepted = 0;
    for _ in 0..64 {
        browser.toggle_favorite();
        if browser.notice() == Some(Notice::FavoritesSave) {
            break;
        }
        accepted += 1;
    }
    assert!((2..64).contains(&accepted));
    while browser.saves.as_ref().is_some_and(Saves::busy) {
        wait_for_page(&mut browser);
    }
    assert_eq!(browser.favorite_selected(), Some(accepted % 2 == 1));
}

#[test]
fn successful_retry_clears_the_partial_read_warning() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb"]);
    gamelist(temp.path(), "<broken>");
    let mut browser = es_de(temp.path());
    wait_for_page(&mut browser);
    enter(&mut browser, 2);
    assert_eq!(browser.notice(), Some(Notice::PartialRead));
    assert!(matches!(browser.listing(), Listing::Ready(entries) if entries.is_empty()));
    gamelist(
        temp.path(),
        "<game><path>./A.gb</path><favorite>true</favorite></game>",
    );
    browser.reload();
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), None);
    assert_eq!(browser.favorite_selected(), Some(true));
}
