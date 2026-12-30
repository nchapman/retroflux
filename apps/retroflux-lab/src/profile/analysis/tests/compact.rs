use super::*;

fn compact(mut p: Value) -> Value {
    p["schema"] = json!("retroflux.profile.v2");
    p["cases"][0]["counters"]["ppu.lines"] = json!({"runs":[1,0,1,262]});
    p
}

#[test]
fn mixed_encodings_preserve_reports_and_investigations() {
    let mut p = profile();
    p["cases"][0]["counters"]["fixed"] = json!([MAX_SAFE, MAX_SAFE]);
    p["cases"][0]["counters"]["dense"] = json!([7, 0]);
    let mut v2 = compact(p.clone());
    v2["cases"][0]["counters"]["fixed"] = json!({"runs":[2,MAX_SAFE]});
    let dense = serde_json::to_vec(&p).unwrap();
    let encoded = serde_json::to_vec(&v2).unwrap();
    assert_eq!(
        render_bundle(&[&encoded], None, None, "report.json").unwrap(),
        render_bundle(&[&dense], None, None, "report.json").unwrap()
    );
    let window = |input: &[u8]| explain(input, None, Some(13), Some(1), Some("ppu.lines")).unwrap();
    assert_eq!(window(&dense), window(&encoded));
    let mut other = profile();
    other["cases"][0]["name"] = json!("other");
    let other = serde_json::to_vec(&other).unwrap();
    assert_eq!(
        render_bundle(&[&other, &encoded], None, None, "report.json").unwrap(),
        render_bundle(&[&other, &dense], None, None, "report.json").unwrap()
    );
    assert_eq!(
        opportunities(&[&encoded, &other]).unwrap(),
        opportunities(&[&dense, &other]).unwrap()
    );
}

#[test]
fn pairing_is_independent_of_encoding() {
    let p = paired(&[10, 20]);
    let v2 = compact(p.clone());
    let expected = compare(&p, &p).unwrap();
    assert_eq!(compare(&p, &v2).unwrap(), expected);
    assert_eq!(compare(&v2, &p).unwrap(), expected);
}

#[test]
fn reject_invalid_run_objects_and_v1_runs() {
    let mut p = compact(profile());
    p["schema"] = json!("retroflux.profile.v1");
    assert!(single(&p).is_err());
    p["schema"] = json!("retroflux.profile.v2");
    for invalid in [
        "{}",
        r#"{"runs":[2,1],"extra":0}"#,
        r#"{"runs":[2,1],"runs":[2,1]}"#,
        r#"{"runs":[2,1]},"ppu.lines":[1,2]"#,
    ] {
        let input = p.to_string().replace(r#"{"runs":[1,0,1,262]}"#, invalid);
        assert!(analyze(input.as_bytes(), None).is_err(), "{invalid}");
    }
    for runs in [
        json!([]),
        json!([2]),
        json!([2, 1, 1]),
        json!([0, 1, 2, 1]),
        json!([1, 0]),
        json!([3, 0]),
        json!([2, -1]),
        json!([2, 1.5]),
        json!([2, MAX_SAFE + 1]),
        json!([1, 0, u64::MAX, 1]),
    ] {
        p["cases"][0]["counters"]["ppu.lines"]["runs"] = runs.clone();
        assert!(single(&p).is_err(), "{runs}");
    }
}

#[test]
fn cell_budget_counts_dense_and_compact_across_cases_and_inputs() {
    // 512 * 32768 exactly fills the budget without needing to expand it.
    let mut large = compact(profile());
    large["cases"][0]["trials"] = json!([vec![1; 32768]]);
    large["cases"][0]["counters"] = json!({});
    for i in 0..512 {
        large["cases"][0]["counters"][format!("counter{i}")] = json!({"runs":[32768,0]});
    }
    let mut small = profile();
    small["cases"][0]["name"] = json!("other");
    let dense = serde_json::to_vec(&small).unwrap();
    let full = serde_json::to_vec(&large).unwrap();
    let mut cells = MAX_BYTES / 2;
    decode(&full, &mut cells).unwrap();
    assert_eq!(cells, 0);
    let err = render_bundle(&[&full, &dense], None, None, "report.json").unwrap_err();
    assert!(err.contains("counter cells"), "{err}");
    large["cases"]
        .as_array_mut()
        .unwrap()
        .push(small["cases"][0].clone());
    assert!(single(&large).unwrap_err().contains("counter cells"));
}
