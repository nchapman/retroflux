//! Consume trusted, private Lab workload v1 exports for cartridge-based cores.
//! Lab verifies the locks; this module checks the selection and revalidates
//! each pair of files before returning bytes for native execution.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use retroflux_recording::{Frame, Replay, content_id};
use retroflux_sdk::CoreError;
use serde::Deserialize;

/// Caller budgets, in bytes except for the aggregate input step count.
#[derive(Clone, Copy)]
pub struct Limits {
    pub max_json: u64,
    /// Per on-disk file, including recordings and archives.
    pub max_file: u64,
    /// Per cartridge, after archive expansion.
    pub max_content: u64,
    pub max_frames: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    schema: String,
    project: String,
    cases: Vec<Route>,
}

/// One input pair. Paths and archive names are private; report `suite` and `id`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub suite: String,
    pub group: String,
    pub mode: String,
    pub id: String,
    pub content_id: String,
    pub encoding: String,
    pub recording_checksum: String,
    pub frames: u64,
    pub candidate_options: Vec<String>,
    /// Reference provenance only. Never apply these to the candidate.
    pub reference_options: BTreeMap<String, String>,
    content: PathBuf,
    recording: PathBuf,
    #[serde(deserialize_with = "Option::deserialize")]
    // Workload v1 uses this key for ZIP, 7z and .zst members.
    zip_member: Option<String>,
    #[serde(skip)]
    max_file: u64,
    #[serde(skip)]
    max_content: u64,
}

fn bounded(reader: impl Read, limit: u64) -> Result<Vec<u8>, CoreError> {
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err("workload input exceeds byte budget".into());
    }
    Ok(bytes)
}

/// Read a nonempty selection for a candidate using its defaults. For a full
/// group report also call [`require_complete`] before opening any files.
pub fn read(input: impl Read, project: &str, limits: Limits) -> Result<Vec<Route>, CoreError> {
    read_with_options(input, project, limits, |row| {
        row.candidate_options.is_empty()
    })
}

/// Like [`read`], but the caller decides which candidate overrides it can apply.
/// Returning true does not apply the overrides to a core.
pub fn read_with_options(
    input: impl Read,
    project: &str,
    limits: Limits,
    accept: impl Fn(&Route) -> bool,
) -> Result<Vec<Route>, CoreError> {
    let mut export: Export = serde_json::from_slice(&bounded(input, limits.max_json)?)
        .map_err(|e| format!("invalid workload JSON at {}:{}", e.line(), e.column()))?;
    if export.schema != "retroflux.workload.v1" || export.project != project || project.is_empty() {
        return Err("unexpected workload schema or project".into());
    }
    if export.cases.is_empty() {
        return Err("empty workload".into());
    }
    let mut keys = BTreeSet::new();
    let mut remaining = limits.max_frames;
    for row in &mut export.cases {
        row.max_file = limits.max_file;
        row.max_content = limits.max_content;
        row.validate()?;
        if !keys.insert((&row.suite, &row.id)) {
            return Err("duplicate workload route".into());
        }
        remaining = remaining
            .checked_sub(row.frames)
            .ok_or("workload exceeds frame budget")?;
        if !accept(row) {
            return Err("unsupported workload candidate options".into());
        }
    }
    Ok(export.cases)
}

/// Match exactly one public group, in any order. Each plan is a
/// `(suite, mode, plan_json)` triple, typically using `include_str!`.
pub fn require_complete(
    routes: &[Route],
    group: &str,
    plans: &[(&str, &str, &str)],
    mut max_frames: u64,
) -> Result<(), CoreError> {
    #[derive(Deserialize)]
    struct Plan {
        cases: Vec<Case>,
    }
    #[derive(Deserialize)]
    struct Case {
        id: String,
    }
    let mut expected = BTreeMap::new();
    for &(suite, mode, json) in plans {
        let plan: Plan = serde_json::from_str(json)?;
        if plan.cases.is_empty() {
            return Err("empty workload plan".into());
        }
        for case in plan.cases {
            if expected.insert((suite, case.id), mode).is_some() {
                return Err("duplicate workload plan key".into());
            }
        }
    }
    for row in routes {
        if row.group != group || expected.remove(&(&row.suite, row.id.clone())) != Some(&row.mode) {
            return Err("unexpected workload group, route or mode".into());
        }
        max_frames = max_frames
            .checked_sub(row.frames)
            .ok_or("group exceeds frame budget")?;
    }
    if routes.is_empty() || !expected.is_empty() {
        return Err("incomplete workload group".into());
    }
    Ok(())
}

fn valid_path(path: &Path) -> bool {
    path.is_absolute()
        && path.file_name().is_some()
        && !path.components().any(|part| part == Component::ParentDir)
        && !path
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .any(u8::is_ascii_control)
}

fn check_file(path: &Path, limit: u64) -> Result<(), CoreError> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() || !(1..=limit).contains(&meta.len()) {
        return Err("expected nonempty regular file within workload byte budget".into());
    }
    Ok(())
}

impl Route {
    fn validate(&self) -> Result<(), CoreError> {
        for key in [&self.suite, &self.group, &self.mode] {
            if !key.starts_with(|c: char| c.is_ascii_alphanumeric()) {
                return Err("invalid workload name".into());
            }
        }
        for key in [&self.suite, &self.group, &self.mode, &self.id] {
            if key.is_empty()
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            {
                return Err("invalid workload key".into());
            }
        }
        if self.frames == 0 || !matches!(self.encoding.as_str(), "raw" | "zstd") {
            return Err("invalid workload recording metadata".into());
        }
        for hash in [&self.content_id, &self.recording_checksum] {
            if hash.len() != 64
                || !hash
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            {
                return Err("invalid workload digest".into());
            }
        }
        let mut keys = BTreeSet::new();
        for option in &self.candidate_options {
            let valid = option.split_once('=').is_some_and(|(key, value)| {
                !key.trim().is_empty() && !value.trim().is_empty() && keys.insert(key)
            });
            if !valid || option.chars().any(char::is_control) {
                return Err("expected unique KEY=VALUE candidate options".into());
            }
        }
        if !valid_path(&self.content) || !valid_path(&self.recording) {
            return Err("expected absolute workload file paths".into());
        }
        let archive = self.content.extension().is_some_and(|ext| {
            ["zip", "7z", "zst"]
                .iter()
                .any(|kind| ext.eq_ignore_ascii_case(kind))
        });
        if archive != self.zip_member.is_some()
            || self.zip_member.as_ref().is_some_and(|name| {
                name.is_empty()
                    || name.starts_with('/')
                    || name.ends_with('/')
                    || name.contains(['\\', ':', '\0'])
                    || name.split('/').any(|p| p == "..")
            })
        {
            return Err("invalid workload archive member".into());
        }
        Ok(())
    }

    /// Verify content and the entire recording. The returned replay starts at
    /// step zero. The resolver must safely select one member using Lab's policy
    /// and bound decompression itself; we check its returned name and bytes.
    pub fn open(
        &self,
        resolve_archive: impl FnOnce(&Path) -> io::Result<(String, Vec<u8>)>,
    ) -> Result<(Vec<u8>, Replay), CoreError> {
        check_file(&self.recording, self.max_file)?;
        check_file(&self.content, self.max_file)?;
        let content = if let Some(expected) = &self.zip_member {
            let (member, bytes) =
                resolve_archive(&self.content).map_err(|_| "cannot resolve workload archive")?;
            if member != *expected || !(1..=self.max_content).contains(&(bytes.len() as u64)) {
                return Err("unexpected workload archive member or size".into());
            }
            bytes
        } else {
            bounded(
                File::open(&self.content)?,
                self.max_content.min(self.max_file),
            )?
        };
        let id = content_id(Some(content.as_slice()))?;
        if blake3::Hash::from(id).to_string() != self.content_id {
            return Err("content differs from workload".into());
        }
        let replay =
            Replay::open(&self.recording).map_err(|_| "cannot verify workload recording")?;
        replay.check_controllers(false)?;
        replay.check_content(id)?;
        if replay.encoding() != self.encoding
            || replay.frames() != self.frames
            || blake3::Hash::from(replay.checksum()).to_string() != self.recording_checksum
        {
            return Err("recording differs from workload".into());
        }
        Ok((content, replay))
    }

    /// Like [`Self::open`], but decode all players and analog axes into memory
    /// before execution. Drop one route's inputs before loading the next.
    pub fn load(
        &self,
        resolve_archive: impl FnOnce(&Path) -> io::Result<(String, Vec<u8>)>,
    ) -> Result<(Vec<u8>, Vec<Frame>), CoreError> {
        let (content, mut replay) = self.open(resolve_archive)?;
        let mut frames = Vec::new();
        frames.try_reserve_exact(usize::try_from(replay.frames())?)?;
        for _ in 0..replay.frames() {
            frames.push(Frame(replay.read_frame()?));
        }
        Ok((content, frames))
    }
}

#[cfg(test)]
mod tests;
