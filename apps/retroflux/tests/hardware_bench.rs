//! Headless CLI benchmark and shared frontend presentation gates. See docs/hardware-bench.md.
#[path = "../../../tests/support/sdk.rs"]
mod sdk;
#[cfg(target_os = "linux")]
#[path = "hardware/window.rs"]
mod window;
#[cfg(target_os = "linux")]
use retroflux_libretro::HardwareApi;
use std::path::Path;
use std::process::Command;
use std::time::Instant;
#[cfg(target_os = "linux")]
use window::{Mode, isolated, play, pulse};

const FRAMES: usize = 180;

fn build_fixture(core: &Path, width: u32, height: u32) {
    let status = Command::new("cc")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-std=c11", "-O2", "-fPIC", "-shared"])
        .arg(format!("-DWIDTH={width}"))
        .arg(format!("-DHEIGHT={height}"))
        .arg("-I")
        .arg(sdk::root().join("crates/retroflux-libretro-sys"))
        .args(["../../tools/hardware-bench.c", "-o"])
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
    #[cfg(target_os = "linux")]
    {
        let modes: &[Mode] = match std::env::var("RETROFLUX_BENCH_MODE").as_deref() {
            Err(std::env::VarError::NotPresent) | Ok("all") => &[Mode::Cpu, Mode::Gpu],
            Ok("cpu") => &[Mode::Cpu],
            Ok("headless") => &[],
            Ok("auto") => &[Mode::Native],
            _ => panic!("RETROFLUX_BENCH_MODE must be all, cpu, auto or headless"),
        };
        if !window::is_child() && modes != [Mode::Native] {
            headless();
        }
        windowed(modes);
    }
    #[cfg(not(target_os = "linux"))]
    headless();
}

fn headless() {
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

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires Linux Wayland and the trusted Pulse export; run mise run sdk:graphics"]
fn compiled_pulse_desktop() {
    for api in [HardwareApi::GlCore, HardwareApi::Vulkan] {
        for mode in [Mode::Native, Mode::Gpu, Mode::Cpu] {
            let case = format!("Pulse {api:?} {mode:?}");
            isolated("compiled_pulse_desktop", &case, || {
                play(pulse(), api, mode, vec![], 30, false);
            });
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires Linux Wayland and GLES-only Pulse; run mise run sdk:graphics:gles"]
fn compiled_pulse_linux_gles() {
    isolated("compiled_pulse_linux_gles", "Pulse GLES", || {
        play(
            pulse(),
            HardwareApi::Auto,
            Mode::Cpu,
            vec![window::SCANLINES.into()],
            30,
            false,
        );
    });
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires desktop EGL and Wayland; run mise run hardware:check"]
fn ordinary_playback_offscreen() {
    isolated(
        "ordinary_playback_offscreen",
        "GL offscreen fallback",
        || {
            let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
            let core = dir.path().join("bench.so");
            build_fixture(&core, 64, 48);
            play(core, HardwareApi::GlCore, Mode::Fallback, vec![], 30, false);
        },
    );
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires desktop EGL and Wayland; run mise run hardware:check"]
fn ordinary_playback_paused() {
    isolated("ordinary_playback_paused", "GL paused menu", || {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let core = dir.path().join("bench.so");
        build_fixture(&core, 64, 48);
        let black = "fn effect(uv: vec2f) -> vec4f { return vec4f(0., 0., 0., 1.); }";
        play(
            core,
            HardwareApi::Auto,
            Mode::Native,
            vec![window::SCANLINES.into(), black.into()],
            30,
            true,
        );
    });
}

#[cfg(target_os = "linux")]
fn windowed(modes: &[Mode]) {
    let shader = std::env::var_os("RETROFLUX_BENCH_SHADER");
    for (width, height) in [(640, 480), (1280, 960)] {
        for &mode in modes {
            for effect in std::iter::once(None).chain(shader.as_ref().map(Some)) {
                let suffix = if effect.is_some() { " + shader" } else { "" };
                let case = format!("{width}x{height} {mode:?}{suffix}");
                isolated("hardware_pipeline", &case, || {
                    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
                    let core = dir.path().join("bench.so");
                    build_fixture(&core, width, height);
                    let effects = effect
                        .into_iter()
                        .map(|path| std::fs::read_to_string(path).unwrap())
                        .collect();
                    // tools/hardware-timing.h measures 180 intervals after 30 warmup frames.
                    play(core, HardwareApi::GlCore, mode, effects, FRAMES + 30, false);
                });
            }
        }
    }
}
