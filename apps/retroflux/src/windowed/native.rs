//! Create the window before retro_load_game so Vulkan device negotiation can
//! include its actual presentation surface. No wgpu adapter or frame wakeups.

use super::*;

pub(super) fn run(args: &LaunchConfig) -> AppResult<()> {
    let (stop, pacing) = command_loop();
    let (ready, startup) = mpsc::channel();
    let (send, receive) = mpsc::channel();
    thread::scope(|scope| -> AppResult<()> {
        let worker = thread::Builder::new()
            .name("retroflux-core".into())
            .spawn_scoped(scope, move || {
                // Hold Wake through teardown, including early returns and panics.
                let (window, _wake) = receive
                    .recv()
                    .map_err(|_| "window unavailable".to_owned())?;
                Playback::run_window(args, pacing, |port| ready.send(port).is_ok(), Some(window))
                    .map_err(|error| describe(error.as_ref()))
            })?;
        let display = retroflux_window::run(args.fullscreen, move |window, wake| {
            send.send((window.clone(), wake))
                .map_err(|_| "core unavailable")?;
            let port = startup.recv().map_err(|_| "native startup failed")?;
            let display = port.connect(
                Platform::Desktop,
                window,
                stop,
                Connection {
                    gpu: None,
                    warmup: None,
                    notify: Box::new(|| {}),
                    pads: None,
                },
            )?;
            Ok(Events(display))
        });
        let result = worker
            .join()
            .unwrap_or_else(|_| Err("emulation thread panicked".into()));
        let draws = result.as_ref().map_or(0, |report| {
            report.direct.report_native();
            report.direct.draws
        });
        finish_window(display, result, draws)
    })
}

struct Events(Display);

impl Application for Events {
    fn key(&mut self, code: KeyCode, pressed: bool) {
        self.0.key(code, pressed);
    }

    fn focus(&mut self, focused: bool) {
        self.0.focus(focused);
    }

    fn draw(&mut self, _: &Window) -> AppResult<()> {
        // The compositor keeps the last buffer between hardware callbacks.
        Ok(())
    }
}
