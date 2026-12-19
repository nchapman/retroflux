use super::*;

fn page(listing: Listing) -> Page {
    Page {
        location: Location::Root,
        index: 0,
        listing,
    }
}

#[test]
fn backing_out_drops_the_pending_result_not_the_parent() {
    let temp = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let mut browser = Browser {
        parents: vec![page(Listing::Ready(vec![]))],
        page: page(Listing::Reading),
        pending: Some(rx),
        ..start(temp.path())
    };
    assert!(!browser.update());
    browser.back();
    tx.send(Err(io::ErrorKind::NotFound.into())).unwrap();
    assert!(!browser.update());
    assert!(!browser.loading());
    assert!(!browser.can_go_back());
    assert!(matches!(browser.listing(), Listing::Ready(entries) if entries.is_empty()));
}

#[test]
fn a_new_folder_waits_for_an_abandoned_read_without_blocking_navigation() {
    let temp = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let folder = Folder {
        name: "Next".into(),
        sources: vec![],
    };
    let mut browser = Browser {
        parents: vec![page(Listing::Ready(vec![Entry::Folder(Location::Folder(
            folder,
        ))]))],
        page: page(Listing::Reading),
        pending: Some(rx),
        ..start(temp.path())
    };
    browser.back();
    browser.open(0, false);
    assert!(!browser.update());
    assert!(matches!(browser.listing(), Listing::Queued));
    // Still tracking the original operation: no second worker may start yet.
    assert!(tx.send(Err(io::ErrorKind::NotFound.into())).is_ok());
    browser.update();
    assert!(matches!(browser.listing(), Listing::Reading));
    browser.back();
    assert!(!browser.loading());
}

#[test]
fn failed_reads_report_the_error_instead_of_an_empty_listing() {
    let temp = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let mut browser = Browser {
        parents: vec![],
        page: page(Listing::Reading),
        pending: Some(rx),
        ..start(temp.path())
    };
    tx.send(Err(io::ErrorKind::PermissionDenied.into()))
        .unwrap();
    assert!(browser.update());
    assert!(matches!(
        browser.listing(),
        Listing::Failed(io::ErrorKind::PermissionDenied)
    ));
}

const EXTENSIONS: &[&str] = &["gb", "chd", "m3u"];

fn start(base: &Path) -> Browser {
    Browser::new(
        base.join("roms"),
        base.to_owned(),
        EXTENSIONS,
        ListingOptions::default(),
    )
}

fn wait_for_page(browser: &mut Browser) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !browser.update() {
        assert!(std::time::Instant::now() < deadline, "listing timed out");
        thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn selecting_without_layout_tracks_the_same_game_through_a_pending_favorite_save() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms");
    std::fs::create_dir(&root).unwrap();
    for name in ["A.gb", "B.gb"] {
        std::fs::write(root.join(name), []).unwrap();
    }
    let mut browser = start(temp.path());
    assert!(!browser.select(1));
    wait_for_page(&mut browser);
    browser.toggle_favorite();
    assert!(browser.select(1));
    wait_for_page(&mut browser);
    assert_eq!(browser.index(), 2);
    assert_eq!(browser.favorite_selected(), Some(false));
    assert_eq!(
        browser.open(browser.index(), true).unwrap().path,
        root.join("B.gb")
    );
    assert!(browser.select(1));
    assert_eq!(browser.favorite_selected(), Some(true));
}

#[test]
fn show_discs_keeps_direct_launch_and_favorites_available_beside_the_playlist() {
    let dir = tempfile::tempdir().unwrap();
    let system = dir.path().join("roms/Console (test)");
    std::fs::create_dir_all(&system).unwrap();
    std::fs::write(system.join("A.chd"), []).unwrap();
    std::fs::write(system.join("B.chd"), []).unwrap();
    std::fs::write(system.join("Set.m3u"), "A.chd\nB.chd\n").unwrap();

    let mut browser = Browser::new(
        dir.path().join("roms"),
        dir.path().to_owned(),
        EXTENSIONS,
        ListingOptions { show_discs: true },
    );
    wait_for_page(&mut browser);
    browser.open(0, false);
    wait_for_page(&mut browser);
    let disc = browser.open(0, true).unwrap();
    assert_eq!(disc.path, system.join("A.chd"));
    assert_eq!(disc.emulator.as_deref(), Some("test"));
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(browser.open(2, true).unwrap().path, system.join("Set.m3u"));
    drop(browser);

    let mut browser = start(dir.path());
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true).unwrap().path, system.join("Set.m3u"));
    assert!(browser.open(1, true).is_none());
    browser.back();
    browser.open(0, false);
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true).unwrap().path, disc.path);
}

#[test]
fn startup_unavailable_storage_warns_about_history_without_blocking_browsing() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("A.gb"), []).unwrap();
    std::fs::write(base.join(".retroflux"), []).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::LocalUnavailable));
    assert_eq!(browser.open(0, true).unwrap().name, "A");
}

#[test]
fn startup_history_writer_reports_failure_without_losing_zoom() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    std::fs::create_dir(base.join("roms")).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    std::fs::write(base.join(".retroflux"), []).unwrap();
    browser.set_zoom(120);
    assert!(browser.polling_history());
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::ZoomSave));
    assert_eq!(browser.zoom(), Some(120));
}

#[test]
fn recents_are_bounded_and_missing_games_do_not_block_the_list() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms");
    std::fs::create_dir(&root).unwrap();
    for i in 0..25 {
        std::fs::write(root.join(format!("{i}.gb")), []).unwrap();
    }
    let mut browser = start(base);
    wait_for_page(&mut browser);
    for i in 0..25 {
        assert!(browser.open(i + usize::from(i != 0), true).is_some());
        browser.played();
    }
    drop(browser);
    std::fs::remove_file(root.join("23.gb")).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    browser.open(0, false);
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true).unwrap().name, "24");
    assert_eq!(browser.open(1, true).unwrap().name, "22");
    assert_eq!(browser.open(22, true).unwrap().name, "1");
    assert!(browser.open(23, true).is_none());
}

#[test]
fn unreadable_favorites_warn_without_blocking_browsing_or_overwriting_the_file() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("A.gb"), []).unwrap();
    let file = history::local_path(&root, base, "favorites").unwrap();
    std::fs::create_dir(file.parent().unwrap()).unwrap();
    std::fs::write(&file, [0xff]).unwrap();

    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::FavoritesUnavailable));
    assert_eq!(browser.open(0, true).unwrap().name, "A");
    browser.toggle_favorite();
    assert!(!browser.loading());
    assert_eq!(std::fs::read(file).unwrap(), [0xff]);
}

#[test]
fn failed_favorite_write_keeps_the_existing_listing() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("A.gb"), []).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    std::fs::write(base.join(".retroflux"), []).unwrap();
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(browser.notice(), Some(Notice::FavoritesSave));
    assert_eq!(browser.favorite_selected(), Some(false));
    assert!(matches!(browser.page.selected(), Some(Entry::Game(game)) if game.name == "A"));
}

#[test]
fn stale_and_unreadable_breadcrumbs_stop_at_the_last_readable_parent() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let folder = base.join("roms/System/Series");
    std::fs::create_dir_all(&folder).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    browser.open(0, false);
    wait_for_page(&mut browser);
    browser.open(0, false);
    drop(browser);

    std::fs::remove_dir(&folder).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.depth(), 1);
    assert!(matches!(browser.listing(), Listing::Ready(entries) if entries.is_empty()));
    drop(browser);

    std::fs::create_dir(&folder).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.depth(), 2);
    std::fs::remove_dir(&folder).unwrap();
    wait_for_page(&mut browser);
    assert_eq!(browser.depth(), 1);
    assert!(matches!(browser.listing(), Listing::Ready(entries) if !entries.is_empty()));
}

#[test]
fn never_write_history_inside_the_library() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("A.gb"), []).unwrap();
    let mut browser = Browser::new(
        root.clone(),
        root.clone(),
        EXTENSIONS,
        ListingOptions::default(),
    );
    wait_for_page(&mut browser);
    browser.open(0, false);
    drop(browser);
    assert!(!root.join(".retroflux").exists());

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&root, base.join(".retroflux")).unwrap();
        let mut browser = start(base);
        wait_for_page(&mut browser);
        browser.open(0, false);
        drop(browser);
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
    }
}

#[test]
fn back_cancels_the_remaining_restore_even_if_the_same_folder_is_reopened() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    std::fs::create_dir_all(base.join("roms/System/Series")).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    browser.open(0, false);
    wait_for_page(&mut browser);
    browser.open(0, false);
    drop(browser);

    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert!(browser.loading());
    browser.update();
    browser.back();
    assert!(!browser.loading());
    browser.open(0, false);
    wait_for_page(&mut browser);
    assert!(!browser.loading());
    assert_eq!(browser.depth(), 1);
}

#[test]
fn custom_extensions_and_local_base_are_independent_of_the_library() {
    let files = tempfile::tempdir().unwrap();
    let base = tempfile::tempdir().unwrap();
    let root = files.path().join("roms");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("A.gb"), []).unwrap();
    std::fs::write(root.join("B.CUSTOM"), []).unwrap();
    let new = || {
        Browser::new(
            root.clone(),
            base.path().to_owned(),
            &["custom"],
            ListingOptions::default(),
        )
    };
    let mut browser = new();
    browser.set_zoom(10);
    wait_for_page(&mut browser);
    assert_eq!(browser.zoom(), Some(75));
    assert_eq!(browser.open(0, true).unwrap().name, "B");
    assert!(browser.open(1, true).is_none());
    browser.set_zoom(999);
    assert_eq!(browser.zoom(), Some(125));
    browser.set_zoom(113);
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    drop(browser);
    assert!(base.path().join(".retroflux").is_dir());
    assert!(!files.path().join(".retroflux").exists());
    let mut browser = new();
    wait_for_page(&mut browser);
    assert_eq!(browser.zoom(), Some(110));
    assert_eq!(browser.favorite_selected(), Some(true));
    browser.open(0, false);
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true).unwrap().name, "B");
}

#[test]
fn navigation_survives_restart_but_corrupt_state_and_other_roots_are_ignored() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    for root in ["roms", "other"] {
        std::fs::create_dir(base.join(root)).unwrap();
        for name in ["A.gb", "B.gb"] {
            std::fs::write(base.join(root).join(name), []).unwrap();
        }
    }
    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(browser.index(), 0);
    assert!(!browser.select(2));
    assert!(browser.select(1));
    assert_eq!(browser.index(), 1);
    drop(browser);
    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(browser.index(), 1);
    drop(browser);

    let mut other = Browser::new(
        base.join("other"),
        base.to_owned(),
        EXTENSIONS,
        ListingOptions::default(),
    );
    wait_for_page(&mut other);
    assert_eq!(other.index(), 0);
    let state = std::fs::read_dir(base.join(".retroflux"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(state, "../other/B.gb").unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(browser.index(), 0);
    assert!(!browser.can_go_back());
}
