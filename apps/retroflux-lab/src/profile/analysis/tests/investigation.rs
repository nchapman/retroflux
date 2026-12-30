use super::*;

#[test]
fn drilldowns_are_bounded_identifiers_not_commands() {
    let mut input = profile();
    let hint = json!({"counter":"ppu.lines","recipe":"rows"});
    for bad in [
        json!([{"counter":"ppu.lines"}]),
        json!([{"counter":"ppu.lines","recipe":"run --probe"}]),
        json!([{"counter":"ppu.lines","groups":["mode","mode"]}]),
        json!([{"counter":"ppu.lines","groups":["../private"]}]),
        json!([hint, hint]),
    ] {
        input["drilldowns"] = bad;
        assert!(single(&input).is_err());
    }
    input["drilldowns"] = json!([hint]);
    let report = single(&input).unwrap();
    assert_eq!(report["opportunities"]["drilldowns"][0]["recipe"], "rows");
    let mut second = profile();
    second["cases"][0]["name"] = json!("ntsc/second");
    assert!(opportunities(&[input.to_string().as_bytes(), second.to_string().as_bytes()]).is_err());
}

fn capture(name: &str) -> Value {
    let mut p = profile();
    let case = &mut p["cases"][0];
    case["name"] = json!(name);
    let up: Vec<_> = (1..=20).collect();
    let down: Vec<_> = (1..=20).rev().collect();
    case["trials"] = json!([up, up]);
    case["counters"] = json!({
        "dist.tile.height.one":up, "dist.tile.height.many":down,
        "dist.unused.zero":vec![0;20], "fixed":vec![MAX_SAFE;20]
    });
    p
}

#[test]
fn breakdown_distinguishes_volume_share_missing_and_zero() {
    let mut inputs = Vec::new();
    for (name, n, one, many) in [
        ("high-share", 8, 1, 0),
        ("high-volume", 2, 3, 27),
        ("idle", 3, 0, 0),
        ("missing", 5, 0, 5),
    ] {
        let mut item = capture(name);
        item["cases"][0]["trials"] = json!([vec![7; n]]);
        item["cases"][0]["counters"] = json!({"dist.tile.height.many":vec![many;n]});
        if name != "missing" {
            item["cases"][0]["counters"]["dist.tile.height.one"] = json!(vec![one; n]);
        }
        inputs.push(item);
    }
    let run = |inputs: &[Value]| {
        let bytes: Vec<_> = inputs
            .iter()
            .map(|p| serde_json::to_vec(p).unwrap())
            .collect();
        breakdown(
            &bytes.iter().map(Vec::as_slice).collect::<Vec<_>>(),
            "dist.tile.height.one",
        )
        .unwrap()
    };
    let out = run(&inputs);
    assert_eq!(out["missing"], json!(["missing"]));
    assert_eq!(out["different_bucket_sets"], false);
    let rows = &out["cases"];
    assert_eq!(rows[0]["name"], "high-volume");
    assert_eq!(rows[0]["share_pct"], 10.);
    assert_eq!(rows[0]["total"], "6");
    assert_eq!(rows[0]["first_peak_frame"], 12);
    assert_eq!(rows[1]["share_pct"], 100.);
    assert_eq!(rows[2]["active_frames"], 0);
    assert_eq!(rows[2]["share_pct"], Value::Null);
    inputs[0]["cases"][0]["counters"]["dist.tile.height.extra"] = json!(vec![0; 8]);
    assert_eq!(run(&inputs)["different_bucket_sets"], true);
}

#[test]
fn contrasts_use_equal_cohorts_and_distinguish_shared_trends_from_changes() {
    let input = capture("first").to_string();
    let output = explain(input.as_bytes(), None, None, None, Some("fixed")).unwrap();
    let i = &output["insights"];
    assert_eq!(i["cohort_frames"], 2);
    assert_eq!(i["slow_mean_ns"], 19.5);
    assert_eq!(i["typical_mean_ns"], 10.5);
    assert_eq!(i["tested_counters"], 2);
    let inverse = &i["associations"][0];
    assert_eq!(inverse["r"], -1.);
    assert_eq!(inverse["slow_mean"], 1.5);
    assert_eq!(inverse["typical_mean"], 10.5);
    assert_eq!(inverse["delta_r"], Value::Null); // Constant increments.
    assert_eq!(i["associations"][1]["r"], 1.);
    assert_eq!(i["focus"]["first_peak_frame"], 12);
    assert_eq!(i["focus"]["association"], Value::Null);
    assert_eq!(i["distributions"]["tile.height"]["total"], "420");
    assert_eq!(
        i["distributions"]["tile.height"]["buckets"]["one"]["pct"],
        50.
    );
    assert_eq!(
        i["distributions"]["unused"]["buckets"]["zero"]["pct"],
        Value::Null
    );
    assert_eq!(i["samples"], 5);
}

#[test]
fn window_is_absolute_recomputed_and_never_inherits_full_interval_samples() {
    let p = capture("first").to_string();
    let run = |first, frames| {
        explain(
            p.as_bytes(),
            Some("first"),
            first,
            frames,
            Some("dist.tile.height.one"),
        )
    };
    let out = run(Some(30), None).unwrap();
    assert_eq!(out["frames"], 2);
    assert_eq!(out["stats"]["slowest_start"], 30);
    assert_eq!(out["stats"]["mean_ns"], 19.5);
    assert_eq!(out["window_excludes_stacks"], true);
    assert_eq!(out["hotspots"], json!([]));
    assert_eq!(out["insights"]["focus"]["first_peak_frame"], 31);
    assert_eq!(
        out["insights"]["distributions"]["tile.height"]["buckets"]["one"]["count"],
        "39"
    );
    assert!(out["insights"]["warnings"].as_array().unwrap().len() >= 2);
    assert_eq!(
        run(Some(12), Some(20)).unwrap()["window_excludes_stacks"],
        false
    );
    for (start, count) in [(11, 2), (32, 1), (12, 0), (31, u64::MAX)] {
        assert!(run(Some(start), Some(count)).is_err());
    }
    assert!(explain(p.as_bytes(), Some("absent"), None, None, None).is_err());
    assert!(explain(p.as_bytes(), None, None, None, Some("missing")).is_err());
}

#[test]
fn no_variation_or_missing_instrumentation_is_not_negative_evidence() {
    let mut p = capture("first");
    p["cases"][0]["trials"] = json!([vec![7; 20]]);
    p["cases"][0]["stacks"] = json!([]);
    p["cases"][0]["counters"] = json!({});
    let report = single(&p).unwrap();
    let i = &report["cases"][0]["insights"];
    assert_eq!(i["associations"], json!([]));
    assert_eq!(i["cohort_frames"], 0);
    assert_eq!(i["warnings"].as_array().unwrap().len(), 4);
    assert_eq!(report["opportunities"]["instrumented_games"], 0);
    assert_eq!(report["opportunities"]["sampled_games"], 0);
    assert_eq!(report["opportunities"]["exposure"]["subsystems"], json!([]));
    let mut p = capture("second");
    p["cases"][0]["counters"] = json!({"calls":vec![3;20]});
    let report = single(&p).unwrap();
    assert!(
        report["cases"][0]["insights"]["warnings"]
            .to_string()
            .contains("constant")
    );
}

#[test]
fn sampled_subsystems_charge_only_leaves_and_show_where_to_investigate() {
    let route = |name, ns, stacks| {
        let mut p = capture(name);
        p["cases"][0]["trials"] = json!([vec![ns; 20]]);
        p["cases"][0]["stacks"] = stacks;
        p.to_string()
    };
    let mix = "<native_retroflux_snes::apu::dsp::Dsp>::mix";
    let a = route(
        "a",
        30,
        json!([
            {"frames":["cpu::run",mix,mix],"count":3},
            {"frames":[mix,"[unknown]"],"count":1},
            {"frames":["native_retroflux_snes::apu::step"],"count":2},
            {"frames":["native_retroflux_snes::cpu::run::<native_retroflux_snes::apu::Bus>"],"count":2}
        ]),
    );
    let b = route("b", 10, json!([{"frames":["ppu::draw"],"count":1000}]));
    let missing = route("missing", 1000, json!([]));
    let inputs = [a.as_bytes(), b.as_bytes(), missing.as_bytes()];
    let result = opportunities(&inputs).unwrap();
    let rows = &result["opportunities"]["exposure"]["subsystems"];
    assert_eq!(rows[0]["name"], "Audio");
    assert_eq!(rows[0]["share_pct"], 46.875);
    assert_eq!(rows[0]["mean_pct"], 31.25);
    assert_eq!(rows[0]["routes"].as_array().unwrap().len(), 1);
    let lead = &rows[0]["routes"][0];
    assert_eq!(lead["game"], "a");
    assert_eq!(lead["samples"], 5);
    assert_eq!(lead["total_samples"], 8);
    assert_eq!(lead["estimated_ns_per_frame"], 18.75);
    assert_eq!(lead["leaves"][0], json!({"symbol":mix,"samples":3}));
    assert_eq!(rows[1]["name"], "Video");
    assert_eq!(rows[1]["share_pct"], 25.);
    assert_eq!(rows[2]["name"], "CPU");
    assert_eq!(rows[2]["share_pct"], 18.75);
    assert_eq!(rows[3]["name"], "Other");
    assert_eq!(rows[3]["share_pct"], 9.375);
}

#[test]
fn report_separates_suite_and_selected_game_sample_scopes() {
    let page = render_bundle(
        &[capture("a").to_string().as_bytes()],
        None,
        None,
        "report.json",
    )
    .unwrap()
    .html;
    assert_eq!(page.matches(r#"id="sampleScope""#).count(), 1);
    assert!(page.contains(r#"id="suiteSampleScope""#));
}

#[test]
fn repeated_patterns_use_games_not_frame_or_sample_volume() {
    let a = capture("a").to_string();
    let mut b = capture("b");
    b["cases"][0]["stacks"] = json!([{"frames":["render"],"count":1000}]);
    let b = b.to_string();
    let mut c = capture("c");
    c["cases"][0]["counters"] = json!({});
    c["cases"][0]["stacks"] = json!([]);
    let c = c.to_string();
    let inputs = [a.as_bytes(), b.as_bytes(), c.as_bytes()];
    let result = opportunities(&inputs).unwrap();
    let suite = &result["opportunities"];
    assert_eq!(suite["games"], 3);
    assert_eq!(suite["sampled_games"], 2);
    assert_eq!(suite["signals"][0]["observed_games"], 2);
    assert_eq!(suite["signals"][0]["negative_games"], 2);
    assert_eq!(suite["signals"][1]["positive_games"], 2);
    assert_eq!(suite["common_buckets"][0]["measured_games"], 2);
    assert_eq!(suite["hotspots"][0]["mean_self_pct"], 50.);
    assert_eq!(suite["hotspots"][1]["mean_self_pct"], 50.);
    let report = render_bundle(&inputs, None, None, "report.json")
        .unwrap()
        .json;
    assert_eq!(
        serde_json::from_str::<Value>(&report).unwrap()["opportunities"],
        *suite
    );
    assert!(render_bundle(&inputs, Some(&[]), None, "report.json").is_err());
}

#[test]
fn combined_capture_rejects_duplicate_or_unrelated_measurements() {
    let a = capture("first").to_string();
    assert!(opportunities(&[]).is_err());
    assert!(opportunities(&[a.as_bytes(), a.as_bytes()]).is_err());
    for (field, value) in [
        ("project", "other"),
        ("toolchain", "different"),
        ("revision", "later"),
        ("pairing", "ab-ba"),
    ] {
        let mut p = capture("second");
        p[field] = json!(value);
        assert!(opportunities(&[a.as_bytes(), p.to_string().as_bytes()]).is_err());
    }
}

#[test]
fn large_counts_keep_small_changes_and_exact_distribution_totals() {
    let mut p = capture("first");
    let ticks: Vec<u64> = (0..2100).map(|i| 1 + i % 5).collect();
    let counts: Vec<_> = ticks.iter().map(|t| MAX_SAFE - t).collect();
    p["cases"][0]["trials"] = json!([ticks]);
    p["cases"][0]["counters"] = json!({"dist.group.hot":counts});
    let report = single(&p).unwrap();
    let i = &report["cases"][0]["insights"];
    assert_eq!(i["associations"][0]["delta_r"], -1.);
    assert_eq!(i["associations"][0]["r"], -1.);
    assert_eq!(
        i["distributions"]["group"]["total"],
        (u128::from(MAX_SAFE - 3) * 2100).to_string()
    );
}
