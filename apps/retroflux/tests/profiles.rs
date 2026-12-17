#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;
use std::process::Command;

#[test]
fn profiles_are_explicit_and_written_only_on_clean_exit() {
    let library = support::build_core("retroflux-pulse-libretro");
    let temp = support::TestDir::new("profiles");
    let dir = &temp.0;
    fs::write(dir.join("game.pulse"), [7]).unwrap();
    let run = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .current_dir(dir)
            .args(["run", "--core"])
            .arg(&library)
            .args(["game.pulse", "--frames", "0", "--save-dir", "saves"])
            .args(flags)
            .output()
            .unwrap()
    };
    let profiles = dir.join("saves/profiles");
    let global = profiles.join("global.rfp");
    let game = profiles.join(format!("{}.rfp", blake3::hash(&[7]).to_hex()));
    let result = run(&[
        "--save-profile",
        "global",
        "--bind",
        "1:b=tab",
        "--volume",
        "25",
    ]);
    assert!(result.status.success(), "{result:?}");
    let original = fs::read(&global).unwrap();
    let result = run(&[
        "--load-profile",
        "global",
        "--volume",
        "10",
        "--save-profile",
        "game",
    ]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        fs::read_to_string(&game).unwrap(),
        "retroflux-profile-v1\nbind=1:b=tab\nvolume=10\n"
    );
    assert_eq!(fs::read(&global).unwrap(), original);
    assert!(
        !run(&["--save-profile", "global", "--set-option", "invalid=1"])
            .status
            .success()
    );
    assert_eq!(fs::read(&global).unwrap(), original);
    fs::write(&global, "retroflux-profile-v1\ncore=malicious\n").unwrap();
    assert!(run(&[]).status.success());
    let result = run(&["--load-profile", "global"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("invalid profile setting"));
    let result = run(&["--save-profile", "global", "--mute"]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        fs::read_to_string(global).unwrap(),
        "retroflux-profile-v1\nmute\n"
    );
}

#[test]
fn incompatible_modes_reject_profiles_before_opening_a_core() {
    for action in ["--load-profile", "--save-profile"] {
        for flags in [
            &["--headless", "--frames", "1"][..],
            &["--record-input", "recording.rfr"],
            &["--replay-input", "recording.rfr"],
            &["--list-options"],
            &["--list-controllers"],
        ] {
            let result = Command::new(env!("CARGO_BIN_EXE_retroflux"))
                .args(["run", "--core", "missing", action, "global"])
                .args(flags)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(2), "{result:?}");
            assert!(
                String::from_utf8_lossy(&result.stderr).contains(action),
                "{result:?}"
            );
        }
    }
}
