//! Names the hosts that we can generate code for, in one place.

use std::env::var;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(generates)");
    let arch = var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let os = var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target = var("TARGET").unwrap_or_default();
    let is_v7 = target.starts_with("armv7") || target.starts_with("thumbv7");
    // Some systems run these processors with another byte order or with
    // pointers of another size than our code expects.
    let is = |name: &str, value: &str| var(name).is_ok_and(|v| v == value);
    let bits = if arch == "arm" { "32" } else { "64" };
    let is_usual =
        is("CARGO_CFG_TARGET_ENDIAN", "little") && is("CARGO_CFG_TARGET_POINTER_WIDTH", bits);
    // iOS does not let applications generate code.
    let generates = match arch.as_str() {
        "aarch64" => matches!(os.as_str(), "linux" | "android" | "macos"),
        "x86_64" => matches!(os.as_str(), "linux" | "android" | "macos" | "windows"),
        // We need instructions that came with version 7.
        "arm" => is_v7 && matches!(os.as_str(), "linux" | "android"),
        _ => false,
    };
    if generates && is_usual {
        println!("cargo::rustc-cfg=generates");
    }
}
