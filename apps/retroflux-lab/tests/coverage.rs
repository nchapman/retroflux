use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};

fn run(dir: &Path, files: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_retroflux-lab"))
        .current_dir(dir)
        .arg("coverage")
        .args(files)
        .output()
        .unwrap()
}

fn invalid(dir: &Path, files: &[&str]) -> String {
    let output = run(dir, files);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
    String::from_utf8(output.stderr).unwrap()
}

fn capture(events: &[Value]) -> String {
    let header = json!({"schema":"retroflux.timeline.v1", "stream":"demo", "clock":"dots",
        "domain":"demo-v1", "request_id":"demo", "count":events.len()});
    let mut text = format!("{header}\n");
    for (i, event) in events.iter().enumerate() {
        let record = json!({"frame":1,"ticks":i+1,"event":event});
        text.push_str(&format!("{record}\n"));
    }
    text
}

fn fetch(space: &str, address: u64, region: Option<&str>) -> Value {
    let mut bus = json!({"type":"bus","kind":"fetch","space":space,"address":address,"value":1});
    if let Some(region) = region {
        bus["location"] = json!({"region":region,"offset":5});
    }
    bus
}

#[test]
fn distinguishes_aliases_banks_and_unmapped_address_spaces() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut read = fetch("main", 7, Some("data"));
    read["kind"] = json!("read");
    let mut write = fetch("main", 8, None);
    write["kind"] = json!("write");
    let first = capture(&[
        fetch("main", 5, Some("rom")),
        fetch("main", 6, Some("rom")),
        fetch("main", 5, None),
        fetch("main", 5, None),
        read,
        write,
    ]);
    let second = capture(&[
        fetch("main", 5, Some("rom")),
        fetch("main", 5, Some("bank")),
        fetch("main", 5, None),
        fetch("aux", 5, None),
    ]);
    fs::write(dir.join("a"), first).unwrap();
    fs::write(
        dir.join("b"),
        second.replace(r#""request_id":"demo""#, r#""request_id":"different""#),
    )
    .unwrap();
    let args = ["a", "b", "a"];
    let output = run(dir, &args);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, run(dir, &args).stdout);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema"], "retroflux.execution-coverage.v1");
    assert_eq!(report["stream"], "demo");
    assert_eq!(report["domain"], "demo-v1");
    assert_eq!(report["selected"], json!([0, 1]));
    let files = &report["files"];
    assert_eq!(files[1]["request_id"], "different");
    for key in ["physical_fetches", "unmapped_fetches"] {
        assert_eq!(files[0][key], 1);
        assert_eq!(files[1][key], 2);
        assert_eq!(files[1]["novel"][key], 1);
        assert_eq!(files[2]["novel"][key], 0);
        assert_eq!(report["union"][key], 2);
    }
    let reversed = run(dir, &["b", "a"]);
    assert_eq!(
        serde_json::from_slice::<Value>(&reversed.stdout).unwrap()["selected"],
        json!([0])
    );
}

#[test]
fn selection_includes_hardware_and_points_but_ignores_field_changes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let start = json!({"type":"hardware","component":"dma","event":"start","fields":{}});
    let changed = json!({"type":"hardware","component":"dma","event":"start","fields":{"size":10}});
    let point = json!({"type":"point","component":"dma","point":"start"});
    let other = json!({"type":"point","component":"audio","point":"start"});
    fs::write(dir.join("a"), capture(&[start.clone(), start])).unwrap();
    fs::write(dir.join("b"), capture(&[point.clone(), other.clone()])).unwrap();
    fs::write(dir.join("c"), capture(&[changed, point, other])).unwrap();
    let output = run(dir, &["a", "b", "c"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["selected"], json!([0, 1]));
    let files = &report["files"];
    assert_eq!(files[0]["novel"]["hardware_events"], 1);
    assert_eq!(files[1]["novel"]["points"], 2);
    assert_eq!(files[2]["components"], json!(["audio", "dma"]));
    assert_eq!(files[2]["hardware_events"], json!([["dma", "start"]]));
    assert_eq!(
        files[2]["points"],
        json!([["audio", "start"], ["dma", "start"]])
    );
    assert_eq!(files[2]["novel"]["hardware_events"], 0);
    assert_eq!(files[2]["novel"]["points"], 0);
}

#[test]
fn rejects_incompatible_incomplete_or_excessive_inputs_without_partial_output() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let valid = capture(&[fetch("main", 1, None), fetch("main", 2, None)]);
    fs::write(dir.join("a"), &valid).unwrap();
    for bad in [
        valid.replace("\"stream\":\"demo\"", "\"stream\":\"other\""),
        valid.replace("demo-v1", "demo-v2"),
        valid.replace("dots", "cycles"),
        valid.replace("\"count\":2", "\"count\":3"),
        valid.replace("\"ticks\":1", "\"ticks\":3"),
        format!("{valid}not JSON\n"),
    ] {
        fs::write(dir.join("bad"), bad).unwrap();
        assert!(invalid(dir, &["a", "bad"]).contains("bad"));
    }
    invalid(dir, &[]);
    invalid(dir, &["missing"]);
    invalid(dir, &["a"; 257]);
    fs::File::create(dir.join("large"))
        .unwrap()
        .set_len(512 * 1024 * 1024)
        .unwrap();
    assert!(invalid(dir, &["a", "large"]).contains("512 MiB"));
}

#[test]
fn valid_read_only_capture_does_not_force_selection() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut read = fetch("main", 42, Some("system"));
    read["kind"] = json!("read");
    fs::write(dir.join("read"), capture(&[read])).unwrap();
    let output = run(dir, &["read"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["selected"], json!([]));
}

#[test]
fn limits_repeated_report_labels_across_files() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let points: Vec<_> = (0..1025)
        .map(|n| json!({"type":"point", "component":"unit", "point":format!("p{n}")}))
        .collect();
    fs::write(dir.join("labels"), capture(&points)).unwrap();
    assert!(invalid(dir, &["labels"; 8]).contains("8192"));
}

fn access(kind: &str, address: u64, value: u8) -> Value {
    json!({"type":"bus","kind":kind,"space":"cpu","address":address,"value":value})
}

#[test]
fn register_evidence_is_scoped_directional_and_additive_without_changing_selection() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut other = access("write", 17, 255);
    other["space"] = json!("aux");
    let mut mapped = access("read", 16, 0x81);
    mapped["location"] = json!({"region":"io","offset":0});
    let blocked = json!({"type":"execution","component":"cpu","activity":1,
        "action":{"kind":"write","space":"cpu","address":16,"value":0,"outcome":"blocked"}});
    let first = capture(&[
        access("write", 32, 0),
        mapped,
        access("read", 16, 1),
        access("write", 16, 255),
        access("read", 18, 1),
        other,
        blocked,
    ]);
    fs::write(dir.join("a"), first).unwrap();
    fs::write(
        dir.join("b"),
        capture(&[access("read", 16, 0x02), access("write", 17, 0x55)]),
    )
    .unwrap();
    fs::write(dir.join("none"), capture(&[fetch("cpu", 16, None)])).unwrap();
    let output = run(
        dir,
        &[
            "--io-space",
            "cpu",
            "--io-range",
            "32",
            "--io-range",
            "0x10-0x11",
            "a",
            "b",
            "a",
            "none",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let mut report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let empty = json!({"count":0,"seen_zero":0,"seen_one":0});
    let a = json!([
        {"address":16,"reads":{"count":2,"seen_zero":254,"seen_one":129},"writes":{"count":1,"seen_zero":0,"seen_one":255}},
        {"address":32,"reads":empty,"writes":{"count":1,"seen_zero":255,"seen_one":0}}
    ]);
    assert_eq!(report["files"][0]["registers"], a);
    assert_eq!(report["files"][2]["registers"], a);
    assert_eq!(report["files"][3]["registers"], json!([]));
    assert_eq!(
        report["io"],
        json!({"space":"cpu","ranges":[[16,17],[32,32]],"registers":[
            {"address":16,"reads":{"count":5,"seen_zero":255,"seen_one":131},"writes":{"count":2,"seen_zero":0,"seen_one":255}},
            {"address":17,"reads":empty,"writes":{"count":1,"seen_zero":170,"seen_one":85}},
            {"address":32,"reads":empty,"writes":{"count":2,"seen_zero":255,"seen_one":0}}
        ]})
    );
    report.as_object_mut().unwrap().remove("io");
    for file in report["files"].as_array_mut().unwrap() {
        file.as_object_mut().unwrap().remove("registers");
    }
    let plain = run(dir, &["a", "b", "a", "none"]);
    assert_eq!(
        report,
        serde_json::from_slice::<Value>(&plain.stdout).unwrap()
    );
}

#[test]
fn register_scope_requires_a_valid_space_and_bounded_disjoint_ranges() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("a"), capture(&[access("read", u64::MAX, 0)])).unwrap();
    invalid(dir, &["--io-space", "cpu", "a"]);
    invalid(dir, &["--io-range", "1", "a"]);
    invalid(dir, &["--io-space", " ", "--io-range", "1", "a"]);
    for range in [
        "",
        "0x",
        "0x+1",
        "1-",
        "2-1",
        "0-0xffffffffffffffff",
        "0-4096",
        "18446744073709551616",
    ] {
        invalid(dir, &["--io-space", "cpu", "--io-range", range, "a"]);
    }
    for range in ["0-1", "1-2", "2-4096"] {
        invalid(
            dir,
            &[
                "--io-space",
                "cpu",
                "--io-range",
                "0-1",
                "--io-range",
                range,
                "a",
            ],
        );
    }
    let args = ["--io-space", "cpu", "--io-range", "0xffffffffffffffff", "a"];
    let report: Value = serde_json::from_slice(&run(dir, &args).stdout).unwrap();
    assert_eq!(report["io"]["registers"][0]["address"], u64::MAX);
    fs::write(dir.join("a"), capture(&[])).unwrap();
    assert!(invalid(dir, &args).contains("header"));
}

#[test]
fn limits_register_rows_across_repeated_inputs_without_partial_output() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let events: Vec<_> = (0..4096).map(|n| access("write", n, 1)).collect();
    fs::write(dir.join("full"), capture(&events)).unwrap();
    let at_limit = run(
        dir,
        &["--io-space", "cpu", "--io-range", "0-4095", "full", "full"],
    );
    assert!(at_limit.status.success(), "{:?}", at_limit.stderr);
    let report: Value = serde_json::from_slice(&at_limit.stdout).unwrap();
    let rows = report["io"]["registers"].as_array().unwrap();
    assert_eq!(rows.len(), 4096);
    assert_eq!(rows[4095]["writes"]["count"], 2);
    let error = invalid(
        dir,
        &[
            "--io-space",
            "cpu",
            "--io-range",
            "0-4095",
            "full",
            "full",
            "full",
        ],
    );
    assert!(error.contains("8192"), "{error}");
}
