//! One native desktop window on the calling thread. Redraws and emulation
//! deadlines are independent: exposing or resizing a window never clocks a core.

use std::error::Error;
use std::sync::Arc;
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, WindowId};

pub use winit::window::Window;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub trait Application {
    /// Return the next deadline, or `None` to present the last frame and exit.
    fn advance(&mut self, now: Instant) -> Result<Option<Instant>>;
    fn draw(&mut self, window: &Window) -> Result<()>;
}

/// Create the presentation state only once the OS supplies a live window.
pub fn run<A: Application>(
    fullscreen: bool,
    init: impl FnOnce(Arc<Window>) -> Result<A>,
) -> Result<()> {
    let mut handler = Handler {
        fullscreen,
        init: Some(init),
        active: None,
        result: Ok(()),
    };
    EventLoop::new()?.run_app(&mut handler)?;
    handler.result
}

struct Handler<F, A> {
    fullscreen: bool,
    init: Option<F>,
    active: Option<Active<A>>,
    result: Result<()>,
}

struct Active<A> {
    app: A,
    window: Arc<Window>,
    next: Instant,
}

impl<F, A: Application> ApplicationHandler for Handler<F, A>
where
    F: FnOnce(Arc<Window>) -> Result<A>,
{
    fn resumed(&mut self, events: &ActiveEventLoop) {
        let Some(init) = self.init.take() else { return };
        let attributes = Window::default_attributes()
            .with_title("Retroflux")
            .with_inner_size(LogicalSize::new(800, 600))
            .with_fullscreen(self.fullscreen.then_some(Fullscreen::Borderless(None)));
        self.result = (|| {
            let window = Arc::new(events.create_window(attributes)?);
            self.active = Some(Active {
                app: init(window.clone())?,
                window,
                next: Instant::now(),
            });
            Ok(())
        })();
        if self.result.is_err() {
            events.exit();
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(Active { app, window, .. }) = &mut self.active else {
            return;
        };
        if id != window.id() || events.exiting() {
            return;
        }
        match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => events.exit(),
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat =>
            {
                match event.logical_key {
                    Key::Named(NamedKey::Escape) => events.exit(),
                    Key::Named(NamedKey::F11) => {
                        let fullscreen = window.fullscreen().is_none();
                        window.set_fullscreen(fullscreen.then_some(Fullscreen::Borderless(None)));
                    }
                    _ => {}
                }
            }
            WindowEvent::Resized(_) | WindowEvent::Occluded(false) => window.request_redraw(),
            WindowEvent::RedrawRequested => {
                if let Err(error) = app.draw(window) {
                    self.result = Err(error);
                    events.exit();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        let Some(Active { app, window, next }) = &mut self.active else {
            return;
        };
        if events.exiting() {
            return;
        }
        let now = Instant::now();
        if now >= *next {
            match app.advance(now) {
                Ok(Some(deadline)) => {
                    *next = deadline;
                    window.request_redraw();
                }
                Ok(None) => {
                    // A minimized window may never receive another redraw event.
                    self.result = app.draw(window);
                    events.exit();
                    return;
                }
                Err(error) => {
                    self.result = Err(error);
                    events.exit();
                    return;
                }
            }
        }
        events.set_control_flow(ControlFlow::WaitUntil(*next));
    }
}
