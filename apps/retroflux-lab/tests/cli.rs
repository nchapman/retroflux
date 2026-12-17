use std::process::Command;

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_retroflux-lab"))
        .args(args)
        .output()
        .expect("run retroflux-lab")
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
        concat!("retroflux-lab ", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn unknown_options_are_errors() {
    let output = run(&["--unknown"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--unknown"));
}

#[test]
fn lab_commands_have_help_and_workers_are_hidden() {
    let output = run(&["--help"]);
    let help = String::from_utf8(output.stdout).unwrap();
    for command in [
        "trace",
        "diff-trace",
        "inspect-trace",
        #[cfg(unix)]
        "diff",
        #[cfg(unix)]
        "suite",
        #[cfg(unix)]
        "playtest",
    ] {
        assert!(
            help.split_whitespace().any(|word| word == command),
            "{help}"
        );
        let output = run(&[command, "--help"]);
        assert!(output.status.success(), "{command}: {output:?}");
    }
    for worker in ["diff-worker", "bench-worker"] {
        assert!(!help.contains(worker), "{help}");
    }
}

#[test]
fn lab_rejects_frontend_commands() {
    for command in ["run", "info", "audio-devices"] {
        let output = run(&[command, "--help"]);
        assert_eq!(output.status.code(), Some(2), "{command}: {output:?}");
    }
}
