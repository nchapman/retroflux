//! Exercise the diagnostic observation protocol locally, without a reference frontend.
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use zip::{ZipWriter, write::SimpleFileOptions};

fn capture(library: &Path, scenario: &str, content: Option<&Path>) -> String {
    let dir = support::TestDir::new(scenario);
    let trace = dir.0.join("trace");
    let result = Command::new(env!("CARGO_BIN_EXE_retroflux"))
        .current_dir(&dir.0)
        .args(["run", "--headless", "--frames", "4", "--core"])
        .arg(library)
        .args(content)
        .env("RETROFLUX_SCENARIO", scenario)
        .env("RETROFLUX_TRACE", &trace)
        .output()
        .unwrap();
    if scenario == "observe-reject" {
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains("rejected the content"));
    } else if scenario == "observe-unnegotiated" {
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .contains("unavailable or unnegotiated duplicate frame"),
            "{result:?}"
        );
    } else {
        assert!(result.status.success(), "{scenario}: {result:?}");
        let summary = String::from_utf8(result.stdout).unwrap();
        assert!(summary.contains("Frames: 3\n"), "{summary}");
        assert!(summary.contains("Video: 3 presentations"), "{summary}");
    }
    fs::read_to_string(trace).unwrap()
}

#[test]
fn records_repeatable_negotiation_input_output_and_teardown() {
    let library = support::build_core("retroflux-test-core");
    let trace = capture(&library, "observe", None);
    // Fresh process and different directory names must yield the same observations.
    assert_eq!(trace, capture(&library, "observe", None));
    let mut lines = trace.lines();
    for event in [
        "metadata",
        "environment",
        "scenario version=1 name=observe",
        "define key=diagnostic_mode choices=first|second accepted=true",
        "option key=diagnostic_mode accepted=true value=first",
        "directory role=system accepted=true value=0",
        "directory role=save accepted=true value=1",
        "init",
        "register callback=video",
        "register callback=sample",
        "register callback=batch",
        "register callback=poll",
        "register callback=input",
        "load",
        "pixel requested=rgb565 accepted=true",
        "content mode=none loaded=true",
        "run frame=0",
        "poll",
        "input port=1 device=5 index=1 id=0 value=0",
        "input port=0 device=1 index=0 id=8 value=0",
        "audio submitted=2 consumed=2",
        "video format=rgb565 width=2 height=2 pitch=6 duplicate=false",
        "run frame=1",
        "can_dupe accepted=true supported=true",
        "video format=rgb565 width=2 height=2 pitch=6 duplicate=true",
        "run frame=2",
        "geometry width=1 height=2 aspect=1.5 accepted=true",
        "set_av width=3 height=1 max_width=3 max_height=2 aspect=0 fps=50 rate=44100 accepted=true",
        "video format=rgb565 width=3 height=1 pitch=6 duplicate=false",
        "shutdown accepted=true",
        "unload",
        "deinit",
    ] {
        assert!(
            lines.any(|line| line == event),
            "missing/out of order: {event}\n{trace}"
        );
    }
    assert_eq!(trace.lines().filter(|&line| line == "poll").count(), 3);
    assert_eq!(trace.matches("audio submitted=2 consumed=2").count(), 3);
}

#[test]
fn rejects_an_unnegotiated_repeat_on_the_next_step() {
    let library = support::build_core("retroflux-test-core");
    let trace = capture(&library, "observe-unnegotiated", None);
    assert!(!trace.contains("can_dupe"), "{trace}");
    let events: Vec<_> = trace
        .lines()
        .filter(|line| line.starts_with("run ") || line.starts_with("video "))
        .collect();
    assert_eq!(
        events,
        [
            "run frame=0",
            "video format=rgb565 width=2 height=2 pitch=6 duplicate=false",
            "run frame=1",
            "video format=rgb565 width=2 height=2 pitch=6 duplicate=true",
        ]
    );
}

#[test]
fn records_content_modes_and_balances_rejected_load() {
    let library = support::build_core("retroflux-test-core");
    let dir = support::TestDir::new("diagnostic-content");
    let path = dir.0.join("content.zip");
    let mut archive = ZipWriter::new(fs::File::create(&path).unwrap());
    archive
        .start_file("nested/test.diag", SimpleFileOptions::default())
        .unwrap();
    archive.write_all(b"test\0data").unwrap();
    archive.finish().unwrap();
    for mode in ["path", "memory"] {
        // The strict fixture opens the extracted file or checks the actual bytes.
        capture(&library, mode, Some(&path));
        let trace = capture(&library, &format!("observe-{mode}"), Some(&path));
        assert!(
            trace.contains(&format!("content mode={mode} loaded=true")),
            "{trace}"
        );
        assert!(!trace.contains("no_game"));
    }
    let trace = capture(&library, "observe-reject", None);
    assert!(
        trace.contains("content mode=none loaded=false\ndeinit\n"),
        "{trace}"
    );
    assert!(!trace.contains("unload") && !trace.contains("run frame="));
}
