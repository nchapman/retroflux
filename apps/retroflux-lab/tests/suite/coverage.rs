use super::*;

#[test]
fn repeated_checkpoints_cannot_inflate_exercised_case_counts() {
    let dir = frozen();
    let args = [
        "--fast",
        "--checkpoint",
        "1",
        "--checkpoint",
        "2",
        "--min-exercised",
        "state=2",
    ];
    let result = probes(&dir.0, pulse(), "", &args, 2);
    assert_eq!(result["passed"], 1);
    assert_eq!(result["blocked"], 0);
    let coverage = &result["transition_coverage"];
    assert_eq!(coverage["selected_cases"], 1);
    assert_eq!(coverage["probes"]["state"]["pass"], 2);
    assert_eq!(coverage["probes"]["state"]["exercised_cases"], 1);
    assert_eq!(coverage["probes"]["reset"]["pass"], 1);
    assert!(coverage["probes"].get("full-context").is_none());
    assert_eq!(coverage["unmet"].as_array().unwrap().len(), 1);
    let text = check(suite(&dir.0, "transitions", pulse()).args(args), 2);
    assert!(
        text.contains("BLOCKED  Cases: 1 passed, 0 failed, 0 blocked"),
        "{text}"
    );
    assert!(
        text.contains("BLOCKED coverage: state: exercised 1 of 1 selected cases; need at least 2")
    );
}

#[test]
fn transition_report_keeps_timings_optional_and_explains_probe_names() {
    let dir = frozen();
    let run = |flags: &[&str]| {
        check(
            suite(&dir.0, "transitions", pulse())
                .args(["--fast", "--checkpoint", "0", "--replay-length", "1"])
                .args(flags),
            0,
        )
    };
    let text = run(&[]);
    assert!(text.contains("PASS state checkpoint 0 (frame 1)"), "{text}");
    assert!(!text.contains(" ns"), "{text}");
    assert!(
        text.contains("Exercised") && text.contains("PASS  Cases:"),
        "{text}"
    );
    let verbose = run(&["-v"]);
    assert!(
        verbose.contains("capture") && verbose.contains(" ns"),
        "{verbose}"
    );
    let out = suite(&dir.0, "transitions", pulse())
        .args(["--min-exercised", "save-ownership=1"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(
        error.contains("--host-owned-saves") && error.contains("--min-exercised"),
        "{error}"
    );
}

#[test]
fn skips_never_count_as_exercised_and_keep_the_reason() {
    let mut plan = plan();
    plan["cases"][0]["decisions"] = json!(2);
    plan["cases"][0]["hold"] = json!(1);
    let dir = fixture(plan, diagnostic(), "state-context-static");
    let result = probes(
        &dir.0,
        diagnostic(),
        "state-context-static",
        &["--host-owned-saves", "--min-exercised", "save-ownership=1"],
        2,
    );
    let totals = &result["transition_coverage"]["probes"]["save-ownership"];
    assert_eq!(totals["skip"], 1);
    assert_eq!(
        totals["skip_reasons"]["segment left save RAM and RTC unchanged"],
        1
    );
    assert_eq!(totals["exercised_cases"], 0);
    assert_eq!(totals["not_started_cases"], 0);
    assert_eq!(result["failed"], 0);
}

#[test]
fn coverage_includes_failed_and_blocked_observations_without_waiving_failures() {
    let dir = frozen();
    let result = probes(
        &dir.0,
        pulse(),
        "",
        &[
            "--candidate-option",
            "pulse_stride=2",
            "--min-exercised",
            "reset=2",
        ],
        2,
    );
    let reset = &result["transition_coverage"]["probes"]["reset"];
    assert_eq!(reset["fail"], 2);
    // Divergence during the required prefix prevents both actual resets.
    assert_eq!(reset["exercised_cases"], 0);
    assert_eq!(result["failed"], 2);
    fs::remove_file(dir.0.join("routes/pulse.rfm")).unwrap();
    let result = probes(&dir.0, pulse(), "", &[], 2);
    let state = &result["transition_coverage"]["probes"]["state"];
    assert_eq!(state["blocked"], 1);
    assert_eq!(state["pass"], 1);
    assert_eq!(state["exercised_cases"], 1);
    for invalid in ["full-context=1", "state=0", "state", "state=many"] {
        check(
            suite(&dir.0, "transitions", pulse()).args(["--min-exercised", invalid]),
            2,
        );
    }
}
