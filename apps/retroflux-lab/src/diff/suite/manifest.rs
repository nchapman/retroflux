//! Local plans name data, never executable code or a decision endpoint.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use super::super::{AppResult, channels, playtest::MAX_DECISIONS};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plan {
    version: u32,
    #[serde(default)]
    pub reference_options: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub firmware: crate::firmware::Pins,
    #[serde(default)]
    pub required_tags: BTreeSet<String>,
    pub cases: Vec<Case>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Case {
    pub id: String,
    #[serde(alias = "movie")]
    pub recording: PathBuf,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub single_pad: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_controllers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidate_controllers: Vec<String>,
    #[serde(default)]
    pub tags: BTreeSet<String>,
    #[serde(default)]
    pub milestones: Vec<Milestone>,
}

impl Case {
    pub(super) fn layout(&self) -> AppResult<retroflux_recording::ControllerLayout> {
        let layout = retroflux_recording::ControllerLayout {
            reference: super::super::controllers::parse(self.reference_controllers.iter())?,
            candidate: super::super::controllers::parse(self.candidate_controllers.iter())?,
        };
        if self.single_pad && !layout.is_empty() {
            return Err("single_pad conflicts with explicit controller assignments".into());
        }
        Ok(layout)
    }
}

fn default_channels() -> String {
    "video,audio,av".into()
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Milestone {
    pub frame: u64,
    pub label: String,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pin {
    #[serde(alias = "movie_checksum")]
    pub recording_checksum: String,
    pub content: String,
    pub frames: u64,
    pub shutdown: bool,
    pub options: BTreeMap<String, String>,
    pub observations: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Frozen {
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
        crate::firmware::validate(&self.firmware)?;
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
            if case.recording.as_os_str().is_empty() || case.goal.trim().is_empty() {
                return Err(format!("{id}: expected recording path and nonempty goal").into());
            }
            case.layout().map_err(|e| format!("{id}: {e}"))?;
            channels(&case.compare).map_err(|e| format!("{id}: {e}"))?;
            match (case.decisions, case.hold) {
                (None, None) if case.choices.is_empty() => (),
                (Some(1..=MAX_DECISIONS), Some(1..=60)) => (),
                _ => {
                    return Err(format!(
                        "{id}: specify both decisions (1–{MAX_DECISIONS}) and hold (1–60)"
                    )
                    .into());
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
pub(crate) struct Inspection {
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

// V1 checksums cover compact JSON, including field names and declaration order.
// Use typed legacy fields for checksums and exact pinned restoration; never
// rewrite arbitrary map keys (e.g. options named "recording").
#[derive(Serialize)]
struct LegacyPlan<'a> {
    version: u32,
    reference_options: &'a [String],
    required_tags: &'a BTreeSet<String>,
    cases: Vec<LegacyCase<'a>>,
}
#[derive(Serialize)]
struct LegacyCase<'a> {
    id: &'a str,
    movie: &'a Path,
    content: &'a Option<PathBuf>,
    goal: &'a str,
    choices: &'a [String],
    decisions: Option<u32>,
    hold: Option<u32>,
    compare: &'a str,
    fast: bool,
    tags: &'a BTreeSet<String>,
    milestones: &'a [Milestone],
}

#[derive(Serialize)]
struct LegacyFrozen<'a> {
    plan: LegacyPlan<'a>,
    reference_blake3: &'a str,
    expected: BTreeMap<&'a String, LegacyPin<'a>>,
    checksum: String,
}

#[derive(Serialize)]
struct LegacyPin<'a> {
    movie_checksum: &'a str,
    content: &'a str,
    frames: u64,
    shutdown: bool,
    options: &'a BTreeMap<String, String>,
    observations: &'a [String],
}

impl Pin {
    pub(super) fn matches_recording(&self, recording: &retroflux_recording::Replay) -> bool {
        self.frames == recording.frames()
            && self.recording_checksum == blake3::Hash::from(recording.checksum()).to_string()
            && self.content == blake3::Hash::from(recording.content()).to_string()
    }

    fn legacy(&self) -> LegacyPin<'_> {
        LegacyPin {
            movie_checksum: &self.recording_checksum,
            content: &self.content,
            frames: self.frames,
            shutdown: self.shutdown,
            options: &self.options,
            observations: &self.observations,
        }
    }

    pub fn review_id(&self, case: &Case, firmware: &crate::firmware::Pins) -> AppResult<String> {
        // Keep inspection evidence valid across the field rename.
        let evidence = (&case.id, &case.compare, self.legacy());
        let bytes = if firmware.is_empty() {
            serde_json::to_vec(&evidence)?
        } else {
            serde_json::to_vec(&(evidence, firmware))?
        };
        Ok(blake3::hash(&bytes).to_string())
    }
}

impl Frozen {
    // Detect accidental edits, including removing cases or changing options.
    // Like the recording checksum, this is not a signature or a trust boundary.
    fn checksum(&self) -> AppResult<String> {
        let bytes = serde_json::to_vec(&(&self.plan, &self.reference_blake3, &self.expected))?;
        Ok(blake3::hash(&bytes).to_string())
    }

    fn legacy(&self) -> AppResult<LegacyFrozen<'_>> {
        // Legacy encoding has no firmware field. Never let it validate or
        // publish a lock whose checksum would silently omit the pins.
        if !self.plan.firmware.is_empty() {
            return Err(
                "cannot encode firmware pins in a legacy lock; check the lock checksum".into(),
            );
        }
        if self.plan.cases.iter().any(|case| {
            case.single_pad
                || !case.reference_controllers.is_empty()
                || !case.candidate_controllers.is_empty()
        }) {
            return Err(
                "cannot encode controller pins in a legacy lock; check the lock checksum".into(),
            );
        }
        let plan = LegacyPlan {
            version: self.plan.version,
            reference_options: &self.plan.reference_options,
            required_tags: &self.plan.required_tags,
            cases: self
                .plan
                .cases
                .iter()
                .map(|case| LegacyCase {
                    id: &case.id,
                    movie: &case.recording,
                    content: &case.content,
                    goal: &case.goal,
                    choices: &case.choices,
                    decisions: case.decisions,
                    hold: case.hold,
                    compare: &case.compare,
                    fast: case.fast,
                    tags: &case.tags,
                    milestones: &case.milestones,
                })
                .collect(),
        };
        let expected: BTreeMap<_, _> = self
            .expected
            .iter()
            .map(|(id, pin)| (id, pin.legacy()))
            .collect();
        let bytes = serde_json::to_vec(&(&plan, &self.reference_blake3, &expected))?;
        Ok(LegacyFrozen {
            plan,
            reference_blake3: &self.reference_blake3,
            expected,
            checksum: blake3::hash(&bytes).to_string(),
        })
    }

    pub fn load(path: &Path) -> AppResult<Self> {
        let frozen: Self = read(path)?;
        frozen.plan.validate()?;
        if (frozen.checksum != frozen.checksum()? && frozen.checksum != frozen.legacy()?.checksum)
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
        expected_sha256: Option<&str>,
    ) -> AppResult<String> {
        let mut frozen = Self {
            plan,
            reference_blake3,
            expected,
            checksum: String::new(),
        };
        frozen.checksum = frozen.checksum()?;
        if publish_if_approved(&frozen, path, expected_sha256)? {
            return Ok(frozen.checksum);
        }
        let legacy = frozen.legacy()?;
        if publish_if_approved(&legacy, path, expected_sha256)? {
            return Ok(legacy.checksum);
        }
        Err("lock SHA-256 mismatch in both current and legacy formats; no lock published".into())
    }
}

fn publish_if_approved(
    lock: &impl Serialize,
    path: &Path,
    expected: Option<&str>,
) -> AppResult<bool> {
    use sha2::{Digest, Sha256};
    use std::io::Seek;

    let mut file = NamedTempFile::new_in(parent(path))?;
    serde_json::to_writer_pretty(&mut file, lock)?;
    writeln!(file)?;
    file.flush()?;
    if let Some(expected) = expected {
        file.rewind()?;
        let mut hash = Sha256::new();
        std::io::copy(&mut file, &mut hash)?;
        if !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected) {
            return Ok(false);
        }
    }
    file.persist_noclobber(path)?;
    Ok(true)
}

pub(super) fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_lock_verifies_original_bytes_and_round_trips_with_canonical_keys() {
        // Compact v1 checksum input, including the original struct field order.
        // User-defined ids and options that resemble field names must stay intact.
        let plan = r#"{"version":1,"reference_options":[],"required_tags":[],"cases":[{"id":"recording","movie":"demo.rfm","content":null,"goal":"test","choices":[],"decisions":null,"hold":null,"compare":"video","fast":false,"tags":[],"milestones":[]}]}"#;
        let pin = r#"{"movie_checksum":"abc","content":"id","frames":1,"shutdown":false,"options":{"recording_checksum":"x"},"observations":[]}"#;
        let expected = format!(r#"{{"recording":{pin}}}"#);
        let bytes = format!(r#"[{plan},"build",{expected}]"#);
        let checksum = blake3::hash(bytes.as_bytes());
        let file = NamedTempFile::new().unwrap();
        let lock = format!(
            r#"{{"plan":{plan},"reference_blake3":"build","expected":{expected},"checksum":"{checksum}"}}"#
        );
        std::fs::write(file.path(), lock).unwrap();
        let frozen = Frozen::load(file.path()).unwrap();
        assert_eq!(frozen.checksum, checksum.to_string());
        let mut canonical = serde_json::to_value(frozen).unwrap();
        assert_eq!(canonical["plan"]["cases"][0]["recording"], "demo.rfm");
        assert_eq!(
            canonical["expected"]["recording"]["recording_checksum"],
            "abc"
        );
        std::fs::write(file.path(), canonical.to_string()).unwrap();
        Frozen::load(file.path()).unwrap();
        let mut injected = canonical.clone();
        injected["plan"]["firmware"] =
            serde_json::json!({"boot.bin": {"size": 1, "blake3": blake3::hash(&[1]).to_string()}});
        std::fs::write(file.path(), injected.to_string()).unwrap();
        assert!(Frozen::load(file.path()).is_err());
        canonical["expected"]["recording"]["recording_checksum"] = "xyz".into();
        std::fs::write(file.path(), canonical.to_string()).unwrap();
        assert!(Frozen::load(file.path()).is_err());
    }
}
