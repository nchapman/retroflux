use std::error::Error;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use retroflux_frontend::WgpuDisplay;
use retroflux_frontend::{Application, Event, Platform, menu::Menu};
use retroflux_input::{Button, Gamepads};
use retroflux_video::{Presenter, Scale};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseButton, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

use super::player::Player;
use crate::sound::Warmup;
use crate::windowed::{Game, Notice, SharedPads};

const TITLE: &str = "Retroflux · Library";

pub fn run(menu: Menu, player: Option<Player>, fullscreen: bool) -> Result<(), Box<dyn Error>> {
    let events = EventLoop::<Notice>::with_user_event().build()?;
    let mut app = App {
        menu: Some(menu),
        player,
        fullscreen,
        proxy: events.create_proxy(),
        launcher: None,
        error: None,
    };
    events.run_app(&mut app)?;
    if let Some(host) = &mut app.launcher {
        host.frontend.close()?;
    }
    app.error.map_or(Ok(()), Err)
}

struct App {
    proxy: EventLoopProxy<Notice>,
    menu: Option<Menu>,
    player: Option<Player>,
    fullscreen: bool,
    launcher: Option<Launcher>,
    error: Option<Box<dyn Error>>,
}

struct Launcher {
    player: Option<Player>,
    proxy: EventLoopProxy<Notice>,
    frontend: Application<Game>,
    warmup: Option<Warmup>,
    presenter: WgpuDisplay,
    window: Arc<Window>,
    cursor: Option<(f32, f32)>,
    occluded: bool,
    pads: SharedPads,
}

impl Launcher {
    fn new(
        events: &ActiveEventLoop,
        proxy: EventLoopProxy<Notice>,
        menu: Menu,
        player: Option<Player>,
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
        let mut launcher = Self {
            window,
            presenter,
            frontend: Application::new(Platform::Desktop, menu),
            player,
            warmup: None,
            proxy,
            cursor: None,
            occluded: false,
            pads: Arc::new(Mutex::new(
                Gamepads::new()
                    .map_err(|e| eprintln!("Gamepad input unavailable: {e}"))
                    .ok(),
            )),
        };
        launcher.refresh();
        Ok(launcher)
    }

    fn refresh(&mut self) {
        if self.frontend.playable() {
            Warmup::prepare(&mut self.warmup);
        }
        self.window.request_redraw();
    }

    fn input(&mut self, event: Event) {
        if let Some(launch) = self.frontend.input(event)
            && let Some(player) = &self.player
        {
            let game = launch.game;
            let settings = if launch.fresh {
                player.settings_with_resume(&game, false)
            } else {
                player.settings(&game)
            };
            self.frontend.start(settings.and_then(|args| {
                Game::start(args, game.name, launch.platform, self.proxy.clone())
                    .map_err(|e| e.to_string())
            }));
            if self.frontend.playing() {
                Warmup::prepare(&mut self.warmup);
                self.window.set_title("Retroflux · Loading…");
                self.cursor = None;
            }
        }
        self.refresh();
    }

    fn notice(&mut self, notice: Notice) -> crate::AppResult<()> {
        let Some(game) = self.frontend.game() else {
            return Ok(());
        };
        match notice {
            Notice::Ready => {
                self.window.set_title("Retroflux");
                game.connect(
                    self.window.clone(),
                    self.presenter.video().gpu_context(),
                    self.pads.clone(),
                    Warmup::claim(&mut self.warmup),
                    self.proxy.clone(),
                )?;
            }
            Notice::Frame => game.frame_ready(),
            Notice::Finished => {
                self.frontend.finished(Some(&mut self.presenter));
                self.window.set_title(TITLE);
                self.refresh();
            }
        }
        Ok(())
    }

    fn draw(&mut self) -> crate::AppResult<()> {
        let mut present = None;
        let draw =
            self.frontend
                .draw(&mut self.presenter, self.window.inner_size().into(), || {
                    self.window.pre_present_notify();
                    present = Some(Instant::now());
                })?;
        if let (Some(game), Some(frame), Some(call)) =
            (self.frontend.game(), draw.presented, present)
        {
            game.presented(frame, call);
        }
        if draw.retry {
            self.window.request_redraw();
        }
        Ok(())
    }

    fn key(&mut self, key: KeyCode, repeat: bool) {
        use KeyCode::*;
        let button = |b| Event::Button(b, repeat);
        let event = match key {
            ArrowUp => button(Button::Up),
            ArrowDown => button(Button::Down),
            ArrowLeft | PageUp => button(Button::Left),
            ArrowRight | PageDown => button(Button::Right),
            Home => Event::First,
            End => Event::Last,
            KeyQ => button(Button::L),
            KeyE => button(Button::R),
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

impl ApplicationHandler<Notice> for App {
    fn user_event(&mut self, events: &ActiveEventLoop, notice: Notice) {
        if let Some(app) = &mut self.launcher
            && let Err(error) = app.notice(notice)
        {
            self.error = Some(error);
            events.exit();
        }
    }

    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.launcher.is_none() {
            match Launcher::new(
                events,
                self.proxy.clone(),
                self.menu.take().expect("first resume"),
                self.player.take(),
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
        match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => events.exit(),
            WindowEvent::RedrawRequested => {
                if let Err(error) = app.draw() {
                    self.error = Some(error);
                    events.exit();
                }
            }
            event @ (WindowEvent::KeyboardInput { .. } | WindowEvent::Focused(_))
                if app.frontend.playing() =>
            {
                let game = app.frontend.game().unwrap();
                match event {
                    WindowEvent::Focused(focused) => game.focus(focused),
                    WindowEvent::KeyboardInput {
                        event,
                        is_synthetic,
                        ..
                    } => {
                        game.key(retroflux_window::key_action(
                            event.physical_key,
                            event.state,
                            is_synthetic,
                            event.repeat,
                        ));
                    }
                    _ => (),
                }
            }
            WindowEvent::Resized(_) => app.refresh(),
            WindowEvent::Occluded(hidden) => {
                app.occluded = hidden;
                if !hidden {
                    app.refresh();
                }
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if event.state.is_pressed() => {
                if let PhysicalKey::Code(key) = event.physical_key {
                    app.key(key, event.repeat);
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
        if app.frontend.playing() {
            let (flow, redraw) =
                retroflux_window::redraw_policy(app.frontend.deadline(), Instant::now());
            if redraw {
                app.window.request_redraw();
            }
            events.set_control_flow(flow);
            return;
        }
        let resumed = app
            .frontend
            .set_menu_active(!app.occluded && app.window.has_focus());
        if app.frontend.update() || resumed {
            app.refresh();
        }
        // No worker remains after join, so the backend can be sampled without
        // holding a lock across a call into the controller driver.
        if app.window.has_focus()
            && let Some(shared) = Arc::get_mut(&mut app.pads)
            && let Ok(Some(pads)) = shared.get_mut()
        {
            let now = Instant::now();
            let pad = pads.sample()[0];
            if let Some(event) = app.frontend.poll(now, pad) {
                app.input(event);
            }
            let poll = now + Duration::from_nanos(1_000_000_000 / 60);
            let wake = app.frontend.deadline().map_or(poll, |due| due.min(poll));
            events.set_control_flow(ControlFlow::WaitUntil(wake));
        } else {
            events.set_control_flow(
                app.frontend
                    .deadline()
                    .map_or(ControlFlow::Wait, ControlFlow::WaitUntil),
            );
        }
    }
}
