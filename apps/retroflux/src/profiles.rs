//! Opt-in windowed presets. A profile is data, never a command line or a
//! source of paths. Reuse the CLI validators for every stored value.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use clap::parser::ValueSource;
use clap::{Arg, ArgAction, ArgMatches, Command};
use tempfile::NamedTempFile;

use super::{AppResult, cli, controls};

#[cfg(test)]
mod tests;

const HEADER: &str = "retroflux-profile-v1";
const MAX_BYTES: usize = 64 * 1024;
const FLAGS: &[&str] = &["fullscreen", "integer-scale", "no-gamepads", "mute"];
const VALUES: &[&str] = &["bind", "bind-pad", "controller", "volume", "audio-latency"];

pub(super) fn arguments(mut run: Command) -> Command {
    for (name, help) in [
        (
            "load-profile",
            "Load windowed settings and controls before CLI overrides",
        ),
        ("save-profile", "Replace a windowed profile on clean exit"),
    ] {
        run = run.arg(
            Arg::new(name)
                .long(name)
                .value_parser(["global", "game"])
                .conflicts_with_all(["headless", "recording", "inspection"])
                .help(help),
        );
    }
    for (name, opposite) in [
        ("windowed", "fullscreen"),
        ("fit-scale", "integer-scale"),
        ("gamepads", "no-gamepads"),
        ("unmute", "mute"),
    ] {
        run = run.arg(
            Arg::new(name)
                .long(name)
                .action(ArgAction::SetTrue)
                .requires("load-profile")
                .conflicts_with(opposite)
                .help(format!("Ignore --{opposite} in the loaded profile")),
        );
    }
    run
}

fn location(args: &ArgMatches, action: &str) -> AppResult<Option<PathBuf>> {
    let Some(scope) = args.get_one::<String>(action) else {
        return Ok(None);
    };
    let dir = args
        .get_one::<PathBuf>("save-dir")
        .unwrap()
        .join("profiles");
    if scope == "global" {
        return Ok(Some(dir.join("global.rfp")));
    }
    let content = args
        .get_one::<PathBuf>("content")
        .ok_or_else(|| format!("--{action} game requires CONTENT"))?;
    let mut hash = blake3::Hasher::new();
    hash.update_reader(File::open(content)?)?;
    Ok(Some(dir.join(format!("{}.rfp", hash.finalize().to_hex()))))
}

fn explicit(args: &ArgMatches, name: &str) -> bool {
    args.value_source(name) == Some(ValueSource::CommandLine)
}

// Preserve binding order: moving a source also unbinds its previous target.
fn settings(args: &ArgMatches, overrides: Option<&ArgMatches>) -> AppResult<Vec<String>> {
    let skip = |name: &str| {
        overrides.is_some_and(|cli| match name {
            "bind" | "controller" => false,
            "bind-pad" => cli.get_flag("no-gamepads"),
            "mute" => ["unmute", "volume", "audio-device", "audio-latency", "mute"]
                .iter()
                .any(|name| explicit(cli, name)),
            "volume" | "audio-latency" => cli.get_flag("mute") || explicit(cli, name),
            "fullscreen" => cli.get_flag("windowed") || cli.get_flag(name),
            "integer-scale" => cli.get_flag("fit-scale") || cli.get_flag(name),
            "no-gamepads" => {
                cli.get_flag("gamepads") || explicit(cli, "bind-pad") || cli.get_flag(name)
            }
            _ => unreachable!(),
        })
    };
    let mut lines: Vec<_> = FLAGS
        .iter()
        .filter(|name| args.get_flag(name) && !skip(name))
        .map(|name| name.to_string())
        .collect();
    for &name in VALUES {
        if name == "controller" {
            let ports = overrides
                .map(controls::controllers)
                .transpose()?
                .unwrap_or_default();
            for (port, device) in controls::controllers(args)? {
                if !ports.contains_key(&port) {
                    lines.push(format!("controller={}={device}", port + 1));
                }
            }
        } else if explicit(args, name) && !skip(name) {
            for value in args.get_raw(name).unwrap() {
                // All allowlisted parsers accept only UTF-8.
                lines.push(format!("{name}={}", value.to_str().unwrap()));
            }
        }
    }
    Ok(lines)
}

fn load(path: &Path) -> AppResult<ArgMatches> {
    let mut text = String::new();
    File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_string(&mut text)?;
    if text.len() > MAX_BYTES {
        return Err("profile exceeds 64 KiB".into());
    }
    let mut lines = text.lines();
    if lines.next() != Some(HEADER) {
        return Err("invalid profile header".into());
    }
    let mut flags = Vec::new();
    for (i, line) in lines.enumerate() {
        let allowed = match line.split_once('=') {
            Some((name, _)) => VALUES.contains(&name),
            None => FLAGS.contains(&line),
        };
        if !allowed || line.contains(char::is_control) {
            return Err(format!("invalid profile setting on line {}", i + 2).into());
        }
        // A single --name=value token cannot introduce additional arguments.
        flags.push(format!("--{line}"));
    }
    let mut matches = cli().try_get_matches_from(
        ["retroflux", "run", "--core", "unused"]
            .into_iter()
            .chain(flags.iter().map(String::as_str)),
    )?;
    let (_, profile) = matches.remove_subcommand().unwrap();
    controls::controllers(&profile)?;
    Ok(profile)
}

fn merge(
    profile: &ArgMatches,
    args: &ArgMatches,
    original: impl Iterator<Item = OsString>,
) -> AppResult<ArgMatches> {
    let mut argv = vec![OsString::from("retroflux"), OsString::from("run")];
    for line in settings(profile, Some(args))? {
        argv.push(format!("--{line}").into());
    }
    let mut matches = cli().try_get_matches_from(argv.into_iter().chain(original))?;
    Ok(matches.remove_subcommand().unwrap().1)
}

fn save(path: &Path, args: &ArgMatches) -> AppResult<()> {
    let mut text = format!("{HEADER}\n");
    for line in settings(args, None)? {
        text.push_str(&line);
        text.push('\n');
    }
    if text.len() > MAX_BYTES {
        return Err("profile exceeds 64 KiB".into());
    }
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut temp = NamedTempFile::new_in(dir)?;
    temp.write_all(text.as_bytes())?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

pub(super) fn run(args: &ArgMatches) -> AppResult<()> {
    let source = location(args, "load-profile")?;
    let target = if args.get_one::<String>("save-profile") == args.get_one::<String>("load-profile")
    {
        source.clone()
    } else {
        location(args, "save-profile")?
    };
    let merged;
    let args = if let Some(path) = source {
        let profile =
            load(&path).map_err(|e| format!("loading profile {}: {e}", path.display()))?;
        // Keep the original OS strings, including positional paths after `--`.
        merged = merge(&profile, args, std::env::args_os().skip(2))?;
        &merged
    } else {
        args
    };
    super::run(crate::config::LaunchConfig::from_cli(args)?)?;
    if let Some(path) = target {
        save(&path, args).map_err(|e| format!("saving profile {}: {e}", path.display()))?;
        println!("Saved profile: {}", path.display());
    }
    Ok(())
}
