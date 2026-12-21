fn main() {
    #[cfg(feature = "miyoo")]
    {
        // SDL 1.2 and SDL2 export many of the same symbols. Even when both
        // features are enabled, only the Mini binary should link this adapter.
        let source = "src/miyoo/sdl.c";
        println!("cargo:rerun-if-changed={source}");
        let mut build = cc::Build::new();
        if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("arm") {
            println!("cargo:rerun-if-changed=src/miyoo/gfx.c");
            build.file("src/miyoo/gfx.c");
        }
        build.file(source).cargo_metadata(false).compile("mini");
        let out = std::env::var("OUT_DIR").unwrap();
        println!("cargo:rustc-link-arg-bin=retroflux-miyoo={out}/libmini.a");
        println!("cargo:rustc-link-arg-bin=retroflux-miyoo=-lSDL");
    }
}
