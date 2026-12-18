#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Output};

fn lab(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_retroflux-lab"))
        .current_dir(dir)
        .env("PATH", "")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn creates_an_independent_project_without_running_tools() {
    let temp = tempfile::tempdir().unwrap();
    let output = lab(
        temp.path(),
        &[
            "new",
            "test-port2",
            "--system",
            "Test System (Gen 2)",
            "--reference",
            "Ref-v1.2",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let root = temp.path().join("test-port2");
    let read = |path: &str| fs::read_to_string(root.join(path)).unwrap();
    let project = read("retroflux.toml");
    assert!(project.contains("# name = \"Ref-v1.2\""));
    let config: toml::Table = toml::from_str(&project).unwrap();
    assert_eq!(config.len(), 2);
    assert_eq!(config["version"].as_integer(), Some(1));
    assert_eq!(config["project"]["name"].as_str(), Some("test-port2"));
    assert_eq!(
        config["project"]["system"].as_str(),
        Some("Test System (Gen 2)")
    );
    let local: toml::Table = toml::from_str(&read("retroflux.local.example.toml")).unwrap();
    assert_eq!(
        local["paths"]["candidate"].as_str(),
        Some("target/debug/libtest_port2_libretro.dylib")
    );
    assert!(read(".gitignore").contains("retroflux.local.toml"));
    let manifest = read("Cargo.toml");
    assert!(manifest.contains("[workspace]"));
    assert!(manifest.contains("7025ff9e1f1c4a9f45f9055a5efcb306a0f81dcd"));
    assert!(!manifest.contains("license ="));
    assert!(read("libretro/src/lib.rs").contains("export_core!"));
    assert!(read("tests/headless.rs").contains("native_test_port2"));
    for path in [".git", "target", "retroflux.local.toml"] {
        assert!(!root.join(path).exists());
    }
    let list = lab(&root, &["suite", "list"]);
    assert!(list.status.success(), "{list:?}");
}

// Check SDK drift without fetching the public Git pin or depending on mise.
#[test]
fn generated_workspace_builds_and_tests_against_this_checkout() {
    let temp = tempfile::tempdir().unwrap();
    assert!(lab(temp.path(), &["new", "test-port"]).status.success());
    let root = temp.path().join("test-port");
    let manifest = root.join("Cargo.toml");
    let mut data: toml::Table = toml::from_str(&fs::read_to_string(&manifest).unwrap()).unwrap();
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates")
        .canonicalize()
        .unwrap();
    for (name, spec) in data["workspace"]["dependencies"].as_table_mut().unwrap() {
        let fields = spec.as_table_mut().unwrap();
        fields.remove("git");
        fields.remove("rev");
        fields.insert(
            "path".into(),
            crates.join(name).display().to_string().into(),
        );
    }
    fs::write(manifest, toml::to_string(&data).unwrap()).unwrap();
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("scaffold");
    for action in ["build", "test"] {
        let status = Command::new(env!("CARGO"))
            .current_dir(&root)
            .args([action, "--offline", "--workspace", "--target-dir"])
            .arg(&target)
            .status()
            .unwrap();
        assert!(status.success(), "starter {action} failed");
    }
    let library = format!(
        "{}test_port_libretro{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    assert!(target.join("debug").join(library).is_file());
}

#[test]
fn defaults_to_the_slug_and_never_reuses_a_destination() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    assert!(lab(path, &["new", "demo"]).status.success());
    let config = path.join("demo/retroflux.toml");
    assert!(
        fs::read_to_string(&config)
            .unwrap()
            .contains("system = \"demo\"")
    );
    fs::write(&config, "local changes").unwrap();
    fs::create_dir(path.join("empty")).unwrap();
    fs::write(path.join("file"), "keep").unwrap();
    symlink("empty", path.join("link")).unwrap();
    for name in ["demo", "file", "empty", "link"] {
        assert!(!lab(path, &["new", name]).status.success());
    }
    assert_eq!(fs::read_to_string(config).unwrap(), "local changes");
    assert_eq!(fs::read_to_string(path.join("file")).unwrap(), "keep");
    assert_eq!(fs::read_dir(path.join("empty")).unwrap().count(), 0);
}

#[test]
fn rejects_paths_and_injection_before_writing() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("work");
    fs::create_dir(&path).unwrap();
    for name in [
        ".",
        "..",
        "../escape",
        "a/b",
        "port-",
        "a--b",
        "two words",
        "{{name}}",
        "bad\"name",
    ] {
        assert!(!lab(&path, &["new", name]).status.success(), "{name}");
    }
    for key in ["--system", "--reference"] {
        for value in ["", "{{name}}", "name\"", "foo\n[paths]", "$(touch bad)"] {
            assert!(
                !lab(&path, &["new", "demo", key, value]).status.success(),
                "{key} {value:?}"
            );
        }
    }
    assert!(!temp.path().join("escape").exists());
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
}
