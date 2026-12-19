//! Portable project data is not authority to load a core. Only an explicit
//! local file may supply native library paths, even when a digest is pinned.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::AppResult;
use crate::diff::suite::manifest::{Frozen, Plan};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    version: u32,
    #[serde(skip)]
    pub root: PathBuf,
    pub project: Settings,
    pub reference: Option<Reference>,
    #[serde(default)]
    pub transitions: Transitions,
    #[serde(default)]
    pub modes: BTreeMap<String, Mode>,
    #[serde(default)]
    pub suites: BTreeMap<String, Suite>,
    #[serde(skip)]
    pub paths: Paths,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub name: String,
    pub system: String,
    #[serde(default = "default_workspace")]
    pub workspace: PathBuf,
}

fn default_workspace() -> PathBuf {
    ".retroflux".into()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub name: String,
    pub revision: Option<String>,
    pub sha256: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mode {
    pub content: Option<PathBuf>,
    pub presets: Option<PathBuf>,
    pub player: Option<String>,
    #[serde(default)]
    pub candidate_options: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suite {
    pub mode: String,
    pub group: String,
    #[serde(default = "frozen")]
    pub kind: String,
    pub plan: PathBuf,
    pub workspace: PathBuf,
    pub pins: PathBuf,
    pub reason: Option<String>,
    pub saves: Option<Saves>,
}

fn frozen() -> String {
    "frozen".into()
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Transitions {
    pub replay_memory: Vec<String>,
    pub replay_length: u16,
    pub host_owned_saves: bool,
}

impl Default for Transitions {
    fn default() -> Self {
        Self {
            replay_memory: vec!["system".into(), "vram".into()],
            replay_length: 60,
            host_owned_saves: true,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Saves {
    pub minimum_routes: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Local {
    paths: Paths,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Paths {
    pub reference: Option<PathBuf>,
    pub candidate: Option<PathBuf>,
    pub reference_adapter: Option<PathBuf>,
    pub candidate_adapter: Option<PathBuf>,
    pub content: Option<PathBuf>,
    #[serde(default)]
    pub firmware: crate::firmware::Sources,
}

pub fn valid_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn label(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(char::is_control)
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
        return Err(format!("expected a safe relative path, got {path:?}").into());
    }
    Ok(())
}

fn discover(start: &Path) -> AppResult<PathBuf> {
    for dir in start.ancestors() {
        let path = dir.join("retroflux.toml");
        if path.try_exists()? {
            return Ok(path);
        }
    }
    Err(format!(
        "no retroflux.toml found in {} or its ancestors",
        start.display()
    )
    .into())
}

fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> AppResult<T> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?)
}

impl Project {
    pub fn load(config: Option<&Path>, local: Option<&Path>) -> AppResult<Self> {
        let path = match config {
            Some(path) => path.to_owned(),
            None => discover(&std::env::current_dir()?)?,
        };
        let mut project: Self = read_toml(&path)?;
        // A symlinked config must not redirect trusted root-relative binaries.
        let absolute = std::env::current_dir()?.join(&path);
        project.root = absolute
            .parent()
            .ok_or("missing project root")?
            .canonicalize()?;
        project
            .validate()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some(local) = local {
            let Local { mut paths } = read_toml(local)?;
            for path in [
                &mut paths.reference,
                &mut paths.candidate,
                &mut paths.reference_adapter,
                &mut paths.candidate_adapter,
                &mut paths.content,
            ]
            .into_iter()
            .flatten()
            {
                if path.as_os_str().is_empty() {
                    return Err(format!("{}: empty local path", local.display()).into());
                }
                *path = project.root.join(&*path);
            }
            crate::firmware::validate_names(paths.firmware.keys())?;
            for path in paths.firmware.values_mut() {
                if path.as_os_str().is_empty() {
                    return Err("empty local firmware path".into());
                }
                *path = project.root.join(&*path);
            }
            project.paths = paths;
        }
        Ok(project)
    }

    fn validate(&self) -> AppResult<()> {
        if self.version != 1 {
            return Err("expected project version 1".into());
        }
        if !valid_name(&self.project.name) || !label(&self.project.system) {
            return Err("invalid project name or system".into());
        }
        relative(&self.project.workspace)?;
        let mut channels = BTreeSet::new();
        for channel in &self.transitions.replay_memory {
            if !matches!(channel.as_str(), "system" | "vram" | "save" | "rtc")
                || !channels.insert(channel)
            {
                return Err(
                    format!("invalid or duplicate replay memory channel {channel:?}").into(),
                );
            }
        }
        if !(1..=3600).contains(&self.transitions.replay_length) {
            return Err("transitions.replay_length must be 1–3600".into());
        }
        if let Some(reference) = &self.reference {
            if !valid_name(&reference.name)
                || reference.revision.as_ref().is_some_and(|r| !label(r))
            {
                return Err("invalid reference name or revision".into());
            }
            if !valid_digest(&reference.sha256) {
                return Err("reference.sha256 must be a 64-digit hexadecimal SHA-256".into());
            }
        }
        for (name, mode) in &self.modes {
            if !valid_name(name) {
                return Err(format!("invalid mode name {name:?}").into());
            }
            let mut keys = BTreeSet::new();
            for option in &mode.candidate_options {
                if !option
                    .split_once('=')
                    .is_some_and(|(key, value)| label(key) && label(value) && keys.insert(key))
                {
                    return Err(format!(
                        "mode {name}: expected unique KEY=VALUE candidate options"
                    )
                    .into());
                }
            }
            for path in [&mode.content, &mode.presets].into_iter().flatten() {
                relative(path)?;
            }
            if !matches!(
                mode.player.as_deref(),
                None | Some("first" | "novelty" | "model")
            ) {
                return Err(format!("mode {name}: invalid player").into());
            }
        }
        for (name, suite) in &self.suites {
            if !valid_name(name) {
                return Err(format!("invalid suite name {name:?}").into());
            }
            if !self.modes.contains_key(&suite.mode) {
                return Err(format!("suite {name}: unknown mode {:?}", suite.mode).into());
            }
            if !matches!(
                suite.group.as_str(),
                "acceptance" | "compatibility" | "diagnostics"
            ) {
                return Err(format!("suite {name}: invalid group {:?}", suite.group).into());
            }
            if suite.kind == "live" {
                if suite.group != "diagnostics" || !suite.reason.as_deref().is_some_and(label) {
                    return Err(format!(
                        "suite {name}: live requires diagnostics and a nonempty reason"
                    )
                    .into());
                }
            } else if suite.kind != "frozen" {
                return Err(format!("suite {name}: invalid kind {:?}", suite.kind).into());
            }
            if suite.kind == "frozen" && suite.reason.is_some() {
                return Err(format!("suite {name}: reason is only for live diagnostics").into());
            }
            if suite.saves.is_some() && (suite.kind == "live" || !self.transitions.host_owned_saves)
            {
                return Err(format!(
                    "suite {name}: save coverage requires frozen inputs and host-owned saves"
                )
                .into());
            }
            if suite.saves.as_ref().is_some_and(|s| s.minimum_routes == 0) {
                return Err(format!("suite {name}: minimum_routes must be positive").into());
            }
            for path in [&suite.plan, &suite.pins, &suite.workspace] {
                relative(path)?;
            }
        }
        Ok(())
    }

    pub fn workspace(&self, suite: &Suite) -> PathBuf {
        self.root
            .join(&self.project.workspace)
            .join(&suite.workspace)
    }

    // Pins identify exact project-relative names. Check each component before
    // reading anything, including the manifest itself and any extra entries.
    pub(super) fn pinned_path(&self, path: &Path) -> AppResult<PathBuf> {
        relative(path)?;
        let mut full = self.root.clone();
        for component in path {
            full.push(component);
            let metadata =
                fs::symlink_metadata(&full).map_err(|e| format!("{}: {e}", full.display()))?;
            if metadata.is_symlink() {
                return Err(format!("refusing symlink in pin path: {}", full.display()).into());
            }
        }
        if !full.is_file() {
            return Err(format!("expected a pinned file: {}", full.display()).into());
        }
        Ok(full)
    }

    pub(super) fn public_plan(&self, suite: &Suite) -> AppResult<Plan> {
        Plan::load(&self.pinned_path(&suite.plan)?)
    }

    // All scopes validate every entry. Only inspect files in the requested scope.
    fn verified_pins(
        &self,
        suite: &Suite,
        check_file: impl Fn(&Path) -> bool,
    ) -> AppResult<BTreeMap<PathBuf, String>> {
        let manifest = self.pinned_path(&suite.pins)?;
        let text =
            fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
        let mut pinned = BTreeMap::new();
        for (i, line) in text.lines().enumerate() {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let (digest, name) = line
                .split_once(' ')
                .and_then(|(digest, rest)| rest.strip_prefix([' ', '*']).map(|name| (digest, name)))
                .filter(|(digest, name)| valid_digest(digest) && !name.is_empty())
                .ok_or_else(|| format!("{}:{}: invalid SHA-256 pin", manifest.display(), i + 1))?;
            let path = Path::new(name);
            if pinned.insert(path.to_owned(), digest.to_owned()).is_some() {
                return Err(format!("duplicate pin for {name}").into());
            }
            if check_file(path) {
                verify(&self.pinned_path(path)?, digest)?;
            } else {
                relative(path)?;
            }
        }
        if !pinned.contains_key(&suite.plan) {
            return Err(format!("missing SHA-256 pin for {}", suite.plan.display()).into());
        }
        Ok(pinned)
    }

    fn lock_path(&self, suite: &Suite) -> PathBuf {
        self.project
            .workspace
            .join(&suite.workspace)
            .join("lock.json")
    }

    pub fn restore_digest(&self, suite: &Suite) -> AppResult<String> {
        let lock = self.lock_path(suite);
        // The pending lock's digest is mandatory and gates publication.
        self.verified_pins(suite, |path| path != lock)?
            .remove(&lock)
            .ok_or_else(|| format!("missing SHA-256 pin for {}", lock.display()).into())
    }

    pub(super) fn check_public_pins(&self, suite: &Suite, plan: &Plan) -> AppResult<()> {
        let pinned = self.verified_pins(suite, |path| path == suite.plan)?;
        self.require_inputs(suite, plan, &pinned)
    }

    fn require_inputs(
        &self,
        suite: &Suite,
        plan: &Plan,
        pinned: &BTreeMap<PathBuf, String>,
    ) -> AppResult<()> {
        let require = |path: &Path| -> AppResult<()> {
            if !pinned.contains_key(path) {
                return Err(format!("missing SHA-256 pin for {}", path.display()).into());
            }
            Ok(())
        };
        let workspace = self.project.workspace.join(&suite.workspace);
        for case in &plan.cases {
            relative(&case.recording)?;
            if let Some(path) = &case.content {
                relative(path)?;
            }
            if suite.kind == "live" {
                require(&workspace.join(&case.recording))?;
            }
        }
        if suite.kind == "frozen" {
            require(&self.lock_path(suite))?;
        }
        Ok(())
    }

    pub fn check_pins(&self, suite: &Suite) -> AppResult<usize> {
        Ok(self.verified_suite(suite)?.0)
    }

    pub(super) fn verified_suite(&self, suite: &Suite) -> AppResult<(usize, Option<Frozen>)> {
        let pinned = self.verified_pins(suite, |_| true)?;
        let plan = Plan::load(&self.root.join(&suite.plan))?;
        self.require_inputs(suite, &plan, &pinned)?;
        if suite.kind == "frozen" {
            let lock = self.lock_path(suite);
            let frozen = Frozen::load(&self.root.join(&lock))?;
            // Compare the suite parser's canonical forms, not raw JSON: v1
            // plans may omit defaults, reorder tags or use the movie alias.
            if serde_json::to_vec(&plan)? != serde_json::to_vec(&frozen.plan)? {
                return Err(format!(
                    "{} does not match the plan in {}",
                    suite.plan.display(),
                    lock.display()
                )
                .into());
            }
            return Ok((plan.cases.len(), Some(frozen)));
        }
        Ok((plan.cases.len(), None))
    }

    pub fn reference(&self) -> AppResult<&Path> {
        let path = self
            .paths
            .reference
            .as_deref()
            .ok_or("supply an explicit local file with paths.reference")?;
        let reference = self
            .reference
            .as_ref()
            .ok_or("missing [reference] SHA-256 pin")?;
        verify(path, &reference.sha256)?;
        Ok(path)
    }

    pub fn candidate(&self) -> AppResult<&Path> {
        let path = self
            .paths
            .candidate
            .as_deref()
            .ok_or("supply an explicit local file with paths.candidate")?;
        if !path.is_file() {
            return Err(format!("candidate is not a file: {}", path.display()).into());
        }
        Ok(path)
    }
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
}

fn verify(path: &Path, digest: &str) -> AppResult<()> {
    if !path.is_file() {
        return Err(format!("expected a file: {}", path.display()).into());
    }
    let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash)?;
    let actual = format!("{:x}", hash.finalize());
    if !actual.eq_ignore_ascii_case(digest) {
        return Err(format!(
            "{}: SHA-256 mismatch: expected {digest}, got {actual}",
            path.display()
        )
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use tempfile::tempdir;

    use super::*;
    use crate::diff::suite::manifest::Pin;

    const SCAFFOLD: &str = r#"version = 1
[project]
name = "gb-port"
system = "Game Boy"
"#;
    const SUITE: &str = r#"[modes.dmg]
player = "novelty"
[suites.routes]
mode = "dmg"
group = "diagnostics"
plan = "plan.json"
workspace = "gameplay/dmg"
pins = "routes.sha256"
"#;
    const PLAN: &str = r#"{"version":1,"cases":[{"id":"one","movie":"one.rfr","goal":"demo"}]}"#;

    fn load(root: &Path, contents: &str) -> AppResult<Project> {
        let config = root.join("retroflux.toml");
        fs::write(&config, format!("{SCAFFOLD}{contents}"))?;
        Project::load(Some(&config), None)
    }

    #[test]
    fn nearest_scaffold_does_not_authorize_local_paths() -> AppResult<()> {
        let dir = tempdir()?;
        let root = dir.path().canonicalize()?;
        let nested = root.join("port/src");
        fs::create_dir_all(&nested)?;
        fs::write(root.join("retroflux.toml"), "invalid")?;
        let port = root.join("port");
        fs::write(
            port.join("retroflux.local.toml"),
            "[paths]\ncandidate='core'",
        )?;
        let project = load(&port, "")?;
        assert_eq!(discover(&nested)?, port.join("retroflux.toml"));
        assert_eq!(project.root, port);
        assert_eq!(project.project.workspace, Path::new(".retroflux"));
        assert!(project.suites.is_empty() && project.modes.is_empty());
        assert!(project.candidate().is_err() && project.reference().is_err());
        Ok(())
    }

    #[test]
    fn local_paths_use_project_root_and_reference_is_rechecked() -> AppResult<()> {
        let dir = tempdir()?;
        let root = dir.path().canonicalize()?;
        let core = root.join("core");
        fs::write(&core, b"abc")?;
        load(
            &root,
            "[reference]\nname='known-core'\nsha256='ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad'",
        )?;
        let config = root.join("retroflux.toml");
        let local = root.join("private/local.toml");
        fs::create_dir(root.join("private"))?;
        fs::write(
            &local,
            "[paths]\nreference='core'\ncandidate='core'\ncontent='/private/content'",
        )?;
        let project = Project::load(Some(&config), Some(&local))?;
        assert_eq!(project.candidate()?, core);
        assert_eq!(project.reference()?, core);
        assert_eq!(
            project.paths.content.as_deref(),
            Some(Path::new("/private/content"))
        );
        fs::write(&core, b"changed")?;
        assert!(project.reference().is_err());
        fs::write(&local, "[paths]\ncommand='build'")?;
        assert!(Project::load(Some(&config), Some(&local)).is_err());
        Ok(())
    }

    #[test]
    fn rejects_unsafe_or_unsupported_configuration() -> AppResult<()> {
        let dir = tempdir()?;
        for bad in [
            "[paths]\ncandidate='core'".into(),
            "[reference]\nname='test'\nsha256='abc'".into(),
            "workspace='../elsewhere'".into(),
            "[reference]\nname='../bad'\nsha256='0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef'".into(),
            "[modes.'..']".into(),
            "[modes.dmg]\npresets='/tmp/plan.json'".into(),
            SUITE.replace("mode = \"dmg\"", "mode = 'missing'"),
            SUITE.replace("gameplay/dmg", "gameplay/../other"),
            format!("{SUITE}[suites.routes.comparison]\nvideo=true"),
            format!("{SUITE}kind='live'\nreason=' '"),
            format!("{SUITE}kind='live'\nreason='clock'").replace("diagnostics", "acceptance"),
        ] {
            assert!(load(dir.path(), &bad).is_err(), "accepted {bad}");
        }
        Ok(())
    }

    fn pins(project: &Project, files: &[&str]) -> AppResult<()> {
        let mut lines = String::new();
        for file in files {
            let digest = Sha256::digest(fs::read(project.root.join(file))?);
            lines.push_str(&format!("{digest:x}  {file}\n"));
        }
        fs::write(project.root.join("routes.sha256"), lines)?;
        Ok(())
    }

    #[test]
    fn frozen_requires_exact_lock_and_matching_decoded_plan() -> AppResult<()> {
        let dir = tempdir()?;
        let project = load(dir.path(), SUITE)?;
        let suite = &project.suites["routes"];
        assert_eq!(suite.kind, "frozen");
        let workspace = project.workspace(suite);
        fs::create_dir_all(&workspace)?;
        let plan = project.root.join(&suite.plan);
        fs::write(&plan, PLAN)?;
        let pin = Pin {
            recording_checksum: "abc".into(),
            content: "rom".into(),
            frames: 1,
            shutdown: false,
            options: BTreeMap::new(),
            observations: vec![],
        };
        let lock = ".retroflux/gameplay/dmg/lock.json";
        Frozen::publish(
            Plan::load(&plan)?,
            "core".into(),
            BTreeMap::from([("one".into(), pin)]),
            &workspace.join("lock.json"),
            None,
        )?;
        fs::copy(workspace.join("lock.json"), project.root.join("lock.json"))?;
        pins(&project, &["plan.json", "lock.json"])?;
        assert!(project.check_pins(suite).is_err());
        pins(&project, &[lock])?;
        assert!(project.check_pins(suite).is_err());
        pins(&project, &["plan.json", lock])?;
        project.check_pins(suite)?;
        fs::write(&plan, PLAN.replace("demo", "different"))?;
        pins(&project, &["plan.json", lock])?;
        assert!(
            project
                .check_pins(suite)
                .unwrap_err()
                .to_string()
                .contains("does not match")
        );
        Ok(())
    }

    #[test]
    fn live_pins_cover_every_recording_and_cannot_follow_links() -> AppResult<()> {
        let dir = tempdir()?;
        let project = load(dir.path(), &format!("{SUITE}kind='live'\nreason='clock'"))?;
        let suite = &project.suites["routes"];
        let workspace = project.workspace(suite);
        fs::create_dir_all(&workspace)?;
        fs::write(
            project.root.join(&suite.plan),
            r#"{"version":1,"cases":[{"id":"one","movie":"one.rfr","goal":"a"},{"id":"two","recording":"two.rfr","goal":"b"}]}"#,
        )?;
        let one = ".retroflux/gameplay/dmg/one.rfr";
        let two = ".retroflux/gameplay/dmg/two.rfr";
        fs::write(workspace.join("one.rfr"), "one")?;
        fs::write(workspace.join("two.rfr"), "two")?;
        pins(&project, &["plan.json", one])?;
        assert!(project.check_pins(suite).is_err());
        pins(&project, &["plan.json", one, two])?;
        project.check_pins(suite)?;
        let manifest = project.root.join(&suite.pins);
        let valid = fs::read_to_string(&manifest)?;
        for invalid in [
            "bad checksum".to_owned(),
            format!("{:064}  ../outside", 0),
            valid.clone(),
        ] {
            fs::write(&manifest, format!("{valid}{invalid}"))?;
            assert!(project.check_pins(suite).is_err());
        }
        fs::write(&manifest, valid)?;
        fs::write(workspace.join("two.rfr"), "edited")?;
        assert!(project.check_pins(suite).is_err());
        let outside = tempdir()?;
        fs::write(outside.path().join("two"), "two")?;
        fs::remove_file(workspace.join("two.rfr"))?;
        symlink(outside.path().join("two"), workspace.join("two.rfr"))?;
        assert!(project.check_pins(suite).is_err());
        Ok(())
    }
}
