use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

/// Resolve the SDK selected by the player's lockfile, once per test binary.
pub fn root() -> &'static Path {
    static ROOT: LazyLock<PathBuf> = LazyLock::new(|| {
        let python = if cfg!(windows) { "python" } else { "python3" };
        let output = Command::new(python)
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .args(["-I", "-X", "utf8", "tools/sdk_root.py"])
            .output()
            .expect("run tools/sdk_root.py with Python 3");
        assert!(
            output.status.success(),
            "SDK discovery failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).expect("UTF-8 SDK path");
        let root = PathBuf::from(stdout.trim_end_matches(['\r', '\n']));
        assert!(
            root.is_absolute() && root.join("Cargo.toml").is_file(),
            "invalid SDK workspace: {root:?}"
        );
        root
    });
    &ROOT
}

// Some integration binaries only need the SDK's header directory.
#[allow(dead_code)]
pub fn compile_cdylib(
    target: &Path,
    package: &str,
    example: Option<&str>,
    release: bool,
) -> PathBuf {
    use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
    let mut build = Command::new(env!("CARGO"));
    build.current_dir(root());
    build
        .args(["build", "--locked", "-p", package, "--target-dir"])
        .arg(target);
    let mut output = if release {
        build.arg("--release");
        target.join("release")
    } else {
        target.join("debug")
    };
    if let Some(example) = example {
        build.args(["--example", example]);
        output.push("examples");
    } else {
        build.arg("--lib");
    }
    let status = build.status().expect("build local core");
    assert!(status.success(), "could not build {package}");
    let name = example.unwrap_or(package).replace('-', "_");
    output.join(format!("{DLL_PREFIX}{name}{DLL_SUFFIX}"))
}
