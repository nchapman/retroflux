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

#[test]
#[ignore = "requires a GPU, window and audio device; run mise run audio:check"]
fn pulse_reaches_the_device_without_changing_the_source_budget() {
    let dir = support::TestDir::new("audio");
    let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
        .current_dir(&dir.0)
        .args(["run", "--volume", "0", "--frames", "180", "--core"])
        .arg(support::build_core("retroflux-pulse-libretro"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let summary = String::from_utf8(output.stdout).unwrap();
    assert!(summary.contains("Audio: 144000 stereo frames"), "{summary}");
    let device = summary
        .lines()
        .find(|line| line.starts_with("Output: "))
        .unwrap_or_else(|| panic!("{summary}\n{}", String::from_utf8_lossy(&output.stderr)));
    println!("{device}");
    let mut fields = device.split_whitespace();
    let rate = fields.nth(1).unwrap().parse::<usize>().unwrap();
    let played = fields.nth(1).unwrap().parse::<usize>().unwrap();
    assert!(played > rate * 2 && played <= rate * 4, "{summary}");
}
