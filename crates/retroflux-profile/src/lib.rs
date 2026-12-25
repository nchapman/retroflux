//! Native profile analysis. Profiles describe public identifiers, not local files.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize, de};
use serde_json::Value;

mod breakdown;
pub use breakdown::breakdown;
mod contrast;
pub use contrast::contrast;
mod drilldown;
mod experiments;
mod insights;
mod markdown;
mod opportunities;
mod stats;
#[cfg(test)]
mod tests;
mod window_contrast;
pub use window_contrast::{render_repeats, render_windows};
mod worklist;
mod workload;

const MAX_SAFE: u64 = (1 << 53) - 1;
/// Maximum capture size per side, including counter and timing arrays.
pub const MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile<C = Case> {
    schema: String,
    project: String,
    revision: String,
    toolchain: String,
    pairing: Option<String>,
    pair_id: Option<String>,
    #[serde(default)]
    drilldowns: Vec<drilldown::Drilldown>,
    cases: Vec<C>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case<C = Counters> {
    name: String,
    content_id: String,
    recording_checksum: String,
    digest: String,
    first: u64,
    trials: Vec<Vec<u64>>,
    #[serde(default)]
    counters: C,
    #[serde(default)]
    stacks: Vec<Stack>,
}

type Counters = BTreeMap<String, Vec<u64>>;

type EncodedProfile = Profile<Case<EncodedCounters>>;

#[derive(Default)]
struct EncodedCounters(BTreeMap<String, Counter>);

enum Counter {
    Dense(Vec<u64>),
    Runs(Vec<u64>),
}

// Dispatch directly so large dense arrays never need an intermediate JSON tree.
impl<'de> Deserialize<'de> for Counter {
    fn deserialize<D: de::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Series;
        impl<'de> de::Visitor<'de> for Series {
            type Value = Counter;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a counter array or runs object")
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, seq: A) -> Result<Counter, A::Error> {
                Vec::deserialize(de::value::SeqAccessDeserializer::new(seq)).map(Counter::Dense)
            }

            fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<Counter, A::Error> {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Runs {
                    runs: Vec<u64>,
                }
                let object = Runs::deserialize(de::value::MapAccessDeserializer::new(map))?;
                Ok(Counter::Runs(object.runs))
            }
        }
        input.deserialize_any(Series)
    }
}

// The default map deserializer silently keeps the last occurrence of a key.
impl<'de> Deserialize<'de> for EncodedCounters {
    fn deserialize<D: de::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Unique;
        impl<'de> de::Visitor<'de> for Unique {
            type Value = EncodedCounters;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a map of distinct counters")
            }

            fn visit_map<A: de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<EncodedCounters, A::Error> {
                let mut series = BTreeMap::new();
                while let Some((key, values)) = map.next_entry()? {
                    if series.len() == 768 || series.insert(key, values).is_some() {
                        return Err(de::Error::custom("expected at most 768 distinct counters"));
                    }
                }
                Ok(EncodedCounters(series))
            }
        }
        input.deserialize_map(Unique)
    }
}

#[derive(Deserialize, Serialize, PartialEq)]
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
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    experiments: BTreeMap<String, experiments::Experiment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    focus_counter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    focus_lead: Option<usize>,
    opportunities: Value,
    project: String,
    revision: String,
    schema: &'static str,
    toolchain: String,
    worklist: Vec<worklist::Lead>,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_contrast: Option<window_contrast::Contrast>,
}

#[derive(Serialize)]
struct CaseReport {
    #[serde(skip_serializing_if = "Option::is_none")]
    comparison: Option<Value>,
    content_id: String,
    counters: Counters,
    digest: String,
    first: u64,
    insights: Value,
    name: String,
    ns: Value,
    recording_checksum: String,
    stacks: Vec<Stack>,
    stats: Value,
    trial_count: usize,
    workload: workload::Workload,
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
    serde_json::to_value(prepare(&[input], base, None)?).map_err(|err| err.to_string())
}

/// Produce both Lab artifacts without expanding each counter into a JSON
/// value or serializing the same report twice.
pub fn render(input: &[u8], base: Option<&[u8]>) -> Result<(String, String), String> {
    render_inputs(&[input], base)
}

/// Combine independently sampled cases for one offline investigation.
/// Paired comparisons must still use exactly one capture per side.
pub fn render_inputs(inputs: &[&[u8]], base: Option<&[u8]>) -> Result<(String, String), String> {
    let files = render_bundle(inputs, base, "report.json")?;
    Ok((files.json, files.html))
}

/// Three views of one validated analysis.
pub struct ReportFiles {
    pub json: String,
    pub html: String,
    pub markdown: String,
}

/// Produce the CLI artifacts in one pass over the captures.
/// Pass just the JSON basename for the Markdown query examples.
pub fn render_bundle(
    inputs: &[&[u8]],
    base: Option<&[u8]>,
    json_name: &str,
) -> Result<ReportFiles, String> {
    if base.is_some() && inputs.len() != 1 {
        return Err("comparison needs one capture per side".into());
    }
    render_report(prepare(inputs, base, None)?, json_name)
}

/// Pin a counter for workload selection or a window volume comparison.
pub fn render_investigation(
    inputs: &[&[u8]],
    control: Option<&[u8]>,
    counter: Option<&str>,
    json_name: &str,
) -> Result<ReportFiles, String> {
    render_investigation_with_lead(inputs, control, counter, None, json_name)
}

/// Optionally associate a work proxy with one 1-based sampled lead.
/// The association is local to this report, not a mapping across captures.
pub fn render_investigation_with_lead(
    inputs: &[&[u8]],
    control: Option<&[u8]>,
    counter: Option<&str>,
    lead: Option<usize>,
    json_name: &str,
) -> Result<ReportFiles, String> {
    if lead.is_some() && (control.is_none() || counter.is_none()) {
        return Err("--lead requires --control and --counter".into());
    }
    if let Some(other) = control {
        let [target] = inputs else {
            return Err("--control needs exactly one --input".into());
        };
        render_repeats(&[(target, other)], counter, lead, json_name)
    } else {
        render_report(prepare(inputs, None, counter)?, json_name)
    }
}

fn prepare(inputs: &[&[u8]], base: Option<&[u8]>, counter: Option<&str>) -> Result<Report, String> {
    let mut report = build(parse_set(inputs)?, base)?;
    if base.is_none() {
        let key =
            counter.or_else(|| report.opportunities["moving_counters"][0]["counter"].as_str());
        report.experiments = experiments::plans(&report.cases, key);
        if counter.is_some_and(|k| !report.experiments.contains_key(k)) {
            return Err("counter not recorded in any case".into());
        }
        report.focus_counter = key
            .filter(|k| {
                counter.is_some()
                    || report
                        .experiments
                        .get(*k)
                        .is_some_and(|p| !p.windows.is_empty())
            })
            .map(str::to_owned);
    }
    Ok(report)
}

fn render_report(report: Report, json_name: &str) -> Result<ReportFiles, String> {
    let markdown = markdown::brief(&report, json_name);
    let json = serde_json::to_string(&report).map_err(|err| err.to_string())?;
    let html = embed(&json);
    Ok(ReportFiles {
        json,
        html,
        markdown,
    })
}

fn parse_set(inputs: &[&[u8]]) -> Result<Profile, String> {
    parse_budgeted(inputs, &mut (MAX_BYTES / 2))
}

fn parse_budgeted(inputs: &[&[u8]], remaining: &mut usize) -> Result<Profile, String> {
    let (first, rest) = inputs.split_first().ok_or("missing profile")?;
    let mut combined = decode(first, remaining)?;
    let mut size = first.len();
    let mut names: BTreeSet<_> = combined.cases.iter().map(|c| c.name.clone()).collect();
    for bytes in rest {
        if bytes.len() > MAX_BYTES - size {
            return Err("combined captures exceed 32 MiB".into());
        }
        size += bytes.len();
        let part = decode(bytes, remaining)?;
        if combined.project != part.project
            || combined.revision != part.revision
            || combined.toolchain != part.toolchain
            || combined.pairing.is_some()
            || part.pairing.is_some()
            || combined.pair_id.is_some()
            || part.pair_id.is_some()
        {
            return Err(
                "combine only unpaired captures with matching project, revision and toolchain"
                    .into(),
            );
        }
        if combined.cases.len() + part.cases.len() > 256
            || part.cases.iter().any(|c| !names.insert(c.name.clone()))
        {
            return Err("expected at most 256 distinct case names across captures".into());
        }
        if combined.drilldowns != part.drilldowns {
            return Err("combined captures must declare matching counter drill-downs".into());
        }
        combined.cases.extend(part.cases);
    }
    // No repeats are materialized until the entire side fits both budgets.
    Ok(Profile {
        schema: combined.schema,
        project: combined.project,
        revision: combined.revision,
        toolchain: combined.toolchain,
        pairing: combined.pairing,
        pair_id: combined.pair_id,
        drilldowns: combined.drilldowns,
        cases: combined.cases.into_iter().map(Case::expand).collect(),
    })
}

fn build(profile: Profile, base: Option<&[u8]>) -> Result<Report, String> {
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
    let mut suite = opportunities::Suite::default();
    let mut cases = Vec::with_capacity(profile.cases.len());
    for (i, case) in profile.cases.into_iter().enumerate() {
        let times = stats::medians(&case);
        let insights = insights::inspect(&case, &times, &mut suite, None);
        let (ns, stats) = stats::timeline(case.first, times)?;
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
            (comparison["base_ns"], comparison["base_stats"]) =
                stats::timeline(other.first, stats::medians(other))?;
            Some(comparison)
        } else {
            None
        };
        cases.push(CaseReport {
            workload: workload::Workload::route(&case.counters, case.trials[0].len()),
            insights,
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
    let opportunities = drilldown::summary(suite.summary(), profile.drilldowns);
    Ok(Report {
        worklist: worklist::rank(&cases, &opportunities),
        window_contrast: None,
        experiments: BTreeMap::new(),
        focus_counter: None,
        focus_lead: None,
        opportunities,
        base: base.map(|b| b.revision),
        cases,
        project: profile.project,
        revision: profile.revision,
        schema: "retroflux.profile-report.v1",
        toolchain: profile.toolchain,
    })
}

/// Summarize shared patterns in a validated capture without emitting the
/// per-frame matrices or requiring an HTML viewer.
pub fn opportunities(inputs: &[&[u8]]) -> Result<Value, String> {
    let profile = parse_set(inputs)?;
    let mut suite = opportunities::Suite::default();
    for case in &profile.cases {
        insights::inspect(case, &stats::medians(case), &mut suite, None);
    }
    Ok(serde_json::json!({
        "schema":"retroflux.profile-opportunities.v1", "project":profile.project,
        "revision":profile.revision, "opportunities":drilldown::summary(suite.summary(), profile.drilldowns)
    }))
}

/// Inspect one route or a subinterval. Frame numbers are absolute and
/// one-based. Aggregate stacks have no frame labels, so never attribute
/// them to a smaller interval.
pub fn explain(
    input: &[u8],
    name: Option<&str>,
    first: Option<u64>,
    frames: Option<u64>,
    counter: Option<&str>,
) -> Result<Value, String> {
    let profile = parse(input)?;
    if name.is_none() && profile.cases.len() != 1 {
        return Err("choose --case with the exact capture name for a multi-case profile".into());
    }
    let mut case = profile
        .cases
        .into_iter()
        .find(|c| name.is_none_or(|n| c.name == n))
        .ok_or("unknown profile case")?;
    if counter.is_some_and(|key| !case.counters.contains_key(key)) {
        return Err("counter not recorded in this case".into());
    }
    let len = case.trials[0].len() as u64;
    let first = first.unwrap_or(case.first);
    let start = first
        .checked_sub(case.first)
        .filter(|&i| i < len)
        .ok_or("first frame outside capture")?;
    let count = frames.unwrap_or(len - start);
    if count == 0 || count > len - start {
        return Err("requested interval outside capture".into());
    }
    let workload = workload::Workload::route(&case.counters, len as usize)
        .window(&case.counters, start as usize..(start + count) as usize);
    let omitted = count != len && !case.stacks.is_empty();
    if count != len {
        case.first = first;
        case.stacks.clear();
        for series in case.trials.iter_mut().chain(case.counters.values_mut()) {
            *series = series[start as usize..(start + count) as usize].to_vec();
        }
    }
    let mut suite = opportunities::Suite::default();
    let times = stats::medians(&case);
    let mut insights = insights::inspect(&case, &times, &mut suite, counter);
    if let Some(key) = counter {
        drilldown::focus(&mut insights, &profile.drilldowns, key);
    }
    let (_, stats) = stats::timeline(first, times)?;
    Ok(serde_json::json!({
        "schema":"retroflux.profile-explanation.v1", "project":profile.project, "revision":profile.revision,
        "name":case.name, "first":first, "frames":count, "trial_count":case.trials.len(),
        "stats":stats, "insights":insights, "workload":workload, "window_excludes_stacks":omitted,
        "hotspots":suite.summary()["hotspots"]
    }))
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
    let (before, after) = tail.split_once("__SELECTION_SCRIPT__").unwrap();
    page.push_str(before);
    page.push_str(include_str!("selection.js"));
    page.push_str(after);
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
    parse_set(&[bytes])
}

fn decode(bytes: &[u8], remaining: &mut usize) -> Result<EncodedProfile, String> {
    if bytes.len() > MAX_BYTES {
        return Err("profile exceeds 32 MiB".into());
    }
    // Do not echo untrusted strings (including unknown keys) into diagnostics.
    let profile: EncodedProfile = serde_json::from_slice(bytes).map_err(|e| {
        format!(
            "invalid profile at line {}, column {}",
            e.line(),
            e.column()
        )
    })?;
    if !matches!(
        profile.schema.as_str(),
        "retroflux.profile.v1" | "retroflux.profile.v2"
    ) || !identifier(&profile.project)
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
    drilldown::validate(&profile.drilldowns)?;
    if !(1..=256).contains(&profile.cases.len()) {
        return Err("expected 1–256 cases".into());
    }
    let mut names = BTreeSet::new();
    for (i, case) in profile.cases.iter().enumerate() {
        if !names.insert(&case.name) {
            return Err("duplicate case name".into());
        }
        case.validate(profile.schema == "retroflux.profile.v2", remaining)
            .map_err(|e| format!("case {}: {e}", i + 1))?;
    }
    Ok(profile)
}

fn valid_runs(runs: &[u64], mut remaining: u64) -> bool {
    let (pairs, tail) = runs.as_chunks::<2>();
    for &[len, count] in pairs {
        if len == 0 || len > remaining || count > MAX_SAFE {
            return false;
        }
        remaining -= len;
    }
    tail.is_empty() && remaining == 0
}

impl Case<EncodedCounters> {
    fn expand(self) -> Case {
        let frames = self.trials[0].len();
        let counters = self
            .counters
            .0
            .into_iter()
            .map(|(key, series)| {
                let counts = match series {
                    Counter::Dense(counts) => counts,
                    Counter::Runs(runs) => {
                        let mut counts = Vec::with_capacity(frames);
                        for &[len, count] in runs.as_chunks::<2>().0 {
                            counts.extend(std::iter::repeat_n(count, len as usize));
                        }
                        counts
                    }
                };
                (key, counts)
            })
            .collect();
        Case {
            counters,
            name: self.name,
            content_id: self.content_id,
            recording_checksum: self.recording_checksum,
            digest: self.digest,
            first: self.first,
            trials: self.trials,
            stacks: self.stacks,
        }
    }

    fn validate(&self, allow_runs: bool, cells: &mut usize) -> Result<(), &'static str> {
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
        for (key, series) in &self.counters.0 {
            let valid = match series {
                Counter::Dense(counts) => {
                    counts.len() == frames && counts.iter().all(|&n| n <= MAX_SAFE)
                }
                Counter::Runs(runs) => allow_runs && valid_runs(runs, frames as u64),
            };
            if !identifier(key) || !valid {
                return Err("invalid counter name, length or count");
            }
            *cells = cells
                .checked_sub(frames)
                .ok_or("too many expanded counter cells")?;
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
