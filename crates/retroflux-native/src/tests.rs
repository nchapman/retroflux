//! Exercise the event-driven host boundary, not just the worker's command queue.
use super::*;
use retroflux_frontend::settings::{Edit, Field};
use retroflux_frontend::{Command, Platform};
use retroflux_input::Button;
use std::sync::mpsc;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(5);

fn launch(path: &Path) -> Launch {
    Launch {
        game: retroflux_library::Game {
            name: "Test".into(),
            path: path.into(),
            emulator: None,
            system_alias: None,
        },
        platform: Platform::TrimuiBrick,
        fresh: false,
    }
}

fn buttons(held: &[Button]) -> Pad {
    let mut pad = Pad::default();
    for &button in held {
        pad.buttons[button as usize] = true;
    }
    pad
}

#[test]
fn launcher_distinguishes_unsupported_extensions_from_worker_load_errors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(Game::start(launch(&root.join("bad.so")), root, || {}).is_err());

    let invalid = root.join("empty.PULSE");
    std::fs::write(&invalid, []).unwrap();
    let (wake, wakes) = mpsc::channel();
    let game = Game::start(launch(&invalid), root, move || wake.send(()).unwrap()).unwrap();
    wakes.recv_timeout(TIMEOUT).unwrap();
    assert!(game.finished());
    assert!(
        game.finish()
            .unwrap_err()
            .contains("Invalid Pulse cartridge size")
    );
}

#[test]
fn menu_binding_from_worker_survives_focus_changes_and_quit() {
    use Button::*;
    let dir = tempfile::tempdir().unwrap();
    let rom = dir.path().join("Test.pulse");
    std::fs::write(&rom, [3]).unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut game = Game::start(launch(&rom), dir.path(), move || wake.send(()).unwrap()).unwrap();
    let chord = buttons(&[Start, Select]);
    game.pad(Pad::default());
    assert!(!game.pad(chord));
    game.pad(Pad::default());
    let control = &mut game.screen().unwrap().control;
    control.command(Command::Edit(Edit::Set(Field::Menu, "true".into())));
    wakes.recv_timeout(TIMEOUT).unwrap();
    let settings = control.status().unwrap().settings.unwrap();
    assert!(settings.front.shortcuts.start_select);

    // Pausing before the first resume must not open the audio device on focus.
    assert!(game.pad(chord));
    assert!(game.screen().unwrap().menu_open());
    assert!(!game.pad(chord));
    game.set_active(true);
    assert!(!game.running());
    game.pad(Pad::default());
    assert!(game.pad(buttons(&[Down])));
    assert!(game.repeat_deadline().is_some());
    game.set_active(false);
    game.pad(Pad::default());
    assert!(game.pad(buttons(&[B])));
    assert!(!game.screen().unwrap().menu_open());
    assert!(game.repeat_deadline().is_none());
    assert!(!game.running());

    game.screen().unwrap().control.command(Command::Quit);
    game.set_active(true);
    assert!(!game.running());
    game.finish().unwrap();
}
