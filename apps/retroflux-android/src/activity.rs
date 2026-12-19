//! NativeActivity owns the looper. A window can disappear while the session lives on.
mod input;
mod pause;

use std::path::PathBuf;
use std::time::Duration;

use android_activity::{AndroidApp, MainEvent, PollEvent, WindowManagerFlags};
use retroflux_frontend::menu::{Menu, Message};
use retroflux_frontend::{Library, ui};
use retroflux_ui::{Frame, Press, Ui, Viewport};
use retroflux_video::{FrameReceiver, Presenter, Scale};

use crate::controls::Controls;
use crate::playback::{Cartridge, Command, Playback};
use pause::Pause;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

// NativeWindow owns the window handle. Android has no separate display
// object, but wgpu still needs the Android display type to select a backend.
struct Window(ndk::native_window::NativeWindow);

impl wgpu::rwh::HasWindowHandle for Window {
    fn window_handle(
        &self,
    ) -> std::result::Result<wgpu::rwh::WindowHandle<'_>, wgpu::rwh::HandleError> {
        self.0.window_handle()
    }
}

impl wgpu::rwh::HasDisplayHandle for Window {
    fn display_handle(
        &self,
    ) -> std::result::Result<wgpu::rwh::DisplayHandle<'_>, wgpu::rwh::HandleError> {
        Ok(wgpu::rwh::DisplayHandle::android())
    }
}

struct Surface {
    presenter: Presenter,
    graphics: ui::Graphics,
}

struct Game {
    title: String,
    core: &'static str,
    player: Playback,
    frames: FrameReceiver,
    presented: u64,
    pause: Option<Pause>,
    stopping: bool,
    running: bool,
}

struct Host {
    menu: Menu,
    saves: PathBuf,
    ui: Ui,
    frame: Option<Frame<Message>>,
    press: Option<Press<Message>>,
    controls: Controls,
    game: Option<Game>,
    surface: Option<Surface>,
    resumed: bool,
    focused: bool,
    dirty: bool,
}

impl Host {
    fn new(storage: PathBuf, external: Option<PathBuf>) -> Result<Self> {
        // Only cartridges live in the app-specific USB-accessible directory.
        // History, preferences and saves remain in private internal storage.
        let root = crate::library_root(&storage, external.as_deref())?;
        let library = Library {
            root,
            options: Default::default(),
        };
        Ok(Self {
            saves: storage.join("Saves"),
            menu: Menu::with_storage(library, storage, true, &["gb", "gbc", "pulse"]),
            ui: ui::new(),
            frame: None,
            press: None,
            controls: Controls::default(),
            game: None,
            surface: None,
            resumed: false,
            focused: false,
            dirty: true,
        })
    }

    fn activate(&mut self, app: &AndroidApp, mut action: Message) {
        if matches!(action, Message::Confirm | Message::Fresh) {
            let Some(&selected) = self.frame.as_ref().and_then(Frame::confirm) else {
                return;
            };
            action = selected;
        }
        self.dirty = true;
        if let Some(game) = self.menu.apply(action) {
            let cartridge = match Cartridge::new(game.path, &self.saves) {
                Ok(cartridge) => cartridge,
                Err(error) => return self.menu.failed(error),
            };
            let core = cartridge.name();
            let waker = app.create_waker();
            match Playback::start(cartridge, move || waker.wake()) {
                Ok((player, frames)) => {
                    self.frame = None;
                    self.press = None;
                    self.game = Some(Game {
                        title: game.name,
                        core,
                        player,
                        frames,
                        presented: 0,
                        pause: None,
                        stopping: false,
                        running: false,
                    });
                }
                Err(error) => self.menu.failed(error.to_string()),
            }
        }
    }

    fn sync_player(&mut self, app: &AndroidApp) {
        let Some(game) = &mut self.game else { return };
        let running = self.resumed
            && self.focused
            && self.surface.is_some()
            && game.pause.is_none()
            && !game.stopping;
        if game.running != running {
            game.running = running;
            let keep = WindowManagerFlags::KEEP_SCREEN_ON;
            let none = WindowManagerFlags::empty();
            if running {
                app.set_window_flags(keep, none);
                game.player.send(Command::Resume);
            } else {
                app.set_window_flags(none, keep);
                game.player.send(Command::Pause);
            }
        }
        if game.player.finished() {
            let game = self.game.take().unwrap();
            app.set_window_flags(
                WindowManagerFlags::empty(),
                WindowManagerFlags::KEEP_SCREEN_ON,
            );
            eprintln!("Retroflux: {} game presents", game.presented);
            if let Err(error) = game.player.join() {
                self.menu.failed(error);
            }
            self.dirty = true;
        }
    }

    fn reset_input(&mut self) {
        self.controls = Controls::default();
        self.press = None;
        if let Some(game) = &mut self.game {
            game.player.send(Command::Pad(Default::default()));
            if let Some(pause) = &mut game.pause {
                pause.press = None;
            }
        }
    }

    fn draw(&mut self, app: &AndroidApp) -> Result<()> {
        let Some(window) = app.native_window() else {
            return Ok(());
        };
        let size = (window.width() as u32, window.height() as u32);
        if size.0 == 0 || size.1 == 0 {
            return Ok(());
        }
        if self.surface.is_none() {
            self.surface = Some(Surface {
                presenter: Presenter::new(Window(window), Scale::Fit)?,
                graphics: ui::Graphics::default(),
            });
            eprintln!("Retroflux: surface {}x{}", size.0, size.1);
        }
        let surface = self.surface.as_mut().unwrap();
        self.dirty = false;
        if let Some(game) = &mut self.game {
            if let Some(pause) = &mut game.pause {
                self.dirty = pause.draw(surface, size, &mut self.ui, &game.title, game.core)?;
            } else if surface
                .presenter
                .draw_latest(size, &mut game.frames, || {})?
            {
                if game.presented == 0 {
                    self.menu.played();
                    eprintln!("Retroflux: {} first present", game.core);
                }
                game.presented += 1;
            }
        } else {
            let zoom = f32::from(self.menu.layout_percent()) / 100.0;
            if let Some(viewport) = Viewport::new(size.0, size.1, 480.0, zoom) {
                let frame = self
                    .ui
                    .layout(viewport, self.menu.view(viewport.logical_size().0));
                self.dirty = surface.graphics.draw(
                    &mut surface.presenter,
                    size,
                    &mut self.ui,
                    &frame,
                    None,
                    || {},
                )?;
                self.frame = Some(frame);
            }
        }
        Ok(())
    }

    fn timeout(&self) -> Option<Duration> {
        // Browser discovery and history writes are asynchronous. A static
        // library, a paused game and a hidden activity need no periodic wake.
        let pending = self.dirty || (self.game.is_none() && self.menu.loading());
        (self.resumed && pending).then_some(Duration::from_millis(16))
    }
}

pub fn run(app: AndroidApp) -> Result<()> {
    let mut host = Host::new(
        app.internal_data_path().ok_or("missing app storage")?,
        app.external_data_path(),
    )?;
    let mut visible = false;
    let mut destroyed = false;
    let mut retrying = false;
    while !destroyed {
        let mut input = false;
        let timeout = if visible { host.timeout() } else { None };
        app.poll_events(timeout, |event| {
            use MainEvent::*;
            match event {
                PollEvent::Wake => {
                    host.dirty |= host.game.is_some();
                    return;
                }
                PollEvent::Main(event) => match event {
                    InitWindow { .. } => {
                        visible = true;
                        retrying = false;
                    }
                    TerminateWindow { .. } => {
                        // Android must not regain ownership until wgpu releases its window.
                        host.surface = None;
                        visible = false;
                    }
                    Resume { .. } => host.resumed = true,
                    Pause | Stop => host.resumed = false,
                    GainedFocus => host.focused = true,
                    LostFocus => host.focused = false,
                    InputAvailable => {
                        input = true;
                        return;
                    }
                    Destroy => destroyed = true,
                    WindowResized { .. } | RedrawNeeded { .. } | ContentRectChanged { .. } => (),
                    _ => return,
                },
                _ => return,
            }
            host.dirty = true;
        });
        if destroyed {
            break;
        }
        if input {
            match app.input_events_iter() {
                Ok(mut events) => while events.next(|event| host.input(&app, event)) {},
                Err(error) => {
                    eprintln!("Retroflux: skipping input batch: {error}");
                    host.reset_input();
                }
            }
        }
        if !host.focused || !host.resumed || !visible {
            host.reset_input();
        }
        if host.resumed && visible {
            if host.game.is_none() || host.menu.loading() {
                host.dirty |= host.menu.update();
            }
            if host.dirty {
                if let Err(error) = host.draw(&app) {
                    // Pause via sync_player, then try a fresh device and window
                    // once. If that fails, wait for a lifecycle event, not a spin.
                    eprintln!("Retroflux: display unavailable: {error}");
                    host.surface = None;
                    host.reset_input();
                    host.dirty = !retrying;
                    retrying = true;
                } else {
                    retrying = false;
                }
            }
        } else {
            host.dirty = false;
        }
        host.sync_player(&app);
    }
    Ok(())
}
