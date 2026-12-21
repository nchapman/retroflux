use super::super::{EXTENSIONS, Menu};
use super::*;
use retroflux_browser::ListingOptions;
use retroflux_ui::{Navigation, Viewport};
use std::thread;

fn start(base: &std::path::Path) -> Browser {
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

fn wait_for_saves(browser: &mut Browser) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while browser.polling_history() {
        assert!(std::time::Instant::now() < deadline, "save timed out");
        browser.update();
        thread::yield_now();
    }
}

fn enter_system(browser: &mut Browser) {
    browser.open(0, false);
    wait_for_page(browser);
}

fn selected_name(browser: &Browser) -> &str {
    let Listing::Ready(entries) = browser.listing() else {
        panic!("expected loaded listing")
    };
    entry_name(&entries[browser.index()])
}

fn save_zoom(base: &std::path::Path, percent: u16) {
    let mut browser = start(base);
    wait_for_page(&mut browser);
    browser.set_zoom(percent);
}

#[test]
fn clearing_title_search_keeps_the_match_focused_on_the_first_frame() {
    let temp = tempfile::tempdir().unwrap();
    let system = temp.path().join("roms/gb");
    std::fs::create_dir_all(&system).unwrap();
    for file in ["Alpha.gb", "Bravo.gb", "Charlie.gb"] {
        std::fs::write(system.join(file), []).unwrap();
    }
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    enter_system(&mut browser);
    let mut menu = Menu {
        browser: Some(browser),
        play: true,
        ..Default::default()
    };
    let viewport = Viewport::new(480, 320, 480., 1.).unwrap();
    let mut ui = crate::ui::new();
    menu.apply(Message::Actions);
    menu.apply(Message::Organize);
    menu.apply(Message::Arrange(1));
    assert!(!menu.playable());
    menu.apply(Message::Arrange(5)); // C
    menu.apply(Message::Arrange(0));
    wait_for_page(menu.browser.as_mut().unwrap());
    assert_eq!(selected_name(menu.browser.as_ref().unwrap()), "Charlie");
    assert_eq!(
        menu.layout(&mut ui, viewport).confirm(),
        Some(&Message::Browse(0))
    );
    menu.apply(Message::Back);
    wait_for_page(menu.browser.as_mut().unwrap());
    assert_eq!(selected_name(menu.browser.as_ref().unwrap()), "Charlie");
    assert_eq!(
        menu.layout(&mut ui, viewport).confirm(),
        Some(&Message::Browse(2))
    );
}

#[test]
fn root_footer_only_offers_open() {
    let mut menu = Menu::default();
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    let mut ui = crate::ui::new();
    let frame = ui.layout(viewport, menu.view(640.0));
    let mut footer = (0..640)
        .filter_map(|x| frame.hit_test(x as f32, 434.0))
        .collect::<Vec<_>>();
    footer.dedup();
    assert_eq!(footer, [&Message::Confirm]);
}

#[test]
fn grouped_hints_keep_separate_click_targets_at_handheld_sizes() {
    let temp = tempfile::tempdir().unwrap();
    let system = temp.path().join("roms/System");
    std::fs::create_dir_all(&system).unwrap();
    std::fs::write(system.join("Example.gb"), []).unwrap();
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    browser.open(0, false);
    wait_for_page(&mut browser);
    browser.toggle_favorite();
    wait_for_saves(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(true));
    let mut menu = Menu {
        browser: Some(browser),
        play: true,
        ..Default::default()
    };
    let mut ui = crate::ui::new();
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
        assert_eq!(actions, [Message::Actions, Message::Back, Message::Confirm]);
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
    let mut ui = crate::ui::new();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms/gb");
    std::fs::create_dir_all(&root).unwrap();
    for i in 0..100 {
        std::fs::write(root.join(format!("Example {i:02}.gb")), []).unwrap();
    }
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    enter_system(&mut browser);
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    let mut view = BrowserView::default();
    ui.layout(viewport, view.view(&mut browser, 640.0, None).0);
    view.navigate(&mut browser, Movement::List(Navigation::Last), false);
    view.navigate(&mut browser, Movement::List(Navigation::Up), false);
    let visible = view.cursor(&browser).visible();
    let frame = ui.layout(viewport, view.view(&mut browser, 640.0, None).0);
    let Some(&Message::Browse(index)) = frame.confirm() else {
        panic!()
    };
    assert_eq!(index, 98);
    let selected = browser.open(index, true).unwrap();
    assert_eq!(selected.name, "Example 98");
    assert_eq!(
        ui.layout(viewport, view.view(&mut browser, 640.0, None).0)
            .confirm(),
        frame.confirm()
    );
    browser.open(index, false);
    assert!(browser.can_go_back());
    assert!(!view.navigate(&mut browser, Movement::List(Navigation::First), false));
    browser.back();
    let restored = ui.layout(viewport, view.view(&mut browser, 640.0, None).0);
    assert!(restored.confirm() == frame.confirm());
    assert_eq!(view.cursor(&browser).visible(), visible);
}

#[test]
fn a_shortcut_can_shift_the_last_row_past_the_previous_layout() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms");
    std::fs::create_dir_all(root.join("gb")).unwrap();
    std::fs::write(root.join("gb/A.gb"), []).unwrap();
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    let mut view = BrowserView::default();
    let mut ui = crate::ui::new();
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    ui.layout(viewport, view.view(&mut browser, 640.0, None).0);
    enter_system(&mut browser);
    browser.played();
    wait_for_saves(&mut browser);
    browser.back();
    let frame = ui.layout(viewport, view.view(&mut browser, 640.0, None).0);
    assert_eq!(frame.confirm(), Some(&Message::Browse(1)));
    assert_eq!(browser.index(), 1);
}

#[test]
fn existing_gamelists_offer_empty_recent_and_favorites_pages_around_the_system() {
    let temp = tempfile::tempdir().unwrap();
    let system = temp.path().join("roms/gb");
    std::fs::create_dir_all(&system).unwrap();
    std::fs::write(system.join("Example.gb"), []).unwrap();
    std::fs::create_dir_all(temp.path().join("ES-DE/gamelists")).unwrap();
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    let mut view = BrowserView::default();
    for (index, location) in [(0, Location::Recent), (2, Location::Favorites)] {
        browser.open(index, false);
        assert_eq!(browser.location(), &location);
        wait_for_page(&mut browser);
        assert_eq!(view.view(&mut browser, 640., None).1, Some("Refresh"));
        browser.back();
        assert_eq!(selection(&mut browser), index);
    }
}

#[test]
fn failed_empty_and_populated_pages_offer_retry_refresh_and_open() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms");
    let mut browser = start(temp.path());
    let mut view = BrowserView::default();
    wait_for_page(&mut browser);
    assert_eq!(view.view(&mut browser, 640.0, None).1, Some("Retry"));
    std::fs::create_dir(&root).unwrap();
    browser.reload();
    wait_for_page(&mut browser);
    assert_eq!(view.view(&mut browser, 640.0, None).1, Some("Refresh"));
    std::fs::write(root.join("A.gb"), []).unwrap();
    browser.reload();
    wait_for_page(&mut browser);
    assert_eq!(view.view(&mut browser, 640.0, None).1, Some("Refresh"));
    std::fs::create_dir(root.join("gb")).unwrap();
    std::fs::write(root.join("gb/A.gb"), []).unwrap();
    browser.reload();
    wait_for_page(&mut browser);
    assert_eq!(view.view(&mut browser, 640.0, None).1, Some("Open"));
}

fn selection(browser: &mut Browser) -> usize {
    let mut view = BrowserView::default();
    let mut ui = crate::ui::new();
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    let frame = ui.layout(viewport, view.view(browser, 640.0, None).0);
    let Some(&Message::Browse(index)) = frame.confirm() else {
        panic!("expected a selected row");
    };
    index
}

#[test]
fn startup_saved_zoom_does_not_resize_an_open_picker() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms");
    std::fs::create_dir(&root).unwrap();
    save_zoom(base, 80);
    let mut menu = Menu {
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
    save_zoom(base, 80);
    let mut menu = Menu {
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
    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(browser.zoom(), Some(110));
}

#[test]
fn only_played_games_enter_recents_and_replaying_keeps_the_same_copy_selected() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms/gb");
    std::fs::create_dir_all(&root).unwrap();
    for name in ["A.gb", "B.gb", "C.gb"] {
        std::fs::write(root.join(name), []).unwrap();
    }
    let mut browser = start(base);
    wait_for_page(&mut browser);
    enter_system(&mut browser);
    browser.open(2, false);
    browser.back();
    browser.open(2, true); // failed launch: no frame
    // B then A: ties at the gamelist's one-second precision also put A first.
    let b = browser.open(1, true).unwrap();
    browser.played();
    wait_for_saves(&mut browser);
    assert_eq!(selection(&mut browser), 1);
    assert_eq!(selected_name(&browser), "B");
    let a = browser.open(0, true).unwrap();
    browser.played();
    wait_for_saves(&mut browser);
    browser.toggle_favorite();
    wait_for_saves(&mut browser);
    assert_eq!(selection(&mut browser), 0);
    browser.back();
    assert_eq!(selection(&mut browser), 1);
    browser.open(0, false);
    wait_for_page(&mut browser);
    assert_eq!(location_name(browser.location()), "Recently Played");
    let recent = browser.open(0, true).unwrap();
    assert_eq!(recent.path, a.path);
    assert!(recent.is_favorite());
    assert!(browser.open(2, true).is_none());
    assert_eq!(browser.open(1, true).unwrap().path, b.path);
    browser.played();
    browser.set_zoom(115);
    wait_for_saves(&mut browser);
    let index = selection(&mut browser);
    let Listing::Ready(entries) = browser.listing() else {
        panic!()
    };
    let Entry::Game(replayed) = entries[index].clone() else {
        panic!()
    };
    assert_eq!(replayed.path, b.path);
    assert_eq!(replayed.play_count(), 2);
    // B moves ahead of A only if its timestamp advanced past A's second.
    assert_eq!(
        index,
        usize::from(replayed.last_played() <= recent.last_played())
    );
    drop(browser);

    let mut browser = start(base);
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.zoom(), Some(115));
    assert_eq!(selection(&mut browser), index);
    assert_eq!(browser.open(index, true).unwrap(), replayed);
    let other = 1 - index;
    assert_eq!(browser.open(other, true).unwrap(), recent);
    browser.toggle_favorite();
    wait_for_saves(&mut browser);
    browser.back();
    assert_eq!(selection(&mut browser), 0);
    assert_eq!(selected_name(&browser), "Recently Played");
    browser.open(1, false);
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true).unwrap().name, "A");
}

#[test]
fn custom_collections_use_collection_sort_names_and_restore_the_same_launch_target() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let folder = base.join("roms/gb/Series");
    std::fs::create_dir_all(&folder).unwrap();
    for file in ["Z.gb", "A.gb"] {
        std::fs::write(folder.join(file), []).unwrap();
    }
    let lists = base.join("ES-DE/collections");
    std::fs::create_dir_all(&lists).unwrap();
    let list = lists.join("custom-Series.cfg");
    let gamelists = base.join("ES-DE/gamelists/gb");
    std::fs::create_dir_all(&gamelists).unwrap();
    std::fs::write(gamelists.join("gamelist.xml"),
        "<gameList><game><path>./Series/Z.gb</path><collectionsortname>1</collectionsortname></game></gameList>").unwrap();
    let contents = "%ROMPATH%/gb/Series/A.gb\n%ROMPATH%/gb/Series/Z.gb\n";
    std::fs::write(&list, contents).unwrap();

    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert_eq!(selected_name(&browser), "Recently Played");
    browser.open(1, false);
    wait_for_page(&mut browser);
    assert_eq!(selected_name(&browser), "Series");
    browser.open(0, false);
    wait_for_page(&mut browser);
    assert_eq!(selected_name(&browser), "Z");
    let game = browser.open(1, true).unwrap();
    assert_eq!(game.path, folder.join("A.gb"));
    assert_eq!(game.system.id, "gb");
    browser.toggle_favorite();
    wait_for_saves(&mut browser);
    assert_eq!(browser.favorite_selected(), Some(true));
    drop(browser);

    let mut browser = start(base);
    for _ in 0..3 {
        wait_for_page(&mut browser);
    }
    assert_eq!(selection(&mut browser), 1);
    let restored = browser.open(1, true).unwrap();
    assert_eq!(restored.path, game.path);
    assert!(restored.is_favorite());
    browser.back();
    browser.back();
    assert_eq!(selection(&mut browser), 1);
    assert_eq!(selected_name(&browser), "Collections");
    browser.open(3, false);
    wait_for_page(&mut browser);
    assert_eq!(browser.open(0, true), Some(restored));
    browser.toggle_favorite();
    wait_for_saves(&mut browser);
    assert!(!browser.can_go_back());
    assert_eq!(selected_name(&browser), "Favorites");
    assert_eq!(std::fs::read_to_string(list).unwrap(), contents);
    assert!(game.path.exists());
}

#[test]
fn favorites_preserve_a_missing_game_and_the_current_library_selection() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms/gb");
    std::fs::create_dir_all(&root).unwrap();
    for file in ["B.gb", "A.gb"] {
        std::fs::write(root.join(file), []).unwrap();
    }
    let mut browser = start(base);
    wait_for_page(&mut browser);
    enter_system(&mut browser);
    browser.open(1, true);
    browser.toggle_favorite();
    wait_for_saves(&mut browser);
    assert_eq!(selection(&mut browser), 1);
    assert_eq!(selected_name(&browser), "B");
    std::fs::remove_file(root.join("B.gb")).unwrap();
    browser.open(0, true);
    browser.toggle_favorite();
    wait_for_saves(&mut browser);
    browser.back();
    browser.open(1, false);
    wait_for_page(&mut browser);
    assert_eq!(browser.location(), &Location::Favorites);
    assert_eq!(selected_name(&browser), "A");
    assert!(browser.open(1, true).is_none());
    drop(browser);

    std::fs::write(root.join("B.gb"), []).unwrap();
    let mut browser = start(base);
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(browser.open(1, true).unwrap().name, "B");
    browser.toggle_favorite();
    wait_for_saves(&mut browser);
    assert_eq!(selected_name(&browser), "A");
    assert_eq!(selection(&mut browser), 0);
}

#[test]
fn restart_walks_only_discovered_folders_and_highlights_the_same_copy_without_opening_it() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms");
    for source in ["Arcade A", "Arcade B"] {
        let folder = root.join(source).join("Series");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Title.gb"), []).unwrap();
    }
    let mut browser = start(base);
    wait_for_page(&mut browser);
    browser.open(1, true);
    wait_for_page(&mut browser);
    browser.open(0, true);
    wait_for_page(&mut browser);
    let game = browser.open(0, true).unwrap();
    assert_eq!(game.system.id, "Arcade B");
    drop(browser);

    // Shift every index, including the selected game inside the second system.
    std::fs::create_dir(root.join("Another")).unwrap();
    std::fs::write(root.join("Another/Game.gb"), []).unwrap();
    std::fs::create_dir(root.join("Arcade B/Arcade")).unwrap();
    std::fs::write(root.join("Arcade B/Arcade/Game.gb"), []).unwrap();
    std::fs::write(root.join("Arcade B/Series/Another.gb"), []).unwrap();
    std::fs::create_dir(root.join("Arcade B/Series/Extras")).unwrap();
    std::fs::write(root.join("Arcade B/Series/Extras/Game.gb"), []).unwrap();
    let mut browser = start(base);
    for depth in 1..=2 {
        wait_for_page(&mut browser);
        assert_eq!(browser.depth(), depth);
        assert!(matches!(browser.listing(), Listing::Queued));
    }
    wait_for_page(&mut browser);
    assert!(browser.details().is_none());
    assert!(browser.game_selected());
    assert_eq!(selection(&mut browser), 2);
    assert_eq!(browser.open(2, true), Some(game));
    browser.back();
    assert_eq!(selection(&mut browser), 1);
    browser.back();
    assert_eq!(selection(&mut browser), 2);
    drop(browser);

    let mut browser = start(base);
    wait_for_page(&mut browser);
    assert!(!browser.can_go_back());
    assert_eq!(selection(&mut browser), 2);
}

#[test]
fn group_jumps_follow_sorted_display_names_and_remember_the_selected_group() {
    use Movement::{List, NextGroup, PreviousGroup};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms/gb");
    std::fs::create_dir_all(root.join("2 systems")).unwrap();
    std::fs::write(root.join("2 systems/Inside.gb"), []).unwrap();
    for name in ["10", "2", "Alpha", "Arcade", "Beta", "Αλφα", "αρκούδα"] {
        std::fs::write(root.join(format!("{name}.gb")), []).unwrap();
    }
    let gamelist = temp.path().join("ES-DE/gamelists/gb");
    std::fs::create_dir_all(&gamelist).unwrap();
    std::fs::write(gamelist.join("gamelist.xml"),
        "<gameList><game><path>./Arcade.gb</path><name>The Arcade</name><sortname>Arcade</sortname></game></gameList>").unwrap();
    let mut browser = start(temp.path());
    let mut view = BrowserView::default();
    assert!(!view.navigate(&mut browser, NextGroup, false));
    wait_for_page(&mut browser);
    browser.open(1, false);
    wait_for_page(&mut browser);
    let mut ui = crate::ui::new();
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    assert_eq!(
        ui.layout(viewport, view.view(&mut browser, 640.0, None).0)
            .confirm(),
        Some(&Message::Browse(0))
    );
    assert!(!view.navigate(&mut browser, PreviousGroup, false));
    for expected in ["10", "Alpha", "Beta", "Αλφα"] {
        assert!(view.navigate(&mut browser, NextGroup, false));
        assert_eq!(selected_name(&browser), expected);
    }
    assert!(!view.navigate(&mut browser, NextGroup, false));
    assert!(view.navigate(&mut browser, List(Navigation::Down), false));
    assert!(!view.navigate(&mut browser, List(Navigation::Down), true));
    for expected in ["Αλφα", "Beta", "Alpha"] {
        assert!(view.navigate(&mut browser, PreviousGroup, false));
        assert_eq!(selected_name(&browser), expected);
    }
    browser.open(3, false);
    assert!(!view.navigate(&mut browser, PreviousGroup, false));
    browser.back();
    assert!(view.navigate(&mut browser, NextGroup, false));
    drop(browser);
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    wait_for_page(&mut browser);
    assert_eq!(selection(&mut browser), 5);
}

#[test]
fn empty_collection_can_be_refreshed_and_paged_in_title_order() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms");
    let lists = temp.path().join("ES-DE/collections");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir_all(&lists).unwrap();
    let list = lists.join("custom-Picks.cfg");
    std::fs::write(temp.path().join("Outside.gb"), []).unwrap();
    std::fs::write(&list, "%ROMPATH%/../Outside.gb\n%ROMPATH%/Missing.gb\n").unwrap();
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    browser.open(0, false);
    wait_for_page(&mut browser);
    browser.open(0, false);
    wait_for_page(&mut browser);
    let mut view = BrowserView::default();
    let mut ui = crate::ui::new();
    let viewport = Viewport::new(400, 480, 480.0, 1.0).unwrap();
    let (empty, action) = view.view(&mut browser, 400.0, None);
    assert_eq!(action, Some("Refresh"));
    assert_eq!(ui.layout(viewport, empty).confirm(), Some(&Message::Retry));
    assert!(!view.navigate(&mut browser, Movement::NextGroup, false));

    std::fs::create_dir(root.join("gb")).unwrap();
    let mut contents = String::new();
    for i in (0..20).rev() {
        std::fs::write(root.join(format!("gb/Demo {i:02}.gb")), []).unwrap();
        contents.push_str(&format!("%ROMPATH%/gb/Demo {i:02}.gb\n"));
    }
    std::fs::write(list, contents).unwrap();
    browser.reload();
    wait_for_page(&mut browser);
    ui.layout(viewport, view.view(&mut browser, 400.0, None).0);
    let page = view.cursor(&browser).visible().len();
    assert!(view.navigate(&mut browser, Movement::NextGroup, false));
    assert_eq!(selected_name(&browser), format!("Demo {page:02}"));
    assert!(view.navigate(&mut browser, Movement::PreviousGroup, false));
    assert_eq!(selected_name(&browser), "Demo 00");
}

#[test]
fn loaded_cover_reserves_space_outside_the_game_hit_target() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms/gb");
    let covers = temp.path().join("ES-DE/downloaded_media/gb/covers");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&covers).unwrap();
    std::fs::write(root.join("Blue.gb"), []).unwrap();
    // A single solid blue pixel, PNG RGB8.
    let png = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2,
        0, 0, 0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 120, 156, 99, 16, 204, 91, 1, 0,
        1, 187, 1, 40, 183, 121, 92, 43, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    std::fs::write(covers.join("Blue.png"), png).unwrap();
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    enter_system(&mut browser);
    let mut view = BrowserView::default();
    let mut ui = crate::ui::new();
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    let before = ui.layout(viewport, view.view(&mut browser, 640.0, None).0);
    assert_eq!(before.hit_test(550.0, 72.0), Some(&Message::Browse(0)));
    wait_for_page(&mut browser);
    let after = ui.layout(viewport, view.view(&mut browser, 640.0, None).0);
    assert_eq!(after.hit_test(550.0, 72.0), None);
    assert_eq!(after.hit_test(50.0, 72.0), before.confirm());
    assert_eq!(after.confirm(), before.confirm());
}
