//! One core slot per process, including after failed startup and teardown.
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use retroflux_audio::AudioRecorder;
use retroflux_core::{
    AudioSink, AvInfo, AvSink, Control, Device, Geometry, Host, InputSource, PixelFormat, Session,
    Step, StereoSample, VideoFrame, VideoSink,
};
use retroflux_input::ScriptedInput;
use retroflux_libretro::{CoreError, Directories, LibretroCore};
use retroflux_runtime::AvHistory;
use retroflux_video::FrameRecorder;

fn c_smoke(library: &Path, dir: &Path) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = root.join("tests/test-core/smoke.c");
    let headers = root.join("crates/retroflux-libretro-sys");
    let binary = dir.join(format!("smoke{}", env::consts::EXE_SUFFIX));
    let msvc = cfg!(target_env = "msvc");
    let compiler = env::var_os("CC").unwrap_or_else(|| if msvc { "cl" } else { "cc" }.into());
    let mut cc = Command::new(compiler);
    cc.current_dir(dir);
    if msvc {
        cc.args(["/nologo", "/std:c11", "/I"])
            .arg(headers)
            .arg(source)
            .arg(library.with_extension("dll.lib"))
            .arg("/Fe:smoke.exe");
    } else {
        cc.args(["-std=c11", "-I"])
            .arg(headers)
            .arg(source)
            .arg(library)
            .arg("-o")
            .arg(&binary);
    }
    assert!(cc.status().expect("compile C ABI smoke test").success());
    if cfg!(windows) {
        fs::copy(library, dir.join(library.file_name().unwrap())).unwrap();
    }
    assert!(
        Command::new(&binary)
            .env("RETROFLUX_SCENARIO", "memory")
            .env_remove("RETROFLUX_TRACE")
            .status()
            .unwrap()
            .success()
    );
    let trace = dir.join("limited.trace");
    let result = Command::new(binary)
        .arg("limited")
        .env("RETROFLUX_SCENARIO", "observe-memory")
        .env("RETROFLUX_TRACE", &trace)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let trace = fs::read_to_string(trace).unwrap();
    for event in [
        "directory role=system accepted=true value=null",
        "directory role=save accepted=true value=0",
        "option key=diagnostic_mode accepted=false value=none",
        "controller port=0 device=1",
        "restore size=4 accepted=true frame=1",
        "input port=1 device=5 index=1 id=0 value=-123",
        "audio submitted=2 consumed=1",
        "pixel requested=rgb565 accepted=false",
        "video format=0rgb1555 width=2 height=2 pitch=6 duplicate=false",
    ] {
        assert!(trace.lines().any(|line| line == event), "{event}: {trace}");
    }
    assert!(!trace.contains("role=save accepted=true value=1"));
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "requires surfaceless EGL with desktop OpenGL Core 3.3"
)]
fn offscreen_gl() {
    let library = support::build_core("retroflux-test-core");
    let temp = support::TestDir::new("offscreen-gl");
    let trace = temp.0.join("trace");
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", "diagnostic", "--nocapture"])
        .env("RETROFLUX_DIAGNOSTIC_CHILD", library)
        .env("RETROFLUX_SCENARIO", "gl-core")
        .env("RETROFLUX_TRACE", &trace)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    let events = fs::read_to_string(trace).unwrap();
    assert!(output.status.success(), "{events}\n{output:?}");
    assert_eq!(
        events.lines().skip(4).collect::<Vec<_>>().join(" "),
        "init load accepted=true av context_reset run run run context_destroy unload deinit"
    );
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(
        report.contains("SET_HW_RENDER (0xe): true=1 false=0"),
        "{report}"
    );
    assert!(report.contains("Output: 2 frames, 1 repeats"), "{report}");
}

#[test]
fn diagnostic() {
    if let Some(library) = env::var_os("RETROFLUX_DIAGNOSTIC_CHILD") {
        let trace = PathBuf::from(env::var_os("RETROFLUX_TRACE").unwrap());
        run_child(
            &env::var("RETROFLUX_SCENARIO").unwrap(),
            Path::new(&library),
            trace.parent().unwrap(),
        );
        return;
    }
    let library = support::build_core("retroflux-test-core");
    let temp = support::TestDir::new("diagnostic");
    let root = &temp.0;
    c_smoke(&library, root);

    let output = Command::new(env!("CARGO_BIN_EXE_retroflux"))
        .current_dir(root)
        .args(["run", "--headless", "--frames", "1", "--core"])
        .arg(&library)
        .env("RETROFLUX_SCENARIO", "bad-step-and-unload")
        .env_remove("RETROFLUX_TRACE")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("off-thread"), "{stderr}");
    assert!(
        stderr.contains("teardown") && stderr.contains("video buffer"),
        "{stderr}"
    );

    const STEP: &str = "init load av run unload deinit";
    for (scenario, expected) in [
        ("off-thread-setter", ""),
        ("off-thread-init", "init deinit"),
        ("off-thread-load", "init load unload accepted=false deinit"),
        ("off-thread-unload", "init load av unload deinit"),
        ("off-thread-deinit", "init load av unload deinit"),
        ("shutdown-setter", ""),
        ("requires-content", "init deinit"),
        ("shutdown-init", "init deinit"),
        ("reject-load", "init load deinit"),
        ("shutdown-load", "init load unload deinit"),
        ("invalid-av", "init load av unload deinit"),
        ("capture-reject-shutdown", "init load av unload deinit"),
        ("reject-shutdown", "init load av unload deinit"),
        ("drop", "init load av unload deinit"),
        (
            "frame-clock",
            "init load av frame-time usec=16666 run frame-time usec=16666 run frame-time usec=16666 run unload deinit",
        ),
        ("bad-unload", "init load av unload deinit"),
        ("path", STEP),
        ("memory", STEP),
        ("xrgb", STEP),
        (
            "gl-rejected",
            "init load accepted=false av run unload deinit",
        ),
        (
            "initial-null",
            "init load av run run run reset av run run run run unload deinit",
        ),
        ("unnegotiated-repeat", STEP),
        ("short-pitch", STEP),
        ("zero-pitch", STEP),
        ("off-thread", STEP),
        ("panic-video", STEP),
        ("panic-audio", STEP),
        ("panic-input", STEP),
        ("panic-av", STEP),
        ("reject-geometry", STEP),
        (
            "play",
            "init load av run reset av run run run unload deinit",
        ),
        ("reset-shutdown", "init load av reset unload deinit"),
    ] {
        let dir = root.join(scenario);
        fs::create_dir(&dir).unwrap();
        let trace = dir.join("trace");
        let output = Command::new(env::current_exe().unwrap())
            .args(["--exact", "diagnostic", "--nocapture"])
            .env("RETROFLUX_DIAGNOSTIC_CHILD", &library)
            .env("RETROFLUX_SCENARIO", scenario)
            .env("RETROFLUX_TRACE", &trace)
            .output()
            .unwrap();
        assert!(output.status.success(), "{scenario}: {output:?}");
        let events = fs::read_to_string(trace).unwrap();
        let mut events = events.lines();
        assert_eq!(events.next(), Some("metadata"), "{scenario}");
        assert_eq!(events.next(), Some("environment"), "{scenario}");
        assert!(
            !String::from_utf8_lossy(&output.stderr).contains("diagnostic: logging to stderr"),
            "{scenario}: {output:?}"
        );
        for name in ["system", "save"] {
            let path = dir.join(name);
            assert!(path.is_dir());
            assert_eq!(
                Path::new(events.next().unwrap()),
                path.canonicalize().unwrap()
            );
        }
        assert_eq!(events.collect::<Vec<_>>().join(" "), expected, "{scenario}");
    }
}

const INITIAL: AvInfo = AvInfo {
    geometry: Geometry {
        width: 2,
        height: 2,
        aspect_ratio: None,
    },
    frames_per_second: 60.0,
    sample_rate_hz: 48_000.0,
};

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

    fn check_pixels(&self, format: PixelFormat) {
        let frame = self.video.last_frame().unwrap();
        assert_eq!(
            (frame.width, frame.height, frame.pitch, frame.format),
            (2, 2, 6, format)
        );
        // Row padding belongs to the core and need not be read by the frontend.
        assert_eq!(frame.data[..4], [1u16, 2].map(u16::to_ne_bytes).concat());
        assert_eq!(frame.data[6..10], [3u16, 4].map(u16::to_ne_bytes).concat());
    }
}

struct PanicSink {
    called: bool,
}
impl AvSink for PanicSink {
    fn configure(&mut self, _: AvInfo) -> bool {
        self.called = true;
        panic!("intentional AV panic")
    }
}
impl InputSource for PanicSink {
    fn poll(&mut self) {
        self.called = true;
        panic!("intentional input panic")
    }
    fn state(&self, _: u32, _: Control) -> i16 {
        unreachable!("no further host calls after a failed poll")
    }
}
impl AudioSink for PanicSink {
    fn write_samples(&mut self, _: &[StereoSample]) -> usize {
        self.called = true;
        panic!("intentional audio panic")
    }
}
impl VideoSink for PanicSink {
    fn submit_frame(&mut self, _: VideoFrame<'_>) {
        self.called = true;
        panic!("intentional video panic")
    }
}

fn run_child(scenario: &str, library: &Path, dir: &Path) {
    let directories = Directories {
        system: dir.join("system"),
        save: dir.join("save"),
    };
    let content = dir.join("test content.diag");
    let content = matches!(scenario, "memory" | "path").then(|| {
        fs::write(&content, b"test\0data").unwrap();
        content.as_path()
    });
    let mut capture = Capture::default();
    let axis = Control {
        device: Device::Analog,
        index: 1,
        id: 0,
    };
    let button = Control {
        device: Device::Joypad,
        index: 0,
        id: 8,
    };
    capture
        .input
        .push([((1, axis), -321), ((0, button), 1)].into());
    capture.input.push([((1, axis), 456)].into());
    #[allow(unsafe_code)]
    // SAFETY: The parent built this trusted diagnostic and linked it against
    // the public C API. All callbacks (including the joined worker) are scoped.
    let mut core = unsafe { LibretroCore::open(library) }.unwrap();
    if scenario == "gl-core" {
        core.on_compatibility_report(|report| println!("{report}"));
    }
    if scenario == "frame-clock" {
        core.set_realtime(true);
        core.set_pacing(retroflux_libretro::Pacing::Normal);
    }
    let start = core.start(&mut capture.host(), content, directories);
    if matches!(
        scenario,
        "off-thread-setter" | "off-thread-init" | "off-thread-load"
    ) {
        assert!(matches!(start, Err(CoreError::Callback(reason)) if reason.contains("off-thread")));
        return;
    }
    if matches!(
        scenario,
        "shutdown-setter"
            | "shutdown-init"
            | "requires-content"
            | "shutdown-load"
            | "reject-load"
            | "invalid-av"
    ) {
        assert!(start.is_err());
        return;
    }
    let mut session = start.unwrap();
    assert_eq!(capture.av.changes(), &[INITIAL]);
    match scenario {
        "drop" => return,
        "frame-clock" => {
            use retroflux_libretro::Pacing;
            session.step(&mut capture.host()).unwrap();
            // A pause with no intervening retro_run must still reset wall time.
            session.set_pacing(Pacing::FrameStepping);
            session.set_pacing(Pacing::Normal);
            session.step(&mut capture.host()).unwrap();
            session.set_fast_forward_ratio(Some(2.0));
            session.step(&mut capture.host()).unwrap();
        }
        "reject-shutdown" | "capture-reject-shutdown" => {
            use retroflux_core::{SaveRam, SaveState};
            let result = if scenario == "reject-shutdown" {
                session.restore_state(&mut capture.host(), &[0; 4])
            } else {
                session.capture_state(&mut capture.host()).map(drop)
            };
            assert!(matches!(result, Err(CoreError::SaveState(_))));
            assert!(matches!(
                session.save_ram_size(&mut capture.host()),
                Err(CoreError::Ended)
            ));
        }
        "reset-shutdown" => {
            use retroflux_core::SaveRam;
            assert!(matches!(
                session.reset(&mut capture.host()),
                Err(CoreError::Shutdown)
            ));
            // Clean shutdown must still allow final reads, without reviving the session.
            assert_eq!(session.save_ram_size(&mut capture.host()).unwrap(), 0);
            assert!(matches!(
                session.step(&mut capture.host()),
                Err(CoreError::Ended)
            ));
        }
        "off-thread-unload" | "off-thread-deinit" => {
            assert!(
                matches!(session.close(&mut capture.host()), Err(CoreError::Callback(reason)) if reason.contains("off-thread"))
            );
            return;
        }
        "reject-geometry" => {
            assert_eq!(session.step(&mut capture.host()).unwrap(), Step::Continue);
            assert_eq!(capture.av.changes(), &[INITIAL]);
            capture.check_pixels(PixelFormat::Xrgb1555);
        }
        "bad-unload" => {
            assert!(session.close(&mut capture.host()).is_err());
            return;
        }
        "gl-core" => {
            for rgb in [0xff0000, 0xff0000, 0x0000ff] {
                assert_eq!(session.step(&mut capture.host()).unwrap(), Step::Continue);
                let frame = capture.video.last_frame().unwrap();
                assert_eq!(frame.format, PixelFormat::Xrgb8888);
                assert_eq!((frame.width, frame.height), (2, 2));
                for (y, expected) in [rgb, 0x00ff00].into_iter().enumerate() {
                    let row = &frame.data[y * frame.pitch..][..8];
                    for &pixel in row.as_chunks::<4>().0 {
                        assert_eq!(u32::from_ne_bytes(pixel) & 0xffffff, expected);
                    }
                }
            }
        }
        "gl-rejected" => {
            assert!(matches!(
                session.step(&mut capture.host()),
                Err(CoreError::Callback(_))
            ));
            assert_eq!(capture.video.presentations(), 0);
        }
        "xrgb" => {
            assert_eq!(session.step(&mut capture.host()).unwrap(), Step::Continue);
            let frame = capture.video.last_frame().unwrap();
            assert_eq!((frame.format, frame.pitch), (PixelFormat::Xrgb8888, 8));
            assert_eq!(frame.data, [1u32, 2, 3, 4].map(u32::to_ne_bytes).concat());
        }
        "initial-null" => {
            for before in [0, 1] {
                if before == 1 {
                    session.reset(&mut capture.host()).unwrap();
                }
                // Neither a fresh sink nor one retaining pre-reset pixels may
                // present anything until the core submits new pixels.
                for expected in [before, before, before + 1] {
                    assert_eq!(session.step(&mut capture.host()).unwrap(), Step::Continue);
                    assert_eq!(capture.video.presentations(), expected);
                }
                capture.check_pixels(PixelFormat::Xrgb1555);
            }
            // Once pixels have arrived, a missing repeat source is an error.
            capture.video = FrameRecorder::default();
            assert!(matches!(
                session.step(&mut capture.host()),
                Err(CoreError::Callback(_))
            ));
        }
        "unnegotiated-repeat" => {
            assert!(session.step(&mut capture.host()).is_err());
            assert_eq!(capture.video.presentations(), 1);
            assert!(session.reset(&mut capture.host()).is_err());
        }
        "path" | "memory" | "play" => {
            assert_eq!(session.step(&mut capture.host()).unwrap(), Step::Continue);
            capture.check_pixels(if scenario == "play" {
                PixelFormat::Xrgb1555
            } else {
                PixelFormat::Rgb565
            });
            let first = StereoSample {
                left: -321,
                right: 1,
            };
            let counter = |n| StereoSample { left: -7, right: n };
            if scenario == "path" {
                assert_eq!(capture.audio.samples(), &[first]);
            } else {
                assert_eq!(capture.audio.samples(), &[first, counter(0)]);
            }
            if scenario == "play" {
                session.reset(&mut capture.host()).unwrap();
                for count in [2, 3] {
                    assert_eq!(session.step(&mut capture.host()).unwrap(), Step::Continue);
                    assert_eq!(capture.video.presentations(), count);
                    capture.check_pixels(PixelFormat::Xrgb1555);
                }
                assert_eq!(session.step(&mut capture.host()).unwrap(), Step::Shutdown);
                assert!(session.step(&mut capture.host()).is_err());
                let neutral = StereoSample { left: 0, right: 0 };
                assert_eq!(
                    capture.audio.samples(),
                    &[
                        first,
                        counter(0),
                        StereoSample {
                            left: 456,
                            right: 0
                        },
                        counter(0),
                        neutral,
                        counter(1),
                        neutral,
                        counter(2)
                    ]
                );
                assert_eq!(
                    capture.av.changes(),
                    &[
                        INITIAL,
                        INITIAL,
                        AvInfo {
                            geometry: Geometry {
                                width: 1,
                                height: 2,
                                aspect_ratio: Some(1.5)
                            },
                            ..INITIAL
                        },
                        AvInfo {
                            geometry: Geometry {
                                width: 3,
                                height: 1,
                                aspect_ratio: None
                            },
                            frames_per_second: 50.0,
                            sample_rate_hz: 44_100.0
                        },
                    ]
                );
                assert_eq!(capture.video.presentations(), 4);
                assert_eq!(
                    capture.video.last_frame().unwrap().data,
                    [1u16, 2, 99].map(u16::to_ne_bytes).concat()
                );
            }
        }
        _ => {
            let mut sink = PanicSink { called: false };
            let mut host = capture.host();
            match scenario {
                "panic-video" => host.video = &mut sink,
                "panic-audio" => host.audio = &mut sink,
                "panic-input" => host.input = &mut sink,
                "panic-av" => host.av = &mut sink,
                "short-pitch" | "zero-pitch" | "off-thread" => (),
                _ => panic!("unknown scenario: {scenario}"),
            }
            let Err(CoreError::Callback(reason)) = session.step(&mut host) else {
                panic!("expected callback failure");
            };
            assert_eq!(sink.called, scenario.starts_with("panic-"));
            if sink.called {
                assert!(reason.contains("panicked"), "{reason}");
            }
            assert!(matches!(
                session.step(&mut capture.host()),
                Err(CoreError::Ended)
            ));
            assert_eq!(capture.video.presentations(), 0);
        }
    }
    session.close(&mut capture.host()).unwrap();
}
