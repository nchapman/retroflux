use crate::support::sdk;
use std::env::{self, consts::DLL_SUFFIX};
use std::path::{Path, PathBuf};
use std::process::Command;

// Build against the public C header, not the frontend's generated Rust declarations.
pub fn fixture(variant: &str) -> PathBuf {
    let app = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(variant);
    std::fs::create_dir_all(&dir).unwrap();
    let destination = dir.join(format!("test core{DLL_SUFFIX}"));
    let include = sdk::root().join("crates/retroflux-libretro-sys");
    let source = app.join("tests/fixtures/inspection.c");
    let msvc = cfg!(target_env = "msvc");
    let compiler = env::var_os("CC").unwrap_or_else(|| if msvc { "cl" } else { "cc" }.into());
    let mut cmd = Command::new(compiler);
    cmd.current_dir(&dir);
    if msvc {
        cmd.args(["/nologo", "/LD", "/std:c11", "/I"])
            .arg(include)
            .arg(format!("/D{variant}"))
            .arg(source)
            .arg("/Fe:test core.dll");
    } else {
        if cfg!(target_os = "macos") && variant == "UNRESOLVED_IMPORT" {
            cmd.arg("-Wl,-undefined,dynamic_lookup");
        }
        cmd.arg(if cfg!(target_os = "macos") {
            "-dynamiclib"
        } else {
            "-shared"
        })
        .args(["-std=c11", "-fPIC", "-I"])
        .arg(include)
        .arg(format!("-D{variant}"))
        .arg(source)
        .arg("-o")
        .arg(&destination);
    }
    assert!(cmd.status().expect("compile C fixture").success());
    destination
}
