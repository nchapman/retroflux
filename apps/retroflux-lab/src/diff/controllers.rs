//! The two cores can advertise different devices for the same recorded input.
use clap::{Arg, ArgAction, ArgMatches};
use retroflux_recording::ControllerLayout;

use super::AppResult;

pub(super) fn arguments() -> [Arg; 2] {
    ["reference-controller", "candidate-controller"].map(|name| {
        Arg::new(name)
            .long(name)
            .action(ArgAction::Append)
            .value_name("PLAYER=DEVICE")
            .help("Pin an advertised device ID on P1–P4 (e.g. 2=257; 2=0 disconnects; repeatable)")
    })
}

pub(super) fn from_args(args: &ArgMatches) -> AppResult<ControllerLayout> {
    let values = |name| args.get_many::<String>(name).into_iter().flatten();
    Ok(ControllerLayout {
        reference: parse(values("reference-controller"))?,
        candidate: parse(values("candidate-controller"))?,
    })
}

pub(super) fn parse<'a>(values: impl Iterator<Item = &'a String>) -> AppResult<Vec<(u32, u32)>> {
    let mut devices = Vec::new();
    for value in values {
        let syntax = || {
            format!(
                "expected controller PLAYER=DEVICE (1–4, decimal device ID or 0 to disconnect), got {value:?}"
            )
        };
        let (player, device) = value.split_once('=').ok_or_else(syntax)?;
        let player = player
            .parse::<u32>()
            .ok()
            .filter(|p| (1..=4).contains(p))
            .ok_or_else(syntax)?;
        let device = device.parse::<u32>().map_err(|_| syntax())?;
        if devices.iter().any(|&(port, _)| port == player - 1) {
            return Err(format!("duplicate controller assignment for P{player}").into());
        }
        devices.push((player - 1, device));
    }
    devices.sort_unstable();
    Ok(devices)
}

#[test]
fn device_ids_are_exact_and_ports_are_unique() {
    let parse = |s: &str| parse(s.split(',').map(String::from).collect::<Vec<_>>().iter());
    assert_eq!(parse("4=0,1=513").unwrap(), [(0, 513), (3, 0)]);
    for bad in ["0=1", "5=1", "1=-1", "2=4294967296", "1=0,1=1", "2=", "1"] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}
