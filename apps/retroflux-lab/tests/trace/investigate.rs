use super::{Model, bus_trace, events};
use serde_json::{Value, json};
use std::{fs, process::Command};

#[cfg(unix)]
#[path = "gb.rs"]
mod gb;

fn query(a: &[u8], b: &[u8], args: &[&str], status: i32) -> Value {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a"), a).unwrap();
    fs::write(dir.path().join("b"), b).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"))
        .current_dir(dir.path())
        .args(["investigate", "--reference", "a", "--candidate", "b"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(status), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema"], "retroflux.investigate.v1");
    assert_eq!(
        report["status"],
        ["matched", "different", "blocked"][status as usize]
    );
    report
}

#[test]
fn physical_write_includes_echo_but_logical_address_does_not() {
    let mut accesses = events();
    accesses[9].address = 0xe000;
    let trace = bus_trace(Model::Dmg, &accesses);
    let report = query(
        &trace,
        &trace,
        &["--system-offset", "0", "--history", "0"],
        0,
    );
    assert!(report["first_difference"].is_null());
    let side = &report["candidate"];
    assert_eq!(side["history"], json!([]));
    assert_eq!(side["last_write"]["index"], 10);
    assert_eq!(
        side["last_write"]["location"],
        json!({"region":"system", "offset":0})
    );
    assert_eq!(side["fetch_before_write"]["index"], 8);
    assert_eq!(side["last_fetch"]["index"], 13);
    let report = query(&trace, &trace, &["--address", "0xc000"], 0);
    assert_eq!(report["reference"]["last_write"]["index"], 6);
}

#[test]
fn target_does_not_hide_earlier_unrelated_timing_and_data_differences() {
    let mut accesses = events();
    let a = bus_trace(Model::Dmg, &accesses);
    accesses[6].ticks += 1;
    accesses[6].data ^= 1;
    let b = bus_trace(Model::Dmg, &accesses);
    let report = query(&a, &b, &["--address", "0xc000", "--history", "0"], 1);
    assert_eq!(report["first_difference"], 7);
    assert_eq!(report["changed_fields"], json!(["ticks", "value"]));
    assert_eq!(report["count"], 13);
    for side in ["candidate", "reference"] {
        assert_eq!(report[side]["history"].as_array().unwrap().len(), 1);
        assert_eq!(report[side]["history"][0]["index"], 7);
        assert_eq!(report[side]["last_write"]["index"], 6);
    }
    let mut broken = b;
    *broken.last_mut().unwrap() = 1;
    assert!(
        query(&a, &broken, &[], 2)["error"]
            .as_str()
            .unwrap()
            .contains("reserved")
    );
}

#[test]
fn rejects_incompatible_metadata_and_unsupported_or_invalid_physical_offsets() {
    let a = bus_trace(Model::Dmg, &events());
    let b = bus_trace(Model::Cgb, &events());
    query(&a, &b, &[], 2);
    query(&a, &bus_trace(Model::Dmg, &events()[..5]), &[], 2);
    query(&a, &a, &["--system-offset", "0x2000"], 2);
    query(&b, &b, &["--system-offset", "0x1000"], 2);
    query(&b, &b, &["--system-offset", "0"], 0);
    let instructions = super::trace(Model::Dmg, &super::rom(), &super::expected(Model::Dmg));
    query(&instructions, &instructions, &[], 2);
}
