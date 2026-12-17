//! Desktop events and presentation only. The window never drives emulation.

use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::PhysicalKey;
use winit::window::{Fullscreen, WindowId};

pub use winit::keyboard::KeyCode;
pub use winit::window::Window;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Switch the live window between windowed and borderless fullscreen.
pub fn toggle_fullscreen(window: &Window) {
    let fullscreen = window.fullscreen().is_none();
    window.set_fullscreen(fullscreen.then_some(Fullscreen::Borderless(None)));
}

pub trait Application {
    fn draw(&mut self, window: &Window) -> Result<()>;
    fn key(&mut self, code: KeyCode, pressed: bool);
    fn focus(&mut self, focused: bool);

    /// Request a redraw when a transient UI element expires, even during pause.
    fn redraw_deadline(&self) -> Option<Instant> {
        None
    }
}

enum Notice {
    Frame,
    Finished,
}

/// A single producer can notify the UI without calling any window methods.
/// Dropping this handle wakes even a hidden window for the final draw and exit.
pub struct Wake {
    proxy: EventLoopProxy<Notice>,
    pending: Arc<AtomicBool>,
}

impl Wake {
    /// Call after publishing a new frame. At most one redraw notice waits in
    /// the event queue, regardless of how long presentation takes.
    pub fn frame_ready(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            let _ = self.proxy.send_event(Notice::Frame);
        }
    }
}

impl Drop for Wake {
    fn drop(&mut self) {
        let _ = self.proxy.send_event(Notice::Finished);
    }
}

/// Create presentation state only once the OS supplies a live window. Move the
/// wake handle to the producer after sampling the initial window focus.
/// Close or presentation errors also return from
/// this function; the caller is responsible for stopping and joining its worker.
pub fn run<A: Application>(
    fullscreen: bool,
    init: impl FnOnce(Arc<Window>, Wake) -> Result<A>,
) -> Result<()> {
    let events = EventLoop::<Notice>::with_user_event().build()?;
    let pending = Arc::new(AtomicBool::new(false));
    let wake = Wake {
        proxy: events.create_proxy(),
        pending: pending.clone(),
    };
    let mut handler = Handler {
        fullscreen,
        init: Some((init, wake)),
        active: None,
        pending,
        result: Ok(()),
    };
    events.run_app(&mut handler)?;
    handler.result
}

struct Handler<F, A> {
    fullscreen: bool,
    init: Option<(F, Wake)>,
    active: Option<(A, Arc<Window>)>,
    pending: Arc<AtomicBool>,
    result: Result<()>,
}

impl<F, A: Application> ApplicationHandler<Notice> for Handler<F, A>
where
    F: FnOnce(Arc<Window>, Wake) -> Result<A>,
{
    fn resumed(&mut self, events: &ActiveEventLoop) {
        let Some((init, wake)) = self.init.take() else {
            return;
        };
        let attributes = Window::default_attributes()
            .with_title("Retroflux")
            .with_inner_size(LogicalSize::new(800, 600))
            .with_fullscreen(self.fullscreen.then_some(Fullscreen::Borderless(None)));
        self.result = (|| {
            let window = Arc::new(events.create_window(attributes)?);
            let app = init(window.clone(), wake)?;
            self.active = Some((app, window));
            Ok(())
        })();
        if self.result.is_err() {
            events.exit();
        }
    }

    fn user_event(&mut self, events: &ActiveEventLoop, notice: Notice) {
        let Some((app, window)) = &mut self.active else {
            return;
        };
        if events.exiting() {
            return;
        }
        match notice {
            Notice::Frame => {
                self.pending.swap(false, Ordering::AcqRel);
                window.request_redraw();
            }
            Notice::Finished => {
                // A minimized window may never receive another redraw event.
                self.result = app.draw(window);
                events.exit();
            }
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        let Some((app, window)) = &self.active else {
            return;
        };
        let flow = match app.redraw_deadline() {
            Some(time) if time > Instant::now() => ControlFlow::WaitUntil(time),
            Some(_) => {
                window.request_redraw();
                ControlFlow::Wait
            }
            None => ControlFlow::Wait,
        };
        events.set_control_flow(flow);
    }

    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some((app, window)) = &mut self.active else {
            return;
        };
        if id != window.id() || events.exiting() {
            return;
        }
        match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => events.exit(),
            WindowEvent::Focused(focused) => app.focus(focused),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                // Don't resurrect keys held across a focus change or repeat hotkeys.
                let pressed = event.state.is_pressed();
                if pressed && (is_synthetic || event.repeat) {
                    return;
                }
                let PhysicalKey::Code(code) = event.physical_key else {
                    return;
                };
                match code {
                    KeyCode::Escape if pressed => events.exit(),
                    KeyCode::Escape => {}
                    _ => app.key(code, pressed),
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
}
