//! Real menu selection and desktop worker, without a window, speakers or pads.
use super::*;
use crate::config::ResumePolicy;
use crate::launcher::tests::first_game;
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
    const CHILD: &str = "RETROFLUX_TEST_BUNDLED_LAUNCHES";
    if std::env::var_os(CHILD).is_some() {
        return Ok(true);
    }
    let thread = std::thread::current();
    let name = thread.name().expect("named test");
    // Use a private installation, separate from the library and working directory.
    let install = tempfile::tempdir()?;
    let exe = std::env::current_exe()?;
    let worker = install.path().join(exe.file_name().unwrap());
    fs::copy(exe, &worker)?;
    let cores = install.path().join("Cores");
    fs::create_dir(&cores)?;
    fs::copy(
        pulse_library(),
        cores.join(format!("retroflux_pulse_libretro{DLL_SUFFIX}")),
    )?;
    let output = std::process::Command::new(worker)
        .args(["--exact", name])
        .env(CHILD, "1")
        .output()?;
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    Ok(false)
}

#[test]
fn disabled_persistence_does_not_create_a_checkpoint() -> AppResult<()> {
    if !isolated_launches()? {
        return Ok(());
    }
    let root = tempfile::tempdir()?;
    fs::create_dir_all(root.path().join("ROMs/pulse"))?;
    fs::write(root.path().join("ROMs/pulse/Game.pulse"), [1])?;
    let mut args = first_game(root.path());
    args.save_ram = false;
    step(&mut args, &[])?;
    for file in fs::read_dir(&args.directories.save)? {
        let path = file?.path();
        assert!(
            !path
                .extension()
                .is_some_and(|ext| ext == "srm" || ext == "state255")
        );
    }

    args.save_ram = true;
    args.resume = ResumePolicy::Disabled;
    step(&mut args, &[])?;
    let slots = StateSlots::new(
        &args.directories.save,
        "Pulse",
        env!("CARGO_PKG_VERSION"),
        Some(&[1][..]),
    )?;
    assert!(!slots.path(255).exists());
    Ok(())
}

#[test]
fn pulse_uses_libretro_options_and_resumes_unless_launched_fresh() -> AppResult<()> {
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
        "Pulse",
        env!("CARGO_PKG_VERSION"),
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
