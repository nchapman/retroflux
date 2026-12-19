//! Prepare private plans; generation and replay stay in the ordinary suite CLI.
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::symlink;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use clap::ArgMatches;
use tempfile::NamedTempFile;

use super::config::{Project, Suite, valid_name};
use crate::AppResult;
use crate::diff::suite::manifest::Plan;

fn option<'a>(args: &'a ArgMatches, name: &str) -> Option<&'a str> {
    args.try_get_one::<String>(name)
        .ok()
        .flatten()
        .map(String::as_str)
}

fn relative(path: &Path) -> AppResult<()> {
    if path.as_os_str().is_empty()
        || !path.components().all(|c| matches!(c, Component::Normal(_)))
        || path
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .any(|b| b.is_ascii_control() || *b == b'\\')
    {
        return Err(format!(
            "expected a relative path without traversal: {}",
            path.display()
        )
        .into());
    }
    Ok(())
}

// Check every component, including dangling links, before creating directories.
// Only content inputs may travel through user-provided collection links.
fn private_path(root: &Path, path: &Path) -> AppResult<PathBuf> {
    relative(path)?;
    let mut result = root.to_owned();
    for part in path {
        result.push(part);
        match result.symlink_metadata() {
            Ok(meta) if meta.is_symlink() => {
                return Err(format!("refusing symlink {}", result.display()).into());
            }
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(result)
}

fn require_new(path: &Path) -> AppResult<()> {
    if path.try_exists()? {
        return Err(format!("refusing to replace {}", path.display()).into());
    }
    Ok(())
}

fn publish(path: &Path, data: &[u8]) -> AppResult<()> {
    let mut file = NamedTempFile::new_in(path.parent().unwrap())?;
    file.write_all(data)?;
    file.persist_noclobber(path)?;
    Ok(())
}

fn player(args: &ArgMatches, required: Option<&str>, command: &mut Command) -> AppResult<()> {
    let explicit = |name| {
        option(args, name)
            .filter(|_| args.value_source(name) == Some(clap::parser::ValueSource::CommandLine))
    };
    let player = explicit("player")
        .unwrap_or_else(|| required.filter(|p| *p != "model").unwrap_or("novelty"));
    if let Some(required) = required
        && player != required
    {
        return Err(format!("mode requires --player {required}").into());
    }
    command.arg("--player").arg(player);
    match (player, explicit("endpoint")) {
        ("model", Some(url)) if !url.trim().is_empty() => {
            command.arg("--endpoint").arg(url);
        }
        ("model", _) => return Err("--player model requires an explicit --endpoint".into()),
        (_, Some(_)) => return Err("--endpoint requires --player model".into()),
        (_, None) => (),
    }
    Ok(())
}

// Inspection replays the whole plan, so a single-case pilot must not depend
// on recordings that were never requested. Keep the source preset untouched.
fn preset(source: &Path, selected: Option<&str>) -> AppResult<Vec<u8>> {
    let mut plan = Plan::load(source)?;
    if let Some(id) = selected {
        let case = plan
            .cases
            .iter()
            .find(|case| case.id == id)
            .ok_or_else(|| format!("unknown preset case {id:?}"))?;
        // Drop coverage supplied exclusively by omitted cases, not unmet requirements.
        plan.required_tags.retain(|tag| {
            case.tags.contains(tag) || !plan.cases.iter().any(|c| c.tags.contains(tag))
        });
        plan.cases.retain(|case| case.id == id);
        return Ok(serde_json::to_vec_pretty(&plan)?);
    }
    Ok(fs::read(source)?)
}

fn prepare_assets(
    dir: &Path,
    assets: Plan,
    collection: Option<&Path>,
    generate: bool,
) -> AppResult<()> {
    for case in &assets.cases {
        relative(&case.recording)?;
        if ["plan.json", "review.json", "lock.json"]
            .iter()
            .any(|name| case.recording.starts_with(name))
        {
            return Err(format!("reserved recording path {}", case.recording.display()).into());
        }
        if let Some(path) = &case.content {
            relative(path)?;
        }
    }
    let roms = dir.join("roms");
    if let Some(collection) = collection
        && assets.cases.iter().any(|case| {
            case.content
                .as_ref()
                .is_some_and(|path| path.starts_with("roms"))
        })
        && !roms.try_exists()?
    {
        if !collection.is_dir() {
            return Err(format!("missing content collection {}", collection.display()).into());
        }
        symlink(collection, &roms)?;
    }
    for case in assets.cases {
        let recording = private_path(dir, &case.recording)?;
        if generate {
            require_new(&recording)?;
            fs::create_dir_all(recording.parent().unwrap())?;
        }
        if let Some(content) = case.content
            && !dir.join(&content).is_file()
        {
            return Err(format!("missing content {}", dir.join(content).display()).into());
        }
    }
    Ok(())
}

fn workspace<'a>(
    project: &'a Project,
    args: &ArgMatches,
    generate: bool,
) -> AppResult<(PathBuf, Option<&'a Suite>)> {
    let suite = match (option(args, "suite"), option(args, "trial")) {
        (Some(_), _) if generate => {
            return Err("generation requires a fresh --trial, not a reviewed suite".into());
        }
        (Some(name), None) => Some(
            project
                .suites
                .get(name)
                .ok_or_else(|| format!("unknown suite {name:?}"))?,
        ),
        (None, Some(_)) => None,
        _ => return Err("expected either --trial or --suite".into()),
    };
    let dir = if let Some(suite) = suite {
        if suite.kind != "frozen" {
            return Err("live suites do not have approved locks".into());
        }
        let workspace = project.workspace(suite);
        private_path(&project.root, workspace.strip_prefix(&project.root)?)?
    } else {
        let name = option(args, "trial").unwrap();
        if !valid_name(name) || project.suites.contains_key(name) {
            return Err(format!("invalid or reviewed trial name {name:?}").into());
        }
        let path = project.project.workspace.join("trials").join(name);
        let dir = private_path(&project.root, &path)?;
        for suite in project.suites.values() {
            let reviewed = project.workspace(suite);
            if dir.starts_with(&reviewed) || reviewed.starts_with(&dir) {
                return Err("trial overlaps a reviewed suite workspace".into());
            }
        }
        dir
    };
    Ok((dir, suite))
}

pub fn run(project: &Project, action: &str, args: &ArgMatches) -> AppResult<u8> {
    let generate = action == "generate";
    let (dir, suite) = workspace(project, args, generate)?;
    let plan = private_path(&dir, Path::new("plan.json"))?;
    let review = private_path(&dir, Path::new("review.json"))?;
    let lock = private_path(&dir, Path::new("lock.json"))?;
    require_new(&lock)?;
    if action == "freeze" {
        if !review.is_file() {
            return Err(format!("inspect first: missing {}", review.display()).into());
        }
    } else {
        require_new(&review)?;
    }
    if generate {
        require_new(&plan)?;
    }

    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["suite", action])
        .arg(&plan)
        .arg("--reference")
        .arg(project.reference()?);
    let mode = suite
        .map(|s| s.mode.as_str())
        .or_else(|| option(args, "mode"))
        .map(|name| {
            project
                .modes
                .get(name)
                .ok_or_else(|| format!("unknown mode {name:?}"))
        })
        .transpose()?;
    let data = if generate {
        let mode = mode.ok_or("generation requires --mode")?;
        player(args, mode.player.as_deref(), &mut command)?;
        let source = mode.presets.as_ref().ok_or("mode has no presets")?;
        let selected = option(args, "case");
        if let Some(id) = selected {
            command.arg("--case").arg(id);
        }
        preset(&project.root.join(source), selected)?
    } else if let Some(suite) = suite {
        if action == "freeze" {
            command
                .arg("--expect-lock-sha256")
                .arg(project.restore_digest(suite)?);
        }
        let source = project.root.join(&suite.plan);
        let approved = fs::read(&source).map_err(|e| format!("{}: {e}", source.display()))?;
        if plan.try_exists()? && fs::read(&plan)? != approved {
            return Err(format!("{} differs from the reviewed plan", plan.display()).into());
        }
        approved
    } else {
        fs::read(&plan).map_err(|e| format!("{}: {e}", plan.display()))?
    };
    let selection: Plan = serde_json::from_slice(&data)?;
    crate::firmware::validate(&selection.firmware)?;
    for name in selection.firmware.keys() {
        let path = project
            .paths
            .firmware
            .get(name)
            .ok_or_else(|| format!("missing firmware mapping for {name}"))?;
        let mut mapping = std::ffi::OsString::from(format!("{name}="));
        mapping.push(path);
        command.arg("--firmware").arg(mapping);
    }
    fs::create_dir_all(&dir)?;
    let collection =
        project
            .paths
            .content
            .as_ref()
            .map(|root| match mode.and_then(|m| m.content.as_ref()) {
                Some(path) => root.join(path),
                None => root.clone(),
            });
    prepare_assets(&dir, selection, collection.as_deref(), generate)?;
    if generate || !plan.try_exists()? {
        publish(&plan, &data)?;
    }

    if action == "inspect" {
        // Spool directly to the review directory; publish only a successful report.
        let report = NamedTempFile::new_in(&dir)?;
        let status = command
            .arg("--json")
            .stdout(report.as_file().try_clone()?)
            .status()?;
        let mut reader = fs::File::open(report.path())?;
        if status.success() {
            report.persist_noclobber(&review)?;
            eprintln!(
                "Review {} and the recordings before freezing",
                review.display()
            );
        }
        io::copy(&mut reader, &mut io::stdout())?;
        return Ok(status.code().unwrap_or(2) as u8);
    }
    if action == "freeze" {
        command
            .arg("--review")
            .arg(review)
            .arg("--output")
            .arg(lock);
    }
    if args.try_get_one::<bool>("json").ok().flatten() == Some(&true) {
        command.arg("--json");
    }
    let status = command.status()?;
    Ok(status.code().unwrap_or(2) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn model_needs_both_explicit_arguments() {
        let check = |args: &[&str], required| {
            let matches = clap::Command::new("generate")
                .arg(clap::Arg::new("player").long("player"))
                .arg(clap::Arg::new("endpoint").long("endpoint"))
                .get_matches_from(args);
            player(&matches, required, &mut Command::new("lab"))
        };
        assert!(check(&["generate"], None).is_ok());
        assert!(check(&["generate"], Some("model")).is_err());
        assert!(check(&["generate", "--player", "model"], None).is_err());
        assert!(check(&["generate", "--endpoint", "http://local"], Some("model")).is_err());
        let model = [
            "generate",
            "--player",
            "model",
            "--endpoint",
            "http://local",
        ];
        assert!(check(&model, Some("novelty")).is_err());
        assert!(check(&model, Some("model")).is_ok());
    }

    #[test]
    fn pilot_keeps_only_requested_case_without_rewriting_source() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("preset.json");
        let original = br#"{"version":1,"required_tags":["a","b"],"cases":[
            {"id":"one","goal":"a","tags":["a"],"movie":"a/b/one.rfm"},
            {"id":"two","goal":"b","tags":["b"],"recording":"two.rfr"}]}"#;
        fs::write(&path, original).unwrap();
        let data = preset(&path, Some("one")).unwrap();
        let assets: Plan = serde_json::from_slice(&data).unwrap();
        assert_eq!(assets.cases.len(), 1);
        assert_eq!(assets.required_tags, ["a".to_owned()].into());
        prepare_assets(dir.path(), assets, None, true).unwrap();
        assert!(dir.path().join("a/b").is_dir());
        assert!(preset(&path, Some("absent")).is_err());
        assert_eq!(fs::read(path).unwrap(), original);
    }

    #[test]
    fn content_links_are_inputs_only() {
        let dir = tempdir().unwrap();
        let games = tempdir().unwrap();
        fs::write(games.path().join("game.zip"), b"game").unwrap();
        symlink(games.path(), dir.path().join("other")).unwrap();
        let data = br#"{"version":1,"cases":[{"id":"a","goal":"a","recording":"a.rfr","content":"roms/game.zip"},{"id":"b","goal":"b","recording":"b.rfr","content":"other/game.zip"}]}"#;
        let assets: Plan = serde_json::from_slice(data).unwrap();
        prepare_assets(dir.path(), assets.clone(), Some(games.path()), true).unwrap();
        prepare_assets(dir.path(), assets, None, false).unwrap();
        for path in [
            "/absolute",
            "../escape",
            "a/../../escape",
            "roms/out",
            "other/new/out",
            "review.json",
        ] {
            let plan =
                serde_json::json!({"version":1,"cases":[{"id":"a","goal":"a","recording": path}]})
                    .to_string();
            assert!(
                prepare_assets(dir.path(), serde_json::from_str(&plan).unwrap(), None, true)
                    .is_err()
            );
        }
        assert!(!games.path().join("new").exists());
    }

    #[test]
    fn private_paths_reject_directory_and_dangling_symlinks() {
        let root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        symlink(outside.path(), root.path().join("trials")).unwrap();
        symlink(outside.path().join("absent"), root.path().join("plan.json")).unwrap();
        assert!(private_path(root.path(), Path::new("trials/new")).is_err());
        assert!(private_path(root.path(), Path::new("plan.json")).is_err());
        let report = root.path().join("review.json");
        publish(&report, b"first").unwrap();
        assert!(publish(&report, b"second").is_err());
        assert_eq!(fs::read(report).unwrap(), b"first");
    }
}
