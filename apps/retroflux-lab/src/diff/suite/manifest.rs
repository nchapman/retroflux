//! Local plans name data, never executable code or a decision endpoint.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use super::super::{AppResult, channels};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    version: u32,
    #[serde(default)]
    pub reference_options: Vec<String>,
    #[serde(default)]
    pub required_tags: BTreeSet<String>,
    pub cases: Vec<Case>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Case {
    pub id: String,
    pub movie: PathBuf,
    pub content: Option<PathBuf>,
    pub goal: String,
    #[serde(default)]
    pub choices: Vec<String>,
    pub decisions: Option<u32>,
    pub hold: Option<u32>,
    #[serde(default = "default_channels")]
    pub compare: String,
    #[serde(default)]
    pub fast: bool,
    #[serde(default)]
    pub tags: BTreeSet<String>,
    #[serde(default)]
    pub milestones: Vec<Milestone>,
}

fn default_channels() -> String {
    "video,audio,av".into()
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Milestone {
    pub frame: u64,
    pub label: String,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Pin {
    pub movie_checksum: String,
    pub content: String,
    pub frames: u64,
    pub shutdown: bool,
    pub options: BTreeMap<String, String>,
    pub observations: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Frozen {
    pub plan: Plan,
    pub reference_blake3: String,
    pub expected: BTreeMap<String, Pin>,
    pub checksum: String,
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> AppResult<T> {
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(serde_json::from_reader(BufReader::new(file))?)
}

impl Plan {
    pub fn load(path: &Path) -> AppResult<Self> {
        let plan: Self = read(path)?;
        plan.validate()?;
        Ok(plan)
    }

    fn validate(&self) -> AppResult<()> {
        if self.version != 1 || self.cases.is_empty() {
            return Err("expected suite version 1 with at least one case".into());
        }
        let mut ids = BTreeSet::new();
        for case in &self.cases {
            let id = &case.id;
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                || !ids.insert(id)
            {
                return Err(format!("invalid or duplicate case id {id:?}").into());
            }
            if case.movie.as_os_str().is_empty() || case.goal.trim().is_empty() {
                return Err(format!("{id}: expected movie path and nonempty goal").into());
            }
            channels(&case.compare).map_err(|e| format!("{id}: {e}"))?;
            match (case.decisions, case.hold) {
                (None, None) if case.choices.is_empty() => (),
                (Some(1..=128), Some(1..=60)) => (),
                _ => {
                    return Err(
                        format!("{id}: specify both decisions (1–128) and hold (1–60)").into(),
                    );
                }
            }
            if case.tags.iter().any(|tag| tag.trim().is_empty())
                || case
                    .milestones
                    .iter()
                    .any(|m| m.frame == 0 || m.label.trim().is_empty())
            {
                return Err(format!(
                    "{id}: expected nonempty tags and milestones with a positive frame and label"
                )
                .into());
            }
        }
        Ok(())
    }
}

// Read only the evidence from an inspection report. Reviewers may trim the
// plan and change annotations without having to regenerate that evidence.
#[derive(Deserialize)]
pub(super) struct Inspection {
    version: u32,
    action: String,
    reference_blake3: String,
    pub reviewed: BTreeMap<String, String>,
}

impl Inspection {
    pub fn load(path: &Path, reference_hash: &str) -> AppResult<Self> {
        let report: Self = read(path)?;
        if report.version != 1
            || report.action != "inspect"
            || report.reference_blake3 != reference_hash
        {
            return Err("expected a v1 inspection report for this reference build".into());
        }
        Ok(report)
    }
}

impl Pin {
    pub fn review_id(&self, case: &Case) -> AppResult<String> {
        let bytes = serde_json::to_vec(&(&case.id, &case.compare, self))?;
        Ok(blake3::hash(&bytes).to_string())
    }
}

impl Frozen {
    // Detect accidental edits, including removing cases or changing options.
    // Like the movie checksum, this is not a signature or a trust boundary.
    fn checksum(&self) -> AppResult<String> {
        let bytes = serde_json::to_vec(&(&self.plan, &self.reference_blake3, &self.expected))?;
        Ok(blake3::hash(&bytes).to_string())
    }

    pub fn load(path: &Path) -> AppResult<Self> {
        let frozen: Self = read(path)?;
        frozen.plan.validate()?;
        if frozen.checksum != frozen.checksum()?
            || frozen.expected.len() != frozen.plan.cases.len()
            || frozen
                .plan
                .cases
                .iter()
                .any(|case| !frozen.expected.contains_key(&case.id))
        {
            return Err("invalid or edited suite lock; review and freeze the plan again".into());
        }
        Ok(frozen)
    }

    pub fn publish(
        plan: Plan,
        reference_blake3: String,
        expected: BTreeMap<String, Pin>,
        path: &Path,
    ) -> AppResult<String> {
        let mut frozen = Self {
            plan,
            reference_blake3,
            expected,
            checksum: String::new(),
        };
        frozen.checksum = frozen.checksum()?;
        let mut file = NamedTempFile::new_in(parent(path))?;
        serde_json::to_writer_pretty(&mut file, &frozen)?;
        writeln!(file)?;
        file.flush()?;
        file.persist_noclobber(path)?;
        Ok(frozen.checksum)
    }
}

pub(super) fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
