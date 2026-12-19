//! Only the coordinator knows source paths. Snapshot once, then copy those
//! exact bytes to a fresh system directory for every worker and trial.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use serde::{Deserialize, Serialize};

use crate::AppResult;

const LIMIT: u64 = retroflux_sdk::MAX_FIRMWARE_BYTES as u64;
pub type Sources = BTreeMap<String, PathBuf>;
pub type Pins = BTreeMap<String, Identity>;

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    size: u64,
    blake3: String,
}

pub struct Firmware {
    files: BTreeMap<String, Vec<u8>>,
    pub pins: Pins,
}

pub fn argument() -> Arg {
    Arg::new("firmware")
        .long("firmware")
        .action(ArgAction::Append)
        .value_parser(value_parser!(OsString))
        .value_name("NAME=FILE")
        .help("Map a system filename to a trusted local file (repeatable; suites require matching plan pins)")
}

pub fn command() -> Command {
    Command::new("firmware")
        .about("Print suite plan pins for selected firmware without loading a core")
        .arg(argument().required(true))
}

pub fn describe(args: &ArgMatches) -> AppResult<u8> {
    let firmware = Firmware::standalone(args)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({"firmware": firmware.pins}))?
    );
    Ok(0)
}

fn sources(args: &ArgMatches) -> AppResult<Sources> {
    let mut files = Sources::new();
    for value in args.get_many::<OsString>("firmware").into_iter().flatten() {
        let mut parts = value.as_bytes().splitn(2, |&byte| byte == b'=');
        let name = std::str::from_utf8(parts.next().unwrap())?;
        let path = parts
            .next()
            .filter(|v| !v.is_empty())
            .ok_or("expected --firmware NAME=FILE")?;
        if files
            .insert(name.to_owned(), PathBuf::from(OsStr::from_bytes(path)))
            .is_some()
        {
            return Err("duplicate --firmware name".into());
        }
    }
    validate_names(files.keys())?;
    Ok(files)
}

pub fn validate_names<'a>(names: impl Iterator<Item = &'a String>) -> AppResult<()> {
    let mut seen = BTreeSet::new();
    for name in names {
        if !retroflux_sdk::valid_firmware_name(name) || !seen.insert(name.to_ascii_lowercase()) {
            return Err("expected distinct, simple ASCII firmware filenames".into());
        }
    }
    Ok(())
}

pub fn validate(pins: &Pins) -> AppResult<()> {
    validate_names(pins.keys())?;
    let mut remaining = LIMIT;
    for (name, pin) in pins {
        if pin.size == 0
            || pin.size > remaining
            || pin.blake3.bytes().any(|b| b.is_ascii_uppercase())
            || blake3::Hash::from_hex(&pin.blake3).is_err()
        {
            return Err(format!(
                "invalid firmware size or lowercase BLAKE3 for {name} (64 MiB total limit)"
            )
            .into());
        }
        remaining -= pin.size;
    }
    Ok(())
}

pub fn print(pins: &Pins) {
    for (name, pin) in pins {
        println!("Firmware {name}: {} bytes, BLAKE3 {}", pin.size, pin.blake3);
    }
}

impl Firmware {
    pub fn standalone(args: &ArgMatches) -> AppResult<Self> {
        let files = sources(args)?;
        Self::load(&files, files.keys())
    }

    pub fn suite(args: &ArgMatches, local: Option<&Sources>, pins: &Pins) -> AppResult<Self> {
        if let Some(files) = local {
            // A local catalog can serve several suites, including firmware-free ones.
            return Self::verified(files, pins);
        }
        let files = sources(args)?;
        if let Some(name) = files.keys().find(|name| !pins.contains_key(*name)) {
            return Err(format!("firmware {name} not pinned by this suite").into());
        }
        Self::verified(&files, pins)
    }

    pub fn verified(files: &Sources, expected: &Pins) -> AppResult<Self> {
        validate(expected)?;
        let firmware = Self::load(files, expected.keys())?;
        for (name, pin) in expected {
            if firmware.pins[name] != *pin {
                return Err(format!("firmware {name} differs from the suite pin").into());
            }
        }
        Ok(firmware)
    }

    fn load<'a>(sources: &Sources, names: impl Iterator<Item = &'a String>) -> AppResult<Self> {
        let mut files = BTreeMap::new();
        let mut pins = Pins::new();
        let mut remaining = LIMIT;
        for name in names {
            let path = sources
                .get(name)
                .ok_or_else(|| format!("missing firmware mapping for {name}"))?;
            let bytes = read_file(path, remaining).map_err(|e| format!("firmware {name}: {e}"))?;
            let size = bytes.len() as u64;
            remaining -= size;
            pins.insert(
                name.clone(),
                Identity {
                    size,
                    blake3: blake3::hash(&bytes).to_string(),
                },
            );
            files.insert(name.clone(), bytes);
        }
        Ok(Self { files, pins })
    }

    pub fn worker_dir(&self) -> AppResult<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        let system = dir.path().join("system");
        fs::create_dir(&system)?;
        for (name, bytes) in &self.files {
            File::create_new(system.join(name))?.write_all(bytes)?;
        }
        Ok(dir)
    }
}

fn read_file(path: &Path, remaining: u64) -> AppResult<Vec<u8>> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > remaining {
        return Err("expected a nonempty regular file (64 MiB total limit)".into());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(metadata.len() + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != metadata.len() {
        return Err("size changed while reading".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workers_get_independent_copies_of_the_original_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source");
        fs::write(&path, b"original").unwrap();
        let sources = Sources::from([("boot.bin".into(), path.clone())]);
        let firmware = Firmware::load(&sources, sources.keys()).unwrap();
        let first = firmware.worker_dir().unwrap();
        fs::write(first.path().join("system/boot.bin"), b"worker").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"original");
        fs::remove_file(path).unwrap();
        let second = firmware.worker_dir().unwrap();
        assert_eq!(
            fs::read(second.path().join("system/boot.bin")).unwrap(),
            b"original"
        );
    }

    #[test]
    fn plans_cannot_request_paths_colliding_names_or_unbounded_files() {
        let pin = |size| Identity {
            size,
            blake3: blake3::hash(&[1]).to_string(),
        };
        for pins in [
            Pins::from([("../boot".into(), pin(1))]),
            Pins::from([("A".into(), pin(1)), ("a".into(), pin(1))]),
            Pins::from([("a".into(), pin(0))]),
            Pins::from([("a".into(), pin(LIMIT)), ("b".into(), pin(1))]),
        ] {
            assert!(validate(&pins).is_err());
        }
    }
}
