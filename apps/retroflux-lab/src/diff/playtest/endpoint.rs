use std::env;
use std::path::{Path, PathBuf};

use clap::ArgMatches;

use super::AppResult;

const KEY: &str = "RETROFLUX_DECISION_URL";
const LEGACY: &str = "DECISION_URL";

// Never search the working directory or a plan's parents for a destination.
// Parse only the requested file, without exporting its contents to workers.
fn from_file(path: &Path) -> AppResult<String> {
    let contents = std::fs::read(path).map_err(|_| "cannot read --env-file")?;
    // dotenvy expands $VAR from the process environment before yielding a
    // value. An explicit file must not silently redirect previews this way.
    if contents.contains(&b'$') {
        return Err("use a literal --env-file without dollar signs or variable expansion".into());
    }
    let entries = dotenvy::from_read_iter(contents.as_slice());
    let mut primary = None;
    let mut legacy = None;
    for entry in entries {
        // Parser errors can contain the original line, including unrelated secrets.
        let (key, value) = entry.map_err(|_| "invalid dotenv entry in --env-file")?;
        let slot = match key.as_str() {
            KEY => &mut primary,
            LEGACY => &mut legacy,
            _ => continue,
        };
        if slot.replace(value).is_some() {
            return Err("duplicate decision URL key in --env-file".into());
        }
    }
    primary
        .or(legacy)
        .ok_or_else(|| "missing RETROFLUX_DECISION_URL or DECISION_URL in --env-file".into())
}

pub(in crate::diff) fn decision_url(args: &ArgMatches) -> AppResult<Option<String>> {
    let explicit = args.get_one::<String>("endpoint");
    let file = args.get_one::<PathBuf>("env-file");
    if args.get_one::<String>("player").unwrap() != "model" {
        if explicit.is_some() || file.is_some() {
            return Err("--endpoint and --env-file require --player model".into());
        }
        return Ok(None);
    }
    let url = if let Some(url) = explicit {
        url.clone()
    } else if let Some(path) = file {
        from_file(path)?
    } else {
        env::var_os(KEY).or_else(|| env::var_os(LEGACY))
            .ok_or("--player model needs --endpoint, --env-file or RETROFLUX_DECISION_URL (also accepts DECISION_URL)")?
            .into_string().map_err(|_| "invalid decision URL encoding")?
    };
    if url.strip_prefix("http://").is_none_or(str::is_empty) || url.contains(char::is_whitespace) {
        return Err("expected a trusted http:// decision endpoint".into());
    }
    Ok(Some(url))
}

// Only this endpoint shape identifies a model lane. Never use a whole URL
// (or a guessed last path segment) as model provenance.
pub(super) fn upstream(endpoint: &str) -> Option<(&str, &str)> {
    endpoint
        .strip_prefix("http://")
        .and_then(|s| s.strip_suffix("/v1/decisions"))
        .and_then(|s| s.split_once("/upstream/"))
        .filter(|(origin, model)| {
            !origin.is_empty()
                && !origin.contains(['/', '@', '?', '#', '\\'])
                && valid_model_id(model)
        })
}

pub(super) fn valid_model_id(model: &str) -> bool {
    model.split('/').all(|segment| {
        !matches!(segment, "" | "." | "..")
            && segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.+:".contains(&b))
    })
}
