//! Desktop defaults and per-run overrides. Keep window key codes out of the
//! controller backend and out of the core-facing snapshots.

use std::collections::BTreeMap;

use clap::{Arg, ArgAction, ArgMatches, Command};
use retroflux_input::{Bindings, Button, LiveInput, PLAYERS};
use retroflux_libretro::LibretroSession;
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
const DEFAULTS: [(&str, Option<KeyCode>); 16] = [
    ("south", Some(KeyZ)),
    ("west", Some(KeyA)),
    ("select", Some(ShiftRight)),
    ("start", Some(Enter)),
    ("up", Some(ArrowUp)),
    ("down", Some(ArrowDown)),
    ("left", Some(ArrowLeft)),
    ("right", Some(ArrowRight)),
    ("east", Some(KeyX)),
    ("north", Some(KeyS)),
    ("l", Some(KeyQ)),
    ("r", Some(KeyW)),
    ("l2", None),
    ("r2", None),
    ("l3", None),
    ("r3", None),
];

pub(super) fn default_button(code: KeyCode) -> Option<Button> {
    Button::ALL
        .into_iter()
        .find(|&button| DEFAULTS[button as usize].1 == Some(code))
}

pub(super) fn menu_key(code: KeyCode) -> Option<retroflux_frontend::pause::Key> {
    use retroflux_frontend::pause::Key;
    Some(match code {
        F1 => Key::Toggle,
        Backspace => Key::Back,
        ArrowUp => Key::Up,
        ArrowDown => Key::Down,
        ArrowLeft => Key::Left,
        ArrowRight => Key::Right,
        PageUp | KeyQ => Key::PageUp,
        PageDown | KeyE => Key::PageDown,
        Home => Key::First,
        End => Key::Last,
        Enter | Space => Key::Accept,
        KeyX => Key::Clear,
        _ => return None,
    })
}

#[derive(Clone, Debug)]
struct Binding<T> {
    port: usize,
    button: Button,
    source: Option<T>,
}

fn parse_player(player: &str) -> Result<usize, String> {
    player
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=PLAYERS).contains(n))
        .ok_or_else(|| format!("player must be 1–{PLAYERS}"))
}

fn parse_controller(text: &str) -> Result<(u32, u32), String> {
    let (player, device) = text.split_once('=').ok_or("expected PLAYER=ID")?;
    let port = (parse_player(player)? - 1) as u32;
    let device = device
        .parse()
        .map_err(|_| "expected a numeric controller ID (0 to disconnect)")?;
    Ok((port, device))
}

pub(super) fn controllers(args: &ArgMatches) -> super::AppResult<BTreeMap<u32, u32>> {
    let mut choices = BTreeMap::new();
    for &(port, device) in args
        .get_many::<(u32, u32)>("controller")
        .into_iter()
        .flatten()
    {
        if choices.insert(port, device).is_some() {
            return Err(format!("duplicate --controller player {}", port + 1).into());
        }
    }
    Ok(choices)
}

pub(super) fn list(session: &LibretroSession) {
    if session.controllers().is_empty() {
        println!("No controller types registered.");
    }
    for controller in session.controllers() {
        println!(
            "Player {}: controller {} — {}",
            u64::from(controller.port) + 1,
            controller.id,
            controller.description
        );
    }
    for control in session.input_descriptors() {
        println!(
            "Player {}: device {}, index {}, control {} — {}",
            u64::from(control.port) + 1,
            control.device,
            control.index,
            control.id,
            control.description
        );
    }
}

fn parse<T>(text: &str, lookup: impl FnOnce(&str) -> Option<T>) -> Result<Binding<T>, String> {
    let syntax = "expected PLAYER:BUTTON=SOURCE";
    let (target, source) = text.split_once('=').ok_or(syntax)?;
    let (player, name) = target.split_once(':').ok_or(syntax)?;
    let player = parse_player(player)?;
    let button = name.parse::<Button>()?;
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
        Arg::new("list-controllers")
            .long("list-controllers")
            .action(ArgAction::SetTrue)
            .help("Load content, list controller IDs and control labels and exit before playback"),
    )
    .arg(
        Arg::new("controller")
            .long("controller")
            .value_name("PLAYER=ID")
            .action(ArgAction::Append)
            .value_parser(parse_controller)
            .help("Select a listed controller for player 1–4 (0 disconnects; repeatable)"),
    )
    .arg(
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
                        .find(|&b| DEFAULTS[b as usize].0.eq_ignore_ascii_case(source))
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hotkey {
    Pause,
    Advance,
    Fullscreen,
    Reset,
    ToggleFast,
    HoldFast,
    Mute,
    Save,
    Load,
    Previous,
    Next,
}

pub(super) fn hotkeys(input: &LiveInput<KeyCode>) -> BTreeMap<KeyCode, Hotkey> {
    // Resolve after all --bind overrides, including moves and explicit unbinds.
    [
        (KeyP, Hotkey::Pause),
        (KeyK, Hotkey::Advance),
        (KeyF, Hotkey::Fullscreen),
        (KeyH, Hotkey::Reset),
        (Space, Hotkey::ToggleFast),
        (KeyL, Hotkey::HoldFast),
        (F9, Hotkey::Mute),
        (F2, Hotkey::Save),
        (F4, Hotkey::Load),
        (F6, Hotkey::Previous),
        (F7, Hotkey::Next),
    ]
    .into_iter()
    .filter(|(key, _)| !input.uses_key(key))
    .collect()
}

#[derive(Debug, Default)]
pub(super) struct Overrides {
    keys: Vec<Binding<KeyCode>>,
    pads: Vec<Binding<Button>>,
}

impl Overrides {
    pub fn from_cli(args: &ArgMatches) -> Self {
        Self {
            keys: args
                .get_many("bind")
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
            pads: args
                .get_many("bind-pad")
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
        }
    }
}

pub fn input(bindings: &Overrides) -> LiveInput<KeyCode> {
    let mut players: [Bindings<_>; PLAYERS] = std::array::from_fn(|_| Bindings::default());
    for button in Button::ALL {
        players[0].bind_key(button, DEFAULTS[button as usize].1);
    }
    for binding in &bindings.keys {
        players[binding.port].bind_key(binding.button, binding.source);
    }
    for binding in &bindings.pads {
        players[binding.port].bind_pad(binding.button, binding.source);
    }
    LiveInput::new(players)
}
