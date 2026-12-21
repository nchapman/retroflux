use super::*;

#[test]
fn non_game_favorite_indicator_follows_only_the_local_override() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb"]);
    gamelist(
        temp.path(),
        "<game><path>./A.gb</path><favorite>true</favorite><nogamecount>true</nogamecount></game>",
    );
    let mut browser = es_de(temp.path());
    wait_for_page(&mut browser);
    enter(&mut browser, 0);
    assert_eq!(browser.favorite_selected(), Some(false));
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    browser.back();
    enter(&mut browser, 1);
    assert_eq!(browser.favorite_selected(), Some(true));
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
    enter(&mut browser, 1); // gb
    browser.played();
    browser.back();
    gamelist(base, "<broken>");
    enter(&mut browser, 3); // Other, after Recent was added
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    browser.played();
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
fn slow_save_allows_unrelated_reads_but_favorites_wait_for_commit() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb"]);
    gamelist(temp.path(), "");
    let lists = temp.path().join("custom-data/collections");
    std::fs::create_dir_all(&lists).unwrap();
    std::fs::write(lists.join("custom-Mix.cfg"), "%ROMPATH%/gb/A.gb").unwrap();
    let mut browser = es_de(temp.path());
    wait_for_page(&mut browser);
    let (tx, pending) = PendingSave::channel();
    browser.saving = Some(pending);
    browser.open(1, false);
    browser.update();
    assert!(matches!(browser.listing(), Listing::Reading));
    wait_for_page(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(false));
    assert!(!browser.loading());
    assert!(browser.polling_history());
    browser.played();
    browser.back();
    enter(&mut browser, 0);
    assert_eq!(browser.location(), &Location::Recent);
    assert_eq!(browser.favorite_selected(), Some(false));
    browser.back();
    enter(&mut browser, 1);
    enter(&mut browser, 0);
    assert!(matches!(browser.location(), Location::Playlist(_)));
    assert_eq!(browser.favorite_selected(), Some(false));
    browser.back();
    browser.back();
    browser.open(3, false);
    browser.update();
    assert!(matches!(browser.listing(), Listing::Queued));
    let mut saved = browser.favorites.clone().unwrap();
    Arc::make_mut(&mut saved.overrides).insert("gb/A.gb".into(), true);
    tx.send(Ok(saved)).unwrap();
    drop(tx);
    assert!(browser.update());
    wait_for_page(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(true));
}

#[test]
fn root_reload_waits_for_a_pending_save_even_if_it_fails() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb"]);
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    let (tx, pending) = PendingSave::channel();
    browser.saving = Some(pending);
    browser.reload();
    browser.update();
    assert!(matches!(browser.listing(), Listing::Queued));
    tx.send(Err(io::ErrorKind::PermissionDenied.into()))
        .unwrap();
    assert!(browser.update());
    assert_eq!(browser.notice(), Some(Notice::FavoritesSave));
    wait_for_page(&mut browser);
    assert!(matches!(browser.listing(), Listing::Ready(entries) if entries.len() == 1));
}

#[test]
fn successful_retry_clears_the_partial_read_warning() {
    let temp = tempfile::tempdir().unwrap();
    games(temp.path(), "gb", &["A.gb"]);
    gamelist(temp.path(), "<broken>");
    let mut browser = es_de(temp.path());
    wait_for_page(&mut browser);
    enter(&mut browser, 1);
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
