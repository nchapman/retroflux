use super::*;

const FILE: &str = "private-source=1.bin";
const NAME: &str = "gba_bios.bin";
const MAPPING: &str = "gba_bios.bin=private-source=1.bin";
const BYTES: &[u8] = &[7; 16 * 1024];

fn lab(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.current_dir(dir).env("RETROFLUX_SCENARIO", "firmware");
    cmd
}

fn pins(bytes: &[u8]) -> Value {
    json!({(NAME): {"size":bytes.len(), "blake3":blake3::hash(bytes).to_string()}})
}

fn prepare() -> TestDir {
    let mut plan = plan();
    plan["cases"].as_array_mut().unwrap().truncate(1);
    plan["firmware"] = pins(BYTES);
    let dir = setup(&plan);
    fs::write(dir.0.join(FILE), BYTES).unwrap();
    dir
}

fn action(dir: &Path, name: &str) -> Command {
    let mut cmd = if name == "bench" {
        let mut cmd = lab(dir);
        cmd.args([
            "suite",
            "bench",
            "routes/lock.json",
            "--trials",
            "1",
            "--reference",
        ])
        .arg(diagnostic())
        .arg("--candidate")
        .arg(diagnostic());
        cmd
    } else {
        suite(dir, name, diagnostic())
    };
    cmd.env("RETROFLUX_SCENARIO", "firmware").arg("--json");
    cmd
}

fn execute(dir: &Path, name: &str) -> Value {
    let out = check(action(dir, name).args(["--firmware", MAPPING]), 0);
    assert!(!out.contains(FILE));
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["firmware"], pins(BYTES));
    if name == "inspect" {
        fs::write(dir.join("routes/review.json"), out).unwrap();
    }
    report
}

#[test]
fn isolated_firmware_reaches_recording_verification_replay_transitions_and_both_bench_workers() {
    let dir = prepare();
    let root = &dir.0;
    let fragment = check(lab(root).args(["firmware", "--firmware", MAPPING]), 0);
    assert_eq!(
        serde_json::from_str::<Value>(&fragment).unwrap(),
        json!({"firmware":pins(BYTES)})
    );
    for name in [
        "generate",
        "inspect",
        "freeze",
        "run",
        "transitions",
        "bench",
    ] {
        let report = execute(root, name);
        if name == "bench" {
            for side in ["reference", "candidate"] {
                assert_eq!(report["aggregate"][side]["frames"], 9);
            }
        } else {
            assert_eq!(report["passed"], 1);
        }
    }
    let lock = fs::read_to_string(root.join("routes/lock.json")).unwrap();
    assert!(!lock.contains(FILE));
    let lock: Value = serde_json::from_str(&lock).unwrap();
    assert_eq!(lock["plan"]["firmware"], pins(BYTES));
    assert_eq!(fs::read(root.join(FILE)).unwrap(), BYTES);
}

#[test]
fn missing_or_modified_firmware_blocks_workers_even_if_the_core_would_accept_it() {
    let dir = prepare();
    let root = &dir.0;
    for name in ["generate", "inspect", "freeze"] {
        execute(root, name);
    }
    let trace = root.join("trace");
    for missing in [false, true] {
        if missing {
            fs::remove_file(root.join(FILE)).unwrap();
        } else {
            fs::write(root.join(FILE), vec![8; BYTES.len()]).unwrap();
        }
        for name in ["run", "transitions", "bench"] {
            let out = action(root, name)
                .args(["--firmware", MAPPING])
                .env("RETROFLUX_TRACE", &trace)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(2));
            let error = String::from_utf8(out.stderr).unwrap();
            assert!(error.contains(NAME) && !error.contains(FILE), "{error}");
            assert!(!trace.exists());
        }
    }
    check(action(root, "run").env("RETROFLUX_TRACE", &trace), 2);
    assert!(!trace.exists());
}

#[test]
fn inspection_binds_firmware_even_when_video_and_audio_are_unchanged() {
    let dir = prepare();
    let root = &dir.0;
    execute(root, "generate");
    execute(root, "inspect");
    let mut changed = BYTES.to_vec();
    changed[..2].copy_from_slice(&[6, 8]); // Same sum, so the fixture emits the same color.
    fs::write(root.join(FILE), &changed).unwrap();
    let mut plan: Value =
        serde_json::from_slice(&fs::read(root.join("routes/plan.json")).unwrap()).unwrap();
    plan["firmware"] = pins(&changed);
    write_plan(root, &plan);
    let report = check(action(root, "freeze").args(["--firmware", MAPPING]), 2);
    assert!(report.contains("changed since inspection"));
    assert!(!root.join("routes/lock.json").exists());
}

#[test]
fn project_verify_and_bench_use_only_plan_selected_local_mappings() {
    use sha2::{Digest, Sha256};
    let dir = prepare();
    let root = &dir.0;
    for name in ["generate", "inspect", "freeze"] {
        execute(root, name);
    }
    fs::create_dir(root.join("private")).unwrap();
    fs::rename(root.join("routes"), root.join("private/boot")).unwrap();
    fs::copy(root.join("private/boot/plan.json"), root.join("plan.json")).unwrap();
    let digest = |file: &Path| format!("{:x}", Sha256::digest(fs::read(file).unwrap()));
    let mut checksums = String::new();
    for file in ["plan.json", "private/boot/lock.json"] {
        checksums.push_str(&format!("{}  {file}\n", digest(&root.join(file))));
    }
    fs::write(root.join("pins.sha256"), checksums).unwrap();
    let core = diagnostic();
    fs::write(
        root.join("retroflux.toml"),
        format!(
            r#"version=1
[project]
name="demo"
system="test"
workspace="private"
[reference]
name="fixture"
sha256="{}"
[modes.test]
[suites.boot]
mode="test"
group="acceptance"
plan="plan.json"
workspace="boot"
pins="pins.sha256"
"#,
            digest(core)
        ),
    )
    .unwrap();
    fs::write(
        root.join("local.toml"),
        format!(
            r#"[paths]
reference={core:?}
candidate={core:?}
[paths.firmware]
"{NAME}"="{FILE}"
"unselected.bin"="does-not-exist"
"#
        ),
    )
    .unwrap();
    let project = || {
        let mut cmd = lab(root);
        cmd.args(["--local", "local.toml"]);
        cmd
    };
    check(project().arg("doctor"), 0);
    let report: Value =
        serde_json::from_str(&check(project().args(["verify", "--json"]), 0)).unwrap();
    assert_eq!(report["suites"][0]["report"]["firmware"], pins(BYTES));
    check(
        project().args([
            "suite",
            "bench",
            "--suite",
            "boot",
            "--trials",
            "1",
            "--paired",
            "--verify-first",
        ]),
        0,
    );
    fs::remove_file(root.join(FILE)).unwrap();
    check(project().arg("doctor"), 2);
    check(project().arg("verify"), 2);
    check(lab(root).args(["doctor", "--public"]), 0);
}

#[test]
fn diff_provisions_only_selected_files_and_leaves_the_next_run_empty() {
    let dir = prepare();
    let diff = || {
        let mut cmd = lab(&dir.0);
        cmd.args(["diff", "--reference"])
            .arg(diagnostic())
            .arg("--candidate")
            .arg(diagnostic())
            .args(["--frames", "2"]);
        cmd
    };
    let trace = dir.0.join("trace");
    let out = check(
        diff()
            .args(["--firmware", MAPPING])
            .env("RETROFLUX_TRACE", &trace),
        0,
    );
    assert!(out.contains(&blake3::hash(BYTES).to_string()) && !out.contains(FILE));
    assert_eq!(
        fs::read_to_string(trace)
            .unwrap()
            .matches("firmware loaded")
            .count(),
        2
    );
    check(diff().env("RETROFLUX_SCENARIO", "firmware-free"), 0);
    for invalid in ["../boot=other", "=other", MAPPING, "GBA_BIOS.BIN=other"] {
        let out = diff()
            .args(["--firmware", MAPPING, "--firmware", invalid])
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("firmware"));
    }
}

#[test]
fn firmware_free_lock_cannot_authorize_new_firmware_or_an_extra_mapping() {
    let dir = frozen();
    let path = dir.0.join("routes/lock.json");
    let runner = || suite(&dir.0, "run", pulse());
    fs::write(dir.0.join(FILE), BYTES).unwrap();
    check(runner().args(["--firmware", MAPPING]), 2);
    let mut lock: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    lock["plan"]["firmware"] = pins(BYTES);
    fs::write(path, lock.to_string()).unwrap();
    check(runner().args(["--firmware", MAPPING]), 2);
}
