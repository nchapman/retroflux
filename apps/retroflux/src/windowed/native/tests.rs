use super::super::*;
use retroflux_runtime::StateSlots;
use winit::event_loop::EventLoop;
use winit::platform::wayland::EventLoopBuilderExtWayland;

#[test]
fn paused_redraw_requests_another_wake_only_until_presented() {
    let mut report = Report::default();
    let mut requests = 0;
    for draws in [0, 1] {
        report.finish_redraw(
            retroflux_libretro::NativePresentation {
                draws,
                ..Default::default()
            },
            || requests += 1,
        );
        assert_eq!(requests, 1);
    }
    assert_eq!(report.direct.draws, 1);
    assert_eq!(report.presentations, 0);
}

#[test]
#[ignore = "requires desktop GL and a Wayland display; run alone with the GPU lock"]
fn paused_menu_redraw_and_save_use_one_unfiltered_game_frame() {
    let dir = tempfile::tempdir().unwrap();
    let core = dir.path().join("fixture.so");
    let build = std::process::Command::new("cc")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "-std=c11",
            "-fPIC",
            "-shared",
            "-DWIDTH=64",
            "-DHEIGHT=48",
            "-I../../crates/retroflux-libretro-sys",
            "../../tools/hardware-bench.c",
            "-o",
        ])
        .arg(&core)
        .status()
        .unwrap();
    assert!(build.success());
    let mut args = crate::config::test_config(&[
        "--game-menu",
        "--no-gamepads",
        "--mute",
        "--no-save-ram",
        "--shader",
        "black.wgsl",
    ]);
    args.core = crate::config::CorePath::Single(core);
    args.directories.save = dir.path().to_owned();
    args.directories.system = dir.path().to_owned();
    let events = EventLoop::builder()
        .with_wayland()
        .with_any_thread(true)
        .build()
        .unwrap();
    #[allow(deprecated, reason = "synchronous Wayland test on the window owner")]
    let window = Arc::new(
        events
            .create_window(
                Window::default_attributes()
                    .with_inner_size(winit::dpi::LogicalSize::new(400, 300)),
            )
            .unwrap(),
    );
    let (stop, pacing) = command_loop();
    let (ready, startup) = mpsc::channel();
    let (notice, status) = mpsc::channel();
    // Exactly one advance, then remain paused while the real GameScreen opens,
    // renders and saves. No keyboard injection or emulation timer involved.
    stop.advance();
    let report = thread::scope(|scope| {
        let args = &args;
        let worker = scope.spawn(move || {
            let request = ready.clone();
            Playback::run_window(
                args,
                pacing,
                |port| ready.send(Startup::Ready(Box::new(port))).is_ok(),
                Some(request),
            )
            .map_err(|e| e.to_string())
        });
        let Startup::Window(reply) = startup.recv().unwrap() else {
            panic!("no window request")
        };
        reply.send(window.clone()).unwrap();
        let Startup::Ready(port) = startup.recv().unwrap() else {
            panic!("no display")
        };
        let black = "fn effect(uv: vec2f) -> vec4f { return vec4f(0., 0., 0., 1.); }";
        let (presenter, gpu) =
            Renderer::new(&port, window.clone(), args.scale, vec![black.into()]).unwrap();
        assert!(matches!(presenter, Renderer::Native(_)) && gpu.is_none());
        let display = port
            .connect(
                Platform::Desktop,
                window.clone(),
                stop,
                Connection {
                    gpu,
                    warmup: None,
                    pads: None,
                    notify: Box::new(move || {
                        let _ = notice.send(());
                    }),
                },
            )
            .unwrap();
        let mut presentation = timing::Presentation::default();
        let mut app = Standalone(Some(Active {
            display,
            presenter,
            presentation: &mut presentation,
        }));
        app.key(KeyCode::F1, true);
        status.recv_timeout(Duration::from_secs(5)).unwrap();
        app.draw(&window).unwrap();
        let screen = &app.0.as_ref().unwrap().display.screen;
        assert!(screen.menu_open());
        screen.control.control.command(Command::Save);
        screen.control.control.command(Command::Quit);
        worker.join().unwrap().unwrap()
    });
    assert_eq!(report.stats.steps, 1);
    assert_eq!(report.presentations, 1);
    assert_eq!(report.direct.draws, 2);
    let slots = StateSlots::new(dir.path(), "GL benchmark", "1", None::<&[u8]>).unwrap();
    let preview::Preview::Image(64, 48, rgba) = preview::Preview::read(&slots, 0) else {
        panic!("missing unfiltered state preview")
    };
    // Upper-left amber bar and blue background, not the all-black effect or UI.
    assert_eq!(rgba[0], 255);
    assert_eq!(rgba[2], 0);
    assert_eq!(rgba[47 * 64 * 4 + 2], 102);
}
