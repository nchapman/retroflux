//! A short, bounded investigation brief, not another copy of the trace.
use std::fmt::Write;

use super::{CaseReport, Report, Value};

// Report fields here come from the analyzer, not arbitrary report JSON.
fn number(value: &Value) -> f64 {
    value.as_f64().unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

// Symbols and toolchains can contain Markdown delimiters or HTML. Keep
// them in a single code span even inside a table cell.
fn code(label: &str) -> String {
    let escaped = label.replace('|', "\\|");
    if !label.contains('`') {
        return format!("`{escaped}`");
    }
    let longest = label.split(|c| c != '`').map(str::len).max().unwrap();
    let fence = "`".repeat(longest + 1);
    format!("{fence} {escaped} {fence}")
}

pub(super) fn brief(report: &Report, json_name: &str) -> String {
    let suite = &report.opportunities;
    let mut out = format!(
        "# {} profile · `{}`\n\nToolchain: {}\n\n",
        report.project,
        report.revision,
        code(&report.toolchain)
    );
    writeln!(
        out,
        "Games: {} · Frames: {} · With counters: {} · With stack samples: {}.",
        suite["games"],
        suite["exposure"]["frames"],
        suite["instrumented_games"],
        suite["sampled_games"]
    )
    .unwrap();
    if let Some(base) = &report.base {
        writeln!(out, "\nPaired against `{base}`. Changes use paired trial totals (negative is faster). Matching digests check repeatability, not correctness.").unwrap();
    } else if report.cases.iter().any(|c| c.trial_count == 1) {
        out.push_str(
            "\nAt least one game has only one timing trial. Repeat before drawing conclusions.\n",
        );
    }
    repeats(&mut out, report);
    worklist(&mut out, report);
    hotspots(&mut out, &suite["exposure"]);
    moving_counters(&mut out, suite);
    let first = routes(&mut out, report);
    queries(&mut out, json_name, first, report);
    out
}

fn repeats(out: &mut String, report: &Report) {
    let Some(study) = report
        .window_contrast
        .as_ref()
        .and_then(|c| c.repeatability.as_ref())
    else {
        return;
    };
    writeln!(out, "\n## Repeatability\n\n{}\n", study.summary).unwrap();
    out.push_str("| Run | Target µs/frame | Control µs/frame | Gap µs/frame | Trials | Samples | Top estimated increase |\n|---:|---:|---:|---:|---:|---:|---|\n");
    for (i, r) in study.runs.iter().enumerate() {
        writeln!(
            out,
            "| {} | {:.2} | {:.2} | {:+.2} | {} / {} | {} / {} | {} |",
            i + 1,
            r.mean_ns[0] / 1000.,
            r.mean_ns[1] / 1000.,
            r.delta_ns / 1000.,
            r.trials[0],
            r.trials[1],
            r.samples[0],
            r.samples[1],
            r.top.as_deref().map_or_else(|| "—".into(), code)
        )
        .unwrap();
    }
    out.push_str("\nOriginal leads by symbol, in run order. Hits are target / control. Ranks require a positive estimated gap and ≥10 target hits. Rates require ≥10 hits on both sides and positive work. Observed ranges are not confidence intervals. Other sections show run 1.\n");
    for (i, t) in study.leads.iter().enumerate() {
        writeln!(
            out,
            "\n**Lead {}** {} · {}\n",
            i + 1,
            code(&t.symbol),
            t.summary
        )
        .unwrap();
        if let Some(summary) = &t.event_summary {
            writeln!(out, "{summary}\n").unwrap();
        }
        for (j, o) in t.observations.iter().enumerate() {
            let rank = o
                .rank
                .map_or_else(|| "unranked".into(), |n| format!("#{n}"));
            let gap = o.delta_ns.map_or_else(
                || "no samples".into(),
                |d| format!("{:+.2} µs/frame", d / 1000.),
            );
            write!(
                out,
                "- Run {}: {rank} · {gap} · {} / {} hits",
                j + 1,
                o.hits[0],
                o.hits[1]
            )
            .unwrap();
            if report.focus_lead == Some(i + 1)
                && let Some(key) = &report.focus_counter
            {
                let ratio = o.event_ratio.map_or_else(
                    || "insufficient evidence".into(),
                    |v| format!("{v:.3}× per event"),
                );
                write!(out, " · `{key}`: {ratio}").unwrap();
            }
            out.push('\n');
        }
    }
}

fn worklist(out: &mut String, report: &Report) {
    out.push_str("\n## Investigate first\n\n");
    if let Some(diff) = &report.window_contrast {
        writeln!(out, "{}\n", diff.summary).unwrap();
        out.push_str("| Subsystem | Target µs/frame | Control µs/frame | Δ µs/frame |\n|---|---:|---:|---:|\n");
        for d in &diff.subsystems {
            writeln!(
                out,
                "| {} | {:.2} | {:.2} | {:+.2} |",
                d.name,
                d.target_ns / 1000.,
                d.control_ns / 1000.,
                d.delta_ns / 1000.
            )
            .unwrap();
        }
        out.push_str("\nEstimates from sampled leaves. Up to three caller changes per lead, by absolute µs/frame difference. Hits are samples, not calls. Timelines and ordinary rollups cover the target only.\n");
    } else {
        out.push_str("Largest confirmed regression first, then the leading counter and sampled subsystems by time share. These are tests to run, not predicted savings.\n");
    }
    experiment(out, report);
    if !report.experiments.is_empty() && report.focus_counter.is_some() {
        out.push_str("\n### Ranked leads across the capture\n\nThe selected test counter does not change this ranking.\n");
    }
    for (i, lead) in report.worklist.iter().enumerate() {
        writeln!(
            out,
            "\n### {}. {} · `{}`\n\n{}",
            i + 1,
            lead.title,
            lead.game,
            lead.evidence
        )
        .unwrap();
        if let Some(symbol) = &lead.symbol {
            write!(out, "\n- Leaf: {}", code(symbol)).unwrap();
            if report.window_contrast.is_none()
                && let Some(caller) = &lead.caller
            {
                write!(out, " ← {}", code(caller)).unwrap();
            }
            out.push('\n');
        }
        if let Some(paths) = report
            .window_contrast
            .as_ref()
            .and_then(|d| d.caller_changes.get(i))
        {
            for path in paths {
                writeln!(
                    out,
                    "- Via {}: {:+.2} µs/frame ({} vs {} hits)",
                    code(&path.name),
                    path.delta_ns / 1000.,
                    path.hits[0],
                    path.hits[1]
                )
                .unwrap();
            }
        }
        if let Some(key) = &report.focus_counter
            && let Some(diff) = &report.window_contrast
            && report.focus_lead == Some(i + 1)
            && let Some(rate) = diff.counters[key].per_event.get(i)
        {
            if let Some(rate) = rate {
                writeln!(
                    out,
                    "- {:.2}× self time · {:.2}× per event ({:.4} vs {:.4} ns/event)",
                    rate.time_ratio, rate.ratio, rate.target_ns, rate.control_ns
                )
                .unwrap();
            } else {
                out.push_str("- No per-event comparison: need positive work and ≥10 leaf hits on both sides.\n");
            }
        }
        for w in &lead.windows {
            write!(
                out,
                "- Frames {}–{}: {:.2} µs/frame",
                w.first,
                w.last,
                w.mean_ns / 1000.
            )
            .unwrap();
            if let Some(n) = &w.events {
                write!(out, " · {n} events").unwrap();
            }
            out.push('\n');
            describe_work(out, &w.workload, None);
            for s in &w.alternatives {
                writeln!(
                    out,
                    "  - Local signal · {}: r {:+.2}, Δr {:+.2}",
                    s.counter, s.r, s.delta_r
                )
                .unwrap();
                if !s.same_counts.is_empty() {
                    writeln!(
                        out,
                        "    - Identical counts here: `{}`",
                        s.same_counts.join("`, `")
                    )
                    .unwrap();
                }
            }
        }
        writeln!(out, "\n**Next:** {}", lead.action).unwrap();
        if lead.windows.len() == 2 {
            out.push_str("\nAfter sampling these two intervals, use `profile report --input slow/capture.json --control other/capture.json --output windows.json --html windows.html` to rank cost differences.\n");
        }
    }
}

fn describe_work(
    out: &mut String,
    workload: &super::workload::Workload,
    pick: Option<(&str, &str)>,
) {
    let mut parts = Vec::new();
    for m in workload.markers.iter().take(2) {
        parts.push(format!(
            "{} · `{}` {:.2}× route avg",
            m.group, m.counter, m.factor
        ));
    }
    for ratio in &workload.ratios {
        let Some(value) = ratio.value else { continue };
        if pick.is_some_and(|(_, key)| key != ratio.numerator && key != ratio.denominator) {
            continue;
        }
        parts.push(format!(
            "`{}` / `{}`: {} / {} = {:.4}",
            ratio.numerator, ratio.denominator, ratio.total, ratio.divisor, value
        ));
    }
    if !parts.is_empty() {
        let prefix = pick.map_or("  - ".into(), |(role, _)| format!("- {role}: "));
        let separator = if pick.is_some() { " · " } else { "\n  - " };
        writeln!(out, "{prefix}{}", parts.join(separator)).unwrap();
    }
}

fn experiment(out: &mut String, report: &Report) {
    let Some(key) = &report.focus_counter else {
        return;
    };
    if let Some(diff) = &report.window_contrast {
        let work = &diff.counters[key];
        let rate = |v: Option<f64>| v.map_or_else(|| "missing".into(), |n| format!("{n:.3}"));
        let factor = match (work.target, work.control) {
            (Some(t), Some(c)) if c > 0. && t > 0. => format!(" ({:.2}× volume)", t / c),
            _ => String::new(),
        };
        writeln!(
            out,
            "\n**Volume check:** `{key}` · {} vs {} events/frame{factor}.",
            rate(work.target),
            rate(work.control)
        )
        .unwrap();
        if let Some(n) = report.focus_lead {
            writeln!(
                out,
                "Work proxy for lead {n} only, not a measured event cost."
            )
            .unwrap();
        } else if report.worklist.iter().any(|item| item.symbol.is_some()) {
            out.push_str("Select the leaf that performs this work in HTML or add `--lead N` to estimate ns/event.\n");
        }
        return;
    }
    let p = &report.experiments[key];
    writeln!(
        out,
        "\n**Where to test `{key}`** · {} recorded / {} games · {} with ≥120 frames.",
        p.recorded,
        report.cases.len(),
        p.eligible
    )
    .unwrap();
    if p.windows.is_empty() {
        out.push_str("\nNo active 120-frame window. Record a longer or busier route.\n");
        return;
    }
    out.push_str("\n| Test | Game | Frames | Events/frame | Route avg | Active / 120 | µs/frame |\n|---|---|---:|---:|---:|---:|---:|\n");
    for w in &p.windows {
        writeln!(
            out,
            "| {} | `{}` | {}–{} | {:.3} | {:.3} | {} | {:.2} |",
            w.role,
            w.game,
            w.first,
            w.last,
            w.per_frame,
            w.route_per_frame,
            w.active,
            w.mean_ns / 1000.
        )
        .unwrap();
    }
    out.push('\n');
    for w in &p.windows {
        describe_work(out, &w.workload, Some((w.role, key)));
    }
    out.push_str("\nPair old/new builds on the peak window. ");
    if p.windows.iter().any(|w| w.role == "Repeat") {
        out.push_str("Repeat on the other route with the highest average volume. ");
    } else {
        out.push_str("No second active route. ");
    }
    if p.windows.iter().any(|w| w.role == "Guard") {
        out.push_str("Guard checks for slowdowns at ≤10% exposure, not matched work. ");
    } else {
        out.push_str("No disjoint low-exposure window on the stress route. ");
    }
    out.push_str("Confirm on full routes.\n");
}

fn moving_counters(out: &mut String, suite: &Value) {
    let signals = suite["moving_counters"].as_array().unwrap();
    if signals.is_empty() {
        return;
    }
    out.push_str("\n## Counters that move with frame time\n\nRanked by qualifying games, then average correlation. Δr compares adjacent changes. Hits require r ≥ 0.50, Δr ≥ 0.30, more work on slow frames and ≥5 active frames. Not proof of cost.\n\n");
    out.push_str("| Counter | Hits / recorded | Example | r | Δr |\n|---|---:|---|---:|---:|\n");
    for s in signals {
        writeln!(
            out,
            "| `{}` | {} / {} | `{}` | {:+.2} | {:+.2} |",
            text(&s["counter"]),
            s["games"],
            s["observed_games"],
            text(&s["example"]),
            number(&s["r"]),
            number(&s["delta_r"])
        )
        .unwrap();
    }
}

fn hotspots(out: &mut String, exposure: &Value) {
    out.push_str("\n## Where the current build spends time\n\n");
    let groups = exposure["subsystems"].as_array().unwrap();
    if groups.is_empty() {
        out.push_str(
            "No sampled stacks. Sample one of the windows below to locate hot functions.\n",
        );
        return;
    }
    out.push_str("Sampled games only. Each leaf is grouped once by module (Other includes unknowns). Weighted shares use route time, not sample count. Bars span 0–100%. Estimates are not measured cycles or savings. Module boundaries differ across cores.\n\n");
    out.push_str("| Subsystem | Weighted | Game mean | Games hit | Highest estimated cost/frame | Hits / samples there | Top leaf there |\n|---|---:|---:|---:|---|---:|---|\n");
    for group in groups {
        let filled = (number(&group["share_pct"]) / 5.).round() as usize;
        let routes = group["routes"].as_array().unwrap();
        let cost = |r: &Value| number(&r["estimated_ns_per_frame"]);
        let peak = routes
            .iter()
            .max_by(|a, b| cost(a).total_cmp(&cost(b)))
            .unwrap();
        writeln!(
            out,
            "| {} | `{}{}` {:.2}% | {:.2}% | {} | `{}` · {:.2} µs | {} / {} | {} |",
            text(&group["name"]),
            "#".repeat(filled),
            ".".repeat(20 - filled),
            number(&group["share_pct"]),
            number(&group["mean_pct"]),
            routes.len(),
            text(&peak["game"]),
            cost(peak) / 1000.,
            peak["samples"],
            peak["total_samples"],
            code(text(&peak["leaves"][0]["symbol"]))
        )
        .unwrap();
    }
    out.push_str("\nTop functions by time-weighted self share across sampled games:\n\n");
    for leaf in exposure["self_shares"].as_array().unwrap().iter().take(6) {
        writeln!(
            out,
            "- {:.2}% · {} (games hit: {})",
            number(&leaf["share_pct"]),
            code(text(&leaf["symbol"])),
            leaf["games"]
        )
        .unwrap();
    }
}

fn timeline(case: &CaseReport) -> String {
    let times = case.ns.as_array().unwrap();
    let means: Vec<_> = times
        .chunks(times.len().div_ceil(24))
        .map(|chunk| chunk.iter().map(number).sum::<f64>() / chunk.len() as f64)
        .collect();
    let low = means.iter().copied().reduce(f64::min).unwrap();
    let high = means.iter().copied().reduce(f64::max).unwrap();
    if low == high {
        return "flat".to_owned();
    }
    means
        .into_iter()
        .map(|n| {
            let level = ((n - low) / (high - low) * 7.).round() as usize;
            ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][level]
        })
        .collect()
}

fn routes<'a>(out: &mut String, report: &'a Report) -> &'a CaseReport {
    let mut cases: Vec<_> = report.cases.iter().collect();
    let paired = report.base.is_some();
    let rank = |c: &CaseReport| match &c.comparison {
        Some(pair) => number(&pair["change_pct"]),
        None => number(&c.stats["mean_ns"]),
    };
    cases.sort_by(|a, b| rank(b).total_cmp(&rank(a)));
    let order = if paired {
        "paired time change"
    } else {
        "mean frame time"
    };
    writeln!(out, "\n## Windows to investigate\n\nShowing {} of {} routes by descending {order}. Mean and P99 summarize per-frame median times. The slowest window spans up to 60 frames (absolute, inclusive). Trends show consecutive block means scaled within each route, not across games.", cases.len().min(10), cases.len()).unwrap();
    if paired {
        out.push_str("\nVerdicts:");
        for verdict in ["regressed", "inconclusive", "improved"] {
            let n = cases
                .iter()
                .filter(|c| c.comparison.as_ref().unwrap()["verdict"] == verdict)
                .count();
            write!(out, " {n} {verdict}.").unwrap();
        }
        out.push('\n');
    }
    out.push_str("\n| Game | Captured frames | Trials | Mean µs | P99 µs | Slowest frames | Trend | Strongest by absolute r (r / Δr) |\n|---|---|---:|---:|---:|---|---|---|\n");
    for &c in cases.iter().take(10) {
        let frames = c.ns.as_array().unwrap().len() as u64;
        let slow = c.stats["slowest_start"].as_u64().unwrap();
        let association = &c.insights["associations"][0];
        let lead = if association.is_null() {
            "—".to_owned()
        } else {
            format!(
                "`{}` ({:+.2} / {})",
                text(&association["counter"]),
                number(&association["r"]),
                association["delta_r"]
                    .as_f64()
                    .map_or_else(|| "—".to_owned(), |d| format!("{d:+.2}"))
            )
        };
        let mut title = format!("`{}`", c.name);
        if let Some(pair) = &c.comparison {
            write!(title, " {:+.2}% {}", rank(c), text(&pair["verdict"])).unwrap();
        }
        writeln!(
            out,
            "| {title} | {}–{} | {} | {:.3} | {:.3} | {slow}–{} | `{}` | {lead} |",
            c.first,
            c.first + frames - 1,
            c.trial_count,
            number(&c.stats["mean_ns"]) / 1000.,
            number(&c.stats["p99_ns"]) / 1000.,
            slow + frames.min(60) - 1,
            timeline(c)
        )
        .unwrap();
    }
    out.push_str("\nWorkload labels indicate ≥1.5× route-average counts per frame on at least five active frames, not time attribution. Local signals use only the indicated window; other correlations and stack samples cover whole captured routes. Weak Δr can indicate a scene trend; negative r can indicate displaced work. Re-sample a window and a contrasting route before optimizing; confirm changes with paired release timings.\n");
    cases[0]
}

// Only interpolate restricted identifiers, never paths, stack labels or free text.
fn queries(out: &mut String, json_name: &str, first: &CaseReport, report: &Report) {
    let suite = &report.opportunities;
    out.push_str("\n## Inspect the report JSON\n\nRun from the JSON directory. Use the exact names from the tables above.\n\n```sh\n");
    if super::identifier(json_name) {
        writeln!(out, "report=./{json_name}").unwrap();
    } else {
        out.push_str("report=./report.json  # replace with the JSON output path\n");
    }
    out.push_str(
        r#"
# Ranked leads and windows (use [1] for the second lead, etc.)
jq '.worklist[0]' "$report"
"#,
    );
    if report
        .window_contrast
        .as_ref()
        .is_some_and(|c| c.repeatability.is_some())
    {
        out.push_str(
            r#"
# Compare ranks, sample support and estimated gaps by symbol across runs.
jq '.window_contrast.repeatability | {runs,leads}' "$report"
"#,
        );
    }
    if report
        .cases
        .iter()
        .any(|case| !case.workload.ratios.is_empty())
    {
        out.push_str(r#"
# Measured count ratios, not time. Null means no denominator events.
jq -c '.cases[] | select(.workload.ratios | length > 0) | {name, ratios: .workload.ratios}' "$report"
"#);
    }
    if report.worklist.iter().any(|lead| !lead.windows.is_empty()) {
        out.push_str(r#"
# Inspect workload spikes and alternative signals inside each lead's own intervals.
jq -c '.worklist[] | .game as $game | .windows[] | {game:$game,first,last,workload,alternatives}' "$report"
"#);
    }
    if let Some(key) = &report.focus_counter {
        if report.window_contrast.is_some() {
            writeln!(
                out,
                r#"
# Only show the explicitly selected lead's estimate. Null means unset or insufficient evidence.
jq --arg counter '{key}' '.focus_lead as $n | .window_contrast.counters[$counter] |
  {{target,control,lead:$n,estimate:(if $n then .per_event[$n-1] else null end)}}' "$report""#
            )
            .unwrap();
        } else {
            writeln!(
                out,
                r#"
# Replace the counter to find validation routes for another hypothesis.
jq --arg counter '{key}' '.experiments[$counter]' "$report""#
            )
            .unwrap();
        }
    }
    if report.window_contrast.is_some() {
        out.push_str(
            r#"
# Largest estimated increases; hits are [target, control]
jq '.window_contrast.leaves[:10]' "$report"

# Work per frame by counter; null means unrecorded. Narrow the prefix to a device.
jq -r --arg prefix "" '.window_contrast.counters | to_entries[]
  | select(.key | startswith($prefix)) | select(.value.target != .value.control)
  | [.key, (.value.target // "missing"), (.value.control // "missing")] | @tsv' "$report"
"#,
        );
    }
    if suite["moving_counters"][0].is_object() {
        out.push_str(
            r#"
# See which games support each counter
jq -c '.opportunities.moving_counters[] | {counter,hits}' "$report"
"#,
        );
    }
    if report.worklist.iter().any(|lead| lead.symbol.is_some()) {
        out.push_str(
            r#"
# Top callers of the first sampled lead; change [0] to pick another
jq '([.worklist[] | select(.symbol)][0]) as $lead
  | .cases[] | select(.name == $lead.game)
  | [.stacks[] | select(.frames[-1] == $lead.symbol)
    | {caller: ([.frames[] | select(. != $lead.symbol)] | last), count}]
  | group_by(.caller) | map({caller: .[0].caller, hits: (map(.count) | add)})
  | sort_by(-.hits)[:5]' "$report"
"#,
        );
    }
    if let Some(group) = suite["exposure"]["subsystems"][0]["name"].as_str() {
        writeln!(
            out,
            r#"
# Five costliest games for this subsystem, with their top leaves
jq -c --arg group '{group}' '.opportunities.exposure.subsystems[] | select(.name == $group)
  | .routes | sort_by(-.estimated_ns_per_frame)[:5][]' "$report"

# Function rankings (inclusive shares overlap)
jq '.opportunities.exposure | {{self_shares, inclusive_shares}}' "$report""#
        )
        .unwrap();
    }
    writeln!(out, r#"
# Frame timing, warnings and the five strongest counter associations
jq --arg game '{}' '.cases[] | select(.name == $game)
  | {{name, first, stats, warnings: .insights.warnings, counters: .insights.associations[:5]}}' "$report""#, first.name).unwrap();
    if first.comparison.is_some() {
        out.push_str(
            r#"
# Paired changes and bounds, largest increases first
jq -c '.cases | sort_by(-.comparison.change_pct)[] |
  {name, trial_count, comparison: (.comparison | del(.base_ns))}' "$report"
"#,
        );
    }
    out.push_str("```\n");
}
