//! Diagnose a difference between scenes without treating two windows as
//! independent games, or two different workloads as a paired benchmark.
use super::worklist::{Lead, callers};
use super::{
    BTreeMap, CaseReport, MAX_BYTES, ReportFiles, Serialize, build, opportunities, parse_budgeted,
    render_report,
};

#[derive(Serialize)]
pub(super) struct Contrast {
    pub summary: String,
    target: Window,
    control: Window,
    pub subsystems: Vec<Delta>,
    leaves: Vec<Delta>,
    counters: BTreeMap<String, Counts>,
}

#[derive(Serialize)]
struct Window {
    first: u64,
    frames: usize,
    trials: usize,
    samples: u64,
    mean_ns: f64,
    digest: String,
}

impl Window {
    fn describe(case: &CaseReport) -> Result<Self, String> {
        let samples = case.stacks.iter().map(|s| s.count).sum();
        if samples < 100 {
            return Err("window contrast needs at least 100 stack samples in each capture".into());
        }
        Ok(Self {
            first: case.first,
            frames: case.ns.as_array().unwrap().len(),
            trials: case.trial_count,
            samples,
            mean_ns: case.stats["mean_ns"].as_f64().unwrap(),
            digest: case.digest.clone(),
        })
    }

    fn label(&self) -> String {
        format!(
            "frames {}–{} ({:.2} µs/frame, {} samples, {} trials)",
            self.first,
            self.first + self.frames as u64 - 1,
            self.mean_ns / 1000.,
            self.samples,
            self.trials
        )
    }
}

#[derive(Default, Serialize)]
struct Counts {
    target: Option<f64>,
    control: Option<f64>,
}

#[derive(Serialize)]
pub(super) struct Delta {
    pub name: String,
    pub target_ns: f64,
    pub control_ns: f64,
    pub delta_ns: f64,
    hits: [u64; 2],
}

fn rank(hits: BTreeMap<&str, [u64; 2]>, scale: [f64; 2]) -> Vec<Delta> {
    let mut rows: Vec<_> = hits
        .into_iter()
        .map(|(name, hits)| {
            let target_ns = hits[0] as f64 * scale[0];
            let control_ns = hits[1] as f64 * scale[1];
            Delta {
                name: name.to_owned(),
                target_ns,
                control_ns,
                delta_ns: target_ns - control_ns,
                hits,
            }
        })
        .collect();
    rows.sort_by(|a, b| b.delta_ns.total_cmp(&a.delta_ns));
    rows
}

impl Contrast {
    fn between(target: &CaseReport, control: &CaseReport) -> Result<Self, String> {
        let mut leaves = BTreeMap::new();
        let mut groups = BTreeMap::new();
        let mut counters = BTreeMap::<String, Counts>::new();
        let mut scale = [0.; 2];
        let windows = [Window::describe(target)?, Window::describe(control)?];
        for (i, case) in [target, control].into_iter().enumerate() {
            let frames = windows[i].frames;
            scale[i] = windows[i].mean_ns / windows[i].samples as f64;
            for stack in &case.stacks {
                let leaf = stack.frames.last().unwrap().as_str();
                leaves.entry(leaf).or_insert([0; 2])[i] += stack.count;
                groups
                    .entry(opportunities::subsystem(leaf))
                    .or_insert([0; 2])[i] += stack.count;
            }
            for (key, series) in &case.counters {
                let value =
                    series.iter().copied().map(u128::from).sum::<u128>() as f64 / frames as f64;
                let entry = counters.entry(key.clone()).or_default();
                if i == 0 {
                    entry.target = Some(value);
                } else {
                    entry.control = Some(value);
                }
            }
        }
        let [target, control] = windows;
        Ok(Self {
            summary: format!(
                "Target {} vs control {}. Ranked by estimated extra self time per frame, not total cost. Different workloads, not a regression test. Zero hits do not prove absence.",
                target.label(),
                control.label()
            ),
            target,
            control,
            subsystems: rank(groups, scale),
            leaves: rank(leaves, scale),
            counters,
        })
    }

    fn leads(&self, case: &CaseReport, control: &CaseReport) -> Vec<Lead> {
        let mut leads = Vec::new();
        for row in self
            .leaves
            .iter()
            .filter(|row| row.hits[0] >= 10 && row.delta_ns > 0.)
            .take(3)
        {
            let caller = callers(case, &row.name)
                .into_iter()
                .max_by_key(|(_, hits)| *hits);
            let mut evidence = format!(
                "~{:.2} vs {:.2} µs/frame; {} vs {} leaf hits.",
                row.target_ns / 1000.,
                row.control_ns / 1000.,
                row.hits[0],
                row.hits[1]
            );
            if let Some((name, hits)) = caller {
                let other = callers(control, &row.name)
                    .get(name)
                    .copied()
                    .unwrap_or_default();
                evidence.push_str(&format!(
                    " Leading target caller: {hits} vs {other} hits (samples, not calls)."
                ));
            }
            let action = if row.hits[1] < 10 {
                "Few control hits. Check which paths became active and repeat sampling before estimating the gap."
            } else {
                "Compare work per frame and instrument call counts. If volume is similar, measure cost per call in both windows."
            };
            leads.push(Lead {
                title: format!(
                    "Trace {} · +{:.2} µs/frame",
                    opportunities::subsystem(&row.name),
                    row.delta_ns / 1000.
                ),
                game: case.name.clone(),
                kind: "window_delta",
                evidence,
                caller: caller.map(|(name, _)| name.clone()),
                symbol: Some(row.name.clone()),
                counter: None,
                other_game: None,
                windows: vec![],
                action,
            });
        }
        if leads.is_empty() {
            leads.push(Lead {
                title: "Check the window selection".into(),
                kind: "capture",
                game: case.name.clone(),
                evidence: "No increase had ten or more target leaf hits.".into(),
                action: "Confirm the target is the expensive window and repeat sampling.",
                caller: None,
                counter: None,
                symbol: None,
                other_game: None,
                windows: vec![],
            });
        }
        leads
    }
}

/// Report a single target capture with a separate disjoint sampled control.
/// Only the target contributes to ordinary per-game rollups and timelines.
pub fn render_windows(
    input: &[u8],
    control: &[u8],
    json_name: &str,
) -> Result<ReportFiles, String> {
    if input.len().saturating_add(control.len()) > MAX_BYTES {
        return Err("combined captures exceed 32 MiB".into());
    }
    let mut budget = MAX_BYTES / 2;
    let a = parse_budgeted(&[input], &mut budget)?;
    let b = parse_budgeted(&[control], &mut budget)?;
    let ([target], [other]) = (a.cases.as_slice(), b.cases.as_slice()) else {
        return Err("window contrast requires a single route per capture".into());
    };
    if a.project != b.project
        || a.revision != b.revision
        || a.toolchain != b.toolchain
        || a.pairing.is_some()
        || b.pairing.is_some()
        || a.pair_id.is_some()
        || b.pair_id.is_some()
        || target.name != other.name
        || target.content_id != other.content_id
        || target.recording_checksum != other.recording_checksum
    {
        return Err(
            "expected unpaired windows of the same route, recording, build and toolchain".into(),
        );
    }
    if target.first < other.first + other.trials[0].len() as u64
        && other.first < target.first + target.trials[0].len() as u64
    {
        return Err("target and control windows overlap".into());
    }
    let mut report = build(a, None)?;
    let control = build(b, None)?;
    let target = &report.cases[0];
    let contrast = Contrast::between(target, &control.cases[0])?;
    report.worklist = contrast.leads(target, &control.cases[0]);
    report.window_contrast = Some(contrast);
    render_report(report, json_name)
}
