#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use serde_json::{Value, json};

fn lab() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.arg("conformance").env_remove("RETROFLUX_TRACE");
    cmd
}

fn core(path: &Path) -> Command {
    let mut cmd = lab();
    cmd.arg("--core").arg(path);
    cmd
}

fn pulse() -> Command {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    core(PATH.get_or_init(|| support::build_core("retroflux-pulse-libretro")))
}

fn diagnostic(scenario: &str, frames: u32) -> Command {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    let mut cmd = core(PATH.get_or_init(|| support::build_core("retroflux-test-core")));
    cmd.env("RETROFLUX_SCENARIO", scenario)
        .arg("--frames")
        .arg(frames.to_string());
    cmd
}

fn passed(cmd: &mut Command) -> Value {
    let output = cmd.output().unwrap();
    assert!(output.status.success(), "{cmd:?}: {output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "passed");
    report
}

fn failed(cmd: &mut Command, reason: &str) {
    let output = cmd.output().unwrap();
    assert!(
        matches!(output.status.code(), Some(1 | 2)),
        "{cmd:?}: {output:?}"
    );
    assert!(output.stdout.is_empty(), "{output:?}");
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains(reason), "{cmd:?}: {error}");
}

#[test]
fn pulse_reports_only_main_run_counts_and_keeps_changing_save_ram() {
    let report = passed(pulse().args(["--require-state", "--require-save"]));
    assert_eq!(report["core"], "Pulse");
    assert_eq!(report["content"], false);
    assert_eq!(report["frames"], 60);
    assert_eq!(report["video_frames"], 60);
    assert_eq!(report["pixel_format"], "Rgb565");
    assert_eq!(report["unsupported_count"], 1);
    assert_eq!(report["video_repeats"], 0);
    assert_eq!(report["stereo_samples"], 48000);
    assert_eq!(report["width"], 16);
    assert_eq!(report["height"], 8);
    assert_eq!(report["sample_rate_hz"], 48000.0);
    assert_eq!(report["state"], json!({"status":"passed", "bytes":1}));
    assert_eq!(report["save_ram"], report["state"]);
    assert_eq!(
        report["storage_changed"],
        json!({"save_ram":true, "rtc":false})
    );
    assert_eq!(report["rtc"], json!({"status":"unsupported", "bytes":0}));
    assert_eq!(report["reset"], "passed");
    assert_eq!(report["reload"], "passed");
}

#[test]
fn explicit_content_is_loaded_without_reporting_paths_or_creating_sidecars() {
    let root = support::TestDir::new("export-conformance");
    let file = root.0.join("private-test.pulse");
    fs::write(&file, [3]).unwrap();
    let report = passed(
        pulse()
            .current_dir(&root.0)
            .args(["--frames", "1", "--content"])
            .arg(&file),
    );
    assert_eq!(report["content"], true);
    assert_eq!(report["stereo_samples"], 800);
    assert!(!report.to_string().contains("private-test"));
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
    fs::write(&file, [255]).unwrap();
    failed(pulse().arg("--content").arg(file), "rejected the content");
}

#[test]
fn replays_with_captured_storage_and_reinitializes_the_library() {
    let dir = support::TestDir::new("export-trace");
    let trace = dir.0.join("trace");
    let report = passed(
        diagnostic("state-context", 2)
            .env("RETROFLUX_TRACE", &trace)
            .args(["--require-state", "--require-save", "--require-rtc"]),
    );
    assert_eq!(report["save_ram"]["bytes"], 4);
    assert_eq!(report["rtc"]["bytes"], 2);
    assert_eq!(
        report["storage_changed"],
        json!({"save_ram":true, "rtc":true})
    );
    assert_eq!(report["video_frames"], 1);
    assert_eq!(report["video_repeats"], 1);
    assert_eq!(report["stereo_samples"], 4);
    let events = fs::read_to_string(trace).unwrap();
    // The diagnostic assigns distinct IDs by path content, not address.
    for (role, id) in [("system", 0), ("save", 1), ("system", 2), ("save", 3)] {
        assert!(events.contains(&format!("directory role={role} accepted=true value={id}")));
    }
    assert_eq!(
        events
            .matches("restore size=4 accepted=true frame=1")
            .count(),
        2
    );
    let calls: Vec<_> = events
        .lines()
        .filter(|line| {
            matches!(*line, "init" | "load" | "unload" | "reset" | "deinit")
                || line.starts_with("run frame=")
        })
        .collect();
    assert_eq!(
        calls,
        [
            "init",
            "load",
            "run frame=0",
            "run frame=1",
            "run frame=1",
            "reset",
            "run frame=0",
            "unload",
            "deinit",
            "init",
            "load",
            "run frame=0",
            "unload",
            "deinit"
        ]
    );
}

#[test]
fn missing_capabilities_are_optional_unless_required() {
    let report = passed(&mut diagnostic("diff", 4));
    assert_eq!(report["unsupported_count"], 3);
    for key in ["state", "save_ram", "rtc"] {
        assert_eq!(report[key], json!({"status":"unsupported", "bytes":0}));
    }
    let single = passed(&mut diagnostic("state-single", 1));
    assert_eq!(single["state"]["status"], "unsupported");
    failed(
        diagnostic("diff", 1).arg("--require-state"),
        "state support unavailable",
    );
    failed(
        diagnostic("diff", 1).arg("--require-save"),
        "save RAM unavailable",
    );
    failed(pulse().arg("--require-rtc"), "RTC storage unavailable");
}

#[test]
fn detects_state_drift_and_rollback_before_replacing_storage() {
    failed(
        &mut diagnostic("state-context-early-rollback", 1),
        "state restore: save RAM changed",
    );
    for (scenario, reason) in [
        ("state-reject", "retro_serialize failed"),
        ("state-reject-restore", "retro_unserialize failed"),
        ("state-video-drift", "state continuation"),
        ("state-audio-drift", "state continuation"),
        ("state-context-rollback", "state restore: save RAM changed"),
        (
            "state-context-rtc-rollback",
            "state restore: RTC storage changed",
        ),
    ] {
        failed(&mut diagnostic(scenario, 2), reason);
    }
}

#[test]
fn rejects_missing_output_invalid_callbacks_shutdown_and_teardown_errors() {
    for (scenario, frames, reason) in [
        ("requires-content", 1, "content-free"),
        ("invalid-av", 1, "AV settings"),
        ("initial-null", 1, "no software video"),
        ("silent", 1, "stereo audio"),
        ("short-pitch", 1, "video buffer"),
        ("state-context", 3, "shutdown"),
        ("reset-shutdown", 1, "shutdown"),
        ("bad-unload", 1, "callback failed"),
    ] {
        failed(&mut diagnostic(scenario, frames), reason);
    }
}

#[test]
fn requires_an_explicit_core_and_bounded_run() {
    failed(&mut lab(), "--core");
    for frames in ["0", "10001"] {
        failed(
            lab().args(["--core", "missing", "--frames", frames]),
            "--frames",
        );
    }
    failed(lab().args(["--core", "missing"]), "resolve core path");
}
