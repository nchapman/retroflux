//! The library owns the preferred driver. During load the worker can ask the
//! SDL thread for a share group or a dedicated Vulkan window, never both at
//! once. Drop Pending before joining; drop Screens only after the join.
use std::ffi::CString;
use std::sync::{Arc, mpsc};

use ash::{khr, vk, vk::Handle};
use retroflux_frontend::emulators::SelectedCore;
use retroflux_frontend::playback::{Game, NativeDisplay, Resources};
use retroflux_frontend::{AppResult, Application, Draw, Launch, Presentation};
use retroflux_libretro::{GlesOutput, HandheldSurface};
use sdl2::video::Window;

use crate::renderer::{self, Panel, Renderer};
use crate::{Device, Storage, display, host, vulkan};

type Reply<T> = mpsc::Sender<Result<T, String>>;

enum Request {
    Gles(Reply<GlesOutput>),
    Vulkan(Reply<Target>),
    Surface(usize, Reply<vk::SurfaceKHR>),
}

struct Target {
    extensions: Vec<CString>,
    direct: bool,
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
        self.0.size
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
}

pub fn start(
    storage: &Storage,
    launch: Launch,
    core: SelectedCore,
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
    let game = Game::start_libretro(
        launch,
        Resources::from(&storage.saves).with_native(&display),
        move || {
            let mut core = host::open_core(core)?;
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
        },
    ))
}

pub struct Screens {
    device: Device,
    fullscreen: bool,
    pub preferred_vulkan: bool,
    pub panel: Option<Renderer>,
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
            preferred_vulkan: matches!(panel, Renderer::Vulkan(_)),
            panel: Some(panel),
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

    fn gles(&mut self) -> AppResult<GlesOutput> {
        if let Some(Renderer::Gles(panel)) = &self.panel {
            return Ok(panel.output()?);
        }
        self.panel = None;
        self.window = None;
        let panel = display::Screen::new(self.device, self.fullscreen)?;
        let output = panel.output()?;
        self.panel = Some(Renderer::Gles(Box::new(panel)));
        Ok(output)
    }

    fn vulkan(&mut self) -> AppResult<Target> {
        // Retire the library swapchain before lending the SDL window. With
        // a GLES library, probe WSI without running any core callback twice.
        (self.window, self.rate) = match self.panel.take() {
            Some(Renderer::Vulkan(panel)) => {
                let rate = panel.refresh_millihertz();
                (panel.into_window(), rate)
            }
            other => {
                drop(other);
                vulkan::probe_window(self.device, self.fullscreen)?
            }
        };
        let extensions = match &self.window {
            Some(window) => window
                .vulkan_instance_extensions()?
                .into_iter()
                .map(CString::new)
                .collect::<Result<_, _>>()?,
            None => vec![khr::surface::NAME.into(), khr::display::NAME.into()],
        };
        Ok(Target {
            extensions,
            direct: self.window.is_none(),
            size: self.device.size(),
        })
    }

    /// Restore after teardown or when all hardware requests were refused.
    pub fn restore(&mut self, app: &mut Application<Game>) -> AppResult<()> {
        self.window = None;
        if let Some(panel) = &mut self.panel
            && matches!(panel, Renderer::Vulkan(_)) == self.preferred_vulkan
        {
            match panel {
                Renderer::Gles(p) => p.clear_frame(),
                Renderer::Vulkan(p) => p.clear_frame(),
            }
        } else {
            self.panel = None;
            self.panel = Some(renderer::open(self.device, self.fullscreen, app)?);
        }
        Ok(())
    }

    pub fn service(
        &mut self,
        pending: &mut Pending,
        app: &mut Application<Game>,
    ) -> AppResult<bool> {
        if pending.connected {
            return Ok(true);
        }
        while let Ok(request) = pending.receive.try_recv() {
            match request {
                Request::Gles(reply) => {
                    let _ = reply.send(self.gles().map_err(|e| e.to_string()));
                }
                Request::Vulkan(reply) => {
                    app.prepare_native_launch(&mut pending.display, self.device.size());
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
        let Some(native) = pending.display.active() else {
            return Ok(false);
        };
        if native {
            eprintln!("Retroflux session: native Vulkan");
        } else if pending.display.uses_hardware() {
            eprintln!("Retroflux session: shared GLES");
        } else {
            self.restore(app)?;
            eprintln!("Retroflux session: software");
        }
        pending.connected = true;
        Ok(true)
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
