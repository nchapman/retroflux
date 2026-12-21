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

#[test]
fn saved_game_is_current_after_entering_a_sibling_folder_and_returning() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb"]);
    games(temp.path(), "gb/Sub", &["B.gb"]);
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    assert!(browser.select(1));
    browser.toggle_favorite();
    browser.open(0, false);
    wait_for_page(&mut browser); // save
    wait_for_page(&mut browser); // subfolder
    browser.back();
    assert_eq!(browser.index(), 0);
    assert!(browser.select(1));
    assert_eq!(browser.favorite_selected(), Some(true));
}

#[test]
fn saved_play_refreshes_details_and_both_copies_of_the_parent_folder() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb/Sub", &["A.gb"]);
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    enter(&mut browser, 0);
    browser.played();
    browser.open(0, false);
    wait_for_page(&mut browser);
    let game = browser.details().unwrap().clone();
    assert_eq!(game.play_count(), 1);
    let Location::Folder(folder) = browser.location() else {
        panic!()
    };
    assert_eq!(
        folder.metadata.get("lastplayed"),
        game.metadata.get("lastplayed")
    );
    let folder = folder.clone();
    browser.back();
    browser.back();
    assert_eq!(
        browser.page.selected(),
        Some(&Entry::Folder(Location::Folder(folder)))
    );
}

fn favorites(base: &Path, names: &[&str]) -> Browser {
    games(base, "gb", names);
    let entries: String = names
        .iter()
        .map(|name| format!("<game><path>./{name}</path><favorite>true</favorite></game>"))
        .collect();
    gamelist(base, &entries);
    let mut browser = es_de(base);
    wait_for_page(&mut browser);
    enter(&mut browser, 2);
    browser
}

#[test]
fn rapid_refavorite_keeps_the_row_and_selection_even_for_the_last_favorite() {
    for names in [&["A.gb", "B.gb"][..], &["A.gb"]] {
        let temp = tempfile::tempdir().unwrap();
        let mut browser = favorites(temp.path(), names);
        browser.toggle_favorite();
        browser.toggle_favorite();
        browser.open(names.len() - 1, false);
        wait_for_page(&mut browser);
        wait_for_page(&mut browser);
        assert_eq!(browser.location(), &Location::Favorites);
        assert_eq!(browser.index(), names.len() - 1);
        assert!(browser.details().unwrap().is_favorite());
        browser.back();
        assert_eq!(browser.open(0, true).unwrap().name, "A");
        assert_eq!(browser.favorite_selected(), Some(true));
    }
}

#[test]
fn failed_refavorite_prunes_only_after_the_last_result_and_reports_failure() {
    for names in [&["A.gb", "B.gb"][..], &["A.gb"]] {
        let temp = tempfile::tempdir().unwrap();
        let mut browser = favorites(temp.path(), names);
        let mut invalid = browser.open(0, true).unwrap();
        browser.toggle_favorite();
        // Same physical key, but the catalog will reject the second write.
        Arc::make_mut(&mut invalid.system).id = "wrong".into();
        browser.save(invalid, Action::Favorite(true));
        wait_for_page(&mut browser);
        assert_eq!(browser.location(), &Location::Favorites);
        assert_eq!(browser.favorite_selected(), Some(false));
        wait_for_page(&mut browser);
        assert_eq!(browser.notice(), Some(Notice::FavoritesSave));
        if names.len() == 1 {
            assert_eq!(browser.location(), &Location::Root);
        } else {
            assert_eq!(browser.open(0, true).unwrap().name, "B");
            assert!(browser.open(1, true).is_none());
        }
    }
}

#[test]
fn recent_reorders_only_after_commit_and_follows_the_selected_game() {
    let temp = tempfile::tempdir().unwrap();
    let dir = games(temp.path(), "gb", &["A.gb", "B.gb"]);
    gamelist(temp.path(), "<game><path>./A.gb</path><playcount>1</playcount><lastplayed>20200101T000000</lastplayed></game>
        <game><path>./B.gb</path><playcount>1</playcount><lastplayed>20190101T000000</lastplayed></game>");
    let mut browser = es_de(temp.path());
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    assert!(browser.select(1));
    browser.played();
    assert_eq!(browser.index(), 1);
    assert!(browser.select(0));
    wait_for_page(&mut browser);
    assert_eq!(browser.index(), 1);
    assert_eq!(browser.open(1, true).unwrap().name, "A");
    std::fs::remove_file(dir.join("A.gb")).unwrap();
    browser.played();
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::RecentSave));
    assert_eq!(browser.index(), 1);
    assert_eq!(browser.open(0, true).unwrap().name, "B");
}
