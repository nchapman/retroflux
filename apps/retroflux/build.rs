fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("TARGET").as_deref() == Ok("aarch64-apple-darwin") {
        // Keep linking the preset compiler into the desktop binary without
        // faulting its relocation tables into every headless Pulse process.
        // Big Sur's dyld (832.7.1) handles native arm64 chained fixups.
        println!("cargo:rustc-link-arg-bin=retroflux=-Wl,-fixup_chains");
    }
}
