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
    let run = |other: &Value| render_windows(&bytes, other.to_string().as_bytes(), "report.json");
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
    assert!(lead["action"].as_str().unwrap().contains("No events"));
}
