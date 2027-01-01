use super::*;
use retroflux_library::Enrichment;
use retroflux_metadata::{Match, Provider};
use std::fs;
use std::sync::Mutex;

type Lookup = io::Result<Option<Enrichment>>;
type Handler = dyn FnMut(&str, &str) -> Lookup + Send;

#[derive(Clone)]
struct Fixture(Arc<Mutex<Box<Handler>>>);

impl Provider for Fixture {
    fn identify(&mut self, system: &str, stems: &[&str]) -> io::Result<Vec<Option<Match>>> {
        let mut lookup = self.0.lock().unwrap();
        stems
            .iter()
            .map(|stem| {
                let Some(mut data) = lookup(system, stem)? else {
                    return Ok(None);
                };
                let path = data
                    .artwork
                    .take()
                    .map(|_| format!("/{system}/{stem}.webp"));
                Ok(Some((data, path)))
            })
            .collect()
    }

    fn artwork(&self, _: &str) -> io::Result<Vec<u8>> {
        Ok(matched().artwork.unwrap())
    }
}

fn library(
    lookup: impl FnMut(&str, &str) -> Lookup + Send + 'static,
) -> (tempfile::TempDir, Browser) {
    games(&["A.gb", "B.gb"], lookup)
}

fn games(
    names: &[&str],
    lookup: impl FnMut(&str, &str) -> Lookup + Send + 'static,
) -> (tempfile::TempDir, Browser) {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("roms");
    fs::create_dir_all(root.join("gb")).unwrap();
    for name in names {
        fs::write(root.join("gb").join(name), []).unwrap();
    }
    let mut browser = Browser::new(root, home.path().into(), &["gb"], ListingOptions::default());
    install_provider(&mut browser, Duration::from_millis(25), lookup);
    drain(&mut browser);
    browser.open(0, false);
    drain(&mut browser);
    assert!(browser.game_selected());
    (home, browser)
}

fn install_provider(
    browser: &mut Browser,
    settle: Duration,
    lookup: impl FnMut(&str, &str) -> Lookup + Send + 'static,
) {
    browser.metadata.service = Some(
        Service::with_provider(
            browser.catalog.clone(),
            browser.root.clone(),
            browser.base.clone(),
            browser.extensions.clone(),
            Mode::Scoped,
            Fixture(Arc::new(Mutex::new(Box::new(lookup)))),
            settle,
            Duration::from_millis(150),
        )
        .unwrap(),
    );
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

fn through_retry(browser: &mut Browser) -> Vec<Update> {
    let mut updates = drain(browser);
    let end = Instant::now() + Duration::from_secs(5);
    while browser.metadata_deadline().is_some() || browser.loading() {
        assert!(Instant::now() < end);
        updates.extend(browser.poll());
        thread::sleep(Duration::from_millis(1));
    }
    updates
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
    b.request_nearby_metadata(true);
    drain(&mut b);
    assert_eq!(observed.try_iter().collect::<Vec<_>>(), ["C", "D", "B"]);
    assert_eq!(b.index(), 2);
    assert_eq!(b.open(2, true).unwrap().name, "Title C");
    assert_eq!(b.open(3, true).unwrap().name, "Title D");
    assert!(
        b.artwork(true).is_some(),
        "prefetched cover is ready on arrival"
    );
    b.request_nearby_metadata(true);
    drain(&mut b);
    assert_eq!(observed.try_iter().collect::<Vec<_>>(), ["E"]);
    b.select(4);
    b.request_nearby_metadata(true);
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
    b.request_metadata(true);
    drain(&mut b);
    assert_eq!(observed.try_recv(), Err(TryRecvError::Empty));
    b.request_nearby_metadata(true);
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
    b.request_nearby_metadata(true);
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
    b.request_nearby_metadata(true);
    resume.send(()).unwrap();
    while !matches!(b.poll(), Some(Update::Metadata)) {
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    assert_eq!(b.open(1, true).unwrap().name, matched().name);
    b.poll();
    assert_eq!(next(), "C");
    b.select(4);
    b.request_nearby_metadata(true);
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

fn indexed_titles() -> (tempfile::TempDir, Browser) {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("roms");
    fs::create_dir_all(root.join("gb")).unwrap();
    for name in ["Match One.gb", "Match Two.gb"] {
        fs::write(root.join("gb").join(name), []).unwrap();
    }
    let mut b = Browser::managed(root, home.path().into(), &["gb"], ListingOptions::default());
    drain(&mut b);
    install_provider(&mut b, Duration::from_millis(25), |_, _| {
        Ok(Some(Enrichment {
            name: "Renamed".into(),
            ..Default::default()
        }))
    });
    b.open(b.listing().count().unwrap() - 1, false);
    drain(&mut b);
    (home, b)
}

#[test]
fn losing_the_last_title_match_does_not_leave_a_favorites_search() {
    let (_home, mut b) = indexed_titles();
    b.toggle_favorite();
    drain(&mut b);
    b.back();
    b.enter(Location::Favorites);
    b.arrange(Arrange::Search("match".into()));
    drain(&mut b);
    assert_eq!(b.listing().count(), Some(1));
    b.request_metadata(true);
    drain(&mut b);
    assert_eq!(b.arrangement(), &Arrange::Search("match".into()));
    assert_eq!(b.listing().count(), Some(0));
}

// Drive an offscreen commit through the real coordinator, independently of
// browser focus. The notification is the barrier, not a scheduling delay.
fn background_download(browser: &mut Browser, game: Game) -> Vec<Update> {
    let service = browser.metadata.service.as_mut().unwrap();
    let (send, hit) = mpsc::channel();
    service.set_waker(move || {
        let _ = send.send(());
    });
    service.viewport(vec![game]);
    hit.recv_timeout(Duration::from_secs(5)).unwrap();
    let updates = drain(browser);
    assert!(updates.contains(&Update::Metadata), "{updates:?}");
    updates
}

#[test]
fn a_background_download_outside_favorites_does_not_replace_the_listing() {
    let (_home, mut b) = indexed_titles();
    let outside = b.open(1, true).unwrap();
    b.select(0);
    b.toggle_favorite();
    drain(&mut b);
    b.back();
    b.enter(Location::Favorites);
    drain(&mut b);
    assert!(matches!(b.listing(), Listing::Window(_)));
    assert_eq!(b.listing().count(), Some(1));
    let before = b.selected_game().unwrap().path.clone();
    assert_ne!(outside.path, before);
    let updates = background_download(&mut b, outside);
    assert_eq!(b.listing().count(), Some(1));
    assert_eq!(b.selected_game().unwrap().path, before);
    assert!(!updates.contains(&Update::Listing), "{updates:?}");
}

#[test]
fn a_search_can_lose_the_selected_match_before_its_batch_notification_arrives() {
    let (_home, mut b) = indexed_titles();
    b.arrange(Arrange::Search("match".into()));
    drain(&mut b);
    assert_eq!(b.listing().count(), Some(2));
    b.select(0);
    let (send, hit) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    // Pause the publisher after notifying the first path. Both titles have
    // already committed in one transaction, including the game in Details.
    let gate = Mutex::new(Some(wait));
    b.metadata.service.as_mut().unwrap().set_waker(move || {
        let first = gate.lock().unwrap().take();
        if let Some(wait) = first {
            send.send(()).unwrap();
            let _ = wait.recv_timeout(Duration::from_secs(8));
        }
    });
    b.request_nearby_metadata(true);
    hit.recv_timeout(Duration::from_secs(5)).unwrap();
    b.open(1, false);
    assert_eq!(b.details().unwrap().name, "Match Two");
    assert_eq!(b.poll(), Some(Update::Metadata));
    assert_eq!(b.metadata_changes().len(), 1);
    let end = Instant::now() + Duration::from_secs(4);
    while !matches!(b.poll(), Some(Update::Listing)) {
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    assert!(b.details().is_none());
    assert_eq!(b.listing().count(), Some(0), "{:?}", b.listing());
    resume.send(()).unwrap();
    drain(&mut b);
    assert_eq!(b.listing().count(), Some(0));
}

#[test]
fn title_search_losing_a_match_closes_details_and_reports_a_listing_change() {
    let (_home, mut b) = indexed_titles();
    b.arrange(Arrange::Search("mAtCh".into()));
    drain(&mut b);
    assert!(matches!(b.listing(), Listing::Window(_)));
    assert_eq!(b.listing().count(), Some(2));
    for remaining in [1, 0] {
        b.open(0, false);
        assert!(b.details().is_some());
        if remaining == 0 {
            // A refresh can see the committed title before the UI drains the
            // notification. Have both results ready before polling either.
            b.flush_navigation();
            drain(&mut b);
            let (send, commit) = mpsc::channel();
            b.metadata.service.as_mut().unwrap().set_waker(move || {
                let _ = send.send(());
            });
            b.request_metadata(true);
            commit.recv_timeout(Duration::from_secs(5)).unwrap();
            let (send, refresh) = mpsc::channel();
            b.wake.rearm();
            b.wake.connect(Arc::new(move || {
                let _ = send.send(());
            }));
            b.refresh_indexed();
            refresh.recv_timeout(Duration::from_secs(5)).unwrap();
        } else {
            b.request_metadata(true);
        }
        let updates = drain(&mut b);
        assert!(updates.contains(&Update::Metadata));
        assert!(updates.contains(&Update::Listing));
        assert_eq!(b.listing().count(), Some(remaining), "{:?}", b.listing());
        assert!(b.details().is_none());
        assert_eq!(b.arrangement(), &Arrange::Search("mAtCh".into()));
        if remaining == 1 {
            assert_eq!(b.open(b.index(), true).unwrap().name, "Match Two");
        }
    }
    assert!(!b.game_selected());
}

#[test]
fn one_turn_delivers_media_paths_before_refiltering_the_only_match() {
    let (home, mut browser) = games(&["Match.gb"], |_, _| Ok(Some(matched())));
    browser.arrange(Arrange::Search("match".into()));
    drain(&mut browser);
    browser.open(0, false);
    let (send, commit) = mpsc::channel();
    browser
        .metadata
        .service
        .as_mut()
        .unwrap()
        .set_waker(move || {
            let _ = send.send(());
        });
    browser.request_metadata(true);
    commit.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut updates = Vec::new();
    browser.drain_updates(|b, update| {
        updates.push(update);
        if update == Update::Metadata {
            assert_eq!(b.metadata_changes(), [home.path().join("roms/gb/Match.gb")]);
            assert!(b.details().is_some());
        }
    });
    assert_eq!(updates, [Update::Metadata, Update::Listing]);
    assert!(browser.details().is_none());
    assert_eq!(browser.listing().count(), Some(0));
}

#[test]
fn resident_title_search_keeps_the_selected_game_when_an_earlier_match_leaves() {
    let (_home, mut b) = games(&["Match One.gb", "Match Two.gb"], |_, stem| {
        Ok((stem == "Match One").then(matched))
    });
    b.arrange(Arrange::Search("MATCH".into()));
    drain(&mut b);
    b.open(1, false);
    b.request_nearby_metadata(true);
    let updates = drain(&mut b);
    assert!(updates.contains(&Update::Metadata));
    assert!(updates.contains(&Update::Listing));
    assert_eq!(b.listing().count(), Some(1));
    assert_eq!(b.index(), 0);
    assert_eq!(b.details().unwrap().name, "Match Two");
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
    b.request_metadata(true);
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
    assert!(b.loading());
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
        b.request_nearby_metadata(true);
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
    b.request_metadata(true);
    assert_eq!(observed.recv_timeout(Duration::from_secs(5)).unwrap(), "A");
    b.select(1);
    b.request_metadata(true);
    assert!(b.open(1, true).unwrap().path.ends_with("B.gb"));
    resume.send(()).unwrap();
    drain(&mut b);
    assert_eq!(observed.try_recv().unwrap(), "B");
    assert!(!home.path().join("ES-DE/gamelists").exists());
    b.request_metadata(false);
    b.request_metadata(true);
    drain(&mut b);
    assert_eq!(
        observed.try_recv(),
        Err(TryRecvError::Empty),
        "remember an unmatched game across visits"
    );
}

#[test]
fn a_missing_rom_can_retry_on_the_next_visit() {
    let (home, mut b) = library(|_, _| Ok(Some(matched())));
    let rom = home.path().join("roms/gb/A.gb");
    fs::remove_file(&rom).unwrap();
    b.request_metadata(true);
    assert!(!drain(&mut b).contains(&Update::Metadata));
    b.request_metadata(false);
    fs::write(rom, []).unwrap();
    b.request_metadata(true);
    assert!(drain(&mut b).contains(&Update::Metadata));
}

#[test]
fn a_failed_preflight_can_retry_on_the_next_visit() {
    let (home, mut b) = library(|_, _| Ok(Some(matched())));
    let list = home.path().join("ES-DE/gamelists/gb/gamelist.xml");
    fs::create_dir_all(&list).unwrap();
    b.request_metadata(true);
    assert!(!drain(&mut b).contains(&Update::Metadata));
    b.request_metadata(false);
    fs::remove_dir(list).unwrap();
    b.request_metadata(true);
    assert!(drain(&mut b).contains(&Update::Metadata));
}

#[test]
fn metadata_never_holds_a_listing_and_repairs_reads_that_cross_publication() {
    let (home, mut b) = library(|_, _| Ok(Some(matched())));
    let game = b.open(0, true).unwrap();
    let stale = PageRead {
        entries: vec![Entry::Game(game)],
        excluded: HashSet::new(),
        local: None,
        partial: false,
    };
    drain(&mut b);
    b.request_metadata(true);
    assert!(!b.polling_history());
    let (tx, rx) = mpsc::channel();
    b.page.listing = Listing::Reading;
    b.pending = Some(rx);
    let end = Instant::now() + Duration::from_secs(5);
    while !home
        .path()
        .join("ES-DE/downloaded_media/gb/miximages/A.webp")
        .exists()
    {
        assert!(Instant::now() < end);
        assert_eq!(b.poll(), None);
        thread::yield_now();
    }
    assert_eq!(b.poll(), None);
    tx.send(Ok(stale)).unwrap();
    assert_eq!(b.poll(), Some(Update::Listing));
    let updates = drain(&mut b);
    assert!(updates.contains(&Update::Metadata));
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
    b.request_metadata(true);
    assert!(!drain(&mut b).contains(&Update::Metadata));
    assert!(through_retry(&mut b).contains(&Update::Metadata));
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
    b.request_nearby_metadata(true);
    assert!(through_retry(&mut b).contains(&Update::Metadata));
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
        Err(io::Error::other("offline"))
    });
    b.request_nearby_metadata(true);
    drain(&mut b);
    assert_eq!(
        observed.try_iter().count(),
        1,
        "don't try the next row during an outage"
    );
    b.select(1);
    b.request_nearby_metadata(true);
    assert_eq!(b.notice(), None);
    assert!(b.metadata_deadline().is_some());
    through_retry(&mut b);
    assert_eq!(
        observed.try_iter().count(),
        1,
        "retry once while still selected"
    );
    assert_eq!(b.metadata_deadline(), None);
    assert!(!home.path().join("ES-DE/gamelists").exists());
}

#[test]
fn failed_startup_defers_repeated_layout_attempts_and_hiding_clears_the_wake() {
    let (_home, mut b) = library(|_, _| unreachable!());
    b.metadata.service = None;
    let deadline = Instant::now() + Duration::from_secs(60);
    b.metadata.retry_start = Some(deadline);
    b.request_metadata(true);
    assert!(b.metadata_service().is_none());
    assert_eq!(b.metadata_deadline(), Some(deadline));
    b.request_metadata(false);
    assert!(b.metadata_deadline().is_none());
}

#[test]
fn hidden_or_scoped_root_does_not_create_a_session() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("roms");
    fs::create_dir_all(root.join("gb")).unwrap();
    let mut b = Browser::new(root, home.path().into(), &["gb"], ListingOptions::default());
    drain(&mut b);
    b.request_library_metadata(false, &[0]);
    b.request_nearby_metadata(true);
    assert!(b.metadata_service().is_none());
    assert_eq!(b.metadata_deadline(), None);
}

#[test]
fn layout_prioritizes_selection_then_distinct_visible_games_then_neighbours() {
    let (_home, mut b) = games(&["A.gb", "B.gb", "C.gb", "D.gb", "E.gb"], |_, _| Ok(None));
    b.select(2);
    b.request_library_metadata(true, &[4, 2, 4, usize::MAX, 0]);
    let paths: Vec<_> = b
        .metadata
        .paths
        .iter()
        .map(|p| p.file_stem().unwrap().to_str().unwrap())
        .collect();
    assert_eq!(paths, ["C", "E", "A", "D", "B"]);
    assert_eq!(b.metadata.visible, 3);
    b.request_library_metadata(false, &[1]);
    assert!(b.metadata.paths.is_empty());
    assert!(!b.loading());
    assert_eq!(b.metadata_deadline(), None);
}

#[test]
fn a_dense_layout_caps_the_window_without_displacing_the_selection() {
    let (_home, mut b) = library(|_, _| unreachable!());
    let game = b.open(0, true).unwrap();
    let indices: Vec<_> = (0..300).collect();
    b.page.listing = Listing::Ready(
        indices
            .iter()
            .map(|i| {
                let mut row = game.clone();
                row.path.set_file_name(format!("{i}.gb"));
                Entry::Game(row)
            })
            .collect(),
    );
    b.select(299);
    let (games, visible) = b
        .page
        .metadata_rows(Window::Library(&indices), &mut Vec::new());
    assert_eq!((games.len(), visible), (256, 256));
    assert!(games[0].ends_with("299.gb"));
    assert!(games[255].ends_with("254.gb"));
}

#[test]
fn enabling_library_at_root_upgrades_the_session_and_reports_offscreen_commits() {
    let (home, mut b) = library(|_, stem| {
        Ok(Some(Enrichment {
            name: format!("Title {stem}"),
            ..Default::default()
        }))
    });
    b.back();
    drain(&mut b);
    let revision = b.revision();
    b.request_library_metadata(true, &[0]);
    assert!(b.metadata.paths.is_empty());
    let mut paths = Vec::new();
    let end = Instant::now() + Duration::from_secs(5);
    while paths.len() < 2 {
        assert!(Instant::now() < end);
        if b.poll() == Some(Update::Metadata) {
            assert!(!b.metadata_visible());
            paths.extend_from_slice(b.metadata_changes());
        }
        thread::yield_now();
    }
    assert_eq!(b.revision(), revision);
    paths.sort();
    assert_eq!(
        paths,
        [
            home.path().join("roms/gb/A.gb"),
            home.path().join("roms/gb/B.gb")
        ]
    );
}

#[test]
fn out_of_order_activity_and_description_snapshots_repair_details_and_cached_parents() {
    let (_home, mut b) = library(|_, _| unreachable!());
    let mut description = b.open(0, true).unwrap();
    let action = Action::Favorite(true);
    let stale_activity = b.catalog.commit(&description, action).unwrap();
    description.name = "Downloaded".into();
    // Keep the physical page behind a delayed detail snapshot of the same game.
    b.enter(Location::AllGames);
    drain(&mut b);
    b.open(0, false);
    b.merge_descriptions(std::slice::from_ref(&description));
    b.saved(stale_activity, action);
    assert_eq!(b.details().unwrap().name, "Downloaded");
    b.merge_descriptions(&[description]);
    assert!(b.details().unwrap().is_favorite());
    b.back();
    b.back();
    let game = b.open(0, true).unwrap();
    assert!(game.is_favorite());
    assert_eq!(game.name, "Downloaded");
}

fn metadata_storage(home: &Path) -> PathBuf {
    fs::read_dir(home.join(".retroflux"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("metadata-")
        })
        .unwrap()
}

#[test]
fn resumed_artwork_cannot_replace_committed_text_with_a_stale_viewport() {
    let (home, mut b) = library(|_, _| Ok(None));
    // Wait for private storage to be initialized, then simulate a text commit
    // that happened after the viewport snapshot, leaving a pending receipt.
    b.select(1);
    b.request_metadata(true);
    drain(&mut b);
    let state = metadata_storage(home.path());
    let game = b.open(0, true).unwrap();
    b.artwork(true);
    drain(&mut b);
    assert!(b.artwork(true).is_none());
    let mut text = matched();
    text.artwork = None;
    let saved = b
        .catalog
        .publish_metadata(&[(game.clone(), text, Some("/gb/A.webp".into()))], &state)
        .unwrap();
    b.open(0, false);
    b.request_metadata(true);
    b.merge_descriptions(&saved);
    let end = Instant::now() + Duration::from_secs(5);
    while b.poll() != Some(Update::Metadata) {
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    assert_eq!(b.metadata_changes(), [game.path]);
    assert_eq!(b.details().unwrap().name, matched().name);
    drain(&mut b);
    assert!(b.artwork(true).is_some());
}

#[test]
fn text_only_commit_keeps_the_cached_artwork_miss() {
    let (_home, mut b) = library(|_, _| {
        Ok(Some(Enrichment {
            artwork: None,
            ..matched()
        }))
    });
    b.artwork(true);
    drain(&mut b);
    b.request_metadata(true);
    let updates = drain(&mut b);
    assert!(updates.contains(&Update::Metadata));
    assert!(!updates.contains(&Update::Artwork));
}

#[test]
fn blocked_listings_defer_expired_wakes_without_dropping_changes() {
    let (home, mut b) = library(|_, _| Ok(Some(matched())));
    b.request_metadata(true);
    let end = Instant::now() + Duration::from_secs(5);
    let art = home
        .path()
        .join("ES-DE/downloaded_media/gb/miximages/A.webp");
    while !art.exists() || b.metadata_deadline().is_none_or(|at| at > Instant::now()) {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(1));
    }
    let ready = std::mem::replace(&mut b.page.listing, Listing::Reading);
    assert_eq!(b.metadata_deadline(), None);
    b.page.listing = Listing::Queued;
    assert_eq!(b.metadata_deadline(), None);
    b.page.listing = ready;
    assert!(drain(&mut b).contains(&Update::Metadata));
    assert_eq!(b.open(0, true).unwrap().name, matched().name);
}

#[test]
fn asynchronous_start_failure_retires_the_handle_and_backs_off() {
    let (home, mut b) = library(|_, _| unreachable!());
    b.metadata.service = None;
    b.base = home.path().join("invalid-base");
    fs::write(&b.base, []).unwrap();
    b.request_metadata(true);
    let end = Instant::now() + Duration::from_secs(5);
    while b.metadata_service().unwrap().error().is_none() {
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    assert!(b.loading());
    b.poll();
    assert_eq!(b.metadata_error(), Some(io::ErrorKind::PermissionDenied));
    assert!(b.metadata_service().is_none());
    let retry = b.metadata_deadline().unwrap();
    assert!(retry > Instant::now());
    b.request_metadata(false);
    assert_eq!(b.metadata_deadline(), None);
    b.request_metadata(true);
    assert_eq!(b.metadata_deadline(), Some(retry));
    assert!(b.metadata_service().is_none());
    assert!(!b.metadata.library);
    // No physical games can reach the provider on the real retry.
    fs::remove_dir_all(home.path().join("roms/gb")).unwrap();
    b.base = home.path().to_owned();
    b.metadata.retry_start = Some(Instant::now());
    b.poll();
    assert!(b.loading());
    drain(&mut b);
    assert_eq!(b.metadata_error(), None);
    assert_eq!(
        b.metadata_service().unwrap().pause(1).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
}

#[test]
fn failed_upgrade_drains_completed_changes_and_retries_with_library_authorization() {
    let (home, mut b) = library(|_, _| {
        Ok(Some(Enrichment {
            artwork: None,
            ..matched()
        }))
    });
    b.request_metadata(true);
    let end = Instant::now() + Duration::from_secs(5);
    while !home.path().join("ES-DE/gamelists/gb/gamelist.xml").exists() {
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    let jobs = metadata_storage(home.path()).join("jobs.json");
    fs::create_dir(&jobs).unwrap();
    b.request_library_metadata(true, &[]);
    while b.metadata_error().is_none() {
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    assert_eq!(b.poll(), Some(Update::Metadata));
    assert_eq!(b.open(0, true).unwrap().name, matched().name);
    assert!(b.metadata_service().is_none());
    assert!(b.metadata_deadline().unwrap() > Instant::now());
    // Retry from the root via a scoped call. No unidentified games remain.
    fs::remove_dir(jobs).unwrap();
    fs::remove_dir_all(home.path().join("roms/gb")).unwrap();
    b.back();
    drain(&mut b);
    b.metadata.retry_start = Some(Instant::now());
    b.request_metadata(true);
    assert!(b.metadata_service().unwrap().pause(1).is_ok());
    through_retry(&mut b);
    assert_eq!(b.metadata_error(), None);
}

#[test]
fn damaged_job_intent_is_diagnostic_but_does_not_restart_a_working_session() {
    let (home, mut b) = library(|_, stem| Ok((stem == "B").then(matched)));
    b.request_metadata(true);
    drain(&mut b);
    fs::write(metadata_storage(home.path()).join("jobs.json"), "invalid").unwrap();
    b.select(1);
    b.request_library_metadata(true, &[]);
    assert!(through_retry(&mut b).contains(&Update::Metadata));
    assert_eq!(b.metadata_error(), Some(io::ErrorKind::InvalidData));
    assert_eq!(b.metadata_service().unwrap().error(), None);
    assert_eq!(b.open(1, true).unwrap().name, matched().name);
}

#[test]
fn latest_foreground_settles_from_layout_not_worker_startup() {
    let (_home, mut b) = library(|_, _| unreachable!());
    b.metadata.service.take().unwrap().shutdown().unwrap();
    // Fence coordinator startup so both layouts precede its first mailbox read.
    let lease = b.catalog.metadata_lease().unwrap();
    let settle = Duration::from_secs(60);
    install_provider(&mut b, settle, |_, _| unreachable!());
    b.request_nearby_metadata(true);
    b.select(1);
    let earliest = Instant::now() + settle;
    b.request_metadata(true);
    let latest = Instant::now() + settle;
    b.request_metadata(true);
    assert!(b.loading());
    assert_eq!(b.metadata.paths.len(), 1);
    assert!(b.metadata.paths[0].ends_with("B.gb"));
    drop(lease);
    let end = Instant::now() + Duration::from_secs(5);
    let deadline = loop {
        if let Some(due) = b.metadata_deadline() {
            break due;
        }
        assert!(Instant::now() < end);
        thread::yield_now();
    };
    assert!(
        (earliest..=latest).contains(&deadline),
        "{deadline:?} outside {earliest:?}..={latest:?}"
    );
    b.request_metadata(false);
    assert_eq!(b.metadata_deadline(), None);
    assert!(!b.loading());
}

#[test]
fn visibility_and_authorization_can_change_without_reordering_foreground() {
    let (_home, mut b) = library(|_, _| Ok(None));
    b.request_library_metadata(false, &[1]);
    b.request_nearby_metadata(true);
    assert_eq!(
        b.metadata_service().unwrap().pause(1).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    let priority = b.metadata.paths.clone();
    b.metadata.changes.push(priority[1].clone());
    assert!(!b.metadata_visible());
    b.request_library_metadata(true, &[1]);
    assert_eq!(b.metadata.paths, priority);
    assert!(b.metadata_visible());
    b.request_library_metadata(true, &[]);
    assert_eq!(b.metadata.paths, priority);
    assert!(!b.metadata_visible());
    b.request_metadata(false);
    assert!(!b.loading());
    assert_eq!(b.metadata_deadline(), None);
    b.request_nearby_metadata(true);
    assert_eq!(b.metadata.paths, priority);
    assert!(b.metadata_service().unwrap().pause(1).is_ok());
    through_retry(&mut b);
}

#[test]
fn retry_relocates_authorized_games_without_substituting_reused_offsets() {
    let (_home, mut b) = games(&["A.gb", "B.gb", "C.gb"], |_, _| Ok(None));
    b.request_nearby_metadata(true);
    let Listing::Ready(entries) = &mut b.page.listing else {
        unreachable!()
    };
    entries.swap(1, 2);
    b.page.retry_rows(&mut b.metadata);
    assert_eq!(b.metadata.rows, [0, 2]);
    let Listing::Ready(entries) = &mut b.page.listing else {
        unreachable!()
    };
    entries.pop();
    b.page.retry_rows(&mut b.metadata);
    assert_eq!(b.metadata.rows, [0]);
    assert_eq!(b.metadata.visible, 1);
    assert_eq!(b.metadata.paths.len(), 1);
    assert!(b.metadata.paths[0].ends_with("A.gb"));
}

fn indexed_shelf() -> (tempfile::TempDir, Browser) {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("roms");
    fs::create_dir_all(root.join("gb")).unwrap();
    for i in 0..100 {
        fs::write(root.join(format!("gb/Game{i:02}.gb")), []).unwrap();
    }
    let mut browser =
        Browser::managed(root, home.path().into(), &["gb"], ListingOptions::default());
    drain(&mut browser);
    install_provider(&mut browser, Duration::ZERO, |_, stem| {
        Ok(Some(Enrichment {
            name: format!("Z {stem}"),
            ..Default::default()
        }))
    });
    (home, browser)
}

#[test]
fn distant_fill_rechecks_search_membership_after_a_direct_catalog_edit() {
    let (_home, mut browser) = indexed_shelf();
    browser.open(browser.listing().count().unwrap() - 1, false);
    drain(&mut browser);
    browser.arrange(Arrange::Search("Game".into()));
    drain(&mut browser);
    assert_eq!(browser.listing().count(), Some(100));
    let game = browser.selected_game().unwrap().clone();
    let data = Enrichment {
        name: "Removed".into(),
        ..Default::default()
    };
    assert!(browser.catalog.enrich(&game, &data).unwrap().is_some());
    assert!(browser.select(90));
    drain(&mut browser);
    assert_eq!(browser.listing().count(), Some(99));
    assert_eq!(browser.selected_game().unwrap().name, "Game90");
}

#[test]
fn a_download_preserves_the_live_order_and_later_fills_see_the_new_title() {
    for all_games in [false, true] {
        let (_home, mut b) = indexed_shelf();
        let index = if all_games {
            b.listing().count().unwrap() - 1
        } else {
            0
        };
        b.open(index, false);
        drain(&mut b);
        let original = b.selected_game().unwrap().path.clone();
        b.request_metadata(true);
        let updates = drain(&mut b);
        assert!(updates.contains(&Update::Metadata));
        assert!(!updates.contains(&Update::Listing), "{updates:?}");
        assert_eq!(b.index(), 0);
        assert_eq!(b.selected_game().unwrap().name, "Z Game00");
        assert!(b.select(90));
        let updates = drain(&mut b);
        assert!(!updates.contains(&Update::Listing), "{updates:?}");
        assert_eq!(b.selected_game().unwrap().name, "Game90");
        assert!(b.select(0));
        drain(&mut b);
        assert_eq!(b.selected_game().unwrap().path, original);
        assert_eq!(b.selected_game().unwrap().name, "Z Game00");
    }
}

#[test]
fn a_new_search_match_must_belong_to_the_unfiltered_scope() {
    let (_home, mut browser) = indexed_titles();
    let member = browser.open(0, true).unwrap();
    browser.toggle_favorite();
    drain(&mut browser);
    let outside = browser.open(1, true).unwrap();
    browser.back();
    browser.enter(Location::Favorites);
    browser.arrange(Arrange::Search("renamed".into()));
    drain(&mut browser);
    assert_eq!(browser.listing().count(), Some(0));
    let updates = background_download(&mut browser, outside);
    assert!(!updates.contains(&Update::Listing), "{updates:?}");
    assert_eq!(browser.listing().count(), Some(0));
    let updates = background_download(&mut browser, member.clone());
    assert!(updates.contains(&Update::Listing));
    assert_eq!(browser.listing().count(), Some(1));
    assert_eq!(browser.selected_game().unwrap().path, member.path);
    assert!(browser.selected_game().unwrap().is_favorite());
}

#[test]
fn a_playlist_merges_offscreen_downloads_without_rereading_its_membership() {
    let (_home, mut browser) = indexed_shelf();
    browser.open(0, false);
    drain(&mut browser);
    let outside = browser.open(0, true).unwrap();
    browser.select(80);
    drain(&mut browser);
    let member = browser.selected_game().unwrap().clone();
    browser.back();
    let collections = browser.catalog.data_dir().join("collections");
    fs::create_dir_all(&collections).unwrap();
    let list = collections.join("custom-Test.cfg");
    let lines: String = (1..100)
        .map(|i| format!("%ROMPATH%/gb/Game{i:02}.gb\n"))
        .collect();
    fs::write(&list, lines).unwrap();
    let collection = browser
        .catalog
        .discover_collections()
        .unwrap()
        .pop()
        .unwrap();
    browser.enter(Location::Playlist(collection));
    drain(&mut browser);
    assert_eq!(browser.listing().count(), Some(99));
    assert!(browser.listing().get(79).is_none());
    // A new read would see a different membership.
    fs::write(&list, "%ROMPATH%/gb/Game00.gb\n").unwrap();
    for game in [outside, member] {
        let updates = background_download(&mut browser, game);
        assert!(!updates.contains(&Update::Listing), "{updates:?}");
    }
    assert!(browser.select(79));
    drain(&mut browser);
    assert_eq!(browser.selected_game().unwrap().name, "Z Game80");
}

#[test]
fn a_physical_search_recovers_a_new_match_outside_its_empty_window() {
    let (_home, mut browser) = indexed_shelf();
    browser.open(0, false);
    drain(&mut browser);
    let game = browser.open(1, true).unwrap();
    browser.arrange(Arrange::Search("Z Game".into()));
    drain(&mut browser);
    assert_eq!(browser.listing().count(), Some(0));
    let updates = background_download(&mut browser, game.clone());
    assert!(updates.contains(&Update::Listing));
    assert_eq!(browser.listing().count(), Some(1));
    assert_eq!(browser.selected_game().unwrap().path, game.path);
}

#[test]
fn pending_description_checks_yield_to_jumps_and_fills_on_a_live_search() {
    let (_home, mut browser) = indexed_shelf();
    browser.enter(Location::AllGames);
    browser.arrange(Arrange::Search("game".into()));
    drain(&mut browser);
    let (send, hit) = mpsc::channel();
    browser
        .metadata
        .service
        .as_mut()
        .unwrap()
        .set_waker(move || {
            let _ = send.send(());
        });
    for i in 0..5 {
        // The new title begins with Z but still matches. The following
        // group starts at the unchanged physical successor, not row zero.
        assert_eq!(browser.index(), i);
        browser.request_metadata(true);
        hit.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(browser.poll(), Some(Update::Metadata));
        assert!(browser.jump_group(true));
        drain(&mut browser);
        assert_eq!(
            browser.selected_game().unwrap().name,
            format!("Game{:02}", i + 1)
        );
    }
    assert!(browser.select(90));
    let updates = drain(&mut browser);
    assert!(updates.contains(&Update::Rows));
    assert!(!updates.contains(&Update::Listing));
    assert_eq!(browser.selected_game().unwrap().name, "Game90");
}

#[test]
fn a_resident_match_can_leave_then_rejoin_the_same_search() {
    let (_home, mut b) = library(|_, _| Ok(None));
    b.arrange(Arrange::Search("A".into()));
    drain(&mut b);
    let original = b.selected_game().unwrap().clone();
    let mut outside = original.clone();
    outside.name = "Other".into();
    b.merge_descriptions(&[outside]);
    assert_eq!(b.poll(), Some(Update::Listing));
    assert_eq!(b.listing().count(), Some(0));
    // The underlying directory still has the original title.
    b.merge_descriptions(&[original]);
    assert!(drain(&mut b).contains(&Update::Listing));
    assert_eq!(b.selected_game().unwrap().name, "A");
}

#[test]
fn a_search_read_cannot_undo_an_activity_commit_while_the_old_rows_are_live() {
    let (_home, mut b) = library(|_, _| Ok(None));
    b.arrange(Arrange::Search("A".into()));
    drain(&mut b);
    let stale = b.selected_game().unwrap().clone();
    let (tx, rx) = mpsc::channel();
    b.pending = Some(rx);
    b.page.refilter = Some(crate::arrange::Refilter::Reading);
    b.toggle_favorite();
    let end = Instant::now() + Duration::from_secs(5);
    while b.poll() != Some(Update::Listing) {
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    assert!(b.selected_game().unwrap().is_favorite());
    tx.send(Ok(PageRead {
        entries: vec![Entry::Game(stale)],
        excluded: HashSet::new(),
        local: None,
        partial: false,
    }))
    .unwrap();
    drain(&mut b);
    assert!(b.selected_game().unwrap().is_favorite());
}

#[test]
fn resident_search_gains_a_background_match_without_retargeting_details() {
    let (_home, mut b) = games(&["A.gb", "Match.gb"], |_, stem| {
        Ok((stem == "A").then(|| Enrichment {
            name: "A match".into(),
            ..Default::default()
        }))
    });
    b.arrange(Arrange::Search("match".into()));
    drain(&mut b);
    assert_eq!(b.listing().count(), Some(1));
    b.open(0, false);
    let selected = b.details().unwrap().path.clone();
    b.request_library_metadata(true, &[0]);
    let end = Instant::now() + Duration::from_secs(5);
    while b.poll() != Some(Update::Metadata) {
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    // Submitting the read isn't an identity change. A host can still
    // respond to input against the old listing until installation.
    assert_eq!(b.poll(), None);
    assert_eq!(b.selected_game().unwrap().path, selected);
    assert!(drain(&mut b).contains(&Update::Listing));
    assert_eq!(b.listing().count(), Some(2));
    assert_eq!(b.details().unwrap().path, selected);
    assert_eq!(b.selected_game().unwrap().path, selected);
    assert_eq!(b.index(), 1);
}
