//! A bounded investigation order shared by the two report views. Keep timing
//! verdicts, counter contrasts and sampled costs independent: there is no
//! evidence that a particular function implements a correlated counter.
use std::collections::BTreeMap;

use super::{CaseReport, Serialize, Value};

#[derive(Serialize)]
pub(super) struct Lead {
    pub action: &'static str,
    pub caller: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counter: Option<String>,
    pub evidence: String,
    pub game: String,
    pub kind: &'static str,
    pub other_game: Option<String>,
    pub symbol: Option<String>,
    pub title: String,
    pub windows: Vec<Window>,
}

#[derive(Serialize)]
pub(super) struct Window {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<super::insights::LocalSignal>,
    pub events: Option<String>,
    pub first: u64,
    pub last: u64,
    pub mean_ns: f64,
    pub workload: super::workload::Workload,
}

fn window(case: &CaseReport, start: usize, counts: Option<&[u64]>) -> Window {
    let times = case.ns.as_array().unwrap();
    let width = times.len().min(60);
    let total: f64 = times[start..start + width]
        .iter()
        .map(|t| t.as_f64().unwrap())
        .sum();
    Window {
        alternatives: vec![],
        workload: case.workload.window(&case.counters, start..start + width),
        // A 60-frame counter sum can exceed the JS-safe integer range.
        events: counts.map(|v| v[start..start + width].iter().sum::<u64>().to_string()),
        first: case.first + start as u64,
        last: case.first + (start + width - 1) as u64,
        mean_ns: total / width as f64,
    }
}

fn slowest(case: &CaseReport) -> usize {
    (case.stats["slowest_start"].as_u64().unwrap() - case.first) as usize
}

// Seek a faster, disjoint control for this game's slowest interval. If no
// work occurred there, show where it did occur instead of matching zeros.
fn contrast(case: &CaseReport, counts: &[u64]) -> Vec<Window> {
    let start = slowest(case);
    let mut windows = vec![window(case, start, Some(counts))];
    let target = counts[start..(start + 60).min(counts.len())]
        .iter()
        .sum::<u64>();
    if counts.len() < 120 {
        return windows;
    }
    let times = case.ns.as_array().unwrap();
    let mut best = None;
    let mut fastest = case.stats["slowest_ns"].as_f64().unwrap();
    let mut most = 0;
    let (mut work, mut ns) = (0u64, 0.);
    for (i, &count) in counts.iter().enumerate() {
        if i >= 60 {
            work -= counts[i - 60];
            ns -= times[i - 60].as_f64().unwrap();
        }
        work += count;
        ns += times[i].as_f64().unwrap();
        if i < 59 || (i - 59).abs_diff(start) < 60 {
            continue;
        }
        if target == 0 {
            if work > most {
                best = Some(i - 59);
                most = work;
            }
        } else if target.abs_diff(work) * 10 <= target.max(work) && ns < fastest {
            best = Some(i - 59);
            fastest = ns;
        }
    }
    if let Some(index) = best {
        windows.push(window(case, index, Some(counts)));
    }
    windows
}

// Matching one count is not a controlled experiment. Surface the largest
// relative discrepancy among the other shortlisted counters in this game.
fn confounder(case: &CaseReport, windows: &[Window], others: &[Value]) -> Option<String> {
    let [slow, fast] = windows else { return None };
    let (key, a, b, _) = others
        .iter()
        .filter_map(|s| {
            let key = s["counter"].as_str()?;
            let counts = case.counters.get(key)?;
            let sum = |w: &Window| {
                counts[(w.first - case.first) as usize..=(w.last - case.first) as usize]
                    .iter()
                    .sum::<u64>()
            };
            let (a, b) = (sum(slow), sum(fast));
            let diff = a.abs_diff(b);
            (diff * 5 >= a.max(b) && diff != 0).then(|| (key, a, b, diff as f64 / a.max(b) as f64))
        })
        .max_by(|a, b| a.3.total_cmp(&b.3))?;
    Some(format!(" Other work differs ({key}: {a} vs {b})."))
}

fn counter_lead(case: &CaseReport, signal: &Value, others: &[Value]) -> Lead {
    let counter = signal["counter"].as_str().unwrap();
    let mut windows = contrast(case, &case.counters[counter]);
    let mut evidence = format!(
        "Moves with frame time in {}/{} games recording it. Here: r {:+.2}, Δr {:+.2}.",
        signal["games"],
        signal["observed_games"],
        signal["r"].as_f64().unwrap(),
        signal["delta_r"].as_f64().unwrap()
    );
    let action = if windows[0].events.as_deref() == Some("0") {
        let w = &mut windows[0];
        let start = slowest(case);
        let range = start..start + (w.last - w.first + 1) as usize;
        w.alternatives = super::insights::local_signals(case, range);
        if w.alternatives.is_empty() {
            "No events in the slowest window. No clear local association either. Sample that interval before choosing a cause."
        } else {
            "No events in the slowest window. Plot the local signals and sample that interval. Co-moving counters may describe the same work."
        }
    } else if windows.len() == 2 {
        if let Some(note) = confounder(case, &windows, others) {
            evidence.push_str(&note);
        }
        "Sample both windows. Counts match within 10%; check which callers or other work differ before blaming this counter."
    } else {
        "No faster disjoint match within 10%. Capture a longer interval and compare windows with similar counts."
    };
    Lead {
        action,
        caller: None,
        counter: Some(counter.to_owned()),
        evidence,
        game: case.name.clone(),
        kind: "counter",
        other_game: None,
        symbol: None,
        title: format!("Check {counter}"),
        windows,
    }
}

pub(super) fn callers<'a>(case: &'a CaseReport, symbol: &str) -> BTreeMap<&'a String, u64> {
    let mut callers = BTreeMap::new();
    for stack in &case.stacks {
        if stack.frames.last().is_some_and(|name| name == symbol)
            && let Some(caller) = stack.frames.iter().rev().find(|s| s.as_str() != symbol)
        {
            *callers.entry(caller).or_insert(0u64) += stack.count;
        }
    }
    callers
}

fn sample_lead(cases: &[CaseReport], group: &Value) -> Option<Lead> {
    // Use the costliest top leaf per frame, not the game with most repeats.
    let cost = |r: &Value| {
        r["estimated_ns_per_frame"].as_f64().unwrap() * r["leaves"][0]["samples"].as_f64().unwrap()
            / r["samples"].as_f64().unwrap()
    };
    let examples = group["routes"].as_array()?.iter().filter(|r| {
        r["total_samples"].as_u64().unwrap() >= 100
            && r["leaves"][0]["samples"].as_u64().unwrap() >= 10
    });
    let route = examples
        .clone()
        .max_by(|a, b| cost(a).total_cmp(&cost(b)))?;
    let case = cases.iter().find(|c| c.name == route["game"])?;
    let leaf = &route["leaves"][0];
    let symbol = leaf["symbol"].as_str()?;
    let caller = callers(case, symbol)
        .into_iter()
        .max_by_key(|(_, hits)| *hits);
    let mut evidence = format!(
        "{:.1}% of sampled route time (weighted). Top leaf here: {}/{} samples, ~{:.2} µs/frame.",
        group["share_pct"].as_f64()?,
        leaf["samples"],
        route["total_samples"],
        cost(route) / 1000.
    );
    let other = examples
        .filter(|r| r["game"] != route["game"] && r["leaves"][0]["symbol"] == symbol)
        .min_by(|a, b| cost(a).total_cmp(&cost(b)));
    let action = if let Some((name, hits)) = caller {
        evidence.push_str(&format!(" Leading caller: {hits} of those hits."));
        if matches!(name.as_str(), "???" | "[unknown]" | "<deduplicated_symbol>") {
            "Resolve the caller with symbols and repeat sampling before changing this path."
        } else if let Some(other) = other {
            evidence.push_str(&format!(
                " Same leaf in {}: ~{:.2} µs/frame.",
                other["game"].as_str()?,
                cost(other) / 1000.
            ));
            "Compare calls per frame in both games. If similar, measure time per call; otherwise inspect the caller first."
        } else if group["name"] == "Other" {
            "Identify the owning subsystem from the caller before optimizing this helper."
        } else {
            "Count calls from this caller. Separate frequent calls from costly ones before changing the leaf."
        }
    } else {
        "No caller captured. Check stack unwinding and repeat sampling before changing the leaf."
    };
    Some(Lead {
        action,
        caller: caller.map(|(name, _)| name.clone()),
        counter: None,
        evidence,
        game: case.name.clone(),
        kind: "samples",
        other_game: other.and_then(|r| r["game"].as_str()).map(str::to_owned),
        symbol: Some(symbol.to_owned()),
        title: format!("Trace {}", group["name"].as_str()?),
        windows: vec![],
    })
}

pub(super) fn rank(cases: &[CaseReport], opportunities: &Value) -> Vec<Lead> {
    let mut leads = Vec::new();
    if let Some((case, change)) = cases
        .iter()
        .filter_map(|case| {
            let comparison = case.comparison.as_ref()?;
            (comparison["verdict"] == "regressed")
                .then(|| (case, comparison["change_pct"].as_f64().unwrap()))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
    {
        leads.push(Lead {
            action: "Overlay the base timeline. Check whether the slowdown repeats here or spans the route.",
            caller: None, counter: None, evidence: format!("{change:+.2}% across {} pairs. The verdict covers the route, not this window.",case.trial_count),
            game: case.name.clone(), kind: "regression", other_game: None, symbol: None,
            title: "Investigate a paired regression".into(), windows: vec![window(case,slowest(case),None)],
        });
    }
    if let Some((signal, others)) = opportunities["moving_counters"]
        .as_array()
        .unwrap()
        .split_first()
        && let Some(case) = cases.iter().find(|c| c.name == signal["example"])
    {
        leads.push(counter_lead(case, signal, others));
    }
    leads.extend(
        opportunities["exposure"]["subsystems"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|g| sample_lead(cases, g))
            .take(3),
    );
    if leads.is_empty() {
        let case = cases
            .iter()
            .max_by(|a, b| {
                a.stats["mean_ns"]
                    .as_f64()
                    .unwrap()
                    .total_cmp(&b.stats["mean_ns"].as_f64().unwrap())
            })
            .unwrap();
        leads.push(Lead {
            action: "Repeat timings and collect stacks for this window and a typical window before choosing a function.",
            caller: None, counter: None, evidence: "Highest mean frame time. No counter or sampled leaf cleared the investigation thresholds.".into(),
            game: case.name.clone(), kind: "capture", other_game: None, symbol: None, title: "Collect more evidence".into(),
            windows: vec![window(case,slowest(case),None)],
        });
    }
    leads
}
