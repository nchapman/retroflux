#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Output};

fn lab(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_retroflux-lab"))
        .current_dir(dir)
        .env("PATH", "")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn git_dependency_discovery_cannot_find_unrendered_manifests() {
    // Cargo scans the entire Git checkout, even outside workspace members.
    fn check(dir: &Path) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                check(&entry.path());
            } else {
                assert_ne!(
                    entry.file_name(),
                    "Cargo.toml",
                    "unrendered manifest: {:?}",
                    entry.path()
                );
            }
        }
    }
    check(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates"));
}

#[test]
fn creates_an_independent_project_without_running_tools() {
    let temp = tempfile::tempdir().unwrap();
    let output = lab(
        temp.path(),
        &[
            "new",
            "test-port2",
            "--system",
            "Test System (Gen 2)",
            "--reference",
            "Ref-v1.2",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let root = temp.path().join("test-port2");
    let read = |path: &str| fs::read_to_string(root.join(path)).unwrap();
    let guide = read("AGENTS.md");
    assert!(guide.contains("Test System (Gen 2)"));
    assert!(guide.contains("mise run lab -- --local retroflux.local.toml verify"));
    let project = read("retroflux.toml");
    assert!(project.contains("# name = \"Ref-v1.2\""));
    let config: toml::Table = toml::from_str(&project).unwrap();
    assert_eq!(config.len(), 2);
    assert_eq!(config["version"].as_integer(), Some(1));
    assert_eq!(config["project"]["name"].as_str(), Some("test-port2"));
    assert_eq!(
        config["project"]["system"].as_str(),
        Some("Test System (Gen 2)")
    );
    let local: toml::Table = toml::from_str(&read("retroflux.local.example.toml")).unwrap();
    assert_eq!(
        local["paths"]["candidate"].as_str(),
        Some("target/release/libtest_port2_libretro.dylib")
    );
    assert!(read(".gitignore").contains("retroflux.local.toml"));
    let manifest = read("Cargo.toml");
    assert!(manifest.contains("[workspace]"));
    assert!(manifest.contains("name = \"test-port2\""));
    assert!(read("libretro/Cargo.toml").contains("name = \"test-port2-libretro\""));
    let cargo: toml::Table = toml::from_str(&manifest).unwrap();
    let rev = "c86a574b6047672bc5b430201db75924fea4866c";
    for name in [
        "retroflux-core",
        "retroflux-state",
        "retroflux-trace",
        "retroflux-sdk",
        "retroflux-libretro-export",
        "retroflux-test-host",
    ] {
        assert_eq!(
            cargo["workspace"]["dependencies"][name]["rev"].as_str(),
            Some(rev)
        );
    }
    assert!(read("tools/lab.sh").contains(&format!("rev={rev}\n")));
    assert!(read("README.md").contains(rev));
    assert!(read("PLAN.md").contains(rev));
    assert!(!manifest.contains("license ="));
    assert!(read("libretro/src/lib.rs").contains("export_core!"));
    assert!(read("tests/headless.rs").contains("native_test_port2"));
    assert!(read("examples/bench.rs").contains("native_test_port2"));
    assert!(!root.join("tools/bench_compare.py").exists());
    let policy: toml::Table = toml::from_str(&read("deny.toml")).unwrap();
    assert_eq!(policy["sources"]["required-git-spec"].as_str(), Some("rev"));
    for path in [".git", "target", "retroflux.local.toml"] {
        assert!(!root.join(path).exists());
    }
    let list = lab(&root, &["suite", "list"]);
    assert!(list.status.success(), "{list:?}");
}

#[test]
fn generated_lab_launcher_runs_offline_with_an_explicit_binary() {
    let temp = tempfile::tempdir().unwrap();
    assert!(lab(temp.path(), &["new", "test-port"]).status.success());
    let root = temp.path().join("test-port");
    let output = Command::new("/bin/sh")
        .current_dir(&root)
        .env("RETROFLUX_LAB", env!("CARGO_BIN_EXE_retroflux-lab"))
        .env("PATH", "")
        .args(["tools/lab.sh", "suite", "list", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let direct = lab(&root, &["suite", "list", "--json"]);
    assert!(direct.status.success(), "{direct:?}");
    assert_eq!(output.stdout, direct.stdout);
}

#[test]
fn generated_export_reports_bad_switches_and_missing_sdk() {
    let temp = tempfile::tempdir().unwrap();
    assert!(lab(temp.path(), &["new", "test-port"]).status.success());
    let root = temp.path().join("test-port");
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = 'test-port'\nversion = '0.1.0'\n",
    )
    .unwrap();
    let lock = Command::new(env!("CARGO"))
        .current_dir(&root)
        .args(["generate-lockfile", "--offline"])
        .status()
        .unwrap();
    assert!(lock.success());
    let mut build = Command::new("sh");
    build
        .current_dir(&root)
        .env("CARGO_NET_OFFLINE", "true")
        .args(["tools/pgo.sh", "export"]);
    let invalid = build.env("RETROFLUX_PGO", "true").output().unwrap();
    assert_eq!(invalid.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("RETROFLUX_PGO"));
    let missing = build.env("RETROFLUX_PGO", "1").output().unwrap();
    assert!(!missing.status.success());
    let error = String::from_utf8_lossy(&missing.stderr);
    assert!(
        error.contains("retroflux-sdk") && !error.contains("Traceback"),
        "{error}"
    );
}

#[test]
fn generated_tasks_only_authorize_local_paths_for_acceptance() {
    let temp = tempfile::tempdir().unwrap();
    assert!(lab(temp.path(), &["new", "test-port"]).status.success());
    let root = temp.path().join("test-port");
    let mise: toml::Table =
        toml::from_str(&fs::read_to_string(root.join("mise.toml")).unwrap()).unwrap();
    let tasks = &mise["tasks"];
    assert_eq!(tasks["verify"]["depends"][0].as_str(), Some("build:export"));
    assert_eq!(
        tasks["bench:suite"]["depends"][0].as_str(),
        Some("build:export")
    );
    for (task, mode) in [
        ("build:export", "export"),
        ("pgo:record", "record"),
        ("pgo:check", "check"),
    ] {
        assert_eq!(
            tasks[task]["run"].as_str().unwrap(),
            format!("sh tools/pgo.sh {mode}")
        );
    }
    for (task, args) in [
        ("doctor:public", "doctor --public"),
        (
            "doctor",
            "--local retroflux.local.toml doctor --group acceptance",
        ),
        ("verify", "--local retroflux.local.toml verify"),
        ("bench:suite", "--local retroflux.local.toml suite bench"),
        ("bench:compare", "bench-compare"),
        (
            "profile",
            "profile capture --workload examples/profile.json --case bar",
        ),
        (
            "profile:compare",
            "profile capture --workload examples/profile.json --case bar --compare",
        ),
    ] {
        let output = Command::new("sh")
            .current_dir(&root)
            .env("RETROFLUX_LAB", "/bin/echo")
            .args(["-c", tasks[task]["run"].as_str().unwrap()])
            .output()
            .unwrap();
        assert!(output.status.success(), "{task}: {output:?}");
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), args);
    }
}

// Check SDK drift without fetching the public Git pin or depending on mise.
#[test]
fn generated_workspace_builds_and_tests_against_this_checkout() {
    check_generated_workspace(true);
}

#[test]
#[ignore = "may fetch the published Git revision; run with mise run scaffold:check"]
fn generated_workspace_checks_published_pin() {
    check_generated_workspace(false);
}

fn use_local_crates(root: &Path) {
    let manifest = root.join("Cargo.toml");
    let mut data: toml::Table = toml::from_str(&fs::read_to_string(&manifest).unwrap()).unwrap();
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates")
        .canonicalize()
        .unwrap();
    for (name, spec) in data["workspace"]["dependencies"].as_table_mut().unwrap() {
        let fields = spec.as_table_mut().unwrap();
        fields.remove("git");
        fields.remove("rev");
        fields.insert(
            "path".into(),
            crates.join(name).display().to_string().into(),
        );
    }
    fs::write(manifest, toml::to_string(&data).unwrap()).unwrap();
}

fn check_profile(root: &Path, target: &Path, use_checkout: bool) {
    // Exercise both real example builds using the starter's warm dependency cache.
    let workload = root.join("examples/profile.json");
    let original = fs::read(&workload).unwrap();
    let fixture: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let input = root.join("target/fixture.json");
    fs::create_dir_all(input.parent().unwrap()).unwrap();
    let run = |mode: &str| -> serde_json::Value {
        fs::write(&input, format!("{fixture}\n")).unwrap();
        let mut command = Command::new(env!("CARGO"));
        command.current_dir(root).env("CARGO_TARGET_DIR", target);
        if use_checkout {
            command.env("CARGO_NET_OFFLINE", "true");
        }
        command.args(["run", "--release", "--locked", "--example", "profile"]);
        if mode == "instrument" {
            command.args(["--features", "profile"]);
        }
        let output = command
            .args(["--", "--mode", mode, "--first", "21", "--frames", "60"])
            .stdin(fs::File::open(&input).unwrap())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    };
    // An archived base gets only the current Rust harness, not the workload file.
    fs::remove_file(&workload).unwrap();
    let timing = run("time");
    let invoke = |args: &str, release: &str| {
        fs::write(&input, format!("{fixture}\n{release}")).unwrap();
        Command::new(target.join("release/examples/profile"))
            .current_dir(root)
            .args(args.split_ascii_whitespace())
            .stdin(fs::File::open(&input).unwrap())
            .output()
            .unwrap()
    };
    let sample = "--mode sample --first 21 --frames 2 --repeat 2";
    let output = invoke(sample, "\n");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"READY\nDONE\n");
    let failed = invoke(sample, "x");
    assert!(!failed.status.success());
    assert_eq!(failed.stdout, b"READY\n");
    for invalid in [
        "--mode sample --first 1 --repeat 1001",
        "--mode time --first 1 --repeat 2",
        "--mode instrument --first 1",
        "--mode time --first 1 --unknown 2",
    ] {
        let output = invoke(invalid, "\n");
        assert!(!output.status.success(), "accepted {invalid}");
        assert!(output.stdout.is_empty());
    }
    let full = invoke("--mode time --first 1", "");
    assert!(full.status.success(), "{full:?}");
    let full: serde_json::Value = serde_json::from_slice(&full.stdout).unwrap();
    assert_eq!(full["ns"].as_array().unwrap().len(), 120);
    assert_eq!(full["digest"], timing["digest"]);
    for (field, value) in [
        ("/project", serde_json::json!("other")),
        ("/cases/0/suite", serde_json::json!("other")),
        ("/cases/0/id", serde_json::json!("other")),
        ("/cases/0/frames", serde_json::json!(121)),
        ("/cases/0/content_id", serde_json::json!("1".repeat(64))),
        (
            "/cases/0/recording_checksum",
            serde_json::json!("1".repeat(64)),
        ),
    ] {
        let mut changed = fixture.clone();
        *changed.pointer_mut(field).unwrap() = value;
        fs::write(&input, format!("{changed}\n")).unwrap();
        let output = Command::new(target.join("release/examples/profile"))
            .current_dir(root)
            .args(["--mode", "time", "--first", "21", "--frames", "60"])
            .stdin(fs::File::open(&input).unwrap())
            .output()
            .unwrap();
        assert!(!output.status.success(), "accepted changed {field}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("expected the synthetic fixture"));
    }
    fs::write(workload, original).unwrap();
    let mut case = run("instrument");
    let failed = invoke(sample, "\n");
    assert!(!failed.status.success());
    assert!(failed.stdout.is_empty());
    assert!(timing.get("counters").is_none());
    assert!(case.get("ns").is_none());
    assert_eq!(case["digest"], timing["digest"]);
    assert_eq!(case["first"], 21);
    assert_eq!(
        case["counters"]["dist.bar.direction.forward"],
        serde_json::json!(vec![1; 60])
    );
    assert_eq!(
        case["counters"]["dist.bar.direction.reverse"],
        serde_json::json!(vec![0; 60])
    );
    case["trials"] = serde_json::json!([timing["ns"]]);
    let capture = serde_json::json!({"schema":"retroflux.profile.v1", "project":"test-port",
        "revision":"fixture", "toolchain":"test", "cases":[case]});
    fs::write(root.join("capture.json"), capture.to_string()).unwrap();
    let report = lab(
        root,
        &[
            "profile",
            "report",
            "--input",
            "capture.json",
            "--output",
            "report.json",
            "--html",
            "profile.html",
        ],
    );
    assert!(report.status.success(), "{report:?}");
}

// Mirror the starter's `mise run check` without trusting a temporary mise.toml.
fn check_generated_workspace(use_checkout: bool) {
    let temp = tempfile::tempdir().unwrap();
    let output = lab(temp.path(), &["new", "test-port"]);
    assert!(output.status.success(), "{output:?}");
    let root = temp.path().join("test-port");
    let target = if use_checkout {
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("scaffold")
    } else {
        root.join("target")
    };
    let cargo = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO"));
        command.current_dir(&root).env("CARGO_TARGET_DIR", &target);
        if use_checkout {
            command.env("CARGO_NET_OFFLINE", "true");
        }
        if args[0] == "doc" {
            command.env("RUSTDOCFLAGS", "-D warnings -D missing-docs");
        }
        let status = command.args(args).status().unwrap();
        assert!(status.success(), "starter cargo {} failed", args.join(" "));
    };
    // `fmt --all` also follows path dependencies into the Retroflux checkout.
    cargo(&["fmt", "--all", "--check"]);
    if use_checkout {
        use_local_crates(&root);
    }
    cargo(&["generate-lockfile"]);
    cargo(&[
        "clippy",
        "--locked",
        "--workspace",
        "--all-features",
        "--all-targets",
        "--",
        "-D",
        "warnings",
    ]);
    cargo(&[
        "doc",
        "--locked",
        "--workspace",
        "--all-features",
        "--no-deps",
    ]);
    cargo(&["build", "--locked", "--workspace"]);
    cargo(&["test", "--locked", "--workspace", "--all-features"]);
    cargo(&["run", "--release", "--locked", "--example", "bench"]);
    check_profile(&root, &target, use_checkout);
    // A committed profile must not activate PGO implicitly.
    let profile = root.join("libretro/pgo.txt.gz");
    fs::write(&profile, "invalid profile").unwrap();
    let mut build = Command::new("sh");
    build
        .current_dir(&root)
        .env("CARGO_TARGET_DIR", &target)
        .env_remove("RETROFLUX_PGO")
        .args(["tools/pgo.sh", "export"]);
    if use_checkout {
        build.env("CARGO_NET_OFFLINE", "true");
    }
    assert!(build.status().unwrap().success());
    fs::remove_file(profile).unwrap();
    let library = format!(
        "{}test_port_libretro{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    for profile in ["debug", "release"] {
        assert!(target.join(profile).join(&library).is_file());
    }
    // Discover the tool in the locked SDK and exercise its plain fallback.
    let fallback = build.env("RETROFLUX_PGO", "1").output().unwrap();
    assert!(fallback.status.success(), "{fallback:?}");
    assert!(String::from_utf8_lossy(&fallback.stderr).contains("building without PGO"));
    // Exercise the actual release artifact with this Lab, including when the
    // starter itself uses the published SDK and Lab pin.
    let export = root.join("target/release").join(library);
    let path = export.to_str().unwrap();
    let result = lab(&root, &["conformance", "--core", path]);
    assert!(result.status.success(), "{result:?}");
    let result = lab(
        &root,
        &[
            "core-info",
            "--core",
            path,
            "--metadata",
            "libretro/core-info.toml",
            "--output-dir",
            ".",
        ],
    );
    assert!(result.status.success(), "{result:?}");
    let info = fs::read_to_string(root.join("test_port_libretro.info")).unwrap();
    assert!(info.contains("corename = \"test-port\""));
    assert!(info.contains("supports_no_game = \"true\""));
    if !use_checkout {
        check_published_lab(&root);
        for args in [
            vec!["bench-compare", "--help"],
            vec!["profile", "capture", "--help"],
            vec!["conformance", "--core", path],
            vec![
                "profile",
                "report",
                "--input",
                "capture.json",
                "--output",
                "pinned-report.json",
                "--html",
                "pinned-profile.html",
            ],
            vec![
                "core-info",
                "--core",
                path,
                "--metadata",
                "libretro/core-info.toml",
                "--output-dir",
                ".",
            ],
        ] {
            let output = Command::new("sh")
                .current_dir(&root)
                .env_remove("RETROFLUX_LAB")
                .arg("tools/lab.sh")
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
    }
}

#[test]
fn defaults_to_the_slug_and_never_reuses_a_destination() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    assert!(lab(path, &["new", "demo"]).status.success());
    let config = path.join("demo/retroflux.toml");
    assert!(
        fs::read_to_string(&config)
            .unwrap()
            .contains("system = \"demo\"")
    );
    fs::write(&config, "local changes").unwrap();
    fs::create_dir(path.join("empty")).unwrap();
    fs::write(path.join("file"), "keep").unwrap();
    symlink("empty", path.join("link")).unwrap();
    for name in ["demo", "file", "empty", "link"] {
        assert!(!lab(path, &["new", name]).status.success());
    }
    assert_eq!(fs::read_to_string(config).unwrap(), "local changes");
    assert_eq!(fs::read_to_string(path.join("file")).unwrap(), "keep");
    assert_eq!(fs::read_dir(path.join("empty")).unwrap().count(), 0);
}

#[test]
fn rejects_paths_and_injection_before_writing() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("work");
    fs::create_dir(&path).unwrap();
    for name in [
        ".",
        "..",
        "../escape",
        "a/b",
        "port-",
        "a--b",
        "two words",
        "{{name}}",
        "bad\"name",
    ] {
        assert!(!lab(&path, &["new", name]).status.success(), "{name}");
    }
    for invalid in ["name ", &"x".repeat(512)] {
        assert!(
            !lab(&path, &["new", "port", "--system", invalid])
                .status
                .success()
        );
    }
    for key in ["--system", "--reference"] {
        for value in ["", "{{name}}", "name\"", "foo\n[paths]", "$(touch bad)"] {
            assert!(
                !lab(&path, &["new", "demo", key, value]).status.success(),
                "{key} {value:?}"
            );
        }
    }
    assert!(!temp.path().join("escape").exists());
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
}

// Exercise the rendered launcher, not a Lab from PATH or a developer override.
fn check_published_lab(root: &Path) {
    use sha2::{Digest, Sha256};

    let doctor = |code| {
        let output = Command::new("sh")
            .current_dir(root)
            .env_remove("RETROFLUX_LAB")
            .args(["tools/lab.sh", "doctor", "--public", "--json"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["scope"], "public");
        report
    };
    assert_eq!(doctor(2)["suites"], serde_json::json!([]));

    let config = root.join("retroflux.toml");
    let project = fs::read_to_string(&config).unwrap();
    let digest = "0".repeat(64);
    let (header, example) = project.split_once("# [reference]").unwrap();
    let enabled = format!("{header}[reference]{}", example.replace("# ", ""))
        .replace("<64 lowercase hex digits>", &digest);
    fs::write(config, enabled).unwrap();
    let plan = r#"{"version":1,"cases":[{"id":"demo","recording":"demo.rfr","goal":"See the bar","choices":["idle"],"decisions":1,"hold":1}]}"#;
    let path = "suites/gameplay/acceptance/default.json";
    fs::write(root.join(path), plan).unwrap();
    fs::write(
        root.join("suites/gameplay/acceptance/default.sha256"),
        format!(
            "{:x}  {path}\n{digest}  .retroflux/gameplay/default/lock.json\n",
            Sha256::digest(plan)
        ),
    )
    .unwrap();
    assert_eq!(doctor(0)["suites"][0]["cases"], 1);
    fs::write(root.join(path), format!("{plan}\n")).unwrap();
    doctor(2);
}
