use std::process::Command;

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_retroflux"))
        .args(args)
        .output()
        .expect("run retroflux")
}

#[test]
fn no_arguments_and_help_show_usage() {
    for args in [&[][..], &["--help"]] {
        let output = run(args);
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("Usage:"));
    }
}

#[test]
fn version_matches_the_package() {
    let output = run(&["--version"]);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        concat!("retroflux ", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn unknown_options_are_errors() {
    let output = run(&["--unknown"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--unknown"));
}
