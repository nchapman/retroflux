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
    hotspots(&mut out, &suite["exposure"]);
    let first = routes(&mut out, report);
    queries(&mut out, json_name, first, suite);
    out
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
    out.push_str("Sampled games only. Each leaf is grouped once by module (Other includes unknowns). Weighted shares use route time, not sample count. Estimates are not measured cycles or savings.\n\n");
    out.push_str("| Subsystem | Weighted | Game mean | Games hit | Highest estimated cost/frame | Hits / samples there | Top leaf there |\n|---|---:|---:|---:|---|---:|---|\n");
    for group in groups {
        let routes = group["routes"].as_array().unwrap();
        let cost = |r: &Value| number(&r["estimated_ns_per_frame"]);
        let peak = routes
            .iter()
            .max_by(|a, b| cost(a).total_cmp(&cost(b)))
            .unwrap();
        writeln!(
            out,
            "| {} | {:.2}% | {:.2}% | {} | `{}` · {:.2} µs | {} / {} | {} |",
            text(&group["name"]),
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
    writeln!(out, "\n## Windows to investigate\n\nShowing {} of {} routes by descending {order}. Mean and P99 summarize per-frame median times. The slowest window spans up to 60 frames (absolute, inclusive).", cases.len().min(10), cases.len()).unwrap();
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
    out.push_str("\n| Game | Captured frames | Trials | Mean µs | P99 µs | Slowest frames | Strongest full-route counter (r) |\n|---|---|---:|---:|---:|---|---|\n");
    for &c in cases.iter().take(10) {
        let frames = c.ns.as_array().unwrap().len() as u64;
        let slow = c.stats["slowest_start"].as_u64().unwrap();
        let association = &c.insights["associations"][0];
        let lead = if association.is_null() {
            "—".to_owned()
        } else {
            format!(
                "`{}` ({:+.2})",
                text(&association["counter"]),
                number(&association["r"])
            )
        };
        let mut title = format!("`{}`", c.name);
        if let Some(pair) = &c.comparison {
            write!(title, " {:+.2}% {}", rank(c), text(&pair["verdict"])).unwrap();
        }
        writeln!(
            out,
            "| {title} | {}–{} | {} | {:.3} | {:.3} | {slow}–{} | {lead} |",
            c.first,
            c.first + frames - 1,
            c.trial_count,
            number(&c.stats["mean_ns"]) / 1000.,
            number(&c.stats["p99_ns"]) / 1000.,
            slow + frames.min(60) - 1
        )
        .unwrap();
    }
    out.push_str("\nCounter correlations and stack samples cover whole captured routes, not individual slow windows. Re-sample a window and a contrasting route before optimizing; confirm changes with paired release timings.\n");
    cases[0]
}

// Only interpolate restricted identifiers, never paths, stack labels or free text.
fn queries(out: &mut String, json_name: &str, first: &CaseReport, suite: &Value) {
    out.push_str("\n## Inspect the report JSON\n\nRun from the JSON directory. Use the exact names from the tables above.\n\n```sh\n");
    if super::identifier(json_name) {
        writeln!(out, "report=./{json_name}").unwrap();
    } else {
        out.push_str("report=./report.json  # replace with the JSON output path\n");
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
