//! NativeActivity owns the looper. A window can disappear while the session lives on.
mod input;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use android_activity::{AndroidApp, MainEvent, PollEvent, WindowManagerFlags};
use retroflux_frontend::WgpuDisplay;
use retroflux_frontend::{Application, Event, Library, Platform, menu::Menu};
use retroflux_native::{EXTENSIONS, Game};
use retroflux_video::{Presenter, Scale};

use crate::controls::Controls;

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

struct Host {
    frontend: Application<Game>,
    saves: PathBuf,
    controls: Controls,
    surface: Option<WgpuDisplay>,
    resumed: bool,
    focused: bool,
    dirty: bool,
    keep_awake: bool,
}

impl Host {
    fn new(storage: PathBuf, external: Option<PathBuf>) -> Result<Self> {
        let root = crate::library_root(&storage, external.as_deref())?;
        let theme = root.with_file_name("Theme");
        let library = Library {
            root,
            options: Default::default(),
        };
        let saves = storage.join("Saves");
        let mut menu = Menu::with_storage(library, storage, true, EXTENSIONS);
        menu.load_optional_theme(&theme);
        Ok(Self {
            saves,
            frontend: Application::new(Platform::Android, menu),
            controls: Controls::default(),
            surface: None,
            resumed: false,
            focused: false,
            dirty: true,
            keep_awake: false,
        })
    }

    fn dispatch(&mut self, app: &AndroidApp, event: Event) {
        if let Some(launch) = self.frontend.input(event) {
            let waker = app.create_waker();
            self.frontend
                .start(Game::start(launch, &self.saves, move || waker.wake()));
            if let Some(game) = self.frontend.game() {
                game.pad(self.controls.pad);
            }
        }
        self.dirty = true;
    }

    fn sync_player(&mut self, app: &AndroidApp) {
        let Some(game) = self.frontend.game() else {
            return;
        };
        game.set_active(self.resumed && self.focused && self.surface.is_some());
        let finished = game.finished();
        let running = !finished && game.running();
        if self.keep_awake != running {
            self.keep_awake = running;
            let keep = WindowManagerFlags::KEEP_SCREEN_ON;
            let none = WindowManagerFlags::empty();
            if running {
                app.set_window_flags(keep, none);
            } else {
                app.set_window_flags(none, keep);
            }
        }
        if finished {
            self.frontend.finished(self.surface.as_mut());
            self.dirty = true;
        }
    }

    fn reset_input(&mut self) {
        self.controls = Controls::default();
        self.frontend.reset_input();
        if let Some(game) = self.frontend.game() {
            game.pad(Default::default());
        } else {
            self.frontend.poll(Instant::now(), Default::default());
        }
    }

    fn release_surface(&mut self) {
        self.frontend.reset_graphics();
        self.surface = None;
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
            self.surface = Some(WgpuDisplay::new(Presenter::new(
                Window(window),
                Scale::Fit,
            )?));
            eprintln!("Retroflux: surface {}x{}", size.0, size.1);
        }
        self.dirty = self
            .frontend
            .draw(self.surface.as_mut().unwrap(), size, || {})?
            .retry;
        Ok(())
    }

    fn timeout(&mut self) -> Option<Duration> {
        // Wake only for loading, redraw, expiring notifications and held keys.
        if !self.resumed {
            return None;
        }
        if self.dirty {
            return Some(Duration::from_millis(16));
        }
        self.surface.as_ref()?;
        let now = Instant::now();
        let repeat = self.frontend.game().and_then(|g| g.repeat_deadline());
        self.frontend
            .deadline()
            .into_iter()
            .chain(repeat)
            .min()
            .map(|due| due.saturating_duration_since(now))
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
                    host.dirty |= host.frontend.playing();
                    return;
                }
                PollEvent::Main(event) => match event {
                    InitWindow { .. } => {
                        visible = true;
                        retrying = false;
                    }
                    TerminateWindow { .. } => {
                        // Android must not regain ownership until wgpu releases its window.
                        host.release_surface();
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
            // Playback would stop and join on drop anyway. Close explicitly
            // so a normal teardown also commits the active play session.
            host.frontend.close()?;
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
        host.dirty |= host
            .frontend
            .set_menu_active(host.focused && host.resumed && visible);
        if !host.focused || !host.resumed || !visible {
            host.reset_input();
        }
        if host.resumed && visible {
            if host.focused
                && host.surface.is_some()
                && host.frontend.game().is_none_or(|game| {
                    game.repeat_deadline()
                        .is_some_and(|due| due <= Instant::now())
                })
            {
                host.pad(&app);
            }
            host.dirty |= host.frontend.update();
            host.dirty |= host
                .frontend
                .deadline()
                .is_some_and(|due| due <= Instant::now());
            if host.dirty {
                if let Err(error) = host.draw(&app) {
                    // Pause via sync_player, then try a fresh device and window
                    // once. If that fails, wait for a lifecycle event, not a spin.
                    eprintln!("Retroflux: display unavailable: {error}");
                    host.release_surface();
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
