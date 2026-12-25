use std::collections::BTreeMap;

use clap::{Arg, ArgAction, ArgMatches, Command};
use retroflux_input::PLAYERS;
use retroflux_libretro::LibretroSession;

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
}
