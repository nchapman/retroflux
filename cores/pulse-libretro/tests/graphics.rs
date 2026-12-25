//! `mise run sdk:graphics` builds this checkout's trusted Pulse cdylib first.
#![cfg(all(
    any(
        feature = "gl",
        feature = "vulkan",
        all(feature = "gles", target_os = "linux")
    ),
    any(target_os = "macos", target_os = "linux")
))]
#![allow(unsafe_code)]

use retroflux_audio::AudioRecorder;
use retroflux_core::{PixelFormat, VideoFrame};
use retroflux_libretro::{HardwareApi, OffscreenVideo};
use retroflux_pulse::{Pulse, REVERSE};
use retroflux_sdk::{Api, Content, Graphics};
use retroflux_test_host::TestHost;
use retroflux_video::FrameRecorder;

fn colors(frame: VideoFrame<'_>) -> Vec<u32> {
    assert_eq!((frame.width, frame.height), (16, 8));
    let mut colors = Vec::new();
    for row in frame.data.chunks(frame.pitch).take(8) {
        match frame.format {
            PixelFormat::Rgb565 => colors.extend(row[..32].as_chunks::<2>().0.iter().map(|word| {
                match u16::from_ne_bytes(*word) {
                    0 => 0,
                    0x07e0 => 0x00ff00,
                    0xf800 => 0xff0000,
                    other => panic!("unexpected RGB565 {other:x}"),
                }
            })),
            PixelFormat::Xrgb8888 => colors.extend(
                row[..64]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|word| u32::from_ne_bytes(*word) & 0xffffff),
            ),
            _ => panic!("unexpected format"),
        }
    }
    colors
}

fn compare(api: HardwareApi, expected_api: Api) {
    eprintln!("Pulse parity: {api:?}, expecting {expected_api:?}");
    use retroflux_core::{Host, SaveRam, SaveState, Session, Step};
    use retroflux_input::ScriptedInput;
    use retroflux_libretro::{Directories, LibretroCore};
    use retroflux_test_host::LatestAv;
    use std::env::{
        consts::{DLL_PREFIX, DLL_SUFFIX},
        current_exe,
    };

    let mut software = TestHost::<Pulse>::load(Content::None).unwrap();
    let mut native = TestHost::<Pulse>::load_streaming(
        Content::None,
        OffscreenVideo::with_api(FrameRecorder::default(), api),
        AudioRecorder::default(),
    )
    .unwrap();
    native.run_frames(0).unwrap();
    assert_eq!(native.video.backend(), None);

    let library = current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(format!("{DLL_PREFIX}retroflux_pulse_libretro{DLL_SUFFIX}"));
    // SAFETY: Only our newly built Pulse is loaded. Its exporter clears TLS
    // on deinit and compare closes each session before starting another.
    let mut core = unsafe { LibretroCore::open_reusable(library) }.unwrap();
    core.set_hardware_api(api);
    let dir = tempfile::tempdir().unwrap();
    let directories = Directories {
        system: dir.path().join("system"),
        save: dir.path().join("save"),
    };
    let mut video = FrameRecorder::default();
    let mut audio = AudioRecorder::default();
    let mut input = ScriptedInput::default();
    let mut av = LatestAv::default();
    macro_rules! host {
        () => {
            &mut Host {
                video: &mut video,
                audio: &mut audio,
                input: &mut input,
                av: &mut av,
            }
        };
    }
    let mut exported = core.start(host!(), None, directories).unwrap();
    let mut snapshot = Vec::new();
    let mut generation = None;
    for index in 0..20 {
        if index == 4 {
            snapshot = software.capture_state().unwrap();
            assert_eq!(native.capture_state().unwrap(), snapshot);
            assert_eq!(exported.capture_state(host!()).unwrap(), snapshot);
        }
        if index == 8 {
            software.restore_state(&snapshot).unwrap();
            native.restore_state(&snapshot).unwrap();
            exported.restore_state(host!(), &snapshot).unwrap();
        }
        if index == 14 {
            software.reset().unwrap();
            native.reset().unwrap();
            exported.reset(host!()).unwrap();
        }
        for pad in [&mut software.input, &mut native.input, &mut input] {
            pad.push([((0, REVERSE), i16::from(index % 3 == 1))].into());
        }
        software.run_frames(1).unwrap();
        native.run_frames(1).unwrap();
        assert_eq!(native.video.backend(), Some(expected_api));
        // Guest reset and state restoration invalidate work, not the device.
        native
            .video
            .work(&mut |current, _, _| {
                if index == 0 {
                    eprintln!("Pulse native {expected_api:?}: {current:?}");
                    generation = Some(current);
                }
                assert_eq!(generation, Some(current));
                Ok(())
            })
            .unwrap();
        assert_eq!(exported.step(host!()).unwrap(), Step::Continue);
        assert_eq!(native.video.readbacks(), index + 1);
        assert_eq!(video.presentations(), index as usize + 1);
        let expected = colors(software.video.last_frame().unwrap());
        assert_eq!(
            colors(native.video.inner().last_frame().unwrap()),
            expected,
            "native frame {index}"
        );
        let loaded = video.last_frame().unwrap();
        // Pulse's only software mode is RGB565. Don't count fallback as hardware.
        assert_eq!(loaded.format, PixelFormat::Xrgb8888);
        assert_eq!(colors(loaded), expected, "exported frame {index}");
        assert_eq!(software.audio.samples(), native.audio.samples());
        assert_eq!(audio.samples(), native.audio.samples());
        let mut ram = [0];
        exported.read_save_ram(host!(), &mut ram).unwrap();
        assert_eq!(software.save_ram().unwrap(), ram);
        assert_eq!(native.save_ram().unwrap(), ram);
        let state = software.capture_state().unwrap();
        assert_eq!(native.capture_state().unwrap(), state);
        assert_eq!(exported.capture_state(host!()).unwrap(), state);
    }
    exported.close(host!()).unwrap();
}

#[test]
#[ignore = "requires the matching Pulse library and hardware devices"]
fn native_and_exported_match_software() {
    #[cfg(feature = "gl")]
    compare(
        HardwareApi::GlCore,
        Api::Gl(retroflux_sdk::GlRequirements::core(3, 3)),
    );
    #[cfg(feature = "vulkan")]
    compare(
        HardwareApi::Vulkan,
        Api::Vulkan(retroflux_sdk::VkRequirements::GRAPHICS_COMPUTE),
    );
    #[cfg(all(feature = "gles", target_os = "linux"))]
    {
        use retroflux_sdk::{GlesRequirements, GlesVersion};
        // Independent of VIDEO: a missing registration must fail, not skip.
        for version in [
            #[cfg(feature = "gles32")]
            GlesVersion::Es32,
            #[cfg(feature = "gles31")]
            GlesVersion::Es31,
            #[cfg(feature = "gles30")]
            GlesVersion::Es30,
            #[cfg(not(any(feature = "gles30", feature = "gles31", feature = "gles32")))]
            GlesVersion::Es20,
        ] {
            compare(
                HardwareApi::Gles(version),
                Api::Gles(GlesRequirements::new(version)),
            );
        }
    }
}
