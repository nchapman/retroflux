//! Linux libretro Vulkan backend. The context and interface outlive the core's
//! reset/destroy pair. Rendering is offscreen, with optional external GPU output.

use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

use ash::Entry;

mod abi;
#[cfg(all(test, feature = "gpu"))]
mod bench;
mod context;
mod frame;
#[cfg(feature = "gpu")]
mod gpu;
mod readback;
#[cfg(test)]
mod tests;

use abi::Interface;
pub(super) use abi::Negotiation;
use context::Context;
use frame::Shared;
use readback::Readback;

// Keep the loader mapped alongside native cores, including between sessions.
static ENTRY: LazyLock<Result<Entry, String>> = LazyLock::new(|| {
    // SAFETY: ash loads the system Vulkan loader (libvulkan.so.1) on Linux.
    unsafe { Entry::load() }.map_err(|e| format!("loading Vulkan: {e}"))
});

pub(super) struct Vulkan {
    entry: &'static Entry,
    // Imported device children must drop before the session's device.
    #[cfg(feature = "gpu")]
    output: RefCell<gpu::State>,
    active: Option<Rc<Session>>,
}

struct Session {
    // Drop the frontend's device children first. Keep both addresses exposed
    // to C stable and live through negotiated device/instance cleanup.
    readback: RefCell<Readback>,
    context: Context,
    interface: Interface,
    shared: Arc<Shared>,
}

impl Vulkan {
    pub(super) fn new() -> Result<Self, String> {
        Ok(Self {
            entry: ENTRY.as_ref().map_err(Clone::clone)?,
            #[cfg(feature = "gpu")]
            output: RefCell::default(),
            active: None,
        })
    }

    pub(super) fn prepare(&mut self, hooks: Negotiation) -> Result<(), String> {
        if self.active.is_some() {
            return Err("Vulkan context already prepared".into());
        }
        let context = Context::new(self.entry, hooks)?;
        let readback = Readback::new(&context)?;
        let shared = Arc::new(Shared::default());
        let interface = Interface::new(
            &context,
            self.entry.static_fn().get_instance_proc_addr,
            &shared,
        );
        self.active = Some(Rc::new(Session {
            readback: RefCell::new(readback),
            context,
            interface,
            shared,
        }));
        Ok(())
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
        #[cfg(feature = "gpu")]
        self.output.borrow().check_read()?;
        let active = self.active.as_ref().ok_or("Vulkan frame before reset")?;
        check_dimensions(width, height)?;
        active.shared.refresh(false, |frame| {
            active.readback.borrow_mut().read(
                &active.context,
                &active.shared,
                frame,
                width,
                height,
                pixels,
            )
        })
    }

    #[cfg(feature = "gpu")]
    pub(super) fn drain(&self) -> Result<(), &'static str> {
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
            #[cfg(feature = "gpu")]
            self.output.borrow().retire_next(&active.shared)?;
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
