use super::*;
use crate::cli;
use retroflux_core::{Control, Device, InputSource};
use retroflux_input::Pad;

fn configured(flags: &[&str]) -> LiveInput<KeyCode> {
    let matches = cli()
        .try_get_matches_from(
            ["retroflux", "run", "--core", "test"]
                .into_iter()
                .chain(flags.iter().copied()),
        )
        .unwrap();
    input(matches.subcommand_matches("run").unwrap())
}

#[test]
fn desktop_defaults_match_the_pinned_retroarch_keyboard() {
    let mut input = configured(&[]);
    for (id, key) in [
        KeyZ, KeyA, ShiftRight, Enter, ArrowUp, ArrowDown, ArrowLeft, ArrowRight, KeyX, KeyS, KeyQ,
        KeyW,
    ]
    .into_iter()
    .enumerate()
    {
        input.key(key, true);
        input.poll();
        let button = Control {
            device: Device::Joypad,
            index: 0,
            id: id as u32,
        };
        assert_eq!(input.state(0, button), 1, "{key:?}");
        assert_eq!(input.state(1, button), 0);
        input.key(key, false);
        input.poll();
        assert!(input.snapshot().is_empty());
    }
}

#[test]
fn playback_hotkeys_respect_resolved_game_bindings_across_players() {
    let input = configured(&[]);
    let shortcuts = hotkeys(&input);
    assert_eq!(shortcuts.get(&KeyP), Some(&Hotkey::Pause));
    assert_eq!(shortcuts.get(&KeyK), Some(&Hotkey::Advance));
    assert_eq!(shortcuts.get(&KeyF), Some(&Hotkey::Fullscreen));
    assert_eq!(shortcuts.get(&KeyH), Some(&Hotkey::Reset));
    assert_eq!(shortcuts.get(&Space), Some(&Hotkey::ToggleFast));
    assert_eq!(shortcuts.get(&KeyL), Some(&Hotkey::HoldFast));
    assert_eq!(shortcuts.get(&F9), Some(&Hotkey::Mute));
    assert_eq!(shortcuts.get(&F2), Some(&Hotkey::Save));
    assert_eq!(shortcuts.get(&F4), Some(&Hotkey::Load));
    assert_eq!(shortcuts.get(&F6), Some(&Hotkey::Previous));
    assert_eq!(shortcuts.get(&F7), Some(&Hotkey::Next));

    let input = configured(&[
        "--bind",
        "2:start=p",
        "--bind",
        "3:y=space",
        "--bind",
        "4:x=h",
        "--bind",
        "1:r2=l",
        "--bind",
        "1:r3=f",
        "--bind",
        "1:b=k",
        "--bind",
        "1:b=z",
    ]);
    let shortcuts = hotkeys(&input);
    for key in [KeyP, KeyF, Space, KeyH, KeyL] {
        assert!(!shortcuts.contains_key(&key));
    }
    assert_eq!(shortcuts.get(&KeyK), Some(&Hotkey::Advance));
}

#[test]
fn extended_buttons_are_unbound_on_keyboard_but_available_on_pads() {
    let mut input = configured(&[]);
    for key in [KeyE, KeyR, KeyD, KeyF, KeyP, KeyK] {
        input.key(key, true);
    }
    input.poll();
    assert!(input.snapshot().is_empty());
    let mut pads = [Pad::default(); PLAYERS];
    pads[0].buttons[12..].fill(true);
    input.set_pads(pads);
    input.poll();
    assert_eq!(input.joypad(0).0, 0xf000);
}

#[test]
fn overrides_are_per_player_and_last_assignment_wins() {
    let mut input = configured(&[
        "--bind",
        "2:start=tab",
        "--bind",
        "2:start=space",
        "--bind",
        "1:start=none",
        "--bind-pad",
        "3:start=south",
    ]);
    let start = Control {
        device: Device::Joypad,
        index: 0,
        id: 3,
    };
    let mut pads = [Pad::default(); PLAYERS];
    pads[2].buttons[Button::B as usize] = true;
    input.set_pads(pads);
    input.key(Enter, true);
    input.key(Tab, true);
    input.poll();
    assert_eq!(input.state(0, start), 0);
    assert_eq!(input.state(1, start), 0);
    assert_eq!(input.state(2, start), 1);
    input.key(Space, true);
    input.poll();
    assert_eq!(input.state(1, start), 1);
}
