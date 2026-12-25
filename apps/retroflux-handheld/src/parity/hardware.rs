use std::time::{Duration, Instant};

use glow::HasContext;
use retroflux_frontend::{Backend, Control, Event};
use retroflux_input::{Button, Pad};

use crate::core::Core;
use crate::display::Screen;
use crate::{Storage, host};

#[test]
#[ignore = "requires an EGL GLES 2 display"]
fn native_pulse_samples_the_published_column_across_relaunch() {
    check_pulse(false);
}

#[test]
#[ignore = "requires the matching trusted GLES Pulse cdylib and EGL display"]
fn exported_pulse_samples_the_published_column_across_relaunch() {
    check_pulse(true);
}

fn check_pulse(exported: bool) {
    let temp = tempfile::tempdir().unwrap();
    let storage = Storage::local(crate::Device::Brick, temp.path()).unwrap();
    let mut screen = Screen::new(storage.device, false).unwrap();
    let output = screen.output().unwrap();
    let gl = screen.context();
    let sdl = sdl2::init().unwrap();
    let events = sdl.event().unwrap();
    let mut pump = sdl.event_pump().unwrap();
    for _ in 0..2 {
        let mut app = storage.application([]).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while !app.playable() {
            assert!(Instant::now() < end, "Pulse discovery timed out");
            app.update();
            pump.wait_event_timeout(10);
        }
        app.draw(&mut screen, storage.device.size(), || {}).unwrap();
        let launch = app.input(Event::Button(Button::A, false)).unwrap();
        let wakes = host::Wakes::default();
        let wake = wakes.sender(&events);
        let game = if exported {
            // Use the worker's public libretro path directly. The production
            // extension map deliberately reserves .pulse for the native SDK.
            retroflux_native::Game::start_libretro(
                launch,
                &storage.saves,
                move || {
                    let library = std::env::current_exe()
                        .unwrap()
                        .parent()
                        .unwrap()
                        .parent()
                        .unwrap()
                        .join("libretroflux_pulse_libretro.so");
                    #[allow(unsafe_code)]
                    // SAFETY: The graphics gate builds this checkout's trusted Pulse export.
                    // Each launch is closed and joined before reopening on a new worker.
                    let mut core =
                        unsafe { retroflux_libretro::LibretroCore::open_reusable(library) }
                            .map_err(|e| e.to_string())?;
                    core.set_hardware_api(retroflux_libretro::HardwareApi::SharedGles(output));
                    Ok(core)
                },
                wake,
            )
        } else {
            retroflux_native::Game::start_gles(launch, &storage.saves, wake, output)
        }
        .unwrap();
        app.start(Ok(game));
        app.game().unwrap().set_active(true);
        loop {
            assert!(Instant::now() < end, "Pulse playback timed out");
            if let Some(event) = pump.wait_event_timeout(50) {
                wakes.received(&event);
            }
            let mut row = [0; 1024 * 4];
            let draw = app
                .draw(&mut screen, storage.device.size(), || {
                    #[allow(unsafe_code)]
                    // SAFETY: The Brick window is current. Inspect its center
                    // scanline before swap, not the producer's source texture.
                    unsafe {
                        gl.read_pixels(
                            0,
                            384,
                            1024,
                            1,
                            glow::RGBA,
                            glow::UNSIGNED_BYTE,
                            glow::PixelPackData::Slice(Some(&mut row)),
                        );
                    }
                })
                .unwrap();
            if let Some(frame) = draw.presented {
                assert!(screen.showing_shared_frame());
                let column = (frame.sequence - 1) as usize % 16;
                for x in 0..16 {
                    let pixel = (64 * x + 32) * 4;
                    let green = if x == column { 255 } else { 0 };
                    assert_eq!(&row[pixel..pixel + 3], &[0, green, 0]);
                }
                if frame.sequence >= 9 {
                    break;
                }
            }
        }
        app.close().unwrap();
    }
}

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
    let storage = Storage::local(crate::Device::Brick, temp.path()).unwrap();
    std::fs::remove_file(storage.roms.join("Pulse.pulse")).unwrap();
    let path = storage.roms.join("Hardware.diag");
    std::fs::write(&path, b"test").unwrap();
    let mut screen = Screen::new(storage.device, false).unwrap();
    let output = screen.output().unwrap();
    assert!(Core::new(&path, "diag", &storage.roms, Ok(output)).is_err());
    let core = Core::new(&library, "diag", &storage.roms, Ok(output)).unwrap();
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
    let trace = std::env::var_os("RETROFLUX_TRACE").unwrap();
    for _ in 0..2 {
        let mut app = storage.application(core.extensions()).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while !app.playable() {
            assert!(Instant::now() < end, "library discovery timed out");
            app.update();
            pump.wait_event_timeout(10);
        }
        app.draw(&mut screen, storage.device.size(), || {}).unwrap();
        let launch = app.input(Event::Button(Button::A, false)).unwrap();
        let wakes = host::Wakes::default();
        app.start(Ok(core
            .start(launch, &storage.saves, wakes.sender(&events))
            .unwrap()));
        app.game().unwrap().pad(Pad::default()); // Release the launch button.
        app.game().unwrap().set_active(true);
        let mut acknowledged = 0;
        let mut checked_indicator = false;
        loop {
            assert!(
                Instant::now() < end,
                "hardware playback timed out waiting for {}:\n{}",
                match acknowledged {
                    0 => "repeat GLES",
                    1 => "repeat software",
                    _ => "GLES after software",
                },
                std::fs::read_to_string(&trace).unwrap_or_default()
            );
            if app.game().unwrap().finished() {
                app.close().unwrap();
                panic!("core stopped early");
            }
            if let Some(event) = pump.wait_event_timeout(50) {
                wakes.received(&event);
            }
            if !checked_indicator {
                // The second repeat guarantees the first completed. Read both
                // status updates before draw drains them, without another action.
                let log = std::fs::read_to_string(&trace).unwrap();
                let session = log.rsplit("context_reset").next().unwrap();
                if session.matches("repeat GLES").count() < 2 {
                    continue;
                }
                let control = &mut app.game().unwrap().screen().unwrap().control;
                let indicators: Vec<_> = std::iter::from_fn(|| control.status())
                    .map(|status| status.indicator)
                    .collect();
                assert_eq!(indicators, [Some("Fast forward"), None]);
                checked_indicator = true;
            }
            let mut colors = None;
            let draw = app
                .draw(&mut screen, storage.device.size(), || {
                    colors = Some((pixel(192), pixel(576)))
                })
                .unwrap();
            if let Some(frame) = draw.presented {
                let (lower, upper) = colors.unwrap();
                let expected = match frame.sequence {
                    1 => ([0, 255, 0, 255], [255, 0, 0, 255]),
                    2 => ([0, 255, 255, 255], [255, 255, 0, 255]),
                    _ => ([0, 255, 0, 255], [0, 0, 255, 255]),
                };
                assert_eq!((lower, upper), expected, "publication {}", frame.sequence);
                if frame.sequence <= 2 && frame.sequence > acknowledged {
                    // NULL callbacks don't publish. Wait for one in this session,
                    // then redraw the retained image before allowing a switch.
                    let marker = if frame.sequence == 1 {
                        "repeat GLES"
                    } else {
                        "repeat software"
                    };
                    let log = std::fs::read_to_string(&trace).unwrap();
                    if !log.rsplit("context_reset").next().unwrap().contains(marker) {
                        continue;
                    }
                    let redraw = app
                        .draw(&mut screen, storage.device.size(), || {
                            assert_eq!((pixel(192), pixel(576)), expected);
                        })
                        .unwrap();
                    assert_eq!(redraw.presented.unwrap().sequence, frame.sequence);
                    assert_eq!(frame.sequence, acknowledged + 1);
                    acknowledged = frame.sequence;
                    let mut pad = Pad::default();
                    pad.buttons[Button::A as usize] = acknowledged == 1;
                    app.game().unwrap().pad(pad);
                }
                // Exercise eight shared frames in addition to the software upload.
                if frame.sequence >= 9 {
                    assert_eq!(acknowledged, 2);
                    break;
                }
            }
        }
        app.input(Event::Back);
        app.draw(&mut screen, storage.device.size(), || {}).unwrap();
        assert!(app.game().unwrap().screen().unwrap().menu_open());
        app.close().unwrap();
    }
}
