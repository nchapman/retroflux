//! libretro_vulkan.h v5. Like RetroArch 69a4f0e (vulkan.c:3358-3434,
//! 5153-5235), the frontend submits the final picture. Intermediate work
//! uses the same queue under the frontend lock (libretro_vulkan.h:470-480).
use std::any::Any;
use std::ptr;

use retroflux_core::graphics::{
    Api, Driver, Generation, GraphicsError, RendererWork, Video, VkRequirements,
};
use retroflux_graphics::vulkan::{
    FORMAT, OutputImage, VkContext,
    ash::{self, vk},
};

use super::{
    Callbacks, Device,
    sys::{
        self,
        vulkan::{Image, Interface},
    },
};

struct Vulkan {
    api: Interface,
    driver: Driver<VkContext>,
    // set_image can retain this pointer across NULL duplicates. Each slot's
    // descriptor and backing image live until that slot is retired and reused.
    images: [Option<Box<Image<'static>>>; 32],
    slot: u32,
    repeated: u32,
}

fn interface(cb: &Callbacks) -> Result<Interface, GraphicsError> {
    let env = cb.environment.ok_or("missing environment callback")?;
    let mut raw = ptr::null::<Interface>();
    // SAFETY: output slot for a borrowed interface, queried only at reset.
    if !unsafe {
        env(
            sys::RETRO_ENVIRONMENT_GET_HW_RENDER_INTERFACE,
            ptr::from_mut(&mut raw).cast(),
        )
    } || raw.is_null()
    {
        return Err("missing Vulkan interface".into());
    }
    // SAFETY: all interface types share the two-u32 header. Check it before
    // accessing any v5-specific fields, including pointer-sized fields.
    let [kind, version] = unsafe { raw.cast::<[u32; 2]>().read() };
    if (kind, version) != (0, 5) {
        return Err(format!("expected Vulkan v5, got interface {kind} v{version}").into());
    }
    // A Rust fn pointer cannot be null. Inspect C fields as raw pointers
    // before reading the fully populated sys type, never form a partial &Interface.
    macro_rules! require {
        ($($name:ident),*) => { $(
            // SAFETY: v5 has these pointer fields at the sys offsets; function
            // and data pointers have matching layout on the supported target.
            if unsafe { (&raw const (*raw).$name).cast::<*const ()>().read() }.is_null() {
                return Err(concat!("invalid Vulkan interface: missing ", stringify!($name)).into());
            }
        )* };
    }
    require!(
        instance,
        gpu,
        device,
        device_proc,
        instance_proc,
        queue,
        set_image,
        get_sync_index,
        get_sync_index_mask,
        set_command_buffers,
        wait_sync_index,
        lock_queue,
        unlock_queue,
        set_signal_semaphore
    );
    // SAFETY: complete live v5 interface, valid through controlled destroy.
    Ok(unsafe { raw.read() })
}

pub(super) fn create(
    video: Video,
    requirements: VkRequirements,
    cb: &Callbacks,
) -> Result<Box<dyn Device>, GraphicsError> {
    let api = interface(cb)?;
    // SAFETY: reset supplies a live matching instance, device and Vulkan
    // dispatch functions. ash borrows the driver, it does not destroy it.
    let context = unsafe {
        // ash uses aborting stubs for unresolved commands. Reject a broken
        // resolver before querying capabilities or creating renderer state.
        for name in [
            c"vkGetPhysicalDeviceQueueFamilyProperties",
            c"vkGetPhysicalDeviceFormatProperties",
        ] {
            if (api.instance_proc)(api.instance, name.as_ptr()).is_none() {
                return Err(format!("missing Vulkan command {name:?}").into());
            }
        }
        for name in [c"vkQueueWaitIdle", c"vkQueueSubmit"] {
            if (api.device_proc)(api.device, name.as_ptr()).is_none() {
                return Err(format!("missing Vulkan command {name:?}").into());
            }
        }
        let instance = ash::Instance::load_with(
            |name| {
                (api.instance_proc)(api.instance, name.as_ptr())
                    .map_or(ptr::null(), |p| p as *const _)
            },
            api.instance,
        );
        let format = instance.get_physical_device_format_properties(api.gpu, FORMAT);
        if !format.optimal_tiling_features.contains(
            vk::FormatFeatureFlags::COLOR_ATTACHMENT
                | vk::FormatFeatureFlags::SAMPLED_IMAGE
                | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR,
        ) {
            return Err("Vulkan RGBA8 requires renderable, linearly sampleable images".into());
        }
        let device = ash::Device::load_with(
            |name| {
                (api.device_proc)(api.device, name.as_ptr()).map_or(ptr::null(), |p| p as *const _)
            },
            api.device,
        );
        VkContext::new(
            instance,
            api.gpu,
            device,
            api.family,
            requirements,
            move |device, submits, fence| {
                (api.lock_queue)(api.handle);
                let result = device.queue_submit(api.queue, submits, fence);
                (api.unlock_queue)(api.handle);
                result
            },
        )?
    };
    Ok(Box::new(Vulkan {
        api,
        driver: Driver::create(video, context, Api::Vulkan(requirements))?,
        images: [const { None }; 32],
        slot: 0,
        repeated: 0,
    }))
}

fn acquire(api: &Interface) -> Result<u32, GraphicsError> {
    // SAFETY: the live v5 interface owns its handle. The mask may change
    // between frames and need not be contiguous.
    unsafe {
        let mask = (api.get_sync_index_mask)(api.handle);
        let slot = (api.get_sync_index)(api.handle);
        if slot >= 32 || mask & (1 << slot) == 0 {
            return Err(format!("Vulkan sync index {slot} outside mask {mask:#x}").into());
        }
        (api.wait_sync_index)(api.handle);
        Ok(slot)
    }
}

fn handoff(api: &Interface, descriptor: &mut Option<Box<Image<'static>>>, output: OutputImage) {
    let image = Image {
        view: output.view,
        layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        info: vk::ImageViewCreateInfo::default()
            .image(output.image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(output.format)
            .subresource_range(
                vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .level_count(1)
                    .layer_count(1),
            ),
    };
    let image = match descriptor {
        Some(existing) => {
            **existing = image;
            existing
        }
        None => descriptor.insert(Box::new(image)),
    };
    // SAFETY: the descriptor is generation-owned; the frontend copies the
    // command handle synchronously. VkContext records the sampling barrier.
    unsafe {
        (api.set_image)(
            api.handle,
            &**image,
            0,
            ptr::null(),
            vk::QUEUE_FAMILY_IGNORED,
        );
        (api.set_command_buffers)(api.handle, 1, &output.command);
    }
}

// RetroArch 69a4f0e gfx/video_driver.c:2836 and gfx/drivers/vulkan.c:4849
// can resample the cached image on another index without a core repeat.
// The v5 color-output ordering guarantee protects same-size writes, not
// destruction of an old view. A window resize alone doesn't change this extent.
fn needs_idle(repeated: u32, slot: u32, previous: Option<(u32, u32)>, extent: (u32, u32)) -> bool {
    repeated & (1 << slot) != 0 || previous.is_some_and(|size| size != extent)
}

impl Vulkan {
    fn idle(&self) -> Result<(), vk::Result> {
        // SAFETY: only the frontend's graphics queue consumes these outputs.
        // Serialize queue access even on the owner thread, including teardown.
        unsafe {
            (self.api.lock_queue)(self.api.handle);
            let result = self
                .driver
                .context()
                .device()
                .queue_wait_idle(self.api.queue);
            (self.api.unlock_queue)(self.api.handle);
            result
        }
    }
}

impl Device for Vulkan {
    fn generation(&self) -> Generation {
        self.driver.generation()
    }

    fn work(&mut self, work: &mut RendererWork<'_>) -> Result<(), GraphicsError> {
        self.driver.work(work)
    }

    fn render(
        &mut self,
        picture: &dyn Any,
        extent: (u32, u32),
        invalidated: bool,
    ) -> Result<(), GraphicsError> {
        self.slot = acquire(&self.api)?;
        let previous = self.driver.context().slot_extent(self.slot);
        if needs_idle(self.repeated, self.slot, previous, extent) {
            self.idle()?;
            self.repeated = 0;
        }
        // SAFETY: the index is retired, cached reads precede color output
        // on the shared queue, and on replacement even those reads are idle.
        unsafe { self.driver.context_mut().begin(self.slot, extent)? };
        self.driver.render(picture, extent, invalidated)
    }

    fn repeated(&mut self) {
        self.repeated |= 1 << self.slot;
    }

    fn finish(&mut self) -> Result<(), GraphicsError> {
        let output = self.driver.context_mut().end()?;
        handoff(&self.api, &mut self.images[self.slot as usize], output);
        Ok(())
    }

    fn discard(&mut self) {
        self.driver.context_mut().discard();
    }

    fn destroy(mut self: Box<Self>) -> Result<(), GraphicsError> {
        // Other wait failures do not prove retirement. Report the error
        // and abandon handles rather than free potentially in-flight objects.
        let idle = self.idle();
        if matches!(idle, Ok(()) | Err(vk::Result::ERROR_DEVICE_LOST)) {
            // SAFETY: the interface is still live on controlled destroy. A
            // lost device also permits object destruction, unlike revocation.
            unsafe { self.driver.context_mut().release() };
            self.driver.destroy();
        }
        Ok(idle?)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::ffi::{c_char, c_void};
    use vk::Handle;

    use super::*;

    thread_local! {
        static SLOT: Cell<u32> = const { Cell::new(31) };
        static WAITS: Cell<u32> = const { Cell::new(0) };
        static IMAGE: Cell<*const Image<'static>> = const { Cell::new(ptr::null()) };
        static COMMAND: Cell<u64> = const { Cell::new(0) };
        static RAW: Cell<*const Interface> = const { Cell::new(ptr::null()) };
    }
    extern "C" fn index(_: *mut c_void) -> u32 {
        SLOT.get()
    }
    extern "C" fn mask(_: *mut c_void) -> u32 {
        1 << 31 | 1 << 2
    }
    extern "C" fn wait(_: *mut c_void) {
        WAITS.set(WAITS.get() + 1);
    }
    extern "system" fn instance_proc(_: vk::Instance, _: *const c_char) -> vk::PFN_vkVoidFunction {
        None
    }
    extern "system" fn device_proc(_: vk::Device, _: *const c_char) -> vk::PFN_vkVoidFunction {
        None
    }
    extern "C" fn image(
        _: *mut c_void,
        data: *const Image<'_>,
        count: u32,
        waits: *const vk::Semaphore,
        family: u32,
    ) {
        if count == 0 && waits.is_null() && family == vk::QUEUE_FAMILY_IGNORED {
            IMAGE.set(data.cast());
        }
    }
    unsafe extern "C" fn commands(_: *mut c_void, count: u32, data: *const vk::CommandBuffer) {
        if !IMAGE.get().is_null() && count == 1 {
            // SAFETY: handoff supplies one initialized command handle.
            COMMAND.set(unsafe { data.read() }.as_raw());
        }
    }
    extern "C" fn signal(_: *mut c_void, _: vk::Semaphore) {}
    unsafe extern "C" fn environment(_: u32, data: *mut c_void) -> bool {
        // SAFETY: interface() supplies a writable output pointer.
        unsafe { data.cast::<*const Interface>().write(RAW.get()) };
        true
    }

    #[test]
    fn replacement_retires_cached_reads_even_without_a_core_duplicate() {
        let size = (320, 240);
        assert!(!needs_idle(0, 31, None, size));
        assert!(!needs_idle(0, 31, Some(size), size));
        assert!(needs_idle(1 << 31, 31, Some(size), size));
        assert!(needs_idle(0, 31, Some(size), (640, 480)));
    }

    #[test]
    fn validate_v5_wait_sparse_slots_and_retain_the_handoff() {
        let mut cb = Callbacks::default();
        cb.environment = Some(environment);
        let mut api = Interface {
            kind: 0,
            version: 4,
            handle: ptr::null_mut(),
            instance: vk::Instance::from_raw(1),
            gpu: vk::PhysicalDevice::from_raw(2),
            device: vk::Device::from_raw(3),
            device_proc,
            instance_proc,
            queue: vk::Queue::null(),
            family: 0,
            set_image: image,
            get_sync_index: index,
            get_sync_index_mask: mask,
            set_command_buffers: commands,
            wait_sync_index: wait,
            lock_queue: wait,
            unlock_queue: wait,
            set_signal_semaphore: signal,
        };
        RAW.set(&api);
        assert!(interface(&cb).is_err());
        api.version = 5;
        RAW.set(&api);
        assert!(interface(&cb).is_err()); // missing queue
        api.queue = vk::Queue::from_raw(4);
        RAW.set(&api);
        let api = interface(&cb).unwrap();
        assert!(
            create(Video::SOFTWARE, VkRequirements::GRAPHICS, &cb)
                .err()
                .unwrap()
                .to_string()
                .contains("vkGetPhysicalDeviceQueueFamilyProperties")
        );
        assert_eq!(acquire(&api).unwrap(), 31);
        SLOT.set(1);
        assert!(acquire(&api).is_err());
        SLOT.set(32);
        assert!(acquire(&api).is_err());
        SLOT.set(2);
        assert_eq!(acquire(&api).unwrap(), 2);
        assert_eq!(WAITS.get(), 2);
        let mut descriptor = None;
        let output = OutputImage {
            image: vk::Image::from_raw(5),
            view: vk::ImageView::from_raw(6),
            command: vk::CommandBuffer::from_raw(7),
            format: FORMAT,
        };
        handoff(&api, &mut descriptor, output);
        assert_eq!(COMMAND.get(), 7);
        assert_eq!(IMAGE.get(), ptr::from_ref(descriptor.as_deref().unwrap()));
        // SAFETY: descriptor owns the image after both callbacks return.
        let image = unsafe { &*IMAGE.get() };
        assert_eq!(image.view, output.view);
        assert_eq!(image.info.image, output.image);
        assert_eq!(image.layout, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        assert_eq!(image.info.format, FORMAT);
        assert_eq!(image.info.subresource_range.layer_count, 1);
        assert_eq!(image.info.subresource_range.level_count, 1);
    }
}
