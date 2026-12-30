use super::*;

#[test]
fn sampled_leads_link_to_symbols_not_counter_overlays() {
    let mut input = profile();
    let case = &mut input["cases"][0];
    case["stacks"] = json!([
        {"frames":["run","mix","mix"],"count":65},
        {"frames":["test","mix"],"count":35}
    ]);
    let mut other = case.clone();
    other["name"] = json!("other");
    other["trials"] = json!([[1, 1]]);
    input["cases"].as_array_mut().unwrap().push(other);
    let report = single(&input).unwrap();
    let lead = &report["worklist"][0];
    assert_eq!(lead["kind"], "samples");
    assert_eq!(lead["caller"], "run");
    assert_eq!(lead["symbol"], "mix");
    assert_eq!(lead["other_game"], "other");
    // The HTML inspector dispatches on the presence of a counter key.
    assert!(lead.get("counter").is_none());
}

#[test]
fn paired_verdict_takes_priority_but_a_noisy_change_does_not() {
    for (n, expected) in [(6, "regression"), (5, "samples")] {
        let mut input = paired(&vec![110; n]);
        input["cases"][0]["stacks"][0]["count"] = json!(100);
        let data = compare(&input, &paired(&vec![100; n])).unwrap();
        assert_eq!(data["worklist"][0]["kind"], expected);
    }
}

#[test]
fn contrast_uses_disjoint_windows_and_notes_other_work_that_changed() {
    let mut input = profile();
    let case = &mut input["cases"][0];
    let work: Vec<_> = (0..120).map(|i| if i % 2 == 0 { 10 } else { 20 }).collect();
    let times: Vec<_> = work
        .iter()
        .enumerate()
        .map(|(i, n)| n + if i < 60 { 0 } else { 10 })
        .collect();
    case["trials"] = json!([times]);
    case["counters"] = json!({"a":work,"b":times});
    let mut second = case.clone();
    second["name"] = json!("second");
    second["counters"] = json!({"a":work});
    input["cases"].as_array_mut().unwrap().insert(0, second);
    let data = single(&input).unwrap();
    let lead = &data["worklist"][0];
    assert_eq!(lead["counter"], "a");
    assert_eq!(lead["windows"][0]["first"], 72);
    assert_eq!(lead["windows"][1]["last"], 71);
    assert_eq!(lead["windows"][1]["events"], "900");
    assert!(
        lead["evidence"]
            .as_str()
            .unwrap()
            .contains("b: 1500 vs 900")
    );
}

#[test]
fn window_contrast_needs_independent_intervals_of_one_sampled_route() {
    let mut input = profile();
    input["cases"][0]["stacks"][0]["count"] = json!(100);
    let bytes = serde_json::to_vec(&input).unwrap();
    let run = |other: &Value| {
        render_repeats(
            &[(&bytes, other.to_string().as_bytes())],
            None,
            None,
            "report.json",
        )
    };
    let mut control = input.clone();
    control["cases"][0]["first"] = json!(13);
    assert!(run(&control).is_err());
    control["cases"][0]["first"] = json!(14);
    control["cases"][0]["digest"] = json!("d".repeat(64));
    let files = run(&control).unwrap();
    assert!(files.markdown.contains("Check the window selection"));
    for (path, value) in [
        ("/revision", json!("different")),
        ("/cases/0/recording_checksum", json!("d".repeat(64))),
        ("/cases/0/stacks/0/count", json!(99)),
    ] {
        let mut invalid = control.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        assert!(run(&invalid).is_err(), "{path}");
    }
}

#[test]
fn separate_volume_from_leaf_cost_and_identify_a_shift_in_callers() {
    let mut input = profile();
    let case = &mut input["cases"][0];
    case["trials"] = json!([[2000, 2000]]);
    case["counters"] = json!({"dots":[20,20],"zero":[0,0],"target_only":[1,1]});
    case["stacks"] = json!([
        {"frames":["new","draw","draw"],"count":40},
        {"frames":["old","draw"],"count":20},
        {"frames":["run"],"count":40}
    ]);
    let mut control = input.clone();
    let c = &mut control["cases"][0];
    c["first"] = json!(1);
    c["trials"] = json!([[1000, 1000, 1000]]);
    c["counters"] = json!({"dots":[5,10,15],"zero":[0,0,0]});
    c["stacks"] = json!([
        {"frames":["old","draw"],"count":120},
        {"frames":["run"],"count":80}
    ]);
    let a = serde_json::to_vec(&input).unwrap();
    let b = serde_json::to_vec(&control).unwrap();
    let render = |counter| render_repeats(&[(&a, &b)], Some(counter), None, "report.json");
    assert!(render("unknown").is_err());
    let files = render("dots").unwrap();
    let report: Value = serde_json::from_str(&files.json).unwrap();
    let diff = &report["window_contrast"];
    assert_eq!(report["worklist"][0]["symbol"], "draw");
    let paths = &diff["caller_changes"][0];
    assert_eq!(paths[0]["name"], "new");
    assert_eq!(paths[0]["hits"], json!([40, 0]));
    assert_eq!(paths[0]["delta_ns"], 800.);
    assert_eq!(paths[1]["delta_ns"], -200.);
    let rates = &diff["counters"]["dots"]["per_event"];
    assert_eq!(rates[0]["target_ns"], 60.);
    assert_eq!(rates[0]["control_ns"], 60.);
    assert_eq!(rates[0]["ratio"], 1.);
    assert!(!files.markdown.contains("× per event"));
    assert!(files.markdown.contains("2.00× volume"));
    let focused = |n| render_repeats(&[(&a, &b)], Some("dots"), Some(n), "report.json");
    for n in [0, 3] {
        assert!(focused(n).is_err());
    }
    let selected = focused(1).unwrap();
    assert!(
        selected
            .markdown
            .contains("2.00× self time · 1.00× per event")
    );
    assert_eq!(selected.markdown.matches("× per event").count(), 1);
    assert!(
        focused(2)
            .unwrap()
            .markdown
            .split("### 2.")
            .next()
            .is_some_and(|part| !part.contains("× per event"))
    );
    assert!(files.markdown.contains("Via `new`"));
    for key in ["zero", "target_only"] {
        assert_eq!(diff["counters"][key]["per_event"], json!([null, null]));
    }
}

#[test]
fn explain_an_inactive_lead_with_local_work_not_the_full_route_trend() {
    let mut input = profile();
    let case = &mut input["cases"][0];
    let draws: Vec<_> = (0..1200).map(|i| if i < 60 { 0 } else { i % 10 }).collect();
    let reads: Vec<_> = (0..1200)
        .map(|i| if i < 60 { 1 + i % 4 } else { 0 })
        .collect();
    let times: Vec<_> = (0..1200)
        .map(|i| if i < 60 { 7 + reads[i] } else { 1 + draws[i] })
        .collect();
    case["trials"] = json!([times]);
    case["counters"] = json!({"dist.gpu.primitive.triangles":draws, "media.hunks_decoded":reads,"other":reads,
        "media.sectors_read":vec![4;1200],"gpu.texture_samples":vec![0;1200],"gpu.texture_misses":vec![0;1200]});
    let data = single(&input).unwrap();
    let slow = &data["worklist"][0]["windows"][0];
    assert_eq!(slow["alternatives"][0]["counter"], "media.hunks_decoded");
    assert_eq!(slow["alternatives"][0]["delta_r"], 1.);
    assert_eq!(slow["alternatives"][0]["same_counts"], json!(["other"]));
    assert_eq!(slow["alternatives"].as_array().unwrap().len(), 1);
    assert_eq!(slow["workload"]["markers"][0]["group"], "Media");
    let ratios = &slow["workload"]["ratios"];
    assert_eq!(ratios[0]["value"], 0.625);
    assert_eq!(ratios[1]["value"], Value::Null);
    assert_eq!(ratios.as_array().unwrap().len(), 2);
    let bytes = serde_json::to_vec(&input).unwrap();
    let out = explain(&bytes, None, Some(12), Some(60), None).unwrap();
    assert_eq!(out["workload"], slow["workload"]);
    let files = render_bundle(&[&bytes], None, None, "a.json").unwrap();
    assert!(files.markdown.contains("media.hunks_decoded: r +1.00"));
    assert!(files.markdown.contains("150 / 240"));
}

#[test]
fn workload_uses_totals_and_filters_isolated_spikes_and_unknown_units() {
    let mut input = profile();
    let case = &mut input["cases"][0];
    case["trials"] = json!([vec![100; 240]]);
    let burst = |n| [vec![1; n], vec![0; 240 - n]].concat();
    case["counters"] = json!({
        "cpu.instructions": burst(120), "cpu.cache_misses": burst(60),
        "gpu.raster_pixels":burst(4),"media.hunks_decoded":burst(5),
        "media.unknown":burst(10),"gpu.texture_misses":burst(10)
    });
    let data = single(&input).unwrap();
    let work = &data["experiments"]["cpu.instructions"]["windows"][0]["workload"];
    assert_eq!(work["markers"].as_array().unwrap().len(), 2);
    assert_eq!(work["markers"][0]["group"], "Media");
    assert_eq!(work["markers"][1]["group"], "CPU");
    assert_eq!(work["markers"][1]["factor"], 2.);
    assert_eq!(work["ratios"].as_array().unwrap().len(), 1);
    assert_eq!(work["ratios"][0]["value"], 0.5);
}

#[test]
fn route_ratios_keep_exact_large_totals_and_weight_the_denominator() {
    let mut input = profile();
    input["cases"][0]["counters"] =
        json!({"dma.bytes":[MAX_SAFE,MAX_SAFE-1],"dma.transfers":[1,3]});
    let data = single(&input).unwrap();
    let r = &data["cases"][0]["workload"]["ratios"][0];
    assert_eq!(r["total"], (2 * MAX_SAFE - 1).to_string());
    assert_eq!(r["value"], (2 * MAX_SAFE - 1) as f64 / 4.);
}

#[test]
fn an_inactive_slow_window_is_not_matched_to_another_zero() {
    let mut input = profile();
    let case = &mut input["cases"][0];
    let counts: Vec<_> = (0..600).map(|i| if i < 60 { 0 } else { i % 10 }).collect();
    let times: Vec<_> = counts
        .iter()
        .enumerate()
        .map(|(i, n)| if i < 60 { 9 } else { n + 1 })
        .collect();
    case["trials"] = json!([times]);
    case["counters"] = json!({"events":counts});
    let data = single(&input).unwrap();
    let lead = &data["worklist"][0];
    assert_eq!(lead["windows"][0]["events"], "0");
    assert_eq!(lead["windows"][1]["events"], "270");
    assert!(lead["windows"][0].get("alternatives").is_none());
    assert!(lead["action"].as_str().unwrap().contains("No events"));
}
