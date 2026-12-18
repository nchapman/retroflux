//! Desktop events and presentation only. The window never drives emulation.

use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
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

/// Translate physical input consistently for standalone and embedded games.
#[derive(Debug, PartialEq)]
pub enum KeyAction {
    Ignore,
    Exit,
    Forward(KeyCode, bool),
}

pub fn key_action(
    key: PhysicalKey,
    state: ElementState,
    synthetic: bool,
    repeat: bool,
) -> KeyAction {
    // Don't resurrect keys held across a focus change or repeat hotkeys.
    let pressed = state.is_pressed();
    if pressed && (synthetic || repeat) {
        return KeyAction::Ignore;
    }
    match key {
        PhysicalKey::Code(KeyCode::Escape) if pressed => KeyAction::Exit,
        PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Unidentified(_) => KeyAction::Ignore,
        PhysicalKey::Code(code) => KeyAction::Forward(code, pressed),
    }
}

/// Choose the next sleep deadline and whether a redraw is due now.
pub fn redraw_policy(deadline: Option<Instant>, now: Instant) -> (ControlFlow, bool) {
    match deadline {
        Some(time) if time > now => (ControlFlow::WaitUntil(time), false),
        Some(_) => (ControlFlow::Wait, true),
        None => (ControlFlow::Wait, false),
    }
}

/// Coalesce frame wakeups while a display is busy. Share one per producer.
#[derive(Default)]
pub struct PendingFrame(AtomicBool);

impl PendingFrame {
    /// Only the first publication since the last notice needs to wake the UI.
    pub fn try_queue_notice(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }

    pub fn notice_received(&self) {
        self.0.swap(false, Ordering::AcqRel);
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
    pending: Arc<PendingFrame>,
}

impl Wake {
    /// Call after publishing a new frame. At most one redraw notice waits in
    /// the event queue, regardless of how long presentation takes.
    pub fn frame_ready(&self) {
        if self.pending.try_queue_notice() {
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
    let pending = Arc::new(PendingFrame::default());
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
    pending: Arc<PendingFrame>,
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
                self.pending.notice_received();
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
        let (flow, redraw) = redraw_policy(app.redraw_deadline(), Instant::now());
        if redraw {
            window.request_redraw();
        }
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
            } => match key_action(event.physical_key, event.state, is_synthetic, event.repeat) {
                KeyAction::Exit => events.exit(),
                KeyAction::Forward(code, pressed) => app.key(code, pressed),
                KeyAction::Ignore => {}
            },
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

#[cfg(test)]
mod tests {
    use super::*;
    use ElementState::{Pressed, Released};
    use std::time::Duration;

    #[test]
    fn synthetic_and_repeat_flags_filter_presses_but_not_releases() {
        let key = PhysicalKey::Code(KeyCode::KeyZ);
        assert_eq!(
            key_action(key, Pressed, false, false),
            KeyAction::Forward(KeyCode::KeyZ, true)
        );
        for (synthetic, repeat) in [(true, false), (false, true), (true, true)] {
            assert_eq!(
                key_action(key, Pressed, synthetic, repeat),
                KeyAction::Ignore
            );
            assert_eq!(
                key_action(key, Released, synthetic, repeat),
                KeyAction::Forward(KeyCode::KeyZ, false)
            );
        }
    }

    #[test]
    fn only_a_fresh_escape_press_exits() {
        let escape = PhysicalKey::Code(KeyCode::Escape);
        assert_eq!(key_action(escape, Pressed, false, false), KeyAction::Exit);
        assert_eq!(key_action(escape, Pressed, true, false), KeyAction::Ignore);
        assert_eq!(key_action(escape, Pressed, false, true), KeyAction::Ignore);
        assert_eq!(
            key_action(escape, Released, false, false),
            KeyAction::Ignore
        );
    }

    #[test]
    fn frames_coalesce_until_the_notice_is_received() {
        let pending = PendingFrame::default();
        assert!(pending.try_queue_notice());
        assert!(!pending.try_queue_notice());
        assert!(!pending.try_queue_notice());
        pending.notice_received();
        assert!(pending.try_queue_notice());
    }

    #[test]
    fn redraw_only_when_the_deadline_is_due() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        assert_eq!(redraw_policy(None, now), (ControlFlow::Wait, false));
        assert_eq!(
            redraw_policy(Some(later), now),
            (ControlFlow::WaitUntil(later), false)
        );
        assert_eq!(redraw_policy(Some(now), now), (ControlFlow::Wait, true));
        assert_eq!(redraw_policy(Some(now), later), (ControlFlow::Wait, true));
    }
}
