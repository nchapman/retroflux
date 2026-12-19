//! Native profile analysis. Profiles describe public identifiers, not local files.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize, de};
use serde_json::{Value, json};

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

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    content_id: String,
    recording_checksum: String,
    digest: String,
    first: u64,
    #[serde(skip_serializing)]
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
    frames: Vec<String>,
    count: u64,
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
    let profile = parse(input)?;
    let base = base.map(parse).transpose()?;
    let mut report = json!({
        "schema": "retroflux.profile-report.v1",
        "project": profile.project,
        "revision": profile.revision,
        "toolchain": profile.toolchain,
    });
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
        report["base"] = json!(base.revision);
    }
    let mut cases = Vec::new();
    for (i, case) in profile.cases.iter().enumerate() {
        let mut output = json!(case);
        output["trial_count"] = json!(case.trials.len());
        (output["ns"], output["stats"]) = stats::timeline(case)?;
        if let Some(base) = &base {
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
            let mut comparison = stats::compare(case, other)?;
            (comparison["base_ns"], comparison["base_stats"]) = stats::timeline(other)?;
            output["comparison"] = comparison;
        }
        cases.push(output);
    }
    report["cases"] = Value::Array(cases);
    Ok(report)
}

/// Render a report returned by [`analyze`] for offline inspection.
pub fn html(report: &Value) -> String {
    let json = report.to_string();
    // Script elements use raw text even with application/json. Never let a
    // symbol, compiler string or case name close the inline data element.
    let safe = json
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    include_str!("report.html").replacen("__PROFILE_DATA__", &safe, 1)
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
