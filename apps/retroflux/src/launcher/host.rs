use std::error::Error;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use retroflux_frontend::Library;
use retroflux_frontend::menu::{Menu, Message, Movement};
use retroflux_frontend::ui::{self, Graphics};
use retroflux_input::{Button, Gamepads, Pad};
use retroflux_ui::{Frame, Navigation, Press, Ui, Viewport};
use retroflux_video::{Presenter, Scale};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseButton, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

use super::player::Player;
use crate::repeat::Held;
use crate::sound::Warmup;
use crate::windowed::{Game, Notice, SharedPads};

const TITLE: &str = "Retroflux · Library";

pub fn run(
    library: Option<Library>,
    player: Option<Player>,
    fullscreen: bool,
) -> Result<(), Box<dyn Error>> {
    let events = EventLoop::<Notice>::with_user_event().build()?;
    let mut app = App {
        library,
        player,
        fullscreen,
        proxy: events.create_proxy(),
        launcher: None,
        error: None,
    };
    events.run_app(&mut app)?;
    if let Some(mut game) = app.launcher.as_mut().and_then(|app| app.game.take()) {
        game.finish()?;
    }
    app.error.map_or(Ok(()), Err)
}

struct App {
    proxy: EventLoopProxy<Notice>,
    library: Option<Library>,
    player: Option<Player>,
    fullscreen: bool,
    launcher: Option<Launcher>,
    error: Option<Box<dyn Error>>,
}

struct Launcher {
    player: Option<Player>,
    proxy: EventLoopProxy<Notice>,
    game: Option<Game>,
    awaiting_frame: bool,
    warmup: Option<Warmup>,
    presenter: Presenter,
    wait_release: bool,
    window: Arc<Window>,
    graphics: Graphics,
    ui: Ui,
    menu: Menu,
    frame: Option<Frame<Message>>,
    cursor: Option<(f32, f32)>,
    pressed: Option<Press<Message>>,
    pads: SharedPads,
    held: Option<Held<Button>>,
}

impl Launcher {
    fn new(
        events: &ActiveEventLoop,
        proxy: EventLoopProxy<Notice>,
        library: Option<Library>,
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
        let presenter = Presenter::new(window.clone(), Scale::Fit)?;
        let ui = ui::new();
        let mut launcher = Self {
            window,
            presenter,
            graphics: Graphics::default(),
            ui,
            menu: Menu::new(library, player.is_some()),
            player,
            game: None,
            awaiting_frame: false,
            warmup: None,
            proxy,
            wait_release: false,
            frame: None,
            cursor: None,
            pressed: None,
            pads: Arc::new(Mutex::new(
                Gamepads::new()
                    .map_err(|e| eprintln!("Gamepad input unavailable: {e}"))
                    .ok(),
            )),
            held: None,
        };
        launcher.refresh();
        Ok(launcher)
    }

    fn refresh(&mut self) {
        if self.game.is_none() && self.menu.playable() {
            Warmup::prepare(&mut self.warmup);
        }
        let size = self.window.inner_size();
        let zoom = f32::from(self.menu.layout_percent()) / 100.0;
        self.frame = Viewport::new(size.width, size.height, 480.0, zoom).map(|viewport| {
            self.ui
                .layout(viewport, self.menu.view(viewport.logical_size().0))
        });
        self.pressed = None;
        self.window.request_redraw();
    }

    fn activate(&mut self, mut message: Message) {
        let fresh = message == Message::Fresh;
        if matches!(message, Message::Confirm | Message::Fresh) {
            let Some(&action) = self.frame.as_ref().and_then(Frame::confirm) else {
                return;
            };
            message = action;
        }
        if let Some(game) = self.menu.apply(message)
            && let Some(player) = &self.player
        {
            let settings = if fresh {
                player.settings_with_resume(&game, false)
            } else {
                player.settings(&game)
            };
            match settings.and_then(|args| {
                Game::start(args, game.name, self.proxy.clone()).map_err(|e| e.to_string())
            }) {
                Ok(game) => {
                    Warmup::prepare(&mut self.warmup);
                    self.game = Some(game);
                    self.awaiting_frame = true;
                    self.held = None;
                    self.wait_release = true;
                    self.window.set_title("Retroflux · Loading…");
                    self.cursor = None;
                }
                Err(error) => self.menu.failed(error),
            }
        }
        self.refresh();
    }

    fn notice(&mut self, notice: Notice) -> crate::AppResult<()> {
        let Some(game) = &mut self.game else {
            return Ok(());
        };
        match notice {
            Notice::Ready => {
                self.window.set_title("Retroflux");
                game.connect(
                    self.window.clone(),
                    self.presenter.gpu_context(),
                    self.pads.clone(),
                    Warmup::claim(&mut self.warmup),
                    self.proxy.clone(),
                )?;
            }
            Notice::Frame => game.frame_ready(),
            Notice::Finished => {
                if let Err(error) = game.finish() {
                    self.menu.failed(error);
                }
                self.game = None;
                self.presenter.clear_frame();
                self.window.set_title(TITLE);
                self.refresh();
            }
        }
        Ok(())
    }

    fn draw(&mut self) -> crate::AppResult<()> {
        if let Some(game) = &mut self.game {
            game.draw(&self.window, &mut self.presenter)?;
            if self.awaiting_frame && game.has_frame() {
                self.awaiting_frame = false;
                self.menu.played();
            }
        } else if let Some(frame) = &self.frame
            && self.graphics.draw(
                &mut self.presenter,
                self.window.inner_size().into(),
                &mut self.ui,
                frame,
                None,
                || self.window.pre_present_notify(),
            )?
        {
            self.window.request_redraw();
        }
        Ok(())
    }

    fn navigate(&mut self, direction: Movement, repeat: bool) {
        if self.menu.navigate(direction, repeat) {
            self.refresh();
        }
    }

    fn pointer(&mut self, down: bool, x: f32, y: f32) {
        let Some(frame) = &self.frame else { return };
        if down {
            self.pressed = frame.press(x, y);
        } else if let Some(action) = self.pressed.take().and_then(|p| p.release(frame, x, y)) {
            self.activate(action);
        }
    }

    fn key(&mut self, key: KeyCode, repeat: bool) {
        use KeyCode::*;
        match key {
            ArrowUp => self.navigate(Movement::List(Navigation::Up), repeat),
            ArrowDown => self.navigate(Movement::List(Navigation::Down), repeat),
            ArrowLeft | PageUp => self.navigate(Movement::List(Navigation::PageUp), repeat),
            ArrowRight | PageDown => self.navigate(Movement::List(Navigation::PageDown), repeat),
            Home => self.navigate(Movement::List(Navigation::First), repeat),
            End => self.navigate(Movement::List(Navigation::Last), repeat),
            KeyQ => self.navigate(Movement::PreviousGroup, repeat),
            KeyE => self.navigate(Movement::NextGroup, repeat),
            Equal | NumpadAdd => self.activate(Message::Zoom(self.menu.percent() + 5)),
            Minus | NumpadSubtract => self.activate(Message::Zoom(self.menu.percent() - 5)),
            Digit0 => self.activate(Message::Zoom(100)),
            _ if repeat => (),
            Enter | Space => self.activate(Message::Confirm),
            Escape | Backspace => self.activate(Message::Back),
            KeyF => retroflux_window::toggle_fullscreen(&self.window),
            KeyS => self.activate(Message::Sizes),
            KeyY => self.activate(Message::ToggleFavorite),
            KeyX if self.menu.playable() => self.activate(Message::Fresh),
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
            }
        }
    }

    fn poll(&mut self, now: Instant, pad: Pad) {
        if self.wait_release {
            self.wait_release = pad.buttons.iter().any(|&pressed| pressed);
            return;
        }
        let Some(button) = [
            Button::Up,
            Button::Down,
            Button::Left,
            Button::Right,
            Button::L,
            Button::R,
            Button::L2,
            Button::R2,
            Button::A,
            Button::X,
            Button::Y,
            Button::B,
            Button::Start,
        ]
        .into_iter()
        .find(|&b| pad.buttons[b as usize]) else {
            self.held = None;
            return;
        };
        let repeat = if let Some(held) = &mut self.held
            && held.button == button
        {
            if !held.repeat(now) {
                return;
            }
            true
        } else {
            self.held = Some(Held::new(button, now));
            false
        };
        match button {
            Button::Up => self.navigate(Movement::List(Navigation::Up), repeat),
            Button::Down => self.navigate(Movement::List(Navigation::Down), repeat),
            Button::Left | Button::L2 => self.navigate(Movement::List(Navigation::PageUp), repeat),
            Button::Right | Button::R2 => {
                self.navigate(Movement::List(Navigation::PageDown), repeat)
            }
            Button::L => self.navigate(Movement::PreviousGroup, repeat),
            Button::R => self.navigate(Movement::NextGroup, repeat),
            Button::A if !repeat => self.activate(Message::Confirm),
            Button::X if !repeat && self.menu.playable() => self.activate(Message::Fresh),
            Button::Y if !repeat => self.activate(Message::ToggleFavorite),
            Button::B if !repeat => self.activate(Message::Back),
            Button::Start if !repeat => self.activate(Message::Sizes),
            _ => (),
        }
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
                self.library.take(),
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
            event if app.game.is_some() => {
                let game = app.game.as_mut().unwrap();
                match event {
                    WindowEvent::Resized(_) | WindowEvent::Occluded(false) => {
                        app.window.request_redraw()
                    }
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
            WindowEvent::Resized(_) | WindowEvent::Occluded(false) => app.refresh(),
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
            WindowEvent::CursorLeft { .. } | WindowEvent::Focused(false) => {
                app.cursor = None;
                app.pressed = None;
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } => {
                if let Some((x, y)) = app.cursor {
                    app.pointer(state == ElementState::Pressed, x, y);
                }
            }
            WindowEvent::Touch(touch) => match touch.phase {
                TouchPhase::Started | TouchPhase::Ended => app.pointer(
                    touch.phase == TouchPhase::Started,
                    touch.location.x as f32,
                    touch.location.y as f32,
                ),
                TouchPhase::Cancelled => app.pressed = None,
                _ => (),
            },
            _ => (),
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        let Some(app) = &mut self.launcher else {
            return;
        };
        if let Some(game) = &app.game {
            let (flow, redraw) = retroflux_window::redraw_policy(game.deadline(), Instant::now());
            if redraw {
                app.window.request_redraw();
            }
            events.set_control_flow(flow);
            return;
        }
        if app.menu.update() {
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
            app.poll(now, pad);
            events.set_control_flow(ControlFlow::WaitUntil(now + Duration::from_millis(16)));
        } else {
            events.set_control_flow(if app.menu.loading() {
                ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(30))
            } else {
                app.menu
                    .deadline()
                    .map_or(ControlFlow::Wait, ControlFlow::WaitUntil)
            });
        }
    }
}
