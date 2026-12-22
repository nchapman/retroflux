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
        game: retroflux_library::Game::new(
            path.into(),
            retroflux_library::System::new(
                path.parent().unwrap().into(),
                path.with_file_name("ES-DE"),
            )
            .into(),
        ),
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
    assert!(
        Game::start_with_audio(
            launch(&root.join("bad.so")),
            root,
            || {},
            |_, _| panic!("unexpected audio open")
        )
        .is_err()
    );

    let invalid = root.join("empty.PULSE");
    std::fs::write(&invalid, []).unwrap();
    let (wake, wakes) = mpsc::channel();
    let game = Game::start_with_audio(
        launch(&invalid),
        root,
        move || wake.send(()).unwrap(),
        |_, _| panic!("unexpected audio open"),
    )
    .unwrap();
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
    let mut game = Game::start_with_audio(
        launch(&rom),
        dir.path(),
        move || wake.send(()).unwrap(),
        |_, _| panic!("unexpected audio open"),
    )
    .unwrap();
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

#[test]
fn custom_audio_survives_the_menu_but_closes_on_focus_loss_and_game_drop() {
    use retroflux_audio::{Output, Sound};

    let dir = tempfile::tempdir().unwrap();
    let rom = dir.path().join("Tone.pulse");
    std::fs::write(&rom, [3]).unwrap();
    let (opened, devices) = mpsc::channel();
    let mut game = Game::start_with_audio(
        launch(&rom),
        dir.path(),
        || {},
        move |mode, volume| {
            let output = Output::custom(mode.sample_rate_hz, 48_000, 32, volume, 512, |reader| {
                let (stream, closed) = mpsc::channel::<()>();
                opened.send(closed).unwrap();
                (stream, reader)
            })
            .unwrap();
            Some(Sound::new(output, mode))
        },
    )
    .unwrap();
    assert!(matches!(devices.try_recv(), Err(mpsc::TryRecvError::Empty)));
    game.set_active(true);
    let first = devices.recv_timeout(TIMEOUT).unwrap();
    game.screen().unwrap().control.set_paused(true);
    game.set_active(false);
    assert_eq!(
        first.recv_timeout(TIMEOUT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    game.set_active(true);
    assert!(!game.running());
    game.screen().unwrap().control.set_paused(false);
    let second = devices.recv_timeout(TIMEOUT).unwrap();
    drop(game);
    assert_eq!(second.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}
