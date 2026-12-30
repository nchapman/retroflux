//! Consume trusted, private Lab workload exports. Use [`read_checked`] for v2.
//! Lab verifies the locks; this module checks the selection and revalidates
//! files at open time, before returning inputs for native execution.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use retroflux_recording::{Frame, Replay, content_id};
use retroflux_sdk::{CoreError, MAX_FIRMWARE_BYTES, PathContent, valid_firmware_name};
use serde::Deserialize;

/// Caller budgets, in bytes except for the aggregate input step count.
#[derive(Clone, Copy)]
pub struct Limits {
    pub max_json: u64,
    /// Per on-disk file, including recordings and archives.
    pub max_file: u64,
    /// Per in-memory content image, after archive expansion. CHDs use max_file.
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

/// Verified native load input. Keep path-backed files stable until the core
/// is finished with them. Never include paths or bytes in public reports.
pub enum CheckedContent {
    None,
    /// Ordinary bytes or the exact selected member of an archive.
    Bytes(Vec<u8>),
    IntactZip(Vec<u8>),
    Chd(PathBuf),
}

/// One verified boot. Apply the indicated controller policy before playback.
pub struct Checked {
    pub content: CheckedContent,
    pub firmware: BTreeMap<String, Vec<u8>>,
    pub single_pad: bool,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    None,
    Bytes,
    Member,
    IntactZip,
    Chd,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Native {
    kind: Kind,
    single_pad: bool,
    firmware: Vec<Firmware>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Firmware {
    name: String,
    path: PathBuf,
    pin: Pin,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    size: u64,
    blake3: String,
}

// Absent on v1; explicit null isn't valid on either schema.
fn native<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<Native>, D::Error> {
    Native::deserialize(input).map(Some)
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
    #[serde(deserialize_with = "Option::deserialize")]
    content: Option<PathBuf>,
    #[serde(default, deserialize_with = "native")]
    native: Option<Native>,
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
    parse(input, project, limits, "retroflux.workload.v1", accept)
}

/// Read only v2. As in [`read_with_options`], explicitly accept supported
/// candidate overrides (e.g. `|r| r.candidate_options.is_empty()`).
pub fn read_checked(
    input: impl Read,
    project: &str,
    limits: Limits,
    accept: impl Fn(&Route) -> bool,
) -> Result<Vec<Route>, CoreError> {
    parse(input, project, limits, "retroflux.workload.v2", accept)
}

fn parse(
    input: impl Read,
    project: &str,
    limits: Limits,
    schema: &str,
    accept: impl Fn(&Route) -> bool,
) -> Result<Vec<Route>, CoreError> {
    let mut export: Export = serde_json::from_slice(&bounded(input, limits.max_json)?)
        .map_err(|e| format!("invalid workload JSON at {}:{}", e.line(), e.column()))?;
    if export.schema != schema || export.project != project || project.is_empty() {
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
        if row.native.is_some() != (schema == "retroflux.workload.v2") {
            return Err("workload row does not match schema".into());
        }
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

fn valid_digest(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Native {
    fn validate_firmware(&self, max_file: u64) -> Result<(), CoreError> {
        let mut names = BTreeSet::new();
        let mut remaining = MAX_FIRMWARE_BYTES as u64;
        for file in &self.firmware {
            if !valid_firmware_name(&file.name)
                || !names.insert(file.name.to_ascii_lowercase())
                || !valid_path(&file.path)
                || !(1..=remaining.min(max_file)).contains(&file.pin.size)
                || !valid_digest(&file.pin.blake3)
            {
                return Err("invalid workload firmware".into());
            }
            remaining -= file.pin.size;
        }
        Ok(())
    }

    fn load_firmware(&self) -> Result<BTreeMap<String, Vec<u8>>, CoreError> {
        let mut files = BTreeMap::new();
        for file in &self.firmware {
            check_file(&file.path, file.pin.size)?;
            let bytes = bounded(File::open(&file.path)?, file.pin.size)?;
            if bytes.len() as u64 != file.pin.size
                || blake3::hash(&bytes).to_string() != file.pin.blake3
            {
                return Err("firmware differs from workload".into());
            }
            files.insert(file.name.clone(), bytes);
        }
        Ok(files)
    }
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
            if !valid_digest(hash) {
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
        if self.content.as_ref().is_some_and(|path| !valid_path(path))
            || !valid_path(&self.recording)
        {
            return Err("expected absolute workload file paths".into());
        }
        let ext = |kind: &str| {
            self.content
                .as_ref()
                .and_then(|path| path.extension())
                .is_some_and(|ext| ext.eq_ignore_ascii_case(kind))
        };
        let archive = ext("zip") || ext("7z") || ext("zst");
        let member = self.zip_member.is_some();
        let valid = if let Some(native) = &self.native {
            native.validate_firmware(self.max_file)?;
            match native.kind {
                Kind::None => self.content.is_none() && !member,
                Kind::Bytes => self.content.is_some() && !archive && !ext("chd") && !member,
                Kind::Member => archive && member,
                Kind::IntactZip => ext("zip") && !member,
                Kind::Chd => ext("chd") && !member,
            }
        } else {
            self.content.is_some() && archive == member
        };
        if !valid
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
        self.open_member(|path, _, _| resolve_archive(path))
    }

    /// Open a cartridge workload (v1), giving the resolver the verified name
    /// and maximum expanded size. Plain images bypass the resolver.
    pub fn open_member(
        &self,
        resolve: impl FnOnce(&Path, &str, u64) -> io::Result<(String, Vec<u8>)>,
    ) -> Result<(Vec<u8>, Replay), CoreError> {
        if self.native.is_some() {
            return Err("use open_checked for workload v2".into());
        }
        check_file(&self.recording, self.max_file)?;
        let bytes = self.bytes(resolve)?;
        let replay = self.replay(content_id(Some(bytes.as_slice()))?, false)?;
        Ok((bytes, replay))
    }

    fn bytes(
        &self,
        resolve: impl FnOnce(&Path, &str, u64) -> io::Result<(String, Vec<u8>)>,
    ) -> Result<Vec<u8>, CoreError> {
        let path = self.content.as_deref().ok_or("missing workload content")?;
        check_file(path, self.max_file)?;
        if let Some(expected) = &self.zip_member {
            let (member, bytes) = resolve(path, expected, self.max_content)
                .map_err(|_| "cannot resolve workload archive")?;
            if member != *expected || !(1..=self.max_content).contains(&(bytes.len() as u64)) {
                return Err("unexpected workload archive member or size".into());
            }
            Ok(bytes)
        } else {
            bounded(File::open(path)?, self.max_content.min(self.max_file))
        }
    }

    fn replay(&self, id: [u8; 32], single_pad: bool) -> Result<Replay, CoreError> {
        if blake3::Hash::from(id).to_string() != self.content_id {
            return Err("content differs from workload".into());
        }
        let replay =
            Replay::open(&self.recording).map_err(|_| "cannot verify workload recording")?;
        replay.check_controllers(single_pad)?;
        replay.check_content(id)?;
        if replay.encoding() != self.encoding
            || replay.frames() != self.frames
            || blake3::Hash::from(replay.checksum()).to_string() != self.recording_checksum
        {
            return Err("recording differs from workload".into());
        }
        Ok(replay)
    }

    /// Like [`Self::open`], but decode all players and analog axes into memory
    /// before execution. Drop one route's inputs before loading the next.
    pub fn load(
        &self,
        resolve_archive: impl FnOnce(&Path) -> io::Result<(String, Vec<u8>)>,
    ) -> Result<(Vec<u8>, Vec<Frame>), CoreError> {
        self.load_member(|path, _, _| resolve_archive(path))
    }

    /// Like [`Self::open_member`], but preload all controller frames.
    pub fn load_member(
        &self,
        resolve: impl FnOnce(&Path, &str, u64) -> io::Result<(String, Vec<u8>)>,
    ) -> Result<(Vec<u8>, Vec<Frame>), CoreError> {
        let (content, replay) = self.open_member(resolve)?;
        Ok((content, decode(replay)?))
    }

    /// Verify all v2 inputs and return a replay positioned at step zero. The
    /// resolver must safely extract the requested member within the given
    /// expanded byte limit. It is never called for intact ZIPs or CHDs.
    pub fn open_checked(
        &self,
        resolve: impl FnOnce(&Path, &str, u64) -> io::Result<(String, Vec<u8>)>,
    ) -> Result<(Checked, Replay), CoreError> {
        let native = self.native.as_ref().ok_or("expected workload v2")?;
        check_file(&self.recording, self.max_file)?;
        let (content, id) = match native.kind {
            Kind::None => (CheckedContent::None, content_id(None::<File>)?),
            Kind::Chd => {
                let path = self.content.as_ref().ok_or("missing workload CHD")?;
                check_file(path, self.max_file)?;
                let file = File::open(path)?;
                let size = file.metadata()?.len();
                if !(1..=self.max_file).contains(&size) {
                    return Err("CHD exceeds workload byte budget".into());
                }
                let mut image = PathContent {
                    file,
                    size,
                    source: path.clone(),
                };
                let id = image.content_id()?;
                (CheckedContent::Chd(image.source), id)
            }
            Kind::Bytes | Kind::Member | Kind::IntactZip => {
                let bytes = self.bytes(resolve)?;
                let id = content_id(Some(bytes.as_slice()))?;
                let content = if native.kind == Kind::IntactZip {
                    CheckedContent::IntactZip(bytes)
                } else {
                    CheckedContent::Bytes(bytes)
                };
                (content, id)
            }
        };
        let replay = self.replay(id, native.single_pad)?;
        let firmware = native.load_firmware()?;
        Ok((
            Checked {
                content,
                firmware,
                single_pad: native.single_pad,
            },
            replay,
        ))
    }

    /// Like [`Self::open_checked`], but preload the full recording.
    pub fn load_checked(
        &self,
        resolve: impl FnOnce(&Path, &str, u64) -> io::Result<(String, Vec<u8>)>,
    ) -> Result<(Checked, Vec<Frame>), CoreError> {
        let (checked, replay) = self.open_checked(resolve)?;
        Ok((checked, decode(replay)?))
    }
}

fn decode(mut replay: Replay) -> Result<Vec<Frame>, CoreError> {
    let mut frames = Vec::new();
    frames.try_reserve_exact(usize::try_from(replay.frames())?)?;
    for _ in 0..replay.frames() {
        frames.push(Frame(replay.read_frame()?));
    }
    Ok(frames)
}

#[cfg(test)]
mod tests;
