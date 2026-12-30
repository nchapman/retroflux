use super::*;

fn capture(first: u64, time: u64, draw: u64, mix: u64) -> Value {
    let mut p = profile();
    let c = &mut p["cases"][0];
    c["first"] = json!(first);
    c["trials"] = json!([[time, time]]);
    c["counters"] = json!({"dots":if first==1 {[10,10]} else {[20,20]}});
    c["stacks"] = json!([{"frames":["draw"],"count":draw},{"frames":["mix"],"count":mix}]);
    p
}

fn study(a: Value, b: Value) -> Result<ReportFiles, String> {
    let target = capture(12, 2000, 60, 40).to_string();
    let control = capture(1, 1000, 50, 50).to_string();
    render_repeats(
        &[
            (target.as_bytes(), control.as_bytes()),
            (a.to_string().as_bytes(), b.to_string().as_bytes()),
        ],
        Some("dots"),
        Some(1),
        "report.json",
    )
}

#[test]
fn follow_symbol_not_rank_and_report_reversals_without_pooling_samples() {
    let files = study(capture(12, 2000, 300, 700), capture(1, 1000, 40, 60)).unwrap();
    let report: Value = serde_json::from_str(&files.json).unwrap();
    assert_eq!(report["opportunities"]["games"], 1);
    assert_eq!(report["cases"][0]["stacks"][0]["count"], 60);
    let study = &report["window_contrast"]["repeatability"];
    assert_eq!(study["runs"][1]["top"], "mix");
    assert_eq!(study["runs"][1]["samples"], json!([1000, 100]));
    let draw = &study["leads"][0];
    assert_eq!(draw["symbol"], "draw");
    assert_eq!(draw["observations"][0]["event_ratio"], 1.2);
    let repeat = &draw["observations"][1];
    assert_eq!(repeat["rank"], 2);
    assert_eq!(repeat["delta_ns"], 200.);
    assert_eq!(repeat["event_ratio"], 0.75);
    assert!(study["leads"][1].get("event_summary").is_none());
    assert!(files.markdown.contains("direction reversed"));
    assert!(files.markdown.contains("Ranked first 1/2"));
}

#[test]
fn weak_or_missing_leaf_does_not_supply_a_rate() {
    let mut a = capture(12, 900, 9, 91);
    let mut b = capture(1, 1000, 20, 80);
    for missing in [false, true] {
        if missing {
            for p in [&mut a, &mut b] {
                p["cases"][0]["stacks"] = json!([{"frames":["mix"],"count":100}]);
            }
        }
        let files = study(a.clone(), b.clone()).unwrap();
        let report: Value = serde_json::from_str(&files.json).unwrap();
        let draw = &report["window_contrast"]["repeatability"]["leads"][0]["observations"][1];
        assert!(draw["rank"].is_null() && draw.get("event_ratio").is_none());
        assert_eq!(draw["delta_ns"].is_null(), missing);
        assert!(files.markdown.contains("Target slower in 1/2"));
        assert!(files.markdown.contains("insufficient repeats"));
    }
}

#[test]
fn require_independent_captures_of_identical_work_on_each_side() {
    let a = capture(12, 2020, 60, 40);
    let b = capture(1, 990, 50, 50);
    for (path, value) in [
        ("/cases/0/first", json!(13)),
        ("/revision", json!("other")),
        ("/cases/0/digest", json!("f".repeat(64))),
        ("/cases/0/counters/dots", json!([19, 21])),
        ("/cases/0/stacks/0/count", json!(1)),
    ] {
        let mut changed = a.clone();
        *changed.pointer_mut(path).unwrap() = value;
        assert!(study(changed, b.clone()).is_err(), "{path}");
    }
    assert!(
        study(a.clone(), capture(1, 1000, 50, 50))
            .err()
            .unwrap()
            .contains("duplicate")
    );
    assert!(study(b, a).is_err());
    assert!(render_repeats(&[], None, None, "out.json").is_err());
    assert!(render_repeats(&[(&[][..], &[][..]); 9], None, None, "out.json").is_err());
}
