use super::*;
use std::fs;

#[test]
fn host_can_sleep_between_catalog_page_and_commit_completions() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("roms/gb");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir(home.path().join("ES-DE")).unwrap();
    for i in 0..180 {
        fs::write(root.join(format!("title{i:03}.gb")), []).unwrap();
    }
    let mut browser = Browser::managed(
        home.path().join("roms"),
        home.path().into(),
        &["gb"],
        Default::default(),
    );
    let (send, notices) = mpsc::sync_channel(1);
    browser.set_waker(move || {
        let _ = send.try_send(());
    });
    let drain = |browser: &mut Browser| {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            browser.poll();
            if !browser.loading() && !browser.saves.as_ref().is_some_and(Saves::busy) {
                break;
            }
            assert!(!browser.needs_tick());
            notices
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .unwrap();
        }
    };
    drain(&mut browser);
    browser.open(browser.listing().count().unwrap() - 1, false);
    drain(&mut browser);
    assert_eq!(browser.location(), &Location::AllGames);
    assert!(browser.select(145));
    assert!(browser.select(90));
    drain(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(false));
    browser.toggle_favorite();
    drain(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(true));
    browser.shutdown().unwrap();
}

fn browser(base: &Path) -> Browser {
    Browser::new(base.join("roms"), base.into(), &["gb"], Default::default())
}

#[test]
fn shutdown_reports_a_stalled_listing_instead_of_hanging() {
    let (block, read) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let mut browser = browser(Path::new("."));
    browser.pending = Some(read);
    thread::spawn(move || done.send(browser.shutdown()).ok());
    let result = finished.recv_timeout(Duration::from_secs(3));
    drop(block);
    assert_eq!(result.unwrap().unwrap_err().kind(), io::ErrorKind::TimedOut);
}

fn managed(base: &Path, storage: &Path) -> Browser {
    let root = base.join("roms");
    fs::create_dir_all(root.join("gb")).unwrap();
    fs::write(root.join("gb/Game.gb"), []).unwrap();
    let mut browser = Browser::managed(root, storage.into(), &["gb"], Default::default());
    settle(&mut browser);
    browser
}

fn settle(browser: &mut Browser) {
    let start = std::time::Instant::now();
    while browser.loading() {
        assert!(start.elapsed() < Duration::from_secs(5));
        browser.poll();
        thread::yield_now();
    }
}

#[test]
fn unsafe_private_directory_never_enables_a_second_writer() {
    let home = tempfile::tempdir().unwrap();
    let mut reader = managed(home.path(), &home.path().join("roms"));
    reader.open(0, false);
    settle(&mut reader);
    assert_eq!(reader.favorite_selected(), Some(false));
    assert!(!reader.writable());
    reader.toggle_favorite();
    reader.request_library_metadata(true, &[0]);
    assert!(reader.metadata_service().is_none());
    reader.shutdown().unwrap();
    assert!(!home.path().join("ES-DE").exists());
    assert!(!home.path().join("roms/.retroflux").exists());
}

#[test]
fn competing_open_fails_closed_and_retries_after_handoff() {
    let home = tempfile::tempdir().unwrap();
    let owner = managed(home.path(), home.path());
    let mut next = managed(home.path(), home.path());
    assert!(matches!(next.listing(), Listing::Failed(_)));
    assert!(!next.writable());
    owner.shutdown().unwrap();
    next.reload();
    settle(&mut next);
    assert!(next.manages_catalog());
    next.shutdown().unwrap();
}

#[test]
fn a_stalled_reply_cannot_strand_the_owner_after_the_worker_released_its_catalog() {
    let home = tempfile::tempdir().unwrap();
    let mut owner = managed(home.path(), home.path());
    let (block, read) = mpsc::channel();
    owner.pending = Some(read);
    let err = owner.shutdown().unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    let next = managed(home.path(), home.path());
    drop(block);
    assert!(next.manages_catalog());
    next.shutdown().unwrap();
}

#[test]
fn failed_index_start_releases_working_catalog_for_retry() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("roms");
    fs::create_dir_all(root.join("gb")).unwrap();
    let mut browser = Browser::managed(root, home.path().into(), &["gb"], Default::default());
    let opened = open(browser.catalog.clone(), browser.base.clone())
        .unwrap()
        .unwrap();
    assert!(browser.finish_open(Ok(Some(opened)), |browser| {
        assert!(browser.catalog.defers_publication());
        Err(io::ErrorKind::ResourceBusy.into())
    }));
    assert!(matches!(
        browser.listing(),
        Listing::Failed(io::ErrorKind::ResourceBusy)
    ));
    assert!(!browser.writable());
    assert!(!browser.catalog.defers_publication());
    browser.reload();
    settle(&mut browser);
    assert!(browser.manages_catalog());
    browser.shutdown().unwrap();
}

#[test]
fn idle_browser_repaints_on_publication_failure_and_recovery() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir(home.path().join("ES-DE")).unwrap();
    let mut browser = managed(home.path(), home.path());
    let game = browser.catalog.games(&["gb"]).next().unwrap().unwrap();
    let obstacle = home.path().join("ES-DE/gamelists");
    fs::write(&obstacle, []).unwrap();
    for favorite in [true, false] {
        if !favorite {
            fs::remove_file(&obstacle).unwrap();
        }
        browser.save(game.clone(), Action::Favorite(favorite));
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut updates = Vec::new();
        while browser.polling_history() {
            assert!(Instant::now() < deadline);
            assert!(!browser.loading());
            if let Some(update) = browser.poll() {
                updates.push(update);
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(updates, [Update::Listing, Update::Notice]);
        assert_eq!(browser.notice(), favorite.then_some(Notice::Publication));
    }
    browser.shutdown().unwrap();
}
