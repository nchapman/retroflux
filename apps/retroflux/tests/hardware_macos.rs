//! A standalone test harness: AppKit requires winit on the process main thread.
#[cfg(target_os = "macos")]
#[path = "../../../tests/support/sdk.rs"]
mod sdk;
#[cfg(target_os = "macos")]
#[path = "hardware/window.rs"]
mod window;

#[cfg(target_os = "macos")]
fn compiled_pulse(test: &str, api: retroflux_libretro::HardwareApi) {
    let mode = if api == retroflux_libretro::HardwareApi::Auto {
        window::isolated(test, "Pulse Vulkan without a shared GPU", || {
            window::play(
                window::pulse(),
                api,
                window::Mode::Cpu,
                window::Effects::Wgsl(vec![window::SCANLINES.into()]),
                30,
                false,
            );
        });
        window::Mode::Auto
    } else {
        window::Mode::Gpu
    };
    let preset = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/shaders/scanlines.slangp");
    for (case, effects) in [
        (
            "Pulse Metal WGSL",
            window::Effects::Wgsl(vec![window::SCANLINES.into()]),
        ),
        (
            "Pulse Metal scanlines.slangp",
            window::Effects::Preset(preset.clone()),
        ),
        (
            "Pulse Metal scanlines.glslp",
            window::Effects::Preset(preset.with_extension("glslp")),
        ),
    ] {
        window::isolated(test, case, || {
            window::play(window::pulse(), api, mode, effects, 30, false);
        });
    }
}

#[cfg(target_os = "macos")]
fn vulkan_benchmark(test: &str, mode: window::Mode) {
    for factor in [1, 4, 8] {
        let (width, height) = (320 * factor, 240 * factor);
        for shader in [false, true] {
            let case = format!("Vulkan {width}x{height} scanlines={shader}");
            window::isolated(test, &case, || {
                let build = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
                let core = build.path().join("bench.dylib");
                let status = std::process::Command::new("cc")
                    .current_dir(env!("CARGO_MANIFEST_DIR"))
                    .args(["-std=c11", "-O2", "-dynamiclib"])
                    .arg(format!("-DWIDTH={width}"))
                    .arg(format!("-DHEIGHT={height}"))
                    .arg("-I")
                    .arg(sdk::root().join("crates/retroflux-libretro-sys"))
                    .args(["../../tools/vulkan-bench.c", "-o"])
                    .arg(&core)
                    .status()
                    .expect("compile Vulkan fixture with cc");
                assert!(
                    status.success(),
                    "check Vulkan and libretro_vulkan.h include paths"
                );
                let effects = if shader {
                    vec![window::SCANLINES.into()]
                } else {
                    vec![]
                };
                // hardware-timing.h measures 180 intervals after 30 warmup frames.
                window::play(
                    core,
                    retroflux_libretro::HardwareApi::Auto,
                    mode,
                    window::Effects::Wgsl(effects),
                    210,
                    false,
                );
            });
        }
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    if std::env::args().any(|arg| arg == "--ignored") {
        let mut names = std::env::args().skip(1).filter(|arg| !arg.starts_with('-'));
        let name = names.next();
        assert!(
            names.next().is_none(),
            "select exactly one macOS graphics test"
        );
        match name.as_deref() {
            Some(test @ "compiled_pulse_macos_vulkan") => {
                compiled_pulse(test, retroflux_libretro::HardwareApi::Auto)
            }
            Some(test @ "compiled_pulse_macos_gl") => {
                compiled_pulse(test, retroflux_libretro::HardwareApi::GlCore)
            }
            Some(test @ "vulkan_readback_baseline") => vulkan_benchmark(test, window::Mode::Cpu),
            Some(test @ "vulkan_metal") => vulkan_benchmark(test, window::Mode::Gpu),
            _ => panic!("missing or unknown macOS graphics test: {name:?}"),
        }
    }
}
