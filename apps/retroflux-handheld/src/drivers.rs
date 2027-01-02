//! The library owns the preferred driver. During load the worker can ask the
//! SDL thread for a GLES panel or a dedicated Vulkan window, never both at
//! once. Drop Pending before joining; drop Screens only after the join.
use std::cell::Cell;
use std::ffi::CString;
use std::rc::Rc;
use std::sync::{Arc, mpsc};

use ash::{khr, vk, vk::Handle};

use retroflux_frontend::playback::{Game, LaunchPlan, NativeDisplay};
use retroflux_frontend::{AppResult, Application, Draw, Presentation};
use retroflux_libretro::{GlesOutput, HandheldSurface};
use sdl2::video::Window;

#[cfg(test)]
use crate::Storage;
use crate::renderer::{self, Panel, Renderer};
use crate::{Device, display, host, vulkan};

type Reply<T> = mpsc::Sender<Result<T, String>>;

enum Request {
    Gles(Reply<Option<GlesOutput>>),
    Vulkan(Reply<Target>),
    Surface(usize, Reply<vk::SurfaceKHR>),
}

struct Target {
    extensions: Vec<CString>,
    direct: bool,
    suspended: Arc<std::sync::atomic::AtomicBool>,
    size: (u32, u32),
}

struct Client {
    send: mpsc::Sender<Request>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Client {
    fn request<T>(&self, make: impl FnOnce(Reply<T>) -> Request) -> Result<T, String> {
        let (send, receive) = mpsc::channel();
        self.send.send(make(send)).map_err(|_| "display closed")?;
        (self.wake)();
        receive.recv().map_err(|_| "display closed")?
    }
}

struct Surface(Target, Arc<Client>);

#[allow(unsafe_code)]
// SAFETY: The event loop holds the dedicated window until the worker joins.
// SDL creation runs on its owner thread while the worker holds the instance;
// the direct path needs no SDL calls. Neither retains the Vulkan handles.
unsafe impl HandheldSurface for Surface {
    fn extensions(&self) -> Vec<CString> {
        self.0.extensions.clone()
    }

    fn size(&self) -> (u32, u32) {
        if !self.0.direct && self.0.suspended.load(std::sync::atomic::Ordering::Acquire) {
            (0, 0)
        } else {
            self.0.size
        }
    }

    fn request_redraw(&self) {
        (self.1.wake)();
    }

    unsafe fn create(
        &self,
        entry: &ash::Entry,
        instance: &ash::Instance,
        gpu: vk::PhysicalDevice,
    ) -> Result<vk::SurfaceKHR, String> {
        if self.0.direct {
            // SAFETY: The loader enabled the requested KHR_display extension
            // and selected this GPU from the same live instance.
            return unsafe { vulkan::direct::create(entry, instance, gpu, self.size()) }
                .map(|(handle, _)| handle)
                .map_err(|e| e.to_string());
        }
        self.1
            .request(|reply| Request::Surface(instance.handle().as_raw() as usize, reply))
    }
}

pub struct Pending {
    receive: mpsc::Receiver<Request>,
    pub display: NativeDisplay,
    connected: bool,
    shared_gles: bool,
}

pub fn start(
    plan: LaunchPlan,
    prefer_vulkan: bool,
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<(Game, Pending), String> {
    let display = NativeDisplay::new(vec![]);
    let (send, receive) = mpsc::channel();
    let client = Arc::new(Client {
        send,
        wake: Box::new(wake),
    });
    let worker = client.clone();
    // Software sessions return to the actual library panel, including after
    // renderer fallback. A core's hardware request can temporarily replace it.
    let plan = if prefer_vulkan {
        plan
    } else {
        plan.prefer_rgb565()
    };
    let game = plan.with_native(&display).start(
        move |path| {
            let mut core = host::open_core(path)?;
            let share = client.clone();
            core.request_handheld_drivers(
                prefer_vulkan,
                move || {
                    let target = client
                        .request(Request::Vulkan)
                        .inspect_err(|e| eprintln!("Vulkan driver unavailable: {e}"))
                        .ok()?;
                    Some(Arc::new(Surface(target, client)))
                },
                move || share.request(Request::Gles),
            );
            Ok(core)
        },
        move || (worker.wake)(),
    )?;
    Ok((
        game,
        Pending {
            receive,
            display,
            connected: false,
            shared_gles: false,
        },
    ))
}

pub struct Screens {
    pub drawable: host::Drawable,
    device: Device,
    fullscreen: bool,
    // The configured startup order lives in renderer::open. Share only the
    // effective library driver with the launch callback, not a game's override.
    pub library_vulkan: Rc<Cell<bool>>,
    pub panel: Option<Renderer>,
    pub gles_output: fn(&mut display::Screen) -> Result<GlesOutput, String>,
    window: Option<Window>,
    rate: Option<u32>,
}

impl Screens {
    pub fn open(device: Device, fullscreen: bool, app: &mut Application<Game>) -> AppResult<Self> {
        let panel = renderer::open(device, fullscreen, app)?;
        eprintln!(
            "Retroflux library: {}",
            if matches!(panel, Renderer::Vulkan(_)) {
                "vulkan"
            } else {
                "gles"
            }
        );
        Ok(Self {
            device,
            fullscreen,
            library_vulkan: Rc::new(Cell::new(matches!(panel, Renderer::Vulkan(_)))),
            panel: Some(panel),
            gles_output: display::Screen::output,
            drawable: host::Drawable::default(),
            window: None,
            rate: None,
        })
    }

    pub fn window_id(&self) -> Option<u32> {
        match &self.panel {
            Some(Renderer::Vulkan(p)) => p.window_id(),
            Some(Renderer::Gles(p)) => p.window_id(),
            None => self.window.as_ref().map(Window::id),
        }
    }

    pub fn refresh(&self) -> Option<u32> {
        match &self.panel {
            Some(Renderer::Vulkan(p)) => p.refresh_millihertz(),
            Some(Renderer::Gles(p)) => p.refresh_millihertz(),
            None => self
                .window
                .as_ref()
                .and_then(display::window_refresh)
                .or(self.rate),
        }
    }

    fn gles(&mut self) -> AppResult<Option<GlesOutput>> {
        // A panel without an EGL share group still accepts readback uploads.
        let output = if let Some(Renderer::Gles(panel)) = &mut self.panel {
            (self.gles_output)(panel)
        } else {
            let mut panel = display::Screen::new(self.device, self.fullscreen)?;
            let output = (self.gles_output)(&mut panel);
            self.window = None;
            self.panel = Some(Renderer::Gles(Box::new(panel)));
            output
        };
        Ok(output
            .inspect_err(|e| eprintln!("GLES sharing unavailable: {e}; trying readback"))
            .ok())
    }

    fn vulkan(&mut self) -> AppResult<Target> {
        // Retire the library swapchain before lending the SDL window. With
        // a GLES library, probe WSI without running any core callback twice.
        let (window, rate) = match self.panel.take() {
            Some(Renderer::Vulkan(panel)) => {
                let rate = panel.refresh_millihertz();
                (panel.into_window(), rate)
            }
            other => {
                // Probe while EGL is still usable. No ICD, unsupported WSI or
                // missing extensions must not cost us the working GLES window.
                self.panel = other;
                vulkan::probe_window(self.device, self.fullscreen)?
            }
        };
        let extensions = match &window {
            Some(window) => window
                .vulkan_instance_extensions()?
                .into_iter()
                .map(CString::new)
                .collect::<Result<_, _>>()?,
            None => vec![khr::surface::NAME.into(), khr::display::NAME.into()],
        };
        self.panel = None;
        self.window = window;
        self.rate = rate;
        Ok(Target {
            extensions,
            direct: self.window.is_none(),
            size: self.device.size(),
            suspended: self.drawable.suspended.clone(),
        })
    }

    /// Restore after teardown or when all hardware requests were refused.
    pub fn restore(&mut self, app: &mut Application<Game>) -> AppResult<()> {
        self.window = None;
        if let Some(panel) = &mut self.panel
            && matches!(panel, Renderer::Vulkan(_)) == self.library_vulkan.get()
        {
            match panel {
                Renderer::Gles(p) => p.clear_frame(),
                Renderer::Vulkan(p) => p.clear_frame(),
            }
        } else {
            self.panel = None;
            let preferred = if self.library_vulkan.get() {
                "vulkan"
            } else {
                "gles"
            };
            let panel =
                renderer::open_preferred(self.device, self.fullscreen, app, Some(preferred))?;
            self.library_vulkan
                .set(matches!(panel, Renderer::Vulkan(_)));
            self.panel = Some(panel);
        }
        Ok(())
    }

    pub fn service(
        &mut self,
        pending: &mut Pending,
        app: &mut Application<Game>,
    ) -> AppResult<bool> {
        let size = self.device.size();
        self.requests(pending, |display| app.prepare_native_launch(display, size));
        if pending.connected {
            return Ok(true);
        }
        let Some(native) = pending.display.active() else {
            return Ok(false);
        };
        if native {
            eprintln!("Retroflux session: native Vulkan");
        } else if pending.display.uses_hardware() {
            if pending.shared_gles {
                eprintln!("Retroflux session: shared GLES");
            } else {
                eprintln!("Retroflux session: offscreen GLES");
            }
        } else {
            self.restore(app)?;
            eprintln!("Retroflux session: software");
        }
        pending.connected = true;
        Ok(true)
    }

    pub fn requests(&mut self, pending: &mut Pending, mut prepare: impl FnMut(&mut NativeDisplay)) {
        // Even after startup, a lost Vulkan surface may require the SDL
        // thread to create a replacement on the same instance.
        while let Ok(request) = pending.receive.try_recv() {
            match request {
                Request::Gles(reply) => {
                    let output = self.gles().map_err(|e| e.to_string());
                    pending.shared_gles = matches!(output, Ok(Some(_)));
                    let _ = reply.send(output);
                }
                Request::Vulkan(reply) => {
                    prepare(&mut pending.display);
                    let _ = reply.send(self.vulkan().map_err(|e| e.to_string()));
                }
                Request::Surface(instance, reply) => {
                    let result = self
                        .window
                        .as_ref()
                        .ok_or_else(|| "no SDL window".to_string())
                        .and_then(|window| window.vulkan_create_surface(instance))
                        .map(vk::SurfaceKHR::from_raw);
                    let _ = reply.send(result);
                }
            }
        }
    }

    pub fn draw(
        &mut self,
        pending: Option<&mut Pending>,
        app: &mut Application<Game>,
        before: impl FnOnce(),
    ) -> AppResult<Draw> {
        let size = self.device.size();
        match &mut self.panel {
            Some(Renderer::Gles(panel)) => app.draw(panel.as_mut(), size, before),
            Some(Renderer::Vulkan(panel)) => {
                let mut draw = app.draw(panel.as_mut(), size, before)?;
                draw.retry |= panel.take_retry();
                Ok(draw)
            }
            None => {
                let display = &mut pending.ok_or("missing native display")?.display;
                let draw = app.draw(display, size, before)?;
                if let Some(game) = app.game() {
                    game.redraw_native();
                }
                Ok(draw)
            }
        }
    }
}

#[test]
#[ignore = "requires SDL GLES and Vulkan; run handheld:vulkan"]
fn restore_prefers_the_actual_library_even_when_vulkan_is_available() {
    let dir = tempfile::tempdir().unwrap();
    let device = Device::Brick;
    let storage = Storage::local(crate::Profile::Brick, dir.path()).unwrap();
    let mut app = storage.application([]).unwrap();
    let mut screens = Screens::open(device, false, &mut app).unwrap();
    assert!(screens.library_vulkan.get());
    // Simulate a previous GLES fallback followed by a Vulkan game.
    screens.library_vulkan.set(false);
    screens.restore(&mut app).unwrap();
    assert!(matches!(screens.panel, Some(Renderer::Gles(_))));
    assert!(!screens.library_vulkan.get());
}

#[test]
#[ignore = "requires SDL GLES with no Vulkan ICD; run handheld:vulkan"]
fn fallback_updates_launch_preference_and_refused_probe_preserves_window() {
    let dir = tempfile::tempdir().unwrap();
    let device = Device::Brick;
    let storage = Storage::local(crate::Profile::Brick, dir.path()).unwrap();
    let mut app = storage.application([]).unwrap();
    let mut screens = Screens::open(device, false, &mut app).unwrap();
    let launch = screens.library_vulkan.clone();
    assert!(!launch.get());
    // Simulate a Vulkan game giving the display back after the ICD disappeared.
    screens.panel = None;
    screens.library_vulkan.set(true);
    screens.restore(&mut app).unwrap();
    let next_prefers_vulkan = launch.get();
    let id = screens.window_id().unwrap();
    assert!(screens.vulkan().is_err());
    screens.restore(&mut app).unwrap();
    assert_eq!(
        screens.window_id(),
        Some(id),
        "unnecessary window replacement"
    );
    assert!(
        !next_prefers_vulkan,
        "next launch must prefer the restored GLES driver"
    );
    screens.gles().unwrap();
}
