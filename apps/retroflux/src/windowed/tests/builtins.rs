//! Real menu selection and desktop worker, without a window, speakers or pads.
use super::*;
use crate::config::ResumePolicy;
use crate::launcher::tests::first_game;
use retroflux_sdk::Emulator;
use std::fs;

fn step(args: &mut LaunchConfig, edits: &[settings::Edit]) -> AppResult<DisplayPort> {
    args.audio.mute = true;
    args.gamepads = false;
    let (control, pacing) = command_loop();
    control.set_paused(true);
    for edit in edits {
        control.command(Command::Edit(edit.clone()));
    }
    control.advance();
    control.command(Command::Quit);
    let mut connected = None;
    let report = Playback::run(args, pacing, |port| {
        assert!(port.menu_keys.is_some());
        let (device, queue) = wgpu::Device::noop(&Default::default());
        port.begin
            .send(Connection {
                gpu: (device, queue, wgpu::TextureFormat::Rgba8Unorm),
                warmup: None,
                notify: Box::new(|| {}),
                pads: None,
            })
            .unwrap();
        connected = Some(port);
        true
    })?;
    assert_eq!(report.stats.steps, 1);
    report.pending.commit()?;
    Ok(connected.unwrap())
}

// Other tests spawn subprocesses while these tests close and immediately
// reopen saves. Run each repeat-launch scenario in isolation so a concurrent
// fork cannot temporarily inherit a lock between the two launches.
fn isolated_launches() -> AppResult<bool> {
    const CHILD: &str = "RETROFLUX_TEST_NATIVE_LAUNCHES";
    if std::env::var_os(CHILD).is_some() {
        return Ok(true);
    }
    let thread = std::thread::current();
    let name = thread.name().expect("named test");
    let output = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", name])
        .env(CHILD, "1")
        .output()?;
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    Ok(false)
}

#[cfg(feature = "gb")]
#[test]
fn game_boy_needs_only_a_raw_rom_and_keeps_saves_under_the_root() -> AppResult<()> {
    if !isolated_launches()? {
        return Ok(());
    }
    // A synthetic MBC3 cartridge with RAM, a clock and an infinite JR loop.
    let mut rom = vec![0u8; 32 * 1024];
    rom[0x100..0x102].copy_from_slice(&[0x18, 0xfe]);
    rom[0x147] = 0x10;
    rom[0x149] = 2;
    for (system, ext, color) in [("gb", "gb", 0), ("gbc", "GBC", 0x80)] {
        let root = tempfile::tempdir()?;
        let folder = root.path().join("roms").join(system);
        fs::create_dir_all(&folder)?;
        rom[0x143] = color;
        rom[0x14d] = rom[0x134..0x14d]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_sub(*byte).wrapping_sub(1));
        fs::write(folder.join(format!("Cartridge.{ext}")), &rom)?;
        let mut args = first_game(root.path());
        let mut port = step(&mut args, &[])?;
        let (_, size) = port.frames.latest().unwrap();
        assert_eq!((size.width, size.height), (160, 144));
        let saves = root.path().join("Saves");
        let files: Vec<_> = fs::read_dir(&saves)?.map(|e| e.unwrap().path()).collect();
        for ext in ["srm", "rtc", "state255"] {
            assert!(
                files
                    .iter()
                    .any(|p| p.extension().is_some_and(|e| e == ext)),
                "missing {ext}"
            );
        }
        step(&mut args, &[])?;
        assert!(!root.path().join("Cores").exists());
    }
    Ok(())
}

#[test]
fn disabled_persistence_does_not_create_a_checkpoint() -> AppResult<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir_all(root.path().join("ROMs/pulse"))?;
    fs::write(root.path().join("ROMs/pulse/Game.pulse"), [1])?;
    let mut args = first_game(root.path());
    args.save_ram = false;
    step(&mut args, &[])?;
    assert_eq!(fs::read_dir(&args.directories.save)?.count(), 0);

    args.save_ram = true;
    args.resume = ResumePolicy::Disabled;
    step(&mut args, &[])?;
    let slots = StateSlots::new(
        &args.directories.save,
        Pulse::INFO.name,
        Pulse::INFO.version,
        Some(&[1][..]),
    )?;
    assert!(!slots.path(255).exists());
    Ok(())
}

#[test]
fn pulse_uses_native_options_and_resumes_unless_launched_fresh() -> AppResult<()> {
    use settings::{Edit, Field};
    if !isolated_launches()? {
        return Ok(());
    }
    let root = tempfile::tempdir()?;
    fs::create_dir_all(root.path().join("ROMs/pulse"))?;
    fs::write(root.path().join("ROMs/pulse/Green.pulse"), [2])?;
    let mut args = first_game(root.path());
    let mut port = step(
        &mut args,
        &[
            Edit::Set(Field::Core("pulse_stride".into()), "2".into()),
            Edit::Save { game: true },
        ],
    )?;
    let status = port.status.read();
    assert_eq!(status.settings.as_ref().unwrap().options[0].value, "2");
    let slots = StateSlots::new(
        &args.directories.save,
        Pulse::INFO.name,
        Pulse::INFO.version,
        Some(&[2][..]),
    )?;
    assert_eq!(slots.load(255)?, [4]);
    step(&mut args, &[])?;
    assert_eq!(slots.load(255)?, [6]);
    args.resume = ResumePolicy::Fresh;
    step(&mut args, &[])?;
    assert_eq!(slots.load(255)?, [4]);
    fs::write(slots.path(255), b"broken")?;
    args.resume = ResumePolicy::Resume;
    step(&mut args, &[])?;
    assert_eq!(fs::read(slots.path(255))?, b"broken");
    Ok(())
}
