use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use retroflux_recording::{Frame, Recording, Replay};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_retroflux-lab"))
        .current_dir(dir)
        .arg("recording")
        .args(args)
        .output()
        .unwrap()
}

fn success(dir: &Path, args: &[&str]) -> String {
    let output = run(dir, args);
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn invalid(dir: &Path, args: &[&str]) {
    let output = run(dir, args);
    assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
}

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let mut recording = Recording::create(&dir.path().join("old.rfm"), [7; 32]).unwrap();
    let mut held = Frame::default();
    held.0[1] = 1; // P1 A
    held.0[30..].copy_from_slice(&[255, 255, 0, 128, 255, 127, 255, 255, 1, 0]);
    let mut moved = held;
    moved.0[39] = 1;
    let frames = [held, held, held, moved, Frame::default()];
    for frame in frames {
        recording.push(frame).unwrap();
    }
    recording.publish(frames.len(), |_| Ok(())).unwrap();
    dir
}

#[test]
fn help_and_verified_conversion_without_overwrite() {
    let temp = fixture();
    let dir = temp.path();
    let help = success(dir, &["--help"]);
    for command in ["info", "verify", "inspect", "convert"] {
        assert!(help.contains(command));
        assert!(success(dir, &[command, "--help"]).contains("--json"));
    }
    let args = ["convert", "old.rfm", "--output", "new.rfr"];
    assert!(success(dir, &args).contains("new.rfr"));
    let mut old = Replay::open(&dir.join("old.rfm")).unwrap();
    let path = dir.join("new.rfr");
    let mut new = Replay::open(&path).unwrap();
    assert_eq!(old.encoding(), "raw");
    assert_ne!(old.encoding(), new.encoding());
    assert_eq!(old.checksum(), new.checksum());
    assert_eq!(new.content(), [7; 32]);
    assert_eq!(new.frames(), 5);
    for _ in 0..new.frames() {
        assert_eq!(old.read_frame().unwrap(), new.read_frame().unwrap());
    }
    assert!(success(dir, &["verify", "new.rfr"]).contains("Verified"));
    let info = success(dir, &["info", "new.rfr"]);
    assert!(info.contains(&blake3::Hash::from(old.checksum()).to_string()));
    let before = fs::read(&path).unwrap();
    invalid(dir, &args);
    assert_eq!(fs::read(path).unwrap(), before);
    invalid(dir, &["convert", "old.rfm", "--output", "wrong.rfm"]);
    assert!(!dir.join("wrong.rfm").exists());
}

#[test]
fn inspect_shows_initial_state_then_changes_and_release() {
    let temp = fixture();
    let dir = temp.path();
    let text = success(dir, &["inspect", "old.rfm", "--frames", "2-5"]);
    assert_eq!(text.lines().count(), 7);
    assert!(text.starts_with("Frame 2 P1: A "));
    assert!(!text.contains("Frame 3"));
    assert!(text.contains("Frame 4 P4: B+Y+Select+Start+Up+Down+Left+Right+A+X+L+R+L2+R2+L3+R3 left=(-32768,32767) right=(-1,257)"));
    assert!(text.ends_with("Frame 5 P4: - left=(0,0) right=(0,0)\n"));
    for range in ["0-1", "3-2", "4-6", "a-b", "1"] {
        invalid(dir, &["inspect", "old.rfm", "--frames", range]);
    }
}

#[test]
fn json_reports_identity_and_inclusive_change_points_across_formats() {
    use serde_json::{Value, json};
    let temp = fixture();
    let dir = temp.path();
    let json = |args: &[&str]| serde_json::from_str::<Value>(&success(dir, args)).unwrap();
    let info = json(&["info", "old.rfm", "--json"]);
    assert_eq!(info["content_id"], "07".repeat(32));
    assert_eq!(info["frames"], 5);
    assert_eq!(info["encoding"], "raw");
    assert_eq!(info["active_players"], json!([1, 4]));
    assert_eq!(info["analog"], true);
    assert_eq!(info["stored_bytes"], 272);
    assert_eq!(info["input_bytes"], 200);
    let converted = json(&["convert", "old.rfm", "--output", "new.rfr", "--json"]);
    assert_ne!(converted["encoding"], info["encoding"]);
    assert_eq!(converted["checksum"], info["checksum"]);
    assert_eq!(converted["verified"], true);
    assert_eq!(json(&["verify", "new.rfr", "--json"]), converted);
    let inspect = json(&["inspect", "new.rfr", "--frames", "2-4", "--json"]);
    assert_eq!(inspect["first"], 2);
    assert_eq!(inspect["last"], 4);
    let changes = inspect["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 5);
    assert_eq!(changes[0]["buttons"], json!(["A"]));
    assert_eq!(changes[1]["buttons"], json!([]));
    assert_eq!(changes[4]["frame"], 4);
    assert_eq!(changes[4]["player"], 4);
    assert_eq!(changes[4]["left"], json!([-32768, 32767]));
    assert_eq!(changes[4]["right"], json!([-1, 257]));
}

#[test]
fn corrupted_tail_rejected_even_for_prefix_and_no_conversion_published() {
    let temp = fixture();
    let dir = temp.path();
    let path = dir.join("old.rfm");
    let mut bytes = fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(path, bytes).unwrap();
    invalid(dir, &["info", "old.rfm"]);
    invalid(dir, &["verify", "old.rfm", "--json"]);
    invalid(dir, &["inspect", "old.rfm", "--frames", "1-1"]);
    invalid(dir, &["convert", "old.rfm", "--output", "new.rfr"]);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}
