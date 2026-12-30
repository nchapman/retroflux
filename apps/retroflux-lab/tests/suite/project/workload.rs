use super::super::{diagnostic, suite};
use super::*;
use std::io::Write;

fn export(dir: &Path, args: &[&str], code: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"))
        .current_dir(dir)
        .args(["suite", "workload", "--json"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    if code != 0 {
        assert!(out.stdout.is_empty(), "partial workload: {out:?}");
        assert!(!out.stderr.is_empty());
        return Value::Null;
    }
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn selects_frozen_inputs_without_a_local_file_or_cores() {
    let dir = project();
    let root = &dir.0;
    fs::remove_file(root.join("local.toml")).unwrap();
    let result = export(root, &["--case", "pulse"], 0);
    assert_eq!(result["schema"], "retroflux.workload.v1");
    let cases = result["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 1);
    assert_eq!(cases[0]["suite"], "one");
    assert_eq!(cases[0]["id"], "pulse");
    assert!(cases[0]["content"].is_null());
    assert_eq!(cases[0]["frames"], 9);
    assert_eq!(cases[0]["encoding"], "zstd");
    assert_eq!(
        export(root, &["--group", "compatibility", "--fast"], 0)["cases"][0]["suite"],
        "two"
    );
    export(root, &["--v2", "--reject-shutdown", "--case", "pulse"], 0);
    export(root, &["--suite", "clock"], 2);
    export(root, &["--all"], 2);
    export(root, &["--v2", "--all"], 2);
    export(root, &["--suite", "one", "--case", "unknown"], 2);
    let config = root.join("retroflux.toml");
    let text = fs::read_to_string(&config).unwrap();
    fs::write(config, text.split("[suites.clock]").next().unwrap()).unwrap();
    let mixed = export(root, &["--all"], 0);
    assert_eq!(mixed["cases"].as_array().unwrap().len(), 4);
    assert_eq!(mixed["cases"][2]["suite"], "two");
    fs::remove_file(root.join("private/two/reverse.rfr")).unwrap();
    export(root, &["--all"], 2);
    export(root, &["--v2", "--all"], 2);
    export(root, &["--suite", "two", "--fast"], 0);
}

#[test]
fn rejects_swapped_recordings_and_stale_public_or_private_pins() {
    let dir = project();
    let root = &dir.0;
    let workspace = root.join("private/one");
    fs::copy(workspace.join("pulse.rfr"), workspace.join("reverse.rfr")).unwrap();
    export(root, &[], 2);
    for file in ["routes/plan.json", "private/one/lock.json"] {
        let path = root.join(file);
        let original = fs::read(&path).unwrap();
        fs::write(&path, [original.as_slice(), b"\n"].concat()).unwrap();
        export(root, &["--case", "pulse"], 2);
        fs::write(path, original).unwrap();
    }
}

fn archive(path: &Path, extra: bool) {
    if path.extension().unwrap() == "zst" {
        assert!(!extra, "a .zst holds one file");
        let data = b"test\0data";
        let mut encoder = zstd::Encoder::new(fs::File::create(path).unwrap(), 3).unwrap();
        encoder
            .set_pledged_src_size(Some(data.len() as u64))
            .unwrap();
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap();
        return;
    }
    if path.extension().unwrap().eq_ignore_ascii_case("7z") {
        use base64::{Engine, engine::general_purpose::STANDARD};
        // bsdtar --format=7zip fixtures with the same files as the ZIP below.
        let encoded = if extra {
            concat!(
                "N3q8ryccAAMOJTQCjQAAAAAAAAAhAAAAAAAAAE6J1WEAOhlKzhuqE251vSU6GsOigKrz//9cTAAA",
                "AACBMweuD8+SbmAP6+qeAQ1iA43TTEI/DnGuKISRA6rGYoeyBkXU953wA/RhrR/Js+cBHmq7sFz9",
                "KwrspAMUBXiPTeAs8/G2XkcGgbVEP1gUDcvQvRTtgaVdCUlofhgzaaI9sHdcAUA+Jj1RIqT7//44",
                "kAAXBhkBCXQABwsBAAEjAwEBBV0AAIAADICMCgHfam/PAAA=",
            )
        } else {
            concat!(
                "N3q8ryccAAPWQwaKFAAAAAAAAABmAAAAAAAAAL8cLn4AOhlKzhuqE251veNg4f//Y/gAAAEEBgAB",
                "CRQABwsBAAEjAwEBBV0AAIAADAkACAoBtoHJEgAABQERKQBnAGEAbQBlAHMALwBnAGEAbQBlACAA",
                "bwBuAGUALgBkAGkAYQBnAAAAFAoBAACAPtXesZ0BFQYBACCApIEAAA==",
            )
        };
        fs::write(path, STANDARD.decode(encoded).unwrap()).unwrap();
        return;
    }
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("games/game one.diag", options).unwrap();
    zip.write_all(b"test\0data").unwrap();
    if extra {
        zip.start_file("note.txt", options).unwrap();
        zip.write_all(b"notes").unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn verifies_content_and_legacy_inputs_with_spaces_and_archive_members() {
    for (filename, kind) in [
        ("game one.diag", "bytes"),
        ("game one.CHD", "chd"),
        ("game one.zip", "member"),
        ("game one.7Z", "member"),
        ("game one.diag.zst", "member"),
    ] {
        let mut data = plan();
        data["cases"].as_array_mut().unwrap().truncate(1);
        data["cases"][0]["content"] = json!(filename);
        data["cases"][0]["recording"] = json!("route one.rfm");
        let dir = setup(&data);
        let root = &dir.0;
        let input = root.join("routes").join(filename);
        if kind == "member" {
            archive(&input, false)
        } else {
            fs::write(&input, b"test\0data").unwrap()
        }
        let scenario = if kind == "chd" {
            "save-path"
        } else {
            "save-normal"
        };
        for action in ["generate", "inspect", "freeze"] {
            let output = check(
                suite(root, action, diagnostic())
                    .env("RETROFLUX_SCENARIO", scenario)
                    .arg("--json"),
                0,
            );
            if action == "inspect" {
                fs::write(root.join("routes/review.json"), output).unwrap();
            }
        }
        fs::create_dir(root.join("private")).unwrap();
        let workspace = root.join("private/test dir");
        fs::rename(root.join("routes"), &workspace).unwrap();
        fs::copy(workspace.join("plan.json"), root.join("plan.json")).unwrap();
        pin(
            root,
            "pins.sha256",
            &["plan.json", "private/test dir/lock.json"],
        );
        configure(
            root,
            r#"candidate_options=["display=wide screen"]
[suites.native]
mode="test"
group="acceptance"
workspace="test dir"
plan="plan.json"
pins="pins.sha256"
"#,
        );
        let result = export(root, &[], 0);
        let case = &result["cases"][0];
        assert_eq!(case["encoding"], "raw");
        assert_eq!(case["mode"], "test");
        assert_eq!(case["candidate_options"][0], "display=wide screen");
        assert_eq!(
            case["recording"],
            json!(workspace.canonicalize().unwrap().join("route one.rfm"))
        );
        let lock: Value =
            serde_json::from_slice(&fs::read(workspace.join("lock.json")).unwrap()).unwrap();
        assert_eq!(case["content_id"], lock["expected"]["pulse"]["content"]);
        assert_eq!(
            case["recording_checksum"],
            lock["expected"]["pulse"]["recording_checksum"]
        );
        let native = export(root, &["--v2"], 0);
        let mut expected = case.clone();
        expected["native"] = json!({"kind":kind,"single_pad":false,"firmware":[]});
        assert_eq!(native["cases"][0], expected);
        let input = workspace.join(filename);
        if filename.ends_with("zst") {
            assert_eq!(case["zip_member"], "game one.diag");
            export(root, &["--zip-extension", "diag"], 0);
            export(root, &["--zip-extension", "other"], 2);
        } else if kind == "member" {
            assert_eq!(case["zip_member"], "games/game one.diag");
            archive(&input, true);
            export(root, &[], 2);
            export(root, &["--zip-extension", "diag"], 0);
        }
        fs::write(input, b"changed").unwrap();
        export(root, &[], 2);
        export(root, &["--v2"], 2);
    }
}

#[test]
fn v2_requires_trusted_verified_firmware_and_exports_only_pinned_sources() {
    let mut data = plan();
    let bytes = [7u8; 16 * 1024];
    let identity = json!({"size":bytes.len(),"blake3":blake3::hash(&bytes).to_string()});
    data["firmware"] = json!({"gba_bios.bin":identity});
    data["cases"].as_array_mut().unwrap().truncate(1);
    let dir = setup(&data);
    let root = &dir.0;
    let source = root.join("private boot.bin");
    fs::write(&source, bytes).unwrap();
    for action in ["generate", "inspect", "freeze"] {
        let out = check(
            suite(root, action, diagnostic())
                .env("RETROFLUX_SCENARIO", "firmware")
                .args(["--firmware", "gba_bios.bin=private boot.bin", "--json"]),
            0,
        );
        if action == "inspect" {
            fs::write(root.join("routes/review.json"), out).unwrap();
        }
    }
    install_acceptance(root);
    configure(root, ACCEPTANCE);
    let args = ["--v2", "--local", "local.toml"];
    export(root, &args, 2);
    fs::write(
        root.join("local.toml"),
        "[paths.firmware]\n\"gba_bios.bin\"='private boot.bin'\nunused='never read'\n",
    )
    .unwrap();
    export(root, &["--local", "local.toml"], 2);
    export(root, &["--v2"], 2);
    let result = export(root, &args, 0);
    assert_eq!(result["schema"], "retroflux.workload.v2");
    for row in result["cases"].as_array().unwrap() {
        assert_eq!(
            row["native"],
            json!({"kind":"none","single_pad":false,"firmware":[{"name":"gba_bios.bin","pin":identity,"path":source.canonicalize().unwrap()}]})
        );
    }
    fs::write(&source, [8u8; 16 * 1024]).unwrap();
    export(root, &args, 2);
    fs::remove_file(source).unwrap();
    export(root, &args, 2);
}

#[test]
fn v2_carries_single_pad_without_relaxing_v1() {
    let mut data = plan();
    data["cases"][0]["single_pad"] = json!(true);
    data["cases"][0]["hold"] = json!(1);
    let dir = super::super::fixture(data, diagnostic(), "four-pads");
    install_acceptance(&dir.0);
    configure(&dir.0, ACCEPTANCE);
    export(&dir.0, &[], 2);
    let result = export(&dir.0, &["--v2"], 0);
    assert_eq!(result["cases"][0]["native"]["single_pad"], true);
}

#[test]
fn can_require_a_replay_without_even_a_final_shutdown() {
    let mut data = plan();
    data["cases"][0]["content"] = json!("game.diag");
    data["cases"][0]["decisions"] = json!(1);
    data["cases"][0]["hold"] = json!(1);
    data["cases"][0]["milestones"][0]["frame"] = json!(1);
    let dir = super::super::fixture(data, diagnostic(), "save-shutdown");
    install_acceptance(&dir.0);
    configure(&dir.0, ACCEPTANCE);
    export(&dir.0, &["--v2"], 0);
    export(&dir.0, &["--v2", "--reject-shutdown"], 2);
}
