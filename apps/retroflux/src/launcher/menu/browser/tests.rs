use retroflux_ui::{Navigation, Ui, Viewport};

use super::*;

fn page(listing: Listing) -> Page {
    Page {
        location: Location::Root(PathBuf::new()),
        initial: 0,
        cursor: ListState::default(),
        listing,
    }
}

#[test]
fn grouped_hints_keep_separate_click_targets_at_handheld_sizes() {
    let game = Game {
        name: "Example".into(),
        path: "example.gb".into(),
        emulator: None,
    };
    let browser = Browser {
        parents: vec![page(Listing::Ready(vec![]))],
        page: page(Listing::Ready(vec![Entry::Game(game)])),
        ..Browser::new(PathBuf::new())
    };
    let mut menu = super::super::Menu {
        browser: Some(browser),
        play: true,
        ..Default::default()
    };
    let mut ui = Ui::with_font("Inter Tight", crate::launcher::FONT.to_vec());
    for (width, height, percent) in [(640, 480, 100), (320, 240, 125), (720, 720, 125)] {
        menu.apply(Message::Zoom(percent));
        let scale = height as f32 / 480.0 * f32::from(percent) / 100.0;
        let viewport = Viewport::new(width, height, 480.0, f32::from(percent) / 100.0).unwrap();
        let mut frame = || ui.layout(viewport, menu.view(viewport.logical_size().0));
        let _ = frame();
        let frame = frame();
        assert_eq!(frame.confirm(), Some(&Message::Browse(0)));
        let y = height as f32 - 36.0 * scale;
        let mut actions = (0..width)
            .filter_map(|x| frame.hit_test(x as f32, y).copied())
            .collect::<Vec<_>>();
        actions.dedup();
        assert_eq!(
            actions,
            [
                Message::Sizes,
                Message::Fresh,
                Message::Back,
                Message::Confirm
            ]
        );
        let press = frame.press(width as f32 - 20.0 * scale, y).unwrap();
        assert_eq!(press.release(&frame, 20.0 * scale, y), None);
    }
}

#[test]
fn back_restores_selection_and_scroll_from_the_cached_listing() {
    let games = (0..100)
        .map(|i| {
            Entry::Game(Game {
                name: format!("Example {i}"),
                path: format!("example{i}.gb").into(),
                emulator: None,
            })
        })
        .collect();
    let mut browser = Browser {
        parents: Vec::new(),
        page: page(Listing::Ready(games)),
        pending: None,
        ..Browser::new(PathBuf::new())
    };
    let mut ui = Ui::with_font("Inter Tight", crate::launcher::FONT.to_vec());
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    ui.layout(viewport, browser.view().0);
    browser.navigate(Movement::List(Navigation::Last), false);
    browser.navigate(Movement::List(Navigation::Up), false);
    let visible = browser.page.cursor.visible();
    let frame = ui.layout(viewport, browser.view().0);
    let Some(&Message::Browse(index)) = frame.confirm() else {
        panic!()
    };
    assert_eq!(index, 98);
    let selected = browser.open(index, true).unwrap();
    assert_eq!(selected.name, "Example 98");
    assert_eq!(
        ui.layout(viewport, browser.view().0).confirm(),
        frame.confirm()
    );
    browser.open(index, false);
    assert!(browser.can_go_back());
    assert!(!browser.navigate(Movement::List(Navigation::First), false));
    browser.back();
    let restored = ui.layout(viewport, browser.view().0);
    assert!(restored.confirm() == frame.confirm());
    assert_eq!(browser.page.cursor.visible(), visible);
}

#[test]
fn backing_out_drops_the_pending_result_not_the_parent() {
    let (tx, rx) = mpsc::channel();
    let mut browser = Browser {
        parents: vec![page(Listing::Ready(vec![]))],
        page: page(Listing::Reading),
        pending: Some(rx),
        ..Browser::new(PathBuf::new())
    };
    assert!(!browser.update());
    browser.back();
    tx.send(Err(io::ErrorKind::NotFound.into())).unwrap();
    assert!(!browser.update());
    assert!(!browser.loading());
    assert!(!browser.can_go_back());
    assert_eq!(browser.view().1, Some("Refresh"));
}

#[test]
fn a_new_folder_waits_for_an_abandoned_read_without_blocking_navigation() {
    let (tx, rx) = mpsc::channel();
    let folder = Folder {
        name: "Next".into(),
        sources: vec![],
    };
    let mut browser = Browser {
        parents: vec![page(Listing::Ready(vec![Entry::Folder(folder)]))],
        page: page(Listing::Reading),
        pending: Some(rx),
        ..Browser::new(PathBuf::new())
    };
    browser.back();
    browser.open(0, false);
    assert!(!browser.update());
    assert!(matches!(browser.page.listing, Listing::Queued));
    // Still tracking the original operation: no second worker may start yet.
    assert!(tx.send(Err(io::ErrorKind::NotFound.into())).is_ok());
    browser.update();
    assert!(matches!(browser.page.listing, Listing::Reading));
    browser.back();
    assert!(!browser.loading());
}

#[test]
fn failed_reads_offer_retry_instead_of_an_empty_listing() {
    let (tx, rx) = mpsc::channel();
    let mut browser = Browser {
        parents: vec![],
        page: page(Listing::Reading),
        pending: Some(rx),
        ..Browser::new(PathBuf::new())
    };
    tx.send(Err(io::ErrorKind::PermissionDenied.into()))
        .unwrap();
    assert!(browser.update());
    assert_eq!(browser.view().1, Some("Retry"));
}

fn start(base: &std::path::Path) -> Browser {
    Browser {
        base: base.to_owned(),
        ..Browser::new(base.join("roms"))
    }
}

fn wait_for_page(browser: &mut Browser) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !browser.update() {
        assert!(std::time::Instant::now() < deadline, "listing timed out");
        thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn selection(browser: &mut Browser) -> usize {
    let mut ui = Ui::with_font("Inter Tight", crate::launcher::FONT.to_vec());
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    let frame = ui.layout(viewport, browser.view().0);
    let Some(&Message::Browse(index)) = frame.confirm() else {
        panic!("expected a selected row");
    };
    index
}

#[test]
fn restart_walks_only_discovered_folders_and_highlights_the_same_copy_without_opening_it() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms");
    for source in ["System (a)", "System (b)"] {
        let folder = root.join(source).join("Series");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Title.gb"), []).unwrap();
    }
    let mut browser = start(base);
    wait_for_page(&mut browser);
    browser.open(0, true);
    wait_for_page(&mut browser);
    browser.open(0, true);
    wait_for_page(&mut browser);
    let game = browser.open(1, true).unwrap();
    assert_eq!(game.emulator.as_deref(), Some("b"));
    drop(browser);

    // Shift every index, including the selected game in a merged folder.
    std::fs::create_dir(root.join("Another")).unwrap();
    std::fs::create_dir(root.join("System (a)/Arcade")).unwrap();
    std::fs::write(root.join("System (a)/Series/Another.gb"), []).unwrap();
    std::fs::create_dir(root.join("System (a)/Series/Extras")).unwrap();
    let mut browser = start(base);
    for depth in 1..=2 {
        wait_for_page(&mut browser);
        assert_eq!(browser.parents.len(), depth);
        assert!(matches!(browser.page.listing, Listing::Queued));
    }
    wait_for_page(&mut browser);
    assert!(browser.details.is_none());
    assert!(browser.game_selected());
    assert_eq!(selection(&mut browser), 3);
    assert_eq!(browser.open(3, true), Some(game));
    browser.back();
    assert_eq!(selection(&mut browser), 1);
    browser.back();
    assert_eq!(selection(&mut browser), 1);
    drop(browser);

    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert!(!browser.can_go_back());
    assert_eq!(selection(&mut browser), 1);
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
    assert_eq!(browser.parents.len(), 1);
    assert_eq!(browser.view().1, Some("Refresh"));
    drop(browser);

    std::fs::create_dir(&folder).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.parents.len(), 2);
    std::fs::remove_dir(&folder).unwrap();
    wait_for_page(&mut browser);
    assert_eq!(browser.parents.len(), 1);
    assert_eq!(browser.view().1, Some("Open"));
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
    assert_eq!(selection(&mut browser), 0);
    assert!(browser.navigate(Movement::List(Navigation::Last), false));
    drop(browser);
    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(selection(&mut browser), 1);
    drop(browser);

    let mut other = Browser {
        base: base.to_owned(),
        ..Browser::new(base.join("other"))
    };
    wait_for_page(&mut other);
    assert_eq!(selection(&mut other), 0);
    let state = std::fs::read_dir(base.join(".retroflux"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(state, "../other/B.gb").unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(selection(&mut browser), 0);
    assert!(!browser.can_go_back());
}

#[test]
fn never_write_history_inside_the_library() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("A.gb"), []).unwrap();
    let mut browser = start(base);
    browser.base = root.clone();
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
    assert_eq!(browser.parents.len(), 1);
}

#[test]
fn group_jumps_follow_sorted_display_names_and_remember_the_selected_group() {
    use Movement::{List, NextGroup, PreviousGroup};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms");
    std::fs::create_dir_all(root.join("2 systems")).unwrap();
    for name in ["10", "2", "Alpha", "arcade", "Beta", "Αλφα", "αρκούδα"] {
        std::fs::write(root.join(format!("{name}.gb")), []).unwrap();
    }
    let mut browser = start(temp.path());
    assert!(!browser.navigate(NextGroup, false));
    wait_for_page(&mut browser);
    assert_eq!(selection(&mut browser), 0);
    assert!(!browser.navigate(PreviousGroup, false));
    for expected in ["2", "Alpha", "Beta", "Αλφα"] {
        assert!(browser.navigate(NextGroup, false));
        assert_eq!(browser.page.selected().unwrap().name(), expected);
    }
    assert!(!browser.navigate(NextGroup, false));
    assert!(browser.navigate(List(Navigation::Down), false));
    assert!(!browser.navigate(List(Navigation::Down), true));
    for expected in ["Αλφα", "Beta", "Alpha"] {
        assert!(browser.navigate(PreviousGroup, false));
        assert_eq!(browser.page.selected().unwrap().name(), expected);
    }
    browser.open(3, false);
    assert!(!browser.navigate(PreviousGroup, false));
    browser.back();
    assert!(browser.navigate(NextGroup, false));
    drop(browser);
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    assert_eq!(selection(&mut browser), 5);
}
