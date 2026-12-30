#![cfg(unix)]

#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;
use std::path::Path;
use std::process::Command;

use retroflux_recording::Replay;
use serde_json::{Value, json};
use support::{TestDir, build_core};

fn plan(root: &Path, value: Value) {
    fs::write(root.join("plan.json"), value.to_string()).unwrap();
}

fn boot(root: &Path, action: &str, core: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.current_dir(root)
        .args(["boot", action, "plan.json", "--json", "--jobs", "2"])
        .arg(if action == "record" {
            "--reference"
        } else {
            "--candidate"
        })
        .arg(core);
    cmd
}

fn run(cmd: &mut Command, code: i32) -> Value {
    let output = cmd.output().unwrap();
    assert_eq!(output.status.code(), Some(code), "{cmd:?}: {output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["exit_code"], code);
    assert!(
        !report
            .to_string()
            .contains(cmd.get_current_dir().unwrap().to_str().unwrap())
    );
    report
}

#[test]
fn parallel_neutral_recording_resume_and_first_candidate_difference() {
    let dir = TestDir::new("boot");
    let root = &dir.0;
    let core = build_core("retroflux-pulse-libretro");
    fs::write(root.join("a.pulse"), [1]).unwrap();
    let second = root.join("b.pulse");
    plan(
        root,
        json!({"version":1,"frames":8,"reference_options":["pulse_stride=2"],
        "cases":[{"id":"one","content":"a.pulse"},{"id":"two","content":second}]}),
    );
    let first = run(&mut boot(root, "record", &core), 2);
    assert_eq!(first["cases"]["one"]["status"], "pass");
    assert_eq!(first["cases"]["two"]["detail"], "missing content");
    assert!(!root.join("boots/two").exists());
    let path = root.join("boots/one");
    let mut replay = Replay::open(&path.join("input.rfr")).unwrap();
    assert_eq!(replay.frames(), 8);
    for _ in 0..8 {
        assert_eq!(
            replay.read_frame().unwrap(),
            [0; retroflux_recording::FRAME_BYTES]
        );
    }
    let lock = fs::read(path.join("lock.json")).unwrap();
    let baseline: Value = serde_json::from_slice(&lock).unwrap();
    assert!(baseline["baseline"].get("firmware").is_none());
    assert_eq!(
        baseline["baseline"]["expected"]["observations"]
            .as_array()
            .unwrap()
            .len(),
        9
    );
    fs::write(second, [2]).unwrap();
    let resume = run(&mut boot(root, "record", &core), 0);
    assert_eq!(resume["cases"]["one"]["detail"], "cached");
    assert_eq!(resume["cases"]["two"]["detail"], "recorded");
    assert_eq!(fs::read(path.join("lock.json")).unwrap(), lock);
    let report = run(
        boot(root, "check", &core).args(["--candidate-option", "pulse_stride=2"]),
        0,
    );
    assert_eq!(report["passed"], 2);
    let bad_worker = run(
        &mut boot(root, "check", &root.join("private-missing-core")),
        2,
    );
    assert_eq!(bad_worker["blocked"], 2);
    let diff = run(boot(root, "check", &core).args(["--case", "two"]), 1);
    assert_eq!(diff["selected"], 1);
    assert_eq!(diff["cases"]["two"]["status"], "fail");
    assert_eq!(diff["cases"]["two"]["frame"], 2);
    fs::write(root.join("a.pulse"), [5]).unwrap();
    let mixed = run(&mut boot(root, "check", &core), 2);
    assert_eq!(mixed["blocked"], 1);
    assert_eq!(mixed["failed"], 1);
    assert_eq!(run(&mut boot(root, "record", &core), 2)["blocked"], 1);
    assert_eq!(fs::read(path.join("lock.json")).unwrap(), lock);
}

#[test]
fn changed_settings_build_and_corrupt_evidence_are_not_repaired() {
    let dir = TestDir::new("boot");
    let root = &dir.0;
    let core = build_core("retroflux-pulse-libretro");
    fs::write(root.join("a.pulse"), [1]).unwrap();
    let original = json!({"version":1,"frames":5,"cases":[{"id":"one","content":"a.pulse"}]});
    plan(root, original.clone());
    run(&mut boot(root, "record", &core), 0);
    for (field, value) in [
        ("frames", json!(4)),
        ("reference_options", json!(["pulse_stride=2"])),
    ] {
        let mut changed = original.clone();
        changed[field] = value;
        plan(root, changed);
        for action in ["record", "check"] {
            assert_eq!(run(&mut boot(root, action, &core), 2)["blocked"], 1);
        }
    }
    plan(root, original);
    let other = build_core("retroflux-test-core");
    assert_eq!(run(&mut boot(root, "record", &other), 2)["blocked"], 1);
    let lock = root.join("boots/one/lock.json");
    let bytes = fs::read(&lock).unwrap();
    let mut changed: Value = serde_json::from_slice(&bytes).unwrap();
    changed["baseline"]["expected"]["observations"][2] = json!("forged");
    fs::write(&lock, changed.to_string()).unwrap();
    for action in ["record", "check"] {
        assert_eq!(run(&mut boot(root, action, &core), 2)["blocked"], 1);
    }
    fs::write(&lock, bytes).unwrap();
    let recording = root.join("boots/one/input.rfr");
    fs::write(&recording, b"broken").unwrap();
    for action in ["record", "check"] {
        assert_eq!(run(&mut boot(root, action, &core), 2)["blocked"], 1);
    }
    assert_eq!(fs::read(recording).unwrap(), b"broken");
}

#[test]
fn two_cold_runs_then_candidate_only_and_no_partial_pin_after_shutdown() {
    let dir = TestDir::new("boot");
    let root = &dir.0;
    let core = build_core("retroflux-test-core");
    fs::write(root.join("game.diag"), b"test\0data").unwrap();
    plan(
        root,
        json!({"version":1,"frames":3,"cases":[{"id":"one","content":"game.diag"}]}),
    );
    let trace = root.join("trace");
    let scenario = |action, name, code| {
        run(
            boot(root, action, &core)
                .env("RETROFLUX_SCENARIO", name)
                .env("RETROFLUX_TRACE", &trace),
            code,
        )
    };
    let early = scenario("record", "save-shutdown", 2);
    assert_eq!(early["cases"]["one"]["frame"], 1);
    assert!(!root.join("boots/one").exists());
    fs::remove_file(&trace).unwrap();
    let loads = || {
        fs::read_to_string(&trace)
            .unwrap()
            .lines()
            .filter(|line| *line == "load")
            .count()
    };
    scenario("record", "save-normal", 0);
    assert_eq!(loads(), 2);
    scenario("record", "save-normal", 0);
    assert_eq!(loads(), 2);
    scenario("check", "save-normal", 0);
    assert_eq!(loads(), 3);
    let early = scenario("check", "save-shutdown", 2);
    assert_eq!(early["cases"]["one"]["frame"], 1);
    assert_eq!(early["cases"]["one"]["detail"], "early shutdown");
    // A shutdown on the last step is an observed output, not an incomplete run.
    plan(
        root,
        json!({"version":1,"frames":1,"cases":[{"id":"final","content":"game.diag"}]}),
    );
    scenario("record", "save-shutdown", 0);
    scenario("check", "save-shutdown", 0);
    let mismatch = scenario("check", "save-normal", 1);
    assert_eq!(mismatch["cases"]["final"]["frame"], 1);
}

#[test]
fn invalid_ids_and_selection_cannot_create_outputs() {
    let dir = TestDir::new("boot");
    let core = build_core("retroflux-pulse-libretro");
    for id in ["..", "../bad", "ONE", "one", "two"] {
        plan(
            &dir.0,
            json!({"version":1,"frames":1,"cases":[{"id":"one","content":"a.pulse"},{"id":id,"content":"b.pulse"}]}),
        );
        let mut cmd = boot(&dir.0, "record", &core);
        if id == "two" {
            cmd.args(["--case", "absent"]);
        }
        assert_eq!(cmd.output().unwrap().status.code(), Some(2));
        assert!(!dir.0.join("boots").exists());
    }
}

#[test]
fn firmware_is_verified_before_record_resume_and_candidate_replay() {
    let dir = TestDir::new("boot");
    let root = &dir.0;
    let core = build_core("retroflux-test-core");
    let source = root.join("private=source");
    let mapping = ["--firmware", "gba_bios.bin=private=source"];
    let bytes = [7; 16 * 1024];
    let pins =
        json!({"gba_bios.bin":{"size":bytes.len(),"blake3":blake3::hash(&bytes).to_string()}});
    fs::write(root.join("game.diag"), b"test\0data").unwrap();
    plan(
        root,
        json!({"version":1,"frames":3,"firmware":pins,"cases":[{"id":"one","content":"game.diag"}]}),
    );
    let command = |action| {
        let mut cmd = boot(root, action, &core);
        cmd.env("RETROFLUX_SCENARIO", "firmware");
        cmd
    };
    let reject = |cmd: &mut Command, reason: &str| {
        let output = cmd.output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(reason), "{error}");
        assert!(!error.contains("private=source"));
    };
    let lock = root.join("boots/one/lock.json");
    for (action, detail) in [
        ("record", "recorded"),
        ("record", "cached"),
        ("check", "matched"),
    ] {
        reject(&mut command(action), "missing firmware mapping");
        fs::write(&source, [8; 16 * 1024]).unwrap();
        reject(command(action).args(mapping), "differs from the suite pin");
        fs::write(&source, bytes).unwrap();
        reject(
            command(action)
                .args(mapping)
                .args(["--firmware", "extra.bin=private=source"]),
            "not pinned",
        );
        assert_eq!(lock.exists(), detail != "recorded");
        let report = run(command(action).args(mapping), 0);
        assert_eq!(report["firmware"], pins);
        assert!(!report.to_string().contains("private=source"));
        assert_eq!(report["cases"]["one"]["detail"], detail);
    }
    let text = fs::read_to_string(lock).unwrap();
    assert!(!text.contains("private=source"));
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["baseline"]["firmware"],
        pins
    );
}

#[test]
fn boot_lock_binds_all_pins_even_when_the_core_ignores_firmware() {
    let dir = TestDir::new("boot");
    let root = &dir.0;
    let core = build_core("retroflux-pulse-libretro");
    fs::write(root.join("a.pulse"), [1]).unwrap();
    fs::write(root.join("source"), [7]).unwrap();
    let mapping = ["--firmware", "a.bin=source", "--firmware", "b.bin=source"];
    let pin = json!({"size":1,"blake3":blake3::hash(&[7]).to_string()});
    let mut manifest = json!({"version":1,"frames":2,"cases":[{"id":"one","content":"a.pulse"}],"firmware":{"a.bin":pin,"b.bin":pin}});
    plan(root, manifest.clone());
    run(boot(root, "record", &core).args(mapping), 0);
    run(boot(root, "check", &core).args(mapping), 0);
    let path = root.join("boots/one/lock.json");
    let mut lock: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["firmware"] = json!({});
    plan(root, manifest);
    for action in ["record", "check"] {
        let report = run(&mut boot(root, action, &core), 2);
        assert_eq!(
            report["cases"]["one"]["detail"],
            "boot firmware differs from lock"
        );
    }
    lock["baseline"].as_object_mut().unwrap().remove("firmware");
    fs::write(path, lock.to_string()).unwrap();
    for action in ["record", "check"] {
        let report = run(&mut boot(root, action, &core), 2);
        assert_eq!(
            report["cases"]["one"]["detail"],
            "boot lock integrity check failed"
        );
    }
}
