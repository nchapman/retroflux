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
        assert!(!browser.open(0, true).unwrap().is_favorite());
        assert_eq!(browser.favorite_selected(), Some(true));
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
fn recent_breaks_same_second_ties_by_path_until_the_next_second() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb", "B.gb"]);
    gamelist(temp.path(), "<game><path>./A.gb</path><playcount>1</playcount><lastplayed>20190101T000000</lastplayed></game>
        <game><path>./B.gb</path><playcount>1</playcount><lastplayed>20180101T000000</lastplayed></game>");
    let mut browser = es_de(temp.path());
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for (name, offset, position) in [("B", 0, 0), ("A", 0, 0), ("B", 0, 1), ("B", 1, 0)] {
        let game = browser.open(1, true).unwrap();
        assert_eq!(game.name, name);
        browser.save(game, Action::Started(time + Duration::from_secs(offset)));
        wait_for_page(&mut browser);
        assert_eq!(browser.notice(), None);
        assert_eq!(browser.index(), position);
        let committed = browser.open(position, true).unwrap();
        assert_eq!(committed.name, name);
        browser.reload();
        wait_for_page(&mut browser);
        assert_eq!(browser.open(position, true), Some(committed));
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

#[test]
fn failed_removal_between_two_commits_keeps_the_right_favorite_and_details() {
    let temp = tempfile::tempdir().unwrap();
    let mut browser = favorites(temp.path(), &["A.gb", "B.gb", "C.gb"]);
    let missing = temp.path().join("roms/gb/B.gb");
    std::fs::remove_file(&missing).unwrap();
    for index in 0..3 {
        browser.select(index);
        browser.toggle_favorite();
    }
    browser.open(1, false);
    while browser.saves.as_ref().is_some_and(Saves::busy) {
        wait_for_page(&mut browser);
    }
    assert_eq!(browser.notice(), Some(Notice::FavoritesSave));
    assert_eq!(browser.index(), 0);
    let remaining = browser.details().unwrap().clone();
    assert_eq!(remaining.path, missing);
    assert!(remaining.is_favorite());
    browser.back();
    assert_eq!(browser.open(0, true), Some(remaining.clone()));
    assert!(browser.open(1, true).is_none());

    std::fs::write(missing, []).unwrap();
    browser.reload();
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true), Some(remaining));
    assert!(browser.open(1, true).is_none());
}

#[test]
fn saturated_favorites_leave_room_for_launch_and_return_before_reload() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb", "B.gb"]);
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    for index in [0, 1, 0, 1, 0, 1] {
        browser.select(index);
        browser.toggle_favorite();
        assert_eq!(browser.notice(), None);
    }
    browser.toggle_favorite();
    assert_eq!(browser.notice(), Some(Notice::FavoritesSave));
    browser.played();
    assert!(browser.select(0));
    browser.finished_playing(Duration::from_secs(37));
    assert_eq!(browser.notice(), None);

    browser.reload();
    while browser.loading() {
        wait_for_page(&mut browser);
    }
    let a = browser.open(0, true).unwrap();
    let b = browser.open(1, true).unwrap();
    assert!(a.is_favorite() && b.is_favorite());
    assert_eq!((a.play_count(), a.play_time().as_secs()), (0, 0));
    assert_eq!((b.play_count(), b.play_time().as_secs()), (1, 37));
    browser.back();
    enter(&mut browser, 0);
    assert_eq!(browser.location(), &Location::Recent);
    assert_eq!(browser.open(0, true), Some(b));
    assert!(browser.open(1, true).is_none());
}

#[test]
fn only_the_successful_half_of_a_play_survives_reload() {
    for fail_start in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let path = games(temp.path(), "gb", &["A.gb"]).join("A.gb");
        let mut browser = start(temp.path());
        wait_for_page(&mut browser);
        enter(&mut browser, 0);
        if fail_start {
            std::fs::remove_file(&path).unwrap();
        }
        browser.played();
        wait_for_page(&mut browser);
        assert_eq!(browser.notice(), fail_start.then_some(Notice::RecentSave));
        if fail_start {
            std::fs::write(&path, []).unwrap();
        } else {
            std::fs::remove_file(&path).unwrap();
        }
        browser.finished_playing(Duration::from_secs(19));
        wait_for_page(&mut browser);
        assert_eq!(browser.notice(), Some(Notice::RecentSave));
        let game = browser.open(0, true).unwrap();
        let expected = if fail_start { (0, 19) } else { (1, 0) };
        assert_eq!((game.play_count(), game.play_time().as_secs()), expected);

        if !fail_start {
            std::fs::write(path, []).unwrap();
        }
        browser.reload();
        wait_for_page(&mut browser);
        assert_eq!(browser.open(0, true), Some(game.clone()));
        browser.back();
        enter(&mut browser, 0);
        assert_eq!(browser.location(), &Location::Recent);
        // A finish records elapsed time but cannot supply the missing launch count.
        if fail_start {
            assert!(matches!(browser.listing(), Listing::Ready(entries) if entries.is_empty()));
        } else {
            assert_eq!(browser.open(0, true), Some(game));
        }
    }
}

fn settle_counts(browser: &mut Browser) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while browser.loading() || browser.polling_history() {
        assert!(std::time::Instant::now() < deadline);
        browser.poll();
        thread::yield_now();
    }
}

#[test]
fn root_counts_only_survey_requested_tiles_and_keep_nested_and_shortcut_membership() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    games(base, "gb", &["A.gb", "Skip.gb"]);
    games(base, "gb/Shelf", &["B.gb"]);
    gamelist(base, "<game><path>./Skip.gb</path><favorite>true</favorite><nogamecount>true</nogamecount><playcount>1</playcount></game>
        <game><path>./Shelf/B.gb</path><favorite>true</favorite><playcount>2</playcount></game>");
    let lists = base.join("custom-data/collections");
    std::fs::create_dir_all(&lists).unwrap();
    std::fs::write(
        lists.join("custom-Mix.cfg"),
        "%ROMPATH%/gb/A.gb\n%ROMPATH%/gb/Shelf/B.gb\n%ROMPATH%/gb/Skip.gb",
    )
    .unwrap();
    let mut browser = es_de(base);
    settle_counts(&mut browser);
    assert_eq!(browser.listing().count(), Some(5));
    let (send, wake) = mpsc::channel();
    browser.set_waker(move || {
        let _ = send.send(());
    });
    wake.recv_timeout(Duration::from_secs(5)).unwrap();
    browser.poll();
    browser.request_root_counts(&[2, 2, usize::MAX]);
    assert!(browser.loading());
    assert_eq!(browser.root_game_count(2), None);
    wake.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(browser.poll(), Some(Update::Rows));
    assert_eq!(browser.root_game_count(2), Some(2));
    assert_eq!(browser.root_game_count(4), None);
    browser.request_root_counts(&[0, 1, 2, 3, 4]);
    settle_counts(&mut browser);
    assert_eq!(
        [0, 1, 2, 3, 4].map(|i| browser.root_game_count(i)),
        [Some(1), Some(2), Some(2), Some(1), Some(2)]
    );
    browser.request_root_counts(&[2, 3, 4]);
    assert!(!browser.loading());
}

#[test]
fn parking_and_reloading_discard_an_unpolled_count_without_starting_the_next_tile() {
    let temp = tempfile::tempdir().unwrap();
    let folder = games(temp.path(), "gb", &["A.gb"]);
    let mut browser = start(temp.path());
    settle_counts(&mut browser);
    let (send, wake) = mpsc::channel();
    browser.set_waker(move || {
        let _ = send.send(());
    });
    wake.recv_timeout(Duration::from_secs(5)).unwrap();
    browser.poll();
    browser.request_root_counts(&[0, 1]);
    wake.recv_timeout(Duration::from_secs(5)).unwrap();
    browser.request_root_counts(&[]);
    assert!(!browser.loading());
    std::fs::write(folder.join("B.gb"), []).unwrap();
    browser.reload();
    settle_counts(&mut browser);
    browser.request_root_counts(&[0]);
    settle_counts(&mut browser);
    assert_eq!(browser.root_game_count(0), Some(2));
    assert_eq!(browser.root_game_count(1), None);
}

#[test]
fn partial_counts_are_unknown_until_reload_and_empty_is_a_real_zero() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb"]);
    gamelist(temp.path(), "<broken>");
    let mut browser = es_de(temp.path());
    settle_counts(&mut browser);
    browser.request_root_counts(&[0, 1, 2, 3]);
    settle_counts(&mut browser);
    assert!((0..4).all(|i| browser.root_game_count(i).is_none()));
    browser.request_root_counts(&[0, 1, 2, 3]);
    assert!(!browser.loading());
    gamelist(temp.path(), "");
    browser.reload();
    settle_counts(&mut browser);
    browser.request_root_counts(&[0, 1, 2, 3]);
    settle_counts(&mut browser);
    assert_eq!(
        [0, 1, 2, 3].map(|i| browser.root_game_count(i)),
        [Some(0), Some(1), Some(0), Some(1)]
    );
}

#[test]
fn play_and_favorite_insertions_reuse_system_counts_by_identity() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb", "B.gb"]);
    let mut browser = start(temp.path());
    settle_counts(&mut browser);
    browser.request_root_counts(&[0, 1]);
    settle_counts(&mut browser);
    enter(&mut browser, 0);
    assert_eq!(browser.root_game_count(0), None);
    browser.toggle_favorite();
    browser.played();
    browser.back();
    settle_counts(&mut browser);
    assert_eq!(
        [0, 1, 2, 3].map(|i| browser.root_game_count(i)),
        [None, Some(2), None, Some(2)]
    );
    browser.request_root_counts(&[0, 1, 2, 3]);
    settle_counts(&mut browser);
    assert_eq!(browser.root_game_count(0), Some(1));
    assert_eq!(browser.root_game_count(2), Some(1));
    enter(&mut browser, 1);
    browser.toggle_favorite();
    browser.back();
    browser.request_root_counts(&[0, 1, 2, 3]);
    settle_counts(&mut browser);
    assert_eq!(browser.root_game_count(2), Some(0));
}
