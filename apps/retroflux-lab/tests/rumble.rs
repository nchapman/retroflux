#![cfg(unix)]

#[path = "../../../tests/support/legacy_recording.rs"]
mod legacy;

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let status = Command::new("cc")
        .args([
            "-std=c11",
            "-shared",
            "-fPIC",
            "-I../../crates/retroflux-libretro-sys",
            "tests/fixtures/rumble.c",
            "-o",
        ])
        .arg(dir.path().join("feedback.so"))
        .status()
        .unwrap();
    assert!(status.success());
    fs::write(dir.path().join("pads.rfm"), legacy::fixture()).unwrap();
    dir
}

fn lab(root: &Path, args: &[&str], code: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
    String::from_utf8(if code == 2 {
        output.stderr
    } else {
        output.stdout
    })
    .unwrap()
}

#[test]
fn compares_final_motor_levels_only_when_requested() {
    let dir = fixture();
    let diff = |mode, channels: &[&str], code| {
        let mut args = vec![
            "diff",
            "--reference",
            "./feedback.so",
            "--candidate",
            "./feedback.so",
            "--replay-input",
            "pads.rfm",
            "--candidate-option",
            mode,
        ];
        args.extend_from_slice(channels);
        lab(dir.path(), &args, code)
    };
    assert!(diff("feedback=off", &[], 0).contains("Matched 3 frames (video,audio,av)"));
    let compare = ["--compare", "video,audio,av,rumble"];
    assert!(diff("feedback=repeat", &compare, 0).contains("Matched 3 frames"));
    let stop = diff("feedback=miss", &compare, 1);
    assert!(stop.contains("First difference at frame 3"), "{stop}");
    assert!(
        stop.contains("rumble: port 1 (P2) strong: 0 vs 65535"),
        "{stop}"
    );
    let unavailable = diff("feedback=off", &compare, 2);
    assert!(
        unavailable.contains("rumble unavailable on candidate at frame 0"),
        "{unavailable}"
    );
}

#[test]
fn suite_pins_and_reports_rumble_during_replay_and_restore() {
    let dir = fixture();
    let root = dir.path();
    let plan = json!({"version": 1, "cases": [{
        "id": "feedback", "recording": "pads.rfm", "goal": "P2 feedback",
        "compare": "av,rumble", "milestones": [{"frame": 1, "label": "both motors on"}]
    }]});
    fs::write(root.join("plan.json"), plan.to_string()).unwrap();
    let review = lab(
        root,
        &[
            "suite",
            "inspect",
            "plan.json",
            "--reference",
            "./feedback.so",
            "--json",
        ],
        0,
    );
    fs::write(root.join("review.json"), review).unwrap();
    lab(
        root,
        &[
            "suite",
            "freeze",
            "plan.json",
            "--reference",
            "./feedback.so",
            "--review",
            "review.json",
            "--output",
            "lock.json",
        ],
        0,
    );
    let run = |action, option, code| {
        let out = lab(
            root,
            &[
                "suite",
                action,
                "lock.json",
                "--reference",
                "./feedback.so",
                "--candidate",
                "./feedback.so",
                "--candidate-option",
                option,
                "--json",
            ],
            code,
        );
        serde_json::from_str::<Value>(&out).unwrap()["cases"][0].clone()
    };
    let change =
        json!({"channel":"rumble","port":1,"motor":"weak","reference":257,"candidate":513});
    let row = run("run", "feedback=change", 1);
    assert_eq!(row["frame"], 2);
    assert_eq!(row["differences"], json!([change]));
    // Restoring frame 1 must also recover the held strong level, even though
    // the next callback for that motor is a stop at frame 3.
    run("transitions", "feedback=normal", 0);
    let row = run("transitions", "feedback=restore", 1);
    let state = &row["transitions"][1];
    assert_eq!(state["first_mismatch"], 2, "{row}");
    assert_eq!(state["difference"], change);
    run("bench", "feedback=require", 0);
}
