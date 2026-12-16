use std::env::{self, consts::DLL_SUFFIX};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn inspect(path: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_retroflux"))
        .args(["info", "--core"])
        .arg(path)
        .output()
        .expect("run retroflux info")
}

// Build against the public C header, not the frontend's generated Rust declarations.
fn fixture(variant: &str) -> PathBuf {
    let app = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(variant);
    std::fs::create_dir_all(&dir).unwrap();
    let destination = dir.join(format!("test core{DLL_SUFFIX}"));
    let include = app.join("../../crates/retroflux-libretro-sys");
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

fn metadata(path: &Path) -> Vec<String> {
    let output = inspect(path);
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| line.split_once(':').unwrap().1.trim().to_owned())
        .collect()
}

fn fails(path: &Path, expected: &str) {
    let output = inspect(path);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(expected), "{stderr}");
    assert!(stderr.contains(&*path.to_string_lossy()), "{stderr}");
}

#[test]
fn reads_metadata_without_calling_any_playback_exports() {
    let output = metadata(&fixture("COMPLETE"));
    assert_eq!(output, ["Fixture", "0.2", "1", "gb, gbc, dmg", "Yes", "No"]);
}

#[test]
fn accepts_an_absent_extension_list() {
    let output = metadata(&fixture("NO_EXTENSIONS"));
    assert_eq!(output[3], "");
}

#[test]
fn dropping_the_handle_does_not_allow_in_process_replacement() {
    use retroflux_libretro::{CoreError, LibretroCore};

    let path = fixture("LIFETIME");
    // SAFETY: This test builds the fixture from our C source against the pinned header.
    #[allow(unsafe_code)]
    let open = || unsafe { LibretroCore::open(&path) };
    let snapshot = {
        let core = open().unwrap();
        assert!(matches!(open(), Err(CoreError::AlreadyLoaded)));
        core.system_info().unwrap()
    };
    assert_eq!(snapshot.name, "Fixture");
    assert!(matches!(open(), Err(CoreError::AlreadyLoaded)));
}

#[test]
fn missing_export_names_the_symbol() {
    fails(&fixture("MISSING_RUN"), "missing required export retro_run");
}

#[test]
fn incompatible_api_is_rejected_before_metadata() {
    fails(
        &fixture("BAD_API"),
        "incompatible libretro API version 2 (expected 1)",
    );
}

#[test]
fn missing_name_is_diagnosed() {
    fails(&fixture("NULL_NAME"), "did not supply library_name");
}

#[test]
fn non_utf8_version_is_diagnosed() {
    fails(&fixture("BAD_VERSION"), "invalid UTF-8 in library_version");
}

#[test]
fn nonexistent_paths_and_invalid_binaries_are_distinct() {
    fails(
        Path::new("missing-core.dylib"),
        "could not resolve core path",
    );
    fails(Path::new("Cargo.toml"), "could not load native library");
}

#[test]
#[ignore = "run mise run gambatte:check to verify the binary before execution"]
fn gambatte() {
    let path = env::var_os("RETROFLUX_GAMBATTE").expect("use mise run gambatte:check");
    let output = metadata(Path::new(&path));
    assert_eq!(
        output,
        [
            "Gambatte",
            "v0.5.0-netlink c29be25",
            "1",
            "gb, gbc, dmg",
            "No",
            "No"
        ]
    );
}
