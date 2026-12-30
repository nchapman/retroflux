mod compact;
mod investigation;
mod repeats;
mod worklist;

use super::*;
use serde_json::json;

fn analyze(input: &[u8], base: Option<&[u8]>) -> Result<Value, String> {
    serde_json::to_value(prepare(&[input], base, None)?).map_err(|err| err.to_string())
}

#[test]
fn direct_render_matches_analysis_and_escapes_inline_data() {
    let mut input = profile();
    input["cases"][0]["stacks"][0]["frames"][0] = json!("λ<script>&");
    let bytes = serde_json::to_vec(&input).unwrap();
    let files = render_bundle(&[&bytes], None, None, "report.json").unwrap();
    let report = analyze(&bytes, None).unwrap();
    assert_eq!(files.json, report.to_string());
    assert_eq!(files.html, embed(&report.to_string()));
    assert!(files.html.contains(r"λ\u003cscript\u003e\u0026"));
}

#[test]
fn markdown_protects_code_spans_and_limits_the_route_list() {
    let mut input = profile();
    let mut case = input["cases"][0].clone();
    case["stacks"][0]["frames"][1] = json!("apu::mix`|<test>");
    input["cases"] = (0..11)
        .map(|i| {
            case["name"] = json!(format!("route-{i}"));
            case["trials"] = json!([[i + 1, i + 2]]);
            case.clone()
        })
        .collect();
    let brief = render_bundle(
        &[input.to_string().as_bytes()],
        None,
        None,
        "bad$(whoami).json",
    )
    .unwrap()
    .markdown;
    assert!(brief.contains(r"`` apu::mix`\|<test> ``"));
    assert!(!brief.contains("whoami"));
    assert!(brief.contains("--arg game 'route-10'"));
    assert!(brief.contains("Showing 10 of 11"));
    assert!(brief.contains("`route-10`"));
    assert!(!brief.contains("| `route-0` |"));
}

fn profile() -> Value {
    json!({
        "schema":"retroflux.profile.v1", "project":"retroflux-snes", "revision":"abcd123-dirty",
        "toolchain":"rustc 1.95.0", "cases":[{
            "name":"ntsc/probe", "content_id":"a".repeat(64), "recording_checksum":"b".repeat(64),
            "digest":"c".repeat(64), "first":12, "trials":[[1,5],[2,7]],
            "counters":{"ppu.lines":[0,262]}, "stacks":[{"frames":["root","probe::step"],"count":5}]
        }]
    })
}

#[test]
fn allow_two_full_opcode_tables_and_device_counters() {
    let mut input = profile();
    for cpu in ["cpu", "spc700"] {
        for opcode in 0..=255 {
            input["cases"][0]["counters"][format!("{cpu}.opcode.{opcode:02x}")] = json!([0, 5]);
        }
    }
    let data = single(&input).unwrap();
    assert_eq!(
        data["cases"][0]["counters"]["spc700.opcode.ff"],
        json!([0, 5])
    );
}

fn paired(times: &[u64]) -> Value {
    let mut p = profile();
    p["pairing"] = json!("ab-ba");
    p["pair_id"] = json!("d".repeat(64));
    p["cases"][0]["trials"] = json!(times.iter().map(|&t| [t, t]).collect::<Vec<_>>());
    p
}

fn single(input: &Value) -> Result<Value, String> {
    analyze(input.to_string().as_bytes(), None)
}

fn compare(input: &Value, base: &Value) -> Result<Value, String> {
    analyze(
        input.to_string().as_bytes(),
        Some(base.to_string().as_bytes()),
    )
}

#[test]
fn report_keeps_evidence_and_uses_exact_midpoints() {
    let p = profile();
    let report = single(&p).unwrap();
    assert_eq!(report["schema"], "retroflux.profile-report.v1");
    assert!(report.get("base").is_none());
    let case = &report["cases"][0];
    assert!(case.get("comparison").is_none() && case.get("trials").is_none());
    for key in [
        "name",
        "first",
        "content_id",
        "recording_checksum",
        "digest",
        "counters",
        "stacks",
    ] {
        assert_eq!(case[key], p["cases"][0][key]);
    }
    assert_eq!(case["ns"], json!([1.5, 6]));
    assert_eq!(
        case["stats"],
        json!({"p50_ns":1.5,"p95_ns":6,"p99_ns":6,"mean_ns":3.75,"slowest_start":12,"slowest_ns":7.5})
    );
}

#[test]
fn absolute_first_tied_sliding_window_and_nearest_rank() {
    let mut p = profile();
    let case = p["cases"][0].as_object_mut().unwrap();
    case.remove("counters");
    case.remove("stacks");
    let mut times = [1; 100];
    times[61] = 100;
    times[62] = 200;
    case.insert("trials".into(), json!([times.as_slice()]));
    let report = single(&p).unwrap();
    let case = &report["cases"][0];
    assert_eq!(case["counters"], json!({}));
    assert_eq!(case["stacks"], json!([]));
    assert_eq!(case["stats"]["slowest_start"], 15);
    assert_eq!(case["stats"]["slowest_ns"], 358);
    assert_eq!(case["stats"]["p95_ns"], 1);
    assert_eq!(case["stats"]["p99_ns"], 100);
}

#[test]
fn paired_ratios_not_ratio_of_medians() {
    let mut base = paired(&[100, 200]);
    base["revision"] = json!("abc123");
    let report = compare(&paired(&[120, 160]), &base).unwrap();
    assert_eq!(report["base"], "abc123");
    let c = &report["cases"][0]["comparison"];
    assert_eq!(c["change_pct"], 0.0);
    assert_eq!(c["low_pct"], -20.0);
    assert_eq!(c["high_pct"], 20.0);
    assert_eq!(c["base_ns"], json!([150, 150]));
    assert_eq!(c["base_stats"]["mean_ns"], 150.0);
    assert_eq!(c["verdict"], "inconclusive");
}

#[test]
fn sign_interval_resists_outliers_but_requires_evidence_outside_noise() {
    for (n, time, outlier, verdict) in [
        (5, 90, 90, "inconclusive"),
        (6, 90, 90, "improved"),
        (6, 110, 110, "regressed"),
        (10, 102, 102, "inconclusive"),
        (8, 90, 5000, "inconclusive"),
        (9, 90, 5000, "improved"),
        (256, 110, 1, "regressed"),
    ] {
        let mut times = vec![time; n];
        times[0] = outlier;
        let report = compare(&paired(&times), &paired(&vec![100; n])).unwrap();
        let case = &report["cases"][0];
        assert_eq!(case["comparison"]["verdict"], verdict);
        assert_eq!(case["comparison"]["change_pct"], time as f64 - 100.0);
        assert_eq!(case["ns"][0], time);
    }
}

#[test]
fn reject_invalid_evidence() {
    let case = profile()["cases"][0].clone();
    for (key, value) in [
        ("schema", json!("v2")),
        ("project", json!("")),
        ("revision", json!("/tmp/probe")),
        ("toolchain", json!("\n")),
        ("pairing", json!("ab")),
        ("pair_id", json!("bad")),
        ("cases", json!([])),
        ("cases", json!([case, case])),
        ("path", json!("unexpected")),
    ] {
        let mut p = profile();
        p[key] = value;
        assert!(single(&p).is_err(), "{key}");
    }
    for (key, value) in [
        ("name", json!("../probe")),
        ("digest", json!("F".repeat(64))),
        ("content_id", json!("abc")),
        ("recording_checksum", json!("")),
        ("first", json!(0)),
        ("first", json!(MAX_SAFE)),
        ("trials", json!([])),
        ("trials", json!([[]])),
        ("trials", json!([[1, 2], [1]])),
        ("trials", json!([[0, 1]])),
        ("trials", json!([[-1, 1]])),
        ("trials", json!([[MAX_SAFE + 1, 1]])),
        ("trials", json!([[MAX_SAFE, 1]])),
        ("counters", json!({"x":[1]})),
        ("counters", json!({"x":[1,MAX_SAFE+1]})),
        ("counters", json!({"/x":[1,2]})),
        ("stacks", json!([{"frames":[],"count":1}])),
        ("stacks", json!([{"frames":["/tmp/x"],"count":1}])),
        ("stacks", json!([{"frames":["x"],"count":0}])),
        (
            "stacks",
            json!([{"frames":["x"],"count":MAX_SAFE},{"frames":["y"],"count":1}]),
        ),
    ] {
        let mut p = profile();
        p["cases"][0][key] = value;
        assert!(single(&p).is_err(), "{key}");
    }
    assert!(analyze(&vec![0; MAX_BYTES + 1], None).is_err());
    assert!(compare(&paired(&[MAX_SAFE, 1]), &paired(&[1, 1])).is_err());
}

#[test]
fn compare_never_infers_pairs_or_matches_partial_routes() {
    let base = paired(&[100, 100]);
    assert!(compare(&profile(), &profile()).is_err());
    let one = paired(&[100]);
    assert!(compare(&one, &one).is_err());
    for (pointer, value) in [
        ("/pairing", Value::Null),
        ("/pair_id", Value::Null),
        ("/pair_id", json!("e".repeat(64))),
        ("/toolchain", json!("rustc other")),
        ("/project", json!("other")),
        ("/cases/0/name", json!("other")),
        ("/cases/0/first", json!(1)),
        ("/cases/0/content_id", json!("e".repeat(64))),
        ("/cases/0/digest", json!("e".repeat(64))),
        ("/cases/0/recording_checksum", json!("e".repeat(64))),
        ("/cases/0/trials", json!([[1, 2], [1, 2], [1, 2]])),
    ] {
        let mut p = base.clone();
        *p.pointer_mut(pointer).unwrap() = value;
        assert!(compare(&p, &base).is_err(), "{pointer}");
        assert!(compare(&base, &p).is_err(), "{pointer}");
    }
    let mut p = base.clone();
    p["cases"][0]["trials"] = json!([[1], [1]]);
    p["cases"][0]["counters"] = json!({});
    assert!(compare(&p, &base).is_err());
}

#[test]
fn ambiguous_counter_keys_are_not_silently_overwritten() {
    let text = profile()
        .to_string()
        .replace("\"ppu.lines\":", "\"ppu.lines\":[5,6],\"ppu.lines\":");
    assert!(analyze(text.as_bytes(), None).is_err());
}
