use super::*;
use retroflux_ui::{Ui, Viewport};
use std::time::{Duration, Instant};
use std::{fs, thread};

fn focused(ui: &mut Ui, menu: &mut Menu) -> Option<Message> {
    let viewport =
        Viewport::new(640, 480, 480.0, f32::from(menu.layout_percent()) / 100.0).unwrap();
    menu.layout(ui, viewport).confirm().copied()
}

fn library(base: &std::path::Path, play: bool) -> Menu {
    Menu::with_storage(
        Library {
            root: base.join("roms"),
            options: Default::default(),
        },
        base.to_owned(),
        play,
        EXTENSIONS,
    )
}

#[test]
fn only_a_library_with_a_host_reader_polls_for_battery_changes() {
    fn read() -> Option<Battery> {
        Some(Battery {
            percent: 10,
            charging: false,
        })
    }

    let mut demo = Menu::new(None, false);
    demo.set_battery_reader(read);
    demo.update();
    assert_eq!(demo.deadline(), None);

    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("roms")).unwrap();
    let mut menu = library(root.path(), false);
    settle(&mut menu);
    assert_eq!(menu.deadline(), None);
    menu.set_battery_reader(read);
    let start = Instant::now();
    while menu.power.battery.is_none() {
        assert!(start.elapsed() < Duration::from_secs(5));
        let updates = menu.poll_updates();
        if menu.power.battery.is_some() {
            assert_eq!(updates, (true, false));
        }
        thread::yield_now();
    }
    assert_eq!(menu.power.battery, read());
    assert!(menu.deadline().unwrap() >= start + Duration::from_secs(60));
}

fn settle(menu: &mut Menu) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while menu.loading() {
        assert!(Instant::now() < deadline, "menu did not settle");
        menu.update();
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn ui_size_is_scoped_to_the_storage_directory_for_the_same_library() {
    let roms = tempfile::tempdir().unwrap();
    let private = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let open = |storage: &std::path::Path| {
        let library = Library {
            root: roms.path().to_owned(),
            options: Default::default(),
        };
        let mut menu = Menu::with_storage(library, storage.to_owned(), false, EXTENSIONS);
        settle(&mut menu);
        menu
    };
    let mut menu = open(private.path());
    menu.apply(Message::Zoom(115));
    settle(&mut menu);
    drop(menu);
    assert_eq!(open(private.path()).percent(), 115);
    assert_eq!(open(other.path()).percent(), 100);
}

#[test]
fn demo_favorites_follow_the_game_and_back_restores_the_system() {
    let mut ui = crate::ui::new();
    let mut menu = Menu::new(None, false);
    assert!(!menu.update());
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Open(0)));
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    let open = focused(&mut ui, &mut menu).unwrap();
    assert_eq!(open, Message::Open(1));
    menu.apply(open);
    let game = focused(&mut ui, &mut menu).unwrap();
    assert_eq!(game, Message::Favorite(1, 0));
    menu.apply(game);
    menu.apply(Message::Back);
    assert_eq!(focused(&mut ui, &mut menu), Some(open));
    menu.apply(open);
    assert_eq!(focused(&mut ui, &mut menu), Some(game));
    assert!(menu.favorites.contains(&(1, 0)));
    menu.apply(game);
    assert!(menu.favorites.is_empty());
}

#[test]
fn launch_failure_and_size_picker_block_game_actions_until_dismissed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms/gb");
    fs::create_dir_all(&root).unwrap();
    for name in ["Amber.gb", "Blue.gb"] {
        fs::write(root.join(name), []).unwrap();
    }
    let mut menu = library(temp.path(), true);
    let mut ui = crate::ui::new();
    assert!(menu.loading());
    assert_eq!(menu.deadline(), None);
    assert_eq!(focused(&mut ui, &mut menu), None);
    settle(&mut menu);
    menu.apply(Message::Browse(0));
    settle(&mut menu);
    assert!(menu.playable());
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Browse(0)));
    assert!(menu.navigate(Movement::NextGroup, false));
    let launch = focused(&mut ui, &mut menu).unwrap();
    assert_eq!(menu.apply(launch).unwrap().path, root.join("Blue.gb"));
    menu.failed("No emulator assigned".into());
    assert!(!menu.playable());
    assert!(!menu.navigate(Movement::PreviousGroup, false));
    assert!(menu.apply(launch).is_none());
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Back));
    menu.apply(Message::Back);
    assert_eq!(focused(&mut ui, &mut menu), Some(launch));

    menu.apply(Message::Zoom(113));
    menu.apply(Message::Sizes);
    assert!(!menu.playable());
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Zoom(110)));
    menu.apply(Message::ToggleFavorite);
    assert_eq!(
        menu.browser.as_ref().unwrap().favorite_selected(),
        Some(false)
    );
    assert!(menu.navigate(Movement::List(Navigation::Last), false));
    let size = focused(&mut ui, &mut menu).unwrap();
    menu.apply(size);
    assert_eq!(menu.layout_percent(), 125);
    assert!(menu.playable());
    assert_eq!(focused(&mut ui, &mut menu), Some(launch));
    menu.apply(Message::Actions);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Details));
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    let action = focused(&mut ui, &mut menu).unwrap();
    assert_eq!(action, Message::ToggleFavorite);
    menu.apply(action);
    settle(&mut menu);
    assert_eq!(
        menu.browser.as_ref().unwrap().favorite_selected(),
        Some(true)
    );
    let retry = focused(&mut ui, &mut menu).unwrap();
    assert_eq!(menu.apply(retry).unwrap().path, root.join("Blue.gb"));
    menu.played();
    settle(&mut menu);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Browse(1)));
    menu.apply(Message::Back);
    // Recently Played precedes the system; Favorites follows it.
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Browse(1)));
}

#[test]
fn retry_recovers_an_invalid_library_and_browse_only_details_restore_the_row() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms");
    fs::write(&root, []).unwrap();
    let mut menu = library(temp.path(), false);
    let mut ui = crate::ui::new();
    settle(&mut menu);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Retry));
    fs::remove_file(&root).unwrap();
    fs::create_dir_all(root.join("gb")).unwrap();
    fs::write(root.join("gb/Amber.gb"), []).unwrap();
    fs::write(root.join("gb/Blue.gb"), []).unwrap();
    // A blocked local store must not prevent browsing.
    fs::write(temp.path().join(".retroflux"), []).unwrap();
    menu.apply(Message::Retry);
    settle(&mut menu);
    assert!(matches!(
        menu.browser.as_ref().unwrap().notice(),
        Some(retroflux_browser::Notice::HistoryUnavailable)
    ));
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Browse(0)));
    assert!(menu.apply(Message::Browse(usize::MAX)).is_none());
    menu.apply(Message::Browse(0));
    assert_eq!(focused(&mut ui, &mut menu), None);
    settle(&mut menu);
    assert!(!menu.playable());
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Browse(0)));
    // Clicking a different game should move the cursor even in browse-only mode.
    assert!(menu.apply(Message::Browse(1)).is_none());
    assert_eq!(focused(&mut ui, &mut menu), None);
    assert_eq!(
        menu.browser.as_ref().unwrap().details().unwrap().name,
        "Blue"
    );
    menu.apply(Message::Back);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Browse(1)));
    assert_eq!(menu.browser.as_ref().unwrap().depth(), 1);
    menu.apply(Message::Back);
    assert_eq!(menu.browser.as_ref().unwrap().depth(), 0);
}

#[test]
fn cancel_search_returns_through_each_action_without_applying_the_query() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms/gb");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("Amber.gb"), []).unwrap();
    let mut menu = library(temp.path(), true);
    let mut ui = crate::ui::new();
    settle(&mut menu);
    menu.apply(Message::Browse(0));
    settle(&mut menu);
    menu.apply(Message::Actions);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Details));
    menu.apply(Message::Organize);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Arrange(0)));
    menu.apply(Message::Arrange(1));
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Arrange(3)));
    menu.apply(Message::Arrange(4));
    for expected in [Message::Arrange(1), Message::Organize, Message::Browse(0)] {
        menu.apply(Message::Back);
        assert_eq!(focused(&mut ui, &mut menu), Some(expected));
    }
    assert!(menu.playable());
}
