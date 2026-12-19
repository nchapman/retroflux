//! Native profile analysis. Profiles describe public identifiers, not local files.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize, de};
use serde_json::Value;

mod stats;
#[cfg(test)]
mod tests;

const MAX_SAFE: u64 = (1 << 53) - 1;
/// Maximum capture size per side, including counter and timing arrays.
pub const MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    schema: String,
    project: String,
    revision: String,
    toolchain: String,
    pairing: Option<String>,
    pair_id: Option<String>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    content_id: String,
    recording_checksum: String,
    digest: String,
    first: u64,
    trials: Vec<Vec<u64>>,
    #[serde(default, deserialize_with = "counters")]
    counters: Counters,
    #[serde(default)]
    stacks: Vec<Stack>,
}

type Counters = BTreeMap<String, Vec<u64>>;

// The default map deserializer silently keeps the last occurrence of a key.
fn counters<'de, D: de::Deserializer<'de>>(input: D) -> Result<Counters, D::Error> {
    struct Unique;
    impl<'de> de::Visitor<'de> for Unique {
        type Value = Counters;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map of distinct counters")
        }

        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Counters, A::Error> {
            let mut series = Counters::new();
            while let Some((key, values)) = map.next_entry()? {
                if series.len() == 768 || series.insert(key, values).is_some() {
                    return Err(de::Error::custom("expected at most 768 distinct counters"));
                }
            }
            Ok(series)
        }
    }
    input.deserialize_map(Unique)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Stack {
    count: u64,
    frames: Vec<String>,
}

// Keep the large counter matrices as packed integers through serialization.
// Field order mirrors the original sorted JSON objects for byte-stable output.
#[derive(Serialize)]
struct Report {
    #[serde(skip_serializing_if = "Option::is_none")]
    base: Option<String>,
    cases: Vec<CaseReport>,
    project: String,
    revision: String,
    schema: &'static str,
    toolchain: String,
}

#[derive(Serialize)]
struct CaseReport {
    #[serde(skip_serializing_if = "Option::is_none")]
    comparison: Option<Value>,
    content_id: String,
    counters: Counters,
    digest: String,
    first: u64,
    name: String,
    ns: Value,
    recording_checksum: String,
    stacks: Vec<Stack>,
    stats: Value,
    trial_count: usize,
}

/// Analyze a v1 profile (up to 32 MiB per revision). Compare only explicitly
/// paired captures with identical ordered workloads, toolchains and intervals.
/// A matching digest verifies repeatability, not emulator correctness.
///
/// Frame medians summarize the timeline, but comparisons use whole paired
/// trials as independent observations. Percentiles use nearest rank; the
/// slowest window is the earliest maximum sum over 60 consecutive frame
/// medians (all frames for shorter captures). Change is the median percent
/// difference from the corresponding base trial total. A verdict requires
/// the exact 95% sign-test interval entirely beyond ±2%. Below six pairs,
/// bounds show the observed range only and the verdict is inconclusive.
pub fn analyze(input: &[u8], base: Option<&[u8]>) -> Result<Value, String> {
    serde_json::to_value(build(input, base)?).map_err(|err| err.to_string())
}

/// Produce both Lab artifacts without expanding each counter into a JSON
/// value or serializing the same report twice.
pub fn render(input: &[u8], base: Option<&[u8]>) -> Result<(String, String), String> {
    let json = serde_json::to_string(&build(input, base)?).map_err(|err| err.to_string())?;
    let page = embed(&json);
    Ok((json, page))
}

fn build(input: &[u8], base: Option<&[u8]>) -> Result<Report, String> {
    let profile = parse(input)?;
    let base = base.map(parse).transpose()?;

    if let Some(base) = &base {
        if profile.pairing.is_none()
            || profile.pair_id.is_none()
            || profile.pair_id != base.pair_id
            || profile.pairing != base.pairing
        {
            return Err(
                "comparison requires ab-ba pairing and matching pair_id on both profiles".into(),
            );
        }
        if profile.project != base.project
            || profile.toolchain != base.toolchain
            || profile.cases.len() != base.cases.len()
        {
            return Err("project, toolchain and case list must match".into());
        }
    }
    let mut cases = Vec::with_capacity(profile.cases.len());
    for (i, case) in profile.cases.into_iter().enumerate() {
        let (ns, stats) = stats::timeline(&case)?;
        let comparison = if let Some(base) = &base {
            let other = &base.cases[i];
            if case.name != other.name
                || case.content_id != other.content_id
                || case.recording_checksum != other.recording_checksum
                || case.digest != other.digest
            {
                return Err(format!("case {}: identity or digest mismatch", i + 1));
            }
            if case.first != other.first
                || case.trials[0].len() != other.trials[0].len()
                || case.trials.len() != other.trials.len()
                || case.trials.len() < 2
            {
                return Err(format!(
                    "case {}: expected matching intervals and at least two paired trials",
                    i + 1
                ));
            }
            let mut comparison = stats::compare(&case, other)?;
            (comparison["base_ns"], comparison["base_stats"]) = stats::timeline(other)?;
            Some(comparison)
        } else {
            None
        };
        cases.push(CaseReport {
            comparison,
            content_id: case.content_id,
            counters: case.counters,
            digest: case.digest,
            first: case.first,
            name: case.name,
            ns,
            recording_checksum: case.recording_checksum,
            stacks: case.stacks,
            stats,
            trial_count: case.trials.len(),
        });
    }
    Ok(Report {
        base: base.map(|b| b.revision),
        cases,
        project: profile.project,
        revision: profile.revision,
        schema: "retroflux.profile-report.v1",
        toolchain: profile.toolchain,
    })
}

/// Render a report returned by [`analyze`] for offline inspection.
pub fn html(report: &Value) -> String {
    embed(&report.to_string())
}

fn embed(json: &str) -> String {
    // Script elements use raw text even with application/json. Never let a
    // symbol, compiler string or case name close the inline data element.
    let template = include_str!("report.html");
    let (head, tail) = template.split_once("__PROFILE_DATA__").unwrap();
    let mut page = String::with_capacity(template.len() + json.len());
    page.push_str(head);
    let mut start = 0;
    for (i, ch) in json.match_indices(['&', '<', '>']) {
        page.push_str(&json[start..i]);
        page.push_str(match ch {
            "&" => "\\u0026",
            "<" => "\\u003c",
            _ => "\\u003e",
        });
        start = i + 1;
    }
    page.push_str(&json[start..]);
    page.push_str(tail);
    page
}

fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn label(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 512
        && !value.contains(['/', '\\'])
        && !value.chars().any(char::is_control)
}

fn identifier(value: &str) -> bool {
    !matches!(value, "" | "." | "..")
        && value.len() <= 128
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

fn parse(bytes: &[u8]) -> Result<Profile, String> {
    if bytes.len() > MAX_BYTES {
        return Err("profile exceeds 32 MiB".into());
    }
    // Do not echo untrusted strings (including unknown keys) into diagnostics.
    let profile: Profile = serde_json::from_slice(bytes).map_err(|e| {
        format!(
            "invalid profile at line {}, column {}",
            e.line(),
            e.column()
        )
    })?;
    if profile.schema != "retroflux.profile.v1"
        || !identifier(&profile.project)
        || !identifier(&profile.revision)
        || !label(&profile.toolchain)
    {
        return Err("invalid profile schema, project, revision or toolchain".into());
    }
    if profile.pairing.as_deref().is_some_and(|p| p != "ab-ba")
        || profile.pair_id.as_deref().is_some_and(|id| !hash(id))
    {
        return Err("invalid pairing or pair_id".into());
    }
    if !(1..=256).contains(&profile.cases.len()) {
        return Err("expected 1–256 cases".into());
    }
    let mut names = BTreeSet::new();
    for (i, case) in profile.cases.iter().enumerate() {
        if !names.insert(&case.name) {
            return Err("duplicate case name".into());
        }
        case.validate()
            .map_err(|e| format!("case {}: {e}", i + 1))?;
    }
    Ok(profile)
}

impl Case {
    fn validate(&self) -> Result<(), &'static str> {
        if self.name.len() > 256
            || !self.name.split('/').all(identifier)
            || !hash(&self.content_id)
            || !hash(&self.recording_checksum)
            || !hash(&self.digest)
        {
            return Err("invalid name, content_id, recording_checksum or digest");
        }
        if !(1..=256).contains(&self.trials.len()) {
            return Err("expected 1–256 trials");
        }
        let frames = self.trials[0].len();
        if !(1..=1_000_000).contains(&frames)
            || self.first == 0
            || self.first > MAX_SAFE - (frames as u64 - 1)
        {
            return Err("invalid first frame or interval length");
        }
        for trial in &self.trials {
            if trial.len() != frames || trial.iter().any(|&ns| ns == 0 || ns > MAX_SAFE) {
                return Err("expected equal-length trials with positive JS-safe nanoseconds");
            }
        }
        if self.counters.iter().any(|(key, series)| {
            !identifier(key) || series.len() != frames || series.iter().any(|&n| n > MAX_SAFE)
        }) {
            return Err("invalid counter name, length or count");
        }
        let mut remaining = MAX_SAFE;
        if self.stacks.len() > 100_000 {
            return Err("too many stacks");
        }
        for stack in &self.stacks {
            if !(1..=256).contains(&stack.frames.len())
                || !stack.frames.iter().all(|f| label(f))
                || stack.count == 0
                || stack.count > remaining
            {
                return Err("invalid stack path or sample count");
            }
            remaining -= stack.count;
        }
        Ok(())
    }
}
