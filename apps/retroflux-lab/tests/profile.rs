use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

fn capture() -> Value {
    let hash = "a".repeat(64);
    json!({"schema":"retroflux.profile.v1", "project":"probe", "revision":"current",
        "toolchain":"rustc <test> & friends", "pairing":"ab-ba", "pair_id":hash,
        "cases":[{"name":"demo/test", "first":10, "content_id":hash,
        "recording_checksum":hash, "digest":hash, "trials":[[20,30],[20,30]],
        "counters":{"ppu.lines":[8,8]}, "stacks":[{"frames":["display", "paint<T>"], "count":4}]}]})
}

fn lab(root: &Path, mode: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.current_dir(root).args([
        "profile",
        mode,
        "--input",
        "capture.json",
        "--output",
        "report.json",
        "--html",
    ]);
    cmd
}

#[test]
fn report_is_self_contained_and_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("capture.json"), capture().to_string()).unwrap();
    let run = |html| lab(root, "report").arg(html).output().unwrap();
    assert!(!run("./report.json").status.success());
    assert!(!run("missing/page.html").status.success());
    assert!(!root.join("report.json").exists());
    let result = run("index.html");
    assert!(result.status.success(), "{result:?}");
    let page = fs::read_to_string(root.join("index.html")).unwrap();
    assert!(!page.contains("__PROFILE_DATA__"));
    assert!(page.contains(r"paint\u003cT\u003e"));
    assert!(!page.contains("paint<T>"));
    assert!(!run("other.html").status.success());
    assert!(!root.join("other.html").exists());
    let report: Value =
        serde_json::from_slice(&fs::read(root.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["cases"][0]["stats"]["slowest_start"], 10);
}

#[test]
fn compare_blocks_digest_drift_before_publishing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut base = capture();
    fs::write(root.join("capture.json"), base.to_string()).unwrap();
    base["revision"] = json!("previous");
    base["cases"][0]["trials"] = json!([[40, 60], [40, 60]]);
    let run = |data: &Value| {
        fs::write(root.join("base.json"), data.to_string()).unwrap();
        lab(root, "compare")
            .args(["page.html", "--base", "base.json"])
            .output()
            .unwrap()
    };
    let mut bad = base.clone();
    bad["cases"][0]["digest"] = json!("b".repeat(64));
    assert!(!run(&bad).status.success());
    assert!(!root.join("page.html").exists());
    let result = run(&base);
    assert!(result.status.success(), "{result:?}");
    let report: Value =
        serde_json::from_slice(&fs::read(root.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["cases"][0]["comparison"]["change_pct"], -50.0);
}
