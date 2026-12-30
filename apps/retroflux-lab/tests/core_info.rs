#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;
use std::process::Command;

#[test]
fn info_comes_from_the_export_and_invalid_declarations_never_replace_it() {
    let dir = support::TestDir::new("info");
    let core = support::build_core("retroflux-pulse-libretro");
    let path = dir.0.join("retroflux_pulse_libretro.info");
    let manifest = dir.0.join("core-info.toml");
    let generate = |text: &str| {
        fs::write(&manifest, text).unwrap();
        Command::new(env!("CARGO_BIN_EXE_retroflux-lab"))
            .arg("core-info")
            .arg("--metadata")
            .arg(&manifest)
            .arg("--core")
            .arg(&core)
            .arg("--output-dir")
            .arg(&dir.0)
            .output()
            .unwrap()
    };
    let valid = r#"
id = "retroflux_pulse"
expected_name = "Pulse"
display_name = "Pulse (Retroflux)"
systemname = "Test Machine"
supports_no_game = true
savestate = true
license = "MIT"
authors = ["One", "Two"]
[[firmware]]
name = "demo.bin"
description = "Optional test file"
required = false
"#;
    let result = generate(valid);
    assert!(result.status.success(), "{result:?}");
    let info = fs::read_to_string(&path).unwrap();
    assert_eq!(
        info,
        format!(
            r#"display_name = "Pulse (Retroflux)"
corename = "Pulse"
display_version = "{}"
categories = "Emulator"
systemname = "Test Machine"
license = "MIT"
authors = "One|Two"
supported_extensions = "pulse"
needs_fullpath = "false"
supports_no_game = "true"
savestate = "true"
savestate_features = "basic"
firmware_count = 1
firmware0_path = "demo.bin"
firmware0_desc = "Optional test file"
firmware0_opt = "true"
"#,
            env!("CARGO_PKG_VERSION")
        )
    );
    let disabled = valid.replace("savestate = true", "savestate = false");
    for invalid in [
        format!("savestate_features = 'basic'\n{disabled}"),
        format!("savestate_features = 'unknown'\n{valid}"),
        format!("savestate_features = true\n{valid}"),
        valid.replace("retroflux_pulse", "../other"),
        valid.replace("retroflux_pulse", "MixedCase"),
        valid.replace("Pulse", "Not Pulse"),
        valid.replace("demo.bin", "../demo.bin"),
        valid.replace("One", "One|Two"),
        valid.replace("One", "One\\ncheats = true"),
        valid.replace("One", "One\\\""),
        valid.replace("license", "licence"),
        format!("{valid}\n[[firmware]]\nname='DEMO.BIN'\ndescription='Other'\nrequired=true"),
        " ".repeat(65537),
    ] {
        assert!(!generate(&invalid).status.success());
        assert_eq!(fs::read_to_string(&path).unwrap(), info);
    }
    for level in ["basic", "serialized", "deterministic"] {
        let result = generate(&format!("savestate_features = '{level}'\n{valid}"));
        assert!(result.status.success(), "{result:?}");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            info.replace("basic", level)
        );
    }
    assert!(generate(&disabled).status.success());
    let info = fs::read_to_string(&path).unwrap();
    assert!(info.contains(r#"savestate = "false""#));
    assert!(!info.contains("savestate_features"));
}
