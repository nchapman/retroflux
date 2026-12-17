use super::*;

fn short_recording(scenario: &str) -> TestDir {
    let mut plan = plan();
    plan["cases"][0]["decisions"] = json!(2);
    plan["cases"][0]["hold"] = json!(1);
    fixture(plan, diagnostic(), scenario)
}

#[test]
fn replay_catches_transient_and_late_ram_corruption_without_av_drift() {
    let dir = short_recording("state-memory");
    let args = ["--replay-memory", "system,vram"];
    let ok = probes(&dir.0, diagnostic(), "state-memory", &args, 0);
    assert_eq!(ok["replay_memory"], json!(["system", "vram"]));
    probe(&ok, "state", "pass");
    for (scenario, frame) in [("state-memory-transient", 1), ("state-memory-late", 2)] {
        probe(
            &probes(&dir.0, diagnostic(), scenario, &[], 0),
            "state",
            "pass",
        );
        let result = probes(&dir.0, diagnostic(), scenario, &args, 1);
        assert_eq!(
            result["transition_coverage"]["probes"]["state"]["exercised_cases"],
            1
        );
        let state = probe(&result, "state", "fail");
        assert_eq!(state["first_mismatch"], frame);
        assert!(state["detail"].as_str().unwrap().contains("system differs"));
    }
}

#[test]
fn unavailable_or_invalid_replay_memory_blocks_instead_of_matching() {
    let dir = short_recording("state-memory");
    for (scenario, reason) in [
        ("state-memory-invalid", "invalid"),
        ("state-context-static", "unavailable"),
    ] {
        let result = probes(
            &dir.0,
            diagnostic(),
            scenario,
            &["--replay-memory", "system"],
            2,
        );
        let detail = probe(&result, "state", "blocked")["detail"]
            .as_str()
            .unwrap();
        assert!(
            detail.contains("system") && detail.contains(reason),
            "{detail}"
        );
    }
}

#[test]
fn persistent_memory_is_only_compared_with_full_context() {
    let dir = short_recording("state-context");
    let core = diagnostic();
    for invalid in ["save", "rtc", "audio", "system,system", "typo"] {
        check(
            suite(&dir.0, "transitions", core).args(["--replay-memory", invalid]),
            2,
        );
    }
    let result = probes(
        &dir.0,
        core,
        "state-context",
        &["--host-owned-saves", "--replay-memory", "save,rtc"],
        0,
    );
    probe(&result, "save-ownership", "pass");
    probe(&result, "full-context", "pass");
    let result = probes(
        &dir.0,
        core,
        "state-context",
        &["--full-context", "--replay-memory", "save,rtc"],
        1,
    );
    assert!(
        probe(&result, "state", "fail")["detail"]
            .as_str()
            .unwrap()
            .contains("audio")
    );
    probe(&result, "full-context", "pass");
}
