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

fn complete(summary: &str, report: &str) -> bool {
    let frames = format!("Frames: {FRAMES}");
    let video = format!("Video: {FRAMES} presentations");
    let output = format!("Output: {FRAMES} frames, 0 repeats, 0 stereo samples");
    summary.lines().any(|line| line == frames)
        && summary.lines().any(|line| line == video)
        && report.lines().any(|line| line.trim() == output)
}

#[test]
fn require_full_budget_and_no_repeats() {
    let summary = format!("Frames: {FRAMES}\nVideo: {FRAMES} presentations\n");
    let report = format!("  Output: {FRAMES} frames, 0 repeats, 0 stereo samples\n");
    assert!(complete(&summary, &report));
    assert!(!complete(&summary, ""));
    assert!(!complete(
        &summary,
        &report.replace("0 repeats", "1 repeats")
    ));
    assert!(!complete("Frames: 1\nVideo: 1 presentations\n", &report));
}

#[test]
#[ignore = "requires Linux EGL; run mise run hardware:bench"]
fn hardware_pipeline() {
    for (width, height) in [(640, 480), (1280, 960)] {
        let build = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let core = build.path().join("bench.so");
        build_fixture(&core, width, height);
        let mut command = Command::new(env!("CARGO_BIN_EXE_retroflux"));
        command
            .args(["run", "--headless", "--core"])
            .arg(&core)
            .args([
                "--hw-render",
                "glcore",
                "--no-save-ram",
                "--compatibility-report",
                "--frames",
            ])
            .arg(FRAMES.to_string());
        measure(&mut command, &format!("{width}x{height} headless"));
    }
}

fn measure(command: &mut Command, case: &str) {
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
        complete(&summary, report),
        "incomplete {case}: {summary}{report}"
    );
    let counts = format!("Transfer: 0 GPU frames, {FRAMES} readbacks,");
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
