use std::time::{Duration, Instant};

use glow::HasContext;
use retroflux_frontend::emulators::Resolver;
use retroflux_frontend::{Backend, Control, Event, Presentation};
use retroflux_input::{Button, Pad};

use crate::display::Screen;
use crate::{Storage, host};
use retroflux_handheld::Mapping;

#[test]
#[ignore = "requires the matching trusted GLES Pulse cdylib and EGL display"]
fn exported_pulse_samples_the_published_column_across_relaunch() {
    // Cargo's test profile uses the lib-prefixed package filename.
    let exe = std::env::current_exe().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let storage = Storage::local(crate::Profile::Brick, temp.path()).unwrap();
    let mut screen = Screen::new(storage.device.display(), false).unwrap();
    let output = screen.output().unwrap();
    let gl = screen.context();
    let sdl = sdl2::init().unwrap();
    let events = sdl.event().unwrap();
    let mut pump = sdl.event_pump().unwrap();
    for _ in 0..2 {
        let mut app = storage.application([]).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        let mut launch = crate::smoke::fixture_launch(
            &mut app,
            &mut screen,
            storage.device.display().size(),
            end,
            || {
                pump.wait_event_timeout(10);
            },
        )
        .unwrap();
        // Both launches must start at column zero, not the automatic resume.
        launch.fresh = true;
        let plan = Resolver::package(exe.parent().unwrap().parent().unwrap(), &storage.saves)
            .plan(launch)
            .unwrap();
        let wakes = host::Wakes::default();
        let game = host::start(
            plan,
            retroflux_libretro::HardwareApi::SharedGles(output),
            wakes.sender(&events),
        )
        .unwrap();
        app.start(Ok(game));
        app.game().unwrap().set_active(true);
        let mut checked = 0;
        let mut last = 0;
        loop {
            assert!(Instant::now() < end, "Pulse playback timed out");
            if app.game().unwrap().finished() {
                app.close().unwrap();
                panic!("Pulse stopped early");
            }
            if let Some(event) = pump.wait_event_timeout(50) {
                wakes.received(&event);
            }
            let mut row = [0; 1024 * 4];
            let draw = app
                .draw(&mut screen, storage.device.display().size(), || {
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
            // Reveal composites library rows over the sampled scanline.
            if app.game().unwrap().transitioning() {
                continue;
            }
            if let Some(frame) = draw.presented
                && frame.sequence > last
            {
                last = frame.sequence;
                assert!(screen.showing_shared_frame());
                let column = (frame.sequence - 1) as usize % 16;
                for x in 0..16 {
                    let pixel = (64 * x + 32) * 4;
                    let green = if x == column { 255 } else { 0 };
                    assert_eq!(&row[pixel..pixel + 3], &[0, green, 0]);
                }
                checked += 1;
                if checked >= 9 {
                    break;
                }
            }
        }
        app.close().unwrap();
        screen.clear_frame();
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

fn session_trace(log: &str, launch: usize) -> &str {
    // Both launches append to one trace. Before the next reset, even the
    // most recent repeat belongs to the previous core.
    log.split("context_reset").nth(launch).unwrap_or_default()
}

#[test]
fn second_launch_ignores_repeats_from_the_first() {
    let first = "context_reset\nrepeat GLES\nrepeat GLES\ndeinit\ninit\n";
    assert_eq!(session_trace(first, 2), "");
    let second = format!("{first}context_reset\nrepeat GLES\n");
    assert_eq!(session_trace(&second, 2).matches("repeat GLES").count(), 1);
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
    let storage = Storage::card(crate::Profile::Brick, temp.path()).unwrap();
    std::fs::create_dir_all(storage.roms.join("diagnostics")).unwrap();
    let path = storage.roms.join("diagnostics/Hardware.diag");
    std::fs::write(&path, b"test").unwrap();
    let mut screen = Screen::new(storage.device.display(), false).unwrap();
    let output = screen.output().unwrap();
    assert!(Mapping::new(&path, "diag", &storage.roms).is_err());
    let mapping = Mapping::new(&library, "diag", &storage.roms).unwrap();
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
    for launch_number in 1..=2 {
        let mut app = storage.application(mapping.extensions()).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        let launch = crate::smoke::fixture_launch(
            &mut app,
            &mut screen,
            storage.device.display().size(),
            end,
            || {
                pump.wait_event_timeout(10);
            },
        )
        .unwrap();
        let wakes = host::Wakes::default();
        let plan = retroflux_handheld::launch_plan(&storage, launch, Some(&mapping)).unwrap();
        app.start(Ok(host::start(
            plan,
            retroflux_libretro::HardwareApi::SharedGles(output),
            wakes.sender(&events),
        )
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
                // The first wake can precede core initialization and trace creation.
                let log = std::fs::read_to_string(&trace).unwrap_or_default();
                let session = session_trace(&log, launch_number);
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
                .draw(&mut screen, storage.device.display().size(), || {
                    colors = Some((pixel(192), pixel(576)))
                })
                .unwrap();
            // The first retained publication stays behind Reveal. Sample
            // uncovered video before acknowledging and switching sources.
            if app.game().unwrap().transitioning() {
                continue;
            }
            if let Some(frame) = draw.presented {
                assert_eq!(screen.showing_shared_frame(), frame.sequence != 2);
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
                    if !session_trace(&log, launch_number).contains(marker) {
                        continue;
                    }
                    let redraw = app
                        .draw(&mut screen, storage.device.display().size(), || {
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
        app.draw(&mut screen, storage.device.display().size(), || {})
            .unwrap();
        assert!(app.game().unwrap().screen().unwrap().menu_open());
        assert!(screen.showing_shared_frame());
        app.close().unwrap();
        screen.clear_frame();
    }
}
