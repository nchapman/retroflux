//! Synthetic inputs for the offline verifier, never observations of a frontend.
use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn failed_runs_preserve_arguments_content_and_exit_for_diagnosis() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("capture with spaces");
    fs::create_dir(&dir).unwrap();
    for exe in [root.path().join(EXE), dir.join("retroflux")] {
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(
            &exe,
            "#!/bin/sh\nprintf '%s\\n' \"$RETROFLUX_SCENARIO\" \"$RETROFLUX_TRACE\" \"$@\"\nexit 7\n",
        )
        .unwrap();
        fs::set_permissions(exe, fs::Permissions::from_mode(0o700)).unwrap();
    }
    for (scenario, frontend) in [
        (Scenario::Memory, Frontend::RetroArch),
        (Scenario::PulseMemory, Frontend::Retroflux),
    ] {
        let home = dir.join(scenario.name()).join(frontend.name());
        let error = run(root.path(), &dir, scenario, frontend).unwrap_err();
        assert!(error.to_string().contains("unexpected exit 7"));
        assert_eq!(fs::read(home.join("exit")).unwrap(), b"7");
        assert!(!home.join("events").exists());
        let args = fs::read_to_string(home.join("stdout")).unwrap();
        let mut lines = args.lines();
        assert_eq!(lines.next(), Some(scenario.name()));
        assert_eq!(lines.next().unwrap(), home.join("events").to_str().unwrap());
        let args: Vec<_> = lines.collect();
        match frontend {
            Frontend::RetroArch => {
                let content = home.join("test.diag");
                let settings = home.join("retroarch.cfg");
                assert_eq!(fs::read(&content).unwrap(), b"test\0data");
                let cfg = fs::read_to_string(&settings).unwrap();
                assert!(cfg.contains("savestate_auto_save = \"true\""));
                assert_eq!(
                    args,
                    [
                        "--config",
                        settings.to_str().unwrap(),
                        "-L",
                        dir.join(DIAGNOSTIC).to_str().unwrap(),
                        "--max-frames",
                        "3",
                        content.to_str().unwrap()
                    ]
                );
            }
            Frontend::Retroflux => {
                let content = home.join("start.pulse");
                assert_eq!(fs::read(&content).unwrap(), [13]);
                assert_eq!(
                    args,
                    [
                        "run",
                        "--core",
                        dir.join(PULSE).to_str().unwrap(),
                        "--headless",
                        "--frames",
                        "3",
                        "--system-dir",
                        "system",
                        "--save-dir",
                        "save",
                        content.to_str().unwrap()
                    ]
                );
            }
        }
    }
}

const STORAGE: &str = "option key=diagnostic_mode accepted=true value=first
update accepted=true changed=false
directory role=system accepted=true value=0
directory role=save accepted=true value=1
";
const INACTIVE: &str = "logging accepted=false
option key=diagnostic_mode accepted=false value=none
update accepted=false changed=false
directory role=system accepted=false value=null
directory role=save accepted=false value=null
";

fn authored_events(scenario: Scenario, frontend: Frontend) -> String {
    let pulse = matches!(scenario, Scenario::Pulse | Scenario::PulseMemory);
    let mut setup = "environment\n".to_owned();
    if !pulse {
        setup.push_str(&format!("scenario version=1 name={}\ndefine key=diagnostic_mode choices=first|second accepted=true\n", scenario.name()));
    }
    if !matches!(scenario, Scenario::Memory | Scenario::Path) {
        setup.push_str("no_game requested=true accepted=true\n");
    }
    let mut probes = String::new();
    if frontend == Frontend::RetroArch {
        let mut probe = setup.replace("second accepted=true", "second accepted=false");
        if !pulse {
            probe.push_str(INACTIVE);
        }
        probes = format!(
            "{probe}{}",
            probe.replace(
                "requested=true accepted=true",
                "requested=true accepted=false"
            )
        );
    }
    let storage = if pulse { "" } else { STORAGE };
    if !pulse {
        setup.push_str("logging accepted=true\n");
    }
    let mut events = format!("metadata\n{probes}{setup}{storage}init\n{storage}load\n");
    if !pulse {
        events.push_str("performance level=2 accepted=true\n");
    }
    if scenario == Scenario::Reject {
        return format!("{events}content mode=none loaded=false\ndeinit\n{storage}");
    }
    let mode = match scenario {
        Scenario::Memory | Scenario::PulseMemory => "memory",
        Scenario::Path => "path",
        _ => "none",
    };
    events.push_str(&format!(
        "pixel requested=rgb565 accepted=true\ncontent mode={mode} loaded=true\n"
    ));
    for name in ["video", "poll", "sample", "batch", "input"] {
        events.push_str(&format!("register callback={name}\n"));
    }
    let frames = if pulse {
        include_str!("../../../../tests/compatibility/v1/pulse.frames")
    } else {
        include_str!("../../../../tests/compatibility/v1/diagnostic.frames")
    };
    let nested = probes.replace("environment\n", "environment nested=true\n");
    events.push_str(
        &frames
            .replace("run frame=0", &format!("{probes}run frame=0"))
            .replace("set_av ", &format!("{nested}set_av ")),
    );
    if scenario == Scenario::Memory && frontend == Frontend::RetroArch {
        events.push_str(
            "state_size bytes=4\nstate_size bytes=4\nserialize size=4 accepted=true frame=3\n",
        );
    }
    format!("{events}unload\ndeinit\n{storage}")
}

fn fixture(dir: &Path) {
    fs::create_dir_all(dir.join("retroflux-version")).unwrap();
    fs::write(dir.join("platform"), "synthetic platform\n").unwrap();
    fs::write(dir.join("retroflux-version/stdout"), "synthetic version\n").unwrap();
    for name in ["retroflux", DIAGNOSTIC, PULSE] {
        fs::write(dir.join(name), b"synthetic").unwrap();
    }
    for scenario in SCENARIOS {
        for frontend in [Frontend::Retroflux, Frontend::RetroArch] {
            let home = dir.join(scenario.name()).join(frontend.name());
            fs::create_dir_all(&home).unwrap();
            if frontend == Frontend::RetroArch {
                // Expand the checked-in contract independently of the capture builder.
                let save = matches!(scenario, Scenario::Memory);
                let cfg = include_str!("../../../../tests/compatibility/retroarch.cfg")
                    .replace("@HOME@", home.to_str().unwrap())
                    .replace("@SAVE@", &save.to_string());
                fs::write(home.join("retroarch.cfg"), cfg).unwrap();
            }
            match scenario {
                Scenario::Memory | Scenario::Path => {
                    fs::write(home.join("test.diag"), b"test\0data").unwrap()
                }
                Scenario::PulseMemory => fs::write(home.join("start.pulse"), [13]).unwrap(),
                _ => {}
            }
            let code = match (frontend, scenario) {
                (Frontend::Retroflux, Scenario::Reject) => "1",
                _ => "0",
            };
            fs::write(home.join("exit"), code).unwrap();
            fs::write(home.join("events"), authored_events(scenario, frontend)).unwrap();
        }
    }
}

#[test]
fn latest_verifies_the_manifest_and_detects_changed_events() {
    if !cfg!(target_os = "macos") && !Path::new("/usr/bin/shasum").is_file() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    assert_eq!(
        sha256(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/compatibility/retroarch.cfg")
                .as_path()
        )
        .unwrap(),
        "3839f5db8b8550c51a89d0355c0b0f46ae62b95044a932a658ad89b3a957bca0"
    );
    let dir = root.path().join("42");
    fixture(&dir);
    let records = manifest(&dir).unwrap();
    assert!(records.starts_with("v1 macos-arm64 frames=3 input=neutral\n"));
    assert!(records.contains("synthetic platform\nsynthetic version\nretroflux b3cc0475bb78a5026098858e9889acf666d31062d513d303314eca31d36e72f2\n"));
    assert_eq!(records.matches(" events=").count(), 12);
    assert!(records.contains("observe-reject retroflux exit=1 content=none events="));
    assert!(records.contains("observe-reject retroarch exit=0 content=none events="));
    assert!(records.contains("pulse-memory retroarch exit=0 content=9d1e0e2d9459d06523ad13e28a4093c2316baafe7aec5b25f30eba2e113599c4 events="));
    fs::write(dir.join("manifest"), records).unwrap();
    fs::write(root.path().join("latest"), "42").unwrap();
    assert_eq!(latest(root.path()).unwrap(), dir);

    fs::write(dir.join("pulse/retroarch/events"), "metadata\n").unwrap();
    assert!(
        latest(root.path())
            .unwrap_err()
            .to_string()
            .contains("capture changed")
    );
}

#[test]
fn compare_checks_both_sides_and_rejects_truncated_or_missing_events() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fixture(dir);
    compare(dir).unwrap();
    for (frontend, events) in [("retroarch", Some("metadata\n")), ("retroflux", None)] {
        let path = dir.join("pulse").join(frontend).join("events");
        let original = fs::read(&path).unwrap();
        match events {
            Some(text) => fs::write(&path, text).unwrap(),
            None => fs::remove_file(&path).unwrap(),
        }
        assert_eq!(
            compare(dir).unwrap_err().to_string(),
            "scenario assertions failed"
        );
        fs::write(path, original).unwrap();
    }
}

#[test]
fn manifest_refuses_to_record_invalid_scenario_inputs() {
    if !cfg!(target_os = "macos") && !Path::new("/usr/bin/shasum").is_file() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fixture(dir);
    for (file, reason) in [
        (
            "observe-memory/retroflux/test.diag",
            "content differs from scenario",
        ),
        (
            "observe/retroarch/retroarch.cfg",
            "configuration differs from scenario",
        ),
        ("observe/retroflux/exit", "unexpected exit status"),
    ] {
        let path = dir.join(file);
        let original = fs::read(&path).unwrap();
        fs::write(&path, "changed").unwrap();
        assert_eq!(manifest(dir).unwrap_err().to_string(), reason);
        fs::write(path, original).unwrap();
    }
}
