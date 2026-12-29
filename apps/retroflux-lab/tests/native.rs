#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use serde_json::{Value, json};

// A dependency-free trusted port: exercise Git, Cargo and the embedded Python
// package from outside the source tree without rebuilding the SDK five times.
#[test]
fn installed_drivers_overlay_the_current_harness_and_publish_only_verified_pairs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let examples = root.join("examples");
    fs::create_dir_all(examples.join("support")).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/lib.rs"), "").unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='probe'\nversion='1.0.0'\nedition='2024'\n[features]\nprofile=[]\n",
    )
    .unwrap();
    let run = |tool: &str, args: &[&str]| {
        Command::new(tool)
            .current_dir(root)
            .env("CARGO_NET_OFFLINE", "true")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(run(env!("CARGO"), &["generate-lockfile"]).status.success());
    assert!(run("git", &["init", "-q"]).status.success());
    assert!(run("git", &["add", "."]).status.success());
    assert!(
        run(
            "git",
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "-qm",
                "fixture"
            ]
        )
        .status
        .success()
    );
    // Both examples and their support file are absent in HEAD.
    let hash = "c".repeat(64);
    let report = json!({"name":"probe", "frames":1, "elapsed_ns":50, "p50_ns":50, "p95_ns":50,
        "p99_ns":50, "slowest_start":1, "slowest_ns":50, "digest":hash});
    fs::write(
        examples.join("support/shared.rs"),
        format!("const REPORT: &str = r#\"{report}\"#;"),
    )
    .unwrap();
    fs::write(
        examples.join("bench.rs"),
        r#"include!("support/shared.rs"); fn main() { println!("{REPORT}"); }"#,
    )
    .unwrap();
    let lab = env!("CARGO_BIN_EXE_retroflux-lab");
    let output = run(
        lab,
        &[
            "bench-compare",
            "--source",
            "examples/support/shared.rs",
            "HEAD",
            "--pairs",
            "2",
            "--json",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let comparison: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(comparison["cases"][0]["paired_change_percent"], 0.0);
    assert_eq!(comparison["cases"][0]["digest"], hash);

    let workload = json!({"project":"probe", "cases":[{"suite":"demo", "id":"bar", "frames":3,
        "content_id":hash, "recording_checksum":hash, "recording":"/private/input"}]});
    fs::write(root.join("work.json"), workload.to_string()).unwrap();
    let mut row = json!({"name":"demo/bar", "first":2, "content_id":hash,
        "recording_checksum":hash, "digest":hash});
    let mut timing = row.clone();
    timing["ns"] = json!([50, 60]);
    row["counters"] = json!({"rows":[0, 2]});
    let source = |row: &Value| {
        format!(
            r##"fn main() {{
        let mut input = String::new(); std::io::stdin().read_line(&mut input).unwrap();
        assert!(input.contains("/private/input"));
        let data = if cfg!(feature="profile") {{ r#"{row}"# }} else {{ r#"{timing}"# }};
        println!("{{data}}");
    }}"##
        )
    };
    let capture = |dest: &str| {
        run(
            lab,
            &[
                "profile",
                "capture",
                "--workload",
                "work.json",
                "--case",
                "bar",
                "--first",
                "2",
                "--base",
                "HEAD",
                "--trials",
                "2",
                "--output",
                dest,
            ],
        )
    };
    fs::write(examples.join("profile.rs"), source(&row)).unwrap();
    let output = capture("pair");
    assert!(output.status.success(), "{output:?}");
    let pair = root.join("pair");
    assert_eq!(pair.metadata().unwrap().permissions().mode() & 0o077, 0);
    let read = |name: &str| -> Value {
        let text = fs::read_to_string(pair.join(name)).unwrap();
        assert!(!text.contains("/private/input"));
        serde_json::from_str(&text).unwrap()
    };
    let current = read("capture.json");
    let base = read("base.json");
    assert_eq!(current["pairing"], "ab-ba");
    assert_eq!(current["pair_id"], base["pair_id"]);
    assert!(base["cases"][0].get("counters").is_none());
    assert_eq!(current["cases"][0]["counters"], row["counters"]);
    assert_eq!(current["cases"][0]["trials"], json!([[50, 60], [50, 60]]));
    for name in ["report.json", "report.md", "index.html"] {
        assert!(pair.join(name).is_file());
    }
    assert!(!capture("pair").status.success());
    assert_eq!(read("capture.json"), current);
    row["digest"] = json!("d".repeat(64));
    fs::write(examples.join("profile.rs"), source(&row)).unwrap();
    let failed = capture("diverged");
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("digest"));
    assert!(!root.join("diverged").exists());
}
