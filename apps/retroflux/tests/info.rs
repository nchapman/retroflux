mod fixtures;
#[allow(dead_code)]
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::env;
use std::path::Path;
use std::process::{Command, Output};

use fixtures::fixture;

fn inspect(path: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_retroflux"))
        .args(["info", "--core"])
        .arg(path)
        .output()
        .expect("run retroflux info")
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

fn fails(path: &Path, expected: &str) -> String {
    let output = inspect(path);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(expected), "{stderr}");
    assert!(stderr.contains(&*path.to_string_lossy()), "{stderr}");
    stderr.into_owned()
}

#[test]
fn reads_metadata_without_calling_any_playback_exports() {
    let output = metadata(&fixture("COMPLETE"));
    assert_eq!(output, ["Fixture", "0.2", "1", "gb, gbc, dmg", "Yes", "No"]);
}

#[test]
fn reports_an_unspecified_core_version() {
    assert_eq!(metadata(&fixture("NO_VERSION"))[1], "unknown");
}

#[test]
fn accepts_an_absent_extension_list() {
    let output = metadata(&fixture("NO_EXTENSIONS"));
    assert_eq!(output[3], "");
}

#[cfg(unix)]
#[test]
fn unresolved_playback_import_is_rejected_at_load() {
    let stderr = fails(
        &fixture("UNRESOLVED_IMPORT"),
        "could not load native library",
    );
    assert!(stderr.contains("retroflux_missing_dependency"), "{stderr}");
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
            "v0.5.0-netlink c0d68b5",
            "1",
            "gb, gbc, dmg",
            "No",
            "No"
        ]
    );
}
