fn main() {
    let headers = "../retroflux-libretro-sys";
    println!("cargo::rerun-if-changed={headers}/libretro.h");
    println!("cargo::rerun-if-changed=src/loader/log.c");
    cc::Build::new()
        .std("c11")
        .include(headers)
        .file("src/loader/log.c")
        .compile("retroflux_log");
}
