#[path = "../../../tests/support/mod.rs"]
mod support;

use std::process::Command;

fn diagnostic(scenario: &str, frames: &str) -> (std::process::Output, String) {
    let dir = support::TestDir::new("worker");
    let trace = dir.0.join("events");
    let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
        .current_dir(&dir.0)
        .args([
            "run",
            "--mute",
            "--no-gamepads",
            "--frames",
            frames,
            "--core",
        ])
        .arg(support::build_core("retroflux-test-core"))
        .env("RETROFLUX_SCENARIO", scenario)
        .env("RETROFLUX_TRACE", &trace)
        .output()
        .unwrap();
    (output, std::fs::read_to_string(trace).unwrap())
}

#[test]
fn zero_budget_and_failed_worker_initialization_close_without_a_display() {
    for (scenario, frames, code) in [("observe", "0", 0), ("invalid-av", "1", 1)] {
        let (output, events) = diagnostic(scenario, frames);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert!(!events.contains("run\n"), "{events}");
        assert!(events.contains("unload\ndeinit\n"), "{events}");
    }
}

#[test]
#[ignore = "opens a native window; run mise run video:check"]
fn failed_first_step_wakes_the_window_and_closes_the_session() {
    let (output, events) = diagnostic("short-pitch", "60");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("invalid or oversized video buffer"),
        "{output:?}"
    );
    assert!(events.contains("run\nunload\ndeinit\n"), "{events}");
}

#[test]
#[ignore = "opens native windows; run mise run video:check"]
fn record_and_replay_a_windowed_session_without_a_replay_budget() {
    let dir = support::TestDir::new("windowed-recording");
    let pulse = support::build_core("retroflux-pulse-libretro");
    for flags in [
        &["--record-input", "route.rfr", "--frames", "20"][..],
        &["--replay-input", "route.rfr"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .current_dir(&dir.0)
            .args(["run", "--mute", "--no-gamepads", "--core"])
            .arg(&pulse)
            .args(flags)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.contains("Frames: 20\n"), "{text}");
    }
}

#[test]
#[ignore = "opens native windows; run mise run video:check"]
fn present_until_budget_or_core_shutdown() {
    for (package, flags, frames, av) in [
        (
            "retroflux-pulse-libretro",
            &["--integer-scale"][..],
            60,
            "16x8 at 60 fps",
        ),
        ("retroflux-test-core", &[], 3, "3x1 at 50 fps"),
    ] {
        let dir = support::TestDir::new("windowed");
        let trace = dir.0.join("events");
        let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .current_dir(&dir.0)
            .args(["run", "--mute", "--frames", "60", "--core"])
            .arg(support::build_core(package))
            .args(flags)
            .env("RETROFLUX_SCENARIO", "observe")
            .env("RETROFLUX_TRACE", &trace)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let summary = String::from_utf8(output.stdout).unwrap();
        assert!(
            summary.contains(&format!("Frames: {frames}\n")),
            "{summary}"
        );
        assert!(
            summary.contains(&format!("Video: {frames} presentations")),
            "{summary}"
        );
        assert!(summary.contains(av), "{summary}");
        assert!(
            summary.contains("Presentation: ") && summary.contains(" distinct publications"),
            "{summary}"
        );
        assert!(
            summary.contains("sample to call ") && summary.contains("publication to call "),
            "{summary}"
        );
        assert!(
            summary.contains(&format!("/{frames} normal steps over budget")),
            "{summary}"
        );
        assert!(
            summary.contains(&format!("Recent {frames} steps (p50/p95/p99 ms)")),
            "{summary}"
        );
        // Exposure and occlusion can change the number of redraws independently.
        assert!(
            summary.contains("Display: ") && !summary.contains("Display: 0 "),
            "{summary}"
        );
        if package == "retroflux-test-core" {
            let events = std::fs::read_to_string(trace).unwrap();
            assert!(events.contains("unload\ndeinit\n"), "{events}");
        }
    }
}
