use std::io::Write;
use std::process::Stdio;

use super::*;

fn bench_text(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.current_dir(dir)
        .args(["suite", "bench", "routes/lock.json"]);
    cmd
}

fn bench(dir: &Path) -> Command {
    let mut cmd = bench_text(dir);
    cmd.arg("--json");
    cmd
}

fn read(cmd: &mut Command, code: i32) -> Value {
    serde_json::from_str(&check(cmd, code)).unwrap()
}

#[test]
fn benchmark_filters_low_priority_logs_unless_verbose() {
    let core = diagnostic();
    let mut plan = plan();
    plan["cases"][0]["decisions"] = json!(1);
    let dir = fixture(plan, core, "log-steps");
    for verbose in [false, true] {
        let mut cmd = bench(&dir.0);
        cmd.arg("--reference")
            .arg(core)
            .args(["--trials", "1", "--frames", "3"])
            .env("RETROFLUX_SCENARIO", "log-steps")
            .env("RETROFLUX_CORE_DEBUG", "1");
        if verbose {
            cmd.arg("--verbose-core-logs");
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let stderr = String::from_utf8(out.stderr).unwrap();
        for level in ["DEBUG", "INFO", "WARN", "ERROR"] {
            let expected = if verbose || matches!(level, "WARN" | "ERROR") {
                3
            } else {
                0
            };
            assert_eq!(
                stderr
                    .matches(&format!("[core {level}] diagnostic step"))
                    .count(),
                expected,
                "{stderr}"
            );
        }
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            report["core_log_level"],
            if verbose { "debug" } else { "warn" }
        );
        assert_eq!(report["aggregate"]["reference"]["frames"], 3);
    }
}

#[test]
fn paired_trials_alternate_and_time_different_outputs_without_claiming_parity() {
    let mut plan = plan();
    plan["reference_options"] = json!(["pulse_stride=2"]);
    let dir = fixture(plan, pulse(), "");
    let report = read(
        bench(&dir.0)
            .arg("--reference")
            .arg(pulse())
            .arg("--candidate")
            .arg(pulse())
            .args([
                "--trials",
                "2",
                "--fast",
                "--from-frame",
                "4",
                "--frames",
                "3",
                "--per-frame",
            ]),
        0,
    );
    assert_eq!(report["action"], "bench");
    assert_eq!(report["correctness_checked"], false);
    assert_eq!(report["timing_unit"], "ns");
    let lock: Value =
        serde_json::from_slice(&fs::read(dir.0.join("routes/lock.json")).unwrap()).unwrap();
    assert_eq!(report["lock_checksum"], lock["checksum"]);
    assert_eq!(report["core_blake3"]["reference"], lock["reference_blake3"]);
    let trials = report["cases"][0]["trials"].as_array().unwrap();
    assert_eq!(trials.len(), 4);
    for (index, side) in ["reference", "candidate", "candidate", "reference"]
        .iter()
        .enumerate()
    {
        let t = &trials[index];
        assert_eq!(t["side"], *side);
        assert_eq!(t["trial"], 1 + index / 2);
        assert_eq!(
            t["effective_options"]["pulse_stride"] == "2",
            *side == "reference"
        );
        assert_eq!(t["pre_roll"], 3);
        assert_eq!(t["measured_frames"], 3);
        assert_eq!(t["stats"]["frames"], 3);
        assert_eq!(report["aggregate"][side]["frames"], 6);
        let samples = t["samples"].as_array().unwrap();
        assert_eq!(samples.len(), 3);
        for (i, sample) in samples.iter().enumerate() {
            assert_eq!(sample["frame"], 4 + i);
            assert!(sample["ns"].is_u64());
        }
    }
    case(&super::report(&dir.0, &[], 1), "pulse", "fail");
}

#[test]
fn profiler_wait_reports_worker_pid_and_replays_original_inputs_before_interval() {
    let core = diagnostic();
    let mut plan = plan();
    plan["cases"][0]["choices"] = json!(["idle", "a"]);
    plan["cases"][0]["decisions"] = json!(2);
    plan["cases"][0]["hold"] = json!(1);
    let dir = fixture(plan, core, "state-single");
    let mut child = bench(&dir.0)
        .arg("--reference")
        .arg(core)
        .args([
            "--case",
            "pulse",
            "--from-frame",
            "2",
            "--wait-for-profiler",
        ])
        .env("RETROFLUX_SCENARIO", "state-single")
        .env("RETROFLUX_TRACE", "trace")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let trial = &report["cases"][0]["trials"][0];
    assert_eq!(trial["measured_frames"], 1);
    assert!(trial.get("samples").is_none());
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains(&format!("PID {}", trial["pid"]))
    );
    let trace = fs::read_to_string(dir.0.join("trace")).unwrap();
    let values: Vec<_> = trace
        .lines()
        .filter(|s| s.starts_with("input port=0 "))
        .map(|s| s.split_once("value=").unwrap().1)
        .collect();
    assert_eq!(values, ["0", "1"]);
}

#[test]
fn candidate_only_detects_short_trials_including_during_pre_roll_and_changed_content() {
    let core = diagnostic();
    let mut plan = plan();
    plan["cases"][0]["content"] = json!("game.diag");
    plan["cases"][0]["decisions"] = json!(1);
    let dir = fixture(plan, core, "save-normal");
    for (start, measured) in [("1", 1), ("3", 0)] {
        let report = read(
            bench(&dir.0)
                .arg("--candidate")
                .arg(core)
                .args(["--from-frame", start])
                .env("RETROFLUX_SCENARIO", "save-shutdown"),
            2,
        );
        assert!(report["aggregate"].is_null());
        let row = &report["cases"][0];
        assert!(
            row["error"].as_str().unwrap().contains("short replay"),
            "{row}"
        );
        assert_eq!(row["trials"][0]["measured_frames"], measured);
        assert_eq!(row["trials"][0]["shutdown"], true);
    }
    fs::write(dir.0.join("routes/game.diag"), b"different").unwrap();
    let report = read(
        bench(&dir.0)
            .arg("--candidate")
            .arg(core)
            .env("RETROFLUX_SCENARIO", "save-normal"),
        2,
    );
    assert_eq!(report["cases"][0]["trials"], json!([]));
}

#[test]
fn valid_but_substituted_recording_blocks_only_its_case_and_suppresses_aggregate() {
    let dir = frozen();
    fs::copy(
        dir.0.join("routes/reverse.rfr"),
        dir.0.join("routes/pulse.rfr"),
    )
    .unwrap();
    let report = read(
        bench(&dir.0).arg("--candidate").arg(pulse()).args([
            "--trials",
            "1",
            "--candidate-option",
            "pulse_stride=2",
        ]),
        2,
    );
    assert!(report["aggregate"].is_null());
    assert!(
        report["cases"][0]["error"]
            .as_str()
            .unwrap()
            .contains("recording differs")
    );
    assert_eq!(
        report["cases"][1]["trials"][0]["effective_options"]["pulse_stride"],
        "2"
    );
    assert_eq!(report["cases"][1]["summary"]["candidate"]["frames"], 9);
}

#[test]
fn invalid_selections_and_profiler_combinations_do_not_start_trials() {
    let dir = frozen();
    check(&mut bench(&dir.0), 2);
    for args in [
        vec!["--case", "absent"],
        vec!["--from-frame", "0"],
        vec!["--trials", "0"],
        vec!["--frames", "0"],
        vec!["--from-frame", "9", "--frames", "2"],
        vec!["--from-frame", "18446744073709551615"],
        vec!["--wait-for-profiler"],
        vec!["--case", "pulse", "--wait-for-profiler", "--trials", "2"],
        vec!["--candidate-option", "pulse_stride=2"],
    ] {
        assert!(check(bench(&dir.0).arg("--reference").arg(pulse()).args(args), 2).is_empty());
    }
}

#[test]
fn ranking_uses_pooled_throughput_and_signed_extra_time_per_trial() {
    let dir = frozen();
    let report = read(
        bench(&dir.0)
            .arg("--reference")
            .arg(pulse())
            .arg("--candidate")
            .arg(pulse())
            .args(["--trials", "2", "--verify-first"]),
        0,
    );
    let totals = &report["aggregate"];
    let ratio =
        totals["candidate"]["fps"].as_f64().unwrap() / totals["reference"]["fps"].as_f64().unwrap();
    assert!((report["comparison"]["speedup"].as_f64().unwrap() - ratio).abs() < 1e-9);
    let rows = report["comparison"]["ranked_cases"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let mut previous = f64::INFINITY;
    for row in rows {
        let case = report["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == row["id"])
            .unwrap();
        let time = |side: &str| case["summary"][side]["elapsed_ns"].as_f64().unwrap();
        let extra = row["extra_ms_per_trial"].as_f64().unwrap();
        assert!((extra - (time("candidate") - time("reference")) / 2e6).abs() < 1e-9);
        assert!(extra <= previous);
        previous = extra;
    }
}

#[test]
fn paired_text_report_distinguishes_trial_counts_from_frame_weighted_totals() {
    let dir = frozen();
    let text = check(
        bench_text(&dir.0)
            .arg("--reference")
            .arg(pulse())
            .arg("--candidate")
            .arg(pulse())
            .args(["--trials", "2", "--from-frame", "4", "--frames", "3"]),
        0,
    );
    assert!(
        text.contains("Timing only — use suite run for correctness."),
        "{text}"
    );
    assert!(text.contains("Candidate throughput:"));
    let (cases, totals) = text
        .split_once("All selected cases (frame-weighted)")
        .unwrap();
    for id in ["pulse", "reverse"] {
        assert!(cases.contains(&format!("{id} · frames 4–6")), "{text}");
    }
    for side in ["reference", "candidate"] {
        for trial in ["#1", "#2"] {
            let matching = cases
                .lines()
                .filter(|line| line.split_whitespace().take(3).eq([trial, side, "3"]));
            assert_eq!(matching.count(), 2, "{text}");
        }
        assert!(
            totals
                .lines()
                .any(|line| line.split_whitespace().take(2).eq([side, "12"])),
            "{text}"
        );
    }
    assert!(
        totals.contains("Candidate time per frame:") && totals.contains("× reference"),
        "{text}"
    );
    assert!(
        totals.contains("median µs") && totals.contains("p99 µs"),
        "{text}"
    );
}

#[test]
fn blocked_verification_suppresses_every_trial_even_when_another_case_matches() {
    let dir = frozen();
    fs::copy(
        dir.0.join("routes/reverse.rfr"),
        dir.0.join("routes/pulse.rfr"),
    )
    .unwrap();
    let report = read(
        bench(&dir.0)
            .arg("--reference")
            .arg(pulse())
            .arg("--candidate")
            .arg(pulse())
            .arg("--verify-first"),
        2,
    );
    assert_eq!(report["verification_requested"], true);
    assert_eq!(report["correctness_checked"], false);
    assert!(
        report["cases"][0]["error"]
            .as_str()
            .unwrap()
            .contains("recording differs")
    );
    assert_eq!(report["cases"][1]["verification"]["frames"], 9);
    assert!(
        report["cases"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["trials"] == json!([]))
    );
}

#[test]
fn blocked_text_report_keeps_the_other_case_but_omits_totals() {
    let dir = frozen();
    fs::copy(
        dir.0.join("routes/reverse.rfr"),
        dir.0.join("routes/pulse.rfr"),
    )
    .unwrap();
    let text = check(
        bench_text(&dir.0)
            .arg("--candidate")
            .arg(pulse())
            .args(["--trials", "1"]),
        2,
    );
    let (blocked, passing) = text.split_once("reverse · frames 1–9").unwrap();
    assert!(
        blocked.contains("BLOCKED: candidate trial 1: recording differs"),
        "{text}"
    );
    assert!(
        passing
            .lines()
            .any(|line| line.split_whitespace().take(3).eq(["#1", "candidate", "9"])),
        "{text}"
    );
    assert!(!text.contains("All selected cases"), "{text}");
    assert!(!text.contains("Candidate time per frame"), "{text}");
}
