use super::*;
use std::fs;
use std::time::Instant;

fn setup() -> (tempfile::TempDir, Catalog) {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("roms");
    let state = home.path().join("state");
    fs::create_dir(&state).unwrap();
    fs::create_dir(home.path().join("ES-DE")).unwrap();
    fs::create_dir_all(root.join("gb/Shelf")).unwrap();
    for i in 0..180 {
        let group = if i < 90 { 'A' } else { 'B' };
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

fn favorite_during_jump(group: bool, save_first: bool) {
    let (home, catalog) = setup();
    catalog.index_all_games(&["gb"]).unwrap();
    let mut browser = start(&home, &catalog);
    all(&mut browser);
    let action = Action::Favorite(true);
    let saved = catalog
        .commit(&browser.open(0, true).unwrap(), action)
        .unwrap();
    let complete = |browser: &mut Browser| browser.saved(saved.game, action, saved.parent);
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
