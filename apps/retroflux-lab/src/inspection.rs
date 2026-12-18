//! Offline projection of a native diagnostic report. Never load code from it.
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::AppResult;
use clap::{Arg, ArgMatches, Command, value_parser};
use retroflux_sdk::inspection::{Report, Sample};
use serde_json::{Value, json};

fn file() -> Arg {
    Arg::new("report")
        .required(true)
        .value_name("REPORT")
        .value_parser(value_parser!(PathBuf))
}
pub fn capabilities() -> Command {
    Command::new("capabilities")
        .about("List advertised capabilities from a native inspection report (JSON)")
        .arg(file())
}
pub fn state() -> Command {
    Command::new("inspect-state")
        .about("Read one component from a native inspection report (JSON)")
        .arg(file())
        .arg(Arg::new("component").long("component").required(true))
        .arg(
            Arg::new("previous")
                .long("previous")
                .value_name("EARLIER_REPORT")
                .value_parser(value_parser!(PathBuf))
                .help("Show field changes since an earlier current sample from this replay"),
        )
}

fn read(path: &Path) -> AppResult<Report> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err("expected a regular inspection file".into());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err("inspection exceeds 8 MiB".into());
    }
    let report: Report = serde_json::from_slice(&bytes)?;
    report.validate().map_err(|e| e.to_string())?;
    Ok(report)
}
fn sample<'a>(report: &'a Report, name: &str) -> AppResult<&'a Sample> {
    report
        .readings
        .iter()
        .find(|r| r.component == name)
        .map(|r| &r.sample)
        .ok_or_else(|| "component not sampled".into())
}
fn fields(sample: &Sample) -> AppResult<BTreeMap<&str, &retroflux_sdk::inspection::Value>> {
    let Sample::Current { fields } = sample else {
        return Err("field comparison requires two current samples".into());
    };
    Ok(fields.iter().map(|f| (f.name.as_str(), &f.value)).collect())
}
fn query(command: &str, args: &ArgMatches) -> AppResult<Value> {
    let report = read(args.get_one::<PathBuf>("report").unwrap())?;
    let mut out = json!({"core":report.core,"version":report.version,"domain":report.domain,"frame":report.frame});
    if command == "capabilities" {
        out["capabilities"] = json!(report.capabilities);
        return Ok(out);
    }
    let component = args.get_one::<String>("component").unwrap();
    let current = sample(&report, component)?;
    out["component"] = json!(component);
    out["sample"] = json!(current);
    if let Some(clock) = report
        .capabilities
        .components
        .iter()
        .find(|c| c.name == *component)
        .and_then(|c| c.clock.as_ref())
    {
        out["clock"] = json!(report.capabilities.clocks.iter().find(|c| c.name == *clock));
    }
    if let Some(path) = args.get_one::<PathBuf>("previous") {
        let previous = read(path)?;
        if previous.domain != report.domain
            || previous.core != report.core
            || previous.version != report.version
            || previous.frame >= report.frame
        {
            return Err("expected an earlier report from the same core and replay".into());
        }
        let mut old = fields(sample(&previous, component)?)?;
        let mut changes = BTreeMap::new();
        for (name, value) in fields(current)? {
            let before = old.remove(name);
            if before != Some(value) {
                changes.insert(name, json!({"before":before,"after":value}));
            }
        }
        for (name, value) in old {
            changes.insert(name, json!({"before":value,"after":null}));
        }
        out["previous_frame"] = json!(previous.frame);
        out["changes"] = json!(changes);
    }
    Ok(out)
}
pub fn run(command: &str, args: &ArgMatches) -> ExitCode {
    let (mut out, code) = match query(command, args) {
        Ok(value) => (value, 0),
        Err(e) => (json!({"error":e.to_string()}), 2),
    };
    out["schema"] = json!("retroflux.inspection-query.v1");
    out["query"] = json!(command);
    out["status"] = json!(if code == 0 { "ok" } else { "blocked" });
    if writeln!(io::stdout().lock(), "{out}").is_err() {
        return ExitCode::from(2);
    }
    ExitCode::from(code)
}
