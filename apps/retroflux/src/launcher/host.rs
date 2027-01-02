use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "linux")]
use std::time::Duration;
use std::time::Instant;

use retroflux_frontend::WgpuDisplay;
use retroflux_frontend::keyboard::{Code, Response};
use retroflux_frontend::{Activity, Application, Event, Launch, Request, WakeSources};
use retroflux_input::Gamepads;
use retroflux_video::{Presenter, Scale};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::event::{ElementState, MouseButton, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use winit::window::{Fullscreen, Window, WindowId};

use crate::config::{adapter_policy, configure_graphics};
use retroflux_frontend::playback::Game;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use retroflux_frontend::playback::LaunchPlan;
#[cfg(target_os = "linux")]
use retroflux_frontend::playback::{GpuContext, NativeDisplay};
use retroflux_libretro::LibretroCore;
use retroflux_window::PendingFrame;
#[cfg(target_os = "linux")]
use std::sync::mpsc;

const TITLE: &str = "Retroflux · Library";

enum Notice {
    #[cfg(unix)]
    Host,
    Update,
}

/// Requests from outside the window to exit.
pub struct Quit {
    requested: Arc<AtomicBool>,
    #[cfg(unix)]
    signals: super::signals::Signals,
}

impl Quit {
    /// Call this before any other thread starts.
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            requested: Arc::default(),
            #[cfg(unix)]
            signals: super::signals::Signals::hold()?,
        })
    }

    fn connect(self, proxy: EventLoopProxy<Notice>) -> std::io::Result<Arc<AtomicBool>> {
        #[cfg(unix)]
        let requested = self.requested.clone();
        #[cfg(unix)]
        self.signals.on_quit(move || {
            requested.store(true, Ordering::Release);
            let _ = proxy.send_event(Notice::Host);
        })?;
        #[cfg(not(unix))]
        drop(proxy);
        Ok(self.requested)
    }
}

pub fn run(
    quit: Quit,
    mut frontend: Application<Game>,
    fullscreen: bool,
    shader: Option<PathBuf>,
) -> Result<(), Box<dyn Error>> {
    let events = EventLoop::<Notice>::with_user_event().build()?;
    let proxy = events.create_proxy();
    let updates = Arc::new(PendingFrame::default());
    let pending = updates.clone();
    frontend.set_waker(move || {
        if pending.try_queue_notice() {
            let _ = proxy.send_event(Notice::Update);
        }
    });
    frontend.configure_ui_base(None);
    frontend.enable_library_metadata();
    let mut app = App {
        frontend: Some(frontend),
        fullscreen,
        shader,
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        proxy: events.create_proxy(),
        updates,
        quit: quit.connect(events.create_proxy())?,
        launcher: None,
        error: None,
    };
    let result = loop_result(
        events.run_app(&mut app).map_err(Box::<dyn Error>::from),
        app.error.take(),
    );
    // Already done, unless the event loop itself failed.
    app.close(result)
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
    updates: Arc<PendingFrame>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    proxy: EventLoopProxy<Notice>,
    quit: Arc<AtomicBool>,
    frontend: Option<Application<Game>>,
    fullscreen: bool,
    shader: Option<PathBuf>,
    launcher: Option<Launcher>,
    error: Option<Box<dyn Error>>,
}

impl App {
    /// Finish the game and publish its saves.
    fn close(&mut self, result: Result<(), Box<dyn Error>>) -> Result<(), Box<dyn Error>> {
        let Some(mut host) = self.launcher.take() else {
            return result;
        };
        // A queued surface request can no longer be serviced. Disconnect the
        // reply before joining a worker that may still be inside core startup.
        #[cfg(target_os = "linux")]
        {
            host.native = None;
        }
        host.frontend.shutdown(result)
    }
}

#[cfg(target_os = "linux")]
enum NativeRequest {
    Window(mpsc::Sender<Arc<Window>>),
    Gpu(mpsc::Sender<Result<GpuContext, String>>),
}

#[cfg(target_os = "linux")]
struct NativeLaunch {
    request: mpsc::Receiver<NativeRequest>,
    display: NativeDisplay,
}

struct Launcher {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    proxy: EventLoopProxy<Notice>,
    // Drop pending window requests before the worker, including on unwind.
    #[cfg(target_os = "linux")]
    native: Option<NativeLaunch>,
    frontend: Application<Game>,
    /// The open folder panel's answer. A new request replaces an older one.
    #[cfg(target_os = "macos")]
    folder: Option<std::sync::mpsc::Receiver<Option<PathBuf>>>,
    presenter: Option<WgpuDisplay>,
    #[cfg(target_os = "linux")]
    external_shader: bool,
    window: Arc<Window>,
    cursor: Option<(f32, f32)>,
    occluded: bool,
    x11: bool,
    check_display: bool,
    refresh_millihertz: Option<u32>,
    pads: Option<Gamepads>,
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

fn code(key: KeyCode) -> Option<Code> {
    // Native keypad aliases represent the same key on compact keyboards.
    macro_rules! translate {
        ($($name:ident),*) => {
            match key {
                $(KeyCode::$name => Some(Code::$name),)*
                KeyCode::NumpadAdd => Some(Code::Equal),
                KeyCode::NumpadSubtract => Some(Code::Minus),
                _ => None,
            }
        };
    }
    translate!(
        ArrowUp, ArrowDown, ArrowLeft, ArrowRight, PageUp, PageDown, Home, End, Enter, Space,
        Escape, Backspace, ShiftRight, Equal, Minus, Digit0, KeyA, KeyE, KeyF, KeyH, KeyL, KeyP,
        KeyQ, KeyS, KeyW, KeyX, KeyY, KeyZ, F1, F2, F3, F4, F5, F6, F7, F8, F9
    )
}

/// A comfortable window in points, so high-density screens don't shrink it.
/// Smaller screens keep room for title bars and docks. The floor fills 640×480
/// handheld screens.
fn opening_size(screen: Option<LogicalSize<f64>>) -> LogicalSize<f64> {
    let (width, height) = (1280.0, 720.0);
    let fit = screen.map_or(1.0, |screen| {
        (screen.width * 0.9 / width)
            .min(screen.height * 0.85 / height)
            .min(1.0)
    });
    LogicalSize::new((width * fit).max(640.0), (height * fit).max(480.0))
}

impl Launcher {
    fn new(
        events: &ActiveEventLoop,
        #[cfg(any(target_os = "linux", target_os = "macos"))] proxy: EventLoopProxy<Notice>,
        mut frontend: Application<Game>,
        fullscreen: bool,
        shader: Option<PathBuf>,
    ) -> Result<Self, Box<dyn Error>> {
        let screen = events
            .primary_monitor()
            .or_else(|| events.available_monitors().next())
            .map(|screen| screen.size().to_logical(screen.scale_factor()));
        let window = Arc::new(
            events.create_window(
                Window::default_attributes()
                    .with_title(TITLE)
                    .with_fullscreen(fullscreen.then_some(Fullscreen::Borderless(None)))
                    .with_inner_size(opening_size(screen)),
            )?,
        );
        let mut video =
            Presenter::with_adapter_policy(window.clone(), Scale::Fit, adapter_policy())?;
        let shader_loaded = shader.is_some_and(|path| {
            if let Err(error) = video.set_shader_preset(&path) {
                retroflux_core::log!("--shader: {error}");
                frontend.shader_error(format!(
                    "Cannot load shader {}. Continuing without a shader.",
                    path.display()
                ));
                return false;
            }
            true
        });
        #[cfg(not(target_os = "linux"))]
        let _ = shader_loaded;
        let presenter = Some(WgpuDisplay::new(video));
        let x11 = matches!(
            events.display_handle().map(|handle| handle.as_raw()),
            Ok(RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_))
        );
        let refresh_millihertz = refresh_millihertz(&window, x11);
        frontend.set_display_refresh_millihertz(refresh_millihertz);
        let mut launcher = Self {
            window,
            presenter,
            #[cfg(target_os = "linux")]
            external_shader: shader_loaded,
            #[cfg(target_os = "linux")]
            native: None,
            frontend,
            #[cfg(target_os = "macos")]
            folder: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            proxy,
            cursor: None,
            occluded: false,
            x11,
            check_display: false,
            refresh_millihertz,
            pads: Gamepads::new()
                .map_err(|e| retroflux_core::log!("Gamepad input unavailable: {e}"))
                .ok(),
        };
        launcher.refresh();
        Ok(launcher)
    }

    fn refresh(&mut self) {
        self.window.request_redraw();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn with_display_gpu(&self, plan: LaunchPlan) -> LaunchPlan {
        let context = self
            .presenter
            .as_ref()
            .expect("library presenter")
            .video()
            .gpu_context();
        plan.with_gpu_fallback(move || Ok(context))
    }

    fn input(&mut self, event: Event) {
        match self.frontend.input(event) {
            Some(Request::Launch(launch)) => self.launch(launch),
            Some(Request::ChooseFolder) => self.choose_folder(),
            Some(Request::OpenSource(url)) => {
                #[cfg(target_os = "macos")]
                let mut open = std::process::Command::new("/usr/bin/open");
                #[cfg(target_os = "windows")]
                let mut open = {
                    let mut command = std::process::Command::new("rundll32.exe");
                    command.arg("url.dll,FileProtocolHandler");
                    command
                };
                #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                let mut open = std::process::Command::new("xdg-open");
                match open.arg(url).spawn() {
                    Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
                    Err(error) => retroflux_core::log!("Could not open source link: {error}"),
                }
            }
            // Only a macOS installation offers this.
            Some(Request::ShowFolder(folder)) => {
                match std::process::Command::new("/usr/bin/open")
                    .arg(folder)
                    .spawn()
                {
                    // Reap it without holding up the window.
                    Ok(mut open) => drop(std::thread::spawn(move || open.wait())),
                    Err(error) => retroflux_core::log!("Could not show the folder: {error}"),
                }
            }
            // Desktop systems ask for access when a folder is opened.
            Some(Request::StorageAccess) => self.input(Event::StorageAccess(true)),
            None => (),
        }
        self.refresh();
    }

    #[cfg(target_os = "macos")]
    fn choose_folder(&mut self) {
        let (send, receive) = std::sync::mpsc::channel();
        self.folder = Some(receive);
        // AppKit needs the main thread to open the panel, not to wait for it.
        let panel = rfd::AsyncFileDialog::new()
            .set_title("Choose Retroflux Folder")
            .set_can_create_directories(true)
            .set_parent(&self.window)
            .pick_folder();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let folder = pollster::block_on(panel).map(|folder| folder.path().to_owned());
            if send.send(folder).is_ok() {
                let _ = proxy.send_event(Notice::Host);
            }
        });
    }

    #[cfg(not(target_os = "macos"))]
    fn choose_folder(&mut self) {
        self.input(Event::Folder(Err(
            "Start Retroflux with the path to your Retroflux folder on this system.".into(),
        )));
    }

    fn launch(&mut self, launch: Launch) {
        if let Some(resolver) = self.frontend.resolver() {
            let result = resolver.plan(launch).and_then(|plan| {
                // A direct Wayland surface would bypass the window's shader chain.
                #[cfg(target_os = "linux")]
                let (plan, handoff) = if !self.external_shader
                    && matches!(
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
                            .send(NativeRequest::Gpu(reply))
                            .map_err(|e| e.to_string())?;
                        proxy.send_event(Notice::Host).map_err(|e| e.to_string())?;
                        // A dedicated wake (not a coalesced frame notice) serves
                        // each synchronous request. Closing the host drops the
                        // receiver before join; also bound a stalled handoff.
                        gpu.recv_timeout(Duration::from_secs(30))
                            .map_err(|e| format!("Waiting for the display GPU: {e}"))?
                    });
                    self.native = Some(NativeLaunch { request, display });
                    (plan, Some((send, self.proxy.clone())))
                } else {
                    (self.with_display_gpu(plan), None)
                };
                #[cfg(target_os = "macos")]
                let plan = self.with_display_gpu(plan);
                plan.start(
                    move |core| {
                        #[allow(unsafe_code)]
                        // SAFETY: UI playback explicitly trusts the installation and
                        // library Cores directories. Application joins before relaunch.
                        let mut core = unsafe { LibretroCore::open_reusable(core) }
                            .map_err(|e| e.to_string())?;
                        configure_graphics(&mut core, retroflux_libretro::HardwareApi::Auto);
                        #[cfg(target_os = "linux")]
                        if let Some((request, proxy)) = handoff {
                            #[allow(unsafe_code)]
                            // SAFETY: notice() drops the only presenter before replying.
                            // draw() waits for fallback or teardown before recreating it.
                            unsafe {
                                core.request_native_window(move || {
                                    let (reply, window) = mpsc::channel();
                                    request.send(NativeRequest::Window(reply)).ok()?;
                                    proxy.send_event(Notice::Host).ok()?;
                                    super::wayland::native_window(window.recv().ok()?).ok()
                                });
                            }
                        }
                        Ok(core)
                    },
                    self.frontend.playback_waker(),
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
    }

    #[cfg(unix)]
    fn notice(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(Ok(folder)) = self.folder.as_ref().map(|answer| answer.try_recv()) {
            self.folder = None;
            self.input(Event::Folder(Ok(folder)));
        }
        #[cfg(target_os = "linux")]
        if let Some(launch) = &mut self.native
            && let Ok(request) = launch.request.try_recv()
        {
            match request {
                NativeRequest::Window(reply) => {
                    self.frontend.prepare_native_launch(
                        &mut launch.display,
                        self.window.inner_size().into(),
                    );
                    self.presenter = None;
                    let _ = reply.send(self.window.clone());
                }
                NativeRequest::Gpu(reply) => {
                    let _ = reply.send(
                        Self::presenter(&mut self.presenter, &self.window)
                            .map(|p| p.video().gpu_context())
                            .map_err(|e| e.to_string()),
                    );
                }
            }
        }
        if self.frontend.playing() {
            self.refresh();
        }
    }

    fn finish_if_ready(&mut self) {
        if self
            .frontend
            .finish_if_ready(self.presenter.as_mut(), Game::finished)
        {
            #[cfg(target_os = "linux")]
            {
                self.native = None;
            }
            self.window.set_title(TITLE);
        }
    }

    fn presenter<'a>(
        slot: &'a mut Option<WgpuDisplay>,
        window: &Arc<Window>,
    ) -> crate::AppResult<&'a mut WgpuDisplay> {
        Ok(match slot {
            Some(presenter) => presenter,
            None => {
                let presenter =
                    Presenter::with_adapter_policy(window.clone(), Scale::Fit, adapter_policy())?;
                slot.insert(WgpuDisplay::new(presenter))
            }
        })
    }

    fn draw(&mut self) -> crate::AppResult<()> {
        // A queued OS redraw may overtake the worker's update event.
        if self.frontend.take_playback_notice() {
            self.finish_if_ready();
        }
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
            self.cursor = None;
        }
        if self.frontend.set_activity(activity) {
            self.refresh();
        }
    }

    fn key(&mut self, code: Code, pressed: bool, repeat: bool, synthetic: bool) {
        match self.frontend.keyboard(code, pressed, repeat, synthetic) {
            Some(Response::Library(event)) => self.input(event),
            Some(Response::Redraw) => self.refresh(),
            Some(Response::Fullscreen) => retroflux_window::toggle_fullscreen(&self.window),
            Some(Response::Resize(w, h)) => {
                let _ = self.window.request_inner_size(PhysicalSize::new(w, h));
            }
            None => (),
        }
    }
}

impl ApplicationHandler<Notice> for App {
    /// The last chance to save on macOS: Command-Q, the Dock and logging out
    /// end the process without returning from the event loop.
    fn exiting(&mut self, events: &ActiveEventLoop) {
        let result = self.error.take().map_or(Ok(()), Err);
        if let Err(error) = self.close(result) {
            if !events.exiting() {
                // Nobody is left to report it.
                retroflux_core::log!("error: {error}");
            }
            self.error = Some(error);
        }
    }

    fn user_event(&mut self, events: &ActiveEventLoop, notice: Notice) {
        if self.quit.load(Ordering::Acquire) {
            events.exit();
            return;
        }
        // Rearm before inspecting playback or draining library completions.
        match notice {
            Notice::Update => {
                self.updates.notice_received();
                if let Some(app) = &mut self.launcher
                    && app.frontend.take_playback_notice()
                {
                    app.finish_if_ready();
                    app.refresh();
                }
            }
            #[cfg(unix)]
            Notice::Host => {
                if let Some(app) = &mut self.launcher {
                    app.notice();
                }
            }
        }
    }

    fn resumed(&mut self, events: &ActiveEventLoop) {
        if let Some(app) = &mut self.launcher {
            app.check_display = true;
        } else {
            match Launcher::new(
                events,
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                self.proxy.clone(),
                self.frontend.take().expect("first resume"),
                self.fullscreen,
                self.shader.take(),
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
            WindowEvent::Focused(focused) => {
                app.active(focused);
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } if input_active(app.window.has_focus(), app.occluded) => {
                if let PhysicalKey::Code(key) = event.physical_key
                    && let Some(key) = code(key)
                {
                    app.key(key, event.state.is_pressed(), event.repeat, is_synthetic);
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
            WindowEvent::CursorLeft { .. } => {
                app.cursor = None;
                app.frontend.cancel_pointer();
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } if input_active(app.window.has_focus(), app.occluded) => {
                if let Some((x, y)) = app.cursor {
                    app.input(Event::Pointer {
                        down: state == ElementState::Pressed,
                        x,
                        y,
                    });
                }
            }
            WindowEvent::Touch(touch) if input_active(app.window.has_focus(), app.occluded) => {
                match touch.phase {
                    TouchPhase::Started | TouchPhase::Ended => app.input(Event::Pointer {
                        down: touch.phase == TouchPhase::Started,
                        x: touch.location.x as f32,
                        y: touch.location.y as f32,
                    }),
                    TouchPhase::Cancelled => app.frontend.cancel_pointer(),
                    _ => (),
                }
            }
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
        let resumed = !app.frontend.playing() && app.frontend.set_activity(activity);
        let draw_queued = app.frontend.update() || resumed;
        if draw_queued {
            app.refresh();
        }
        let now = Instant::now();
        // Keyboard state is also sampled each turn, even without a gamepad.
        if app.frontend.sample_pad(now, activity, true) {
            let pads = app
                .pads
                .as_mut()
                .map(|pads| pads.sample())
                .unwrap_or_default();
            if let Some(game) = app.frontend.game() {
                if game.pads(pads) {
                    app.refresh();
                }
            } else if let Some(event) = app.frontend.poll(now, pads[0]) {
                app.input(event);
            }
        }
        let wake = app.frontend.next_wake(
            Instant::now(),
            activity,
            WakeSources {
                poll_pad: app.pads.is_some(),
                draw_queued,
                ..Default::default()
            },
        );
        events.set_control_flow(wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_opens_at_a_comfortable_size_on_any_screen() {
        let size = |w, h| opening_size(Some(LogicalSize::new(w, h)));
        assert_eq!(size(3840.0, 1620.0), LogicalSize::new(1280.0, 720.0));
        assert_eq!(opening_size(None), LogicalSize::new(1280.0, 720.0));
        // A small laptop keeps the window on screen.
        let laptop = size(1280.0, 800.0);
        assert!(laptop.width < 1280.0 && laptop.height < 720.0);
        assert!(laptop.width > 1000.0);
        // A handheld screen is filled.
        assert_eq!(size(640.0, 480.0), LogicalSize::new(640.0, 480.0));
    }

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
    fn keypad_aliases_report_the_same_physical_actions() {
        assert_eq!(code(KeyCode::NumpadAdd), Some(Code::Equal));
        assert_eq!(code(KeyCode::NumpadSubtract), Some(Code::Minus));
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
