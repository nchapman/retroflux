#[path = "../../../tests/support/mod.rs"]
mod support;

use retroflux_audio::AudioRecorder;
use retroflux_core::{Host, Session, Step};
use retroflux_input::{Bindings, Button, LiveInput, PLAYERS, Pad};
use retroflux_libretro::{Directories, LibretroCore};
use retroflux_runtime::PlaybackClock;
use retroflux_video::FrameRecorder;
use retroflux_window::KeyCode::{self, KeyZ, Space};

#[test]
fn mapped_input_controls_exported_pulse_across_the_abi() {
    let temp = support::TestDir::new("live-input");
    let library = support::build_core("retroflux-pulse-libretro");
    #[allow(unsafe_code)]
    // SAFETY: The only plugin in this test process is the workspace Pulse export.
    let core = unsafe { LibretroCore::open(library) }.unwrap();
    let mut bindings: [Bindings<KeyCode>; PLAYERS] = std::array::from_fn(|_| Bindings::default());
    bindings[0].bind_key(Button::B, Some(Space));
    bindings[0].bind_pad(Button::B, Some(Button::A));
    let mut input = LiveInput::new(bindings);
    let mut video = FrameRecorder::default();
    let mut audio = AudioRecorder::default();
    let mut clock = PlaybackClock::default();
    let mut session = core
        .start(
            &mut Host {
                input: &mut input,
                video: &mut video,
                audio: &mut audio,
                av: &mut clock,
            },
            None,
            Directories {
                system: temp.0.join("system"),
                save: temp.0.join("saves"),
            },
        )
        .unwrap();
    let mut pads = [Pad::default(); PLAYERS];
    // Red moves left; green moves right. No display, OS input or gamepad required.
    let mut step = |input: &mut LiveInput<KeyCode>, column: usize, color: u16| {
        let mut host = Host {
            input,
            video: &mut video,
            audio: &mut audio,
            av: &mut clock,
        };
        assert_eq!(session.step(&mut host).unwrap(), Step::Continue);
        let offset = 2 * column;
        assert_eq!(
            video.last_frame().unwrap().data[offset..offset + 2],
            color.to_ne_bytes()
        );
    };
    input.key(KeyZ, true);
    step(&mut input, 0, 0x07e0);
    input.key(Space, true);
    step(&mut input, 1, 0xf800);
    input.focus(false);
    step(&mut input, 0, 0x07e0);
    input.focus(true);
    pads[0].buttons[Button::A as usize] = true;
    input.set_pads(pads);
    step(&mut input, 1, 0xf800);
    input.set_pads([Pad::default(); PLAYERS]);
    step(&mut input, 0, 0x07e0);
    session
        .close(&mut Host {
            input: &mut input,
            video: &mut video,
            audio: &mut audio,
            av: &mut clock,
        })
        .unwrap();
}
