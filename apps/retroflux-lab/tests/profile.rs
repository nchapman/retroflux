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
fn report_can_rank_window_differences_without_counting_a_game_twice() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut target = capture();
    for key in ["pairing", "pair_id"] {
        target.as_object_mut().unwrap().remove(key);
    }
    target["cases"][0]["trials"] = json!([[20000, 20000]]);
    target["cases"][0]["stacks"] = json!([
        {"frames":["draw", "ppu::tile"], "count":30},
        {"frames":["cpu::step"], "count":70}
    ]);
    let mut control = target.clone();
    control["cases"][0]["first"] = json!(1);
    control["cases"][0]["trials"] = json!([[15000, 15000]]);
    control["cases"][0]["stacks"] = json!([{"frames":["cpu::step"],"count":200}]);
    control["cases"][0]["counters"] = json!({"cpu.ops":[3,4]});
    fs::write(root.join("capture.json"), target.to_string()).unwrap();
    fs::write(root.join("control.json"), control.to_string()).unwrap();
    let result = lab(root, "report")
        .args(["index.html", "--control", "control.json"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let report: Value =
        serde_json::from_slice(&fs::read(root.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["opportunities"]["games"], 1);
    assert_eq!(report["worklist"][0]["symbol"], "ppu::tile");
    assert_eq!(report["worklist"][0]["caller"], "draw");
    let diff = &report["window_contrast"];
    assert_eq!(diff["subsystems"][0]["name"], "Video");
    assert_eq!(diff["subsystems"][0]["delta_ns"], 6000.);
    assert_eq!(diff["subsystems"][1]["delta_ns"], -1000.);
    assert!(diff["counters"]["ppu.lines"]["control"].is_null());
    assert!(diff["counters"]["cpu.ops"]["target"].is_null());
    let brief = fs::read_to_string(root.join("report.md")).unwrap();
    assert!(brief.contains("Video | 6.00 | 0.00 | +6.00"));
    assert!(brief.contains("ppu::tile"));
}

#[test]
fn compare_repeated_window_pairs_and_reject_incomplete_sets_before_writing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut p = capture();
    for key in ["pairing", "pair_id"] {
        p.as_object_mut().unwrap().remove(key);
    }
    p["cases"][0]["stacks"][0]["count"] = json!(100);
    for (file, first, ns) in [
        ("capture.json", 10, 40),
        ("control", 1, 20),
        ("again", 10, 42),
        ("baseline", 1, 21),
    ] {
        p["cases"][0]["first"] = json!(first);
        p["cases"][0]["trials"] = json!([[ns, ns]]);
        fs::write(root.join(file), p.to_string()).unwrap();
    }
    let mut command = lab(root, "report");
    command.args([
        "index.html",
        "--control",
        "control",
        "--repeat-target",
        "again",
    ]);
    let failure = command.output().unwrap();
    assert!(!failure.status.success());
    assert!(String::from_utf8_lossy(&failure.stderr).contains("--repeat-control"));
    assert!(!root.join("report.json").exists());
    let result = command
        .args(["--repeat-control", "baseline"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let report: Value =
        serde_json::from_slice(&fs::read(root.join("report.json")).unwrap()).unwrap();
    assert_eq!(
        report["window_contrast"]["repeatability"]["runs"][1]["delta_ns"],
        21.
    );
    assert!(
        fs::read_to_string(root.join("report.md"))
            .unwrap()
            .contains("Target slower in 2/2")
    );
}

#[test]
fn normalize_only_an_explicit_sampled_lead() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut target = capture();
    for key in ["pairing", "pair_id"] {
        target.as_object_mut().unwrap().remove(key);
    }
    target["cases"][0]["stacks"] =
        json!([{"frames":["draw"],"count":50},{"frames":["run"],"count":50}]);
    let mut control = target.clone();
    control["cases"][0]["first"] = json!(1);
    control["cases"][0]["trials"] = json!([[10, 15], [10, 15]]);
    fs::write(root.join("capture.json"), target.to_string()).unwrap();
    fs::write(root.join("control.json"), control.to_string()).unwrap();
    for option in [
        vec![],
        vec!["--counter", "ppu.lines"],
        vec!["--control", "control.json"],
    ] {
        let result = lab(root, "report")
            .args(["index.html", "--lead", "2"])
            .args(option)
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(!root.join("report.json").exists());
    }
    let result = lab(root, "report")
        .args([
            "index.html",
            "--lead",
            "2",
            "--control",
            "control.json",
            "--counter",
            "ppu.lines",
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let report: Value =
        serde_json::from_slice(&fs::read(root.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["focus_lead"], 2);
    let brief = fs::read_to_string(root.join("report.md")).unwrap();
    assert_eq!(brief.matches("× per event").count(), 1);
    assert!(
        brief
            .split_once("### 2.")
            .unwrap()
            .1
            .contains("× per event")
    );
}

#[test]
fn focused_report_recommends_a_stress_window_repeat_and_disjoint_guard() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut input = capture();
    let route = |name: &str, work: Vec<u64>| {
        let mut case = input["cases"][0].clone();
        case["name"] = json!(name);
        case["trials"] = json!([vec![1000; work.len()]]);
        case["counters"] = json!({"tiles":work});
        case
    };
    input["cases"] = json!([
        route("burst", [vec![0; 121], vec![100; 120]].concat()),
        route("steady", vec![60; 240]),
        route("other", [vec![0; 120], vec![80; 120]].concat()),
        route("idle", vec![0; 120]),
        route("short", vec![500; 119]),
    ]);
    fs::write(root.join("capture.json"), input.to_string()).unwrap();
    let run = |name| {
        lab(root, "report")
            .args(["index.html", "--counter", name])
            .output()
            .unwrap()
    };
    assert!(!run("missing").status.success());
    let result = run("tiles");
    assert!(result.status.success(), "{result:?}");
    let report: Value =
        serde_json::from_slice(&fs::read(root.join("report.json")).unwrap()).unwrap();
    let plan = &report["experiments"]["tiles"];
    assert_eq!(report["focus_counter"], "tiles");
    assert_eq!(plan["windows"][0]["game"], "burst");
    assert_eq!(plan["windows"][0]["first"], 131);
    assert_eq!(plan["windows"][1]["game"], "steady");
    assert_eq!(plan["windows"][2]["last"], 129);
    assert_eq!(plan["windows"][2]["per_frame"], 0.);
    assert_eq!(plan["eligible"], 4);
    let brief = fs::read_to_string(root.join("report.md")).unwrap();
    assert!(brief.contains("Stress | `burst` | 131–250"));
    assert!(brief.contains("Repeat | `steady`"));
    assert!(brief.contains("Guard | `burst`"));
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
    let brief = fs::read_to_string(root.join("report.md")).unwrap();
    assert!(brief.contains("report=./report.json"));
    assert!(brief.contains("--arg group 'Other'"));
    assert!(brief.contains("--arg game 'demo/test'"));
    assert!(brief.contains("Other | `####################` 100.00%"));
    assert!(brief.contains("Collect more evidence"));
    assert!(brief.contains("`paint<T>`"));
    assert!(brief.contains("`demo/test` | 10–11"));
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

#[cfg(unix)]
#[test]
fn dangling_markdown_link_blocks_publication() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("capture.json"), capture().to_string()).unwrap();
    std::os::unix::fs::symlink("missing", root.join("report.md")).unwrap();
    let result = lab(root, "report").arg("index.html").output().unwrap();
    assert!(!result.status.success());
    assert!(root.join("report.md").is_symlink());
    assert!(!root.join("index.html").exists());
    assert!(!root.join("report.json").exists());
}

#[test]
fn markdown_preflights_all_destinations_and_accepts_an_override() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut input = capture();
    input["cases"][0]["stacks"] = json!([]);
    fs::write(root.join("capture.json"), input.to_string()).unwrap();
    fs::write(root.join("report.md"), "keep").unwrap();
    let run = |args: &[&str]| {
        lab(root, "report")
            .arg("index.html")
            .args(args)
            .output()
            .unwrap()
    };
    for args in [
        &[][..],
        &["--markdown", "./index.html"],
        &["--markdown", "report.json"],
    ] {
        assert!(!run(args).status.success());
        assert!(!root.join("index.html").exists());
        assert!(!root.join("report.json").exists());
    }
    assert!(run(&["--markdown", "brief.md"]).status.success());
    assert_eq!(fs::read_to_string(root.join("report.md")).unwrap(), "keep");
    assert!(
        fs::read_to_string(root.join("brief.md"))
            .unwrap()
            .contains("No sampled stacks")
    );
}

#[test]
fn offline_queries_accept_captures_and_write_only_json_to_stdout() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut other = capture();
    for k in ["pairing", "pair_id"] {
        other.as_object_mut().unwrap().remove(k);
    }
    other["drilldowns"] =
        json!([{"counter":"ppu.lines","groups":["ppu.path","ppu.miss"],"recipe":"trace-rows"}]);
    other["cases"][0]["counters"]["dist.ppu.path.cached"] = json!([3, 0]);
    fs::write(root.join("first.json"), other.to_string()).unwrap();
    other["cases"][0]["name"] = json!("demo/second");
    other["cases"][0]["trials"] = json!([[60, 60], [60, 60]]);
    fs::write(root.join("second.json"), other.to_string()).unwrap();
    let query = |mode, extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_retroflux-lab"))
            .current_dir(root)
            .args(["profile", mode, "--input", "first.json"])
            .args(extra)
            .output()
            .unwrap()
    };
    let data = query(
        "explain",
        &[
            "--case",
            "demo/test",
            "--first",
            "11",
            "--frames",
            "1",
            "--counter",
            "ppu.lines",
        ],
    );
    assert!(data.status.success(), "{data:?}");
    let result: Value = serde_json::from_slice(&data.stdout).unwrap();
    let focus = &result["insights"]["focus"];
    assert_eq!(focus["peak"], 8);
    assert_eq!(
        focus["drilldown"],
        json!({"recipe":"trace-rows", "groups":[
            {"group":"ppu.path", "measured":true, "total":"0"},
            {"group":"ppu.miss", "measured":false, "total":null}
        ]})
    );
    let data = query(
        "contrast",
        &[
            "--input",
            "second.json",
            "--counter",
            "ppu.lines",
            "--counter",
            "dist.ppu.path.cached",
            "--frames",
            "1",
            "--tolerance-pct",
            "0",
        ],
    );
    assert!(data.status.success(), "{data:?}");
    let result: Value = serde_json::from_slice(&data.stdout).unwrap();
    assert_eq!(result["pair"]["faster"]["first"], 10);
    assert_eq!(result["pair"]["slower"]["name"], "demo/second");
    assert_eq!(result["pair"]["gap_ns"], 40.0);
    assert_eq!(result["pair"]["drilldowns"], other["drilldowns"]);
    let groups = &result["pair"]["distributions"];
    assert_eq!(groups["ppu.path"]["faster"]["total"], "3");
    assert_eq!(
        groups["ppu.path"]["slower"]["buckets"]["cached"]["pct"],
        100.
    );
    assert_eq!(
        groups["ppu.miss"],
        json!({"faster":null,"slower":null,"different_bucket_sets":false})
    );
    let data = query("opportunities", &["--input", "second.json"]);
    assert!(data.status.success(), "{data:?}");
    let result: Value = serde_json::from_slice(&data.stdout).unwrap();
    assert_eq!(result["opportunities"]["games"], 2);
    assert_eq!(result["opportunities"]["exposure"]["time_ns"], "170");
    assert_eq!(result["opportunities"]["drilldowns"], other["drilldowns"]);
    let data = query(
        "breakdown",
        &["--input", "second.json", "--counter", "ppu.lines"],
    );
    assert!(data.status.success(), "{data:?}");
    let result: Value = serde_json::from_slice(&data.stdout).unwrap();
    assert_eq!(result["cases"].as_array().unwrap().len(), 2);
    assert_eq!(result["cases"][0]["group_total"], Value::Null);
    assert!(
        !query("breakdown", &["--counter", "absent"])
            .status
            .success()
    );
    let bad = query("explain", &["--first", "9"]);
    assert!(!bad.status.success() && bad.stdout.is_empty());
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    assert!(
        query(
            "report",
            &[
                "--input",
                "second.json",
                "--output",
                "combined.json",
                "--html",
                "combined.html"
            ]
        )
        .status
        .success()
    );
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
    assert!(!root.join("report.md").exists());
    let result = run(&base);
    assert!(result.status.success(), "{result:?}");
    let report: Value =
        serde_json::from_slice(&fs::read(root.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["cases"][0]["comparison"]["change_pct"], -50.0);
    let brief = fs::read_to_string(root.join("report.md")).unwrap();
    assert!(brief.contains("Paired against `previous`"));
    assert!(brief.contains("-50.00% inconclusive"));
    assert!(brief.contains("sort_by(-.comparison.change_pct)"));
}
