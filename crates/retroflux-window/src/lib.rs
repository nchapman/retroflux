//! Desktop events and presentation only. The window never drives emulation.

use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::ElementState;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::PhysicalKey;
use winit::window::{Fullscreen, WindowId};

pub use winit::event::WindowEvent;
pub use winit::keyboard::KeyCode;
pub use winit::window::{Window, WindowAttributes};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Switch the live window between windowed and borderless fullscreen.
pub fn toggle_fullscreen(window: &Window) {
    let fullscreen = window.fullscreen().is_none();
    window.set_fullscreen(fullscreen.then_some(Fullscreen::Borderless(None)));
}

/// What the host should do after input or a poll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Continue,
    Redraw,
    Exit,
}

pub trait Application {
    fn draw(&mut self, window: &Window) -> Result<()>;

    /// Standalone playback callbacks used by the default `window_event`.
    fn key(&mut self, _code: KeyCode, _pressed: bool) {}
    fn focus(&mut self, _focused: bool) {}

    /// Override to handle unfiltered winit input, including Escape, repeats,
    /// pointer and touch, instead of the standalone keyboard/focus policy.
    /// The host owns close, destruction and drawing, and redraws on resize.
    fn window_event(&mut self, event: &WindowEvent) -> Action {
        match event {
            WindowEvent::Focused(focused) => self.focus(*focused),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => match key_action(event.physical_key, event.state, *is_synthetic, event.repeat) {
                KeyAction::Exit => return Action::Exit,
                KeyAction::Forward(code, pressed) => self.key(code, pressed),
                KeyAction::Ignore => {}
            },
            _ => {}
        }
        Action::Continue
    }

    /// Called before the event loop sleeps. Return an optional next wake time
    /// for gamepad polling or timers; a wake alone does not request a redraw.
    fn poll(&mut self, _now: Instant) -> (Action, Option<Instant>) {
        (Action::Continue, None)
    }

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
    wait_policy(deadline, None, now)
}

fn wait_policy(
    deadline: Option<Instant>,
    wake: Option<Instant>,
    now: Instant,
) -> (ControlFlow, bool) {
    let redraw = deadline.is_some_and(|time| time <= now);
    let next = deadline
        .filter(|time| *time > now)
        .into_iter()
        .chain(wake)
        .min();
    (
        next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil),
        redraw,
    )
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
    let attributes = Window::default_attributes()
        .with_title("Retroflux")
        .with_inner_size(LogicalSize::new(800, 600))
        .with_fullscreen(fullscreen.then_some(Fullscreen::Borderless(None)));
    let events = EventLoop::<Notice>::with_user_event().build()?;
    let pending = Arc::new(PendingFrame::default());
    let wake = Wake {
        proxy: events.create_proxy(),
        pending: pending.clone(),
    };
    run_host(events, attributes, pending, move |window| {
        init(window, wake)
    })
}

/// Run a single UI window without a frame producer. The host stays alive until
/// close, an error, or [`Action::Exit`] from the application.
pub fn run_ui<A: Application>(
    attributes: WindowAttributes,
    init: impl FnOnce(Arc<Window>) -> Result<A>,
) -> Result<()> {
    let events = EventLoop::<Notice>::with_user_event().build()?;
    run_host(events, attributes, Arc::default(), |window| {
        window.request_redraw();
        init(window)
    })
}

fn run_host<A: Application>(
    events: EventLoop<Notice>,
    attributes: WindowAttributes,
    pending: Arc<PendingFrame>,
    init: impl FnOnce(Arc<Window>) -> Result<A>,
) -> Result<()> {
    let mut handler = Handler {
        init: Some((attributes, init)),
        active: None,
        pending,
        result: Ok(()),
    };
    events.run_app(&mut handler)?;
    handler.result
}

struct Handler<F, A> {
    init: Option<(WindowAttributes, F)>,
    active: Option<(A, Arc<Window>)>,
    pending: Arc<PendingFrame>,
    result: Result<()>,
}

impl<F, A: Application> ApplicationHandler<Notice> for Handler<F, A>
where
    F: FnOnce(Arc<Window>) -> Result<A>,
{
    fn resumed(&mut self, events: &ActiveEventLoop) {
        let Some((attributes, init)) = self.init.take() else {
            return;
        };
        self.result = (|| {
            let window = Arc::new(events.create_window(attributes)?);
            let app = init(window.clone())?;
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
        let result = dispatch_notice(&self.pending, notice, || app.draw(window));
        match result {
            Ok(Action::Redraw) => window.request_redraw(),
            Ok(Action::Continue) => (),
            exit => {
                self.result = exit.map(|_| ());
                events.exit();
            }
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        let Some((app, window)) = &mut self.active else {
            return;
        };
        if events.exiting() {
            return;
        }
        let now = Instant::now();
        let (action, wake) = app.poll(now);
        if action == Action::Exit {
            events.exit();
            return;
        }
        let (flow, redraw) = wait_policy(app.redraw_deadline(), wake, now);
        if redraw || action == Action::Redraw {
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
        if matches!(event, WindowEvent::RedrawRequested) {
            if let Err(error) = app.draw(window) {
                self.result = Err(error);
                events.exit();
            }
            return;
        }
        match dispatch(app, &event) {
            Action::Exit => events.exit(),
            Action::Redraw => window.request_redraw(),
            Action::Continue => {}
        }
    }
}

fn dispatch_notice(
    pending: &PendingFrame,
    notice: Notice,
    draw: impl FnOnce() -> Result<()>,
) -> Result<Action> {
    match notice {
        Notice::Frame => {
            pending.notice_received();
            Ok(Action::Redraw)
        }
        Notice::Finished => {
            // A minimized window may never receive another redraw event.
            draw()?;
            Ok(Action::Exit)
        }
    }
}

fn dispatch(app: &mut impl Application, event: &WindowEvent) -> Action {
    if matches!(event, WindowEvent::CloseRequested | WindowEvent::Destroyed) {
        return Action::Exit;
    }
    match (app.window_event(event), event) {
        (Action::Continue, WindowEvent::Resized(_) | WindowEvent::Occluded(false)) => {
            Action::Redraw
        }
        (action, _) => action,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ElementState::{Pressed, Released};
    use std::time::Duration;

    #[test]
    fn ui_handles_raw_pointer_input_but_host_still_redraws_and_closes() {
        struct Ui;
        impl Application for Ui {
            fn draw(&mut self, _: &Window) -> Result<()> {
                unreachable!()
            }

            fn window_event(&mut self, event: &WindowEvent) -> Action {
                match event {
                    WindowEvent::CursorMoved { position, .. } if position.x == 42.0 => Action::Exit,
                    WindowEvent::Occluded(_) => Action::Continue,
                    _ => panic!("unexpected event: {event:?}"),
                }
            }
        }
        assert_eq!(dispatch(&mut Ui, &WindowEvent::Destroyed), Action::Exit);
        let moved = WindowEvent::CursorMoved {
            device_id: winit::event::DeviceId::dummy(),
            position: (42.0, 10.0).into(),
        };
        assert_eq!(dispatch(&mut Ui, &moved), Action::Exit);
        assert_eq!(
            dispatch(&mut Ui, &WindowEvent::Occluded(true)),
            Action::Continue
        );
        assert_eq!(
            dispatch(&mut Ui, &WindowEvent::Occluded(false)),
            Action::Redraw
        );
        assert_eq!(
            dispatch(&mut Ui, &WindowEvent::CloseRequested),
            Action::Exit
        );
    }

    #[test]
    fn standalone_focus_and_resize_reach_the_default_event_policy() {
        #[derive(Default)]
        struct Player(Vec<bool>);
        impl Application for Player {
            fn draw(&mut self, _: &Window) -> Result<()> {
                unreachable!()
            }

            fn focus(&mut self, focused: bool) {
                self.0.push(focused);
            }
        }
        let mut player = Player::default();
        for focused in [false, true] {
            assert_eq!(
                dispatch(&mut player, &WindowEvent::Focused(focused)),
                Action::Continue
            );
        }
        assert_eq!(player.0, [false, true]);
        assert_eq!(
            dispatch(&mut player, &WindowEvent::Resized((640, 480).into())),
            Action::Redraw
        );
    }

    #[test]
    fn finish_draws_synchronously_even_with_a_pending_frame_and_propagates_errors() {
        let pending = PendingFrame::default();
        assert!(pending.try_queue_notice());
        let mut drawn = false;
        let action = dispatch_notice(&pending, Notice::Finished, || {
            drawn = true;
            Ok(())
        });
        assert!(drawn);
        assert_eq!(action.unwrap(), Action::Exit);
        let error = dispatch_notice(&pending, Notice::Finished, || Err("draw failed".into()));
        assert_eq!(error.unwrap_err().to_string(), "draw failed");
    }

    #[test]
    fn polling_wakes_without_drawing_or_delaying_a_redraw() {
        let now = Instant::now();
        let soon = now + Duration::from_millis(8);
        let later = now + Duration::from_secs(1);
        for (deadline, wake) in [(None, soon), (Some(later), soon), (Some(soon), later)] {
            assert_eq!(
                wait_policy(deadline, Some(wake), now),
                (ControlFlow::WaitUntil(soon), false)
            );
        }
        assert_eq!(
            wait_policy(Some(now), Some(soon), now),
            (ControlFlow::WaitUntil(soon), true)
        );
    }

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
        assert_eq!(
            dispatch_notice(&pending, Notice::Frame, || unreachable!()).unwrap(),
            Action::Redraw
        );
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
