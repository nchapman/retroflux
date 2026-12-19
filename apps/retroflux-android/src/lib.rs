//! The platform runs the event loop; the core never owns an Android window.

#[cfg(target_os = "android")]
mod activity;
#[cfg(any(target_os = "android", test))]
mod controls;
#[cfg(any(target_os = "android", test))]
mod playback;

// SAFETY: android-activity looks up this unique Rust-ABI entry point.
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    if let Err(error) = activity::run(app) {
        eprintln!("Retroflux: {error}");
    }
}
