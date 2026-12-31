use super::*;
use std::fs;

fn library(
    lookup: impl FnMut(&str, &str) -> Lookup + Send + 'static,
) -> (tempfile::TempDir, Browser) {
    games(&["A.gb", "B.gb"], lookup)
}

fn games(
    names: &[&str],
    mut lookup: impl FnMut(&str, &str) -> Lookup + Send + 'static,
) -> (tempfile::TempDir, Browser) {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("roms");
    fs::create_dir_all(root.join("gb")).unwrap();
    for name in names {
        fs::write(root.join("gb").join(name), []).unwrap();
    }
    let mut browser = Browser::new(root, home.path().into(), &["gb"], ListingOptions::default());
    browser.metadata.worker =
        Some(Worker::start(browser.catalog.clone(), move |id, stem, _| lookup(id, stem)).unwrap());
    drain(&mut browser);
    browser.open(0, false);
    drain(&mut browser);
    assert!(browser.game_selected());
    (home, browser)
}

fn drain(browser: &mut Browser) -> Vec<Update> {
    let mut updates = vec![];
    let end = Instant::now() + Duration::from_secs(5);
    while browser.loading() || browser.polling_history() {
        assert!(Instant::now() < end);
        updates.extend(browser.poll());
        thread::yield_now();
    }
    updates
}

fn settle(browser: &mut Browser) {
    browser.request_metadata(true);
    browser.metadata.due = browser.metadata.due.map(|_| Instant::now());
    browser.poll();
}

fn settle_nearby(browser: &mut Browser) {
    browser.request_nearby_metadata(true);
    browser.metadata.due = browser.metadata.due.map(|_| Instant::now());
    browser.poll();
}

#[test]
fn settled_window_loads_selected_first_then_adjacent_rows_and_only_the_new_edge() {
    let (calls, observed) = mpsc::channel();
    let (_home, mut b) = games(&["A.gb", "B.gb", "C.gb", "D.gb", "E.gb"], move |_, stem| {
        calls.send(stem.to_owned()).unwrap();
        let mut data = matched();
        data.name = format!("Title {stem}");
        Ok(Some(data))
    });
    b.request_nearby_metadata(true);
    assert!(b.select(2));
    b.artwork(true);
    settle_nearby(&mut b);
    drain(&mut b);
    assert_eq!(observed.try_iter().collect::<Vec<_>>(), ["C", "D", "B"]);
    assert_eq!(b.index(), 2);
    assert_eq!(b.open(2, true).unwrap().name, "Title C");
    assert_eq!(b.open(3, true).unwrap().name, "Title D");
    assert!(
        b.artwork(true).is_some(),
        "prefetched cover is ready on arrival"
    );
    settle_nearby(&mut b);
    drain(&mut b);
    assert_eq!(observed.try_iter().collect::<Vec<_>>(), ["E"]);
    b.select(4);
    settle_nearby(&mut b);
    drain(&mut b);
    assert_eq!(
        observed.try_recv(),
        Err(TryRecvError::Empty),
        "do not wrap to A"
    );
}

#[test]
fn a_local_selection_still_prefetches_missing_neighbours_and_ignores_populated_ones() {
    let (calls, observed) = mpsc::channel();
    let (home, mut b) = games(&["A.gb", "B.gb", "C.gb"], move |_, stem| {
        calls.send(stem.to_owned()).unwrap();
        Ok(None)
    });
    let covers = home.path().join("ES-DE/downloaded_media/gb/covers");
    fs::create_dir_all(&covers).unwrap();
    for name in ["B.png", "C.png"] {
        fs::write(covers.join(name), []).unwrap();
    }
    b.select(1);
    settle(&mut b);
    drain(&mut b);
    assert_eq!(observed.try_recv(), Err(TryRecvError::Empty));
    settle_nearby(&mut b);
    drain(&mut b);
    assert_eq!(observed.try_iter().collect::<Vec<_>>(), ["A"]);
}

#[test]
fn moving_onto_a_prefetch_reuses_it_but_leaving_the_window_cancels_the_rest() {
    let (calls, observed) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    let (home, mut b) = games(&["A.gb", "B.gb", "C.gb", "D.gb", "E.gb"], move |_, stem| {
        calls.send(stem.to_owned()).unwrap();
        if matches!(stem, "B" | "C") {
            wait.recv().unwrap();
            return Ok(Some(matched()));
        }
        Ok(None)
    });
    settle_nearby(&mut b);
    let next = || observed.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(next(), "A");
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(stem) = observed.try_recv() {
            assert_eq!(stem, "B");
            break;
        }
        b.poll();
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    b.select(1);
    settle_nearby(&mut b);
    resume.send(()).unwrap();
    while !matches!(b.poll(), Some(Update::Metadata)) {
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    assert_eq!(b.open(1, true).unwrap().name, matched().name);
    b.poll();
    assert_eq!(next(), "C");
    b.select(4);
    settle_nearby(&mut b);
    resume.send(()).unwrap();
    drain(&mut b);
    assert_eq!(observed.try_iter().collect::<Vec<_>>(), ["E", "D"]);
    assert!(
        !home
            .path()
            .join("ES-DE/downloaded_media/gb/miximages/C.webp")
            .exists()
    );
}

fn matched() -> Enrichment {
    let mut bytes = Vec::new();
    image_webp::WebPEncoder::new(&mut bytes)
        .encode(&[1, 2, 3], 1, 1, image_webp::ColorType::Rgb8)
        .unwrap();
    Enrichment {
        name: "A new title".into(),
        description: Some("Example".into()),
        rating: Some(0.9),
        artwork: Some(bytes),
        ..Default::default()
    }
}

#[test]
fn settled_match_updates_details_and_clean_preview_without_resorting_or_losing_activity() {
    let (_home, mut b) = library(|id, stem| {
        assert_eq!((id, stem), ("gb", "B"));
        Ok(Some(matched()))
    });
    b.arrange(Arrange::Rating);
    drain(&mut b);
    b.request_metadata(true);
    assert!(b.select(1));
    b.artwork(true);
    drain(&mut b);
    assert!(b.artwork(true).is_none());
    b.toggle_favorite();
    b.open(1, false);
    settle(&mut b);
    let updates = drain(&mut b);
    assert!(updates.contains(&Update::Metadata));
    let game = b.details().unwrap();
    assert!(game.is_favorite());
    assert_eq!(game.name, "A new title");
    assert_eq!(game.metadata.description(), Some("Example"));
    assert!(game.path.ends_with("B.gb"));
    b.back();
    assert_eq!(b.index(), 1);
    assert_eq!(b.favorite_selected(), Some(true));
    assert!(updates.contains(&Update::Artwork));
    let (w, h, _) = b.artwork(true).unwrap();
    assert_eq!((w, h), (1, 1));
    b.arrange(Arrange::Default);
    drain(&mut b);
    b.arrange(Arrange::Rating);
    drain(&mut b);
    assert!(b.open(0, true).unwrap().path.ends_with("B.gb"));
}

#[test]
fn scrolling_and_local_content_never_reach_the_provider() {
    let (calls, observed) = mpsc::channel();
    let (home, mut b) = library(move |_, stem| {
        calls.send(stem.to_owned()).unwrap();
        Ok(None)
    });
    b.request_nearby_metadata(true);
    let before = b.metadata.due.unwrap() - Duration::from_millis(1);
    b.metadata
        .poll(b.page.metadata_games(true), &b.catalog, before);
    b.request_nearby_metadata(false);
    assert!(!b.loading());
    let list = home.path().join("ES-DE/gamelists/gb");
    fs::create_dir_all(&list).unwrap();
    fs::write(
        list.join("gamelist.xml"),
        "<gameList><game><path>./A.gb</path><desc>Mine</desc></game></gameList>",
    )
    .unwrap();
    let art = home.path().join("ES-DE/downloaded_media/gb/marquees");
    fs::create_dir_all(&art).unwrap();
    fs::write(art.join("B.png"), []).unwrap();
    for index in [0, 1] {
        b.select(index);
        settle_nearby(&mut b);
        drain(&mut b);
    }
    assert_eq!(observed.try_recv(), Err(TryRecvError::Empty));
}

#[test]
fn a_slow_provider_cannot_hold_up_navigation_or_publish_after_selection_changes() {
    let (calls, observed) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    let (home, mut b) = library(move |_, stem| {
        calls.send(stem.to_owned()).unwrap();
        if stem == "A" {
            wait.recv().unwrap();
            Ok(Some(matched()))
        } else {
            Ok(None)
        }
    });
    settle(&mut b);
    assert_eq!(observed.recv_timeout(Duration::from_secs(5)).unwrap(), "A");
    b.select(1);
    settle(&mut b);
    assert!(b.open(1, true).unwrap().path.ends_with("B.gb"));
    resume.send(()).unwrap();
    drain(&mut b);
    assert_eq!(observed.try_recv().unwrap(), "B");
    assert!(!home.path().join("ES-DE/gamelists").exists());
    b.request_metadata(false);
    b.request_metadata(true);
    assert!(!b.loading(), "remember an unmatched game across visits");
}

#[test]
fn a_failed_preflight_can_retry_on_the_next_visit() {
    let (home, mut b) = library(|_, _| Ok(Some(matched())));
    let rom = home.path().join("roms/gb/A.gb");
    fs::remove_file(&rom).unwrap();
    settle(&mut b);
    assert!(!drain(&mut b).contains(&Update::Metadata));
    b.request_metadata(false);
    fs::write(rom, []).unwrap();
    settle(&mut b);
    assert!(drain(&mut b).contains(&Update::Metadata));
}

#[test]
fn metadata_never_holds_a_listing_and_repairs_reads_that_cross_publication() {
    let (_home, mut b) = library(|_, _| unreachable!());
    let game = b.open(0, true).unwrap();
    let stale = PageRead {
        entries: vec![Entry::Game(game.clone())],
        local: None,
        partial: false,
    };
    assert!(b.queue_edit(game, saves::Edit::Metadata(Box::new(matched()))));
    let saves = b.saves.as_ref().unwrap();
    assert!(!saves.affects(b.location()));
    assert!(!saves.affects(&Location::AllGames));
    let (tx, rx) = mpsc::channel();
    b.page.listing = Listing::Reading;
    b.pending = Some(rx);
    tx.send(Ok(stale)).unwrap();
    let updates = drain(&mut b);
    assert_eq!(updates, [Update::Listing, Update::Metadata]);
    assert_eq!(b.open(0, true).unwrap().name, matched().name);
}

#[test]
fn a_failed_write_can_retry_without_leaving_the_game() {
    let mut first = true;
    let (_home, mut b) = library(move |_, _| {
        let mut result = matched();
        if std::mem::take(&mut first) {
            result.description = Some("invalid\0XML".into());
        }
        Ok(Some(result))
    });
    settle(&mut b);
    assert!(!drain(&mut b).contains(&Update::Metadata));
    let retry = b.metadata_deadline().expect("retry failed write");
    b.metadata
        .poll(b.page.metadata_games(false), &b.catalog, retry);
    assert!(drain(&mut b).contains(&Update::Metadata));
}

#[test]
fn a_failed_neighbour_write_retries_only_that_row_without_moving_the_cursor() {
    let (calls, observed) = mpsc::channel();
    let mut first = true;
    let (_home, mut b) = library(move |_, stem| {
        calls.send(stem.to_owned()).unwrap();
        let mut data = matched();
        if stem == "B" && std::mem::take(&mut first) {
            data.description = Some("invalid\0XML".into());
        }
        Ok(Some(data))
    });
    settle_nearby(&mut b);
    drain(&mut b);
    assert!(
        b.metadata_deadline().is_some(),
        "retry the failed neighbour"
    );
    b.metadata.retry = Some(Instant::now());
    b.poll();
    assert!(drain(&mut b).contains(&Update::Metadata));
    assert_eq!(observed.try_iter().collect::<Vec<_>>(), ["A", "B", "B"]);
    assert_eq!(b.index(), 0);
    assert_eq!(b.open(1, true).unwrap().name, matched().name);
    assert_eq!(b.metadata_deadline(), None);
}

#[test]
fn an_outage_backs_off_across_games_without_changing_the_library() {
    let (calls, observed) = mpsc::channel();
    let (home, mut b) = library(move |_, _| {
        calls.send(()).unwrap();
        Err(())
    });
    settle_nearby(&mut b);
    drain(&mut b);
    assert_eq!(
        observed.try_iter().count(),
        1,
        "don't try the next row during an outage"
    );
    b.select(1);
    b.request_nearby_metadata(true);
    assert!(!b.loading());
    assert_eq!(b.notice(), None);
    let retry = b.metadata_deadline().unwrap();
    b.metadata
        .poll(b.page.metadata_games(true), &b.catalog, retry);
    drain(&mut b);
    assert_eq!(
        observed.try_iter().count(),
        1,
        "retry once while still selected"
    );
    assert_eq!(b.metadata_deadline(), None);
    assert!(!home.path().join("ES-DE/gamelists").exists());
}
