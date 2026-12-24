//! Release CLI benchmark, not a timing assertion. See docs/hardware-bench.md.
use std::path::Path;
use std::process::Command;
use std::time::Instant;

const FRAMES: usize = 180;

fn build_fixture(core: &Path, width: u32, height: u32) {
    let status = Command::new("cc")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-std=c11", "-O2", "-fPIC", "-shared"])
        .arg(format!("-DWIDTH={width}"))
        .arg(format!("-DHEIGHT={height}"))
        .args([
            "-I../../crates/retroflux-libretro-sys",
            "../../tools/hardware-bench.c",
            "-o",
        ])
        .arg(core)
        .status()
        .expect("compile GL fixture with cc");
    assert!(status.success(), "failed to build GL fixture");
}

fn complete(summary: &str, report: &str, windowed: bool) -> bool {
    let frames = format!("Frames: {FRAMES}");
    let video = format!("Video: {FRAMES} presentations");
    let output = format!("Output: {FRAMES} frames, 0 repeats, 0 stereo samples");
    summary.lines().any(|line| line == frames)
        && summary.lines().any(|line| line == video)
        && report.lines().any(|line| line.trim() == output)
        && (!windowed
            || summary.lines().any(|line| {
                line.strip_prefix("Display: ")
                    .and_then(|s| s.strip_suffix(" frames presented"))
                    .and_then(|n| n.parse::<usize>().ok())
                    .is_some_and(|n| n > 0)
            }))
}

#[test]
fn require_full_budget_and_live_window_but_not_one_draw_per_step() {
    let summary = format!("Frames: {FRAMES}\nVideo: {FRAMES} presentations\n");
    let report = format!("  Output: {FRAMES} frames, 0 repeats, 0 stereo samples\n");
    assert!(complete(&summary, &report, false));
    assert!(!complete(&summary, &report, true));
    assert!(!complete(&summary, "", false));
    assert!(!complete(
        &summary,
        &report.replace("0 repeats", "1 repeats"),
        false
    ));
    assert!(!complete(
        "Frames: 1\nVideo: 1 presentations\n",
        &report,
        false
    ));
    let window = format!("{summary}Display: 42 frames presented\n");
    assert!(complete(&window, &report, true));
    assert!(!complete(&window.replace("42", "0"), &report, true));
}

#[test]
#[ignore = "requires a Wayland desktop and desktop EGL; run mise run hardware:check"]
fn ordinary_playback_keeps_hardware_composition_with_menu_and_shaders() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let core = dir.path().join("bench.so");
    build_fixture(&core, 640, 480);
    let effect =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/shaders/scanlines.wgsl");
    let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
        .current_dir(dir.path())
        .args(["run", "--core"])
        .arg(core)
        .args(["--game-menu", "--shader"])
        .arg(&effect)
        .arg("--shader")
        .arg(&effect)
        .args([
            "--no-save-ram",
            "--no-gamepads",
            "--mute",
            "--frames",
            "12",
            "--compatibility-report",
        ])
        .output()
        .unwrap();
    let summary = String::from_utf8_lossy(&output.stdout);
    let report = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{summary} {report}");
    assert!(
        summary.contains("Native present call") && !summary.contains("Display: 0 frames"),
        "{summary}"
    );
    assert!(
        report.contains("Transfer: 12 GPU frames, 0 readbacks"),
        "{report}"
    );
}

#[test]
#[ignore = "requires Linux EGL and opens native windows; run mise run hardware:bench"]
fn hardware_pipeline() {
    let modes: &[&str] = match std::env::var("RETROFLUX_BENCH_MODE").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("all") => &["headless", "cpu", "gpu"],
        Ok("cpu") => &["headless", "cpu"],
        Ok("headless") => &["headless"],
        Ok("auto") => &["auto"],
        _ => panic!("RETROFLUX_BENCH_MODE must be all, cpu, auto or headless"),
    };
    let shader = std::env::var_os("RETROFLUX_BENCH_SHADER");
    for (width, height) in [(640, 480), (1280, 960)] {
        let build = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let core = build.path().join("bench.so");
        build_fixture(&core, width, height);
        for &mode in modes {
            let mut command = Command::new(env!("CARGO_BIN_EXE_retroflux"));
            command
                .args(["run", "--core"])
                .arg(&core)
                .args([
                    "--hw-render",
                    "glcore",
                    "--no-save-ram",
                    "--compatibility-report",
                    "--frames",
                ])
                .arg(FRAMES.to_string());
            let case = format!("{width}x{height} {mode}");
            if mode == "headless" {
                command.arg("--headless");
                measure(&mut command, &case, false);
            } else {
                command.args(["--mute", "--no-gamepads"]);
                if mode != "auto" {
                    command.args(["--video-transfer", mode]);
                }
                measure(&mut command, &case, true);
                if let Some(shader) = &shader {
                    command.arg("--shader").arg(shader);
                    measure(&mut command, &format!("{case} + shader"), true);
                }
            }
        }
    }
}

fn measure(command: &mut Command, case: &str, windowed: bool) {
    let work = tempfile::tempdir().unwrap();
    command.current_dir(work.path());
    let start = Instant::now();
    let output = command.output().expect("launch release frontend");
    let seconds = start.elapsed().as_secs_f64();
    let summary = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let report = stderr
        .split_once("Compatibility report")
        .map_or("", |(_, text)| text);
    assert!(output.status.success(), "{case}: {stderr}");
    assert!(
        complete(&summary, report, windowed),
        "incomplete {case}: {summary}{report}"
    );
    if case.contains(" auto") {
        assert!(
            summary.contains("Native present call"),
            "not a same-device run: {summary}"
        );
    }
    let counts = if case.contains(" gpu") || case.contains(" auto") {
        format!("Transfer: {FRAMES} GPU frames, 0 readbacks,")
    } else {
        format!("Transfer: 0 GPU frames, {FRAMES} readbacks,")
    };
    assert!(
        report.contains(&counts),
        "unexpected transfer for {case}: {report}"
    );
    println!(
        "{case}: {seconds:.3} s wall, {:.3} ms/core frame",
        seconds * 1000.0 / FRAMES as f64
    );
    print!("{summary}");
    for line in report.lines().map(str::trim) {
        if line.starts_with("Output:")
            || line.starts_with("Hardware:")
            || line.starts_with("Transfer:")
        {
            println!("{line}");
        }
    }
}
