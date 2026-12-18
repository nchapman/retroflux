//! End-to-end probe with two explicitly trusted external executables.
use std::{env, fs, process::Command};

use super::super::replay::legacy_recording;
use super::query;

#[test]
#[ignore = "requires RETROFLUX_TRACE_ADAPTER and RETROFLUX_GB_TRACE; see docs/traces.md"]
fn investigate_gb() {
    let adapter = fs::canonicalize(env::var_os("RETROFLUX_TRACE_ADAPTER").unwrap()).unwrap();
    let gb = fs::canonicalize(env::var_os("RETROFLUX_GB_TRACE").unwrap()).unwrap();
    let mut rom = vec![0u8; 32768];
    rom[0x100..0x103].copy_from_slice(&[0xc3, 0x50, 1]); // JP $0150
    let program = [
        0x3e, 0x12, 0xea, 0x23, 0xc1, // write $12 to $C123
        0x3e, 0x5a, 0xea, 0x23, 0xe1, // write $5A to its echo at $E123
        0xfa, 0x23, 0xc1, // read $C123
        0x3e, 0x10, 0xe0, 0, // select action buttons
        0xf0, 0, // read JOYP
        0x18, 0xfe,
    ];
    rom[0x150..0x150 + program.len()].copy_from_slice(&program);
    rom[0x14d] = rom[0x134..0x14d]
        .iter()
        .fold(0u8, |a, b| a.wrapping_sub(*b).wrapping_sub(1));

    // Both adapters map A. Only Gambatte maps X to turbo A on the first step.
    // One recording per pair; no changes to the traces or either machine.
    for (mask, status) in [(0x100, 0), (0x200, 1)] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("case.gb"), &rom).unwrap();
        legacy_recording(root, &rom, &[mask]);
        let mut reference = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
        reference.args(["trace", "--adapter"]).arg(&adapter);
        let mut candidate = Command::new(&gb);
        for (cmd, name) in [(&mut reference, "reference"), (&mut candidate, "candidate")] {
            let output = cmd
                .current_dir(root)
                .args([
                    "--model",
                    "dmg",
                    "--bus-events",
                    "29",
                    "--replay-input",
                    "route.rfm",
                    "--output",
                    name,
                    "case.gb",
                ])
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
        let result = query(
            &fs::read(root.join("reference")).unwrap(),
            &fs::read(root.join("candidate")).unwrap(),
            &["--system-offset", "0x123", "--history", "1"],
            status,
        );
        println!("{result}");
        for side in ["reference", "candidate"] {
            let write = &result[side]["last_write"];
            assert_eq!(write["index"], 15);
            assert_eq!(write["address"], 0xe123);
            assert_eq!(write["value"], 0x5a);
            assert_eq!(write["frame"], 1);
        }
        if status == 1 {
            assert_eq!(result["first_difference"], 27);
            assert_eq!(result["reference"]["history"][1]["address"], 0xff00);
            assert_eq!(result["reference"]["history"][1]["value"], 0xde);
            assert_eq!(result["candidate"]["history"][1]["value"], 0xdf);
        }
    }
}
