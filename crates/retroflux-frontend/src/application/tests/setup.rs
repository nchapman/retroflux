//! Drive setup exactly as a host does: buttons in, requests out, answers back.
use super::*;
use crate::Installation;
use crate::emulators::InstalledCores;
use std::fs;
use std::path::{Path, PathBuf};

type App = Application<GameScreen<Recorder>>;

/// Facts from two kinds of host. Android needs permission first; both must
/// otherwise reach the same library in the same way.
struct Host {
    dir: tempfile::TempDir,
    access: bool,
    package: bool,
    choosing: bool,
}

impl Host {
    fn new(android: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cores = dir.path().join("cores");
        fs::create_dir(&cores).unwrap();
        let name = if android {
            "libretroflux_gb_libretro.so".into()
        } else {
            format!("retroflux_gb_libretro{}", std::env::consts::DLL_SUFFIX)
        };
        fs::write(cores.join(name), []).unwrap();
        Self {
            dir,
            access: !android,
            package: android,
            choosing: false,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(name)
    }

    fn start(&self) -> App {
        let cores = self.path("cores");
        Application::installed(
            if self.package {
                Platform::Android
            } else {
                Platform::Desktop
            },
            Installation {
                data: self.path("data"),
                cores: if self.package {
                    InstalledCores::Package(cores)
                } else {
                    InstalledCores::Bundled(cores)
                },
                home: self.path("Retroflux"),
                storage_access: self.access,
                choosing: self.choosing,
                shows_folders: !self.package,
                describe: |folder| folder.display().to_string(),
            },
        )
    }

    fn games(&self, name: &str) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(path.join("gb")).unwrap();
        fs::write(path.join("gb/Game.gb"), []).unwrap();
        // Our other folders are what tell a library from a drive with ROMs.
        if name.to_ascii_lowercase().ends_with("/roms") {
            fs::create_dir_all(path.with_file_name("Saves")).unwrap();
        }
        path
    }
}

fn selected(app: &mut App, size: (u32, u32)) -> Message {
    app.draw(&mut Surface::default(), size, || {}).unwrap();
    *app.frame.as_ref().unwrap().confirm().unwrap()
}

/// Press the row with this action, wherever it is in the list.
fn choose(app: &mut App, action: crate::setup::Action) -> Option<Request> {
    for _ in 0..8 {
        if selected(app, (640, 480)) == Message::Setup(action) {
            return app.input(Event::Button(Button::A, false));
        }
        app.input(Event::Button(Button::Down, false));
    }
    panic!("{action:?} is not offered");
}

use crate::setup::Action;

const EXISTING: Action = Action::Choose { new: false };
const NEW: Action = Action::Choose { new: true };

fn pick(app: &mut App, folder: &Path) {
    pick_with(app, EXISTING, folder);
}

fn pick_new(app: &mut App, folder: &Path) {
    choose(app, Action::New);
    pick_with(app, NEW, folder);
}

fn pick_with(app: &mut App, action: Action, folder: &Path) {
    let request = choose(app, action);
    let request = if matches!(request, Some(Request::ChooseFolder)) {
        request
    } else {
        assert!(request.is_none(), "explain before asking for permission");
        let request = choose(app, Action::Allow);
        assert!(matches!(request, Some(Request::StorageAccess)));
        app.input(Event::StorageAccess(true))
    };
    assert!(matches!(request, Some(Request::ChooseFolder)));
    assert!(app.input(Event::Folder(Ok(Some(folder.into())))).is_none());
}

fn first_game(app: &mut App) -> Launch {
    settle(app);
    app.draw(&mut Surface::default(), (640, 480), || {})
        .unwrap();
    if !app.playable() {
        open_first_system(app);
    }
    press_play(app, Button::A)
}

#[test]
fn every_host_reaches_the_same_library_and_remembers_it() {
    for android in [false, true] {
        let mut host = Host::new(android);
        let folder = host.path("Emulation");
        host.games("Emulation/roms");
        let mut app = host.start();
        assert!(!app.can_go_back(), "Back leaves the app on first launch");
        assert!(!app.playable());
        pick(&mut app, &folder);
        let game = first_game(&mut app).game;
        assert_eq!(game.path, folder.join("roms/gb/Game.gb"));
        let saves = app.resolver().unwrap().resolve(&game).unwrap();
        assert_eq!(saves.saves(), folder.join("Saves"));
        // The next launch opens it directly, without another question.
        app.shutdown(Ok(())).unwrap();
        host.access = true;
        let mut app = host.start();
        assert_eq!(first_game(&mut app).game.path, game.path);
    }
}

#[test]
fn a_folder_made_in_the_picker_is_filled_in_and_waits_for_games() {
    for android in [false, true] {
        let host = Host::new(android);
        let folder = host.path("Card/Retroflux");
        fs::create_dir_all(&folder).unwrap();
        let mut app = host.start();
        pick_new(&mut app, &folder);
        for name in ["ROMs/gb", "BIOS", "Saves", "States"] {
            assert!(folder.join(name).is_dir(), "{name}");
        }
        assert!(app.setup_visible(), "say where games go");
        fs::write(folder.join("ROMs/gb/Game.gb"), []).unwrap();
        choose(&mut app, Action::Retry);
        assert_eq!(
            first_game(&mut app).game.path,
            folder.join("ROMs/gb/Game.gb")
        );
    }
}

#[test]
fn a_new_folder_can_be_shown_before_opening_the_library() {
    let host = Host::new(false);
    let folder = host.path("Retroflux");
    fs::create_dir(&folder).unwrap();
    let mut app = host.start();
    pick_new(&mut app, &folder);
    let Some(Request::ShowFolder(shown)) = choose(&mut app, Action::Show) else {
        panic!("the folder wasn't shown");
    };
    assert_eq!(shown, folder);
    app.input(Event::Back);
    assert!(!app.setup_visible() && app.resolver().is_some());
}

#[test]
fn a_folder_with_other_files_gets_a_retroflux_folder_after_asking() {
    let host = Host::new(false);
    let documents = host.path("Documents");
    fs::create_dir_all(documents.join("ROMs/gb")).unwrap();
    let mut app = host.start();
    pick_new(&mut app, &documents);
    assert!(!documents.join("Retroflux").exists());
    choose(&mut app, Action::Create);
    assert!(documents.join("Retroflux/ROMs/gb").is_dir());
    assert_eq!(fs::read_dir(&documents).unwrap().count(), 2);
}

#[test]
fn an_empty_folder_chosen_as_an_existing_one_is_not_filled_in_silently() {
    let host = Host::new(false);
    let empty = host.path("Empty");
    fs::create_dir(&empty).unwrap();
    let mut app = host.start();
    pick(&mut app, &empty);
    assert_eq!(fs::read_dir(&empty).unwrap().count(), 0);
    choose(&mut app, Action::Create);
    assert!(empty.join("ROMs/gb").is_dir());
}

#[test]
fn a_games_folder_is_explained_and_left_alone() {
    let host = Host::new(false);
    let games = host.games("Games");
    let mut app = host.start();
    pick(&mut app, &games);
    assert!(app.setup_visible() && app.resolver().is_none());
    assert_eq!(fs::read_dir(&games).unwrap().count(), 1);
    assert!(!host.path("data/library.toml").exists());
}

#[test]
fn a_rejected_folder_withdraws_the_one_waiting_for_confirmation() {
    for answer in ["missing", "error"] {
        let host = Host::new(false);
        let documents = host.path("Documents");
        fs::create_dir_all(documents.join("Letters")).unwrap();
        let mut app = host.start();
        pick_new(&mut app, &documents);
        choose(&mut app, NEW);
        app.input(Event::Folder(match answer {
            "missing" => Ok(Some(host.path("missing"))),
            _ => Err("That folder isn't on this device.".into()),
        }));
        app.draw(&mut Surface::default(), (640, 480), || {})
            .unwrap();
        assert_eq!(
            app.frame.as_ref().unwrap().confirm(),
            Some(&Message::Setup(NEW)),
            "{answer}"
        );
        assert!(!documents.join("Retroflux").exists(), "{answer}");
    }
}

#[test]
fn allowing_access_continues_with_the_confirmed_folder() {
    let host = Host::new(true);
    let documents = host.path("Documents");
    fs::create_dir_all(documents.join("Letters")).unwrap();
    let mut app = host.start();
    pick_new(&mut app, &documents);
    app.input(Event::StorageAccess(false));
    choose(&mut app, Action::Create);
    choose(&mut app, Action::Allow);
    app.input(Event::StorageAccess(true));
    assert!(documents.join("Retroflux/ROMs/gb").is_dir());
}

#[test]
fn a_reinstalled_app_finds_its_folder_in_any_letter_case() {
    let host = Host::new(false);
    host.games("Retroflux/roms");
    let mut app = host.start();
    choose(&mut app, Action::Found);
    assert_eq!(
        first_game(&mut app).game.path,
        host.path("Retroflux/roms/gb/Game.gb")
    );
}

#[test]
fn a_reinstalled_app_finds_its_folder() {
    let host = Host::new(false);
    host.games("Retroflux/ROMs");
    let mut app = host.start();
    choose(&mut app, Action::Found);
    assert_eq!(
        first_game(&mut app).game.path,
        host.path("Retroflux/ROMs/gb/Game.gb")
    );
}

#[test]
fn cancelling_or_failing_keeps_the_current_library() {
    let host = Host::new(false);
    let first = host.path("First");
    host.games("First/ROMs");
    let mut app = host.start();
    pick(&mut app, &first);
    let saved = fs::read(host.path("data/library.toml")).unwrap();
    for answer in [
        Ok(None),
        Err("Choose a folder on this device.".to_owned()),
        Ok(Some(host.path("missing"))),
    ] {
        app.setup.as_mut().unwrap().show();
        assert!(matches!(
            choose(&mut app, EXISTING),
            Some(Request::ChooseFolder)
        ));
        app.input(Event::Folder(answer));
        assert!(app.setup_visible());
        assert!(app.can_go_back());
        app.input(Event::Back);
        assert!(!app.setup_visible());
        assert_eq!(
            first_game(&mut app).game.path,
            first.join("ROMs/gb/Game.gb")
        );
    }
    assert_eq!(fs::read(host.path("data/library.toml")).unwrap(), saved);
}

#[test]
fn a_late_or_unrequested_folder_changes_nothing() {
    let host = Host::new(false);
    let games = host.path("Games");
    host.games("Games/ROMs");
    let mut app = host.start();
    app.input(Event::Folder(Ok(Some(games.clone()))));
    choose(&mut app, EXISTING);
    app.input(Event::Back);
    app.input(Event::Folder(Ok(Some(games))));
    assert!(app.resolver().is_none());
    assert!(!host.path("data/library.toml").exists());
}

#[test]
fn denied_access_can_be_retried() {
    let host = Host::new(true);
    let mut app = host.start();
    assert!(choose(&mut app, EXISTING).is_none());
    choose(&mut app, Action::Allow);
    assert!(app.input(Event::StorageAccess(false)).is_none());
    assert!(matches!(
        choose(&mut app, Action::Allow),
        Some(Request::StorageAccess)
    ));
    app.input(Event::Back);
    app.input(Event::Back);
    assert!(!app.can_go_back());
}

#[test]
fn losing_access_asks_again_instead_of_showing_an_empty_library() {
    let mut host = Host::new(true);
    let folder = host.path("Mine");
    host.games("Mine/ROMs");
    pick(&mut host.start(), &folder);
    // Android still lists the folders, only without the games in them.
    let mut app = host.start();
    assert!(app.setup_visible());
    assert!(matches!(
        choose(&mut app, Action::Allow),
        Some(Request::StorageAccess)
    ));
    assert!(app.input(Event::StorageAccess(true)).is_none());
    assert_eq!(
        first_game(&mut app).game.path,
        folder.join("ROMs/gb/Game.gb")
    );
    host.access = true;
    assert!(!host.start().setup_visible());
}

#[test]
fn a_folder_picked_while_the_app_was_ended_is_still_used() {
    let mut host = Host::new(true);
    host.access = true;
    host.games("First/ROMs");
    host.games("Second/ROMs");
    for name in ["First", "Second"] {
        host.choosing = true;
        let mut app = host.start();
        assert!(app.setup_visible());
        app.input(Event::StorageAccess(true));
        app.input(Event::Folder(Ok(Some(host.path(name)))));
        assert_eq!(
            first_game(&mut app).game.path,
            host.path(name).join("ROMs/gb/Game.gb")
        );
    }
}

#[test]
fn a_missing_card_can_be_reconnected_without_choosing_again() {
    let host = Host::new(false);
    let card = host.path("Card");
    host.games("Card/ROMs");
    let mut app = host.start();
    pick(&mut app, &card);
    fs::rename(&card, host.path("Away")).unwrap();
    let mut app = host.start();
    assert!(app.setup_visible());
    choose(&mut app, Action::Retry);
    assert!(app.setup_visible());
    assert!(!card.exists(), "never create a library at an empty mount");
    fs::rename(host.path("Away"), &card).unwrap();
    choose(&mut app, Action::Retry);
    assert_eq!(first_game(&mut app).game.path, card.join("ROMs/gb/Game.gb"));
}

#[test]
fn settings_offer_the_folder_only_when_the_player_chose_it() {
    let host = Host::new(false);
    host.games("Mine/ROMs");
    let mut app = host.start();
    app.enable_library_metadata();
    pick(&mut app, &host.path("Mine"));
    settle(&mut app);
    for _ in 0..2 {
        app.input(Event::Button(Button::Start, false));
        app.input(Event::Button(Button::L, false));
        app.draw(&mut Surface::default(), (640, 480), || {})
            .unwrap();
        assert_eq!(
            app.frame.as_ref().unwrap().confirm(),
            Some(&Message::LibraryFolder)
        );
        // A folder has no next value, and Back returns to the same row.
        app.input(Event::Button(Button::Right, false));
        app.input(Event::Button(Button::A, false));
        assert!(app.setup_visible());
        app.update();
        assert_eq!(
            app.menu.last_metadata,
            Some((MetadataScope::Library, false, vec![]))
        );
        app.input(Event::Back);
        assert!(!app.setup_visible() && app.can_go_back());
        app.input(Event::Back);
        app.update();
        assert_eq!(
            app.menu.last_metadata,
            Some((MetadataScope::Library, true, vec![]))
        );
    }
    let temp = tempfile::tempdir().unwrap();
    let mut app = library_app(temp.path());
    app.input(Event::Button(Button::Start, false));
    for _ in 0..3 {
        app.input(Event::Button(Button::R, false));
        app.draw(&mut Surface::default(), (640, 480), || {})
            .unwrap();
        assert_ne!(
            app.frame.as_ref().unwrap().confirm(),
            Some(&Message::LibraryFolder)
        );
    }
}

/// Every page keeps its explanation and all of its rows on small screens.
#[test]
fn setup_pages_fit_supported_screens() {
    for size in [(640, 480), (1280, 720), (1080, 2400), (720, 720)] {
        let host = Host::new(true);
        fs::create_dir_all(host.path("Documents/Letters")).unwrap();
        let mut app = host.start();
        let check = |app: &mut App| {
            app.draw(&mut Surface::default(), size, || {}).unwrap();
            assert!(app.frame.as_ref().unwrap().confirm().is_some(), "{size:?}");
        };
        check(&mut app);
        choose(&mut app, Action::New);
        for action in [NEW, Action::Allow] {
            check(&mut app);
            choose(&mut app, action);
        }
        check(&mut app);
        app.input(Event::StorageAccess(true));
        check(&mut app);
        app.input(Event::Folder(Ok(Some(host.path("Documents")))));
        check(&mut app);
        choose(&mut app, Action::Create);
        check(&mut app);
    }
}

#[test]
fn cancelling_a_picker_resets_selection_but_unrelated_answers_do_not() {
    let host = Host::new(true);
    let mut app = host.start();
    choose(&mut app, EXISTING);
    choose(&mut app, Action::Allow);
    app.input(Event::Back);
    assert!(app.input(Event::StorageAccess(true)).is_none());
    app.input(Event::Back);
    // The late grant updates the host fact but cannot resume the old action.
    assert!(matches!(
        choose(&mut app, EXISTING),
        Some(Request::ChooseFolder)
    ));
    app.input(Event::StorageAccess(true));
    assert_eq!(selected(&mut app, (640, 480)), Message::Back);
    app.input(Event::Folder(Ok(None)));
    assert_eq!(selected(&mut app, (640, 480)), Message::Setup(Action::New));
    app.input(Event::Button(Button::Down, false));
    app.input(Event::Folder(Err("Late".into())));
    assert_eq!(selected(&mut app, (640, 480)), Message::Setup(EXISTING));
}

#[test]
fn storage_changes_refresh_welcome_rows_without_restarting_selection() {
    let host = Host::new(false);
    let mut app = host.start();
    assert_eq!(selected(&mut app, (640, 480)), Message::Setup(Action::New));
    app.input(Event::Button(Button::Down, false));
    host.games("Retroflux/ROMs");
    app.input(Event::StorageAccess(true));
    assert_eq!(app.menu.damage(), Damage::Targets);
    assert_eq!(selected(&mut app, (720, 720)), Message::Setup(EXISTING));
    app.input(Event::Button(Button::Up, false));
    assert_eq!(
        selected(&mut app, (720, 720)),
        Message::Setup(Action::Found)
    );
    fs::rename(host.path("Retroflux"), host.path("Away")).unwrap();
    assert_eq!(
        selected(&mut app, (640, 480)),
        Message::Setup(Action::Found),
        "layout reads the last observation"
    );
    app.set_menu_active(false);
    assert!(app.set_menu_active(true));
    assert_eq!(selected(&mut app, (640, 480)), Message::Setup(Action::New));
    app.input(Event::Back);
    assert_eq!(app.menu.damage(), Damage::None);
}

#[test]
fn confirming_an_old_welcome_choice_does_not_recreate_a_missing_library() {
    let host = Host::new(false);
    host.games("Retroflux/ROMs");
    let mut app = host.start();
    assert_eq!(
        selected(&mut app, (640, 480)),
        Message::Setup(Action::Found)
    );
    fs::rename(host.path("Retroflux"), host.path("Away")).unwrap();
    app.input(Event::Button(Button::A, false));
    assert!(!host.path("Retroflux").exists());
    assert_eq!(selected(&mut app, (640, 480)), Message::Setup(Action::New));
}

#[test]
fn failed_home_probe_keeps_the_last_confirmed_welcome_choice() {
    let host = Host::new(false);
    host.games("Retroflux/ROMs");
    let mut app = host.start();
    let size = (640, 480);
    assert_eq!(selected(&mut app, size), Message::Setup(Action::Found));

    let home = host.path("Retroflux");
    fs::rename(&home, host.path("Away")).unwrap();
    fs::write(&home, []).unwrap();
    assert!(crate::environment::location::has_roms(&home).is_err());
    app.input(Event::StorageAccess(true));
    assert_eq!(app.menu.damage(), Damage::None);
    assert_eq!(selected(&mut app, size), Message::Setup(Action::Found));

    fs::remove_file(&home).unwrap();
    app.input(Event::StorageAccess(true));
    assert_eq!(selected(&mut app, size), Message::Setup(Action::New));
}

#[test]
fn ignored_host_answers_keep_the_library_press_and_viewport() {
    for android in [false, true] {
        let host = Host::new(android);
        host.games("Mine/ROMs");
        let mut app = host.start();
        pick(&mut app, &host.path("Mine"));
        settle(&mut app);
        app.enable_library_metadata();
        selected(&mut app, (640, 480));
        if !app.playable() {
            open_first_system(&mut app);
        }
        let target = selected(&mut app, (640, 480));
        assert!(!app.menu.last_metadata.take().unwrap().2.is_empty());
        let y = (0..480)
            .find(|&y| app.frame.as_ref().unwrap().hit_test(320., y as f32) == Some(&target))
            .unwrap() as f32;
        let tap = |down| Event::Pointer { down, x: 320., y };
        app.input(tap(true));
        assert!(app.press.is_some());
        for event in [Event::Folder(Ok(None)), Event::StorageAccess(true)] {
            assert!(app.input(event).is_none());
            assert_eq!(app.menu.last_metadata.take(), None);
        }
        assert!(matches!(app.input(tap(false)), Some(Request::Launch(_))));
    }
}

#[test]
fn only_a_matching_answer_invalidates_the_waiting_page() {
    let host = Host::new(false);
    let mut app = host.start();
    choose(&mut app, EXISTING);
    assert_eq!(selected(&mut app, (640, 480)), Message::Back);
    app.input(Event::StorageAccess(true));
    assert_eq!(app.menu.damage(), Damage::None);
    app.input(Event::Folder(Ok(None)));
    assert_eq!(app.menu.damage(), Damage::Targets);
    app.input(Event::Button(Button::A, false));
    assert_eq!(selected(&mut app, (640, 480)), Message::Setup(NEW));
}
