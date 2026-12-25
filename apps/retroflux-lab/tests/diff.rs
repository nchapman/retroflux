#![cfg(unix)]

#[path = "../../../tests/support/legacy_recording.rs"]
mod legacy;
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn pulse() -> &'static Path {
    static CORE: OnceLock<PathBuf> = OnceLock::new();
    CORE.get_or_init(|| support::build_core("retroflux-pulse-libretro"))
}

fn diagnostic() -> &'static Path {
    static CORE: OnceLock<PathBuf> = OnceLock::new();
    CORE.get_or_init(|| support::build_core("retroflux-test-core"))
}

fn diff(reference: &Path, candidate: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.args(["diff", "--reference"])
        .arg(reference)
        .arg("--candidate")
        .arg(candidate)
        .args(["--frames", "10"]);
    cmd
}

fn check(cmd: &mut Command, code: i32) -> String {
    let output = cmd.output().unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    String::from_utf8(if code == 2 {
        output.stderr
    } else {
        output.stdout
    })
    .unwrap()
}

#[cfg(target_os = "macos")]
#[test]
fn offscreen_gl_workers_match_across_repeated_and_updated_frames() {
    let core = diagnostic();
    let out = check(
        diff(core, core)
            .env("RETROFLUX_SCENARIO", "gl-core")
            .args(["--compare", "video"]),
        0,
    );
    assert_eq!(out.trim(), "Matched 10 frames (video)");
}

#[test]
fn standalone_diff_keeps_the_loader_log_level() {
    let core = diagnostic();
    for debug in [false, true] {
        let out = diff(core, core)
            .env("RETROFLUX_SCENARIO", "log-steps")
            .env("RETROFLUX_CORE_DEBUG", if debug { "1" } else { "0" })
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let logs = std::str::from_utf8(&out.stderr).unwrap();
        assert!(logs.contains("[core INFO] diagnostic step"));
        assert_eq!(logs.contains("[core DEBUG] diagnostic step"), debug);
    }
}

#[test]
fn diff_replays_the_same_step_even_when_only_the_candidate_polls_twice() {
    let dir = support::TestDir::new("recording-diff");
    fs::write(dir.0.join("test.rfm"), legacy::fixture()).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.current_dir(&dir.0)
        .env("RETROFLUX_SCENARIO", "diff")
        .args(["diff", "--reference"])
        .arg(diagnostic())
        .arg("--candidate")
        .arg(diagnostic())
        .args(["--replay-input", "test.rfm"]);
    assert!(check(&mut cmd, 0).contains("Matched 3 frames"));
    let out = cmd
        .args(["--candidate-option", "diagnostic_mode=second"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("First difference at frame 2"), "{text}");
    assert!(text.contains("joypad 0x0100"), "{text}");
    assert!(check(cmd.args(["--frames", "1"]), 0).contains("Matched 1 frames"));
    assert!(check(cmd.args(["--press", "1:a"]), 2).contains("--press"));
}

#[test]
fn diff_rejects_a_recording_for_different_content() {
    let dir = support::TestDir::new("diff-content");
    fs::write(dir.0.join("a.pulse"), [3]).unwrap();
    fs::write(
        dir.0.join("test.rfm"),
        legacy::recording(Some(&[4]), &[[0; 40]; 4]),
    )
    .unwrap();
    let out = check(
        diff(pulse(), pulse())
            .current_dir(&dir.0)
            .args(["--replay-input", "test.rfm", "a.pulse"]),
        2,
    );
    assert!(out.contains("different content"), "{out}");
}

#[test]
fn identical_exports_match_without_using_the_players_saves() {
    let dir = support::TestDir::new("diff");
    fs::write(dir.0.join("start.pulse"), [7]).unwrap();
    let out = check(
        diff(pulse(), pulse()).current_dir(&dir.0).args([
            "start.pulse",
            "--compare",
            "video,audio,av,save",
            "--press",
            "2-7:b",
        ]),
        0,
    );
    assert!(out.contains("Matched 10 frames"), "{out}");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn a_stride_change_becomes_visible_on_the_second_step() {
    let out = check(
        diff(pulse(), pulse()).args(["--press", "2:b", "--candidate-option", "pulse_stride=2"]),
        1,
    );
    assert!(out.contains("First difference at frame 2"), "{out}");
    assert!(
        out.contains("video: pixel (1, 0): #ff0000 vs #000000"),
        "{out}"
    );
    assert!(!out.contains("audio:"));
}

#[test]
fn reports_every_divergent_channel_at_the_first_scripted_press_despite_extra_polls() {
    let out = check(
        diff(diagnostic(), diagnostic())
            .env("RETROFLUX_SCENARIO", "diff")
            .args([
                "--candidate-option",
                "diagnostic_mode=second",
                "--compare",
                "system,vram,video,audio,av",
                "--press",
                "1-4:start",
                "--press",
                "4-5:A",
            ]),
        1,
    );
    assert!(out.contains("First difference at frame 4"), "{out}");
    assert!(out.contains("joypad 0x0108"), "{out}");
    assert!(out.contains("system: offset 0x0002: 0x00 vs 0x01"), "{out}");
    assert!(out.contains("audio: sample 0 right: 0 vs -1"), "{out}");
    assert!(
        out.contains("video: pixel (1, 1): #000000 vs #000008"),
        "{out}"
    );
    assert!(!out.contains("vram:"));
}

#[test]
fn sdk_ram_views_report_the_first_changed_frame_and_offsets() {
    let core = support::build_cdylib("retroflux-libretro-export", Some("ram_views"));
    let out = check(
        diff(&core, &core).args([
            "--compare",
            "system,vram",
            "--candidate-option",
            "ram_increment=2",
            "--press",
            "3:a",
        ]),
        1,
    );
    assert!(out.contains("First difference at frame 3"), "{out}");
    assert!(out.contains("system: offset 0x0002: 0x01 vs 0x02"), "{out}");
    assert!(out.contains("vram: offset 0x0001: 0x10 vs 0x20"), "{out}");
}

#[test]
fn different_archive_selections_are_not_a_core_divergence() {
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    let dir = support::TestDir::new("diff-zip");
    let path = dir.0.join("games.zip");
    let mut archive = ZipWriter::new(fs::File::create(&path).unwrap());
    for (name, bytes) in [("a.pulse", &[0][..]), ("b.diag", b"test\0data")] {
        archive
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        archive.write_all(bytes).unwrap();
    }
    archive.finish().unwrap();
    let out = check(
        diff(pulse(), diagnostic())
            .env("RETROFLUX_SCENARIO", "memory")
            .arg(path),
        2,
    );
    assert!(out.contains("different content"), "{out}");
}

#[test]
fn initial_av_is_compared_and_matched_shutdown_stops_both_workers() {
    let out = check(
        diff(pulse(), diagnostic())
            .env("RETROFLUX_SCENARIO", "observe")
            .args(["--compare", "av"]),
        1,
    );
    assert!(out.contains("First difference at frame 0"), "{out}");
    let out = check(
        diff(diagnostic(), diagnostic()).env("RETROFLUX_SCENARIO", "observe"),
        0,
    );
    assert!(out.contains("Matched 3 frames"), "{out}");
    assert!(out.contains("Both cores requested shutdown"), "{out}");
}

#[test]
fn unavailable_memory_is_reported_once_with_the_affected_sides() {
    for (reference, candidate, sides) in [
        (pulse(), pulse(), "reference and candidate"),
        (diagnostic(), pulse(), "candidate"),
        (pulse(), diagnostic(), "reference"),
    ] {
        let out = check(
            diff(reference, candidate)
                .env("RETROFLUX_SCENARIO", "diff")
                .args(["--compare", "av,vram"]),
            2,
        );
        assert_eq!(
            out.trim(),
            format!("error: vram unavailable on {sides} at frame 0")
        );
    }
}

#[test]
fn all_missing_regions_take_precedence_over_a_difference() {
    let out = check(
        diff(diagnostic(), pulse())
            .env("RETROFLUX_SCENARIO", "observe")
            .args(["--compare", "av,system,vram"]),
        2,
    );
    assert_eq!(
        out.trim(),
        "error: system unavailable on reference and candidate; vram unavailable on reference and candidate at frame 0"
    );
}

#[test]
fn malformed_memory_is_not_unavailable_or_a_transport_failure() {
    let dir = support::TestDir::new("invalid-memory");
    let content = dir.0.join("start.pulse");
    fs::write(&content, [0]).unwrap();
    for (reference, candidate, scenario, sides, reason) in [
        (
            pulse(),
            diagnostic(),
            "save-null",
            "candidate",
            "nonempty region has a null pointer",
        ),
        (
            diagnostic(),
            pulse(),
            "save-oversized",
            "reference",
            "region exceeds 16 MiB",
        ),
        (
            diagnostic(),
            diagnostic(),
            "save-null",
            "reference and candidate",
            "nonempty region has a null pointer",
        ),
    ] {
        let out = check(
            diff(reference, candidate)
                .env("RETROFLUX_SCENARIO", scenario)
                .arg(&content)
                .args(["--compare", "av,save"]),
            2,
        );
        assert_eq!(
            out.trim(),
            format!("error: invalid save memory on {sides} at frame 0: {reason}")
        );
    }
}

#[test]
fn a_broken_system_view_reports_the_step_where_it_became_invalid() {
    let out = check(
        diff(diagnostic(), diagnostic())
            .env("RETROFLUX_SCENARIO", "diff-null")
            .args(["--compare", "system"]),
        2,
    );
    assert_eq!(
        out.trim(),
        "error: invalid system memory on reference and candidate at frame 2: nonempty region has a null pointer"
    );
}

#[test]
fn missing_and_malformed_memory_remain_distinct_in_the_same_reply() {
    let dir = support::TestDir::new("mixed-memory");
    let content = dir.0.join("start.pulse");
    fs::write(&content, [0]).unwrap();
    let out = check(
        diff(diagnostic(), pulse())
            .env("RETROFLUX_SCENARIO", "save-null")
            .arg(content)
            .args(["--compare", "vram,save"]),
        2,
    );
    assert_eq!(
        out.trim(),
        "error: vram unavailable on reference and candidate; invalid save memory on reference at frame 0: nonempty region has a null pointer"
    );
}

#[test]
fn worker_failures_are_not_comparison_results() {
    let out = check(
        diff(pulse(), pulse())
            .arg("--reference-option")
            .arg("pulse_stride=9"),
        2,
    );
    assert!(out.contains("invalid value"), "{out}");
    let out = check(
        diff(diagnostic(), diagnostic()).env("RETROFLUX_SCENARIO", "bad-unload"),
        2,
    );
    assert!(out.contains("teardown"), "{out}");
}

#[test]
fn invalid_selections_are_rejected_before_opening_a_core() {
    for args in [
        ["--compare", "video,video"],
        ["--compare", "missing"],
        ["--press", "4-1:b"],
        ["--press", "0:b"],
        ["--press", "11:b"],
        ["--press", "2:unknown"],
    ] {
        let out = check(diff(Path::new("unused"), Path::new("unused")).args(args), 2);
        assert!(!out.contains("worker"), "{out}");
    }
}

fn staggered() -> Command {
    let mut cmd = diff(diagnostic(), diagnostic());
    cmd.env("RETROFLUX_SCENARIO", "diff-channels").args([
        "--candidate-option",
        "diagnostic_mode=second",
        "--press",
        "2-8:b",
        "--press",
        "4-7:a",
    ]);
    cmd
}

#[test]
fn first_per_channel_remembers_each_input_and_steps_one_pair_to_the_limit() {
    let dir = support::TestDir::new("diff-channels");
    let trace = dir.0.join("trace");
    let out = check(
        staggered().env("RETROFLUX_TRACE", &trace).args([
            "--first-per-channel",
            "--compare",
            "video,audio,av,system",
        ]),
        1,
    );
    assert_eq!(out.matches("First difference at frame").count(), 3, "{out}");
    for expected in [
        "frame 0 (reference vs candidate; joypad 0x0000)\n  system: offset 0x0000: 0x00 vs 0x01",
        "frame 2 (reference vs candidate; joypad 0x0001)\n  audio: sample 0 right: 0 vs -1",
        "frame 4 (reference vs candidate; joypad 0x0101)\n  video: pixel (1, 1): #000000 vs #000008",
        "Matched 10 frames (av)",
        "not independent root causes",
    ] {
        assert!(out.contains(expected), "{out}");
    }
    let events = fs::read_to_string(trace).unwrap();
    assert_eq!(events.matches("unload").count(), 2);
    assert_eq!(events.matches("run").count(), 20);
}

#[test]
fn first_per_channel_stops_when_all_differ_but_default_stops_at_load() {
    let dir = support::TestDir::new("diff-stop");
    for (flag, steps) in [(false, 0), (true, 4)] {
        let trace = dir.0.join(flag.to_string());
        let mut cmd = staggered();
        cmd.env("RETROFLUX_TRACE", &trace)
            .args(["--compare", "system,video,audio"]);
        if flag {
            cmd.arg("--first-per-channel");
        }
        let out = check(&mut cmd, 1);
        assert!(out.contains("First difference at frame 0"), "{out}");
        assert_eq!(out.contains("video:"), flag, "{out}");
        assert!(!out.contains("Matched"), "{out}");
        let events = fs::read_to_string(trace).unwrap();
        assert_eq!(events.matches("run").count(), 2 * steps);
    }
}

#[test]
fn first_per_channel_requires_a_complete_match_and_propagates_late_errors() {
    let out = check(diff(pulse(), pulse()).arg("--first-per-channel"), 0);
    assert_eq!(out.trim(), "Matched 10 frames (video,audio,av)");

    for (scenario, channels, error) in [
        ("bad-unload", "av", "teardown"),
        ("short-pitch", "av,video", "worker at frame 1"),
    ] {
        let output = diff(pulse(), diagnostic())
            .env("RETROFLUX_SCENARIO", scenario)
            .args(["--first-per-channel", "--compare", channels])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(error),
            "{output:?}"
        );
        let out = String::from_utf8(output.stdout).unwrap();
        assert!(out.contains("First difference at frame 0"), "{out}");
        assert!(!out.contains("Matched"), "{out}");
    }
}

#[test]
fn first_per_channel_still_checks_memory_after_it_differs() {
    for (scenario, error) in [
        (
            "diff-null",
            "invalid system memory on reference and candidate at frame 2",
        ),
        (
            "diff-missing",
            "system unavailable on reference and candidate at frame 2",
        ),
    ] {
        let out = check(
            diff(diagnostic(), diagnostic())
                .env("RETROFLUX_SCENARIO", scenario)
                .args([
                    "--first-per-channel",
                    "--candidate-option",
                    "diagnostic_mode=second",
                    "--compare",
                    "system,av",
                ]),
            2,
        );
        assert!(out.contains(error), "{out}");
    }
}

#[test]
fn first_per_channel_does_not_claim_a_match_on_early_shutdown() {
    let output = diff(diagnostic(), diagnostic())
        .env("RETROFLUX_SCENARIO", "observe")
        .arg("--first-per-channel")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let out = String::from_utf8(output.stdout).unwrap();
    assert!(
        out.contains("Incomplete after frame 3 of 10 (video,audio,av)"),
        "{out}"
    );
    assert!(!out.contains("Matched"), "{out}");
}

#[test]
fn first_per_channel_replays_through_the_recording_end_and_groups_simultaneous_differences() {
    let dir = support::TestDir::new("diff-recording");
    let recording = dir.0.join("inputs.rfm");
    let mut frames = [[0u8; 40]; 3];
    frames[1][..2].copy_from_slice(&0x101u16.to_le_bytes());
    fs::write(&recording, legacy::recording(None, &frames)).unwrap();
    let out = check(
        diff(diagnostic(), diagnostic())
            .env("RETROFLUX_SCENARIO", "diff-channels")
            .args([
                "--first-per-channel",
                "--candidate-option",
                "diagnostic_mode=second",
                "--compare",
                "system,video,audio,av",
                "--replay-input",
            ])
            .arg(recording),
        1,
    );
    assert_eq!(out.matches("First difference at frame").count(), 2, "{out}");
    assert!(
        out.contains("frame 2 (reference vs candidate; joypad 0x0101)\n  video:"),
        "{out}"
    );
    assert!(out.contains("audio: sample 0 right: 0 vs -1"), "{out}");
    assert!(out.contains("Matched 3 frames (av)"), "{out}");
}

fn probe(dir: &Path, core: &Path, replay: &str, content: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.current_dir(dir)
        .args(["audio-probe", "--core"])
        .arg(core)
        .args(["--replay-input", replay, content]);
    cmd
}

#[test]
fn audio_probe_measures_replayed_samples_and_publishes_private_pcm_once() {
    use std::os::unix::fs::PermissionsExt;
    let dir = support::TestDir::new("audio-probe");
    let mut frames = [[0; 40]; 3];
    frames[1][0] = 1;
    fs::write(
        dir.0.join("test.rfm"),
        legacy::recording(Some(&[2]), &frames),
    )
    .unwrap();
    fs::write(dir.0.join("test.pulse"), [2]).unwrap();
    let mut cmd = probe(&dir.0, pulse(), "test.rfm", "test.pulse");
    cmd.args([
        "--pcm",
        "out.raw",
        "--frames",
        "2",
        "--set-option",
        "pulse_stride=2",
        "--firmware",
        "extra.bin=test.pulse",
    ]);
    let report: serde_json::Value = serde_json::from_str(&check(&mut cmd, 0)).unwrap();
    let path = dir.0.join("out.raw");
    let bytes = fs::read(&path).unwrap();
    assert_eq!(bytes.len(), 1600 * 4);
    assert_eq!(&bytes[..4], &[0, 8, 0, 248]);
    assert_eq!(&bytes[3200..3204], &[0, 248, 0, 8]);
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
    let channel = serde_json::json!({"rms": 2048.0, "dc": 0.0, "clip_min": 0, "clip_max": 0});
    assert_eq!(
        report,
        serde_json::json!({
            "frames": 2, "stereo_pairs": 1600, "sample_rate_hz": 48000.0,
            "first_active_step": 1, "pcm_blake3": blake3::hash(&bytes).to_string(),
            "left": channel, "right": channel,
        })
    );
    fs::write(&path, b"keep").unwrap();
    assert!(!cmd.output().unwrap().status.success());
    assert_eq!(fs::read(&path).unwrap(), b"keep");
}

#[test]
fn audio_probe_discards_partial_output_on_rate_change_or_content_mismatch() {
    let dir = support::TestDir::new("audio-errors");
    fs::write(
        dir.0.join("test.rfm"),
        legacy::recording(Some(&[1]), &[[0; 40]; 3]),
    )
    .unwrap();
    for (content, scenario, reason) in [
        (1, "observe-memory", "sample rate changed"),
        (2, "observe-memory", "different content"),
        (2, "save-bad-unload", "different content"),
        (1, "save-bad-unload", "teardown"),
    ] {
        fs::write(dir.0.join("test.diag"), [content]).unwrap();
        let output = probe(&dir.0, diagnostic(), "test.rfm", "test.diag")
            .env("RETROFLUX_SCENARIO", scenario)
            .args(["--pcm", "out.raw"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{output:?}"
        );
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    }
}

#[test]
fn audio_probe_uses_only_recorded_inputs_and_selected_layout() {
    use retroflux_recording::{ControllerLayout, Frame, Recording, content_id};
    let dir = support::TestDir::new("audio-layout");
    fs::write(dir.0.join("test.pulse"), [3]).unwrap();
    let mut recording = Recording::create_with_layout(
        &dir.0.join("test.rfr"),
        content_id(Some(&[3][..])).unwrap(),
        false,
        &ControllerLayout {
            reference: vec![],
            candidate: vec![(0, 999)],
        },
    )
    .unwrap();
    recording.push(Frame::default()).unwrap();
    recording.publish(1, |_| Ok(())).unwrap();
    let cmd = || probe(&dir.0, pulse(), "test.rfr", "test.pulse");
    let report: serde_json::Value = serde_json::from_str(&check(&mut cmd(), 0)).unwrap();
    assert_eq!(report["stereo_pairs"], 800);
    for (args, reason) in [
        (&["--candidate"][..], "device 999"),
        (&["--set-option", "bad=1"], "unknown core option"),
        (&["--press", "1:b"], "--press"),
    ] {
        let output = cmd().args(args).output().unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{output:?}"
        );
    }
}
