use retroflux_ui::{Navigation, Ui, Viewport};

use super::*;

fn page(listing: Listing) -> Page {
    Page {
        location: Location::Root,
        initial: 0,
        cursor: ListState::default(),
        listing,
    }
}

#[test]
fn root_footer_only_offers_open() {
    let mut menu = super::super::Menu::default();
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    let mut ui = Ui::with_font("Inter Tight", crate::launcher::FONT.to_vec());
    let frame = ui.layout(viewport, menu.view(640.0));
    let mut footer = (0..640)
        .filter_map(|x| frame.hit_test(x as f32, 434.0))
        .collect::<Vec<_>>();
    footer.dedup();
    assert_eq!(footer, [&Message::Confirm]);
}

#[test]
fn grouped_hints_keep_separate_click_targets_at_handheld_sizes() {
    let game = Game {
        name: "Example".into(),
        path: "example.gb".into(),
        emulator: None,
        system_alias: None,
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms");
    std::fs::create_dir(&root).unwrap();
    let mut favorites = Favorites::load(&root, temp.path()).unwrap();
    favorites.paths.insert(game.path.clone());
    let browser = Browser {
        parents: vec![page(Listing::Ready(vec![]))],
        page: page(Listing::Ready(vec![Entry::Game(game)])),
        favorites: Some(favorites),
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
        let y = height as f32 - 46.0 * scale;
        let mut actions = (0..width)
            .filter_map(|x| frame.hit_test(x as f32, y).copied())
            .collect::<Vec<_>>();
        actions.dedup();
        assert_eq!(
            actions,
            [Message::ToggleFavorite, Message::Back, Message::Confirm]
        );
        // The groups must have room to separate, not shrink to ellipses.
        let gap = (0..width)
            .filter(|&x| frame.hit_test(x as f32, y).is_none())
            .count();
        assert!(gap as f32 >= 52.0 * scale, "{width}×{height}: {gap}");
        let press = frame.press(width as f32 - 30.0 * scale, y).unwrap();
        assert_eq!(press.release(&frame, 30.0 * scale, y), None);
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
                system_alias: None,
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
    ui.layout(viewport, browser.view(640.0, None).0);
    browser.navigate(Movement::List(Navigation::Last), false);
    browser.navigate(Movement::List(Navigation::Up), false);
    let visible = browser.page.cursor.visible();
    let frame = ui.layout(viewport, browser.view(640.0, None).0);
    let Some(&Message::Browse(index)) = frame.confirm() else {
        panic!()
    };
    assert_eq!(index, 98);
    let selected = browser.open(index, true).unwrap();
    assert_eq!(selected.name, "Example 98");
    assert_eq!(
        ui.layout(viewport, browser.view(640.0, None).0).confirm(),
        frame.confirm()
    );
    browser.open(index, false);
    assert!(browser.can_go_back());
    assert!(!browser.navigate(Movement::List(Navigation::First), false));
    browser.back();
    let restored = ui.layout(viewport, browser.view(640.0, None).0);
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
    assert_eq!(browser.view(640.0, None).1, Some("Refresh"));
}

#[test]
fn a_new_folder_waits_for_an_abandoned_read_without_blocking_navigation() {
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
    assert_eq!(browser.view(640.0, None).1, Some("Retry"));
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
    let frame = ui.layout(viewport, browser.view(640.0, None).0);
    let Some(&Message::Browse(index)) = frame.confirm() else {
        panic!("expected a selected row");
    };
    index
}

#[test]
fn show_discs_keeps_direct_launch_and_favorites_available_beside_the_playlist() {
    let dir = tempfile::tempdir().unwrap();
    let system = dir.path().join("roms/Console (test)");
    std::fs::create_dir_all(&system).unwrap();
    std::fs::write(system.join("A.chd"), []).unwrap();
    std::fs::write(system.join("B.chd"), []).unwrap();
    std::fs::write(system.join("Set.m3u"), "A.chd\nB.chd\n").unwrap();

    let mut browser = start(dir.path());
    browser.options.show_discs = true;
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
fn startup_saved_zoom_does_not_resize_an_open_picker() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms");
    std::fs::create_dir(&root).unwrap();
    History::load(&root, base).unwrap().set_zoom(80);
    let mut menu = super::super::Menu {
        browser: Some(start(base)),
        ..Default::default()
    };
    menu.apply(Message::Sizes);
    wait_for_page(menu.browser.as_mut().unwrap());
    assert_eq!(menu.percent(), 100);
    menu.apply(Message::Back);
    assert_eq!(menu.percent(), 80);
}

#[test]
fn startup_zoom_overrides_saved_size_and_survives_restart() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms");
    std::fs::create_dir(&root).unwrap();
    History::load(&root, base).unwrap().set_zoom(80);
    let mut menu = super::super::Menu {
        browser: Some(start(base)),
        ..Default::default()
    };
    menu.apply(Message::Zoom(105));
    assert!(!menu.browser.as_mut().unwrap().update());
    menu.apply(Message::Zoom(110));
    assert_eq!(menu.layout_percent(), 100);
    assert_eq!(menu.percent(), 110);
    wait_for_page(menu.browser.as_mut().unwrap());
    assert_eq!(menu.layout_percent(), 110);
    drop(menu);
    assert_eq!(History::load(&root, base).unwrap().zoom, Some(110));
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
    assert!(browser.notice.unwrap().to_lowercase().contains("history"));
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
    assert_eq!(browser.notice, Some("Could not save UI size"));
    assert_eq!(browser.zoom(), Some(120));
}

#[test]
fn only_played_games_enter_recents_and_replaying_moves_the_same_copy_to_the_top() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms");
    std::fs::create_dir(&root).unwrap();
    for name in ["A.gb", "B.gb", "C.gb"] {
        std::fs::write(root.join(name), []).unwrap();
    }
    let mut browser = start(base);
    wait_for_page(&mut browser);
    browser.open(2, false);
    browser.back();
    browser.open(2, true); // failed launch: no frame
    let a = browser.open(0, true).unwrap();
    browser.played();
    assert_eq!(selection(&mut browser), 1);
    assert_eq!(browser.page.selected().unwrap().name(), "A");
    let b = browser.open(2, true).unwrap();
    browser.played();
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(selection(&mut browser), 3);
    browser.open(0, false);
    wait_for_page(&mut browser);
    assert_eq!(browser.page.location.name(), "Recently Played");
    assert_eq!(browser.open(0, true), Some(b.clone()));
    assert!(browser.open(2, true).is_none());
    assert_eq!(browser.open(1, true), Some(a.clone()));
    browser.played();
    browser.set_zoom(115);
    assert_eq!(selection(&mut browser), 0);
    drop(browser);

    let mut browser = start(base);
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.zoom(), Some(115));
    assert_eq!(browser.open(0, true), Some(a));
    assert_eq!(browser.open(1, true), Some(b));
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    browser.back();
    assert_eq!(selection(&mut browser), 0);
    assert_eq!(browser.page.selected().unwrap().name(), "Recently Played");
    assert_eq!(browser.open(1, true).unwrap().name, "A");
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
fn playlists_keep_file_order_and_restore_the_same_launch_target() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let folder = base.join("roms/Pocket (gb)/Series");
    std::fs::create_dir_all(&folder).unwrap();
    for file in ["Z.gb", "A.gb"] {
        std::fs::write(folder.join(file), []).unwrap();
    }
    let lists = base.join("Collections");
    std::fs::create_dir(&lists).unwrap();
    let list = lists.join("Series.txt");
    let contents = "/Roms/Pocket (gb)/Series/Z.gb\n/Roms/Pocket (gb)/Series/A.gb\n";
    std::fs::write(&list, contents).unwrap();

    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(browser.page.selected().unwrap().name(), "Collections");
    browser.open(0, false);
    wait_for_page(&mut browser);
    assert_eq!(browser.page.selected().unwrap().name(), "Series");
    browser.open(0, false);
    wait_for_page(&mut browser);
    assert_eq!(browser.page.selected().unwrap().name(), "Z");
    let game = browser.open(1, true).unwrap();
    assert_eq!(game.path, folder.join("A.gb"));
    assert_eq!(game.emulator.as_deref(), Some("gb"));
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(true));
    drop(browser);

    let mut browser = start(base);
    for _ in 0..3 {
        wait_for_page(&mut browser);
    }
    assert_eq!(selection(&mut browser), 1);
    assert_eq!(browser.open(1, true), Some(game.clone()));
    browser.back();
    browser.back();
    assert_eq!(selection(&mut browser), 1);
    browser.open(0, false);
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true), Some(game.clone()));
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert!(!browser.can_go_back());
    assert_eq!(browser.page.selected().unwrap().name(), "Collections");
    assert_eq!(std::fs::read_to_string(list).unwrap(), contents);
    assert!(game.path.exists());
}

#[test]
fn favorites_preserve_a_missing_game_and_the_current_library_selection() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms");
    std::fs::create_dir(&root).unwrap();
    for file in ["B.gb", "A.gb"] {
        std::fs::write(root.join(file), []).unwrap();
    }
    let mut browser = start(base);
    wait_for_page(&mut browser);
    browser.open(1, true);
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(selection(&mut browser), 2);
    assert_eq!(browser.page.selected().unwrap().name(), "B");
    std::fs::remove_file(root.join("B.gb")).unwrap();
    browser.open(1, true);
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    browser.open(0, false);
    wait_for_page(&mut browser);
    assert_eq!(browser.page.selected().unwrap().name(), "A");
    assert!(browser.open(1, true).is_none());
    drop(browser);

    std::fs::write(root.join("B.gb"), []).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.open(1, true).unwrap().name, "B");
    browser.toggle_favorite();
    wait_for_page(&mut browser);
    assert_eq!(browser.page.selected().unwrap().name(), "A");
    assert_eq!(selection(&mut browser), 0);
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
    assert_eq!(browser.notice, Some("Could not load favorites"));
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
    assert_eq!(browser.notice, Some("Could not save favorites"));
    assert_eq!(browser.favorite_selected(), Some(false));
    assert_eq!(browser.page.selected().unwrap().name(), "A");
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
    assert_eq!(browser.view(640.0, None).1, Some("Refresh"));
    drop(browser);

    std::fs::create_dir(&folder).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.parents.len(), 2);
    std::fs::remove_dir(&folder).unwrap();
    wait_for_page(&mut browser);
    assert_eq!(browser.parents.len(), 1);
    assert_eq!(browser.view(640.0, None).1, Some("Open"));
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
    for name in [
        "10",
        "2",
        "Alpha",
        "The arcade",
        "Beta, A",
        "Αλφα",
        "αρκούδα",
    ] {
        std::fs::write(root.join(format!("{name}.gb")), []).unwrap();
    }
    let mut browser = start(temp.path());
    assert!(!browser.navigate(NextGroup, false));
    wait_for_page(&mut browser);
    assert_eq!(selection(&mut browser), 0);
    assert!(!browser.navigate(PreviousGroup, false));
    for expected in ["2", "Alpha", "A Beta", "Αλφα"] {
        assert!(browser.navigate(NextGroup, false));
        assert_eq!(browser.page.selected().unwrap().name(), expected);
    }
    assert!(!browser.navigate(NextGroup, false));
    assert!(browser.navigate(List(Navigation::Down), false));
    assert!(!browser.navigate(List(Navigation::Down), true));
    for expected in ["Αλφα", "A Beta", "Alpha"] {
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
