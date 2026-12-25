use std::error::Error;
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::time::Duration;
use std::time::Instant;

use retroflux_frontend::WgpuDisplay;
use retroflux_frontend::{Activity, Application, Event, Platform, WakeSources, menu::Menu};
use retroflux_input::{Button, Gamepads, Pad};
use retroflux_video::{Presenter, Scale};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseButton, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use winit::window::{Fullscreen, Window, WindowId};

use super::Resolver;
use retroflux_frontend::playback::Game;
#[cfg(target_os = "linux")]
use retroflux_frontend::playback::{GpuContext, NativeDisplay};
use retroflux_libretro::LibretroCore;
use retroflux_window::{KeyAction, PendingFrame};
#[cfg(target_os = "linux")]
use std::sync::mpsc;

const TITLE: &str = "Retroflux · Library";

pub fn run(menu: Menu, resolver: Option<Resolver>, fullscreen: bool) -> Result<(), Box<dyn Error>> {
    let events = EventLoop::<()>::with_user_event().build()?;
    let mut app = App {
        menu: Some(menu),
        resolver,
        fullscreen,
        proxy: events.create_proxy(),
        launcher: None,
        error: None,
    };
    let result = loop_result(
        events.run_app(&mut app).map_err(Box::<dyn Error>::from),
        app.error,
    );
    if let Some(host) = &mut app.launcher {
        // A queued surface request can no longer be serviced. Disconnect the
        // reply before joining a worker that may still be inside core startup.
        #[cfg(target_os = "linux")]
        {
            host.native = None;
        }
        return host.frontend.shutdown(result);
    }
    result
}

fn loop_result(
    result: Result<(), Box<dyn Error>>,
    stored: Option<Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    match (result, stored) {
        (Err(event), Some(launcher)) => Err(format!("{event}; launcher: {launcher}").into()),
        (Ok(()), Some(launcher)) => Err(launcher),
        (result, None) => result,
    }
}

fn input_active(focused: bool, occluded: bool) -> bool {
    Activity::window(focused, !occluded).interactive()
}

struct App {
    proxy: EventLoopProxy<()>,
    menu: Option<Menu>,
    resolver: Option<Resolver>,
    fullscreen: bool,
    launcher: Option<Launcher>,
    error: Option<Box<dyn Error>>,
}

#[cfg(target_os = "linux")]
enum Request {
    Window(mpsc::Sender<Arc<Window>>),
    Gpu(mpsc::Sender<Result<GpuContext, String>>),
}

#[cfg(target_os = "linux")]
struct NativeLaunch {
    request: mpsc::Receiver<Request>,
    display: NativeDisplay,
}

struct Launcher {
    resolver: Option<Resolver>,
    proxy: EventLoopProxy<()>,
    // Drop pending window requests before the worker, including on unwind.
    #[cfg(target_os = "linux")]
    native: Option<NativeLaunch>,
    frontend: Application<Game>,
    pending: Arc<PendingFrame>,
    presenter: Option<WgpuDisplay>,
    window: Arc<Window>,
    cursor: Option<(f32, f32)>,
    occluded: bool,
    x11: bool,
    check_display: bool,
    refresh_millihertz: Option<u32>,
    pads: Option<Gamepads>,
    keys: Pad,
}

// winit 0.30.13 on X11 caches the window's monitor until ConfigureNotify.
// RandR updates the separate monitor list; handles compare by CRTC ID.
fn display_monitor<M: PartialEq>(
    current: M,
    available: Option<impl IntoIterator<Item = M>>,
) -> Option<M> {
    match available {
        Some(monitors) => monitors.into_iter().find(|monitor| *monitor == current),
        None => Some(current),
    }
}

fn refresh_millihertz(window: &Window, x11: bool) -> Option<u32> {
    let current = window.current_monitor()?;
    display_monitor(current, x11.then(|| window.available_monitors()))?
        .refresh_rate_millihertz()
        .filter(|&rate| rate > 0)
}

fn display_may_have_changed(
    event: &WindowEvent,
    x11: bool,
    active_menu: impl FnOnce() -> bool,
) -> bool {
    match event {
        // A refresh-only RandR change emits no window event. Sample the cached
        // list on existing menu draws, without scheduling any extra wakes.
        WindowEvent::RedrawRequested => x11 && active_menu(),
        WindowEvent::Moved(_)
        | WindowEvent::Resized(_)
        | WindowEvent::ScaleFactorChanged { .. }
        | WindowEvent::Focused(true)
        | WindowEvent::Occluded(false)
        | WindowEvent::CursorEntered { .. } => true,
        _ => false,
    }
}

fn pad_key(key: KeyCode) -> Option<Button> {
    use KeyCode::*;
    Some(match key {
        KeyZ => Button::B,
        KeyA => Button::Y,
        ShiftRight => Button::Select,
        Enter => Button::Start,
        ArrowUp => Button::Up,
        ArrowDown => Button::Down,
        ArrowLeft => Button::Left,
        ArrowRight => Button::Right,
        KeyX => Button::A,
        KeyS => Button::X,
        KeyQ => Button::L,
        KeyW => Button::R,
        _ => return None,
    })
}

fn navigation(key: KeyCode) -> Option<Button> {
    use KeyCode::*;
    Some(match key {
        ArrowUp => Button::Up,
        ArrowDown => Button::Down,
        ArrowLeft => Button::Left,
        ArrowRight => Button::Right,
        PageUp => Button::L2,
        PageDown => Button::R2,
        KeyQ => Button::L,
        KeyE => Button::R,
        _ => return None,
    })
}

impl Launcher {
    fn new(
        events: &ActiveEventLoop,
        proxy: EventLoopProxy<()>,
        menu: Menu,
        resolver: Option<Resolver>,
        fullscreen: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let window = Arc::new(
            events.create_window(
                Window::default_attributes()
                    .with_title(TITLE)
                    .with_fullscreen(fullscreen.then_some(Fullscreen::Borderless(None)))
                    .with_inner_size(PhysicalSize::new(640, 480)),
            )?,
        );
        let presenter = WgpuDisplay::new(Presenter::new(window.clone(), Scale::Fit)?);
        let x11 = matches!(
            events.display_handle().map(|handle| handle.as_raw()),
            Ok(RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_))
        );
        let refresh_millihertz = refresh_millihertz(&window, x11);
        let mut frontend = Application::new(Platform::Desktop, menu);
        frontend.set_display_refresh_millihertz(refresh_millihertz);
        let mut launcher = Self {
            window,
            presenter: Some(presenter),
            #[cfg(target_os = "linux")]
            native: None,
            frontend,
            resolver,
            pending: Arc::default(),
            proxy,
            cursor: None,
            occluded: false,
            x11,
            check_display: false,
            refresh_millihertz,
            pads: Gamepads::new()
                .map_err(|e| eprintln!("Gamepad input unavailable: {e}"))
                .ok(),
            keys: Pad::default(),
        };
        launcher.refresh();
        Ok(launcher)
    }

    fn refresh(&mut self) {
        self.window.request_redraw();
    }

    fn input(&mut self, event: Event) {
        if let Some(launch) = self.frontend.input(event)
            && let Some(resolver) = &self.resolver
        {
            let result = resolver.plan(launch).and_then(|plan| {
                #[cfg(target_os = "linux")]
                let (plan, handoff) = if matches!(
                    self.window.display_handle().map(|h| h.as_raw()),
                    Ok(RawDisplayHandle::Wayland(_))
                ) {
                    // Do not tear down the library's wgpu surface on software launches.
                    // Only a hardware request needs the window during negotiation.
                    let (send, request) = mpsc::channel();
                    let display = NativeDisplay::new(Vec::new());
                    let fallback = send.clone();
                    let proxy = self.proxy.clone();
                    let plan = plan.with_native(&display).with_gpu_fallback(move || {
                        let (reply, gpu) = mpsc::channel();
                        fallback
                            .send(Request::Gpu(reply))
                            .map_err(|e| e.to_string())?;
                        proxy.send_event(()).map_err(|e| e.to_string())?;
                        // A dedicated wake (not a coalesced frame notice) serves
                        // each synchronous request. Closing the host drops the
                        // receiver before join; also bound a stalled handoff.
                        gpu.recv_timeout(Duration::from_secs(30))
                            .map_err(|e| format!("Waiting for the display GPU: {e}"))?
                    });
                    self.native = Some(NativeLaunch { request, display });
                    (plan, Some((send, self.proxy.clone())))
                } else {
                    let context = self
                        .presenter
                        .as_ref()
                        .expect("library presenter")
                        .video()
                        .gpu_context();
                    (plan.with_gpu_fallback(move || Ok(context)), None)
                };
                let proxy = self.proxy.clone();
                let pending = self.pending.clone();
                plan.start(
                    move |core| {
                        #[allow(unsafe_code)]
                        // SAFETY: UI playback explicitly trusts the installation and
                        // library Cores directories. Application joins before relaunch.
                        let core = unsafe { LibretroCore::open_reusable(core) }
                            .map_err(|e| e.to_string())?;
                        #[cfg(target_os = "linux")]
                        let mut core = core;
                        #[cfg(target_os = "linux")]
                        if let Some((request, proxy)) = handoff {
                            #[allow(unsafe_code)]
                            // SAFETY: notice() drops the only presenter before replying.
                            // draw() waits for fallback or teardown before recreating it.
                            unsafe {
                                core.request_native_window(move || {
                                    let (reply, window) = mpsc::channel();
                                    request.send(Request::Window(reply)).ok()?;
                                    proxy.send_event(()).ok()?;
                                    retroflux_libretro::NativeWindow::new(
                                        window.recv().ok()?,
                                        Scale::Fit,
                                    )
                                    .ok()
                                });
                            }
                        }
                        Ok(core)
                    },
                    move || {
                        if pending.try_queue_notice() {
                            let _ = proxy.send_event(());
                        }
                    },
                )
            });
            #[cfg(target_os = "linux")]
            if result.is_err() {
                self.native = None;
            }
            self.frontend.start(result);
            if self.frontend.playing() {
                self.active(self.window.has_focus());
                self.window.set_title("Retroflux");
                self.cursor = None;
            }
        }
        self.refresh();
    }

    fn notice(&mut self) {
        self.pending.notice_received();
        #[cfg(target_os = "linux")]
        if let Some(launch) = &mut self.native
            && let Ok(request) = launch.request.try_recv()
        {
            match request {
                Request::Window(reply) => {
                    self.frontend.prepare_native_launch(
                        &mut launch.display,
                        self.window.inner_size().into(),
                    );
                    self.presenter = None;
                    let _ = reply.send(self.window.clone());
                }
                Request::Gpu(reply) => {
                    let _ = reply.send(
                        Self::presenter(&mut self.presenter, &self.window)
                            .map(|p| p.video().gpu_context())
                            .map_err(|e| e.to_string()),
                    );
                }
            }
        }
        if let Some(game) = self.frontend.game() {
            if game.finished() {
                self.frontend.finished(self.presenter.as_mut());
                #[cfg(target_os = "linux")]
                {
                    self.native = None;
                }
                self.keys = Pad::default();
                self.window.set_title(TITLE);
            }
            self.refresh();
        }
    }

    fn presenter<'a>(
        slot: &'a mut Option<WgpuDisplay>,
        window: &Arc<Window>,
    ) -> crate::AppResult<&'a mut WgpuDisplay> {
        Ok(match slot {
            Some(presenter) => presenter,
            None => slot.insert(WgpuDisplay::new(Presenter::new(
                window.clone(),
                Scale::Fit,
            )?)),
        })
    }

    fn draw(&mut self) -> crate::AppResult<()> {
        let size = self.window.inner_size().into();
        #[cfg(target_os = "linux")]
        if let Some(launch) = &mut self.native {
            match launch.display.active() {
                None => return Ok(()),
                Some(true) => {
                    self.frontend.draw(&mut launch.display, size, || {})?;
                    if let Some(game) = self.frontend.game() {
                        game.redraw_native();
                    }
                    return Ok(());
                }
                Some(false) => self.native = None,
            }
        }
        let presenter = Self::presenter(&mut self.presenter, &self.window)?;
        let draw = self
            .frontend
            .draw(presenter, size, || self.window.pre_present_notify())?;
        if draw.retry {
            self.window.request_redraw();
        }
        Ok(())
    }

    fn active(&mut self, focused: bool) {
        let activity = Activity::window(focused, !self.occluded);
        if !activity.interactive() {
            self.keys = Pad::default();
            self.cursor = None;
        }
        if self.frontend.set_activity(activity) {
            self.refresh();
        }
    }

    fn game_key(&mut self, action: KeyAction) {
        use KeyCode::*;
        use retroflux_frontend::{Command, pause::Key};
        let Some(game) = self.frontend.game() else {
            return;
        };
        match action {
            KeyAction::Ignore => return,
            KeyAction::Exit => game.shortcut(Command::Quit),
            KeyAction::Forward(KeyL, pressed) => game.shortcut(Command::HoldFast(pressed)),
            KeyAction::Forward(key, pressed) => {
                if let Some(button) = pad_key(key) {
                    self.keys.buttons[button as usize] = pressed && !game.menu_open();
                }
                if !pressed {
                    return;
                }
                if game.menu_open() || matches!(key, F1 | KeyP) {
                    let key = match key {
                        F1 | KeyP => Key::Toggle,
                        Backspace => Key::Back,
                        ArrowUp => Key::Up,
                        ArrowDown => Key::Down,
                        ArrowLeft => Key::Left,
                        ArrowRight => Key::Right,
                        PageUp | KeyQ => Key::PageUp,
                        PageDown | KeyE => Key::PageDown,
                        Home => Key::First,
                        End => Key::Last,
                        Enter | Space => Key::Accept,
                        KeyX => Key::Clear,
                        _ => return,
                    };
                    game.menu_key(key);
                } else {
                    let command = match key {
                        KeyF => return retroflux_window::toggle_fullscreen(&self.window),
                        KeyH => Command::Reset,
                        Space => Command::ToggleFast,
                        F9 => Command::Mute,
                        F2 => Command::Save,
                        F4 => Command::Load,
                        F6 => Command::Slot(false),
                        F7 => Command::Slot(true),
                        _ => return,
                    };
                    game.shortcut(command);
                }
            }
        }
        self.refresh();
    }

    fn key(&mut self, key: KeyCode, repeat: bool) {
        use KeyCode::*;
        let button = |b| Event::Button(b, repeat);
        if let Some(direction) = navigation(key) {
            return self.input(button(direction));
        }
        let event = match key {
            Home => Event::First,
            End => Event::Last,

            Equal | NumpadAdd => Event::Zoom(5),
            Minus | NumpadSubtract => Event::Zoom(-5),
            Digit0 => Event::Zoom(0),
            _ if repeat => return,
            Enter | Space => button(Button::A),
            Escape | Backspace => Event::Back,
            KeyS => button(Button::Start),
            KeyY => button(Button::Y),
            KeyX => button(Button::X),
            KeyF => return retroflux_window::toggle_fullscreen(&self.window),
            _ => {
                let sizes = [
                    (F1, 320, 240),
                    (F2, 640, 480),
                    (F3, 720, 720),
                    (F4, 720, 480),
                    (F5, 1280, 720),
                    (F6, 1280, 800),
                    (F7, 1920, 1080),
                    (F8, 3840, 2160),
                ];
                if let Some((_, w, h)) = sizes.into_iter().find(|s| s.0 == key) {
                    let _ = self
                        .window
                        .request_inner_size(PhysicalSize::new(w as u32, h as u32));
                }
                return;
            }
        };
        self.input(event);
    }
}

impl ApplicationHandler<()> for App {
    fn user_event(&mut self, _: &ActiveEventLoop, (): ()) {
        if let Some(app) = &mut self.launcher {
            app.notice();
        }
    }

    fn resumed(&mut self, events: &ActiveEventLoop) {
        if let Some(app) = &mut self.launcher {
            app.check_display = true;
        } else {
            match Launcher::new(
                events,
                self.proxy.clone(),
                self.menu.take().expect("first resume"),
                self.resolver.take(),
                self.fullscreen,
            ) {
                Ok(launcher) => self.launcher = Some(launcher),
                Err(error) => {
                    self.error = Some(error);
                    events.exit();
                }
            }
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(app) = &mut self.launcher else {
            return;
        };
        app.check_display |= display_may_have_changed(&event, app.x11, || {
            app.frontend.game().is_none_or(|game| game.menu_open())
                && !app.occluded
                && app.window.has_focus()
        });
        match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => events.exit(),
            WindowEvent::RedrawRequested => {
                if let Err(error) = app.draw() {
                    self.error = Some(error);
                    events.exit();
                }
            }
            WindowEvent::Focused(focused) if app.frontend.playing() => {
                app.active(focused);
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } if input_active(app.window.has_focus(), app.occluded) => {
                if app.frontend.playing() {
                    app.game_key(retroflux_window::key_action(
                        event.physical_key,
                        event.state,
                        is_synthetic,
                        event.repeat,
                    ));
                } else if !is_synthetic
                    && event.state.is_pressed()
                    && let PhysicalKey::Code(key) = event.physical_key
                {
                    app.key(key, event.repeat);
                }
            }
            WindowEvent::Resized(_) => app.refresh(),
            WindowEvent::Occluded(hidden) => {
                app.occluded = hidden;
                app.active(app.window.has_focus());
                if !hidden {
                    app.refresh();
                }
            }
            WindowEvent::CursorMoved { position, .. } => app.cursor = Some(position.into()),
            WindowEvent::Focused(false) => {
                app.cursor = None;
                app.frontend.reset_input();
            }
            WindowEvent::CursorLeft { .. } => {
                app.cursor = None;
                app.frontend.cancel_pointer();
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } => {
                if let Some((x, y)) = app.cursor {
                    app.input(Event::Pointer {
                        down: state == ElementState::Pressed,
                        x,
                        y,
                    });
                }
            }
            WindowEvent::Touch(touch) => match touch.phase {
                TouchPhase::Started | TouchPhase::Ended => app.input(Event::Pointer {
                    down: touch.phase == TouchPhase::Started,
                    x: touch.location.x as f32,
                    y: touch.location.y as f32,
                }),
                TouchPhase::Cancelled => app.frontend.cancel_pointer(),
                _ => (),
            },
            _ => (),
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        let Some(app) = &mut self.launcher else {
            return;
        };
        // On X11 winit updates current_monitor *after* dispatching Moved.
        // Coalesce display changes here, before computing the next deadline.
        if std::mem::take(&mut app.check_display) {
            let rate = refresh_millihertz(&app.window, app.x11);
            if rate != app.refresh_millihertz {
                app.refresh_millihertz = rate;
                app.frontend.set_display_refresh_millihertz(rate);
            }
        }
        let activity = Activity::window(app.window.has_focus(), !app.occluded);
        let active = activity.interactive();
        let sources = WakeSources {
            poll_pad: app.pads.is_some(),
            retry_draw: false,
        };
        if let Some(game) = app.frontend.game() {
            let now = Instant::now();
            if active {
                let mut pads = app
                    .pads
                    .as_mut()
                    .map(|pads| pads.sample())
                    .unwrap_or_default();
                if game.menu_open() {
                    app.keys = Pad::default();
                }
                for (down, key) in pads[0].buttons.iter_mut().zip(app.keys.buttons) {
                    *down |= key;
                }
                if game.pads(pads) {
                    app.window.request_redraw();
                }
            }
            let deadline = app.frontend.next_wake(now, activity, sources);
            let (flow, redraw) = retroflux_window::redraw_policy(deadline, now);
            if redraw {
                app.window.request_redraw();
            }
            events.set_control_flow(flow);
            return;
        }
        let resumed = app.frontend.set_activity(activity);
        if app.frontend.update() || resumed {
            app.refresh();
        }
        if active && let Some(pads) = &mut app.pads {
            let now = Instant::now();
            let pad = pads.sample()[0];
            if let Some(event) = app.frontend.poll(now, pad) {
                app.input(event);
            }
        }
        let wake = app.frontend.next_wake(Instant::now(), activity, sources);
        events.set_control_flow(wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_loop_failure_preserves_the_handler_diagnostic() {
        let err =
            loop_result(Err("event loop failed".into()), Some("surface lost".into())).unwrap_err();
        assert_eq!(err.to_string(), "event loop failed; launcher: surface lost");
    }

    #[test]
    fn keyboard_and_controller_input_require_focus_and_visibility() {
        assert!(!input_active(true, true));
        assert!(!input_active(false, false));
        assert!(!input_active(false, true));
        assert!(input_active(true, false));
    }

    #[test]
    fn page_keys_use_list_paging_even_on_horizontal_themes() {
        assert_eq!(navigation(KeyCode::PageUp), Some(Button::L2));
        assert_eq!(navigation(KeyCode::PageDown), Some(Button::R2));
        assert_eq!(navigation(KeyCode::ArrowLeft), Some(Button::Left));
        assert_eq!(navigation(KeyCode::ArrowRight), Some(Button::Right));
    }

    #[test]
    fn a_stationary_x11_menu_rechecks_the_display_on_redraw() {
        let draw = WindowEvent::RedrawRequested;
        assert!(display_may_have_changed(&draw, true, || true));
        assert!(!display_may_have_changed(&draw, true, || false));
        assert!(!display_may_have_changed(&draw, false, || true));
    }

    #[test]
    fn a_refresh_only_change_uses_the_new_mode_of_the_same_monitor() {
        // Like winit's X11 handle, equality compares the CRTC, not the mode.
        #[derive(Clone, Copy)]
        struct Monitor {
            id: u32,
            rate: u32,
        }
        impl PartialEq for Monitor {
            fn eq(&self, other: &Self) -> bool {
                self.id == other.id
            }
        }

        let monitor = |id, rate| Monitor { id, rate };
        let cached = monitor(2, 60_000);
        let other = monitor(1, 90_000);
        let updated = monitor(2, 119_880);
        let rate = |available| display_monitor(cached, available).map(|m| m.rate);
        assert_eq!(rate(Some(vec![other, updated])), Some(119_880));
        assert_eq!(rate(Some(vec![other])), None);
        assert_eq!(rate(None), Some(60_000));
    }

    #[test]
    fn moving_without_resizing_rechecks_the_display() {
        let moved = WindowEvent::Moved((640, 0).into());
        for event in [
            moved,
            WindowEvent::Focused(true),
            WindowEvent::Occluded(false),
        ] {
            assert!(display_may_have_changed(&event, false, || false));
            assert!(display_may_have_changed(&event, true, || false));
        }
    }
}
