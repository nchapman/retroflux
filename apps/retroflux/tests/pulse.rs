#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;

use retroflux_audio::AudioRecorder;
use retroflux_core::{Host, SaveRam, SaveState, Step};
use retroflux_input::ScriptedInput;
use retroflux_libretro::{Directories, LibretroCore};
use retroflux_pulse::{Pulse, REVERSE};
use retroflux_runtime::{AvHistory, run_steps};
use retroflux_sdk::Content;
use retroflux_test_host::TestHost;
use retroflux_video::FrameRecorder;

#[derive(Default)]
struct Capture {
    video: FrameRecorder,
    audio: AudioRecorder,
    input: ScriptedInput,
    av: AvHistory,
}

impl Capture {
    fn host(&mut self) -> Host<'_> {
        Host {
            video: &mut self.video,
            audio: &mut self.audio,
            input: &mut self.input,
            av: &mut self.av,
        }
    }
}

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
    let slots = retroflux_runtime::StateSlots::new(
        &directory,
        "Pulse",
        env!("CARGO_PKG_VERSION"),
        Some(&[7][..]),
    )
    .unwrap();
    assert_eq!(slots.load(0).unwrap(), [11]);
    assert_eq!(slots.load(1).unwrap(), [13]);
    let battery = retroflux_runtime::SaveFile::open(&directory, "Pulse", &[7][..], 1).unwrap();
    assert_eq!(fs::read(battery.path()).unwrap(), [6]);
}

#[test]
fn exported_pulse_matches_native_frame_by_frame() {
    let library = support::build_core("retroflux-pulse-libretro");
    let temp = support::TestDir::new("pulse-comparison");
    let dir = &temp.0;
    let content = dir.join("column.pulse");
    fs::write(&content, [7]).unwrap();
    let directories = Directories {
        system: dir.join("system"),
        save: dir.join("save"),
    };

    let mut native = TestHost::<Pulse>::load(Content::Bytes(&[7])).unwrap();
    let mut exported = Capture::default();
    #[allow(unsafe_code)]
    // SAFETY: The only plugin in this process is the trusted workspace Pulse
    // export, built against the libretro ABI with synchronous callbacks.
    let core = unsafe { LibretroCore::open(library) }.unwrap();
    let mut session = core
        .start(&mut exported.host(), Some(&content), directories)
        .unwrap();
    assert_eq!(exported.av.changes().len(), 1);

    // The first pass ends away from the starting column so reset is observable.
    let script = [(0, 7), (1, 8), (1, 7), (1, 6), (0, 5)];
    for pass in 0..2 {
        if pass == 1 {
            native.reset().unwrap();
            session.reset(&mut exported.host()).unwrap();
            assert_eq!(exported.av.changes().len(), 2);
        }
        for (reverse, column) in script {
            native.input.push([((0, REVERSE), reverse)].into());
            exported.input.push([((0, REVERSE), reverse)].into());
            let start = native.audio.samples().len();
            assert_eq!(native.run_frames(1).unwrap(), Step::Continue);
            assert_eq!(
                run_steps(&mut session, &mut exported.host(), 1).unwrap(),
                Step::Continue
            );

            assert_eq!(exported.av.changes(), native.av.changes());
            assert_eq!(exported.video.presentations(), native.video.presentations());
            let frame = exported.video.last_frame().unwrap();
            assert_eq!(frame, native.video.last_frame().unwrap());
            let color: u16 = if reverse == 1 { 0xf800 } else { 0x07e0 };
            assert_eq!(frame.data[2 * column..2 * column + 2], color.to_ne_bytes());
            assert_eq!(exported.audio.samples().len(), start + 800);
            assert_eq!(
                exported.audio.samples()[start..],
                native.audio.samples()[start..]
            );
        }
    }
    // Both resets retained the separate battery-backed frame count.
    assert_eq!(native.session().battery()[0].get(), 10);
    assert_eq!(session.save_ram_size(&mut exported.host()).unwrap(), 1);
    let mut counter = [0];
    session
        .read_save_ram(&mut exported.host(), &mut counter)
        .unwrap();
    assert_eq!(counter, [10]);
    session
        .restore_save_ram(&mut exported.host(), &[254])
        .unwrap();
    native.session().battery()[0].set(254);

    let mut checkpoint = [0];
    native.session().serialize(&mut checkpoint).unwrap();
    assert_eq!(checkpoint, [6]);
    assert_eq!(
        session.capture_state(&mut exported.host()).unwrap(),
        checkpoint
    );
    assert_eq!(session.options()[0].key, "pulse_stride");
    assert!(session.set_option("pulse_stride", "3").is_err());
    assert!(native.session().set_option("pulse_stride", "3").is_err());
    session.set_option("pulse_stride", "2").unwrap();
    native.session().set_option("pulse_stride", "2").unwrap();

    for (i, column) in [6, 8, 6].into_iter().enumerate() {
        if i == 2 {
            session
                .restore_state(&mut exported.host(), &checkpoint)
                .unwrap();
            native.session().unserialize(&checkpoint).unwrap();
        }
        assert_eq!(native.run_frames(1).unwrap(), Step::Continue);
        assert_eq!(
            run_steps(&mut session, &mut exported.host(), 1).unwrap(),
            Step::Continue
        );
        assert_eq!(exported.video.last_frame(), native.video.last_frame());
        let frame = exported.video.last_frame().unwrap();
        assert_eq!(
            frame.data[2 * column..2 * column + 2],
            0x07e0u16.to_ne_bytes()
        );
        assert_eq!(exported.audio.samples(), native.audio.samples());
        session
            .read_save_ram(&mut exported.host(), &mut counter)
            .unwrap();
        assert_eq!(counter, [native.session().battery()[0].get()]);
    }
    assert_eq!(counter, [1]);
    // Settings and battery RAM are not rewound with the saved column.
    assert_eq!(session.capture_state(&mut exported.host()).unwrap(), [8]);
    session.close(&mut exported.host()).unwrap();
}
