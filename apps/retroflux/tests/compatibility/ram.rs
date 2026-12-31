//! Check the pinned binary's actual libretro blocks, not the CPU address map.
use std::process::Command;

use retroflux_core::{Host, Step};
use retroflux_libretro::{Directories, LibretroCore, MemoryRegion};
use retroflux_test_host::run_steps;

fn probe(cgb: bool) -> (Vec<u8>, Vec<u8>) {
    let mut program = vec![0xf3]; // DI
    let mut expected = Vec::new();
    for bank in 0..if cgb { 8 } else { 2 } {
        if cgb && bank != 0 {
            program.extend([0x3e, bank, 0xe0, 0x70]); // select WRAM bank through SVBK
        }
        let page = if bank == 0 { 0xc0 } else { 0xd0 };
        let tag = 0xa0 + bank;
        program.extend([
            0x21, 0, page, // HL = start of CPU window
            0x06, 16, 0x0e, 0, // B = pages, C = byte counter
            0x3e, tag, // A = bank marker
            0x22, 0x0d, 0x20, 0xfc, // (HL+) = A until --C == 0
            0x05, 0x20, 0xf9, // repeat until --B == 0
        ]);
        expected.extend([tag; 4096]);
    }
    // Leave a non-default bank selected and write through both echo windows.
    let selected = if cgb { 3 } else { 1 };
    if cgb {
        program.extend([0x3e, selected, 0xe0, 0x70]);
    }
    program.extend([
        0x3e, 0x42, 0xea, 0x23, 0xe1, // E123 mirrors C123
        0x3e, 0x73, 0xea, 0x56, 0xf4, // F456 mirrors D456
        0x18, 0xfe, // idle
    ]);
    expected[0x123] = 0x42;
    expected[usize::from(selected) * 4096 + 0x456] = 0x73;
    (super::cartridge(&program, cgb, 0, 0), expected)
}

#[test]
#[ignore = "use mise run compatibility to verify the native binary first"]
fn gambatte_ram_layout() {
    const MODEL: &str = "RETROFLUX_WRAM_PROBE";
    let Ok(model) = std::env::var(MODEL) else {
        // The loader permits exactly one native library load per process.
        for model in ["DMG", "CGB"] {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "ram::gambatte_ram_layout",
                    "--nocapture",
                ])
                .env(MODEL, model)
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && log.contains("WRAM verified"),
                "{model}: {output:?}"
            );
            println!("{log}");
        }
        return;
    };
    let (file, hash) = match model.as_str() {
        "DMG" => (
            "work.gb",
            "ace81da41c46389a4c4c8e46af57f4e4b996b75df36ce16437688c3f377952ca",
        ),
        "CGB" => (
            "work.gbc",
            "cc59c307a3b8d0da3afb41cbe7e31bd2312643eceee929c6dd4007348248559a",
        ),
        _ => panic!("unexpected model {model}"),
    };
    let (image, expected) = probe(model == "CGB");
    let (dir, library) = super::fixture("Gambatte", file, &image, hash);
    let dirs = Directories {
        system: dir.0.join("system"),
        save: dir.0.join("save"),
    };
    let mut host = Host {
        video: &mut retroflux_test_host::FrameRecorder::default(),
        audio: &mut retroflux_test_host::AudioRecorder::default(),
        input: &mut retroflux_test_host::ScriptedInput::default(),
        av: &mut retroflux_test_host::AvHistory::default(),
    };
    #[allow(unsafe_code)]
    // SAFETY: opt-in compatibility run with the verified, trusted synchronous
    // Gambatte build, isolated on this thread in its own process.
    let core = unsafe { LibretroCore::open(library) }.unwrap();
    let mut session = core
        .start(&mut host, Some(&dir.0.join(file)), dirs)
        .unwrap();
    for frame in [0, 32] {
        if frame > 0 {
            assert_eq!(
                run_steps(&mut session, &mut host, frame).unwrap(),
                Step::Continue
            );
        }
        let ram = session
            .read_memory(&mut host, MemoryRegion::SystemRam)
            .unwrap();
        let video = session
            .read_memory(&mut host, MemoryRegion::VideoRam)
            .unwrap();
        assert_eq!(ram.len(), expected.len(), "{model} frame {frame}");
        assert!(
            video.is_empty(),
            "{model} frame {frame}: {} VRAM bytes",
            video.len()
        );
        if frame > 0 {
            for (offset, (&actual, &tag)) in ram.iter().zip(&expected).enumerate() {
                assert_eq!(actual, tag, "{model} system offset {offset:#06x}");
            }
        }
    }
    session.close(&mut host).unwrap();
    println!(
        "{model}: {} bytes WRAM verified, VRAM unavailable",
        expected.len()
    );
}
