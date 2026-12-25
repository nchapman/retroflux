//! Original, generated counter programs. No game or firmware files required.
#[path = "compatibility/ram.rs"]
mod ram;
#[allow(dead_code)]
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

// Each program increments battery byte 0 at boot and mirrors a volatile
// vblank counter to byte 1. A fresh boot and a resumed state are distinguishable.
fn nes() -> Vec<u8> {
    let mut image = vec![0; 16 + 16384];
    image[..8].copy_from_slice(b"NES\x1a\x01\x00\x02\x00"); // iNES NROM + battery
    let program = [
        0x78, 0xd8, // SEI; CLD
        0xee, 0x00, 0x60, // INC $6000
        0xa9, 0, 0x85, 0, // clear zero-page counter
        0x2c, 0x02, 0x20, 0x10, 0xfb, // poll PPUSTATUS for vblank ($c009)
        0xe6, 0, 0xa5, 0, 0x8d, 1, 0x60, // INC; LDA; STA $6001
        0xa9, 0x3f, 0x8d, 0x06, 0x20, // palette address high byte
        0xa9, 0, 0x8d, 0x06, 0x20, // low byte
        0xa5, 0, 0x8d, 0x07, 0x20, // backdrop color follows counter
        0x4c, 0x09, 0xc0, // JMP $c009
    ];
    image[16..16 + program.len()].copy_from_slice(&program);
    image[16 + 0x3ffc..16 + 0x3ffe].copy_from_slice(&0xc000u16.to_le_bytes());
    image
}

fn snes() -> Vec<u8> {
    let mut image = vec![0; 32768];
    let program = [
        0x78, 0xd8, // SEI; CLD (stay in 8-bit emulation mode)
        0xaf, 0, 0, 0x70, 0x1a, 0x8f, 0, 0, 0x70, // increment SRAM $70:0000
        0x64, 0, // STZ $00
        0xa9, 15, 0x8d, 0, 0x21, // enable display at full brightness
        0x2c, 0x12, 0x42, 0x30, 0xfb, // wait for active display ($8012)
        0x2c, 0x12, 0x42, 0x10, 0xfb, // wait for vblank
        0xe6, 0, 0xa5, 0, 0x8f, 1, 0, 0x70, // mirror counter to SRAM
        0x9c, 0x21, 0x21, // select backdrop color
        0x8d, 0x22, 0x21, 0x9c, 0x22, 0x21, // set low byte then high
        0x29, 0x40, 0x4a, 0x4a, 0x4a, 0x4a, // counter bit 6 -> bit 2
        0x8d, 0x33, 0x21, // toggle overscan every 64 vblanks
        0x4c, 0x12, 0x80, // JMP $8012
    ];
    image[..program.len()].copy_from_slice(&program);
    image[0x7fc0..0x7fd5].copy_from_slice(b"RETROFLUX COUNTER    ");
    // LoROM, battery, 32 KiB ROM, 8 KiB RAM, NTSC.
    image[0x7fd5..0x7fda].copy_from_slice(&[0x20, 2, 5, 3, 1]);
    image[0x7ffc..0x7ffe].copy_from_slice(&0x8000u16.to_le_bytes());
    // The checksum and its complement always contribute 510 to the sum.
    let sum = image
        .iter()
        .fold(510u16, |acc, b| acc.wrapping_add(u16::from(*b)));
    image[0x7fdc..0x7fde].copy_from_slice(&(!sum).to_le_bytes());
    image[0x7fde..0x7fe0].copy_from_slice(&sum.to_le_bytes());
    image
}

struct Probe {
    name: &'static str,
    version: &'static str,
    file: &'static str,
    hash: &'static str,
    option: &'static str,
    rate: u32,
    boot: u8,
    initial_height: usize,
    final_height: usize,
}

fn fixture(name: &str, file: &str, image: &[u8], hash: &str) -> (support::TestDir, PathBuf) {
    let dir = support::TestDir::new(name);
    let root = std::env::var_os("RETROFLUX_CORES").expect("use mise run compatibility");
    let stem = name.to_ascii_lowercase();
    let core = PathBuf::from(root)
        .join(&stem)
        .join(format!("{stem}_libretro.dylib"));
    fs::write(dir.0.join(file), image).unwrap();
    let digest = Command::new("shasum")
        .args(["-a", "256", file])
        .current_dir(&dir.0)
        .output()
        .unwrap();
    assert!(digest.status.success(), "{digest:?}");
    assert_eq!(
        String::from_utf8(digest.stdout)
            .unwrap()
            .split_whitespace()
            .next(),
        Some(hash)
    );

    (dir, core)
}

fn audio_frames(out: &str) -> u32 {
    out.lines()
        .find_map(|line| line.strip_prefix("Audio: "))
        .and_then(|s| s.strip_suffix(" stereo frames"))
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("{out}"))
}

impl Probe {
    fn check(&self, image: Vec<u8>) {
        let (dir, core) = fixture(self.name, self.file, &image, self.hash);

        // Each command gets a fresh process and shares only the test directory.
        let cli = |command: &str, args: &[&str]| {
            let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
                .current_dir(&dir.0)
                .args([command, "--core"])
                .arg(&core)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap()
        };
        let info = cli("info", &[]);
        assert!(
            info.contains(self.name) && info.contains(self.version),
            "{info}"
        );
        let run = |frames: u32, args: &[&str], height: usize, counters: [u8; 2]| {
            let count = frames.to_string();
            let mut flags = vec![
                self.file,
                "--headless",
                "--save-dir",
                "saves",
                "--frames",
                &count,
            ];
            flags.extend_from_slice(args);
            let out = cli("run", &flags);
            assert!(
                out.contains(&format!("Frames: {frames}\nVideo: {frames} presentations")),
                "{out}"
            );
            assert!(out.contains(&format!("AV: 256x{height} at 60.09")), "{out}");
            assert!(out.contains(&format!(", {} Hz", self.rate)), "{out}");
            let samples = audio_frames(&out);
            // Allow one step of batching at either end of a run.
            let expected = (f64::from(frames * self.rate) / 60.099).round() as u32;
            assert!(samples.abs_diff(expected) <= self.rate / 60, "{out}");

            let battery = retroflux_runtime::SaveFile::open(
                &dir.0.join("saves"),
                self.name,
                image.as_slice(),
                8192,
            )
            .unwrap();
            let ram = fs::read(battery.path()).unwrap();
            assert_eq!(&ram[..2], &counters);
            println!(
                "{}: {frames} steps, 256x{height}, {samples} stereo frames, RAM {counters:?}",
                self.name
            );
        };

        run(
            40,
            &["--save-state", "0", "--set-option", self.option],
            self.initial_height,
            [self.boot, 39],
        );
        let settings = cli(
            "run",
            &[
                self.file,
                "--headless",
                "--save-dir",
                "saves",
                "--list-options",
            ],
        );
        assert!(settings.contains(self.option), "{settings}");
        run(10, &[], self.initial_height, [self.boot + 1, 9]);
        // These pinned builds embed RAM in the snapshot, rolling back the boot
        // count while resuming the volatile counter from the first process.
        run(
            60,
            &["--load-state", "0"],
            self.final_height,
            [self.boot, 99],
        );
    }
}

#[test]
#[ignore = "use mise run compatibility to verify the native binary first"]
fn nestopia() {
    Probe {
        name: "Nestopia",
        version: "2.0.0 d071ee0",
        file: "counter.nes",
        hash: "d2a89b06156fd9a1e6a304123ed10bd5b9d87da8eb1cc169f9b952017c2a6385",
        option: "nestopia_blargg_ntsc_filter=disabled",
        rate: 48000,
        boot: 1,
        initial_height: 224,
        final_height: 224,
    }
    .check(nes());
}

#[test]
#[ignore = "use mise run compatibility to verify the native binary first"]
fn mesen2() {
    Probe {
        name: "Mesen2",
        version: "2.0.0",
        file: "counter.nes",
        hash: "d2a89b06156fd9a1e6a304123ed10bd5b9d87da8eb1cc169f9b952017c2a6385",
        option: "mesen_region=NTSC",
        rate: 44100,
        boot: 1,
        initial_height: 239,
        final_height: 239,
    }
    .check(nes());
}

#[test]
#[ignore = "use mise run compatibility to verify the native binary first"]
fn snes9x() {
    Probe {
        name: "Snes9x",
        version: "1.63 af870e0",
        file: "counter.sfc",
        hash: "ae0e22e6bdec2bdceb52e336bbf33c1412d9752ed8fd299919bb56753ebc7e40",
        option: "snes9x_overscan=auto",
        rate: 32040,
        boot: 97, // This build initializes SRAM to 0x60, not zero.
        initial_height: 224,
        final_height: 239,
    }
    .check(snes());
}

fn cartridge(program: &[u8], cgb: bool, kind: u8, ram: u8) -> Vec<u8> {
    let mut image = vec![0u8; 32768];
    // Jump over the header, leaving the logo area blank. No boot ROM.
    image[0x100..0x104].copy_from_slice(&[0, 0xc3, 0x50, 0x01]);
    image[0x134..0x13d].copy_from_slice(b"RETROFLUX");
    image[0x143] = if cgb { 0xc0 } else { 0 };
    image[0x147..0x14a].copy_from_slice(&[kind, 0, ram]);
    image[0x14d] = image[0x134..=0x14c]
        .iter()
        .fold(0u8, |sum, b| sum.wrapping_sub(*b).wrapping_sub(1));
    image[0x150..0x150 + program.len()].copy_from_slice(program);
    let sum = image
        .iter()
        .fold(0u16, |sum, b| sum.wrapping_add(u16::from(*b)));
    image[0x14e..0x150].copy_from_slice(&sum.to_be_bytes());
    image
}

fn game_boy() -> Vec<u8> {
    let program = [
        0xf3, // DI
        0x3e, 0x0a, 0xea, 0, 0, // enable RAM and timer
        0x21, 0, 0xa0, // HL = RAM / RTC window
        0xaf, 0xea, 0, 0x60, 0x3c, 0xea, 0, 0x60, // latch RTC (0 -> 1)
        0x3e, 0x0b, 0xea, 0, 0x40, 0x56, // D = latched day low
        0x3e, 0x0a, 0xea, 0, 0x40, 0x36, 0, // set hour to zero, far from rollover
        0x3c, 0xea, 0, 0x40, 0x7a, 0xee, 0x80, 0x77, // toggle day bit 7
        0xaf, 0xea, 0, 0x40, 0x34, // select RAM bank 0; increment boot count
        0x7a, 0xea, 2, 0xa0, // mirror original day to RAM[2]
        0xaf, 0xe0, 0, 0x47, // select both joypad rows; clear B
        0xf0, 0x44, 0xfe, 144, 0x30, 0xfa, // wait for active display
        0xf0, 0x44, 0xfe, 144, 0x38, 0xfa, // wait for vblank
        0x04, 0x78, 0xea, 1, 0xa0, // mirror ++B to RAM[1]
        0xf0, 0, 0xe6, 15, 0xea, 3, 0xa0, // mirror active-low buttons to RAM[3]
        0x18, 0xe6, // loop
    ];
    cartridge(&program, false, 0x10, 2) // MBC3 timer + RAM + battery, 8 KiB RAM
}

#[test]
#[ignore = "use mise run compatibility to verify the native binary first"]
fn gambatte() {
    let image = game_boy();
    let (dir, core) = fixture(
        "Gambatte",
        "counter.gb",
        &image,
        "092c82823a255268a492c4228e25afaada4b8adcec44cb2d48871b491715e912",
    );
    // Two independent processes, one guest and frame-indexed input. Skip RTC
    // and save RAM here: this cartridge mirrors the host-derived day into RAM.
    #[cfg(unix)]
    {
        // Cargo only exposes binaries from this package. Build the lab in an
        // isolated target directory only for this opt-in compatibility test.
        let target = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("lab");
        let status = Command::new(env!("CARGO"))
            .args(["build", "--locked", "-p", "retroflux-lab", "--target-dir"])
            .arg(&target)
            .status()
            .unwrap();
        assert!(status.success(), "could not build retroflux-lab");
        let output = Command::new(target.join("debug/retroflux-lab"))
            .current_dir(&dir.0)
            .args(["diff", "--reference"])
            .arg(&core)
            .arg("--candidate")
            .arg(&core)
            .args([
                "counter.gb",
                "--frames",
                "40",
                "--press",
                "8-15:a",
                "--compare",
                "system,video,audio,av",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("Matched 40 frames"));
    }
    let run = |frames: u32, args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .current_dir(&dir.0)
            .args(["run", "--core"])
            .arg(&core)
            .args([
                "counter.gb",
                "--headless",
                "--save-dir",
                "saves",
                "--frames",
            ])
            .arg(frames.to_string())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        if args.contains(&"--compatibility-report") {
            eprintln!("{}", String::from_utf8_lossy(&output.stderr));
        }
        let out = String::from_utf8(output.stdout).unwrap();
        assert!(
            out.contains(&format!("Frames: {frames}\nVideo: {frames} presentations")),
            "{out}"
        );
        assert!(
            out.contains("AV: 160x144 at 59.7275") && out.contains(", 32768 Hz"),
            "{out}"
        );
        let samples = audio_frames(&out);
        let expected = (f64::from(frames * 32768) / 59.7275).round() as u32;
        assert!(samples.abs_diff(expected) <= 549, "{out}"); // one step of batching

        let battery = retroflux_runtime::SaveFile::open(
            &dir.0.join("saves"),
            "Gambatte",
            image.as_slice(),
            8192,
        )
        .unwrap();
        let ram = fs::read(battery.path()).unwrap();
        let rtc = fs::read(battery.path().with_extension("rtc")).unwrap();
        assert_eq!(ram.len(), 8192);
        assert_eq!(rtc.len(), 8);
        assert_eq!(ram[3], 0x0f, "expected neutral joypad");
        println!(
            "Gambatte: {frames} steps, 160x144, {samples} stereo frames, RAM {:?}, {} RTC bytes",
            &ram[..4],
            rtc.len()
        );
        ram
    };

    // This build starts SRAM at 0xff. The first boot wraps the counter.
    let first = run(40, &["--save-state", "0", "--compatibility-report"]);
    assert_eq!(&first[..2], &[0, 39]);
    let restart = run(10, &[]);
    assert_eq!(&restart[..2], &[1, 9]);
    // The cartridge reads back the marker through the RTC registers, without
    // depending on the host clock or interpreting the core's opaque .rtc bytes.
    assert_eq!(restart[2], first[2] ^ 0x80);
    let resumed = run(60, &["--load-state", "0"]);
    assert_eq!(&resumed[..3], &[0, 99, first[2]]);
}
