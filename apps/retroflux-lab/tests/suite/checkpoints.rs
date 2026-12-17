use super::*;

fn short(frames: u32, scenario: &str) -> TestDir {
    let mut plan = plan();
    plan["cases"][0]["decisions"] = json!(1);
    plan["cases"][0]["hold"] = json!(frames);
    plan["cases"][0]["milestones"][0]["frame"] = json!(1);
    fixture(plan, diagnostic(), scenario)
}

#[test]
fn targeted_ownership_detects_rollback_before_the_default_window() {
    let scenario = "state-context-early";
    let dir = short(2, scenario);
    let run = |scenario, args: &[&str], code| probes(&dir.0, diagnostic(), scenario, args, code);
    let default = run(scenario, &["--host-owned-saves"], 0);
    let skipped = probe(&default, "save-ownership", "skip");
    assert_eq!(skipped["checkpoint"], 1);
    assert_eq!(skipped["window_end"], 2);
    let args = [
        "--host-owned-saves",
        "--checkpoint",
        "0",
        "--replay-length",
        "1",
    ];
    let targeted = run(scenario, &args, 0);
    for name in ["save-ownership", "full-context"] {
        let result = probe(&targeted, name, "pass");
        assert_eq!(result["checkpoint"], 0);
        assert_eq!(result["window_end"], 1);
    }
    for args in [&args[..], &["--host-owned-saves", "--discover-save-change"]] {
        let rollback = run("state-context-early-rollback", args, 1);
        let failed = probe(&rollback, "save-ownership", "fail");
        assert_eq!(failed["first_mismatch"], 1);
        probe(&rollback, "full-context", "pass");
    }
}

#[test]
fn discovery_includes_rtc_and_distinguishes_no_checkpoint_from_unchanged_segment() {
    for scenario in ["state-context-delayed-rtc", "state-context-static"] {
        let dir = short(2, scenario);
        let report = probes(
            &dir.0,
            diagnostic(),
            scenario,
            &[
                "--discover-save-change",
                "--host-owned-saves",
                "--replay-length",
                "1",
            ],
            0,
        );
        for name in ["save-ownership", "full-context"] {
            if scenario == "state-context-static" {
                let skipped = probe(&report, name, "skip");
                assert!(skipped["checkpoint"].is_null());
                assert!(
                    skipped["detail"]
                        .as_str()
                        .unwrap()
                        .contains("no discovered checkpoint")
                );
            } else {
                let pass = probe(&report, name, "pass");
                assert_eq!(pass["checkpoint"], 1);
                assert_eq!(pass["window_end"], 2);
            }
        }
        probe(&report, "reset", "pass");
        probe(&report, "battery", "skip");
    }
}

#[test]
fn independent_runs_report_first_mismatch_even_when_later_checkpoint_passes() {
    let scenario = "state-context-early";
    let dir = short(2, scenario);
    let args = ["--checkpoint", "0", "--checkpoint", "1", "--full-context"];
    let report = probes(&dir.0, diagnostic(), scenario, &args, 1);
    let all = case(&report, "pulse", "fail")["transitions"]
        .as_array()
        .unwrap();
    assert_eq!(all.len(), 6);
    for name in ["reset", "battery"] {
        assert!(probe(&report, name, "pass")["checkpoint"].is_null());
    }
    for name in ["state", "full-context"] {
        let runs: Vec<_> = all.iter().filter(|p| p["name"] == name).collect();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0]["checkpoint"], 0);
        assert_eq!(runs[0]["window_end"], 2);
        assert_eq!(runs[1]["checkpoint"], 1);
        assert_eq!(runs[1]["status"], "pass");
    }
    assert_eq!(probe(&report, "state", "fail")["first_mismatch"], 1);
    probe(&report, "full-context", "pass");
    let text = check(
        suite(&dir.0, "transitions", diagnostic())
            .env("RETROFLUX_SCENARIO", scenario)
            .args(args),
        1,
    );
    assert!(
        text.contains(
            "FAIL state checkpoint 0 (frames 1–2): after restore: audio differs at frame 1"
        ),
        "{text}"
    );
    assert!(text.contains("PASS state checkpoint 1"), "{text}");
}

#[test]
fn one_live_step_allows_only_after_load_and_limits_are_enforced() {
    let scenario = "state-context-early";
    let dir = short(1, scenario);
    let run = |args: &[&str], code| probes(&dir.0, diagnostic(), scenario, args, code);
    probe(&run(&[], 0), "state", "skip");
    let report = run(
        &[
            "--host-owned-saves",
            "--checkpoint",
            "0",
            "--checkpoint",
            "1",
        ],
        2,
    );
    assert_eq!(probe(&report, "save-ownership", "pass")["window_end"], 1);
    let all = case(&report, "pulse", "blocked")["transitions"]
        .as_array()
        .unwrap();
    assert_eq!(
        all.iter()
            .filter(|p| p["checkpoint"] == 1 && p["status"] == "blocked")
            .count(),
        2
    );
    probe(&report, "battery", "pass");
    let excess = run(&["--checkpoint", "0"].repeat(17), 2);
    assert!(
        probe(&excess, "state", "blocked")["detail"]
            .as_str()
            .unwrap()
            .contains("at most 16")
    );
    for args in [
        &["--replay-length", "0"][..],
        &["--replay-length", "3601"],
        &["--checkpoint", "0", "--discover-save-change"],
    ] {
        let out = suite(&dir.0, "transitions", diagnostic())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8(out.stderr).unwrap().contains(args[0]));
    }
}

#[test]
fn terminal_shutdown_is_not_a_replay_step() {
    let scenario = "state-context-early";
    let dir = short(3, scenario);
    let report = probes(
        &dir.0,
        diagnostic(),
        scenario,
        &["--checkpoint", "1", "--checkpoint", "2"],
        2,
    );
    assert_eq!(probe(&report, "state", "pass")["window_end"], 2);
    probe(&report, "battery", "pass");
    probe(&report, "reset", "pass");
}
