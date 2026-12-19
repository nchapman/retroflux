//! One game in an existing event loop. Only the owner thread touches the core;
//! the launcher keeps its surface, navigation state and controller backend.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::thread::JoinHandle;

use retroflux_window::{KeyAction, PendingFrame};
use winit::event_loop::EventLoopProxy;

use super::{
    AppResult, Arc, Command, Connection, Directories, Display, DisplayPort, Playback, Presenter,
    SharedPads, StopPlayback, Window, command_loop, describe, mpsc, options, thread,
};

pub(crate) enum Notice {
    Ready,
    Frame,
    Finished,
}

// Also wake a paused or hidden launcher on startup failure or thread panic.
struct OnExit(EventLoopProxy<Notice>);

impl Drop for OnExit {
    fn drop(&mut self) {
        let _ = self.0.send_event(Notice::Finished);
    }
}

pub(crate) struct Game {
    pending: Arc<PendingFrame>,
    startup: Option<(Receiver<DisplayPort>, StopPlayback<Command>)>,
    display: Option<Display>,
    presentation: super::timing::Presentation,
    worker: Option<JoinHandle<Result<(), String>>>,
}

impl Game {
    pub fn start(
        args: clap::ArgMatches,
        title: String,
        proxy: EventLoopProxy<Notice>,
    ) -> AppResult<Self> {
        let (ready, startup) = mpsc::channel();
        let (stop, pacing) = command_loop();
        let worker = thread::Builder::new()
            .name("retroflux-core".into())
            .spawn(move || {
                let exit = OnExit(proxy);
                let path = |name| args.get_one::<PathBuf>(name).unwrap();
                let directories = Directories {
                    system: path("system-dir").clone(),
                    save: path("save-dir").clone(),
                };
                Playback::run(
                    options::CorePath::Library(path("core")),
                    Some(path("content")),
                    directories,
                    None,
                    &args,
                    pacing,
                    |mut port| {
                        // Keep the library's label, including any disambiguating tags.
                        port.game_title = title;
                        ready.send(port).is_ok() && exit.0.send_event(Notice::Ready).is_ok()
                    },
                )
                .and_then(|report| report.pending.commit())
                .map_err(|error| describe(error.as_ref()))
            })?;
        Ok(Self {
            pending: Arc::default(),
            startup: Some((startup, stop)),
            display: None,
            presentation: Default::default(),
            worker: Some(worker),
        })
    }

    pub fn connect(
        &mut self,
        window: Arc<Window>,
        gpu: super::GpuContext,
        pads: SharedPads,
        warmup: super::Prepared,
        proxy: EventLoopProxy<Notice>,
    ) -> AppResult<()> {
        let Some((startup, stop)) = self.startup.take() else {
            // Escape cancelled the launch before the ready event arrived.
            return Ok(());
        };
        let port = startup.try_recv()?;
        let pending = self.pending.clone();
        self.display = Some(port.connect(
            window,
            stop,
            Connection {
                gpu,
                notify: Box::new(move || {
                    if pending.try_queue_notice() {
                        let _ = proxy.send_event(Notice::Frame);
                    }
                }),
                pads: Some(pads),
                warmup: Some(warmup),
            },
        )?);
        Ok(())
    }

    // Notifications also carry menu input and status. Only a consumed
    // video publication proves the core actually reached playback.
    pub fn has_frame(&self) -> bool {
        self.display
            .as_ref()
            .is_some_and(|d| d.frames.timing().is_some())
    }

    pub fn frame_ready(&self) {
        self.pending.notice_received();
        if let Some(display) = &self.display {
            display.window.request_redraw();
        }
    }

    pub fn key(&mut self, action: KeyAction) {
        match action {
            KeyAction::Exit => self.stop(),
            KeyAction::Forward(code, pressed) => {
                if let Some(display) = &mut self.display {
                    display.key(code, pressed);
                }
            }
            KeyAction::Ignore => (),
        }
    }

    pub fn focus(&mut self, focused: bool) {
        if let Some(display) = &mut self.display {
            display.focus(focused);
        }
    }

    pub fn deadline(&self) -> Option<std::time::Instant> {
        self.display.as_ref()?.overlay.deadline()
    }

    pub fn draw(&mut self, window: &Window, presenter: &mut Presenter) -> AppResult<()> {
        if let Some(display) = &mut self.display {
            display.draw(window, presenter, &mut self.presentation)?;
        }
        Ok(())
    }

    fn stop(&mut self) {
        // Disconnect both startup and pacing before joining: the worker may
        // be waiting for its display handshake or paused indefinitely.
        self.startup = None;
        self.display = None;
    }

    pub fn finish(&mut self) -> Result<(), String> {
        self.stop();
        if let Some(worker) = self.worker.take() {
            let result = worker.join();
            self.presentation.report();
            return result.map_err(|_| "emulation thread panicked")?;
        }
        Ok(())
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        if let Err(error) = self.finish() {
            eprintln!("Stopping game: {error}");
        }
    }
}
