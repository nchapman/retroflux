#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;

use retroflux_compare::parity::{Frame, Parity, buttons};
use retroflux_libretro::{Directories, LibretroCore, LibretroSession};
use retroflux_pulse::Pulse;
use retroflux_sdk::{Button, Content, CoreError, NativeSession};

#[test]
fn exported_pulse_keeps_machine_state_battery_and_preferences_independent() {
    let library = support::build_core("retroflux-pulse-libretro");
    let temp = support::TestDir::new("pulse-resume");
    let dir = &temp.0;
    fs::write(dir.join("column.pulse"), [7]).unwrap();
    let run = |args: &[&str]| {
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_retroflux"))
            .current_dir(dir)
            .args(["run", "--core"])
            .arg(&library)
            .args(["column.pulse", "--headless", "--save-dir", "saves"])
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    };
    run(&[
        "--frames",
        "2",
        "--set-option",
        "pulse_stride=2",
        "--save-state",
        "0",
    ]);
    run(&["--frames", "3"]);
    run(&["--frames", "1", "--load-state", "0", "--save-state", "1"]);
    let directory = dir.join("saves");
    let emulator = retroflux_frontend::emulators::core_id(&library);
    let content = retroflux_runtime::ContentId::new(Some(&[7][..])).unwrap();
    let slots = retroflux_runtime::SaveFolders::within(&directory)
        .game(None, "column".as_ref(), &emulator)
        .unwrap()
        .states("Pulse", env!("CARGO_PKG_VERSION"), content)
        .unwrap();
    assert_eq!(slots.load(0).unwrap(), [11]);
    assert_eq!(slots.load(1).unwrap(), [13]);
    assert_eq!(fs::read(directory.join("column.srm")).unwrap(), [6]);
}

#[test]
fn exported_pulse_matches_native_frame_by_frame() -> Result<(), CoreError> {
    let library = support::build_core("retroflux-pulse-libretro");
    let temp = support::TestDir::new("pulse-comparison");
    let dir = &temp.0;
    let content = dir.join("column.pulse");
    fs::write(&content, [7]).unwrap();
    let directories = Directories {
        system: dir.join("system"),
        save: dir.join("save"),
    };

    let native = NativeSession::<Pulse>::load(Content::Bytes(&[7]))?;
    #[allow(unsafe_code)]
    // SAFETY: The only plugin in this process is the trusted workspace Pulse
    // export, built against the libretro ABI with synchronous callbacks.
    let core = unsafe { LibretroCore::open(library) }?;
    let mut pair = Parity::start(native, |host| core.start(host, Some(&content), directories))?;
    assert_eq!(pair.battery()?, [0]);

    // The first pass ends away from the starting column so reset is observable.
    let script = [(false, 7), (true, 8), (true, 7), (true, 6), (false, 5)];
    for pass in 0..2 {
        if pass == 1 {
            pair.reset(LibretroSession::reset)?;
            assert_eq!(pair.battery()?, [5]);
        }
        for (reverse, column) in script {
            let input = if reverse {
                buttons(&[(0, Button::B)])
            } else {
                Frame::default()
            };
            let output = pair.step(input)?;
            assert_eq!(output.configurations, pass + 1);
            assert_eq!(output.audio.len(), 800 * 4);
            // One presentation of a 16x8 RGBA image, after the capture header.
            assert_eq!(&output.video[..12], &[16, 0, 0, 0, 8, 0, 0, 0, 1, 0, 0, 0]);
            let color = if reverse {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 255]
            };
            let start = 12 + 4 * column;
            assert_eq!(output.video[start..start + 4], color);
        }
    }
    assert_eq!(pair.battery()?, [10]);
    let checkpoint = pair.checkpoint()?;
    assert_eq!(checkpoint, [6]);
    pair.restore_battery(&[254])?;
    assert_eq!(pair.export.options()[0].key, "pulse_stride");
    assert!(pair.export.set_option("pulse_stride", "3").is_err());
    assert!(pair.native.set_option("pulse_stride", "3").is_err());
    pair.export.set_option("pulse_stride", "2")?;
    pair.native.set_option("pulse_stride", "2")?;

    for (i, column) in [6, 8, 6].into_iter().enumerate() {
        if i == 2 {
            pair.restore(&checkpoint)?;
            // The live host counter wrapped and must not rewind with the column.
            assert_eq!(pair.battery()?, [0]);
        }
        let output = pair.step(Frame::default())?;
        let start = 12 + 4 * column;
        assert_eq!(output.video[start..start + 4], [0, 255, 0, 255]);
        assert_eq!(pair.battery()?, [255u8.wrapping_add(i as u8)]);
    }
    // The stride setting also survived the restore.
    assert_eq!(pair.checkpoint()?, [8]);
    pair.close(LibretroSession::close)?;
    Ok(())
}
