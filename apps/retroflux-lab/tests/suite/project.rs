use super::{Command, Path, TestDir, Value, check, frozen, fs, json, plan, pulse, setup};
use sha2::{Digest, Sha256};

#[path = "project/workload.rs"]
mod workload;

fn lab(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.current_dir(dir.join("routes"))
        .arg("--local")
        .arg(dir.join("local.toml"));
    cmd
}

fn report(dir: &Path, args: &[&str], code: i32) -> Value {
    serde_json::from_str(&check(lab(dir).args(args).arg("--json"), code)).unwrap()
}

fn pin(dir: &Path, name: &str, files: &[&str]) {
    let text = files
        .iter()
        .map(|file| {
            format!(
                "{:x}  {file}\n",
                Sha256::digest(fs::read(dir.join(file)).unwrap())
            )
        })
        .collect::<String>();
    fs::write(dir.join(name), text).unwrap();
}

fn configure(dir: &Path, suites: &str) {
    configure_core(dir, suites, pulse());
}

fn configure_core(dir: &Path, suites: &str, core: &Path) {
    fs::write(
        dir.join("local.toml"),
        format!("[paths]\nreference={core:?}\ncandidate={core:?}\n"),
    )
    .unwrap();
    fs::write(
        dir.join("retroflux.toml"),
        format!(
            r#"version=1
[project]
name="demo"
system="Test System"
workspace="private"
[reference]
name="pulse"
sha256="{:x}"
[modes.test]
presets="routes/plan.json"
{suites}"#,
            Sha256::digest(fs::read(core).unwrap())
        ),
    )
    .unwrap();
}

const ACCEPTANCE: &str = r#"
[suites.one]
mode="test"
group="acceptance"
plan="routes/plan.json"
workspace="one"
pins="one.sha256"
[suites.one.saves]
minimum_routes=1
"#;

fn install_acceptance(root: &Path) {
    fs::create_dir(root.join("private")).unwrap();
    fs::rename(root.join("routes"), root.join("private/one")).unwrap();
    fs::create_dir(root.join("routes")).unwrap();
    fs::copy(
        root.join("private/one/plan.json"),
        root.join("routes/plan.json"),
    )
    .unwrap();
    pin(
        root,
        "one.sha256",
        &["routes/plan.json", "private/one/lock.json"],
    );
}

fn project() -> TestDir {
    let dir = frozen();
    let root = &dir.0;
    install_acceptance(root);
    for file in ["lock.json", "pulse.rfr", "reverse.rfr"] {
        fs::create_dir_all(root.join("private/two")).unwrap();
        fs::copy(
            root.join("private/one").join(file),
            root.join("private/two").join(file),
        )
        .unwrap();
    }
    pin(
        root,
        "two.sha256",
        &["routes/plan.json", "private/two/lock.json"],
    );
    pin(
        root,
        "live.sha256",
        &[
            "routes/plan.json",
            "private/two/pulse.rfr",
            "private/two/reverse.rfr",
        ],
    );
    configure(
        root,
        &format!(
            r#"{ACCEPTANCE}[suites.two]
mode="test"
group="compatibility"
plan="routes/plan.json"
workspace="two"
pins="two.sha256"
[suites.clock]
mode="test"
group="diagnostics"
kind="live"
reason="uncontrolled clock"
plan="routes/plan.json"
workspace="two"
pins="live.sha256"
"#
        ),
    );
    dir
}

#[test]
fn frozen_workers_filter_core_logs_unless_explicitly_requested() {
    let core = super::diagnostic();
    let mut plan = plan();
    plan["cases"][0]["decisions"] = json!(1);
    let dir = super::fixture(plan, core, "log-steps");
    let root = &dir.0;
    let check_logs = |mut cmd: Command, code, verbose| {
        cmd.arg("--json").env("RETROFLUX_SCENARIO", "log-steps");
        if verbose {
            cmd.arg("--verbose-core-logs")
                .env_remove("RETROFLUX_CORE_DEBUG");
        } else {
            cmd.env("RETROFLUX_CORE_DEBUG", "1");
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{cmd:?}: {out:?}");
        let _: Value = serde_json::from_slice(&out.stdout).unwrap();
        let stderr = std::str::from_utf8(&out.stderr).unwrap();
        let count = |level| {
            stderr
                .matches(&format!("[core {level}] diagnostic step"))
                .count()
        };
        let steps = count("WARN");
        assert!(steps > 0, "{cmd:?}: {out:?}");
        assert_eq!(count("ERROR"), steps);
        for level in ["DEBUG", "INFO"] {
            assert_eq!(count(level), if verbose { steps } else { 0 }, "{cmd:?}");
        }
    };
    for verbose in [false, true] {
        for action in ["run", "transitions"] {
            check_logs(super::suite(root, action, core), 0, verbose);
        }
    }
    install_acceptance(root);
    configure_core(root, ACCEPTANCE, core);
    for (args, code) in [
        (&["verify"][..], 0),
        (&["suite", "run"], 0),
        (
            &[
                "suite",
                "bench",
                "--suite",
                "one",
                "--paired",
                "--verify-first",
                "--trials",
                "1",
            ],
            0,
        ),
        // The logging fixture exercises reset but lacks save RAM and state support.
        (&["suite", "transitions", "--verbose"], 2),
        (&["suite", "saves"], 2),
    ] {
        for verbose in [false, true] {
            let mut cmd = lab(root);
            cmd.args(args);
            check_logs(cmd, code, verbose);
        }
    }
}

#[test]
fn live_only_case_requires_explicit_diagnostic_selection() {
    let dir = project();
    let root = &dir.0;
    let config = root.join("retroflux.toml");
    let text = fs::read_to_string(&config).unwrap();
    let (frozen, live) = text.split_once("[suites.clock]").unwrap();
    fs::write(
        &config,
        format!(
            "{frozen}[suites.clock]{}",
            live.replace("routes/plan.json", "routes/live.json")
        ),
    )
    .unwrap();
    let mut live_plan = plan();
    live_plan["cases"][0]["id"] = json!("clock-only");
    fs::write(root.join("routes/live.json"), live_plan.to_string()).unwrap();
    pin(
        root,
        "live.sha256",
        &[
            "routes/live.json",
            "private/two/pulse.rfr",
            "private/two/reverse.rfr",
        ],
    );
    check(lab(root).args(["suite", "run", "--case", "clock-only"]), 2);
    for selector in [
        &["--suite", "clock"][..],
        &["--group", "diagnostics"],
        &["--all"],
    ] {
        let mut args = vec!["suite", "run", "--case", "clock-only"];
        args.extend_from_slice(selector);
        let result = report(root, &args, 0);
        assert_eq!(result["suites"][0]["kind"], "live");
    }
}

#[test]
fn inspection_can_precede_pins_but_restoration_requires_the_complete_manifest() {
    let dir = project();
    let root = &dir.0;
    let lock = root.join("private/one/lock.json");
    let manifest = root.join("one.sha256");
    let pins = fs::read_to_string(&manifest).unwrap();
    let mut entries = pins.lines();
    let plan_pin = entries.next().unwrap();
    let lock_pin = entries.next().unwrap();
    fs::remove_file(&lock).unwrap();
    fs::remove_file(root.join("private/one/review.json")).unwrap();
    fs::write(&manifest, plan_pin).unwrap();
    report(root, &["suite", "inspect", "--suite", "one"], 0);
    for invalid in [
        plan_pin.to_owned(),
        lock_pin.to_owned(),
        format!("{pins}{lock_pin}"),
        format!("{pins}{}  private/one/pulse.rfr", "0".repeat(64)),
    ] {
        fs::write(&manifest, invalid).unwrap();
        check(lab(root).args(["suite", "freeze", "--suite", "one"]), 2);
        assert!(!lock.exists());
    }
}

#[test]
fn restores_current_lock_after_fresh_inspection_without_overwriting_evidence() {
    let dir = project();
    let root = &dir.0;
    let workspace = root.join("private/one");
    let lock = workspace.join("lock.json");
    let original = fs::read(&lock).unwrap();
    let inspect = ["suite", "inspect", "--suite", "one"];
    let freeze = ["suite", "freeze", "--suite", "one"];
    fs::remove_file(&lock).unwrap();
    fs::remove_file(workspace.join("review.json")).unwrap();
    report(root, &inspect, 0);
    check(lab(root).args(inspect), 2);
    report(root, &freeze, 0);
    check(lab(root).args(freeze), 2);
    assert_eq!(fs::read(lock).unwrap(), original);
}

// Reconstruct the pre-rename wire format independently from the Pulse fixture.
// Its checksum covered the compact [plan, reference_blake3, expected] tuple.
fn legacy_lock(text: &str) -> String {
    let legacy = text
        .replace("\"recording\":", "\"movie\":")
        .replace("\"recording_checksum\":", "\"movie_checksum\":");
    let (body, _) = legacy.split_once(",\n  \"checksum\":").unwrap();
    let compact = body
        .lines()
        .map(str::trim)
        .collect::<String>()
        .replace("\": ", "\":");
    let tuple = compact
        .replacen("{\"plan\":", "[", 1)
        .replace("\"reference_blake3\":", "")
        .replace("\"expected\":", "")
        + "]";
    let checksum = blake3::hash(tuple.as_bytes());
    format!("{body},\n  \"checksum\": \"{checksum}\"\n}}\n")
}

#[test]
fn restores_legacy_bytes_only_when_the_reviewed_sha256_matches() {
    let mut preset = plan();
    let case = preset["cases"][0].as_object_mut().unwrap();
    case.remove("recording");
    case.insert("movie".into(), json!("old.rfm"));
    let dir = setup(&preset);
    check(&mut super::suite(&dir.0, "generate", pulse()), 0);
    super::inspect(&dir.0);
    check(&mut super::suite(&dir.0, "freeze", pulse()), 0);
    let root = &dir.0;
    let path = root.join("routes/lock.json");
    let legacy = legacy_lock(&fs::read_to_string(&path).unwrap());
    fs::write(&path, &legacy).unwrap();
    check(&mut super::suite(root, "run", pulse()), 0);
    fs::create_dir(root.join("private")).unwrap();
    fs::rename(root.join("routes"), root.join("private/one")).unwrap();
    fs::create_dir(root.join("routes")).unwrap();
    fs::copy(
        root.join("private/one/plan.json"),
        root.join("routes/plan.json"),
    )
    .unwrap();
    configure(
        root,
        "[suites.old]\nmode='test'\ngroup='acceptance'\nworkspace='one'\nplan='routes/plan.json'\npins='old.sha256'",
    );

    pin(
        root,
        "old.sha256",
        &["routes/plan.json", "private/one/lock.json"],
    );
    let lock = root.join("private/one/lock.json");
    fs::remove_file(&lock).unwrap();
    let result = report(root, &["suite", "freeze", "--suite", "old"], 0);
    assert_eq!(fs::read_to_string(&lock).unwrap(), legacy);
    assert_eq!(
        result["lock_checksum"],
        serde_json::from_str::<Value>(&legacy).unwrap()["checksum"]
    );
    report(root, &["verify"], 0);
    fs::write(&lock, "not the approved lock").unwrap();
    pin(
        root,
        "old.sha256",
        &["routes/plan.json", "private/one/lock.json"],
    );
    fs::remove_file(&lock).unwrap();
    check(lab(root).args(["suite", "freeze", "--suite", "old"]), 2);
    assert!(!lock.exists());
}

#[test]
fn discovers_project_and_distinguishes_live_observations_from_acceptance() {
    let dir = project();
    let root = &dir.0;
    assert_eq!(
        report(root, &["doctor"], 0)["suites"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let all = report(root, &["suite", "run", "--all"], 0);
    let suites = all["suites"].as_array().unwrap();
    assert_eq!(suites.len(), 3);
    for suite in suites {
        assert_eq!(suite["report"]["passed"], 2);
    }
    assert_eq!(suites[2]["reason"], "uncontrolled clock");
    assert_eq!(suites[2]["report"]["lock_checksum"], Value::Null);
    let acceptance = report(root, &["verify"], 0);
    assert_eq!(acceptance["suites"], json!([suites[0]]));
    let case = report(root, &["suite", "run", "--case", "pulse"], 0);
    assert_eq!(case["suites"].as_array().unwrap().len(), 1);
    assert_eq!(case["suites"][0]["suite"], "one");
    let fast = report(
        root,
        &["suite", "run", "--group", "compatibility", "--fast"],
        0,
    );
    assert_eq!(fast["suites"][0]["suite"], "two");
    assert_eq!(fast["suites"][0]["report"]["selected"], 1);
    let bench = report(
        root,
        &[
            "suite", "bench", "--suite", "two", "--trials", "1", "--fast",
        ],
        0,
    );
    assert_eq!(bench["cases"].as_array().unwrap().len(), 1);
    assert!(bench["core_blake3"].get("reference").is_none());
}

#[test]
fn paired_bench_verifies_selected_routes_before_timing_shorter_intervals() {
    let dir = project();
    let args = [
        "suite",
        "bench",
        "--suite",
        "one",
        "--paired",
        "--verify-first",
        "--frames",
        "1",
        "--trials",
        "1",
        "--fast",
    ];
    let bench = report(&dir.0, &args, 0);
    assert_eq!(bench["correctness_checked"], true);
    assert_eq!(bench["cases"].as_array().unwrap().len(), 1);
    let row = &bench["cases"][0];
    assert!(row["verification"]["frames"].as_u64().unwrap() > 1);
    assert_eq!(row["trials"][0]["side"], "reference");
    assert_eq!(row["trials"][1]["side"], "candidate");
    assert_eq!(
        row["trials"][1]["effective_options"],
        row["verification"]["candidate_options"]
    );
    for side in ["reference", "candidate"] {
        assert_eq!(bench["aggregate"][side]["frames"], 1);
    }
    assert!(bench["comparison"]["speedup"].as_f64().unwrap() > 0.0);
    assert_eq!(bench["comparison"]["ranked_cases"][0]["id"], row["id"]);

    fs::write(
        dir.0.join("local.toml"),
        format!("[paths]\ncandidate={:?}\n", pulse()),
    )
    .unwrap();
    check(lab(&dir.0).args(args), 2);
    check(
        lab(&dir.0).args(["suite", "bench", "--suite", "one", "--trials", "1"]),
        0,
    );
}

#[test]
fn paired_bench_never_times_a_failed_preflight_or_live_suite() {
    let dir = failing_project();
    let args = [
        "suite",
        "bench",
        "--suite",
        "one",
        "--paired",
        "--verify-first",
        "--frames",
        "1",
    ];
    let bench = report(&dir.0, &args, 1);
    assert_eq!(bench["correctness_checked"], false);
    assert!(bench["aggregate"].is_null());
    assert!(bench.get("comparison").is_none());
    let cases = bench["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 2);
    assert!(cases.iter().all(|c| c["trials"] == json!([])));
    assert!(cases.iter().any(|c| {
        c["verification"]["differences"]
            .as_array()
            .is_some_and(|d| !d.is_empty())
    }));
    check(
        lab(&dir.0).args(["suite", "bench", "--suite", "clock", "--paired"]),
        2,
    );
    check(
        lab(&dir.0).args(["suite", "bench", "--suite", "one", "--verify-first"]),
        2,
    );
    check(
        lab(&dir.0).args([
            "suite",
            "bench",
            "--suite",
            "one",
            "--paired",
            "--case",
            "pulse",
            "--wait-for-profiler",
        ]),
        2,
    );
}

#[test]
fn blocked_group_does_not_hide_other_reports_or_weaken_acceptance() {
    let dir = project();
    let root = &dir.0;
    fs::write(root.join("two.sha256"), "# missing pins").unwrap();
    let all = report(root, &["suite", "run", "--all"], 2);
    assert_eq!(all["suites"][0]["exit_code"], 0);
    assert_eq!(all["suites"][1]["exit_code"], 2);
    assert_eq!(all["suites"][2]["exit_code"], 0);
    report(root, &["verify"], 0);
    report(root, &["doctor"], 2);
    check(
        lab(root).args(["suite", "run", "--suite", "one", "--all"]),
        2,
    );
    check(lab(root).args(["suite", "run", "--case", "unknown"]), 2);
    check(
        lab(root).args(["suite", "transitions", "--min-exercised", "reset=1"]),
        2,
    );
    check(
        lab(root)
            .args(["suite", "run", "--suite", "one", "--candidate"])
            .arg(pulse()),
        2,
    );
}

#[test]
fn an_unreadable_diagnostic_does_not_hide_other_suites() {
    let dir = project();
    let root = &dir.0;
    let config = root.join("retroflux.toml");
    let text = fs::read_to_string(&config).unwrap();
    let (frozen, live) = text.split_once("[suites.clock]").unwrap();
    fs::write(
        &config,
        format!(
            "{frozen}[suites.clock]{}",
            live.replace("routes/plan.json", "missing.json")
        ),
    )
    .unwrap();
    for action in [&["doctor"][..], &["suite", "list"]] {
        let result = report(root, action, 2);
        assert_eq!(result["suites"].as_array().unwrap().len(), 3);
        assert!(
            result["suites"][0]["pin_error"]
                .as_str()
                .unwrap()
                .contains("missing.json")
        );
        assert_eq!(result["suites"][1]["cases"], 2);
    }
    report(root, &["suite", "run", "--case", "pulse"], 0);
    check(lab(root).args(["suite", "bench", "--all"]), 2);
    check(
        lab(root).args(["suite", "bench", "--group", "acceptance"]),
        2,
    );
}

#[test]
fn comparison_differences_are_distinct_from_blocked_execution() {
    let dir = project();
    let root = &dir.0;
    let config = root.join("retroflux.toml");
    let text = fs::read_to_string(&config).unwrap().replace(
        "[modes.test]",
        "[modes.test]\ncandidate_options=['pulse_stride=2']",
    );
    fs::write(&config, text).unwrap();
    let all = report(root, &["suite", "run", "--all"], 1);
    for suite in all["suites"].as_array().unwrap() {
        assert_eq!(suite["exit_code"], 1);
        assert_eq!(suite["report"]["cases"][0]["frame"], 2);
    }
    fs::remove_file(root.join("two.sha256")).unwrap();
    let mixed = report(root, &["suite", "run", "--all"], 2);
    assert_eq!(mixed["suites"][0]["exit_code"], 1);
    assert_eq!(mixed["suites"][1]["exit_code"], 2);
    assert_eq!(mixed["suites"][2]["exit_code"], 1);
}

fn failing_project() -> TestDir {
    let dir = project();
    let file = dir.0.join("retroflux.toml");
    let config = fs::read_to_string(&file).unwrap();
    fs::write(
        file,
        config.replace(
            "[modes.test]",
            "[modes.test]\ncandidate_options=['pulse_stride=2']",
        ),
    )
    .unwrap();
    dir
}

fn adapters(root: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join("adapter");
    fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    let local = root.join("local.toml");
    let original = fs::read_to_string(&local).unwrap();
    fs::write(
        local,
        original + "reference_adapter='adapter'\ncandidate_adapter='adapter'\n",
    )
    .unwrap();
}

const BUS: &str = r#"
request=$(cat)
id=${request#*'"request_id":"'}
id=${id%%\"*}
case "$request" in
  *'"side":"candidate"'*) value=42; case "$request" in *pulse_stride=2*) ;; *) exit 5;; esac;;
  *) value=41;;
esac
printf '{"schema":"retroflux.bus.v1","request_id":"%s","clock":"dots","stream":"demo.bus"}\n' "$id"
printf '{"ticks":0,"frame":1,"address":987654,"kind":"fetch","value":%s}\n' "$value"
printf '{"ticks":4,"frame":2,"address":70000,"kind":"write","region":"system","offset":7,"value":%s}\n' "$value"
"#;

#[test]
fn investigate_preserves_frozen_failure_and_tracks_later_writes_on_a_portable_bus() {
    let dir = failing_project();
    let root = &dir.0;
    let args = [
        "investigate",
        "--case",
        "pulse",
        "--events",
        "2",
        "--system-offset",
        "7",
        "--output-dir",
        "captures",
    ];
    let without = report(root, &args, 1);
    assert_eq!(without["execution"]["status"], "unavailable");
    adapters(root, BUS);
    let result = report(root, &args, 1);
    assert_eq!(result["schema"], "retroflux.case-investigation.v1");
    assert_eq!(result["suite"], "one");
    assert_eq!(result["replay"], without["replay"]);
    assert_eq!(result["replay"]["frame"], 2);
    assert_eq!(result["window"]["first_frame"], 1);
    let trace = &result["execution"];
    assert_eq!(trace["stream"], "demo.bus");
    assert_eq!(trace["first_difference"], 1);
    assert_eq!(trace["candidate"]["last_write"], Value::Null);
    assert_eq!(trace["candidate"]["window"]["last_write"]["value"], 42);
    assert_eq!(
        trace["reference"]["window"]["fetch_before_write"]["address"],
        987654
    );
    assert!(root.join("routes/captures/reference").is_file());
    report(root, &args, 2); // Never overwrite prior evidence.
}

#[test]
fn investigate_connects_hardware_timeline_to_physical_write_and_coverage() {
    let dir = failing_project();
    adapters(
        &dir.0,
        r#"
request=$(cat)
id=${request#*'"request_id":"'}
id=${id%%\"*}
case "$request" in
  *'"side":"candidate"'*) bank=1;;
  *) bank=0;;
esac
printf '{"schema":"retroflux.timeline.v1","domain":"demo","request_id":"%s","clock":"dots","stream":"demo","count":3}\n' "$id"
printf '{"ticks":0,"frame":1,"event":{"type":"hardware","component":"mapper","event":"selected","fields":{"bank":%s}}}\n' "$bank"
printf '{"ticks":1,"frame":1,"event":{"type":"bus","kind":"fetch","space":"cpu","address":65537,"value":0,"location":{"region":"code","offset":%s}}}\n' "$bank"
printf '{"ticks":2,"frame":2,"event":{"type":"bus","kind":"write","space":"cpu","address":70000,"value":9,"location":{"region":"system","offset":%s}}}\n' "$bank"
"#,
    );
    let result = report(
        &dir.0,
        &[
            "investigate",
            "--case",
            "pulse",
            "--events",
            "3",
            "--system-offset",
            "1",
            "--output-dir",
            "logs",
        ],
        1,
    );
    let execution = &result["execution"];
    assert_eq!(execution["first_difference"], 1);
    assert_eq!(
        execution["difference"]["candidate"]["event"]["component"],
        "mapper"
    );
    assert_eq!(execution["candidate"]["window"]["writes"], 1);
    assert_eq!(execution["reference"]["window"]["writes"], 0);
    let data = check(
        lab(&dir.0).args(["coverage", "logs/reference", "logs/candidate"]),
        0,
    );
    let coverage: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(coverage["union"]["physical_fetches"], 2);
}

#[test]
fn matching_bus_window_does_not_override_replay_or_truncate_wide_addresses() {
    let dir = failing_project();
    adapters(&dir.0, &BUS.replace("value=42", "value=41"));
    let result = report(
        &dir.0,
        &[
            "investigate",
            "--case",
            "pulse",
            "--events",
            "2",
            "--address",
            "70000",
        ],
        1,
    );
    assert_eq!(result["status"], "different");
    assert_eq!(result["execution"]["status"], "matched");
    assert_eq!(result["execution"]["candidate"]["window"]["writes"], 1);
}

#[test]
fn investigate_skips_adapters_on_success_and_rejects_live_or_unpinned_cases() {
    let dir = project();
    let root = &dir.0;
    adapters(root, "exit 7");
    let pass = report(root, &["investigate", "--case", "pulse"], 0);
    assert_eq!(pass["execution"]["status"], "not_requested");
    report(
        root,
        &["investigate", "--case", "pulse", "--suite", "clock"],
        2,
    );
    fs::write(root.join("one.sha256"), "invalid").unwrap();
    report(root, &["investigate", "--case", "pulse"], 2);
}

#[test]
fn investigate_blocks_wrong_requests_and_invalid_tails_even_after_a_difference() {
    for (script, reason) in [
        (BUS.replace("\"$id\"", "wrong"), "request"),
        (format!("{BUS}\necho invalid"), "trailing"),
    ] {
        let dir = failing_project();
        adapters(&dir.0, &script);
        let result = report(
            &dir.0,
            &["investigate", "--case", "pulse", "--events", "2"],
            2,
        );
        assert_eq!(result["replay"]["status"], "fail");
        assert!(
            result["error"].as_str().unwrap().contains(reason),
            "{result}"
        );
    }
}

#[test]
fn parallel_project_reports_match_serial_replay_and_lifecycle_coverage() {
    fn stable(mut report: Value) -> Value {
        // Lifecycle probes report real durations. Compare operation names,
        // coverage and outcomes, not the clock readings.
        for suite in report["suites"].as_array_mut().unwrap() {
            for case in suite["report"]["cases"].as_array_mut().unwrap() {
                if let Some(probes) = case.get_mut("transitions") {
                    for probe in probes.as_array_mut().unwrap() {
                        for ns in probe["timings_ns"].as_object_mut().unwrap().values_mut() {
                            assert!(ns.is_u64());
                            *ns = Value::Null;
                        }
                    }
                }
            }
        }
        report
    }
    let dir = project();
    for (args, code) in [
        (&["verify"][..], 0),
        (&["suite", "run", "--all"], 0),
        (&["suite", "transitions"], 2),
        (&["suite", "saves"], 2),
    ] {
        let expected = report(&dir.0, args, code);
        let mut parallel = args.to_vec();
        parallel.extend(["--jobs", "2"]);
        assert_eq!(stable(report(&dir.0, &parallel, code)), stable(expected));
    }
    check(
        lab(&dir.0).args(["suite", "bench", "--suite", "one", "--jobs", "2"]),
        2,
    );
}

#[test]
fn lifecycle_reports_require_exercised_routes() {
    let dir = project();
    let root = &dir.0;
    let saves = report(root, &["suite", "saves"], 2);
    assert_eq!(saves["suites"][0]["report"]["action"], "transitions");
    let report = report(root, &["suite", "transitions"], 2);
    assert_eq!(
        report["suites"][0]["report"]["replay_memory"],
        json!(["system", "vram"])
    );
}

#[test]
fn private_pilot_is_reviewable_and_cannot_be_regenerated() {
    let dir = setup(&plan());
    let root = &dir.0;
    configure(root, "");
    let generate = [
        "suite", "generate", "--mode", "test", "--trial", "pilot", "--case", "pulse",
    ];
    report(root, &generate, 0);
    let trial = root.join("private/trials/pilot");
    assert!(trial.join("pulse.rfr").is_file());
    assert!(!trial.join("reverse.rfr").exists());
    check(lab(root).args(generate), 2);
    check(lab(root).args(["suite", "freeze", "--trial", "pilot"]), 2);
    report(root, &["suite", "inspect", "--trial", "pilot"], 0);
    report(root, &["suite", "freeze", "--trial", "pilot"], 0);
    assert!(trial.join("lock.json").is_file());
    check(lab(root).args(generate), 2);
    check(lab(root).arg("verify"), 2);
}

#[path = "project/doctor.rs"]
mod doctor;
