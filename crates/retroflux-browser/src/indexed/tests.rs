use super::*;
use std::fs;
use std::time::Instant;

fn setup() -> (tempfile::TempDir, Catalog) {
    shelf(180, 90)
}

fn shelf(total: usize, split: usize) -> (tempfile::TempDir, Catalog) {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("roms");
    let state = home.path().join("state");
    fs::create_dir(&state).unwrap();
    fs::create_dir(home.path().join("ES-DE")).unwrap();
    fs::create_dir_all(root.join("gb/Shelf")).unwrap();
    for i in 0..total {
        let group = if i < split { 'A' } else { 'B' };
        fs::write(root.join(format!("gb/Shelf/{group}{i:03}.gb")), []).unwrap();
    }
    let catalog = Catalog::open_working(root, Default::default(), &state).unwrap();
    (home, catalog)
}

fn settle(browser: &mut Browser) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while browser.loading() || browser.polling_history() {
        assert!(Instant::now() < deadline, "browser didn't settle");
        browser.poll();
        thread::yield_now();
    }
}

fn start(home: &tempfile::TempDir, catalog: &Catalog) -> Browser {
    let mut browser = Browser::indexed(catalog.clone(), home.path().into(), &["gb"]).unwrap();
    settle(&mut browser);
    browser
}

fn all(browser: &mut Browser) {
    let last = browser.listing().count().unwrap() - 1;
    browser.open(last, false);
    settle(browser);
    assert_eq!(browser.location(), &Location::AllGames);
}

#[test]
fn missing_index_fails_closed_and_retry_uses_the_owners_snapshot() {
    let (home, catalog) = setup();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    assert!(matches!(
        browser.listing(),
        Listing::Failed(io::ErrorKind::NotFound)
    ));
    catalog.index_all_games(&["gb"]).unwrap();
    fs::rename(catalog.root().join("gb"), home.path().join("away")).unwrap();
    browser.reload();
    settle(&mut browser);
    assert_eq!(browser.listing().count(), Some(180));
    assert!(browser.listing().get(0).is_some());
    assert!(browser.listing().get(100).is_none());
    assert_eq!(
        browser
            .survey()
            .unwrap()
            .run(&[], true)
            .unwrap()
            .counts
            .unwrap()
            .games,
        180
    );
}

#[test]
fn rapid_jumps_only_resolve_resident_games_and_back_discards_unpolled_work() {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    for index in [102, 50, 179] {
        assert!(browser.select(index));
        assert!(browser.open(index, true).is_none());
        assert!(!browser.game_selected());
    }
    settle(&mut browser);
    assert_eq!(browser.open(179, true).unwrap().name, "B179");
    assert!(browser.listing().get(102).is_none());
    browser.request_rows(&[0, 1, 178, 179]);
    settle(&mut browser);
    assert_eq!(browser.index(), 179);
    assert!(browser.listing().get(0).is_some());
    assert!(browser.window_group(false));
    browser.back();
    settle(&mut browser);
    assert_eq!(browser.location(), &Location::Root);
    all(&mut browser);
    assert_eq!(browser.index(), 179);
    assert!(browser.window_group(false));
    settle(&mut browser);
    assert_eq!(browser.index(), 90);
    assert!(browser.window_group(false));
    settle(&mut browser);
    assert_eq!(browser.index(), 0);
    assert!(browser.window_group(true));
    settle(&mut browser);
    assert_eq!(browser.index(), 90);
}

#[test]
fn latest_viewport_survives_an_unpolled_selection_fill() {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);

    // No poll between the move and layout, just like a direct pointer jump.
    browser.select(90);
    browser.request_rows(&[0, 89, 90, 91, 179]);
    browser.request_rows(&[90, 0, 0, 160, usize::MAX]);
    settle(&mut browser);
    assert_eq!(browser.index(), 90);
    for index in [0, 90, 160] {
        assert!(
            browser.listing().get(index).is_some(),
            "missing row {index}"
        );
    }
    assert!(browser.listing().get(179).is_none());
}

#[test]
fn withdrawn_viewport_does_not_install_obsolete_rows() {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    browser.request_rows(&[132]);
    browser.request_rows(&[0, 1]);
    settle(&mut browser);
    assert!(browser.listing().get(132).is_none());
    assert!(browser.open(132, true).is_none());
    browser.request_rows(&[134]);
    settle(&mut browser);
    assert_eq!(browser.open(134, true).unwrap().name, "B134");
}

#[test]
fn latest_viewport_is_filled_after_an_order_refresh_without_a_second_layout() {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    fs::write(catalog.root().join("gb/0.gb"), []).unwrap();
    catalog.index_game_system("gb", &["gb"]).unwrap();
    browser.refresh_indexed();
    browser.request_rows(&[179]);
    settle(&mut browser);
    assert_eq!(browser.index(), 1);
    assert_eq!(browser.selected_game().unwrap().name, "A000");
    assert_eq!(browser.open(179, true).unwrap().name, "B178");
}

#[test]
fn superseded_searches_preserve_the_last_resolved_identity() {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    browser.select(123);
    settle(&mut browser);
    for term in ["A", "B1", "B12"] {
        browser.arrange(Arrange::Search(term.into()));
        browser.poll();
        assert!(browser.open(0, true).is_none());
    }
    settle(&mut browser);
    assert_eq!(browser.listing().count(), Some(10));
    assert_eq!(browser.index(), 3);
    assert_eq!(browser.selected_game().unwrap().name, "B123");
    browser.back();
    settle(&mut browser);
    assert_eq!(browser.index(), 123);
}

#[test]
fn a_commit_outside_a_physical_window_does_not_replace_its_order() {
    let (home, catalog) = setup();
    fs::write(catalog.root().join("gb/Other.gb"), []).unwrap();
    let mut browser = start(&home, &catalog);
    browser.open(0, false);
    settle(&mut browser);
    let other = browser.open(1, true).unwrap();
    assert_eq!(other.name, "Other");
    let action = Action::Favorite(true);
    let saved = catalog.commit(&other, action).unwrap();
    browser.open(0, false);
    settle(&mut browser);
    assert!(matches!(browser.listing(), Listing::Window(_)));
    browser.request_rows(&[140]);
    settle(&mut browser);
    browser.saved(saved, action);
    assert!(
        !browser.loading(),
        "a sibling game cannot reorder this folder"
    );
    assert!(browser.listing().get(140).is_some());
    browser.back();
    settle(&mut browser);
    assert!(browser.open(1, true).unwrap().is_favorite());
}

fn favorite_during_jump(group: bool, save_first: bool) {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    let action = Action::Favorite(true);
    let saved = catalog
        .commit(&browser.open(0, true).unwrap(), action)
        .unwrap();
    let complete = |browser: &mut Browser| browser.saved(saved, action);
    let jump = |browser: &mut Browser| {
        if group {
            assert!(browser.window_group(true));
        } else {
            assert!(browser.select(123));
        }
    };
    // Deliver the save completion on either side of the jump, without
    // polling the list worker in between, regardless of thread timing.
    if save_first {
        complete(&mut browser);
        jump(&mut browser);
    } else {
        jump(&mut browser);
        complete(&mut browser);
    }
    settle(&mut browser);
    assert_eq!(browser.index(), if group { 90 } else { 123 });
    assert!(browser.game_selected());
    assert!(browser.select(0));
    settle(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(true));
}

#[test]
fn favorite_completion_preserves_unloaded_jump() {
    favorite_during_jump(false, false);
    favorite_during_jump(false, true);
}

#[test]
fn favorite_completion_preserves_title_jump() {
    favorite_during_jump(true, false);
    favorite_during_jump(true, true);
}

#[test]
fn cancel_group_jump_preserves_fills_and_later_requests() {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    browser.request_rows(&[179]);
    assert!(browser.jump_group(true));
    browser.cancel_group_jump();
    settle(&mut browser);
    assert_eq!(browser.index(), 0);
    assert!(browser.listing().get(179).is_some());

    assert!(browser.jump_group(true));
    browser.request_rows(&[100]);
    browser.cancel_group_jump();
    settle(&mut browser);
    assert_eq!(browser.index(), 0);
    assert!(browser.listing().get(100).is_some());

    assert!(browser.select(120));
    assert!(!browser.game_selected());
    assert!(browser.jump_group(false));
    browser.cancel_group_jump();
    settle(&mut browser);
    assert_eq!(browser.open(browser.index(), true).unwrap().name, "B120");
    assert!(browser.jump_group(false));
    settle(&mut browser);
    assert_eq!(browser.index(), 90);
}

#[test]
fn cancel_group_jump_during_or_after_refresh_preserves_the_restored_identity() {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    for inserted in 1..=2 {
        fs::write(catalog.root().join(format!("gb/{inserted}.gb")), []).unwrap();
        catalog.index_game_system("gb", &["gb"]).unwrap();
        assert!(browser.jump_group(true));
        browser.refresh_indexed();
        if inserted == 2 {
            // Install the refreshed order, but not its group continuation.
            let end = Instant::now() + Duration::from_secs(5);
            while browser.poll() != Some(Update::Listing) {
                assert!(Instant::now() < end);
                thread::yield_now();
            }
        }
        browser.cancel_group_jump();
        settle(&mut browser);
        assert_eq!(browser.index(), inserted);
        assert_eq!(browser.open(browser.index(), true).unwrap().name, "A000");
    }
}

#[test]
fn title_jump_rebases_its_source_after_reordering() {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    fs::write(catalog.root().join("gb/0.gb"), []).unwrap();
    catalog.index_game_system("gb", &["gb"]).unwrap();
    assert!(browser.window_group(true));
    browser.refresh_indexed();
    settle(&mut browser);
    assert_eq!(browser.index(), 91);
    assert_eq!(browser.open(91, true).unwrap().name, "B090");
}

#[test]
fn stale_jump_replays_the_latest_move_from_the_restored_game() {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    assert!(browser.select(12));
    fs::write(catalog.root().join("gb/0.gb"), []).unwrap();
    catalog.index_game_system("gb", &["gb"]).unwrap();
    assert!(browser.window_group(true));
    browser.refresh_indexed();
    assert!(browser.select(123));
    settle(&mut browser);
    assert_eq!(browser.index(), 124);
    assert_eq!(browser.open(124, true).unwrap().name, "B123");

    fs::remove_file(catalog.root().join("gb/0.gb")).unwrap();
    catalog.index_game_system("gb", &["gb"]).unwrap();
    assert!(browser.select(31)); // A030 before removing the leading row.
    // No explicit refresh: the stale fill must also trigger a replay.
    settle(&mut browser);
    assert_eq!(browser.index(), 30);
    assert_eq!(browser.open(30, true).unwrap().name, "A030");
}

#[test]
fn activity_and_history_follow_identity_across_reindex_and_filter_changes() {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    assert!(browser.select(123));
    settle(&mut browser);
    browser.toggle_favorite();
    settle(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(true));
    assert_eq!(
        browser
            .survey()
            .unwrap()
            .run(&[], true)
            .unwrap()
            .counts
            .unwrap()
            .favorites,
        1
    );
    assert!(browser.select(30));
    settle(&mut browser);
    assert_eq!(
        browser.index(),
        30,
        "a favorite must not swallow the next jump"
    );
    assert!(browser.select(123));
    settle(&mut browser);
    browser.arrange(Arrange::Search("B123".into()));
    settle(&mut browser);
    assert_eq!(browser.listing().count(), Some(1));
    browser.back();
    settle(&mut browser);
    assert_eq!(browser.index(), 123);
    fs::write(catalog.root().join("gb/0.gb"), []).unwrap();
    catalog.index_game_system("gb", &["gb"]).unwrap();
    browser.request_rows(&[12]);
    settle(&mut browser);
    assert_eq!(browser.index(), 124);
    assert_eq!(browser.open(124, true).unwrap().name, "B123");
    settle(&mut browser);
    drop(browser);
    let mut restored = start(&home, &catalog);
    assert_eq!(restored.location(), &Location::AllGames);
    assert_eq!(restored.index(), 124);
    assert_eq!(restored.open(124, true).unwrap().name, "B123");
    drop(restored);
    catalog.flush_working().unwrap();
}

#[test]
fn removal_during_details_never_substitutes_another_game() {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    browser.open(2, false);
    let removed = browser.details().unwrap().path.clone();
    fs::remove_file(&removed).unwrap();
    catalog.index_game_system("gb", &["gb"]).unwrap();
    browser.request_rows(&[123]);
    settle(&mut browser);
    if browser.details().is_some() {
        browser.back();
    }
    assert!(browser.open(browser.index(), true).is_none());
}

#[test]
fn scrolling_keeps_only_a_small_neighbourhood_and_moves_supersede_refresh() {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    for i in 1..150 {
        browser.select(i);
        browser.request_rows(&[i - 1, i, i + 1]);
        settle(&mut browser);
    }
    assert!(browser.listing().get(0).is_none());
    browser.refresh_indexed();
    browser.select(150);
    settle(&mut browser);
    assert_eq!(browser.index(), 150);
}

fn managed(home: &tempfile::TempDir, catalog: &Catalog) -> Browser {
    let mut browser = Browser::with_catalog(catalog.clone(), home.path().into(), &["gb", "nes"]);
    browser.enable_managed_index().unwrap();
    settle(&mut browser);
    browser
}

fn survey_games(browser: &Browser) -> usize {
    let survey = browser.survey().unwrap();
    thread::spawn(move || survey.run(&[], true).unwrap().counts.unwrap().games)
        .join()
        .unwrap()
}

#[test]
fn abandoned_reconciliation_does_not_block_healthy_folder_navigation() {
    let (home, catalog) = setup();
    let mut browser = managed(&home, &catalog);
    // Hold the maintenance gate, not a catalog lock. The first All Games
    // request cannot return until after the physical folder has loaded.
    let managed = browser.indexed.as_ref().unwrap().managed.clone().unwrap();
    let gate = managed.0.lock().unwrap();
    let last = browser.listing().count().unwrap() - 1;
    browser.open(last, false);
    browser.poll();
    assert_eq!(browser.location(), &Location::AllGames);
    assert!(matches!(browser.listing(), Listing::Reading));
    browser.back();
    // A revisit must not start another blocked worker, even when repeatedly
    // switching lanes without waiting for an obsolete result.
    for _ in 0..8 {
        browser.open(0, false);
        settle(&mut browser);
        browser.back();
        browser.open(last, false);
        browser.poll();
        assert!(matches!(browser.listing(), Listing::Queued));
        browser.back();
    }
    browser.open(0, false);
    settle(&mut browser);
    browser.open(0, false);
    settle(&mut browser);
    assert!(browser.select(120));
    settle(&mut browser);
    assert_eq!(browser.open(120, true).unwrap().name, "B120");
    drop(gate);
    browser.back();
    browser.back();
    all(&mut browser);
    assert_eq!(browser.listing().count(), Some(180));
}

#[test]
fn shutdown_accounts_for_a_scan_abandoned_on_a_cached_parent() {
    let (home, catalog) = setup();
    let mut browser = managed(&home, &catalog);
    let managed = browser.indexed.as_ref().unwrap().managed.clone().unwrap();
    let gate = managed.0.lock().unwrap();
    browser.open(browser.listing().count().unwrap() - 1, false);
    browser.poll();
    assert!(matches!(browser.listing(), Listing::Reading));
    browser.back();
    browser.poll();
    assert!(!browser.loading());
    let index = browser.indexed.take().unwrap();
    let error = index.shutdown(Instant::now()).unwrap_err();
    drop(gate);
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
}

#[test]
fn managed_first_visit_reconciles_once_then_reuses_until_invalidated() {
    let (home, catalog) = setup();
    let extensions = &["gb", "nes"];
    catalog.index_all_games(extensions).unwrap();
    let root = catalog.root().to_owned();
    drop(catalog);
    let catalog =
        Catalog::open_working(root, Default::default(), &home.path().join("state")).unwrap();
    fs::write(catalog.root().join("gb/0.gb"), []).unwrap();
    let mut browser = managed(&home, &catalog);
    assert_eq!(catalog.all_games_view(extensions, 16).unwrap().len(), 180);
    all(&mut browser);
    assert!(matches!(browser.listing(), Listing::Window(_)));
    assert_eq!(browser.listing().count(), Some(181));
    fs::write(catalog.root().join("gb/1.gb"), []).unwrap();
    assert!(browser.select(120));
    settle(&mut browser);
    browser.back();
    all(&mut browser);
    assert_eq!(browser.index(), 120);
    assert_eq!(survey_games(&browser), 181);
    catalog
        .metadata_games(extensions, Some("gb"))
        .next()
        .unwrap()
        .unwrap();
    catalog.checkpoint().unwrap();
    assert!(catalog.all_games_view(extensions, 16).is_err());
    browser.request_rows(&[0]);
    settle(&mut browser);
    assert_eq!(browser.listing().count(), Some(182));
    assert_eq!(browser.index(), 121);
    browser
        .indexed
        .take()
        .unwrap()
        .shutdown(Instant::now() + Duration::from_secs(2))
        .unwrap();
}

#[test]
fn managed_root_survey_can_reconcile_before_open() {
    let (home, catalog) = setup();
    let root = catalog.root().to_owned();
    drop(catalog);
    let mut browser = Browser::managed(
        root.clone(),
        home.path().into(),
        &["gb", "nes"],
        Default::default(),
    );
    settle(&mut browser);
    assert!(browser.manages_catalog());
    let last = browser.listing().count().unwrap() - 1;
    browser.select(last);
    assert!(browser.catalog.all_games_view(&["gb", "nes"], 16).is_err());
    assert_eq!(survey_games(&browser), 180);
    fs::write(root.join("gb/0.gb"), []).unwrap();
    all(&mut browser);
    assert_eq!(browser.listing().count(), Some(180));
    browser.reload();
    settle(&mut browser);
    assert_eq!(browser.listing().count(), Some(181));
    browser.shutdown().unwrap();
}

#[test]
fn managed_partial_read_preserves_other_systems_and_recovers() {
    let (home, catalog) = setup();
    fs::create_dir(catalog.root().join("nes")).unwrap();
    fs::write(catalog.root().join("nes/Broken.nes"), []).unwrap();
    let xml = home.path().join("ES-DE/gamelists/nes/gamelist.xml");
    fs::create_dir_all(xml.parent().unwrap()).unwrap();
    fs::write(&xml, "<bad>").unwrap();
    let mut browser = managed(&home, &catalog);
    all(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::PartialRead));
    assert_eq!(browser.listing().count(), Some(180));
    assert_eq!(survey_games(&browser), 180);
    browser.select(95);
    browser.back();
    all(&mut browser);
    assert_eq!(browser.index(), 95);
    assert_eq!(fs::read_to_string(&xml).unwrap(), "<bad>");
    fs::write(&xml, "<gameList/>").unwrap();
    catalog.invalidate();
    browser.reload();
    settle(&mut browser);
    assert!(matches!(browser.listing(), Listing::Window(_)));
    assert_eq!(browser.listing().count(), Some(181));
}

#[test]
fn arranged_queries_use_the_owner_index_without_rescanning() {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    fs::rename(catalog.root().join("gb"), home.path().join("away")).unwrap();
    for mode in [
        Arrange::Search("b".into()),
        Arrange::MostPlayed,
        Arrange::Unplayed,
    ] {
        browser.arrange(mode.clone());
        settle(&mut browser);
        assert!(matches!(browser.listing(), Listing::Window(_)));
        assert_eq!(
            browser.listing().count(),
            Some(if matches!(mode, Arrange::Search(_)) {
                90
            } else {
                180
            })
        );
        let distant = if browser.index() < 45 { 89 } else { 0 };
        assert!(browser.listing().get(distant).is_none());
        browser.select(distant);
        settle(&mut browser);
        assert!(browser.game_selected());
    }
}

#[test]
fn physical_windows_restore_nested_cursors_and_discard_child_work_on_back() {
    let (home, catalog) = setup();
    for i in 0..100 {
        fs::create_dir(catalog.root().join(format!("gb/Folder{i:03}"))).unwrap();
    }
    let mut browser = start(&home, &catalog);
    browser.open(0, false);
    settle(&mut browser);
    assert!(matches!(browser.listing(), Listing::Window(_)));
    assert!(browser.window_group(true));
    settle(&mut browser);
    assert_eq!(browser.index(), 100);
    browser.open(100, false);
    settle(&mut browser);
    assert!(browser.listing().get(120).is_none());
    browser.select(120);
    settle(&mut browser);
    drop(browser);
    let mut browser = start(&home, &catalog);
    assert_eq!(browser.depth(), 2);
    assert_eq!(browser.open(browser.index(), true).unwrap().name, "B120");
    browser.request_rows(&[3]);
    browser.back();
    settle(&mut browser);
    assert_eq!(browser.index(), 100);
    assert_eq!(browser.listing().count(), Some(101));
    browser.select(2);
    settle(&mut browser);
    assert!(
        matches!(browser.listing().get(2), Some(Entry::Folder(Location::Folder(f))) if f.name == "Folder002")
    );
}

fn shortcut(browser: &mut Browser, location: Location) {
    let Listing::Ready(root) = browser.listing() else {
        panic!()
    };
    let index = root
        .iter()
        .position(|e| *e == Entry::Folder(location.clone()))
        .unwrap();
    browser.open(index, false);
    settle(browser);
    assert_eq!(browser.location(), &location);
}

#[test]
fn successive_unfavorites_select_the_first_surviving_successor() {
    let (home, catalog) = setup();
    let mut b = managed(&home, &catalog);
    all(&mut b);
    for i in 0..4 {
        b.select(i);
        b.toggle_favorite();
        settle(&mut b);
    }
    b.back();
    shortcut(&mut b, Location::Favorites);
    assert_eq!(b.listing().count(), Some(4));
    // Both toggles refer to the original window, before polling either save.
    b.select(0);
    b.toggle_favorite();
    assert!(b.select(1));
    b.toggle_favorite();
    settle(&mut b);
    assert_eq!(b.listing().count(), Some(2));
    assert_eq!(b.open(b.index(), true).unwrap().name, "A002");
}

#[test]
fn favorites_and_recent_requery_after_commits_and_preserve_details_by_identity() {
    let (home, catalog) = setup();
    let mut browser = managed(&home, &catalog);
    all(&mut browser);
    browser.toggle_favorite();
    browser.played();
    settle(&mut browser);
    browser.select(1);
    browser.toggle_favorite();
    settle(&mut browser);
    browser.back();
    shortcut(&mut browser, Location::Recent);
    assert!(matches!(browser.listing(), Listing::Window(_)));
    assert_eq!(browser.listing().count(), Some(1));
    assert_eq!(browser.open(0, true).unwrap().name, "A000");
    browser.back();
    shortcut(&mut browser, Location::Favorites);
    assert!(matches!(browser.listing(), Listing::Window(_)));
    assert_eq!(browser.listing().count(), Some(2));
    browser.toggle_favorite();
    browser.open(1, false);
    settle(&mut browser);
    assert_eq!(browser.details().unwrap().name, "A001");
    assert_eq!(browser.index(), 0);
    browser.back();
    browser.toggle_favorite();
    browser.toggle_favorite();
    settle(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(true));
    browser.toggle_favorite();
    browser.open(0, false);
    settle(&mut browser);
    assert!(browser.details().is_none());
    assert_eq!(browser.location(), &Location::Root);
}

#[test]
fn large_system_and_collection_menus_restore_shortcuts_and_nested_history() {
    let (home, catalog) = setup();
    let collections = catalog.data_dir().join("collections");
    fs::create_dir(&collections).unwrap();
    for i in 0..90 {
        let system = catalog.root().join(format!("system{i:02}"));
        fs::create_dir(&system).unwrap();
        fs::write(system.join("Title.gb"), []).unwrap();
        fs::write(
            collections.join(format!("custom-Set{i:02}.cfg")),
            "%ROMPATH%/gb/Shelf/A000.gb\n",
        )
        .unwrap();
    }
    let mut browser = start(&home, &catalog);
    assert!(matches!(browser.listing(), Listing::Window(_)));
    assert!(browser.listing().get(80).is_none());
    browser.select(80);
    settle(&mut browser);
    let selected = browser.page.selected().unwrap().path().unwrap().to_owned();
    browser.open(80, false);
    settle(&mut browser);
    browser.back();
    settle(&mut browser);
    assert_eq!(
        browser.page.selected().unwrap().path(),
        Some(selected.as_path())
    );
    browser.select(0);
    settle(&mut browser);
    browser.open(0, false);
    settle(&mut browser);
    assert_eq!(browser.location(), &Location::Collections);
    assert!(matches!(browser.listing(), Listing::Window(_)));
    browser.select(70);
    settle(&mut browser);
    browser.open(70, false);
    settle(&mut browser);
    assert!(matches!(browser.location(), Location::Playlist(_)));
    browser.shutdown().unwrap();
    let mut restored = start(&home, &catalog);
    assert!(matches!(restored.location(), Location::Playlist(_)));
    restored.back();
    settle(&mut restored);
    assert_eq!(restored.index(), 70);
    restored.back();
    settle(&mut restored);
    assert_eq!(restored.location(), &Location::Root);
    assert!(matches!(
        restored.page.selected(),
        Some(Entry::Folder(Location::Collections))
    ));
}

#[test]
fn playlist_windows_filter_reorder_and_drop_played_games() {
    let (home, catalog) = setup();
    let collections = catalog.data_dir().join("collections");
    fs::create_dir(&collections).unwrap();
    let lines: String = (0..90)
        .map(|n| format!("%ROMPATH%/gb/Shelf/A{n:03}.gb\n"))
        .collect();
    fs::write(collections.join("custom-Set.cfg"), lines).unwrap();
    let mut browser = start(&home, &catalog);
    shortcut(&mut browser, Location::Collections);
    browser.open(0, false);
    settle(&mut browser);
    assert!(matches!(browser.listing(), Listing::Window(_)));
    assert!(browser.listing().get(80).is_none());
    browser.select(80);
    settle(&mut browser);
    browser.arrange(Arrange::FavoritesFirst);
    settle(&mut browser);
    assert_eq!(browser.index(), 80);
    browser.toggle_favorite();
    settle(&mut browser);
    assert_eq!(browser.index(), 0);
    assert_eq!(browser.open(0, true).unwrap().name, "A080");
    browser.arrange(Arrange::Unplayed);
    settle(&mut browser);
    browser.played();
    settle(&mut browser);
    assert_eq!(browser.listing().count(), Some(89));
    assert_ne!(browser.open(browser.index(), true).unwrap().name, "A080");
    browser.back();
    settle(&mut browser);
    assert_eq!(browser.listing().count(), Some(90));
}

fn unplayed_shelf(home: &tempfile::TempDir, catalog: &Catalog) -> Browser {
    let mut browser = start(home, catalog);
    for _ in 0..2 {
        browser.open(0, false);
        settle(&mut browser);
    }
    browser.arrange(Arrange::Unplayed);
    settle(&mut browser);
    browser
}

#[test]
fn title_jump_survives_an_unplayed_refresh_that_makes_the_folder_resident() {
    let (home, catalog) = shelf(65, 30);
    let mut browser = unplayed_shelf(&home, &catalog);
    assert!(matches!(browser.listing(), Listing::Window(_)));
    assert_eq!(browser.open(0, true).unwrap().name, "A000");
    browser.played();
    browser.finished_playing(Duration::from_secs(1));
    assert!(browser.jump_group(true));
    settle(&mut browser);
    assert!(matches!(browser.listing(), Listing::Ready(entries) if entries.len() == 64));
    assert_eq!(browser.open(browser.index(), true).unwrap().name, "B030");
}

#[test]
fn unplayed_removal_in_a_resident_folder_cannot_retarget_details() {
    let (home, catalog) = shelf(2, 1);
    let mut browser = unplayed_shelf(&home, &catalog);
    browser.played();
    browser.open(0, false);
    assert_eq!(browser.details().unwrap().name, "A000");
    settle(&mut browser);
    assert!(browser.details().is_none());
    assert_eq!(browser.open(browser.index(), true).unwrap().name, "B001");
}

#[test]
fn unplayed_removal_rebases_a_jump_to_a_still_unloaded_row() {
    let (home, catalog) = setup();
    let mut browser = managed(&home, &catalog);
    all(&mut browser);
    browser.arrange(Arrange::Unplayed);
    settle(&mut browser);
    browser.played();
    browser.select(120);
    settle(&mut browser);
    assert_eq!(browser.listing().count(), Some(179));
    assert_eq!(browser.open(browser.index(), true).unwrap().name, "B120");
}

#[test]
fn system_window_keeps_validated_links_but_excludes_hidden_subtrees() {
    let (home, catalog) = setup();
    for i in 0..75 {
        fs::write(catalog.root().join(format!("gb/Game{i:03}.gb")), []).unwrap();
    }
    fs::create_dir(catalog.root().join("gb/Secret")).unwrap();
    fs::write(catalog.root().join("gb/Secret/Hidden.gb"), []).unwrap();
    let xml = catalog.data_dir().join("gamelists/gb/gamelist.xml");
    fs::create_dir_all(xml.parent().unwrap()).unwrap();
    fs::write(xml, "<gameList><folder><path>./Shelf</path><folderlink>A000.gb</folderlink></folder><folder><path>./Secret</path><hidden>true</hidden></folder></gameList>").unwrap();
    let mut browser = managed(&home, &catalog);
    let Listing::Ready(root) = browser.listing() else {
        panic!()
    };
    let system = root
        .iter()
        .position(|e| matches!(e, Entry::Folder(Location::Folder(_))))
        .unwrap();
    browser.open(system, false);
    settle(&mut browser);
    assert!(matches!(browser.listing(), Listing::Window(_)));
    assert_eq!(browser.listing().count(), Some(76));
    assert!(browser.linked_selected());
    assert_eq!(browser.open(0, true).unwrap().name, "A000");
    browser.open(0, false);
    settle(&mut browser);
    browser.played();
    settle(&mut browser);
    browser.back();
    settle(&mut browser);
    assert_eq!(browser.open(0, true).unwrap().play_count(), 1);
}

#[test]
fn an_unloaded_move_accounts_for_all_unplayed_removals_on_the_way() {
    let (home, catalog) = setup();
    let mut browser = unplayed_shelf(&home, &catalog);
    browser.played();
    assert!(browser.select(1));
    browser.played();
    assert!(browser.select(120));
    settle(&mut browser);
    assert_eq!(browser.listing().count(), Some(178));
    assert_eq!(browser.selected_game().unwrap().name, "B120");
}

#[test]
fn a_missing_rom_in_a_live_search_is_not_a_rename() {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    browser.arrange(Arrange::Search("A".into()));
    settle(&mut browser);
    browser.open(2, false);
    fs::remove_file(&browser.details().unwrap().path).unwrap();
    catalog.index_game_system("gb", &["gb"]).unwrap();
    browser.request_rows(&[80]);
    settle(&mut browser);
    assert!(browser.details().is_none());
    assert!(matches!(
        browser.listing(),
        Listing::Failed(io::ErrorKind::NotFound)
    ));
    assert!(browser.open(browser.index(), true).is_none());
}

#[test]
fn root_shortcut_counts_use_the_explicit_index_without_portable_reads() {
    let (home, catalog) = shelf(53, 53);
    let xml = catalog.data_dir().join("gamelists/gb/gamelist.xml");
    fs::create_dir_all(xml.parent().unwrap()).unwrap();
    let games: String = (0..53).map(|i| format!("<game><path>./Shelf/A{i:03}.gb</path><favorite>true</favorite><playcount>1</playcount></game>")).collect();
    fs::write(xml, format!("<gameList>{games}</gameList>")).unwrap();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    fs::rename(catalog.root().join("gb"), home.path().join("away")).unwrap();
    browser.request_root_counts(&[0, 2, 3]);
    settle(&mut browser);
    assert_eq!(
        [0, 1, 2, 3].map(|i| browser.root_game_count(i)),
        [Some(RECENT_LIMIT), None, Some(53), Some(53)]
    );
}

#[test]
fn managed_tile_counts_do_not_start_maintenance_or_hold_the_catalog_after_handoff() {
    let (home, catalog) = shelf(3, 3);
    let root = catalog.root().to_owned();
    drop(catalog);
    let start = || {
        Browser::managed(
            root.clone(),
            home.path().into(),
            &["gb"],
            Default::default(),
        )
    };
    let mut browser = start();
    settle(&mut browser);
    browser.request_root_counts(&[1, 0]);
    settle(&mut browser);
    assert_eq!(browser.root_game_count(0), Some(3));
    assert_eq!(browser.root_game_count(1), Some(3));
    assert!(browser.catalog.all_games_view(&["gb"], 16).is_err());
    browser.reload();
    settle(&mut browser);
    browser.request_root_counts(&[0, 1]);
    let mut next = start();
    next.follow(browser);
    settle(&mut next);
    assert!(next.manages_catalog());
    next.shutdown().unwrap();
}

#[test]
fn nonresident_root_tiles_wait_for_rows_and_use_the_latest_viewport_only() {
    let (home, catalog) = shelf(1, 1);
    for i in 0..90 {
        let system = catalog.root().join(format!("system{i:02}"));
        fs::create_dir(&system).unwrap();
        fs::write(system.join("Title.gb"), []).unwrap();
    }
    let mut browser = start(&home, &catalog);
    assert!(browser.listing().get(80).is_none());
    browser.request_rows(&[79, 80]);
    browser.request_root_counts(&[79, 80]);
    browser.request_root_counts(&[80]);
    settle(&mut browser);
    assert_eq!(browser.root_game_count(79), None);
    assert_eq!(browser.root_game_count(80), Some(1));
    assert!(browser.listing().get(40).is_none());
}
