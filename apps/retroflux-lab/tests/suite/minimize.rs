use super::{
    Command, Path, Replay, TestDir, Value, check, frozen, fs, inspect, json, plan, pulse, setup,
    suite,
};
use sha2::{Digest, Sha256};

fn project(stride: u8) -> TestDir {
    configure(frozen(), stride)
}

fn configure(dir: TestDir, stride: u8) -> TestDir {
    let root = &dir.0;
    let core = pulse();
    fs::create_dir(root.join("private")).unwrap();
    fs::rename(root.join("routes"), root.join("private/routes")).unwrap();
    let sha = |file: &Path| format!("{:x}", Sha256::digest(fs::read(file).unwrap()));
    let pins: String = ["private/routes/plan.json", "private/routes/lock.json"]
        .iter()
        .map(|p| format!("{}  {p}\n", sha(&root.join(p))))
        .collect();
    fs::write(root.join("pins.sha256"), pins).unwrap();
    fs::write(
        root.join("local.toml"),
        format!("[paths]\nreference={core:?}\ncandidate={core:?}\n"),
    )
    .unwrap();
    fs::write(
        root.join("retroflux.toml"),
        format!(
            r#"version=1
[project]
name="demo"
system="Test System"
workspace="private"
[reference]
name="pulse"
sha256="{}"
[modes.test]
candidate_options=["pulse_stride={stride}"]
[suites.routes]
mode="test"
group="acceptance"
plan="private/routes/plan.json"
workspace="routes"
pins="pins.sha256"
[suites.live]
mode="test"
group="diagnostics"
kind="live"
reason="uncontrolled clock"
plan="private/routes/plan.json"
workspace="routes"
pins="pins.sha256"
"#,
            sha(core)
        ),
    )
    .unwrap();
    dir
}

fn run(dir: &Path, case: &str, args: &[&str], code: i32) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.current_dir(dir)
        .args([
            "--local",
            "local.toml",
            "minimize",
            "--case",
            case,
            "--output",
            "private-result.rfr",
        ])
        .args(args);
    let text = check(&mut cmd, code);
    for private in [
        "private-result",
        "pulse_stride",
        "private/routes",
        dir.to_str().unwrap(),
    ] {
        assert!(!text.contains(private), "{text}");
    }
    let report: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(report["schema"], "retroflux.minimize.v1");
    assert_eq!(report["acceptance"], false);
    assert_eq!(report["published"], code == 0);
    report
}

#[test]
fn publishes_only_the_rechecked_prefix_and_preserves_frozen_files() {
    let dir = project(2);
    let root = &dir.0;
    let snapshot = || {
        [
            "pins.sha256",
            "private/routes/lock.json",
            "private/routes/pulse.rfr",
        ]
        .map(|p| fs::read(root.join(p)).unwrap())
    };
    let before = snapshot();
    let result = run(root, "pulse", &["--attempts", "1"], 0);
    assert_eq!(result["attempts"], 1);
    assert_eq!(result["original"]["frames"], 9);
    assert_eq!(
        result["original"]["differences"],
        json!([{"channel":"video"}])
    );
    let evidence = &result["evidence"];
    assert_eq!(evidence["differences"], result["original"]["differences"]);
    assert_eq!(evidence["frame"], 2);
    assert_eq!(evidence["rechecked"], true);
    let replay = Replay::open(&root.join("private-result.rfr")).unwrap();
    assert_eq!(replay.frames(), 2);
    assert_eq!(
        evidence["recording_checksum"],
        blake3::Hash::from(replay.checksum()).to_string()
    );
    assert_eq!(snapshot(), before);
}

#[test]
fn rejects_a_different_first_pixel_even_on_the_same_channel() {
    let dir = project(2);
    let root = &dir.0;
    let result = run(root, "reverse", &["--suite", "routes", "--json"], 0);
    assert!(result["attempts"].as_u64().unwrap() > 1);
    let mut replay = Replay::open(&root.join("private-result.rfr")).unwrap();
    // Removing B on either step changes the bar position or its color.
    assert_eq!(replay.frames(), 2);
    for _ in 0..2 {
        assert_ne!(replay.read_frame().unwrap()[0] & 1, 0);
    }
}

#[test]
fn simplifies_a_required_hold_and_refuses_an_unchanged_route() {
    let mut plan = plan();
    for (case, choice) in plan["cases"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(["right+b", "b"])
    {
        case["choices"] = json!([choice, "idle"]);
        case["decisions"] = json!(1);
        case["hold"] = json!(2);
    }
    let dir = setup(&plan);
    check(
        suite(&dir.0, "generate", pulse()).args(["--player", "first"]),
        0,
    );
    inspect(&dir.0);
    check(&mut suite(&dir.0, "freeze", pulse()), 0);
    let dir = configure(dir, 2);
    let root = &dir.0;
    let output = root.join("private-result.rfr");
    let blocked = run(root, "reverse", &[], 2);
    assert_eq!(blocked["error"], "no reduction found within budget");
    assert!(!output.exists());
    let report = run(root, "pulse", &[], 0);
    assert_eq!(report["original"]["frames"], report["evidence"]["frames"]);
    let mut replay = Replay::open(&output).unwrap();
    for _ in 0..2 {
        assert_eq!(replay.read_frame().unwrap()[0], 1);
    }
}

#[test]
fn rejects_passing_live_and_unpinned_cases_without_output() {
    let dir = project(1);
    let root = &dir.0;
    assert_eq!(run(root, "pulse", &[], 2)["original"]["status"], "pass");
    assert_eq!(
        run(root, "pulse", &["--suite", "live"], 2)["error"],
        "minimization requires a frozen suite"
    );
    fs::remove_file(root.join("pins.sha256")).unwrap();
    run(root, "pulse", &[], 2);
    assert!(!root.join("private-result.rfr").exists());
}

#[test]
fn never_clobbers_or_reduces_a_corrupt_recording() {
    let dir = project(2);
    let root = &dir.0;
    let output = root.join("private-result.rfr");
    fs::write(&output, "keep").unwrap();
    run(root, "pulse", &[], 2);
    assert_eq!(fs::read(&output).unwrap(), b"keep");
    fs::remove_file(&output).unwrap();
    fs::write(root.join("private/routes/pulse.rfr"), "corrupt").unwrap();
    assert_eq!(run(root, "pulse", &[], 2)["original"]["status"], "blocked");
    assert!(!output.exists());
}
