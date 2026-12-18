use super::*;

#[test]
fn public_checks_only_committed_inputs_and_labels_the_scope() {
    let dir = project();
    let root = &dir.0;
    fs::remove_dir_all(root.join("private")).unwrap();
    fs::remove_file(root.join("local.toml")).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    let text = check(cmd.current_dir(root).args(["doctor", "--public"]), 0);
    assert!(text.contains("public") && text.contains("not checked"));
    // Even an explicit --local must not be read.
    let public = report(root, &["doctor", "--public"], 0);
    assert_eq!(public["scope"], "public");
    assert_eq!(public["suites"].as_array().unwrap().len(), 3);
    assert_eq!(public["problems"], json!([]));

    let config = root.join("retroflux.toml");
    let text = fs::read_to_string(&config).unwrap();
    fs::write(config, text.replace("version=1", "version=2")).unwrap();
    check(lab(root).args(["doctor", "--public"]), 2);
}

#[test]
fn doctor_limits_private_checks_only_when_selected() {
    let dir = project();
    let root = &dir.0;
    fs::remove_dir_all(root.join("private/two")).unwrap();
    for selector in [["--group", "acceptance"], ["--suite", "one"]] {
        let result = report(root, &["doctor", selector[0], selector[1]], 0);
        assert_eq!(result["suites"].as_array().unwrap().len(), 1);
        assert_eq!(result["suites"][0]["name"], "one");
    }
    report(root, &["doctor"], 2);
    report(root, &["doctor", "--suite", "two"], 2);
    check(lab(root).args(["doctor", "--suite", "missing"]), 2);
    fs::remove_file(root.join("private/one/pulse.rfr")).unwrap();
    report(root, &["doctor", "--group", "acceptance"], 2);
}

#[test]
fn public_checks_plan_digest_pin_structure_and_required_names() {
    let dir = project();
    let root = &dir.0;
    let args = ["doctor", "--public", "--suite", "one"];
    let manifest = root.join("one.sha256");
    let pins = fs::read_to_string(&manifest).unwrap();
    let (plan_pin, lock) = pins.split_once('\n').unwrap();
    let digest = "0".repeat(64);
    for bad in [
        plan_pin.to_owned(),
        lock.to_owned(),
        format!("{pins}{lock}"),
        format!("{pins}bad  extra"),
        format!("{pins}{digest}  ../escape"),
        format!("{pins}{digest}  /absolute"),
        format!("{digest}  routes/plan.json\n{lock}"),
    ] {
        fs::write(&manifest, bad).unwrap();
        let result = report(root, &args, 2);
        assert_eq!(result["scope"], "public");
        assert!(result["suites"][0]["pin_error"].is_string());
    }
    fs::write(root.join("private/one/lock.json"), "wrong digest").unwrap();
    fs::write(&manifest, format!("{pins}{digest}  absent")).unwrap();
    report(root, &args, 0);
    pin(
        root,
        "live.sha256",
        &["routes/plan.json", "private/two/pulse.rfr"],
    );
    let live = report(root, &["doctor", "--public", "--suite", "clock"], 2);
    assert!(live["problems"].to_string().contains("reverse.rfr"));
}

#[test]
fn public_validates_plans_and_never_follows_plan_symlinks() {
    let dir = project();
    let root = &dir.0;
    let args = ["doctor", "--public", "--group", "acceptance"];
    let path = root.join("routes/plan.json");
    for (field, value) in [("goal", ""), ("content", "../rom"), ("recording", "/file")] {
        let mut invalid = plan();
        invalid["cases"][0][field] = json!(value);
        fs::write(&path, invalid.to_string()).unwrap();
        pin(
            root,
            "one.sha256",
            &["routes/plan.json", "private/one/lock.json"],
        );
        report(root, &args, 2);
    }
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(root.join("absent"), path).unwrap();
    fs::remove_file(root.join("one.sha256")).unwrap();
    let result = report(root, &args, 2);
    assert!(result["problems"].to_string().contains("symlink"));
}
