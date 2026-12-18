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
fn git_dependency_discovery_cannot_find_unrendered_manifests() {
    // Cargo scans the entire Git checkout, even outside workspace members.
    fn check(dir: &Path) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                check(&entry.path());
            } else {
                assert_ne!(
                    entry.file_name(),
                    "Cargo.toml",
                    "unrendered manifest: {:?}",
                    entry.path()
                );
            }
        }
    }
    check(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates"));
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
    let guide = read("AGENTS.md");
    assert!(guide.contains("Test System (Gen 2)"));
    assert!(guide.contains("mise run lab -- --local retroflux.local.toml verify"));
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
    assert!(manifest.contains("name = \"test-port2\""));
    assert!(read("libretro/Cargo.toml").contains("name = \"test-port2-libretro\""));
    let cargo: toml::Table = toml::from_str(&manifest).unwrap();
    let rev = "e80aacb6fea08b72042d3a9702f03b9db8f9b959";
    for name in [
        "retroflux-sdk",
        "retroflux-libretro-export",
        "retroflux-test-host",
    ] {
        assert_eq!(
            cargo["workspace"]["dependencies"][name]["rev"].as_str(),
            Some(rev)
        );
    }
    assert!(read("tools/lab.sh").contains(&format!("rev={rev}\n")));
    assert!(read("README.md").contains(rev));
    assert!(!manifest.contains("license ="));
    assert!(read("libretro/src/lib.rs").contains("export_core!"));
    assert!(read("tests/headless.rs").contains("native_test_port2"));
    for path in [".git", "target", "retroflux.local.toml"] {
        assert!(!root.join(path).exists());
    }
    let list = lab(&root, &["suite", "list"]);
    assert!(list.status.success(), "{list:?}");
}

#[test]
fn generated_lab_launcher_runs_offline_with_an_explicit_binary() {
    let temp = tempfile::tempdir().unwrap();
    assert!(lab(temp.path(), &["new", "test-port"]).status.success());
    let root = temp.path().join("test-port");
    let output = Command::new("/bin/sh")
        .current_dir(&root)
        .env("RETROFLUX_LAB", env!("CARGO_BIN_EXE_retroflux-lab"))
        .env("PATH", "")
        .args(["tools/lab.sh", "suite", "list", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let direct = lab(&root, &["suite", "list", "--json"]);
    assert!(direct.status.success(), "{direct:?}");
    assert_eq!(output.stdout, direct.stdout);
}

// Check SDK drift without fetching the public Git pin or depending on mise.
#[test]
fn generated_workspace_builds_and_tests_against_this_checkout() {
    check_generated_workspace(true);
}

#[test]
#[ignore = "may fetch the published Git revision; run with mise run scaffold:check"]
fn generated_workspace_checks_published_pin() {
    check_generated_workspace(false);
}

fn use_local_crates(root: &Path) {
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
}

// Mirror the starter's `mise run check` without trusting a temporary mise.toml.
fn check_generated_workspace(use_checkout: bool) {
    let temp = tempfile::tempdir().unwrap();
    let output = lab(temp.path(), &["new", "test-port"]);
    assert!(output.status.success(), "{output:?}");
    let root = temp.path().join("test-port");
    let target = if use_checkout {
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("scaffold")
    } else {
        root.join("target")
    };
    let cargo = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO"));
        command.current_dir(&root).env("CARGO_TARGET_DIR", &target);
        if use_checkout {
            command.env("CARGO_NET_OFFLINE", "true");
        }
        if args[0] == "doc" {
            command.env("RUSTDOCFLAGS", "-D warnings -D missing-docs");
        }
        let status = command.args(args).status().unwrap();
        assert!(status.success(), "starter cargo {} failed", args.join(" "));
    };
    // `fmt --all` also follows path dependencies into the Retroflux checkout.
    cargo(&["fmt", "--all", "--check"]);
    if use_checkout {
        use_local_crates(&root);
    }
    cargo(&["generate-lockfile"]);
    cargo(&[
        "clippy",
        "--locked",
        "--workspace",
        "--all-features",
        "--all-targets",
        "--",
        "-D",
        "warnings",
    ]);
    cargo(&[
        "doc",
        "--locked",
        "--workspace",
        "--all-features",
        "--no-deps",
    ]);
    cargo(&["build", "--locked", "--workspace"]);
    cargo(&["test", "--locked", "--workspace"]);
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
