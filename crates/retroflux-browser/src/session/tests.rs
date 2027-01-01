use super::*;
#[cfg(all(feature = "sqlite-catalog", unix))]
use std::fs;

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

#[cfg(all(feature = "sqlite-catalog", unix))]
fn managed(base: &Path, storage: &Path) -> Browser {
    let root = base.join("roms");
    fs::create_dir_all(root.join("gb")).unwrap();
    fs::write(root.join("gb/Game.gb"), []).unwrap();
    let mut browser = Browser::managed(root, storage.into(), &["gb"], Default::default());
    settle(&mut browser);
    browser
}

#[cfg(all(feature = "sqlite-catalog", unix))]
fn settle(browser: &mut Browser) {
    let start = std::time::Instant::now();
    while browser.loading() {
        assert!(start.elapsed() < Duration::from_secs(5));
        browser.poll();
        thread::yield_now();
    }
}

#[cfg(all(feature = "sqlite-catalog", unix))]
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

#[cfg(all(feature = "sqlite-catalog", unix))]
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

#[cfg(all(feature = "sqlite-catalog", unix))]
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
