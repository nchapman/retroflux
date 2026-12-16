//! Desktop defaults and per-run overrides. Keep window key codes out of the
//! controller backend and out of the core-facing snapshots.

use clap::{Arg, ArgAction, ArgMatches, Command};
use retroflux_input::{Bindings, Button, LiveInput, PLAYERS};
use retroflux_window::KeyCode::{self, *};

#[cfg(test)]
mod tests;

const KEYS: &[(&str, KeyCode)] = &[
    ("a", KeyA),
    ("b", KeyB),
    ("c", KeyC),
    ("d", KeyD),
    ("e", KeyE),
    ("f", KeyF),
    ("g", KeyG),
    ("h", KeyH),
    ("i", KeyI),
    ("j", KeyJ),
    ("k", KeyK),
    ("l", KeyL),
    ("m", KeyM),
    ("n", KeyN),
    ("o", KeyO),
    ("p", KeyP),
    ("q", KeyQ),
    ("r", KeyR),
    ("s", KeyS),
    ("t", KeyT),
    ("u", KeyU),
    ("v", KeyV),
    ("w", KeyW),
    ("x", KeyX),
    ("y", KeyY),
    ("z", KeyZ),
    ("0", Digit0),
    ("1", Digit1),
    ("2", Digit2),
    ("3", Digit3),
    ("4", Digit4),
    ("5", Digit5),
    ("6", Digit6),
    ("7", Digit7),
    ("8", Digit8),
    ("9", Digit9),
    ("up", ArrowUp),
    ("down", ArrowDown),
    ("left", ArrowLeft),
    ("right", ArrowRight),
    ("enter", Enter),
    ("space", Space),
    ("tab", Tab),
    ("backspace", Backspace),
    ("lshift", ShiftLeft),
    ("rshift", ShiftRight),
    ("comma", Comma),
    ("period", Period),
    ("slash", Slash),
    ("semicolon", Semicolon),
];

// Virtual target, pad source (by physical position), and player one's key.
const DEFAULTS: [(&str, &str, KeyCode); 16] = [
    ("b", "south", KeyZ),
    ("y", "west", KeyA),
    ("select", "select", ShiftRight),
    ("start", "start", Enter),
    ("up", "up", ArrowUp),
    ("down", "down", ArrowDown),
    ("left", "left", ArrowLeft),
    ("right", "right", ArrowRight),
    ("a", "east", KeyX),
    ("x", "north", KeyS),
    ("l", "l", KeyQ),
    ("r", "r", KeyW),
    ("l2", "l2", KeyE),
    ("r2", "r2", KeyR),
    ("l3", "l3", KeyD),
    ("r3", "r3", KeyF),
];

#[derive(Clone, Debug)]
struct Binding<T> {
    port: usize,
    button: Button,
    source: Option<T>,
}

fn parse<T>(text: &str, lookup: impl FnOnce(&str) -> Option<T>) -> Result<Binding<T>, String> {
    let syntax = "expected PLAYER:BUTTON=SOURCE";
    let (target, source) = text.split_once('=').ok_or(syntax)?;
    let (player, name) = target.split_once(':').ok_or(syntax)?;
    let player = player
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=PLAYERS).contains(n))
        .ok_or_else(|| format!("player must be 1–{PLAYERS}"))?;
    let button = Button::ALL
        .into_iter()
        .find(|&b| DEFAULTS[b as usize].0.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("unknown virtual button '{name}'"))?;
    let source = if source.eq_ignore_ascii_case("none") {
        None
    } else {
        Some(lookup(source).ok_or_else(|| format!("unknown input source '{source}'"))?)
    };
    Ok(Binding {
        port: player - 1,
        button,
        source,
    })
}

pub fn arguments(run: Command) -> Command {
    run.arg(
        Arg::new("bind")
            .long("bind")
            .value_name("PLAYER:BUTTON=KEY")
            .action(ArgAction::Append)
            .conflicts_with("headless")
            .value_parser(|text: &str| {
                parse(text, |key| {
                    KEYS.iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case(key))
                        .map(|&(_, code)| code)
                })
            })
            .help("Rebind a keyboard control, e.g. 1:b=space or 1:b=none (repeatable)"),
    )
    .arg(
        Arg::new("bind-pad")
            .long("bind-pad")
            .value_name("PLAYER:BUTTON=SOURCE")
            .action(ArgAction::Append)
            .conflicts_with_all(["headless", "no-gamepads"])
            .value_parser(|text: &str| {
                parse(text, |source| {
                    Button::ALL
                        .into_iter()
                        .find(|&b| DEFAULTS[b as usize].1.eq_ignore_ascii_case(source))
                })
            })
            .help("Rebind a gamepad control, e.g. 1:a=south or 1:a=none (repeatable)"),
    )
    .arg(
        Arg::new("no-gamepads")
            .long("no-gamepads")
            .action(ArgAction::SetTrue)
            .conflicts_with("headless")
            .help("Use only the keyboard; skip gamepad detection"),
    )
}

pub fn input(args: &ArgMatches) -> LiveInput<KeyCode> {
    let mut players: [Bindings<_>; PLAYERS] = std::array::from_fn(|_| Bindings::default());
    for button in Button::ALL {
        players[0].bind_key(button, Some(DEFAULTS[button as usize].2));
    }
    for binding in args
        .get_many::<Binding<KeyCode>>("bind")
        .into_iter()
        .flatten()
    {
        players[binding.port].bind_key(binding.button, binding.source);
    }
    for binding in args
        .get_many::<Binding<Button>>("bind-pad")
        .into_iter()
        .flatten()
    {
        players[binding.port].bind_pad(binding.button, binding.source);
    }
    LiveInput::new(players)
}
