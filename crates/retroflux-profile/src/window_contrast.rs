//! Diagnose a difference between scenes without treating two windows as
//! independent games, or two different workloads as a paired benchmark.
mod repeats;

use super::worklist::{Lead, callers};
use super::{
    BTreeMap, CaseReport, MAX_BYTES, ReportFiles, Serialize, build, opportunities, parse_budgeted,
    render_report,
};

#[derive(Serialize)]
pub(super) struct Contrast {
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeatability: Option<repeats::Study>,
    target: Window,
    control: Window,
    pub subsystems: Vec<Delta>,
    leaves: Vec<Delta>,
    pub counters: BTreeMap<String, Counts>,
    pub caller_changes: Vec<Vec<Delta>>,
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
pub(super) struct Counts {
    pub target: Option<f64>,
    pub control: Option<f64>,
    // Worklist order, not raw delta order. Never materialize the entire
    // symbols × counters matrix, or silently pick a proxy for a function.
    pub per_event: Vec<Option<Rate>>,
}

#[derive(Serialize)]
pub(super) struct Rate {
    pub target_ns: f64,
    pub control_ns: f64,
    pub ratio: f64,
    pub time_ratio: f64,
}

impl Counts {
    fn rate(&self, [target, control]: [f64; 2], hits: [u64; 2]) -> Option<Rate> {
        let (a, b) = (self.target?, self.control?);
        if a == 0. || b == 0. || hits[0] < 10 || hits[1] < 10 {
            return None;
        }
        let target_ns = target / a;
        let control_ns = control / b;
        Some(Rate {
            target_ns,
            control_ns,
            ratio: target_ns / control_ns,
            time_ratio: target / control,
        })
    }
}

#[derive(Serialize)]
pub(super) struct Delta {
    pub name: String,
    pub target_ns: f64,
    pub control_ns: f64,
    pub delta_ns: f64,
    pub hits: [u64; 2],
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
            repeatability: None,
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
            caller_changes: Vec::new(),
        })
    }

    fn eligible(row: &&Delta) -> bool {
        row.hits[0] >= 10 && row.delta_ns > 0.
    }

    fn leads(&mut self, case: &CaseReport, control: &CaseReport) -> Vec<Lead> {
        let mut leads = Vec::new();
        for row in self.leaves.iter().filter(Self::eligible).take(3) {
            for counts in self.counters.values_mut() {
                counts
                    .per_event
                    .push(counts.rate([row.target_ns, row.control_ns], row.hits));
            }
            let mut hits = BTreeMap::new();
            for (i, route) in [case, control].into_iter().enumerate() {
                for (name, count) in callers(route, &row.name) {
                    hits.entry(name.as_str()).or_insert([0; 2])[i] = count;
                }
            }
            let caller = hits
                .iter()
                .filter(|(_, n)| n[0] > 0)
                .max_by_key(|(_, n)| n[0])
                .map(|(name, _)| name.to_string());
            let mut paths = rank(
                hits,
                [&self.target, &self.control].map(|w| w.mean_ns / w.samples as f64),
            );
            paths.sort_by(|a, b| b.delta_ns.abs().total_cmp(&a.delta_ns.abs()));
            paths.truncate(3);
            let shifted = paths
                .first()
                .is_some_and(|p| p.hits[0] >= 10 && p.hits[1] == 0);
            self.caller_changes.push(paths);
            let evidence = format!(
                "~{:.2} vs {:.2} µs/frame; {} vs {} leaf hits.",
                row.target_ns / 1000.,
                row.control_ns / 1000.,
                row.hits[0],
                row.hits[1]
            );
            let action = if row.hits[1] < 10 {
                "Few control hits. Check which paths became active and repeat sampling before estimating the gap."
            } else if shifted {
                "The largest caller change has no control hits. Check what activates that path and confirm with call counts before changing the shared function."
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
                caller,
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
    render_repeats(&[(input, control)], None, None, json_name)
}

/// Compare independently sampled target/control pairs. The first pair
/// defines the report and lead numbers; repeats add evidence only.
pub fn render_repeats(
    pairs: &[(&[u8], &[u8])],
    counter: Option<&str>,
    lead: Option<usize>,
    json_name: &str,
) -> Result<ReportFiles, String> {
    if lead.is_some() && counter.is_none() {
        return Err("--lead requires --control and --counter".into());
    }
    let mut runs = repeats::parse(pairs)?.into_iter();
    let (a, b) = runs.next().unwrap();
    let target = &a.cases[0];
    let other = &b.cases[0];
    if target.first < other.first + other.trials[0].len() as u64
        && other.first < target.first + target.trials[0].len() as u64
    {
        return Err("target and control windows overlap".into());
    }
    let mut report = build(a, None)?;
    let control = build(b, None)?;
    let target = &report.cases[0];
    let mut contrast = Contrast::between(target, &control.cases[0])?;
    if counter.is_some_and(|k| !contrast.counters.contains_key(k)) {
        return Err("counter not recorded in either window".into());
    }
    report.focus_counter = counter.map(str::to_owned);
    report.worklist = contrast.leads(target, &control.cases[0]);
    if let Some(n) = lead {
        if !(1..=contrast.caller_changes.len()).contains(&n) {
            return Err("--lead must name a numbered sampled leaf in this report".into());
        }
        report.focus_lead = Some(n);
    }
    if runs.len() > 0 {
        let mut study = repeats::Study::new(&contrast);
        for (a, b) in runs {
            let a = build(a, None)?;
            let b = build(b, None)?;
            study.record(&Contrast::between(&a.cases[0], &b.cases[0])?);
        }
        study.finish(
            counter
                .zip(lead)
                .map(|(key, n)| (&contrast.counters[key], n)),
        );
        contrast.repeatability = Some(study);
    }
    report.window_contrast = Some(contrast);
    render_report(report, json_name)
}
