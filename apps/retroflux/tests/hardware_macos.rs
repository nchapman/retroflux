//! A standalone test harness: AppKit requires winit on the process main thread.
#[cfg(target_os = "macos")]
#[path = "hardware/window.rs"]
mod window;

#[cfg(target_os = "macos")]
fn compiled_pulse_macos_vulkan() {
    window::isolated("compiled_pulse_macos_vulkan", "Pulse Vulkan", || {
        window::play(
            window::pulse(),
            retroflux_libretro::HardwareApi::Auto,
            window::Mode::Cpu,
            vec![window::SCANLINES.into()],
            30,
            false,
        );
    });
}

fn main() {
    #[cfg(target_os = "macos")]
    if std::env::args().any(|arg| arg == "--ignored")
        && std::env::args().any(|arg| arg == "compiled_pulse_macos_vulkan")
    {
        compiled_pulse_macos_vulkan();
    }
}
