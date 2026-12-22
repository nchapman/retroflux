#[path = "../../../tests/support/mod.rs"]
mod support;

use std::process::Command;

#[test]
fn a_video_only_core_preserves_its_zero_sample_rate() {
    let dir = support::TestDir::new("silent");
    let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
        .current_dir(&dir.0)
        .args(["run", "--headless", "--frames", "3", "--core"])
        .arg(support::build_core("retroflux-test-core"))
        .env("RETROFLUX_SCENARIO", "silent")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let summary = String::from_utf8(output.stdout).unwrap();
    assert!(summary.contains("Video: 3 presentations"), "{summary}");
    assert!(summary.contains("Audio: 0 stereo frames"), "{summary}");
    assert!(summary.contains("fps, 0 Hz"), "{summary}");
}
