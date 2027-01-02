use super::super::{Damage, EXTENSIONS, Menu};
use super::*;
use retroflux_browser::ListingOptions;
use retroflux_ui::clean::Style;
use retroflux_ui::{Frame, Navigation, Ui, Viewport};
use std::thread;

fn draw(
    ui: &mut Ui,
    viewport: Viewport,
    view: &mut BrowserView,
    browser: &Browser,
) -> Frame<Message> {
    let mut screen = Screen::new(ui, viewport, Style::Library);
    view.draw(
        &mut screen,
        browser,
        false,
        Header::default(),
        None,
        &mut Vec::new(),
    );
    screen.finish()
}

fn target(frame: &Frame<Message>, action: Message) -> (f32, f32) {
    let viewport = frame.viewport();
    let (w, h) = viewport.logical_size();
    let scale = viewport.scale();
    for y in (0..(h * scale) as u32).rev().step_by(2) {
        for x in (0..(w * scale) as u32).step_by(2) {
            if frame.hit_test(x as f32, y as f32) == Some(&action) {
                return (x as f32, y as f32);
            }
        }
    }
    panic!("missing {action:?}")
}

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
    while browser.poll() != Some(retroflux_browser::Update::Listing) {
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
fn root_footer_offers_settings_and_open_without_game_actions_or_back() {
    let mut menu = Menu::default();
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    let mut ui = crate::ui::new();
    let frame = menu.layout(&mut ui, viewport);
    let (_, y) = target(&frame, Message::Confirm);
    let mut footer = (0..640)
        .filter_map(|x| frame.hit_test(x as f32, y))
        .collect::<Vec<_>>();
    footer.dedup();
    assert_eq!(
        footer,
        [
            &Message::SystemPage(false),
            &Message::SystemPage(true),
            &Message::Settings,
            &Message::Confirm
        ]
    );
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
        let viewport = Viewport::new(width, height, 480.0, f32::from(percent) / 100.0).unwrap();
        let frame = menu.layout(&mut ui, viewport);
        assert_eq!(frame.confirm(), Some(&Message::Browse(0)));
        let (x, y) = target(&frame, Message::Confirm);

        for action in [Message::Settings, Message::Back, Message::Actions] {
            let (other_x, other_y) = target(&frame, action);
            assert_eq!(
                frame.press(x, y).unwrap().release(&frame, other_x, other_y),
                None
            );
            assert_eq!(
                frame
                    .press(other_x, other_y)
                    .unwrap()
                    .release(&frame, other_x, other_y),
                Some(action)
            );
        }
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
    draw(&mut ui, viewport, &mut view, &browser);
    view.navigate(&mut browser, Movement::List(Navigation::Last), false);
    view.navigate(&mut browser, Movement::List(Navigation::Up), false);
    let visible = view.cursor(&browser).visible();
    let frame = draw(&mut ui, viewport, &mut view, &browser);
    let Some(&Message::Browse(index)) = frame.confirm() else {
        panic!()
    };
    assert_eq!(index, 98);
    let selected = browser.open(index, true).unwrap();
    assert_eq!(selected.name, "Example 98");
    assert_eq!(
        draw(&mut ui, viewport, &mut view, &browser).confirm(),
        frame.confirm()
    );
    browser.open(index, false);
    assert!(browser.can_go_back());
    assert!(!view.navigate(&mut browser, Movement::List(Navigation::First), false));
    browser.back();
    let restored = draw(&mut ui, viewport, &mut view, &browser);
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
    draw(&mut ui, viewport, &mut view, &browser);
    enter_system(&mut browser);
    browser.played();
    wait_for_saves(&mut browser);
    browser.back();
    let frame = draw(&mut ui, viewport, &mut view, &browser);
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
    for (index, location) in [(0, Location::Recent), (2, Location::Favorites)] {
        browser.open(index, false);
        assert_eq!(browser.location(), &location);
        wait_for_page(&mut browser);
        assert_eq!(action_label(&browser, false), Some("Refresh"));
        browser.back();
        assert_eq!(selection(&mut browser), index);
    }
}

#[test]
fn failed_empty_and_populated_pages_offer_retry_refresh_and_open() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms");
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    assert_eq!(action_label(&browser, false), Some("Retry"));
    std::fs::create_dir(&root).unwrap();
    browser.reload();
    wait_for_page(&mut browser);
    assert_eq!(action_label(&browser, false), Some("Refresh"));
    std::fs::write(root.join("A.gb"), []).unwrap();
    browser.reload();
    wait_for_page(&mut browser);
    assert_eq!(action_label(&browser, false), Some("Refresh"));
    std::fs::create_dir(root.join("gb")).unwrap();
    std::fs::write(root.join("gb/A.gb"), []).unwrap();
    browser.reload();
    wait_for_page(&mut browser);
    assert_eq!(action_label(&browser, false), Some("Open"));
}

fn selection(browser: &mut Browser) -> usize {
    let mut view = BrowserView::default();
    let mut ui = crate::ui::new();
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    let frame = draw(&mut ui, viewport, &mut view, browser);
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
    assert_eq!(menu.browser.as_ref().unwrap().zoom(), Some(110));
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
        draw(&mut ui, viewport, &mut view, &browser).confirm(),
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
    let empty = draw(&mut ui, viewport, &mut view, &browser);
    assert_eq!(action_label(&browser, false), Some("Refresh"));
    assert_eq!(empty.confirm(), Some(&Message::Retry));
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
    draw(&mut ui, viewport, &mut view, &browser);
    let page = view.cursor(&browser).visible().len();
    assert!(view.navigate(&mut browser, Movement::NextGroup, false));
    assert_eq!(selected_name(&browser), format!("Demo {page:02}"));
    assert!(view.navigate(&mut browser, Movement::PreviousGroup, false));
    assert_eq!(selected_name(&browser), "Demo 00");
}

#[test]
fn long_multibyte_metadata_is_bounded_before_preview_layout() {
    use std::fs;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms/gb");
    let lists = temp.path().join("ES-DE/gamelists/gb");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&lists).unwrap();
    fs::write(root.join("Mint.gb"), []).unwrap();
    let genre = "森".repeat(20_000);
    fs::write(
        lists.join("gamelist.xml"),
        format!(
            "<gameList><game><path>./Mint.gb</path><releasedate>19920101T000000</releasedate>\
             <genre>{genre}</genre><players>1-2</players><desc>{genre}</desc></game></gameList>"
        ),
    )
    .unwrap();
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    let Listing::Ready(systems) = browser.listing() else {
        panic!()
    };
    let system = systems
        .iter()
        .position(|e| matches!(e, Entry::Folder(Location::Folder(_))))
        .unwrap();
    browser.open(system, false);
    wait_for_page(&mut browser);
    let Listing::Ready(entries) = browser.listing() else {
        panic!()
    };
    let Entry::Game(game) = &entries[0] else {
        panic!()
    };
    let description = game.metadata.description().unwrap();
    assert_eq!(description, genre);
    assert_eq!(preview::bounded(description), "森".repeat(341));
    let facts = preview::game_facts(&game.metadata);
    assert!(facts.starts_with("1992 · 森"));
    assert!(facts.ends_with(" · 1–2 players"));
    assert!(facts.len() < 2048);
}

const BLUE: [u8; 4] = [17, 110, 168, 255];
const RED: [u8; 4] = [180, 10, 10, 255];

fn cover_menu(with_red: bool) -> (tempfile::TempDir, Menu) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms/gb");
    let covers = temp.path().join("ES-DE/downloaded_media/gb/covers");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&covers).unwrap();
    std::fs::write(root.join("Blue.gb"), []).unwrap();
    std::fs::write(root.join("Red.gb"), []).unwrap();
    for (name, color) in [("Blue", BLUE), ("Red", RED)] {
        if name == "Red" && !with_red {
            continue;
        }
        let file = std::fs::File::create(covers.join(format!("{name}.png"))).unwrap();
        let mut encoder = png::Encoder::new(file, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&color)
            .unwrap();
    }
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    enter_system(&mut browser);
    let menu = Menu {
        browser: Some(browser),
        play: true,
        ..Menu::default()
    };
    (temp, menu)
}

fn artwork(pixels: Vec<u8>) -> [u8; 4] {
    let start = (150 * 640 + 500) * 4;
    pixels[start..start + 4].try_into().unwrap()
}

#[test]
fn clean_cover_survives_launch_and_the_first_frame_back_without_a_decode() {
    // Confirm the selected game, or tap its prefetched neighbour directly.
    for (row, expected) in [(0, BLUE), (1, RED)] {
        let (_temp, mut menu) = cover_menu(true);
        let mut ui = crate::ui::new();
        let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
        let mut renderer = retroflux_ui::SoftwareRenderer::default();
        menu.layout(&mut ui, viewport);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while menu.loading() {
            assert!(std::time::Instant::now() < deadline);
            menu.update();
            thread::yield_now();
        }
        let library = menu.layout(&mut ui, viewport);
        assert_eq!(
            artwork(renderer.draw_overlay(&mut ui, &library).unwrap()),
            BLUE
        );

        assert!(menu.apply(Message::Browse(row)).is_some());
        let launch = menu.layout_current(&mut ui, viewport);
        assert_eq!(
            artwork(renderer.draw_overlay(&mut ui, &launch).unwrap()),
            expected
        );
        menu.played();
        menu.finished_playing(std::time::Duration::from_secs(1));
        let exiting = menu.layout_current(&mut ui, viewport);
        assert_eq!(
            artwork(renderer.draw_overlay(&mut ui, &exiting).unwrap()),
            expected
        );
        let back = menu.layout(&mut ui, viewport);
        assert_eq!(
            artwork(renderer.draw_overlay(&mut ui, &back).unwrap()),
            expected
        );
    }
}

#[test]
fn clean_artwork_is_a_visual_update_that_preserves_row_targets() {
    let (_temp, mut menu) = cover_menu(false);
    let mut ui = crate::ui::new();
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    let before = menu.layout(&mut ui, viewport);
    let (_, y) = target(&before, Message::Browse(0));
    assert_eq!(before.hit_test(550., y), None);
    let press = before.press(50., y).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let damage = menu.poll_updates();
        assert_ne!(
            damage,
            Damage::Targets,
            "artwork must not cancel a pending tap"
        );
        if damage == Damage::Paint {
            break;
        }
        assert!(menu.loading() && std::time::Instant::now() < deadline);
        thread::sleep(std::time::Duration::from_millis(1));
    }
    let after = menu.layout(&mut ui, viewport);
    assert_eq!(press.release(&after, 50., y), Some(Message::Browse(0)));
    assert_eq!(after.hit_test(550., y), None);
    let mut renderer = retroflux_ui::SoftwareRenderer::default();
    let blue = artwork(renderer.draw_overlay(&mut ui, &after).unwrap());
    assert_eq!(blue, [17, 110, 168, 255]);
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    let next = menu.layout(&mut ui, viewport);
    assert_eq!(next.confirm(), Some(&Message::Browse(1)));
    assert_eq!(next.hit_test(50., y), before.confirm());
    assert_eq!(next.hit_test(550., y), None);
    assert_ne!(
        artwork(renderer.draw_overlay(&mut ui, &next).unwrap()),
        blue
    );
    while menu.loading() {
        assert_ne!(menu.poll_updates(), Damage::Targets);
        assert!(std::time::Instant::now() < deadline);
        thread::yield_now();
    }
    let missing = menu.layout(&mut ui, viewport);
    let placeholder = artwork(renderer.draw_overlay(&mut ui, &missing).unwrap());
    assert_ne!(
        artwork(renderer.draw_overlay(&mut ui, &before).unwrap()),
        placeholder,
        "a game with local art must never flash the missing-art tile"
    );
    assert!(menu.navigate(Movement::List(Navigation::Up), false));
    let back = menu.layout(&mut ui, viewport);
    assert_eq!(
        artwork(renderer.draw_overlay(&mut ui, &back).unwrap()),
        blue,
        "the previous game's cover is ready on the first frame back"
    );
}

#[test]
fn system_tiles_preserve_display_names_and_open_from_a_grid() {
    let temp = tempfile::tempdir().unwrap();
    for name in ["gb", "gba", "My games"] {
        let dir = temp.path().join("roms").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Example.gb"), []).unwrap();
    }
    let mut menu = Menu {
        browser: Some(start(temp.path())),
        ..Default::default()
    };
    wait_for_page(menu.browser.as_mut().unwrap());
    let Listing::Ready(entries) = menu.browser.as_ref().unwrap().listing() else {
        panic!("expected systems");
    };
    assert_eq!(
        entries.iter().map(entry_name).collect::<Vec<_>>(),
        [
            "My games",
            "Nintendo Game Boy",
            "Nintendo Game Boy Advance",
            "All Games"
        ]
    );
    let mut ui = crate::ui::new();
    for (width, height) in [(320, 240), (1280, 720)] {
        let viewport = Viewport::new(width, height, 480., 1.).unwrap();
        let frame = menu.layout(&mut ui, viewport);
        let (x, y) = target(&frame, Message::Browse(2));
        let (previous, top) = target(&frame, Message::Browse(1));
        assert!(previous < x);
        assert_eq!(top, y);
        let tap = frame.press(x, y).unwrap().release(&frame, x, y).unwrap();
        assert!(menu.apply(tap).is_none());
        wait_for_page(menu.browser.as_mut().unwrap());
        let browser = menu.browser.as_ref().unwrap();
        assert_eq!(
            location_name(browser.location()),
            "Nintendo Game Boy Advance"
        );
        assert_eq!(selected_name(browser), "Example");
        let frame = menu.layout(&mut ui, viewport);
        let (x, y) = target(&frame, Message::Back);
        menu.apply(frame.press(x, y).unwrap().release(&frame, x, y).unwrap());
        assert_eq!(menu.layout(&mut ui, viewport).confirm(), Some(&tap));
    }
}

#[test]
fn grid_tracks_the_same_system_across_layouts_and_short_pages() {
    let mut menu = Menu::default();
    let mut ui = crate::ui::new();
    let view = |w, h| Viewport::new(w, h, 480., 1.).unwrap();
    let normal = view(640, 480);
    let frame = menu.layout(&mut ui, normal);
    assert_eq!(frame.confirm(), Some(&Message::Open(0)));
    assert!(menu.navigate(Movement::Right, false));
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    assert_eq!(
        menu.layout(&mut ui, normal).confirm(),
        Some(&Message::Open(4))
    );
    assert!(menu.navigate(Movement::List(Navigation::Up), false));
    assert!(menu.navigate(Movement::NextGroup, false));
    assert_eq!(
        menu.layout(&mut ui, normal).confirm(),
        Some(&Message::Open(7))
    );
    for (viewport, columns) in [
        (view(480, 854), 2),
        (view(480, 565), 3),
        (view(1280, 720), 4),
    ] {
        assert_eq!(
            menu.layout(&mut ui, viewport).confirm(),
            Some(&Message::Open(7))
        );
        assert!(menu.navigate(Movement::List(Navigation::Up), false));
        assert_eq!(
            menu.layout(&mut ui, viewport).confirm(),
            Some(&Message::Open(7 - columns))
        );
        assert!(menu.navigate(Movement::List(Navigation::Down), false));
    }
    assert!(menu.navigate(Movement::NextGroup, false));
    assert_eq!(
        menu.layout(&mut ui, normal).confirm(),
        Some(&Message::Open(10))
    );
    assert!(!menu.navigate(Movement::Right, true));
    assert!(menu.navigate(Movement::Right, false));
    assert_eq!(
        menu.layout(&mut ui, normal).confirm(),
        Some(&Message::Open(0))
    );
}

#[test]
fn system_rows_follow_discovery_and_restore_games_even_when_shortcuts_shift() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms");
    for system in ["gb", "gba"] {
        std::fs::create_dir_all(root.join(system)).unwrap();
        for name in ["Alpha.gb", "Bravo.gb"] {
            std::fs::write(root.join(system).join(name), []).unwrap();
        }
    }
    let mut menu = Menu {
        browser: Some(start(temp.path())),
        play: true,
        ..Default::default()
    };
    let mut ui = crate::ui::new();
    let viewport = Viewport::new(640, 480, 480., 1.).unwrap();
    wait_for_page(menu.browser.as_mut().unwrap());
    menu.apply(Message::Browse(0));
    wait_for_page(menu.browser.as_mut().unwrap());
    menu.layout(&mut ui, viewport);
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    let launch = menu.apply(Message::Browse(1)).unwrap();
    assert_eq!(launch.path, root.join("gb/Bravo.gb"));
    menu.played();
    wait_for_saves(menu.browser.as_mut().unwrap());
    menu.apply(Message::Back);
    assert_eq!(
        selected_name(menu.browser.as_ref().unwrap()),
        "Nintendo Game Boy"
    );
    assert_eq!(
        menu.layout(&mut ui, viewport).confirm(),
        Some(&Message::Browse(1))
    );
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    menu.apply(Message::Browse(2));
    wait_for_page(menu.browser.as_mut().unwrap());
    assert_eq!(
        menu.apply(Message::Browse(0)).unwrap().path,
        root.join("gba/Alpha.gb")
    );
    menu.apply(Message::Back);
    menu.apply(Message::Browse(1));
    wait_for_page(menu.browser.as_mut().unwrap());
    assert_eq!(selected_name(menu.browser.as_ref().unwrap()), "Bravo");
    assert_eq!(
        menu.layout(&mut ui, viewport).confirm(),
        Some(&Message::Browse(1))
    );
}

#[test]
fn stock_game_actions_open_settings_and_tapping_a_color_restores_its_row() {
    let temp = tempfile::tempdir().unwrap();
    let system = temp.path().join("roms/System");
    std::fs::create_dir_all(&system).unwrap();
    std::fs::write(system.join("Example.gb"), []).unwrap();
    let mut browser = start(temp.path());
    wait_for_page(&mut browser);
    browser.open(0, false);
    wait_for_page(&mut browser);
    let mut menu = Menu {
        browser: Some(browser),
        play: true,
        ..Default::default()
    };
    let mut ui = crate::ui::new();
    let viewport = Viewport::new(640, 480, 480., 1.).unwrap();
    let colors = Message::AppOption(crate::menu::AppSetting::AccentColor);
    for action in [
        Message::Actions,
        Message::Settings,
        colors,
        Message::AppValue(1),
    ] {
        let frame = menu.layout(&mut ui, viewport);
        let (x, y) = target(&frame, action);
        let tap = frame.press(x, y).unwrap().release(&frame, x, y).unwrap();
        assert!(menu.apply(tap).is_none());
    }
    assert_eq!(menu.accent(), retroflux_ui::Color::rgb(125, 201, 255));
    assert_eq!(menu.layout(&mut ui, viewport).confirm(), Some(&colors));
    menu.apply(Message::Back);
    assert!(menu.playable());
}
