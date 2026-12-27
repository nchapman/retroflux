#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::LazyLock;

static CORE: LazyLock<PathBuf> = LazyLock::new(|| support::build_core("retroflux-test-core"));
const REPORT: &str = "--compatibility-report";
const TITLE: &str = "Compatibility report";

struct Run {
    stdout: String,
    stderr: String,
    trace: String,
}

fn run(scenario: &str, args: &[&str], code: i32) -> Run {
    let dir = support::TestDir::new("report");
    let trace = dir.0.join("events");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux"));
    cmd.current_dir(&dir.0)
        .args(["run", "--headless", "--core"])
        .arg(&*CORE)
        .args(args)
        .env("RETROFLUX_SCENARIO", scenario)
        .env("RETROFLUX_TRACE", &trace);
    if !args.contains(&"--list-controllers") {
        cmd.args(["--frames", "3"]);
    }
    if scenario == "gl-core" {
        // Test readback and repeats even on a software-only macOS runner.
        cmd.env("RETROFLUX_ALLOW_SOFTWARE_GPU", "1");
    }
    if scenario == "save-rtc" {
        fs::write(dir.0.join("game.diag"), b"game").unwrap();
        cmd.arg("game.diag");
    }
    let result = cmd.output().unwrap();
    assert_eq!(
        result.status.code(),
        Some(code),
        "{scenario} {args:?}: {result:?}"
    );
    Run {
        stdout: String::from_utf8(result.stdout).unwrap(),
        stderr: String::from_utf8(result.stderr).unwrap(),
        trace: fs::read_to_string(trace).unwrap(),
    }
}

#[cfg(target_os = "macos")]
#[test]
fn offscreen_gl_headless_presents_the_repeat() {
    let Run { stdout, stderr, .. } = run("gl-core", &[REPORT, "--hw-render", "glcore"], 0);
    assert!(
        stdout.contains("Frames: 3\nVideo: 3 presentations"),
        "{stdout}"
    );
    assert!(stderr.contains("Output: 2 frames, 1 repeats"), "{stderr}");
    assert!(
        stderr.contains("Transfer: 0 GPU frames, 2 readbacks,"),
        "{stderr}"
    );
    let count = run("gl-core", &["--hw-render", "glcore"], 0);
    assert_eq!(count.stdout, stdout);
}

#[cfg(target_os = "macos")]
#[test]
fn offscreen_gl_rejects_43_instead_of_downgrading() {
    let Run { stderr, trace, .. } = run("gl-core-43", &[REPORT], 1);
    assert!(
        stderr.contains("SET_HW_RENDER (0xe): true=0 false=1"),
        "{stderr}"
    );
    assert!(trace.ends_with("load\naccepted=false\ndeinit\n"), "{trace}");
}

#[test]
fn report_counts_negotiation_and_output_through_shutdown() {
    let Run {
        stdout,
        stderr,
        trace,
    } = run("capabilities", &[REPORT], 0);
    assert!(stdout.contains("Frames: 3"), "{stdout}");
    assert!(!stdout.contains(TITLE));
    assert_eq!(stderr.matches(TITLE).count(), 1, "{stderr}");
    assert!(
        stderr
            .lines()
            .any(|line| line == "[core INFO] Test Pad id=257"),
        "{stderr}"
    );
    let (_, report) = stderr.split_once(TITLE).unwrap();
    for evidence in [
        "SET_INPUT_DESCRIPTORS (0xb): true=1 false=0",
        "SET_CONTROLLER_INFO (0x23): true=1 false=0",
        "GET_LOG_INTERFACE (0x1b): true=1 false=0",
        "GET_LANGUAGE (0x27): true=1 false=0",
        "GET_INPUT_MAX_USERS (0x3d): true=1 false=0",
        "GET_AUDIO_VIDEO_ENABLE (0x1002f): true=1 false=0",
        "GET_INPUT_BITMASKS (0x10033): true=1 false=0",
        "GET_THROTTLE_STATE (0x10047): true=3 false=0",
        "GET_EXECUTION_PHASE (0x1006a): true=3 false=0",
        "GET_TARGET_SAMPLE_RATE (0x10051): true=0 false=3",
        "SET_FRAME_TIME_CALLBACK (0x15): true=2 false=0",
        "SET_AUDIO_BUFFER_STATUS_CALLBACK (0x3e): true=2 false=0",
        "UNKNOWN (0x7fff): true=0 false=1",
        "Last AV: 3x1 Xrgb1555, 50 fps, 44100 Hz",
        "Output: 2 frames, 1 repeats, 6 stereo samples",
        "Input: 3 polls, 9 queries, 3 joypad masks",
        "Registrations: 1 options, 1 input descriptors, 1 controller choices",
    ] {
        assert!(
            report.lines().any(|line| line.trim() == evidence),
            "{evidence}: {report}"
        );
    }
    for payload in ["Test Pad", "Test Button", "diagnostic_mode", ".retroflux"] {
        assert!(!report.contains(payload), "{report}");
    }

    // Headless steps are unblocked and retained even after the core changes AV.
    // Neither the initial nor updated source rate is an output device.
    assert_eq!(
        trace
            .lines()
            .filter(|line| line.starts_with("throttle "))
            .collect::<Vec<_>>(),
        ["throttle mode=6 rate=0 phase=0 output=false target=0"; 3],
    );

    // Each notification precedes its run, independently of their relative order.
    // Both are unregistered during the second run.
    for (prefix, event) in [
        ("frame-time ", "frame-time usec=16666"),
        ("buffer ", "buffer active=false occupancy=0 underrun=false"),
    ] {
        let events = trace
            .lines()
            .filter(|line| *line == "run" || line.starts_with(prefix));
        assert_eq!(
            events.collect::<Vec<_>>(),
            [event, "run", event, "run", "run"],
            "{trace}"
        );
    }
}

#[test]
fn initial_null_video_does_not_count_as_output() {
    let result = run("initial-null", &[REPORT], 0);
    assert!(
        result
            .stderr
            .contains("Output: 1 frames, 0 repeats, 0 stereo samples")
    );
    assert!(result.stderr.contains("Input: 3 polls"));
}

#[test]
fn report_includes_observed_persistence_sizes() {
    let battery = run("save-rtc", &[REPORT], 0).stderr;
    assert!(battery.contains("Save RAM: 4 bytes"), "{battery}");
    assert!(battery.contains("RTC: 2 bytes"), "{battery}");
    assert!(!battery.contains("State:"));
    let state = run("observe", &[REPORT, "--save-state", "0"], 0).stderr;
    assert!(state.contains("State: 4 bytes"), "{state}");
    assert!(!state.contains("Save RAM:") && !state.contains("RTC:"));
}

#[test]
fn report_preserves_startup_failure_and_partial_evidence() {
    let result = run("reject-load", &[REPORT], 1);
    let stderr = result.stderr;
    assert_eq!(stderr.matches(TITLE).count(), 1, "{stderr}");
    assert!(
        stderr.contains("rejected the content in retro_load_game"),
        "{stderr}"
    );
    assert!(stderr.contains("SET_PERFORMANCE_LEVEL (0x8): true=1 false=0"));
    assert!(stderr.contains("Output: 0 frames, 0 repeats, 0 stereo samples"));
    assert!(!stderr.contains("Last AV:"));
    assert!(result.trace.ends_with("load\ndeinit\n"));
}

#[test]
fn report_is_opt_in() {
    let result = run("capabilities", &[], 0);
    assert!(!result.stdout.contains(TITLE) && !result.stderr.contains(TITLE));
    assert!(result.stderr.contains("[core INFO] Test Pad id=257"));
}

#[test]
fn controller_listing_does_not_step() {
    let result = run("capabilities", &["--list-controllers"], 0);
    for label in ["Player 1", "257", "Test Pad", "Test Button"] {
        assert!(result.stdout.contains(label), "{}", result.stdout);
    }
    assert!(!result.trace.lines().any(|line| line == "run"));
}

#[test]
fn advertised_joypads_are_initialized_once_between_load_and_first_run() {
    for (args, first, third) in [
        (&[][..], 1, 0),
        (&["--controller", "1=0", "--controller", "3=1"][..], 0, 1),
        (&["--controller", "1=257"][..], 257, 0),
    ] {
        let result = run("four-pads", args, 0);
        let events: Vec<_> = result
            .trace
            .lines()
            .filter(|line| matches!(*line, "load" | "run") || line.starts_with("controller "))
            .collect();
        assert_eq!(
            events,
            [
                "load",
                &format!("controller port=0 device={first}"),
                "controller port=1 device=0",
                &format!("controller port=2 device={third}"),
                "controller port=3 device=0",
                "run",
                "run",
                "run",
            ]
        );
    }
}

#[test]
fn inspection_special_devices_and_recordings_keep_core_defaults() {
    for (scenario, args) in [
        ("four-pads", &["--list-controllers"][..]),
        ("capabilities", &[][..]),
        ("observe", &[][..]),
        ("four-pads", &["--record-input", "test.rfr"][..]),
    ] {
        let result = run(scenario, args, 0);
        assert!(!result.trace.contains("controller "), "{}", result.trace);
    }
}

#[test]
fn connecting_controllers_does_not_signal_a_core_option_change() {
    let result = run("flycast-pad", &[], 0);
    assert!(result.trace.contains("controller port=0 device=1"));
    let updates: Vec<_> = result
        .trace
        .lines()
        .filter(|s| s.starts_with("expansion "))
        .collect();
    assert_eq!(updates, ["expansion refresh=false"; 3]);
}

#[test]
fn controller_selection_preserves_subclass_and_rejects_unlisted_id() {
    let selected = run("capabilities", &["--controller", "1=257"], 0);
    let (startup, _) = selected.trace.split_once("\nrun\n").unwrap();
    assert!(
        startup
            .lines()
            .any(|line| line == "controller port=0 device=257"),
        "{startup}"
    );

    let invalid = run("capabilities", &["--controller", "1=513"], 1);
    assert!(
        invalid.stderr.contains("--controller 1=513"),
        "{}",
        invalid.stderr
    );
    assert!(
        !invalid
            .trace
            .lines()
            .any(|line| line.starts_with("controller ") || line == "run")
    );
    assert!(invalid.trace.ends_with("unload\ndeinit\n"));
}

#[test]
fn button_labels_do_not_authorize_manual_controller_selection() {
    for choice in ["1=1", "2=0"] {
        let result = run("descriptor-pads", &["--controller", choice], 1);
        assert!(result.stderr.contains("is unavailable on port"));
        assert!(!result.trace.contains("controller "));
    }
}

#[test]
fn replay_selects_only_the_recorded_devices_before_the_first_step() {
    use retroflux_recording::{Frame, Recording, content_id};
    let dir = support::TestDir::new("controller-replay");
    for single_pad in [false, true] {
        let path = dir.0.join(format!("{single_pad}.rfr"));
        let id = content_id(None::<&[u8]>).unwrap();
        let mut writer = Recording::create_with_controllers(&path, id, single_pad).unwrap();
        writer.push(Frame::default()).unwrap();
        writer.publish(1, |_| Ok(())).unwrap();
        let args = ["--replay-input", path.to_str().unwrap()];
        for scenario in ["four-pads", "descriptor-pads"] {
            let result = run(scenario, &args, 0);
            let events: Vec<_> = result
                .trace
                .lines()
                .filter(|line| matches!(*line, "load" | "run") || line.starts_with("controller "))
                .collect();
            if single_pad {
                assert_eq!(
                    events,
                    [
                        "load",
                        "controller port=0 device=1",
                        "controller port=1 device=0",
                        "run"
                    ]
                );
            } else {
                assert_eq!(events, ["load", "run"]);
            }
        }
        if single_pad {
            let unsupported = run("capabilities", &args, 1);
            assert!(!unsupported.trace.lines().any(|line| line == "run"));
        }
    }
}
