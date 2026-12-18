use super::{Command, Path, TestDir, Value, check, frozen, fs, json, plan, pulse, setup};
use sha2::{Digest, Sha256};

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
    let core = pulse();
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

fn project() -> TestDir {
    let dir = frozen();
    let root = &dir.0;
    fs::create_dir(root.join("private")).unwrap();
    fs::rename(root.join("routes"), root.join("private/one")).unwrap();
    fs::create_dir(root.join("routes")).unwrap();
    fs::copy(
        root.join("private/one/plan.json"),
        root.join("routes/plan.json"),
    )
    .unwrap();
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
        "one.sha256",
        &["routes/plan.json", "private/one/lock.json"],
    );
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
        r#"
[suites.one]
mode="test"
group="acceptance"
plan="routes/plan.json"
workspace="one"
pins="one.sha256"
[suites.one.saves]
minimum_routes=1
[suites.two]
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
"#,
    );
    dir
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
