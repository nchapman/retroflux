use std::fs;
use std::path::Path;
use std::process::Command;

fn failure(workspace: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_retroflux-oracle"))
        .current_dir(workspace)
        .env("XDG_CONFIG_HOME", workspace)
        .env("CFFIXED_USER_HOME", workspace)
        .env("HOME", workspace)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.starts_with("oracle: "), "{error}");
    error
}

#[test]
fn compare_requires_a_local_capture_and_rejects_extra_arguments() {
    let workspace = tempfile::tempdir().unwrap();
    let cwd = workspace.path();
    let root = cwd.join("target/oracle");
    assert!(failure(cwd, &["compare"]).contains("oracle:capture first"));
    assert!(!root.exists());
    fs::create_dir_all(&root).unwrap();
    for args in [
        &[][..],
        &["compare", "42"],
        &["unknown"],
        &["playback", "core", "fixture"],
    ] {
        assert_eq!(
            failure(cwd, args).trim_end(),
            "oracle: usage: retroflux-oracle capture|compare"
        );
    }
    assert!(failure(cwd, &["compare"]).contains("oracle:capture first"));
    fs::write(root.join("latest"), "../42").unwrap();
    assert!(failure(cwd, &["compare"]).contains("invalid capture ID"));
}

#[test]
fn capture_rejects_unpinned_bytes_before_creating_a_run() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path().join("target/oracle");
    let exe = root.join("RetroArch.app/Contents/MacOS/RetroArch");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(exe, b"not an executable").unwrap();
    let error = failure(workspace.path(), &["capture"]);
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        assert!(error.contains("pin or signature mismatch"), "{error}");
    } else {
        assert!(error.contains("capture requires macOS ARM64"));
    }
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
}
