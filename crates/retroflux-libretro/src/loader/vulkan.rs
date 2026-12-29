//! Vulkan devices for libretro cores and offscreen SDK hosts on Linux and
//! macOS. The context and interface outlive the core's
//! reset/destroy pair. Offscreen transfer and direct WSI share core synchronization.

use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

use ash::Entry;

mod abi;
#[cfg(all(test, target_os = "linux", feature = "gpu"))]
mod bench;
mod context;
mod frame;
#[cfg(all(target_os = "linux", feature = "gpu"))]
mod gpu;
#[cfg(all(target_os = "macos", feature = "gpu"))]
#[path = "vulkan/metal.rs"]
mod gpu;
#[cfg(all(target_os = "linux", feature = "gpu"))]
mod native;
#[cfg(feature = "vulkan")]
pub(super) mod offscreen;
mod readback;
#[cfg(test)]
pub(super) mod tests;

use abi::Interface;
pub(super) use abi::Negotiation;
use context::Context;
use frame::Shared;
use readback::Readback;

#[cfg(target_os = "macos")]
fn bundled_moltenvk(executable: &std::path::Path) -> Option<std::path::PathBuf> {
    let macos = executable.parent()?;
    let contents = macos.parent()?;
    (macos.ends_with("Contents/MacOS") && contents.parent()?.extension()? == "app")
        .then(|| contents.join("Frameworks/libMoltenVK.dylib"))
}

// Keep the loader mapped alongside native cores, including between sessions.
static ENTRY: LazyLock<Result<Entry, String>> = LazyLock::new(|| {
    #[cfg(target_os = "macos")]
    {
        let executable = std::env::current_exe()
            .and_then(|path| path.canonicalize())
            .map_err(|e| format!("locating Vulkan host: {e}"))?;
        if let Some(path) = bundled_moltenvk(&executable)
            && path
                .try_exists()
                .map_err(|e| format!("checking {}: {e}", path.display()))?
        {
            // SAFETY: The host distributes this Vulkan ABI library alongside its
            // executable. Do not hide a broken bundle behind an installed driver.
            return unsafe { Entry::load_from(&path) }
                .map_err(|e| format!("loading bundled Vulkan {}: {e}", path.display()));
        }
    }
    // SAFETY: Load the platform Vulkan ABI and retain it for the process.
    let entry = unsafe { Entry::load() };
    #[cfg(target_os = "macos")]
    let entry = entry.or_else(|loader_error| {
        // MoltenVK also exports the loader ABI directly. Homebrew's prefix on
        // Apple Silicon is not in the default dynamic library search path.
        #[cfg(target_arch = "aarch64")]
        const BREW: &str = "/opt/homebrew/opt/molten-vk/lib/libMoltenVK.dylib";
        #[cfg(not(target_arch = "aarch64"))]
        const BREW: &str = "/usr/local/opt/molten-vk/lib/libMoltenVK.dylib";
        for name in ["libvulkan.1.dylib", "libMoltenVK.dylib", BREW] {
            // SAFETY: Use the same Vulkan ABI and lifetime as the default loader.
            if let Ok(entry) = unsafe { Entry::load_from(name) } {
                return Ok(entry);
            }
        }
        Err(loader_error)
    });
    entry.map_err(|e| format!("loading Vulkan: {e}"))
});

pub(super) struct Vulkan {
    reject_software: bool,
    entry: &'static Entry,
    // Imported device children must drop before the session's device.
    #[cfg(feature = "gpu")]
    output: RefCell<gpu::State>,
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    window: Option<super::NativeWindow>,
    active: Option<Rc<Session>>,
}

struct Session {
    // Drop the frontend's device children first. Keep both addresses exposed
    // to C stable and live through negotiated device/instance cleanup.
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    native: Option<RefCell<native::Presenter>>,
    readback: RefCell<Readback>,
    context: Context,
    interface: Interface,
    shared: Arc<Shared>,
}

impl Vulkan {
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) fn preflight(window: &super::NativeWindow) -> Result<(), String> {
        Context::preflight(ENTRY.as_ref().map_err(Clone::clone)?, window)
    }

    pub(super) fn for_request(reject_software: bool) -> Result<Self, String> {
        let mut backend = Self::new()?;
        if reject_software {
            Context::probe_accelerated(backend.entry)?;
            backend.reject_software = true;
        }
        Ok(backend)
    }

    pub(super) fn new() -> Result<Self, String> {
        Ok(Self {
            reject_software: false,
            entry: ENTRY.as_ref().map_err(Clone::clone)?,
            #[cfg(feature = "gpu")]
            output: RefCell::default(),
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            window: None,
            active: None,
        })
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) fn presents_natively(&self) -> bool {
        self.window.is_some()
    }

    pub(super) fn prepare(&mut self, hooks: Negotiation) -> Result<(), String> {
        if self.active.is_some() {
            return Err("Vulkan context already prepared".into());
        }
        let result = self.create_session(hooks);
        // Before context_reset the frontend may retry its own initialization,
        // never a core's possibly stateful instance/device callbacks.
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        if let Err(error) = &result
            && self
                .window
                .as_ref()
                .is_some_and(|window| window.handheld_surface().is_none())
            && hooks.base.version == 0
        {
            retroflux_core::log!("Wayland Vulkan unavailable: {error}; using offscreen Vulkan");
            self.window = None;
            return self.create_session(hooks);
        }
        result
    }

    fn create_session(&mut self, hooks: Negotiation) -> Result<(), String> {
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        let context = match &self.window {
            Some(window) => Context::new_native(self.entry, hooks, self.reject_software, window)?,
            None => Context::new(self.entry, hooks, self.reject_software)?,
        };
        #[cfg(not(all(target_os = "linux", feature = "gpu")))]
        let context = Context::new(self.entry, hooks, self.reject_software)?;
        let readback = Readback::new(&context)?;
        let shared = Arc::new(Shared::default());
        let interface = frame::interface(
            &context,
            self.entry.static_fn().get_instance_proc_addr,
            &shared,
        );
        self.active = Some(Rc::new(Session {
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            native: self
                .window
                .clone()
                .map(|window| {
                    native::Presenter::new(self.entry, &context, window, shared.clone())
                        .map(RefCell::new)
                })
                .transpose()?,
            readback: RefCell::new(readback),
            context,
            interface,
            shared,
        }));
        Ok(())
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) fn set_native(&mut self, window: super::NativeWindow) {
        self.window = Some(window);
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) fn present_native(&self, width: u32, height: u32, flip: bool) -> Result<(), String> {
        let active = self.active.as_ref().ok_or("Vulkan frame before reset")?;
        let mut presenter = active
            .native
            .as_ref()
            .ok_or("no native Vulkan window")?
            .borrow_mut();
        active
            .shared
            .refresh(false, |frame| {
                presenter.present(&active.context, frame, (width, height), flip)
            })
            .map_err(String::from)
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) fn invalidate_native(&self) {
        if let Some(target) = self.active.as_ref().and_then(|s| s.native.as_ref()) {
            target.borrow_mut().invalidate_frame();
        }
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) fn redraw_native(&self) -> Result<(), String> {
        let active = self.active.as_ref().ok_or("Vulkan redraw before reset")?;
        active
            .native
            .as_ref()
            .ok_or("no native Vulkan window")?
            .borrow_mut()
            .redraw(&active.context)
            .map_err(String::from)
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) fn capture_native(&self) -> Result<Option<super::native::Capture>, String> {
        let Some(active) = &self.active else {
            return Ok(None);
        };
        active
            .native
            .as_ref()
            .ok_or("no native Vulkan window")?
            .borrow()
            .capture(&active.context, &mut active.readback.borrow_mut())
            .map_err(String::from)
    }

    pub(super) unsafe fn interface(&self, data: *mut c_void) -> bool {
        let Some(active) = &self.active else {
            return false;
        };
        if data.is_null() {
            return false;
        }
        // SAFETY: GET_HW_RENDER_INTERFACE supplies a writable pointer slot.
        unsafe { data.cast::<*const Interface>().write(&active.interface) };
        true
    }

    #[cfg(feature = "gpu")]
    pub(super) fn connect(&mut self, output: retroflux_gpu::Output) -> Result<(), String> {
        self.output.get_mut().connect(output)
    }

    #[cfg(feature = "gpu")]
    pub(super) fn render(
        &self,
        width: u32,
        height: u32,
        flip_y: bool,
    ) -> Result<Option<retroflux_gpu::Frame>, String> {
        self.output
            .borrow_mut()
            .render(self.active.as_deref(), width, height, flip_y)
    }

    pub(super) fn read(
        &self,
        width: u32,
        height: u32,
        pixels: &mut Vec<u8>,
    ) -> Result<(), &'static str> {
        self.finish(width, height, Some(pixels))
    }

    pub(super) fn finish(
        &self,
        width: u32,
        height: u32,
        pixels: Option<&mut Vec<u8>>,
    ) -> Result<(), &'static str> {
        #[cfg(feature = "gpu")]
        self.output.borrow().check_read()?;
        let active = self.active.as_ref().ok_or("Vulkan frame before reset")?;
        check_dimensions(width, height)?;
        active.shared.refresh(false, |frame| {
            let mut readback = active.readback.borrow_mut();
            let Some(pixels) = pixels else {
                return readback.finish_without_pixels(&active.context, &active.shared, frame);
            };
            readback.read(
                &active.context,
                &active.shared,
                frame,
                width,
                height,
                pixels,
            )
        })
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) fn drain(&self) -> Result<(), &'static str> {
        if let Some(target) = self.active.as_ref().and_then(|s| s.native.as_ref()) {
            target.borrow().drain()?;
        }
        self.output.borrow().drain()
    }

    pub(super) fn repeat(&self) -> Result<(), &'static str> {
        #[cfg(feature = "gpu")]
        self.output.borrow().check()?;
        let active = self
            .active
            .as_ref()
            .ok_or("Vulkan duplicate before reset")?;
        active.shared.refresh(true, |frame| {
            active
                .readback
                .borrow()
                .submit(&active.context, &active.shared, frame)?;
            // Even a duplicate with no commands advances the sync index.
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            if let Some(target) = &active.native {
                target.borrow_mut().repeat(&active.context)?;
            } else {
                self.output.borrow().retire_next(&active.shared)?;
            }
            Ok(())
        })
    }
}

fn check_dimensions(width: u32, height: u32) -> Result<(), &'static str> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 64 * 1024 * 1024 {
        return Err("invalid Vulkan frame dimensions");
    }
    Ok(())
}
