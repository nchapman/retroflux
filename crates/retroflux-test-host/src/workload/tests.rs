use super::*;
use retroflux_recording::{FRAME_BYTES, Recording};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

const LIMITS: Limits = Limits {
    max_json: 4096,
    max_file: 1024,
    max_content: 4,
    max_frames: 4,
};

fn export() -> Value {
    let dir = std::env::temp_dir();
    json!({"schema":"retroflux.workload.v1", "project":"test", "cases":[{
        "suite":"base", "group":"acceptance", "mode":"normal", "id":"one",
        "content":dir.join("test cart.bin"), "zip_member":null, "content_id":"0".repeat(64),
        "recording":dir.join("test.rfr"), "encoding":"zstd", "recording_checksum":"1".repeat(64),
        "frames":2, "reference_options":{"model":"reference"}, "candidate_options":[]
    }]})
}

fn parse(value: &Value) -> Result<Vec<Route>, CoreError> {
    read(value.to_string().as_bytes(), "test", LIMITS)
}

#[test]
fn rejects_malformed_or_oversized_exports_before_opening_files() {
    let mut data = export();
    let bytes = data.to_string();
    let mut limits = LIMITS;
    limits.max_json = bytes.len() as u64;
    assert!(read(bytes.as_bytes(), "test", limits).is_ok());
    assert!(read(format!("{bytes} ").as_bytes(), "test", limits).is_err());
    assert!(read(bytes.as_bytes(), "other", limits).is_err());
    data["schema"] = json!("retroflux.workload.v2");
    assert!(parse(&data).is_err());
    data = export();
    data["cases"] = json!([]);
    assert!(parse(&data).is_err());
    for (key, bad) in [
        ("frames", json!(0)),
        ("frames", json!(u64::MAX)),
        ("suite", json!("bad/key")),
        ("id", json!("not\tTSV")),
        ("encoding", json!("other")),
        ("recording_checksum", json!("short")),
        ("content_id", json!("x".repeat(64))),
        ("content", json!(null)),
        ("recording", json!("relative.rfr")),
        ("content", json!(std::env::temp_dir().join("../cart"))),
        ("content", json!(std::env::temp_dir().join("cart.zip"))),
        ("content", json!(std::env::temp_dir().join("cart.7z"))),
        ("content", json!(std::env::temp_dir().join("cart.bin.zst"))),
        ("zip_member", json!("cart")),
    ] {
        let mut data = export();
        data["cases"][0][key] = bad;
        assert!(parse(&data).is_err(), "{key}");
    }
}

#[test]
fn selection_and_full_group_have_distinct_budgets_and_rosters() {
    let mut data = export();
    let plans = [("base", "normal", r#"{"cases":[{"id":"one"},{"id":"two"}]}"#)];
    assert!(require_complete(&parse(&data).unwrap(), "acceptance", &plans, 4).is_err());
    let row = data["cases"][0].clone();
    data["cases"].as_array_mut().unwrap().push(row);
    assert!(parse(&data).is_err());
    data["cases"][1]["id"] = json!("two");
    let routes = parse(&data).unwrap();
    require_complete(&routes, "acceptance", &plans, 4).unwrap();
    assert!(require_complete(&routes, "acceptance", &plans, 3).is_err());
    for key in ["mode", "group", "suite", "id"] {
        let mut wrong = data.clone();
        wrong["cases"][1][key] = json!("other");
        assert!(require_complete(&parse(&wrong).unwrap(), "acceptance", &plans, 4).is_err());
    }
    data["cases"][1]["frames"] = json!(3);
    assert!(parse(&data).is_err());
}

#[test]
fn overrides_require_explicit_policy_and_unique_keys() {
    let mut data = export();
    data["cases"][0]["candidate_options"] = json!(["model=test"]);
    assert!(parse(&data).is_err());
    let rows = read_with_options(data.to_string().as_bytes(), "test", LIMITS, |r| {
        r.candidate_options == ["model=test"]
    })
    .unwrap();
    assert_eq!(rows[0].reference_options["model"], "reference");
    for invalid in [json!(["a=1", "a=2"]), json!(["bare"]), json!(["k="])] {
        data["cases"][0]["candidate_options"] = invalid;
        assert!(read_with_options(data.to_string().as_bytes(), "test", LIMITS, |_| true).is_err());
    }
}

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn frames() -> [Frame; 2] {
    [
        Frame(std::array::from_fn(|i| i as u8)),
        Frame([255; FRAME_BYTES]),
    ]
}

fn fixture(filename: &str) -> (Fixture, Value) {
    recording_fixture(filename, Some("test cart.bin"), false)
}

fn recording_fixture(filename: &str, content: Option<&str>, single_pad: bool) -> (Fixture, Value) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "rf-workload-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    let root = Fixture(dir);
    let cart = content.map(|name| root.0.join(name));
    if let Some(path) = &cart {
        fs::write(path, b"cart").unwrap();
    }
    let path = root.0.join(filename);
    let id = content_id(content.map(|_| &b"cart"[..])).unwrap();
    let mut rec = Recording::create_with_controllers(&path, id, single_pad).unwrap();
    for frame in frames() {
        rec.push(frame).unwrap();
    }
    rec.publish(2, |_| Ok(())).unwrap();
    let movie = Replay::open(&path).unwrap();
    let mut data = export();
    let row = &mut data["cases"][0];
    row["recording"] = json!(path);
    row["content"] = json!(cart);
    row["encoding"] = json!(movie.encoding());
    row["content_id"] = json!(blake3::Hash::from(id).to_string());
    row["recording_checksum"] = json!(blake3::Hash::from(movie.checksum()).to_string());
    (root, data)
}

#[test]
fn streams_or_preloads_all_ports_and_rechecks_identity() {
    for (file, wrong) in [("demo.rfm", "zstd"), ("demo.rfr", "raw")] {
        let (_root, data) = fixture(file);
        let routes = parse(&data).unwrap();
        let route = &routes[0];
        let (cart, inputs) = route.load_member(|_, _, _| unreachable!()).unwrap();
        assert_eq!(cart, b"cart");
        assert_eq!(inputs, frames());
        let (_, mut replay) = route.open_member(|_, _, _| unreachable!()).unwrap();
        assert_eq!(replay.read_frame().unwrap(), frames()[0].0);
        for (key, bad) in [
            ("encoding", json!(wrong)),
            ("frames", json!(3)),
            ("content_id", json!("0".repeat(64))),
            ("recording_checksum", json!("1".repeat(64))),
        ] {
            let mut changed = data.clone();
            changed["cases"][0][key] = bad;
            assert!(
                parse(&changed).unwrap()[0]
                    .load_member(|_, _, _| unreachable!())
                    .is_err(),
                "{key}"
            );
        }
        fs::write(route.content.as_ref().unwrap(), b"fake").unwrap();
        assert!(route.open_member(|_, _, _| unreachable!()).is_err());
        let mut changed = data.clone();
        let id = content_id(Some(&b"fake"[..])).unwrap();
        changed["cases"][0]["content_id"] = json!(blake3::Hash::from(id).to_string());
        assert!(
            parse(&changed).unwrap()[0]
                .open_member(|_, _, _| unreachable!())
                .is_err()
        );
    }
}

#[test]
fn rejects_nonfiles_oversize_and_corrupt_recordings() {
    let (root, data) = fixture("demo.rfr");
    for limits in [
        Limits {
            max_file: 4,
            ..LIMITS
        },
        Limits {
            max_content: 3,
            ..LIMITS
        },
    ] {
        let routes = read(data.to_string().as_bytes(), "test", limits).unwrap();
        assert!(routes[0].open_member(|_, _, _| unreachable!()).is_err());
    }
    let mut changed = data.clone();
    changed["cases"][0]["content"] = json!(root.0);
    assert!(
        parse(&changed).unwrap()[0]
            .open_member(|_, _, _| unreachable!())
            .is_err()
    );
    let routes = parse(&data).unwrap();
    fs::write(&routes[0].recording, b"corrupt").unwrap();
    assert!(routes[0].open_member(|_, _, _| unreachable!()).is_err());
}

#[test]
fn archives_require_same_selected_member_and_bounded_expanded_bytes() {
    for filename in ["archive.ZIP", "archive.7Z", "archive.bin.ZST"] {
        let (root, mut data) = fixture("demo.rfr");
        let archive = root.0.join(filename);
        fs::write(&archive, b"container").unwrap();
        data["cases"][0]["content"] = json!(archive);
        data["cases"][0]["zip_member"] = json!("../game");
        assert!(parse(&data).is_err());
        data["cases"][0]["zip_member"] = json!("dir/game");
        let routes = parse(&data).unwrap();
        let route = &routes[0];
        let (cart, inputs) = route
            .load_member(|path, name, limit| {
                assert_eq!(name, "dir/game");
                assert_eq!(limit, LIMITS.max_content);
                assert_eq!(path, archive);
                Ok(("dir/game".into(), b"cart".to_vec()))
            })
            .unwrap();
        assert_eq!(cart, b"cart");
        assert_eq!(inputs, frames());
        let limits = Limits {
            max_content: 3,
            ..LIMITS
        };
        let small = read(data.to_string().as_bytes(), "test", limits).unwrap();
        assert!(
            small[0]
                .open_member(|_, _, _| Ok(("dir/game".into(), b"cart".to_vec())))
                .is_err()
        );
        for (member, bytes) in [("other", "cart"), ("dir/game", "fake")] {
            assert!(
                route
                    .open_member(|_, _, _| Ok((member.into(), bytes.into())))
                    .is_err()
            );
        }
        let Err(error) = route.open_member(|_, _, _| Err(io::Error::other("private path"))) else {
            panic!()
        };
        assert!(!error.to_string().contains("private path"));
    }
}

fn native_fixture(filename: &str, kind: &str, single_pad: bool) -> (Fixture, Value) {
    let (root, mut data) = recording_fixture(
        "movie.rfr",
        (kind != "none").then_some(filename),
        single_pad,
    );
    data["schema"] = json!("retroflux.workload.v2");
    let row = &mut data["cases"][0];
    row["native"] = json!({"kind":kind,"single_pad":single_pad,"firmware":[]});
    (root, data)
}

fn checked(data: &Value) -> Result<Vec<Route>, CoreError> {
    read_checked(data.to_string().as_bytes(), "test", LIMITS, |row| {
        row.candidate_options.is_empty()
    })
}

fn no_archive(_: &Path, _: &str, _: u64) -> io::Result<(String, Vec<u8>)> {
    panic!("unexpected member resolution")
}

#[test]
fn v2_no_content_is_distinct_from_a_missing_file() {
    let (_root, mut data) = native_fixture("", "none", false);
    let (boot, _) = checked(&data).unwrap()[0].open_checked(no_archive).unwrap();
    assert!(matches!(boot.content, CheckedContent::None));
    data["cases"][0]["native"]["kind"] = json!("bytes");
    assert!(checked(&data).is_err());
}

#[test]
fn v2_is_explicit_and_checks_content_kind_and_recorded_layout() {
    let (_root, mut data) = native_fixture("cart.bin", "bytes", true);
    assert!(parse(&data).is_err());
    assert!(checked(&export()).is_err());
    let routes = checked(&data).unwrap();
    assert!(routes[0].load_member(|_, _, _| unreachable!()).is_err());
    let (boot, inputs) = routes[0].load_checked(no_archive).unwrap();
    assert_eq!(inputs, frames());
    assert!(boot.single_pad);
    assert!(matches!(boot.content, CheckedContent::Bytes(b) if b == b"cart"));
    data["cases"][0]["native"]["single_pad"] = json!(false);
    assert!(checked(&data).unwrap()[0].open_checked(no_archive).is_err());
    for kind in ["member", "intact_zip", "chd", "none", "unknown"] {
        data["cases"][0]["native"]["kind"] = json!(kind);
        assert!(checked(&data).is_err());
    }
    data["cases"][0]["native"] = Value::Null;
    assert!(checked(&data).is_err());
    data["schema"] = json!("retroflux.workload.v1");
    assert!(parse(&data).is_err());
}

#[test]
fn v2_rechecks_whole_sets_and_streams_chds_outside_the_memory_budget() {
    for (name, kind) in [("set.ZIP", "intact_zip"), ("game.chd", "chd")] {
        let (root, mut data) = native_fixture(name, kind, false);
        let path = root.0.join(name);
        let routes = read_checked(
            data.to_string().as_bytes(),
            "test",
            Limits {
                max_content: 1,
                ..LIMITS
            },
            |_| true,
        )
        .unwrap();
        if kind == "chd" {
            let (boot, _) = routes[0].open_checked(no_archive).unwrap();
            assert!(matches!(boot.content, CheckedContent::Chd(p) if p == path));
        } else {
            assert!(routes[0].open_checked(no_archive).is_err());
        }
        let rows = checked(&data).unwrap();
        let (boot, mut replay) = rows[0].open_checked(no_archive).unwrap();
        assert!(!boot.single_pad);
        assert_eq!(replay.read_frame().unwrap(), frames()[0].0);
        if kind == "intact_zip" {
            assert!(matches!(boot.content, CheckedContent::IntactZip(b) if b == b"cart"));
        }
        data["cases"][0]["zip_member"] = json!("cart.bin");
        assert!(checked(&data).is_err());
        for bytes in [b"fake".as_slice(), &[], &[0; 1025]] {
            fs::write(&path, bytes).unwrap();
            assert!(rows[0].open_checked(no_archive).is_err());
        }
    }
}

#[test]
fn v2_resolver_receives_selected_name_and_limit_and_cannot_substitute_content() {
    let (root, mut data) = native_fixture("set.zip", "member", false);
    assert!(checked(&data).is_err());
    data["cases"][0]["zip_member"] = json!("game.bin");
    let routes = checked(&data).unwrap();
    let route = &routes[0];
    let (boot, _) = route
        .load_checked(|path, member, limit| {
            assert_eq!(path, root.0.join("set.zip"));
            assert_eq!(member, "game.bin");
            assert_eq!(limit, LIMITS.max_content);
            Ok((member.into(), b"cart".to_vec()))
        })
        .unwrap();
    assert!(matches!(boot.content, CheckedContent::Bytes(b) if b == b"cart"));
    for (member, bytes) in [
        ("wrong", "cart"),
        ("game.bin", "fake"),
        ("game.bin", "oversize"),
    ] {
        assert!(
            route
                .open_checked(|_, _, _| Ok((member.into(), bytes.into())))
                .is_err()
        );
    }
}

#[test]
fn v2_rechecks_pinned_firmware_and_rejects_aliases_or_invalid_pins() {
    let (root, mut data) = native_fixture("cart.bin", "bytes", false);
    let path = root.0.join("private source.bin");
    let file = json!({"name":"bios.bin", "path":path, "pin":{"size":5,"blake3":blake3::hash(b"image").to_string()}});
    data["cases"][0]["native"]["firmware"] = json!([file]);
    let routes = checked(&data).unwrap();
    assert!(routes[0].open_checked(no_archive).is_err());
    fs::write(&path, b"image").unwrap();
    let (boot, _) = routes[0].open_checked(no_archive).unwrap();
    for bytes in ["other", "shorter", "img"] {
        fs::write(&path, bytes).unwrap();
        assert!(routes[0].open_checked(no_archive).is_err());
    }
    assert_eq!(boot.firmware["bios.bin"], b"image");
    let files = &mut data["cases"][0]["native"]["firmware"];
    *files = json!([file, file]);
    files[1]["name"] = json!("BIOS.BIN");
    assert!(checked(&data).is_err());
    let files = &mut data["cases"][0]["native"]["firmware"];
    files[1]["name"] = json!("second.bin");
    files[1]["pin"]["size"] = json!(MAX_FIRMWARE_BYTES);
    let limits = Limits {
        max_file: u64::MAX,
        ..LIMITS
    };
    assert!(read_checked(data.to_string().as_bytes(), "test", limits, |_| true).is_err());
    for (key, value) in [
        ("name", json!("../bad")),
        ("path", json!("relative")),
        ("pin", json!({"size":0,"blake3":"0".repeat(64)})),
        ("pin", json!({"size":1025,"blake3":"0".repeat(64)})),
        ("pin", json!({"size":5,"blake3":"A".repeat(64)})),
    ] {
        let mut invalid = file.clone();
        invalid[key] = value;
        data["cases"][0]["native"]["firmware"] = json!([invalid]);
        assert!(checked(&data).is_err());
    }
}
