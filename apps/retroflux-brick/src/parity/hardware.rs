use std::time::{Duration, Instant};

use glow::HasContext;
use retroflux_frontend::{Backend, Event};
use retroflux_input::Button;

use crate::core::Core;
use crate::display::{SIZE, Screen};
use crate::{Storage, host};

#[test]
#[ignore = "requires an EGL GLES 2 display and the workspace diagnostic cdylib"]
fn shared_gles_core() {
    // The diagnostic library reads its scenario on initialization. Isolate
    // the environment and the resident library from the rest of the suite.
    let temp = tempfile::tempdir().unwrap();
    let trace = temp.path().join("trace");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "parity::hardware::exercise",
            "--ignored",
            "--nocapture",
        ])
        .env("RETROFLUX_SCENARIO", "gles2")
        .env("RETROFLUX_TRACE", &trace)
        .status()
        .unwrap();
    let events = std::fs::read_to_string(trace).unwrap_or_default();
    assert!(status.success(), "{events}");
    for event in [
        "preferred=2 alternatives=false",
        "accepted=true",
        "context_reset",
        "controller port=0 device=1",
        "controller port=1 device=0",
        "controller port=2 device=0",
        "controller port=3 device=0",
        "context_destroy",
        "deinit",
    ] {
        assert_eq!(
            events.lines().filter(|line| *line == event).count(),
            2,
            "{events}"
        );
    }
    assert_eq!(
        events.matches("context_destroy\nunload\ndeinit").count(),
        2,
        "{events}"
    );
}

#[test]
#[ignore = "subprocess for shared_gles_core"]
fn exercise() {
    if std::env::var("RETROFLUX_SCENARIO").as_deref() != Ok("gles2") {
        return;
    }
    let library = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("libretroflux_test_core.so");
    let temp = tempfile::tempdir().unwrap();
    let storage = Storage::local(temp.path()).unwrap();
    std::fs::remove_file(storage.roms.join("Pulse.pulse")).unwrap();
    let path = storage.roms.join("Hardware.diag");
    std::fs::write(&path, b"test").unwrap();
    let mut screen = Screen::new(false).unwrap();
    let output = screen.output().unwrap();
    assert!(Core::new(&path, "diag", &storage.roms, output).is_err());
    let core = Core::new(&library, "diag", &storage.roms, output).unwrap();
    let sdl = sdl2::init().unwrap();
    let events = sdl.event().unwrap();
    let mut pump = sdl.event_pump().unwrap();
    let gl = screen.context();
    let pixel = |y| {
        let mut rgba = [0; 4];
        #[allow(unsafe_code)]
        // SAFETY: Inspect one RGBA8 pixel before swapping the current window.
        unsafe {
            gl.read_pixels(
                512,
                y,
                1,
                1,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut rgba)),
            );
        }
        rgba
    };
    for _ in 0..2 {
        let mut app = storage.application(Some(&core)).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while !app.playable() {
            assert!(Instant::now() < end, "library discovery timed out");
            app.update();
            pump.wait_event_timeout(10);
        }
        app.draw(&mut screen, SIZE, || {}).unwrap();
        let launch = app.input(Event::Button(Button::A, false)).unwrap();
        let wakes = host::Wakes::default();
        app.start(Ok(core
            .start(launch, &storage.saves, wakes.sender(&events))
            .unwrap()));
        app.game().unwrap().set_active(true);
        loop {
            assert!(Instant::now() < end, "hardware playback timed out");
            if app.game().unwrap().finished() {
                app.close().unwrap();
                panic!("core stopped early");
            }
            if let Some(event) = pump.wait_event_timeout(50) {
                wakes.received(&event);
            }
            let mut colors = None;
            let draw = app
                .draw(&mut screen, SIZE, || {
                    colors = Some((pixel(192), pixel(576)))
                })
                .unwrap();
            if let Some(frame) = draw.presented {
                let (lower, upper) = colors.unwrap();
                assert_eq!(lower, [0, 255, 0, 255]);
                assert_eq!(
                    upper,
                    if frame.sequence == 1 {
                        [255, 0, 0, 255]
                    } else {
                        [0, 0, 255, 255]
                    }
                );
                if frame.sequence >= 8 {
                    break;
                }
            }
        }
        app.input(Event::Back);
        app.draw(&mut screen, SIZE, || {}).unwrap();
        assert!(app.game().unwrap().screen().unwrap().menu_open());
        app.close().unwrap();
    }
}
