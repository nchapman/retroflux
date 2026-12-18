use std::error::Error;
use std::sync::Arc;
use std::time::{Duration, Instant};

use retroflux_input::{Button, Gamepads};
use retroflux_ui::{Frame, Navigation, Press, Ui, Viewport};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseButton, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::graphics::Graphics;
use crate::menu::{Menu, Message};

pub fn run() -> Result<(), Box<dyn Error>> {
    let mut app = App::default();
    EventLoop::new()?.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

#[derive(Default)]
struct App {
    launcher: Option<Launcher>,
    error: Option<Box<dyn Error>>,
}

struct Launcher {
    window: Arc<Window>,
    graphics: Graphics,
    ui: Ui,
    menu: Menu,
    frame: Option<Frame<Message>>,
    cursor: Option<(f32, f32)>,
    pressed: Option<Press<Message>>,
    pads: Option<Gamepads>,
    held: Option<(Button, Instant)>,
}

impl Launcher {
    fn new(events: &ActiveEventLoop) -> Result<Self, Box<dyn Error>> {
        let mut args = std::env::args_os().skip(1);
        let root = args.next().map(std::path::PathBuf::from);
        if args.next().is_some() {
            return Err("usage: launcher [LIBRARY_ROOT]".into());
        }
        let window = Arc::new(
            events.create_window(
                Window::default_attributes()
                    .with_title("Retroflux UI · Launcher")
                    .with_inner_size(PhysicalSize::new(640, 480)),
            )?,
        );
        let graphics = Graphics::new(window.clone())?;
        let ui = Ui::with_font(
            "Inter Tight",
            include_bytes!("fonts/InterTight.ttf").to_vec(),
        );
        let mut launcher = Self {
            window,
            graphics,
            ui,
            menu: Menu::new(root),
            frame: None,
            cursor: None,
            pressed: None,
            pads: Gamepads::new()
                .map_err(|e| eprintln!("Gamepad input unavailable: {e}"))
                .ok(),
            held: None,
        };
        launcher.refresh();
        Ok(launcher)
    }

    fn refresh(&mut self) {
        let size = self.window.inner_size();
        let zoom = f32::from(self.menu.percent()) / 100.0;
        self.frame = Viewport::new(size.width, size.height, 480.0, zoom)
            .map(|viewport| self.ui.layout(viewport, self.menu.view()));
        self.pressed = None;
        self.window.request_redraw();
    }

    fn activate(&mut self, mut message: Message) {
        if message == Message::Confirm {
            let Some(&action) = self.frame.as_ref().and_then(Frame::confirm) else {
                return;
            };
            message = action;
        }
        self.menu.apply(message);
        self.refresh();
    }

    fn navigate(&mut self, direction: Navigation) {
        if self.menu.navigate(direction) {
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
            ArrowUp => self.navigate(Navigation::Up),
            ArrowDown => self.navigate(Navigation::Down),
            PageUp => self.navigate(Navigation::PageUp),
            PageDown => self.navigate(Navigation::PageDown),
            Home => self.navigate(Navigation::First),
            End => self.navigate(Navigation::Last),
            Equal | NumpadAdd => self.activate(Message::Zoom(self.menu.percent() + 5)),
            Minus | NumpadSubtract => self.activate(Message::Zoom(self.menu.percent() - 5)),
            Digit0 => self.activate(Message::Zoom(100)),
            _ if repeat => (),
            Enter | Space => self.activate(Message::Confirm),
            Escape | Backspace => self.activate(Message::Back),
            KeyS => self.activate(Message::Sizes),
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

    fn poll(&mut self, now: Instant) {
        let Some(pads) = &mut self.pads else { return };
        let pad = pads.sample()[0];
        let Some(button) = [
            Button::Up,
            Button::Down,
            Button::L,
            Button::R,
            Button::A,
            Button::B,
            Button::Start,
        ]
        .into_iter()
        .find(|&b| pad.buttons[b as usize]) else {
            self.held = None;
            return;
        };
        let repeat = self.held.is_some_and(|(old, _)| old == button);
        if repeat && self.held.is_some_and(|(_, next)| now < next) {
            return;
        }
        self.held = Some((
            button,
            now + Duration::from_millis(if repeat { 70 } else { 350 }),
        ));
        match button {
            Button::Up => self.navigate(Navigation::Up),
            Button::Down => self.navigate(Navigation::Down),
            Button::L => self.navigate(Navigation::PageUp),
            Button::R => self.navigate(Navigation::PageDown),
            Button::A if !repeat => self.activate(Message::Confirm),
            Button::B if !repeat => self.activate(Message::Back),
            Button::Start if !repeat => self.activate(Message::Sizes),
            _ => (),
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.launcher.is_none() {
            match Launcher::new(events) {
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
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::Resized(_) => app.refresh(),
            WindowEvent::RedrawRequested => {
                if let Some(frame) = &app.frame
                    && let Err(error) = app.graphics.draw(&app.window, &mut app.ui, frame)
                {
                    self.error = Some(error.into());
                    events.exit();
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
        if app.menu.update() {
            app.refresh();
        }
        if app.window.has_focus() && app.pads.is_some() {
            let now = Instant::now();
            app.poll(now);
            events.set_control_flow(ControlFlow::WaitUntil(now + Duration::from_millis(16)));
        } else {
            events.set_control_flow(if app.menu.loading() {
                ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(30))
            } else {
                ControlFlow::Wait
            });
        }
    }
}
