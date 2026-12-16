mod support;

use std::fs;

use retroflux_audio::AudioRecorder;
use retroflux_core::{Host, Step};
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
    session.close(&mut exported.host()).unwrap();
}
