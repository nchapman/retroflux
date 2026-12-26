use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Per-test files, including saves and traces, are removed even on unwind.
pub struct TestDir(pub PathBuf);

impl TestDir {
    pub fn new(prefix: &str) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let pid = std::process::id();
        for n in 0..100 {
            let path = root.join(format!("{prefix}-{pid}-{n}"));
            match std::fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("create test directory: {e}"),
            }
        }
        panic!("could not create a unique test directory");
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Build the actual cdylib even when testing just one application.
/// Use a separate target directory rather than guessing the outer Cargo profile.
pub fn build_core(package: &str) -> PathBuf {
    build_cdylib(package, None)
}

pub fn build_cdylib(package: &str, example: Option<&str>) -> PathBuf {
    build_cdylib_profile(package, example, false)
}

pub fn build_cdylib_profile(package: &str, example: Option<&str>, release: bool) -> PathBuf {
    // Even a fresh Cargo build can unlink and recreate the top-level cdylib
    // while another test is opening it. Build each fixture once per binary.
    use std::sync::{Arc, Mutex, OnceLock};
    type Fixture = (String, Option<String>, bool);
    type Build = Arc<OnceLock<PathBuf>>;
    static CORES: Mutex<std::collections::BTreeMap<Fixture, Build>> =
        Mutex::new(std::collections::BTreeMap::new());
    let key = (package.to_owned(), example.map(str::to_owned), release);
    let build = CORES.lock().unwrap().entry(key).or_default().clone();
    build
        .get_or_init(|| compile_cdylib(package, example, release))
        .clone()
}

fn compile_cdylib(package: &str, example: Option<&str>, release: bool) -> PathBuf {
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cores");
    let mut build = Command::new(env!("CARGO"));
    build
        .args(["build", "--locked", "-p", package, "--target-dir"])
        .arg(&target);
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
