#![cfg(unix)]

#[path = "suite/bench.rs"]
mod bench;
#[path = "suite/checkpoints.rs"]
mod checkpoints;
#[path = "suite/coverage.rs"]
mod coverage;
#[path = "suite/firmware.rs"]
mod firmware;
#[path = "suite/minimize.rs"]
mod minimize;
#[path = "suite/project.rs"]
mod project;
#[path = "suite/replay_memory.rs"]
mod replay_memory;
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use retroflux_recording::Replay;
use serde_json::{Value, json};
use support::TestDir;

// Build each library once so parallel tests never republish a worker's live path.
fn diagnostic() -> &'static Path {
    static CORE: OnceLock<PathBuf> = OnceLock::new();
    CORE.get_or_init(|| support::build_core("retroflux-test-core"))
}

fn pulse() -> &'static Path {
    static CORE: OnceLock<PathBuf> = OnceLock::new();
    CORE.get_or_init(|| support::build_core("retroflux-pulse-libretro"))
}

fn plan() -> Value {
    let fast = json!({
        "id": "pulse", "recording": "pulse.rfr", "goal": "See both colors",
        "choices": ["idle", "b"], "decisions": 3, "hold": 3,
        "fast": true, "tags": ["video"],
        "milestones": [{"frame": 2, "label": "bar"}]
    });
    let mut slow = fast.clone();
    slow["id"] = json!("reverse");
    slow["recording"] = json!("reverse.rfr");
    slow["choices"] = json!(["b", "right+b"]);
    slow["fast"] = json!(false);
    json!({"version": 1, "cases": [fast, slow]})
}

fn setup(plan: &Value) -> TestDir {
    let dir = TestDir::new("suite");
    fs::create_dir(dir.0.join("routes")).unwrap();
    write_plan(&dir.0, plan);
    dir
}

fn write_plan(dir: &Path, plan: &Value) {
    fs::write(dir.join("routes/plan.json"), plan.to_string()).unwrap();
}

fn suite(dir: &Path, action: &str, core: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.current_dir(dir).args(["suite", action]);
    match action {
        "generate" | "inspect" => cmd.arg("routes/plan.json"),
        "freeze" => cmd.args([
            "routes/plan.json",
            "--review",
            "routes/review.json",
            "--output",
            "routes/lock.json",
        ]),
        "run" | "transitions" => cmd.args(["routes/lock.json", "--candidate"]).arg(core),
        _ => unreachable!(),
    };
    cmd.arg("--reference").arg(core);
    cmd
}

fn check(cmd: &mut Command, code: i32) -> String {
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{cmd:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn inspect(dir: &Path) -> Value {
    let out = check(suite(dir, "inspect", pulse()).arg("--json"), 0);
    fs::write(dir.join("routes/review.json"), &out).unwrap();
    serde_json::from_str(&out).unwrap()
}

fn frozen() -> TestDir {
    let dir = setup(&plan());
    check(&mut suite(&dir.0, "generate", pulse()), 0);
    inspect(&dir.0);
    check(&mut suite(&dir.0, "freeze", pulse()), 0);
    dir
}

fn fixture(mut plan: Value, core: &Path, scenario: &str) -> TestDir {
    plan["cases"].as_array_mut().unwrap().truncate(1);
    let dir = setup(&plan);
    fs::write(dir.0.join("routes/game.diag"), b"test\0data").unwrap();
    for action in ["generate", "inspect", "freeze"] {
        let out = check(
            suite(&dir.0, action, core)
                .env("RETROFLUX_SCENARIO", scenario)
                .arg("--json"),
            0,
        );
        if action == "inspect" {
            fs::write(dir.0.join("routes/review.json"), out).unwrap();
        }
    }
    dir
}

fn report(dir: &Path, args: &[&str], code: i32) -> Value {
    let out = check(suite(dir, "run", pulse()).arg("--json").args(args), code);
    serde_json::from_str(&out).unwrap()
}

fn case<'a>(report: &'a Value, id: &str, status: &str) -> &'a Value {
    let row = report["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .unwrap_or_else(|| panic!("missing {id}: {report}"));
    assert_eq!(row["status"], status, "{report}");
    row
}

#[test]
fn legacy_plan_generates_legacy_bytes_but_freezes_with_canonical_keys() {
    let mut plan = plan();
    let first = plan["cases"][0].as_object_mut().unwrap();
    first.remove("recording");
    first.insert("movie".into(), json!("pulse.rfm"));
    let dir = setup(&plan);
    check(&mut suite(&dir.0, "generate", pulse()), 0);
    let routes = dir.0.join("routes");
    assert!(
        fs::read(routes.join("pulse.rfm"))
            .unwrap()
            .starts_with(b"RFXINPT\x01")
    );
    assert!(
        fs::read(routes.join("reverse.rfr"))
            .unwrap()
            .starts_with(b"RFXRECD\x01")
    );
    inspect(&dir.0);
    check(&mut suite(&dir.0, "freeze", pulse()), 0);
    let lock: Value = serde_json::from_slice(&fs::read(routes.join("lock.json")).unwrap()).unwrap();
    let first = &lock["plan"]["cases"][0];
    assert_eq!(first["recording"], "pulse.rfm");
    assert!(first.get("movie").is_none());
    let pin = &lock["expected"]["pulse"];
    assert!(pin["recording_checksum"].is_string());
    assert!(pin.get("movie_checksum").is_none());
    assert_eq!(report(&dir.0, &[], 0)["lock_checksum"], lock["checksum"]);
}

#[test]
fn generated_recordings_and_lock_are_relative_to_the_plan_and_replay_without_it() {
    let dir = frozen();
    let mut recording = Replay::open(&dir.0.join("routes/pulse.rfr")).unwrap();
    let masks: Vec<_> = (0..recording.frames())
        .map(|_| recording.read_frame().unwrap()[0])
        .collect();
    assert_eq!(masks, [0, 0, 0, 1, 1, 1, 1, 1, 1]);
    fs::remove_file(dir.0.join("routes/plan.json")).unwrap();
    let all = report(&dir.0, &[], 0);
    assert_eq!(all["cases"].as_array().unwrap().len(), 2);
    for id in ["pulse", "reverse"] {
        assert_eq!(case(&all, id, "pass")["frame"], 9);
    }
    for (args, id) in [
        (&["--fast"][..], "pulse"),
        (&["--case", "reverse"], "reverse"),
    ] {
        let selected = report(&dir.0, args, 0);
        assert_eq!(selected["cases"].as_array().unwrap().len(), 1);
        case(&selected, id, "pass");
        if args[0] == "--case" {
            assert_eq!(selected["case_id"], id);
            assert_eq!(selected["selection"], "case");
        }
    }
}

#[test]
fn parallel_replay_preserves_manifest_order_and_duplicate_ownership() {
    let dir = setup(&plan());
    check(&mut suite(&dir.0, "generate", pulse()), 0);
    fs::copy(
        dir.0.join("routes/pulse.rfr"),
        dir.0.join("routes/reverse.rfr"),
    )
    .unwrap();
    inspect(&dir.0);
    check(&mut suite(&dir.0, "freeze", pulse()), 0);
    let serial = report(&dir.0, &[], 0);
    assert_eq!(serial["cases"][1]["duplicate_of"], "pulse");
    assert_eq!(report(&dir.0, &["--jobs", "2"], 0), serial);
    assert_eq!(
        report(&dir.0, &["-j32", "--fast"], 0),
        report(&dir.0, &["--fast"], 0)
    );
    for n in ["0", "33", "many"] {
        check(suite(&dir.0, "run", pulse()).args(["--jobs", n]), 2);
    }
}

#[test]
fn passing_fast_report_is_explicitly_partial_when_other_recording_is_missing() {
    let dir = frozen();
    fs::remove_file(dir.0.join("routes/reverse.rfr")).unwrap();
    let fast = report(&dir.0, &["--fast"], 0);
    assert_eq!(fast["selection"], "fast");
    assert_eq!(fast["full_suite"], false);
    assert_eq!(fast["selected"], 1);
    assert_eq!(fast["total"], 2);
    let text = check(suite(&dir.0, "run", pulse()).arg("--fast"), 0);
    assert!(text.contains("Subset: 1 of 2"), "{text}");
    let all = report(&dir.0, &["--candidate-option", "pulse_stride=2"], 2);
    assert_eq!(all["full_suite"], true);
    case(&all, "pulse", "fail");
    case(&all, "reverse", "blocked");
    assert_eq!(
        report(
            &dir.0,
            &["--jobs", "2", "--candidate-option", "pulse_stride=2"],
            2
        ),
        all
    );
}

#[test]
fn freeze_cannot_substitute_another_recording_after_inspection() {
    let dir = setup(&plan());
    check(&mut suite(&dir.0, "generate", pulse()), 0);
    inspect(&dir.0);
    fs::copy(
        dir.0.join("routes/reverse.rfr"),
        dir.0.join("routes/pulse.rfr"),
    )
    .unwrap();
    let out = check(&mut suite(&dir.0, "freeze", pulse()), 2);
    assert!(out.contains("changed since inspection"), "{out}");
    assert!(!dir.0.join("routes/lock.json").exists());
}

fn probes(dir: &Path, core: &Path, scenario: &str, args: &[&str], code: i32) -> Value {
    let out = check(
        suite(dir, "transitions", core)
            .env("RETROFLUX_SCENARIO", scenario)
            .arg("--json")
            .args(args),
        code,
    );
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["action"], "transitions");
    report
}

fn probe<'a>(report: &'a Value, name: &str, status: &str) -> &'a Value {
    let checks = report["cases"][0]["transitions"].as_array().unwrap();
    let result = checks.iter().find(|r| r["name"] == name).unwrap();
    assert_eq!(result["status"], status, "{report}");
    result
}

#[test]
fn transition_sweep_uses_the_lock_and_private_workers() {
    let dir = frozen();
    let result = probes(&dir.0, pulse(), "", &["--fast"], 0);
    assert_eq!(result["selected"], 1);
    assert_eq!(
        result["cases"][0]["transitions"].as_array().unwrap().len(),
        3
    );
    assert!(probe(&result, "reset", "pass")["timings_ns"]["reset"].is_u64());
    for name in ["state", "battery"] {
        let row = probe(&result, name, "pass");
        assert!(row["bytes"].as_u64().unwrap() > 0);
        assert!(row["timings_ns"]["capture"].is_u64());
        assert!(row["timings_ns"]["restore"].is_u64());
    }
    let mismatch = probes(
        &dir.0,
        pulse(),
        "",
        &["--case", "reverse", "--candidate-option", "pulse_stride=2"],
        1,
    );
    assert!(
        probe(&mismatch, "reset", "fail")["detail"]
            .as_str()
            .unwrap()
            .contains("before reset")
    );
    probe(&mismatch, "state", "pass");
    probe(&mismatch, "battery", "pass");
    assert!(!dir.0.join(".retroflux").exists());
    fs::copy(
        dir.0.join("routes/reverse.rfr"),
        dir.0.join("routes/pulse.rfr"),
    )
    .unwrap();
    let invalid = probes(&dir.0, pulse(), "", &[], 2);
    case(&invalid, "pulse", "blocked");
    case(&invalid, "reverse", "pass");
}

#[test]
fn host_owned_saves_require_preservation_and_exact_context_replay() {
    let core = diagnostic();
    let mut plan = plan();
    plan["cases"][0]["decisions"] = json!(2);
    plan["cases"][0]["hold"] = json!(1);
    let dir = fixture(plan.clone(), core, "state-context");
    let args = ["--host-owned-saves"];
    let result = probes(&dir.0, core, "state-context", &args, 0);
    case(&result, "pulse", "pass");
    probe(&result, "save-ownership", "pass");
    probe(&result, "full-context", "pass");
    probe(&result, "reset", "pass");
    probe(&result, "battery", "pass");

    let unchanged = fixture(plan, core, "state-context-static");
    let result = probes(&unchanged.0, core, "state-context-static", &args, 0);
    probe(&result, "save-ownership", "skip");
    probe(&result, "full-context", "pass");

    for scenario in ["state-context-rollback", "state-context-rtc-rollback"] {
        let result = probes(&dir.0, core, scenario, &args, 1);
        probe(&result, "save-ownership", "fail");
        probe(&result, "full-context", "pass");
    }
}

#[test]
fn host_owned_saves_do_not_excuse_replay_drift() {
    let core = diagnostic();
    let mut plan = plan();
    plan["cases"][0]["decisions"] = json!(2);
    plan["cases"][0]["hold"] = json!(1);
    let dir = fixture(plan, core, "state-audio-drift");
    let result = probes(
        &dir.0,
        core,
        "state-audio-drift",
        &["--host-owned-saves"],
        1,
    );
    probe(&result, "full-context", "fail");
    probe(&result, "save-ownership", "skip");
    let rejected = probes(
        &dir.0,
        core,
        "state-reject-restore",
        &["--host-owned-saves"],
        2,
    );
    assert_eq!(
        probe(&rejected, "save-ownership", "blocked")["detail"],
        "state restore failed"
    );
}

#[test]
fn full_context_rewinds_ram_and_rtc_without_masking_state_failure() {
    let core = diagnostic();
    let mut plan = plan();
    plan["cases"][0]["decisions"] = json!(2);
    plan["cases"][0]["hold"] = json!(1);
    let dir = fixture(plan, core, "state-context");
    let result = probes(&dir.0, core, "state-context", &["--full-context"], 1);
    case(&result, "pulse", "fail");
    probe(&result, "reset", "pass");
    probe(&result, "battery", "pass");
    assert_eq!(
        probe(&result, "state", "fail")["detail"],
        "after restore: audio differs at frame 2"
    );
    let context = probe(&result, "full-context", "pass");
    assert_eq!(context["bytes"], 4 + 4 + 2);
    assert!(context["timings_ns"]["restore"].is_u64());

    let resized = probes(&dir.0, core, "state-context-resize", &["--full-context"], 2);
    probe(&resized, "state", "fail");
    // Loading state first would rewind the frame counter and hide the size change.
    assert_eq!(
        probe(&resized, "full-context", "blocked")["detail"],
        "save RAM or RTC restore failed"
    );
}

#[test]
fn restored_audio_drift_fails_even_when_reset_matches_and_battery_is_absent() {
    let core = diagnostic();
    let mut plan = plan();
    plan["cases"].as_array_mut().unwrap().truncate(1);
    plan["cases"][0]["decisions"] = json!(2);
    plan["cases"][0]["hold"] = json!(1);
    let dir = fixture(plan, core, "state-single");
    let unsupported = probes(&dir.0, core, "state-single", &["--full-context"], 0);
    probe(&unsupported, "state", "skip");
    probe(&unsupported, "full-context", "skip");
    let drift = probes(&dir.0, core, "state-audio-drift", &["--full-context"], 1);
    probe(&drift, "reset", "pass");
    probe(&drift, "battery", "skip");
    assert!(
        probe(&drift, "state", "fail")["detail"]
            .as_str()
            .unwrap()
            .contains("audio differs at frame 2")
    );
    assert_eq!(
        probe(&drift, "full-context", "fail")["detail"],
        "after restore: audio differs at frame 2"
    );
    let rejected = probes(&dir.0, core, "state-reject", &["--full-context"], 2);
    probe(&rejected, "state", "blocked");
    probe(&rejected, "full-context", "blocked");
}

#[test]
fn suite_reports_simultaneous_channels_and_the_first_changed_memory_byte() {
    let mut plan = plan();
    plan["cases"][0]["choices"] = json!(["a", "right+a"]);
    plan["cases"][0]["compare"] = json!("video,system,audio,av");
    let dir = fixture(plan, diagnostic(), "diff");
    let out = check(
        suite(&dir.0, "run", diagnostic())
            .env("RETROFLUX_SCENARIO", "diff")
            .args(["--json", "--candidate-option", "diagnostic_mode=second"]),
        1,
    );
    let report: Value = serde_json::from_str(&out).unwrap();
    let row = case(&report, "pulse", "fail");
    assert_eq!(row["frame"], 1);
    assert_eq!(row["details"][1], "system: offset 0x0002: 0x00 vs 0x01");
    assert_eq!(
        row["differences"],
        json!([
            {"channel": "video"},
            {"channel": "system", "offset": 2, "reference": 0, "candidate": 1},
            {"channel": "audio"}
        ])
    );
}

#[test]
fn stride_change_reports_the_first_difference() {
    let dir = frozen();
    let args = ["--candidate-option", "pulse_stride=2"];
    let changed = report(&dir.0, &args, 1);
    for id in ["pulse", "reverse"] {
        assert_eq!(case(&changed, id, "fail")["frame"], 2);
    }
    let text = check(suite(&dir.0, "run", pulse()).args(args), 1);
    assert!(text.contains("FAIL") && text.contains("pulse"), "{text}");
}

#[test]
fn missing_recording_blocks_only_its_case() {
    let dir = frozen();
    fs::remove_file(dir.0.join("routes/pulse.rfr")).unwrap();
    let result = report(&dir.0, &[], 2);
    case(&result, "pulse", "blocked");
    case(&result, "reverse", "pass");
    let text = check(&mut suite(&dir.0, "run", pulse()), 2);
    for (status, id) in [("BLOCKED", "pulse"), ("PASS", "reverse")] {
        assert!(
            text.lines()
                .any(|line| line.contains(status) && line.contains(id)),
            "{text}"
        );
    }
}

#[test]
fn lock_rejects_a_different_valid_recording_of_the_same_length_and_corrupt_bytes() {
    let dir = frozen();
    let path = dir.0.join("routes/pulse.rfr");
    let mut original = fs::read(&path).unwrap();
    fs::copy(dir.0.join("routes/reverse.rfr"), &path).unwrap();
    case(&report(&dir.0, &[], 2), "pulse", "blocked");
    *original.last_mut().unwrap() ^= 1;
    fs::write(path, original).unwrap();
    case(&report(&dir.0, &[], 2), "pulse", "blocked");
}

#[test]
fn suite_generation_accepts_the_full_playtest_budget() {
    let mut plan = plan();
    plan["cases"][0]["decisions"] = json!(256);
    plan["cases"][0]["hold"] = json!(1);
    let dir = setup(&plan);
    check(&mut suite(&dir.0, "generate", pulse()), 0);
    let route = retroflux_recording::Replay::open(&dir.0.join("routes/pulse.rfr")).unwrap();
    assert_eq!(route.frames(), 256);
}

#[test]
fn invalid_plans_cannot_generate_recordings() {
    let mut over_budget = plan();
    over_budget["cases"][0]["decisions"] = json!(257);
    let mut version = plan();
    version["version"] = json!(99);
    let mut duplicate = plan();
    duplicate["cases"][1]["id"] = json!("pulse");
    let mut ambiguous = plan();
    ambiguous["cases"][0]["movie"] = json!("other.rfm");
    for invalid in [
        over_budget,
        version,
        json!({"version": 1, "cases": []}),
        duplicate,
        ambiguous,
    ] {
        let dir = setup(&invalid);
        check(&mut suite(&dir.0, "generate", pulse()), 2);
        assert!(!dir.0.join("routes/pulse.rfr").exists());
    }
}

#[test]
fn freeze_requires_reachable_milestones_for_every_case() {
    let mut plan = plan();
    let dir = setup(&plan);
    check(&mut suite(&dir.0, "generate", pulse()), 0);
    inspect(&dir.0);
    for milestones in [json!([]), json!([{"frame": 10, "label": "late"}])] {
        plan["cases"][1]["milestones"] = milestones;
        write_plan(&dir.0, &plan);
        check(&mut suite(&dir.0, "freeze", pulse()), 2);
        assert!(!dir.0.join("routes/lock.json").exists());
    }
}

#[test]
fn generate_and_freeze_never_overwrite_existing_files() {
    let dir = frozen();
    for (action, name) in [("freeze", "lock.json"), ("generate", "pulse.rfr")] {
        let path = dir.0.join("routes").join(name);
        fs::write(&path, b"keep me").unwrap();
        check(&mut suite(&dir.0, action, pulse()), 2);
        assert_eq!(fs::read(path).unwrap(), b"keep me");
    }
}

#[test]
fn inspection_flags_duplicates_and_freeze_blocks_gaps() {
    let mut plan = plan();
    plan["required_tags"] = json!(["video", "missing"]);
    let dir = setup(&plan);
    check(&mut suite(&dir.0, "generate", pulse()), 0);
    fs::copy(
        dir.0.join("routes/pulse.rfr"),
        dir.0.join("routes/reverse.rfr"),
    )
    .unwrap();
    let report = inspect(&dir.0);
    assert_eq!(report["missing_tags"], json!(["missing"]));
    assert_eq!(case(&report, "reverse", "pass")["duplicate_of"], "pulse");
    check(&mut suite(&dir.0, "freeze", pulse()), 2);
    assert!(!dir.0.join("routes/lock.json").exists());
}

#[test]
fn frozen_settings_apply_only_to_the_reference_and_edits_invalidate_the_lock() {
    let mut plan = plan();
    plan["reference_options"] = json!(["pulse_stride=2"]);
    plan["cases"][0]["milestones"] = json!([]);
    let dir = setup(&plan);
    check(suite(&dir.0, "generate", pulse()).arg("--json"), 0);
    inspect(&dir.0);
    plan["cases"][0]["milestones"] = json!([{"frame": 2, "label": "bar moved two columns"}]);
    write_plan(&dir.0, &plan);
    check(&mut suite(&dir.0, "freeze", pulse()), 0);
    case(&report(&dir.0, &[], 1), "pulse", "fail");
    case(
        &report(&dir.0, &["--candidate-option", "pulse_stride=2"], 0),
        "pulse",
        "pass",
    );
    let path = dir.0.join("routes/lock.json");
    let mut lock: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(lock["expected"]["pulse"]["options"]["pulse_stride"], "2");
    lock["plan"]["cases"][0]["compare"] = json!("audio");
    fs::write(&path, lock.to_string()).unwrap();
    check(&mut suite(&dir.0, "run", pulse()), 2);
}

#[test]
fn frozen_final_shutdown_allows_battery_transfer_but_not_live_operations() {
    let core = diagnostic();
    let mut plan = plan();
    plan["cases"].as_array_mut().unwrap().truncate(1);
    plan["cases"][0]["content"] = json!("game.diag");
    plan["cases"][0]["decisions"] = json!(1);
    plan["cases"][0]["hold"] = json!(1);
    plan["cases"][0]["milestones"][0]["frame"] = json!(1);
    let dir = fixture(plan, core, "save-shutdown");
    let report = probes(&dir.0, core, "save-shutdown", &[], 0);
    probe(&report, "reset", "skip");
    probe(&report, "state", "skip");
    probe(&report, "battery", "pass");
}

#[test]
fn matching_shutdown_after_the_only_milestone_cannot_pass_a_longer_recording() {
    let core = diagnostic();
    let mut plan = plan();
    plan["cases"].as_array_mut().unwrap().truncate(1);
    plan["cases"][0]["content"] = json!("game.diag");
    plan["cases"][0]["decisions"] = json!(1);
    plan["cases"][0]["milestones"][0]["frame"] = json!(1);
    let dir = setup(&plan);
    fs::write(dir.0.join("routes/game.diag"), b"test\0data").unwrap();
    for action in ["generate", "inspect", "freeze", "run"] {
        let out = check(
            suite(&dir.0, action, core)
                .env("RETROFLUX_SCENARIO", "save-normal")
                .arg("--json"),
            0,
        );
        if action == "inspect" {
            fs::write(dir.0.join("routes/review.json"), &out).unwrap();
            let changed = check(
                suite(&dir.0, "freeze", core).env("RETROFLUX_SCENARIO", "memory"),
                2,
            );
            assert!(changed.contains("changed since inspection"), "{changed}");
            assert!(!dir.0.join("routes/lock.json").exists());
        }
    }
    for scenario in ["save-shutdown", "memory"] {
        let out = check(
            suite(&dir.0, "run", core)
                .env("RETROFLUX_SCENARIO", scenario)
                .arg("--json"),
            2,
        );
        let row = serde_json::from_str(&out).unwrap();
        let blocked = case(&row, "pulse", "blocked");
        assert!(
            blocked["details"][0].as_str().unwrap().contains("frame 1"),
            "{row}"
        );
    }
}

#[test]
fn unexpected_early_shutdown_blocks_live_probes_and_battery_transfer() {
    let core = diagnostic();
    let mut plan = plan();
    plan["cases"][0]["content"] = json!("game.diag");
    let dir = fixture(plan, core, "save-normal");
    let result = probes(&dir.0, core, "save-shutdown", &[], 2);
    case(&result, "pulse", "blocked");
    assert_eq!(
        probe(&result, "reset", "blocked")["detail"],
        "reference diverged from frozen baseline at frame 1"
    );
    for name in ["state", "battery"] {
        assert_eq!(
            probe(&result, name, "blocked")["detail"],
            "shutdown at frame 1"
        );
    }
}

#[test]
fn resized_save_ram_blocks_battery_before_cold_restore() {
    let core = diagnostic();
    let mut plan = plan();
    plan["cases"][0]["content"] = json!("game.diag");
    let dir = fixture(plan, core, "save-resize");
    let result = probes(&dir.0, core, "save-resize", &[], 2);
    case(&result, "pulse", "blocked");
    probe(&result, "reset", "pass");
    let battery = probe(&result, "battery", "blocked");
    assert_eq!(battery["detail"], "save RAM size changed during replay");
    assert!(battery["timings_ns"].get("restore").is_none());
}

#[test]
fn changed_content_blocks_each_transition_before_measurement() {
    let core = diagnostic();
    let mut plan = plan();
    plan["cases"][0]["content"] = json!("game.diag");
    let dir = fixture(plan, core, "save-normal");
    fs::write(dir.0.join("routes/game.diag"), b"different").unwrap();
    let result = probes(&dir.0, core, "save-normal", &[], 2);
    case(&result, "pulse", "blocked");
    for name in ["reset", "state", "battery"] {
        let row = probe(&result, name, "blocked");
        assert_eq!(row["detail"], "content differs from frozen recording");
        assert_eq!(row["timings_ns"], json!({}));
    }
}

#[test]
fn dual_inputs_survive_reference_review_and_independent_candidate_setup() {
    let mut plan = plan();
    plan["cases"].as_array_mut().unwrap().truncate(1);
    let route = &mut plan["cases"][0];
    route["hold"] = json!(1);
    route["choices"] = json!([
        "p1:a+p1:lx=-123+p2:b+p2:rx=400",
        "p1:a+p1:lx=-123+p2:b+p2:rx=-400"
    ]);
    route["reference_controllers"] = json!(["2=257", "1=257"]);
    route["candidate_controllers"] = json!(["3=0"]);
    let dir = setup(&plan);
    let trace = dir.0.join("events");
    let run = |action| {
        fs::write(&trace, "").unwrap();
        let mut cmd = suite(&dir.0, action, diagnostic());
        cmd.env("RETROFLUX_SCENARIO", "four-pads")
            .env("RETROFLUX_TRACE", &trace)
            .arg("--json");
        cmd
    };
    for action in ["generate", "inspect", "freeze", "run"] {
        let mut cmd = run(action);
        if action == "run" {
            cmd.args(["--candidate-option", "diagnostic_mode=first"]);
        }
        let out = check(&mut cmd, 0);
        if action == "inspect" {
            fs::write(dir.0.join("routes/review.json"), out).unwrap();
        }
        let events = fs::read_to_string(&trace).unwrap();
        let loads = events.lines().filter(|&line| line == "load").count();
        let candidates = usize::from(action == "run");
        assert!(loads >= 2);
        for port in [0, 1] {
            assert_eq!(
                events
                    .matches(&format!("controller port={port} device=257"))
                    .count(),
                loads - candidates,
                "{action}: {events}"
            );
        }
        assert_eq!(
            events.matches("controller port=2 device=0").count(),
            candidates
        );
    }
    let mut replay = Replay::open(&dir.0.join("routes/pulse.rfr")).unwrap();
    assert_eq!(replay.layout().reference, [(0, 257), (1, 257)]);
    assert_eq!(replay.layout().candidate, [(2, 0)]);
    for _ in 0..3 {
        let bytes = replay.read_frame().unwrap();
        assert_eq!(&bytes[..4], &[0, 1, 133, 255]);
        assert_eq!(&bytes[10..12], &[1, 0]);
        assert_eq!(i16::from_le_bytes([bytes[16], bytes[17]]).abs(), 400);
    }
    let out = check(
        run("run").args(["--candidate-option", "diagnostic_mode=second"]),
        1,
    );
    let report: Value = serde_json::from_str(&out).unwrap();
    let row = case(&report, "pulse", "fail");
    assert_eq!(row["frame"], 1);
    assert_eq!(row["differences"], json!([{"channel":"audio"}]));
    plan["cases"][0]["candidate_controllers"] = json!(["3=1"]);
    write_plan(&dir.0, &plan);
    let report = check(&mut run("inspect"), 2);
    assert!(report.contains("controller"), "{report}");
}

#[test]
fn single_pad_is_pinned_across_preview_review_and_comparison() {
    let mut plan = plan();
    plan["cases"].as_array_mut().unwrap().truncate(1);
    plan["cases"][0]["single_pad"] = json!(true);
    plan["cases"][0]["hold"] = json!(1);
    let dir = setup(&plan);
    let trace = dir.0.join("events");
    for action in ["generate", "inspect", "freeze", "run"] {
        fs::write(&trace, "").unwrap();
        let out = check(
            suite(&dir.0, action, diagnostic())
                .env("RETROFLUX_SCENARIO", "four-pads")
                .env("RETROFLUX_TRACE", &trace)
                .arg("--json"),
            0,
        );
        if action == "inspect" {
            fs::write(dir.0.join("routes/review.json"), out).unwrap();
        }
        let events = fs::read_to_string(&trace).unwrap();
        let loads = events.lines().filter(|&line| line == "load").count();
        assert!(
            loads >= if action == "generate" { 4 } else { 2 },
            "{events}"
        );
        for device in ["controller port=0 device=1", "controller port=1 device=0"] {
            assert_eq!(events.matches(device).count(), loads, "{action}: {events}");
        }
    }
    fs::write(&trace, "").unwrap();
    check(
        Command::new(env!("CARGO_BIN_EXE_retroflux-lab"))
            .current_dir(&dir.0)
            .env("RETROFLUX_SCENARIO", "four-pads")
            .env("RETROFLUX_TRACE", &trace)
            .args(["diff", "--reference"])
            .arg(diagnostic())
            .arg("--candidate")
            .arg(diagnostic())
            .args(["--replay-input", "routes/pulse.rfr"]),
        0,
    );
    let events = fs::read_to_string(&trace).unwrap();
    assert_eq!(events.matches("controller port=1 device=0").count(), 2);

    plan["cases"][0]["single_pad"] = json!(false);
    write_plan(&dir.0, &plan);
    let report = check(suite(&dir.0, "inspect", diagnostic()).arg("--json"), 2);
    assert!(report.contains("controller"), "{report}");
}

fn fast_mode(dir: &Path, core: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.current_dir(dir)
        .args(["suite", "fast-mode", "routes/lock.json", "--exact"])
        .arg(core)
        .arg("--candidate")
        .arg(core);
    cmd
}

#[test]
fn fast_mode_reuses_frozen_routes_and_replays_just_one_window() {
    let dir = frozen();
    let run = || {
        let mut cmd = fast_mode(&dir.0, pulse());
        cmd.args(["--control", "pulse_stride=2", "--window", "4", "--baseline"])
            .arg(pulse());
        cmd
    };
    let report: Value = serde_json::from_str(&check(run().arg("--json"), 0)).unwrap();
    assert_eq!(report["outside"], 0);
    let rows = report["windows"].as_array().unwrap();
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[2]["frames"], 1);
    assert_eq!(rows[2]["first"], 9);
    assert_eq!(rows[0]["hash_matches"], json!([0]));
    // Stride changes only the next frame, so both runs match the short tail.
    assert_eq!(rows[2]["hash_matches"], json!([0, 1]));
    assert!(rows[0]["baseline_ns"].is_number());
    assert!(rows[0]["candidate_ns"].is_number());
    let calibration = [
        "--case",
        "pulse",
        "--from-frame",
        "5",
        "--candidate-option",
        "pulse_stride=2",
    ];
    let replay: Value =
        serde_json::from_str(&check(run().args(calibration).arg("--json"), 0)).unwrap();
    assert_eq!(replay["windows"].as_array().unwrap().len(), 1);
    assert_eq!(replay["windows"][0]["first"], 5);
    assert_eq!(replay["windows"][0]["video"]["error"], 0.0);
    assert_eq!(replay["windows"][0]["hash_matches"], json!([1]));
    let text = check(run().args(calibration), 0);
    assert!(text.contains("hash matches [1]"), "{text}");
    check(run().args(["--control", "pulse_stride=2"]), 2);
    check(run().args(["--case", "pulse", "--from-frame", "10"]), 2);
    fs::copy(
        dir.0.join("routes/reverse.rfr"),
        dir.0.join("routes/pulse.rfr"),
    )
    .unwrap();
    check(&mut run(), 2);
}

fn two_step_fixture() -> TestDir {
    let mut plan = plan();
    plan["cases"][0]["decisions"] = json!(2);
    plan["cases"][0]["hold"] = json!(1);
    fixture(plan, diagnostic(), "state-context")
}

#[test]
fn fast_mode_carries_battery_and_rtc_and_ranks_the_planted_fault_first() {
    let core = diagnostic();
    let dir = two_step_fixture();
    let run = || {
        let mut cmd = fast_mode(&dir.0, core);
        cmd.env("RETROFLUX_SCENARIO", "state-context-fast").args([
            "--json",
            "--window",
            "1",
            "--control",
            "diagnostic_mode=early",
            "--control",
            "diagnostic_mode=late",
        ]);
        cmd
    };
    for (index, mode) in ["first", "early", "late"].into_iter().enumerate() {
        let report: Value = serde_json::from_str(&check(
            run().arg(format!("--candidate-option=diagnostic_mode={mode}")),
            0,
        ))
        .unwrap();
        // On the second step the picture is carried forward and only audio differs.
        assert_eq!(report["windows"][0]["hash_matches"], json!([0, 1, 2]));
        assert_eq!(report["windows"][1]["hash_matches"], json!([index]));
    }
    let report: Value = serde_json::from_str(&check(
        run().args(["--candidate-option", "diagnostic_mode=fault"]),
        1,
    ))
    .unwrap();
    assert_eq!(report["outside"], 1);
    let worst = &report["windows"][0];
    assert_eq!(worst["frame"], 2);
    assert_eq!(worst["hash_matches"], json!([]));
    assert!(worst["audio"]["limit"].as_f64().unwrap() > 0.0);
    assert!(
        worst["replay"]
            .as_str()
            .unwrap()
            .contains("--case=pulse --from-frame 2")
    );
}

#[test]
fn fast_mode_blocked_runs_identify_role_and_window_without_a_full_command() {
    let core = diagnostic();
    let dir = two_step_fixture();
    for (scenario, role, cause) in [
        (
            "state-reject-restore",
            "restored exact",
            "cannot restore exact context",
        ),
        (
            "state-audio-drift",
            "restored exact",
            "restored exact output differs from uninterrupted replay at frame 2",
        ),
        (
            "state-reject",
            "uninterrupted exact",
            "cannot capture exact state",
        ),
    ] {
        let blocked = fast_mode(&dir.0, core)
            .env("RETROFLUX_SCENARIO", scenario)
            .args([
                "--control",
                "diagnostic_mode=second",
                "--case",
                "pulse",
                "--from-frame",
                "2",
                "--json",
            ])
            .output()
            .unwrap();
        assert_eq!(blocked.status.code(), Some(2));
        assert!(blocked.stdout.is_empty());
        let error = String::from_utf8(blocked.stderr).unwrap();
        for part in [
            "pulse: window starting at frame 2",
            role,
            cause,
            "--case=pulse --from-frame 2",
        ] {
            assert!(error.contains(part), "{error}");
        }
        // A worker may print its own loader error. The coordinator adds only the selector.
        let (_, context) = error.split_once("pulse: window").unwrap();
        assert!(!context.contains(core.to_str().unwrap()), "{error}");
    }
}

#[test]
fn fast_mode_distinguishes_a_bad_control_candidate_or_baseline() {
    let dir = frozen();
    let invalid = std::ffi::OsStr::new("pulse_stride=3");
    for (flag, value, role) in [
        ("--control", invalid, "control 2 (pulse_stride)"),
        ("--candidate-option", invalid, "candidate"),
        ("--baseline", diagnostic().as_os_str(), "baseline"),
    ] {
        let blocked = fast_mode(&dir.0, pulse())
            .env("RETROFLUX_SCENARIO", "state-reject-restore")
            .args(["--control", "pulse_stride=2", flag])
            .arg(value)
            .output()
            .unwrap();
        assert_eq!(blocked.status.code(), Some(2));
        let error = String::from_utf8(blocked.stderr).unwrap();
        assert!(
            error.contains(&format!("pulse: window starting at frame 1: {role}:")),
            "{error}"
        );
        assert!(error.contains("--case=pulse --from-frame 1"), "{error}");
    }
}
