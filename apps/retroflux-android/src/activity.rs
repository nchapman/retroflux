//! NativeActivity owns the looper. A window can disappear while the session lives on.
mod input;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use android_activity::{AndroidApp, MainEvent, PollEvent, WindowManagerFlags};
use retroflux_frontend::WgpuDisplay;
use retroflux_frontend::playback::Game;
use retroflux_frontend::{
    Activity, Application, Event, Installation, Launch, Platform, Request, WakeSources,
    emulators::InstalledCores,
};
use retroflux_libretro::LibretroCore;
use retroflux_video::{Presenter, Scale};

use crate::controls::Controls;
use crate::system;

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

// extractNativeLibs puts the host and its cores together in an installer-owned
// directory. Never search the process working directory or writable storage.
#[allow(unsafe_code)]
fn packaged_libraries() -> Result<PathBuf> {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    let mut info = std::mem::MaybeUninit::<libc::Dl_info>::uninit();
    // SAFETY: android_main belongs to this loaded cdylib and info is writable.
    if unsafe {
        libc::dladdr(
            crate::android_main as *const () as *const _,
            info.as_mut_ptr(),
        )
    } == 0
    {
        return Err("Cannot locate Android host library".into());
    }
    // SAFETY: dladdr succeeded; the host remains mapped for this activity.
    let name = unsafe { info.assume_init() }.dli_fname;
    if name.is_null() {
        return Err("Missing Android host library path".into());
    }
    // SAFETY: dladdr returns a NUL-terminated filename for the loaded library.
    let name = unsafe { CStr::from_ptr(name) };
    let path = Path::new(OsStr::from_bytes(name.to_bytes()));
    if !path.is_absolute() || !path.ends_with("libretroflux_android.so") {
        return Err("Unexpected Android host library path".into());
    }
    Ok(path.parent().unwrap().to_owned())
}

struct Host {
    frontend: Application<Game>,
    /// Internal storage as the player sees it, not the app's private folder.
    shared: PathBuf,
    controls: Controls,
    surface: Option<WgpuDisplay>,
    refresh_checked: Option<Instant>,
    resumed: bool,
    focused: bool,
    dirty: bool,
    keep_awake: bool,
    playback_pending: Arc<AtomicBool>,
}

impl Host {
    fn new(app: &AndroidApp) -> Result<Self> {
        let shared = system::shared_storage(app).ok_or("missing shared storage")?;
        let installation = Installation {
            data: app.internal_data_path().ok_or("missing app storage")?,
            cores: InstalledCores::Package(packaged_libraries()?),
            home: shared.join("Retroflux"),
            storage_access: system::has_storage_access(app),
            choosing: system::is_choosing(app),
            // Android has no dependable way to open a file manager at a path.
            shows_folders: false,
            describe: crate::storage::describe,
        };
        let mut frontend = Application::installed(Platform::Android, installation);
        let waker = app.create_waker();
        frontend.set_waker(move || waker.wake());
        Ok(Self {
            frontend,
            shared,
            controls: Controls::default(),
            surface: None,
            refresh_checked: None,
            resumed: false,
            focused: false,
            dirty: true,
            keep_awake: false,
            playback_pending: Arc::default(),
        })
    }

    fn dispatch(&mut self, app: &AndroidApp, event: Event) {
        match self.frontend.input(event) {
            Some(Request::Launch(launch)) => self.launch(app, launch),
            Some(Request::ChooseFolder) => {
                if !system::choose_folder(app) {
                    let error = "This device has no folder picker. In a file manager, make a folder called Retroflux in internal storage with a folder called ROMs inside. Then open Retroflux again.";
                    self.dispatch(app, Event::Folder(Err(error.into())));
                }
            }
            Some(Request::StorageAccess) => {
                let shown = system::request_storage_access(app);
                if !shown {
                    self.dispatch(app, Event::StorageAccess(false));
                }
            }
            Some(Request::ShowFolder(_)) | None => (),
        }
        self.dirty = true;
    }

    /// Android delivers a system screen's result before it resumes the
    /// activity. Storage access can also change while the app is away.
    fn answers(&mut self, app: &AndroidApp) {
        self.dispatch(app, Event::StorageAccess(system::has_storage_access(app)));
        if let Some(answer) = system::take_folder(app) {
            let folder = crate::storage::folder(&answer, &self.shared);
            self.dispatch(app, Event::Folder(folder));
        }
    }

    fn launch(&mut self, app: &AndroidApp, launch: Launch) {
        if let Some(resolver) = self.frontend.resolver() {
            let waker = app.create_waker();
            let pending = self.playback_pending.clone();
            let game = resolver.plan(launch).and_then(|plan| {
                plan.start(
                    move |path| {
                        #[allow(unsafe_code)]
                        // SAFETY: The installation is the signed APK's extracted library
                        // directory. It contains trusted, reusable cores only.
                        unsafe { LibretroCore::open_reusable(path) }.map_err(|e| e.to_string())
                    },
                    move || {
                        if !pending.swap(true, Ordering::AcqRel) {
                            waker.wake();
                        }
                    },
                )
            });
            self.frontend.start(game);
            if let Some(game) = self.frontend.game() {
                game.pad(self.controls.pad);
            }
        }
    }

    fn activity(&self, visible: bool) -> Activity {
        Activity {
            resumed: self.resumed,
            focused: self.focused,
            visible,
            surface_ready: self.surface.is_some(),
        }
    }

    fn sync_player(&mut self, app: &AndroidApp, visible: bool) {
        self.dirty |= self.frontend.set_activity(self.activity(visible));
        let Some(game) = self.frontend.game() else {
            return;
        };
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
        // Mode changes need not resize the window. Recheck only on existing
        // menu draws, never by scheduling a wake or polling during playback.
        if self.frontend.game().is_none_or(|game| game.menu_open())
            && self
                .refresh_checked
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(1))
        {
            self.frontend
                .set_display_refresh_millihertz(crate::refresh::display_rate(app));
            self.refresh_checked = Some(Instant::now());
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
        let now = Instant::now();
        self.frontend
            .next_wake(
                now,
                self.activity(true),
                WakeSources {
                    poll_pad: false,
                    retry_draw: self.dirty,
                },
            )
            // NativeActivity truncates to whole milliseconds. Round up so
            // fractional refresh periods don't end in a zero-timeout spin.
            .map(|due| {
                let wait = due.saturating_duration_since(now);
                Duration::from_millis(wait.as_nanos().div_ceil(1_000_000) as u64)
            })
    }
}

pub fn run(app: AndroidApp) -> Result<()> {
    let mut host = Host::new(&app)?;
    host.frontend
        .configure_ui_base(system::ui_base(&app).as_deref());
    host.frontend.enable_library_metadata();
    // NativeActivity refreshes this shared configuration before ConfigChanged.
    let config = app.config();
    host.frontend.set_display_density_dpi(config.density());
    let mut visible = false;
    let mut destroyed = false;
    let mut retrying = false;
    while !destroyed {
        let mut input = false;
        let mut resumed = false;
        let timeout = if visible { host.timeout() } else { None };
        app.poll_events(timeout, |event| {
            use MainEvent::*;
            match event {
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
                    Resume { .. } => {
                        host.resumed = true;
                        resumed = true;
                    }
                    Pause | Stop => host.resumed = false,
                    GainedFocus => host.focused = true,
                    LostFocus => host.focused = false,
                    InputAvailable => {
                        input = true;
                        return;
                    }
                    Destroy => destroyed = true,
                    ConfigChanged { .. } => host.frontend.set_display_density_dpi(config.density()),
                    WindowResized { .. } | RedrawNeeded { .. } | ContentRectChanged { .. } => (),
                    _ => return,
                },
                _ => return,
            }
            host.refresh_checked = None;
            host.dirty = true;
        });
        if destroyed {
            // Playback would stop and join on drop anyway. Close explicitly
            // so a normal teardown also commits the active play session.
            host.release_surface();
            host.frontend.shutdown(Ok(()))?;
            break;
        }
        // ALooper can fold wakes into any event. Rearm before sampling the
        // player; a UI-only wake just lets the usual update below run.
        if host.playback_pending.swap(false, Ordering::AcqRel) {
            host.dirty |= host.frontend.playing();
        }
        if resumed {
            host.answers(&app);
        }
        let active = host.activity(visible).interactive();
        if input {
            match app.input_events_iter() {
                Ok(mut events) => {
                    while events.next(|event| {
                        if active {
                            host.input(&app, event)
                        } else {
                            android_activity::InputStatus::Unhandled
                        }
                    }) {}
                }
                Err(error) => {
                    eprintln!("Retroflux: skipping input batch: {error}");
                    host.reset_input();
                }
            }
        }
        if !active {
            host.reset_input();
        }
        if host.resumed && visible {
            if active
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
        host.sync_player(&app, visible);
    }
    Ok(())
}
