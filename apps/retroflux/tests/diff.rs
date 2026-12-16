#![cfg(unix)]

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
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux"));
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
