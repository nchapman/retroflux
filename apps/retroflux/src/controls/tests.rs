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
fn default_keys_match_all_sixteen_player_one_buttons() {
    let mut input = configured(&[]);
    for (id, key) in [
        KeyZ, KeyA, ShiftRight, Enter, ArrowUp, ArrowDown, ArrowLeft, ArrowRight, KeyX, KeyS, KeyQ,
        KeyW, KeyE, KeyR, KeyD, KeyF,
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
