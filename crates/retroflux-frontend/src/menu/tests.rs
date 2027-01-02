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
fn default_menu_switch_drains_activity_and_retires_queued_surveys() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("roms/gb");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("Mint.gb"), []).unwrap();
    let mut menu = library(home.path(), true);
    assert!(!home.path().join(".retroflux").exists());
    settle(&mut menu);
    menu.apply(Message::Browse(1));
    settle(&mut menu);
    let browser = menu.browser.as_mut().unwrap();
    assert!(matches!(
        browser.listing(),
        retroflux_browser::Listing::Window(_)
    ));
    let stale = browser.survey().unwrap();
    browser.toggle_favorite();
    menu.reopen("Library".into(), || library(home.path(), true));
    settle(&mut menu);
    let browser = menu.browser.as_ref().unwrap();
    assert_eq!(browser.favorite_selected(), Some(true));
    assert!(stale.run(&[], true).is_err());
    menu.shutdown().unwrap();
    let xml = fs::read_to_string(home.path().join("ES-DE/gamelists/gb/gamelist.xml")).unwrap();
    assert!(xml.contains("<favorite>true</favorite>"));
}

#[test]
fn clean_selection_is_instant_for_taps_and_repeats() {
    let mut menu = Menu::default();
    let mut ui = crate::ui::new();
    menu.apply(Message::Open(0));
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Demo(0)));
    for (direction, repeat, index) in [(Navigation::Down, false, 1), (Navigation::Up, true, 0)] {
        assert!(menu.navigate(Movement::List(direction), repeat));
        assert_eq!(focused(&mut ui, &mut menu), Some(Message::Demo(index)));
        assert_eq!(menu.deadline(), menu.clock);
        menu.clock = None;
        assert_eq!(menu.poll_updates(), Damage::None);
    }
    assert!(!menu.navigate(Movement::List(Navigation::Up), true));
    assert!(menu.navigate(Movement::List(Navigation::Up), false));
}

#[test]
fn replacing_a_source_does_not_leave_the_previous_charging_mark_for_a_minute() {
    let mut menu = Menu::default();
    menu.set_device_info(DeviceInfo {
        model: "Handheld".into(),
        firmware: "OS".into(),
        library_renderer: "Vulkan",
    });
    let sample = |charging| {
        Some(Battery {
            percent: 72,
            charging,
        })
    };
    menu.set_battery_reader(move || sample(true));
    let end = Instant::now() + Duration::from_secs(2);
    while menu.power.battery.is_none() {
        menu.update();
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    menu.set_battery_reader(move || sample(false));
    assert_ne!(menu.power.battery, sample(true));
    while menu.power.battery != sample(false) {
        menu.update();
        assert!(Instant::now() < end);
        thread::yield_now();
    }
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
            assert_eq!(updates, Damage::Paint);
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
fn cursor_save_settles_before_idle_and_suspension_flushes_it() {
    let temp = tempfile::tempdir().unwrap();
    for system in ["gb", "gba"] {
        let root = temp.path().join("roms").join(system);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(format!("First.{system}")), []).unwrap();
    }
    let mut menu = library(temp.path(), true);
    settle(&mut menu);
    assert!(menu.browser.as_mut().unwrap().select(1));
    assert!(menu.deadline().is_some());
    assert!(!menu.loading());
    assert!(menu.set_active(false));
    settle(&mut menu);
    // Read the on-disk cursor before shutdown can force a second flush.
    // Don't start a second writer for the same catalog.
    let mut reopened = Browser::new(
        temp.path().join("roms"),
        temp.path().into(),
        EXTENSIONS,
        Default::default(),
    );
    while reopened.loading() {
        reopened.update();
        thread::yield_now();
    }
    assert_eq!(reopened.index(), 1);
}

#[test]
fn ui_size_is_scoped_to_the_storage_directory_for_the_same_library() {
    let roms = tempfile::tempdir().unwrap();
    let private = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let open = |storage: &std::path::Path| {
        let library = Library {
            root: roms.path().to_owned(),
            options: retroflux_library::ListingOptions {
                data_dir: Some(other.path().join("ES-DE")),
            },
        };
        let mut menu = Menu::with_storage(library, storage.to_owned(), false, EXTENSIONS);
        settle(&mut menu);
        menu
    };
    let mut menu = open(private.path());
    menu.apply(Message::Zoom(115));
    settle(&mut menu);
    menu.shutdown().unwrap();
    assert_eq!(open(private.path()).percent(), 115);
    assert_eq!(open(other.path()).percent(), 100);
}

#[test]
fn clean_opens_a_system_grid_and_returns_to_the_selected_system() {
    let temp = tempfile::tempdir().unwrap();
    for system in ["gb", "gba"] {
        let root = temp.path().join("roms").join(system);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(format!("First.{system}")), []).unwrap();
    }
    let mut menu = library(temp.path(), true);
    let mut ui = crate::ui::new();
    settle(&mut menu);
    assert!(!menu.playable());
    assert!(!menu.can_go_back());
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Browse(0)));
    settle(&mut menu);
    let browser = menu.browser.as_ref().unwrap();
    assert_eq!(browser.root_game_count(0), Some(1));
    assert_eq!(browser.root_game_count(1), Some(1));
    assert_eq!(browser.root_game_count(2), Some(2));
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    let open = focused(&mut ui, &mut menu).unwrap();
    assert_eq!(open, Message::Browse(1));
    assert!(menu.apply(open).is_none());
    settle(&mut menu);
    assert!(menu.playable() && menu.can_go_back());
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Browse(0)));
    assert!(!menu.navigate(Movement::PreviousGroup, false));
    assert_eq!(menu.apply(Message::Browse(0)).unwrap().system.id, "gba");
    menu.apply(Message::Back);
    settle(&mut menu);
    assert!(!menu.playable() && !menu.can_go_back());
    assert_eq!(focused(&mut ui, &mut menu), Some(open));
    menu.shutdown().unwrap();

    let mut menu = library(temp.path(), true);
    settle(&mut menu);
    assert!(!menu.playable());
    assert_eq!(focused(&mut ui, &mut menu), Some(open));
}

#[test]
fn hidden_clean_previews_stop_requesting_artwork_until_visible_again() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms/gb");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("Mint.gb"), []).unwrap();
    let mut menu = library(temp.path(), true);
    let mut ui = crate::ui::new();
    settle(&mut menu);
    menu.apply(Message::Browse(0));
    // The listing transition starts the cover before the first layout.
    // Don't drain its completion while waiting for the game.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !menu.playable() {
        assert!(Instant::now() < deadline);
        menu.update();
        thread::yield_now();
    }
    let loading = |menu: &Menu| menu.browser.as_ref().unwrap().artwork_pending();
    assert!(loading(&menu));

    focused(&mut ui, &mut menu);
    assert!(loading(&menu));
    menu.apply(Message::Settings);
    focused(&mut ui, &mut menu);
    assert!(!loading(&menu));
    menu.apply(Message::Back);
    focused(&mut ui, &mut menu);
    assert!(loading(&menu));
    menu.set_active(false);
    focused(&mut ui, &mut menu);
    assert!(!loading(&menu));
    assert!(menu.set_active(true));
    focused(&mut ui, &mut menu);
    assert!(loading(&menu));
    assert!(menu.apply(Message::Browse(0)).is_some());
    assert!(!loading(&menu));
    // A launch transition may still paint the library, but must not start
    // work until the standalone embedder presents it again.
    menu.layout_current(&mut ui, Viewport::new(640, 480, 480., 1.).unwrap());
    assert!(!loading(&menu));
    focused(&mut ui, &mut menu);
    assert!(loading(&menu));
}

#[test]
fn demo_drills_into_games_and_remembers_each_systems_selection() {
    let mut ui = crate::ui::new();
    let mut menu = Menu::new(None, false);
    menu.apply(Message::Actions);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Open(0)));
    menu.apply(Message::Open(0));
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Demo(0)));
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    menu.apply(Message::Actions);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Details));
    menu.apply(Message::ToggleFavorite);
    menu.apply(Message::Back);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Open(0)));
    menu.apply(Message::Open(1));
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Demo(0)));
    menu.apply(Message::Back);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Open(1)));
    menu.apply(Message::Open(0));
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Demo(1)));
    menu.apply(Message::Demo(1));
    assert_eq!(menu.demo_details.as_ref().unwrap().name, demo_name(1));
    menu.apply(Message::Back);
    assert!(menu.can_go_back());
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Demo(1)));
    menu.apply(Message::Back);
    assert!(!menu.can_go_back());
}

#[cfg(feature = "playback")]
#[test]
fn sleeping_during_play_consumes_the_hidden_launch_history_result() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms/gb");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("Blue.gb"), []).unwrap();
    let mut menu = library(temp.path(), true);
    settle(&mut menu);
    menu.apply(Message::Browse(0));
    settle(&mut menu);
    assert!(menu.apply(Message::Browse(0)).is_some());
    menu.played();
    assert!(menu.loading());
    let deadline = Instant::now() + Duration::from_secs(2);
    while menu.sleep_busy(true) {
        assert!(
            Instant::now() < deadline,
            "unpolled play history blocks sleep"
        );
        thread::yield_now();
    }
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
    assert!(
        menu.deadline().is_some(),
        "queued launch discovery needs a poll"
    );
    assert_eq!(focused(&mut ui, &mut menu), None);
    settle(&mut menu);
    menu.apply(Message::Browse(0));
    settle(&mut menu);
    assert!(menu.playable());
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Browse(0)));
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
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
    assert!(!menu.can_go_back());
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
    menu.apply(Message::Browse(0));
    settle(&mut menu);
    assert!(menu.apply(Message::Browse(usize::MAX)).is_none());
    menu.apply(Message::Browse(0));
    assert_eq!(focused(&mut ui, &mut menu), None);
    menu.apply(Message::Back);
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
    assert!(!menu.can_go_back());
    assert_eq!(menu.browser.as_ref().unwrap().depth(), 0);
}

#[test]
fn actions_hold_the_displayed_game_across_a_pending_jump() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms/gb");
    fs::create_dir_all(&root).unwrap();
    for i in 0..100 {
        let group = if i < 30 { 'A' } else { 'B' };
        fs::write(root.join(format!("{group}{i:03}.gb")), []).unwrap();
    }
    let mut menu = library(temp.path(), true);
    let mut ui = crate::ui::new();
    settle(&mut menu);
    menu.apply(Message::Browse(0));
    settle(&mut menu);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Browse(0)));
    assert!(menu.navigate(Movement::NextGroup, false));
    menu.apply(Message::Actions);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Details));
    settle(&mut menu);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Details));
    assert_eq!(menu.apply(Message::StartFresh).unwrap().name, "A000");
}

#[test]
fn details_return_to_actions_or_launch_the_highlighted_game() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("roms/gb");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("Trail.gb"), []).unwrap();
    let mut menu = library(temp.path(), true);
    let mut ui = crate::ui::new();
    settle(&mut menu);
    menu.apply(Message::Browse(0));
    settle(&mut menu);
    menu.apply(Message::Actions);
    menu.apply(Message::Details);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::PlayDetails));
    menu.apply(Message::Back);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Details));
    menu.apply(Message::Details);
    assert_eq!(menu.apply(Message::PlayDetails).unwrap().name, "Trail");
    assert!(menu.playable());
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
    menu.apply(Message::AppDefault);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Arrange(1)));
    menu.apply(Message::AppDefault);
    assert_eq!(
        menu.damage(),
        Damage::None,
        "already on Delete with no text"
    );
    menu.apply(Message::Arrange(4));
    for expected in [Message::Arrange(1), Message::Organize, Message::Browse(0)] {
        menu.apply(Message::Back);
        assert_eq!(focused(&mut ui, &mut menu), Some(expected));
    }
    assert!(menu.playable());
}

#[test]
fn replacing_save_consent_retires_the_previous_answer() {
    let temp = tempfile::tempdir().unwrap();
    let (mut menu, _) = emulator_library(temp.path(), true);
    let mut ui = crate::ui::new();
    let game = menu
        .browser
        .as_ref()
        .unwrap()
        .selected_game()
        .unwrap()
        .clone();
    menu.offer_saves(game);
    focused(&mut ui, &mut menu);
    menu.navigate(Movement::List(Navigation::Down), false);
    menu.shader_error("bad shader".into());
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Back));
    assert!(menu.apply(Message::UseSaves).is_none());
}

#[test]
fn opening_the_organizer_seeds_search_before_the_first_draw() {
    let temp = tempfile::tempdir().unwrap();
    let (mut menu, _) = emulator_library(temp.path(), true);
    let search = retroflux_browser::Arrange::Search("A".into());
    menu.browser.as_mut().unwrap().arrange(search.clone());
    settle(&mut menu);
    for message in [
        Message::Actions,
        Message::Organize,
        Message::Arrange(1),
        Message::Arrange(0),
    ] {
        menu.apply(message);
    }
    assert_eq!(menu.browser.as_ref().unwrap().arrangement(), &search);
}

fn emulator_library(base: &Path, play: bool) -> (Menu, crate::emulators::Resolver) {
    let roms = base.join("roms/gb");
    fs::create_dir_all(&roms).unwrap();
    fs::write(roms.join("Amber.gb"), []).unwrap();
    let cores = base.join("Cores");
    fs::create_dir(&cores).unwrap();
    fs::write(
        cores.join(format!("gambatte_libretro{}", std::env::consts::DLL_SUFFIX)),
        [],
    )
    .unwrap();
    let root = crate::environment::Root::open(base).unwrap();
    let resolver = crate::emulators::Resolver::new(&root, base.join("package")).unwrap();
    let mut menu = library(base, play);
    menu.set_resolver(resolver.clone());
    settle(&mut menu);
    menu.apply(Message::Browse(0));
    settle(&mut menu);
    (menu, resolver)
}

#[test]
fn emulator_taps_select_each_scope_and_back_restores_focus() {
    let temp = tempfile::tempdir().unwrap();
    let (mut menu, resolver) = emulator_library(temp.path(), true);
    let game = menu.apply(Message::Browse(0)).unwrap();
    let mut ui = crate::ui::new();
    let view = Viewport::new(320, 240, 480., 1.).unwrap();
    let tap = |menu: &mut Menu, ui: &mut Ui, message| {
        let frame = menu.layout(ui, view);
        let hit = (0..240).find_map(|y| frame.hit_test(160., y as f32).filter(|&&m| m == message));
        assert_eq!(hit, Some(&message));
        assert!(menu.apply(*hit.unwrap()).is_none());
    };
    menu.apply(Message::Actions);
    tap(&mut menu, &mut ui, Message::Emulator);
    assert!(!menu.playable());
    assert!(menu.apply(Message::StartFresh).is_none());
    for system in [true, false] {
        let scope = Message::EmulatorScope(system);
        tap(&mut menu, &mut ui, scope);
        assert_eq!(
            focused(&mut ui, &mut menu),
            Some(Message::EmulatorChoice(0))
        );
        menu.apply(Message::EmulatorChoice(usize::MAX));
        assert_eq!(resolver.choice(&game, system).unwrap(), None);
        tap(&mut menu, &mut ui, Message::EmulatorChoice(1));
        assert_eq!(
            resolver.choice(&game, system).unwrap().as_deref(),
            Some("gambatte")
        );
        assert_eq!(focused(&mut ui, &mut menu), Some(scope));
        menu.apply(scope);
        assert_eq!(
            focused(&mut ui, &mut menu),
            Some(Message::EmulatorChoice(1))
        );
        menu.apply(Message::Back);
        assert_eq!(focused(&mut ui, &mut menu), Some(scope));
        menu.apply(scope);
        tap(&mut menu, &mut ui, Message::EmulatorChoice(0));
        assert_eq!(resolver.choice(&game, system).unwrap(), None);
    }
    for expected in [Message::Emulator, Message::Browse(0)] {
        menu.apply(Message::Back);
        assert_eq!(focused(&mut ui, &mut menu), Some(expected));
    }
}

#[test]
fn emulator_revalidates_cached_choices_and_allows_clearing_a_missing_core() {
    let temp = tempfile::tempdir().unwrap();
    let (mut menu, resolver) = emulator_library(temp.path(), true);
    let game = menu.apply(Message::Browse(0)).unwrap();
    let mut ui = crate::ui::new();
    resolver.choose(&game, true, Some("gambatte")).unwrap();
    menu.apply(Message::Actions);
    menu.apply(Message::Emulator);
    fs::write(
        temp.path().join("Cores/gambatte_libretro.info"),
        "supported_extensions = nes",
    )
    .unwrap();
    focused(&mut ui, &mut menu);
    menu.apply(Message::EmulatorScope(false));
    focused(&mut ui, &mut menu);
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    let stale = focused(&mut ui, &mut menu).unwrap();
    assert_eq!(stale, Message::EmulatorChoice(1));
    menu.apply(stale);
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Back));
    assert_eq!(resolver.choice(&game, false).unwrap(), None);
    menu.apply(Message::Back);
    menu.apply(Message::Actions);
    menu.apply(Message::Actions);
    menu.apply(Message::Emulator);
    menu.apply(Message::EmulatorScope(false));
    assert_eq!(focused(&mut ui, &mut menu), None, "missing core guidance");
    menu.apply(Message::Back);
    menu.apply(Message::EmulatorScope(true));
    assert_eq!(
        focused(&mut ui, &mut menu),
        Some(Message::EmulatorChoice(0))
    );
    menu.apply(Message::EmulatorChoice(0));
    assert_eq!(resolver.choice(&game, true).unwrap(), None);
}

#[test]
fn emulator_actions_cannot_write_from_browse_only() {
    let temp = tempfile::tempdir().unwrap();
    let (mut menu, _) = emulator_library(temp.path(), false);
    menu.apply(Message::Actions);
    menu.apply(Message::Emulator);
    menu.apply(Message::EmulatorScope(true));
    menu.apply(Message::EmulatorChoice(1));
    assert_eq!(
        focused(&mut crate::ui::new(), &mut menu),
        Some(Message::Details)
    );
    assert!(!temp.path().join("Saves").exists());
}

#[test]
fn clean_metadata_matches_the_rows_built_and_skips_offscreen_repaints() {
    let dir = tempfile::tempdir().unwrap();
    let system = dir.path().join("roms/gb");
    fs::create_dir_all(&system).unwrap();
    for n in 0..40 {
        fs::write(system.join(format!("{n:02}.gb")), []).unwrap();
    }
    let mut menu = library(dir.path(), true);
    let mut ui = crate::ui::new();
    settle(&mut menu);
    let open = focused(&mut ui, &mut menu).unwrap();
    menu.apply(open);
    settle(&mut menu);
    for (width, height) in [(640, 480), (480, 960)] {
        let viewport = Viewport::new(width, height, 480., 1.).unwrap();
        let frame = menu.layout(&mut ui, viewport);
        let mut rows: Vec<_> = (0..height)
            .filter_map(|y| match frame.hit_test(width as f32 * 0.25, y as f32) {
                Some(Message::Browse(i)) => Some(*i),
                _ => None,
            })
            .collect();
        rows.dedup();
        assert!(rows.len() > 1 && rows.len() < 40);
        assert_eq!(menu.visible_rows, rows);
        let browser = menu.browser.as_ref().unwrap();
        for (index, expected) in [(1, true), (39, false)] {
            let paths = [system.join(format!("{index:02}.gb"))];
            assert!(!metadata_visible(browser, &[], &paths));
            assert_eq!(metadata_visible(browser, &rows, &paths), expected);
        }
    }
}

#[test]
fn ignored_input_preserves_targets_and_visible_demand() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("roms/gb")).unwrap();
    fs::write(dir.path().join("roms/gb/A.gb"), []).unwrap();
    let mut menu = library(dir.path(), false);
    let mut ui = crate::ui::new();
    settle(&mut menu);
    menu.transition_view(Action::Authorize(MetadataScope::Library));
    for (enter, ignored) in [
        (
            None,
            &[
                Message::Back,
                Message::Actions,
                Message::ToggleFavorite,
                Message::Browse(usize::MAX),
                Message::UseSaves,
                Message::AppDefault,
            ][..],
        ),
        (
            Some(Message::Settings),
            &[
                Message::AppTab(99),
                Message::AppDefault,
                Message::Step(99, true),
            ],
        ),
        (
            Some(Message::Sizes),
            &[Message::Settings, Message::Actions, Message::AppTab(1)],
        ),
    ] {
        if let Some(message) = enter {
            menu.apply(message);
        }
        focused(&mut ui, &mut menu);
        menu.last_metadata.take();
        for &message in ignored {
            assert!(menu.apply(message).is_none());
            assert_eq!(menu.damage(), Damage::None, "{message:?}");
            assert_eq!(menu.last_metadata.take(), None, "{message:?}");
        }
    }
    menu.apply(Message::Zoom(menu.percent()));
    assert_eq!(menu.damage(), Damage::Targets, "confirm still closes Sizes");
}

#[test]
fn resize_and_ignored_actions_keep_the_committed_viewport() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("roms/gb");
    fs::create_dir_all(&root).unwrap();
    for name in ["A.gb", "B.gb", "C.gb", "D.gb"] {
        fs::write(root.join(name), []).unwrap();
    }
    let mut menu = library(dir.path(), false);
    let mut ui = crate::ui::new();
    settle(&mut menu);
    menu.apply(Message::Browse(0));
    settle(&mut menu);
    menu.transition_view(Action::Authorize(MetadataScope::Library));
    focused(&mut ui, &mut menu);
    assert_eq!(menu.last_metadata.take().unwrap().2, [0, 1, 2, 3]);
    menu.transition_view(Action::Geometry);
    assert_eq!(menu.damage(), Damage::Targets, "old coordinates are stale");
    assert_eq!(menu.last_metadata.take(), None, "no transient withdrawal");
    focused(&mut ui, &mut menu);
    menu.apply(Message::PendingRow);
    assert_eq!(menu.last_metadata.take(), None);
    focused(&mut ui, &mut menu);
    assert_eq!(menu.last_metadata.take(), None);
}

#[test]
fn metadata_follows_demand_not_frame_rate() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("roms/gb");
    fs::create_dir_all(&root).unwrap();
    for game in ["Alpha.gb", "Bravo.gb"] {
        fs::write(root.join(game), []).unwrap();
    }
    let mut menu = library(dir.path(), false);
    let mut ui = crate::ui::new();
    menu.transition_view(Action::Authorize(MetadataScope::Library));
    assert!(menu.last_metadata.take().is_some());
    settle(&mut menu);
    assert!(
        menu.last_metadata.take().is_some(),
        "retry after session open"
    );
    menu.apply(Message::Browse(0));
    settle(&mut menu);
    let active = |rows| Some((MetadataScope::Library, true, rows));
    focused(&mut ui, &mut menu);
    assert_eq!(menu.last_metadata.take(), active(vec![0, 1]));
    for _ in 0..3 {
        menu.update();
        focused(&mut ui, &mut menu);
        assert_eq!(menu.last_metadata.take(), None);
    }
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    assert_eq!(
        menu.last_metadata.take(),
        active(vec![]),
        "commit the new focus without the old viewport"
    );
    focused(&mut ui, &mut menu);
    assert_eq!(menu.last_metadata.take(), active(vec![0, 1]));
    menu.apply(Message::Actions);
    assert_eq!(
        menu.last_metadata.take(),
        Some((MetadataScope::Library, false, vec![]))
    );
    menu.update();
    assert_eq!(menu.last_metadata.take(), None);
    menu.apply(Message::Back);
    focused(&mut ui, &mut menu);
    assert_eq!(menu.last_metadata.take(), active(vec![0, 1]));
    menu.transition_view(Action::Authorize(MetadataScope::Nearby));
    assert_eq!(
        menu.last_metadata.take(),
        Some((MetadataScope::Nearby, true, vec![]))
    );
}

#[test]
fn replacing_a_window_at_the_same_offsets_renews_metadata_demand() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("roms/gb");
    fs::create_dir_all(&root).unwrap();
    for i in 0..100 {
        for name in ["Alpha", "Bravo"] {
            fs::write(root.join(format!("{name}{i:02}.gb")), []).unwrap();
        }
    }
    let mut menu = library(dir.path(), false);
    let mut ui = crate::ui::new();
    settle(&mut menu);
    menu.apply(Message::Browse(0));
    settle(&mut menu);
    menu.transition_view(Action::Authorize(MetadataScope::Library));
    for name in ["Alpha", "Bravo"] {
        menu.browser
            .as_mut()
            .unwrap()
            .arrange(retroflux_browser::Arrange::Search(name.into()));
        settle(&mut menu);
        assert_eq!(focused(&mut ui, &mut menu), Some(Message::Browse(0)));
        let listing = menu.browser.as_ref().unwrap().listing();
        assert!(matches!(listing, Listing::Window(_)));
        assert_eq!(
            browser_view::entry_name(listing.get(0).unwrap()),
            format!("{name}00")
        );
        assert_eq!(
            menu.last_metadata.take(),
            Some((MetadataScope::Library, true, menu.visible_rows.clone()))
        );
    }

    // The logical target stays fixed when a placeholder resolves. Refresh
    // demand without cancelling a press on another, already resident row.
    assert!(menu.navigate(Movement::List(Navigation::Last), false));
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::PendingRow));
    let pending = menu.last_metadata.take().unwrap();
    let limit = Instant::now() + Duration::from_secs(5);
    while !menu.game_selected() {
        assert!(Instant::now() < limit);
        assert_ne!(menu.poll_updates(), Damage::Targets);
        thread::yield_now();
    }
    assert_eq!(menu.last_metadata.take(), Some(pending));
    assert_eq!(focused(&mut ui, &mut menu), Some(Message::Browse(99)));
}

#[test]
fn suspension_withdraws_wrapped_rows_during_a_fill() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("roms/gb");
    fs::create_dir_all(&root).unwrap();
    for i in 0..100 {
        fs::write(root.join(format!("Game{i:02}.gb")), []).unwrap();
    }
    let mut menu = library(home.path(), false);
    settle(&mut menu);
    menu.apply(Message::Browse(0));
    settle(&mut menu);
    let wrap = |menu: &mut Menu| {
        menu.visible_rows = vec![99, 0, 1];
        menu.transition_view(Action::LaidOut);
    };
    wrap(&mut menu);
    assert!(menu.loading());
    menu.set_active(false);
    settle(&mut menu);
    assert!(menu.browser.as_ref().unwrap().listing().get(99).is_none());
    menu.set_active(true);
    wrap(&mut menu);
    settle(&mut menu);
    assert!(menu.browser.as_ref().unwrap().listing().get(99).is_some());
}

#[test]
fn standalone_deadline_covers_poll_only_library_work() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("roms")).unwrap();
    let mut menu = library(root.path(), false);
    assert!(menu.loading());
    let start = Instant::now();
    assert_eq!(
        menu.deadline_at(start),
        Some(start + Duration::from_millis(30))
    );
    let due = menu.deadline().expect("opening a library needs a fallback");
    assert!(due >= start && due <= Instant::now() + Duration::from_millis(30));
    settle(&mut menu);
    assert_eq!(menu.deadline(), None);
}

#[test]
fn library_replacement_rebinds_the_current_transport_without_poll_feedback() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("roms")).unwrap();
    let mut menu = library(root.path(), false);
    settle(&mut menu);
    let connect = |menu: &mut Menu| {
        let (tx, rx) = std::sync::mpsc::channel();
        menu.set_waker(std::sync::Arc::new(move || {
            let _ = tx.send(());
        }));
        rx.try_recv().expect("a new listener must get a turn");
        rx
    };
    let old = connect(&mut menu);
    let current = connect(&mut menu);
    for _ in 0..3 {
        menu.update();
        menu.transition_view(Action::Geometry);
    }
    assert!(current.try_recv().is_err());
    menu.reopen("Replacement".into(), || library(root.path(), false));
    current
        .try_recv()
        .expect("replacement must post to the current owner");
    assert!(old.try_recv().is_err());
    settle(&mut menu);
}
