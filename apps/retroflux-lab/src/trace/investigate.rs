//! A bounded, machine-readable explanation of one pair of offline captures.

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Arg, ArgMatches, Command, value_parser};
use retroflux_core::Location;
use retroflux_trace::investigate::{self, Evidence, Kind, Observation, Target};
use retroflux_trace::sm83::{Model, investigation};
use serde_json::{Value, json};

use super::AppResult;

fn number(value: &str) -> Result<u64, &'static str> {
    match value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        Some(hex) => u64::from_str_radix(hex, 16),
        None => value.parse(),
    }
    .map_err(|_| "expected an unsigned decimal or hexadecimal integer")
}

const SCHEMA: &str = "retroflux.investigate.v1";

pub(super) fn command() -> Command {
    let path = |name: &'static str| {
        let arg = Arg::new(name)
            .long(name)
            .value_name("TRACE")
            .value_parser(value_parser!(PathBuf));
        #[cfg(unix)]
        let arg = arg.required_unless_present("case").conflicts_with("case");
        #[cfg(not(unix))]
        let arg = arg.required(true);
        arg
    };
    let command = Command::new("investigate")
        .about("Explain an emulator divergence as bounded JSON")
        .arg(path("reference")).arg(path("candidate"))
        .after_help("Targets annotate the full comparison, never filter it. Exit: 0 match, 1 difference, 2 blocked.")
        .arg(Arg::new("address").long("address").value_name("ADDR").value_parser(number)
            .help("Track a logical bus address (decimal or hex)"))
        .arg(Arg::new("system-offset").long("system-offset").value_name("OFFSET")
            .value_parser(number).conflicts_with("address")
            .help("Track writes by physical system memory offset"))
        .arg(Arg::new("history").long("history").default_value("4")
            .value_parser(value_parser!(u32).range(0..=64))
            .help("Preceding bus events per side (0–64); the mismatch is always included"));
    #[cfg(unix)]
    let command = crate::project::investigate::command(command);
    command
}

pub(super) fn run(args: &ArgMatches) -> ExitCode {
    #[cfg(unix)]
    if args.contains_id("case") {
        return crate::project::investigate::run(args);
    }
    let (status, report) = match report(args) {
        Ok(result) => result,
        Err(error) => (
            2,
            json!({"schema": SCHEMA, "status": "blocked", "error": error.to_string()}),
        ),
    };
    if let Err(error) = writeln!(io::stdout().lock(), "{report}") {
        eprintln!("cannot write investigation: {error}");
        return ExitCode::from(2);
    }
    ExitCode::from(status)
}

pub(super) fn observation(item: &Observation) -> Value {
    let event = &item.event;
    let kind = match event.kind {
        Kind::Read => "read",
        Kind::Write => "write",
        Kind::Fetch => "fetch",
    };
    json!({
        "index": item.index, "frame": event.frame, "ticks": event.ticks,
        "kind": kind, "address": event.address, "value": event.value,
        "location": event.location.map(|l| json!({"region": l.region, "offset": l.offset})),
    })
}

fn evidence(side: &Evidence) -> Value {
    json!({
        "history": side.history.iter().map(observation).collect::<Vec<_>>(),
        "last_write": side.last_write.as_ref().map(observation),
        "fetch_before_write": side.fetch_before_write.as_ref().map(observation),
        "last_fetch": side.last_fetch.as_ref().map(observation),
    })
}

fn stream(
    side: &'static str,
    trace: super::Reader,
) -> AppResult<impl Iterator<Item = io::Result<investigate::Event>>> {
    Ok(investigation::events(trace)?
        .enumerate()
        .map(move |(i, result)| {
            result.map_err(|e| io::Error::new(e.kind(), format!("{side} event #{}: {e}", i + 1)))
        }))
}

fn report(args: &ArgMatches) -> AppResult<(u8, Value)> {
    let (reference, candidate) = super::pair(args)?;
    let header = reference.header();
    if header.count != candidate.header().count {
        return Err("different bus event budgets; capture both with the same budget".into());
    }
    let address = args.get_one::<u64>("address").copied();
    if address.is_some_and(|n| n > u64::from(u16::MAX)) {
        return Err("address outside SM83 bus".into());
    }
    let offset = args.get_one::<u64>("system-offset").copied();
    let target = if let Some(offset) = offset {
        if header.model == Model::Cgb && (0x1000..0x8000).contains(&offset) {
            return Err("switched CGB WRAM needs capture-time bank information; use --address for a logical bus query".into());
        }
        if offset >= 0x2000 {
            return Err("system offset outside WRAM".into());
        }
        Some(Target::Physical(Location {
            region: "system",
            offset,
        }))
    } else {
        address.map(Target::Address)
    };
    let history = *args.get_one::<u32>("history").unwrap() as usize;
    let result = investigate::compare(
        stream("reference", reference)?,
        stream("candidate", candidate)?,
        target,
        history,
    )?;
    let different = result.first_difference.is_some();
    let mut report = summary(&result);
    let model = match header.model {
        Model::Dmg => "dmg",
        Model::Cgb => "cgb",
    };
    let recording = header.recording.map(|window| {
        json!({
            "checksum": blake3::Hash::from_bytes(window.checksum).to_hex().as_str(),
            "first": window.first, "frames": window.frames,
        })
    });
    report["schema"] = json!(SCHEMA);
    report["stream"] = json!("sm83.cpu_bus");
    report["clock"] = json!("cpu_t_cycles");
    report["model"] = json!(model);
    report["rom_blake3"] = json!(blake3::Hash::from_bytes(header.rom_hash).to_string());
    report["recording"] = json!(recording);
    report["target"] = json!({"address": address, "system_offset": offset});
    Ok((u8::from(different), report))
}

pub(super) fn summary(result: &investigate::Report) -> Value {
    let different = result.first_difference.is_some();
    let mut changed = Vec::new();
    if different {
        // A mismatch is retained even at --history 0.
        let a = result.reference.history.last().unwrap().event;
        let b = result.candidate.history.last().unwrap().event;
        for (name, differs) in [
            ("frame", a.frame != b.frame),
            ("ticks", a.ticks != b.ticks),
            ("kind", a.kind != b.kind),
            ("address", a.address != b.address),
            ("value", a.value != b.value),
        ] {
            if differs {
                changed.push(name);
            }
        }
    }
    json!({
        "status": if different { "different" } else { "matched" },
        "count": result.count, "first_difference": result.first_difference,
        "changed_fields": changed,
        "reference": evidence(&result.reference), "candidate": evidence(&result.candidate),
    })
}
