//! Synthetic boot bytes affect the machine's initial output on both load paths.
#![allow(unsafe_code)]

#[allow(dead_code)]
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::cell::Cell;
use std::ffi::{CString, c_char, c_void};
use std::{fs, ptr};

use retroflux_core::{
    AudioSink, AvSink, Control, Host, InputSource, Session, StereoSample, VideoFrame, VideoSink,
};
use retroflux_libretro_export::{export_core, sys};
use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, Emulator, Firmware, FirmwareRequirement, FrameContext,
    Geometry, NativeSession, Step,
};

struct Tone(i16);

impl Emulator for Tone {
    const INFO: CoreInfo = CoreInfo {
        name: "Tone",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const FIRMWARE: &'static [FirmwareRequirement] = &[
        FirmwareRequirement {
            name: "tone",
            size: 2,
            required: true,
        },
        FirmwareRequirement {
            name: "extra",
            size: 1,
            required: false,
        },
    ];
    fn load(_: Content<'_>) -> Result<Self, CoreError> {
        Err("missing firmware".into())
    }
    fn load_with_firmware(
        _: Content<'_>,
        _: &[(&str, &str)],
        firmware: Firmware<'_>,
    ) -> Result<Self, CoreError> {
        let [base, 1] = firmware.get("tone").unwrap() else {
            return Err("unsupported revision".into());
        };
        Ok(Self(
            i16::from(*base) + i16::from(firmware.get("extra").unwrap_or(&[0])[0]),
        ))
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 48000.,
        }
    }
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        frame.write_audio_pairs(&[[self.0, -self.0]])?;
        Ok(Step::Continue)
    }
    fn reset(&mut self) {}
}

export_core!(Tone, Xrgb1555);

// SAFETY: declarations match the generated ABI.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_set_audio_sample(cb: sys::retro_audio_sample_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_run();
    fn retro_unload_game();
    fn retro_deinit();
}

thread_local! {
    static SAMPLE: Cell<Option<StereoSample>> = const { Cell::new(None) };
    static DIRECTORY: Cell<*const c_char> = const { Cell::new(ptr::null()) };
    static SUPPORTED: Cell<bool> = const { Cell::new(true) };
}

unsafe extern "C" fn environment(cmd: u32, data: *mut c_void) -> bool {
    if cmd == sys::RETRO_ENVIRONMENT_GET_SYSTEM_DIRECTORY {
        // SAFETY: writable pointer slot; test keeps the directory alive through deinit.
        unsafe { data.cast::<*const c_char>().write(DIRECTORY.get()) };
        return SUPPORTED.get();
    }
    cmd == sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME
}

#[derive(Default)]
struct Sink(Vec<StereoSample>);
impl AvSink for Sink {
    fn configure(&mut self, _: AvInfo) -> bool {
        true
    }
}
impl AudioSink for Sink {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        self.0.extend_from_slice(samples);
        samples.len()
    }
}
impl VideoSink for Sink {
    fn submit_frame(&mut self, _: VideoFrame<'_>) {}
}
impl InputSource for Sink {
    fn poll(&mut self) {}
    fn state(&self, _: u32, _: Control) -> i16 {
        0
    }
}

fn parity(files: &[(&str, &[u8])], expected: i16) {
    let mut native = NativeSession::<Tone>::load_with_firmware(Content::None, &[], files).unwrap();
    let mut audio = Sink::default();
    native
        .step(&mut Host {
            av: &mut Sink::default(),
            input: &mut Sink::default(),
            video: &mut Sink::default(),
            audio: &mut audio,
        })
        .unwrap();
    assert_eq!(
        audio.0,
        [StereoSample {
            left: expected,
            right: -expected
        }]
    );
    // SAFETY: single owner; no content and live callbacks.
    unsafe {
        assert!(retro_load_game(ptr::null()));
        retro_run();
        assert_eq!(SAMPLE.take(), Some(audio.0[0]));
        retro_unload_game();
    }
}

#[test]
fn relative_system_directory_cannot_load_valid_firmware_from_the_working_directory() {
    const CHILD: &str = "RETROFLUX_RELATIVE_FIRMWARE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let dir = support::TestDir::new("relative-firmware");
        fs::write(dir.0.join("tone"), [4, 1]).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("relative_system_directory")
            .arg("--nocapture")
            .env(CHILD, "1")
            .current_dir(&dir.0)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("system directory must be absolute")
        );
        return;
    }
    DIRECTORY.set(c".".as_ptr());
    // SAFETY: sole owner of generated functions and static directory string throughout.
    unsafe {
        retro_set_environment(Some(environment));
        retro_init();
        assert!(!retro_load_game(ptr::null()));
        retro_deinit();
    }
}

#[test]
fn export_reloads_only_declared_regular_files_and_does_not_cache_failures_or_bytes() {
    let dir = support::TestDir::new("firmware");
    let root = &dir.0;
    let path = CString::new(root.to_str().unwrap()).unwrap();
    let tone = root.join("tone");
    let extra = root.join("extra");
    extern "C" fn poll() {}
    extern "C" fn sample(left: i16, right: i16) {
        SAMPLE.set(Some(StereoSample { left, right }));
    }
    // SAFETY: sole owner of generated functions and live directory string throughout.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_set_audio_sample(Some(sample));
        retro_init();
        for missing in [ptr::null(), c"".as_ptr(), c".".as_ptr(), path.as_ptr()] {
            DIRECTORY.set(missing);
            assert!(!retro_load_game(ptr::null()));
        }
        fs::write(&tone, [4, 1]).unwrap();
        SUPPORTED.set(false);
        assert!(!retro_load_game(ptr::null()));
        SUPPORTED.set(true);
        fs::write(&extra, [3]).unwrap();
        parity(&[("tone", &[4, 1]), ("extra", &[3])], 7);
        fs::write(&extra, [3, 0]).unwrap();
        assert!(!retro_load_game(ptr::null()));
        fs::remove_file(&extra).unwrap();
        #[cfg(unix)]
        {
            fs::write(root.join("valid"), [3]).unwrap();
            for target in ["valid", "missing"] {
                std::os::unix::fs::symlink(target, &extra).unwrap();
                assert!(!retro_load_game(ptr::null()));
                fs::remove_file(&extra).unwrap();
            }
        }
        parity(&[("tone", &[4, 1])], 4);
        for invalid in [&[2][..], &[2, 2], &[2, 1, 0]] {
            fs::write(&tone, invalid).unwrap();
            assert!(!retro_load_game(ptr::null()));
        }
        fs::remove_file(&tone).unwrap();
        assert!(!retro_load_game(ptr::null()));
        fs::write(&tone, [6, 1]).unwrap();
        parity(&[("tone", &[6, 1])], 6);
        retro_deinit();
    }
}
