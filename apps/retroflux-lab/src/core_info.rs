//! Render RetroArch metadata for one explicitly selected, trusted SDK export.
//! Only load the library for ABI metadata; no game, initialization or callbacks.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::PathBuf;

use clap::{Arg, ArgMatches, Command, value_parser};
use retroflux_libretro::SystemInfo;
use serde::Deserialize;

use crate::AppResult;

pub(crate) fn command() -> Command {
    let path = |key: &'static str, help| {
        Arg::new(key)
            .long(key)
            .value_parser(value_parser!(PathBuf))
            .required(true)
            .help(help)
    };
    Command::new("core-info")
        .about("Generate a RetroArch .info file for a trusted host-native export")
        .arg(path("core", "Trusted native library (executes code)"))
        .arg(path("metadata", "Port's core-info.toml"))
        .arg(path(
            "output-dir",
            "Existing directory for <id>_libretro.info",
        ))
}

/// Explicit declarations for properties that retro_get_system_info cannot report.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    id: String,
    expected_name: String,
    display_name: String,
    systemname: String,
    manufacturer: Option<String>,
    systemid: Option<String>,
    #[serde(default)]
    authors: Vec<String>,
    license: Option<String>,
    #[serde(default)]
    database: Vec<String>,
    supports_no_game: bool,
    savestate: bool,
    savestate_features: Option<String>,
    #[serde(default)]
    firmware: Vec<Firmware>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Firmware {
    name: String,
    description: String,
    required: bool,
}

/// The .info format is line-oriented. Reject ambiguous quoting, comments,
/// directives and list separators instead of trying to escape them as TOML.
fn validate(key: &str, value: &str) -> AppResult<()> {
    if value.trim().is_empty()
        || value.trim() != value
        || value.len() > 512
        || value.contains(['"', '\\', '#', '|'])
        || value.chars().any(char::is_control)
    {
        return Err(format!("invalid .info value for {key}").into());
    }
    Ok(())
}

fn field(out: &mut String, key: &str, value: &str) -> AppResult<()> {
    validate(key, value)?;
    out.push_str(&format!("{key} = \"{value}\"\n"));
    Ok(())
}

fn list(out: &mut String, key: &str, values: &[String]) -> AppResult<()> {
    if values.is_empty() {
        return Ok(());
    }
    for value in values {
        validate(key, value)?;
    }
    out.push_str(&format!("{key} = \"{}\"\n", values.join("|")));
    Ok(())
}

impl Metadata {
    fn parse(input: impl Read) -> AppResult<Self> {
        let mut text = String::new();
        input.take(65537).read_to_string(&mut text)?;
        if text.len() > 65536 {
            return Err("core metadata exceeds 64 KiB".into());
        }
        let meta: Self = toml::from_str(&text)?;
        if meta.id.len() > 64
            || !meta.id.starts_with(|c: char| c.is_ascii_lowercase())
            || !meta
                .id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        {
            return Err("expected a lowercase core id (letters, digits, underscores)".into());
        }
        if let Some(features) = meta.savestate_features.as_deref() {
            if !meta.savestate {
                return Err("savestate_features requires savestate = true".into());
            }
            if !matches!(features, "basic" | "serialized" | "deterministic") {
                return Err(
                    "expected basic, serialized or deterministic for savestate_features".into(),
                );
            }
        }
        Ok(meta)
    }

    fn render(&self, core: &SystemInfo) -> AppResult<String> {
        if core.name != self.expected_name {
            return Err("core name does not match expected_name".into());
        }
        if core.version == "unknown" || (core.extensions.is_empty() && !self.supports_no_game) {
            return Err("missing core version or content extensions".into());
        }
        let mut out = String::new();
        field(&mut out, "display_name", &self.display_name)?;
        field(&mut out, "corename", &core.name)?;
        field(&mut out, "display_version", &core.version)?;
        field(&mut out, "categories", "Emulator")?;
        field(&mut out, "systemname", &self.systemname)?;
        for (key, value) in [
            ("manufacturer", &self.manufacturer),
            ("systemid", &self.systemid),
            ("license", &self.license),
        ] {
            if let Some(value) = value {
                field(&mut out, key, value)?;
            }
        }
        list(&mut out, "authors", &self.authors)?;
        list(&mut out, "database", &self.database)?;
        list(&mut out, "supported_extensions", &core.extensions)?;
        for (key, flag) in [
            ("needs_fullpath", core.need_fullpath),
            ("supports_no_game", self.supports_no_game),
            ("savestate", self.savestate),
        ] {
            field(&mut out, key, &flag.to_string())?;
        }
        if self.savestate {
            // RetroArch assumes deterministic support if this field is absent.
            let features = self.savestate_features.as_deref().unwrap_or("basic");
            field(&mut out, "savestate_features", features)?;
        }
        let mut names = HashSet::new();
        out.push_str(&format!("firmware_count = {}\n", self.firmware.len()));
        for (i, file) in self.firmware.iter().enumerate() {
            if !retroflux_sdk::valid_firmware_name(&file.name)
                || !names.insert(file.name.to_ascii_lowercase())
            {
                return Err("invalid or duplicate firmware filename".into());
            }
            field(&mut out, &format!("firmware{i}_path"), &file.name)?;
            field(&mut out, &format!("firmware{i}_desc"), &file.description)?;
            field(
                &mut out,
                &format!("firmware{i}_opt"),
                &(!file.required).to_string(),
            )?;
        }
        Ok(out)
    }
}

pub(crate) fn run(args: &ArgMatches) -> AppResult<()> {
    let path = |key| args.get_one::<PathBuf>(key).expect("required by clap");
    let metadata = Metadata::parse(std::fs::File::open(path("metadata"))?)?;
    let dir = path("output-dir");
    let dest = dir.join(format!("{}_libretro.info", metadata.id));
    let info = crate::open(path("core"))?.system_info()?;
    let contents = metadata.render(&info)?;
    let mut pending = tempfile::NamedTempFile::new_in(dir)?;
    pending.write_all(contents.as_bytes())?;
    pending.persist(&dest)?;
    println!("{}", dest.display());
    Ok(())
}
