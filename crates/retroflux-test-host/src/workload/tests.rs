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
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "rf-workload-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    let root = Fixture(dir);
    let cart = root.0.join("test cart.bin");
    fs::write(&cart, b"cart").unwrap();
    let path = root.0.join(filename);
    let id = content_id(Some(&b"cart"[..])).unwrap();
    let mut rec = Recording::create(&path, id).unwrap();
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
        let (cart, inputs) = route.load(|_| unreachable!()).unwrap();
        assert_eq!(cart, b"cart");
        assert_eq!(inputs, frames());
        let (_, mut replay) = route.open(|_| unreachable!()).unwrap();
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
                    .load(|_| unreachable!())
                    .is_err(),
                "{key}"
            );
        }
        fs::write(&route.content, b"fake").unwrap();
        assert!(route.open(|_| unreachable!()).is_err());
        let mut changed = data.clone();
        let id = content_id(Some(&b"fake"[..])).unwrap();
        changed["cases"][0]["content_id"] = json!(blake3::Hash::from(id).to_string());
        assert!(
            parse(&changed).unwrap()[0]
                .open(|_| unreachable!())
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
        assert!(routes[0].open(|_| unreachable!()).is_err());
    }
    let mut changed = data.clone();
    changed["cases"][0]["content"] = json!(root.0);
    assert!(
        parse(&changed).unwrap()[0]
            .open(|_| unreachable!())
            .is_err()
    );
    let routes = parse(&data).unwrap();
    fs::write(&routes[0].recording, b"corrupt").unwrap();
    assert!(routes[0].open(|_| unreachable!()).is_err());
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
            .load(|path| {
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
                .open(|_| Ok(("dir/game".into(), b"cart".to_vec())))
                .is_err()
        );
        for (member, bytes) in [("other", "cart"), ("dir/game", "fake")] {
            assert!(route.open(|_| Ok((member.into(), bytes.into()))).is_err());
        }
        let Err(error) = route.open(|_| Err(io::Error::other("private path"))) else {
            panic!()
        };
        assert!(!error.to_string().contains("private path"));
    }
}
