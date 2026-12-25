use ash::{khr, vk, vk::Handle};
use retroflux_frontend::AppResult;
use sdl2::video::Window;
use wgpu::{TextureFormat, hal::api::Vulkan};

use crate::{Device, display};

pub(super) struct Surface {
    pub loader: khr::surface::Instance,
    pub handle: vk::SurfaceKHR,
    pub gpu: vk::PhysicalDevice,
    pub window: Option<Window>,
    refresh: Option<u32>,
    adapter: wgpu::Adapter,
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: The swapchain is gone. The window and instance are still alive.
        unsafe { self.loader.destroy_surface(self.handle, None) }
    }
}

impl Surface {
    pub fn new(
        adapter: &wgpu::Adapter,
        device: Device,
        fullscreen: bool,
        direct: bool,
    ) -> AppResult<Self> {
        // SAFETY: Borrow only; retain the adapter for the lifetime of the surface.
        let raw = unsafe { adapter.as_hal::<Vulkan>() }.ok_or("not Vulkan")?;
        let shared = raw.shared_instance();
        let instance = shared.raw_instance();
        let entry = shared.entry();
        let extensions = shared.extensions();
        if !extensions.contains(&khr::surface::NAME)
            || !raw
                .physical_device_capabilities()
                .supports_extension(khr::swapchain::NAME)
        {
            return Err("missing VK_KHR_surface or VK_KHR_swapchain".into());
        }
        let gpu = raw.raw_physical_device();
        let size = device.size();
        let (handle, window, refresh) = if direct {
            if !extensions.contains(&khr::display::NAME) {
                return Err("extension not available".into());
            }
            // SAFETY: Same live instance and GPU; KHR_display enabled above.
            let (surface, rate) = unsafe { super::direct::create(entry, instance, gpu, size)? };
            (surface, None, rate)
        } else {
            let sdl = sdl2::init()?;
            let video = sdl.video()?;
            let mut builder = video.window(device.title(), size.0, size.1);
            builder.vulkan().position_centered();
            if fullscreen {
                builder.fullscreen_desktop();
                sdl.mouse().show_cursor(false);
            }
            let window = builder.build()?;
            for required in window.vulkan_instance_extensions()? {
                if !extensions
                    .iter()
                    .any(|e| e.to_bytes() == required.as_bytes())
                {
                    return Err(format!("SDL needs {required}").into());
                }
            }
            if window.vulkan_drawable_size() != size {
                return Err(format!("expected {size:?} SDL drawable").into());
            }
            let handle = window.vulkan_create_surface(instance.handle().as_raw() as usize)?;
            (vk::SurfaceKHR::from_raw(handle), Some(window), None)
        };
        Ok(Self {
            loader: khr::surface::Instance::new(entry, instance),
            handle,
            gpu,
            window,
            refresh,
            adapter: adapter.clone(),
        })
    }

    /// The old chain and its presentation waits must be retired first.
    pub fn recreate(&mut self, size: (u32, u32), family: u32) -> AppResult<()> {
        // SAFETY: The same HAL adapter retains the instance, enabled
        // extensions and physical device for the life of both surfaces.
        let raw = unsafe { self.adapter.as_hal::<Vulkan>() }.ok_or("not Vulkan")?;
        let shared = raw.shared_instance();
        let instance = shared.raw_instance();
        // SAFETY: No swapchain or borrowers remain. A null handle is valid
        // for Drop if recreating the native surface fails.
        unsafe { self.loader.destroy_surface(self.handle, None) };
        self.handle = vk::SurfaceKHR::null();
        if let Some(window) = &self.window {
            self.handle = vk::SurfaceKHR::from_raw(
                window.vulkan_create_surface(instance.handle().as_raw() as usize)?,
            );
        } else {
            // SAFETY: This direct display already enabled KHR_display.
            (self.handle, self.refresh) =
                unsafe { super::direct::create(shared.entry(), instance, self.gpu, size)? };
        }
        // SAFETY: Same live GPU, original compositor queue family, new surface.
        if !unsafe {
            self.loader
                .get_physical_device_surface_support(self.gpu, family, self.handle)?
        } {
            return Err("replacement surface cannot present on the compositor queue".into());
        }
        Ok(())
    }

    pub fn refresh(&self) -> Option<u32> {
        self.window
            .as_ref()
            .and_then(display::window_refresh)
            .or(self.refresh)
    }

    pub fn format(&self) -> AppResult<TextureFormat> {
        self.choose_format(None)
    }

    pub fn choose_format(&self, required: Option<TextureFormat>) -> AppResult<TextureFormat> {
        self.probe(required, false)
    }

    // While the GLES panel is still available, continue to the next adapter
    // or display plane if this target can only present library copies.
    pub fn probe_native(&self) -> AppResult<()> {
        self.probe(None, true).map(|_| ())
    }

    fn probe(&self, required: Option<TextureFormat>, native: bool) -> AppResult<TextureFormat> {
        let mut flags = vk::QueueFlags::GRAPHICS;
        if native {
            flags |= vk::QueueFlags::COMPUTE;
        }
        // SAFETY: Both handles belong to the retained instance. Vulkan
        // requires some queue to support this surface before querying formats.
        let formats = unsafe {
            let raw = self.adapter.as_hal::<Vulkan>().ok_or("not Vulkan")?;
            let families = raw
                .shared_instance()
                .raw_instance()
                .get_physical_device_queue_family_properties(self.gpu);
            let mut supported = false;
            for (index, family) in families.iter().enumerate() {
                if family.queue_count > 0
                    && family.queue_flags.contains(flags)
                    && self.loader.get_physical_device_surface_support(
                        self.gpu,
                        index as u32,
                        self.handle,
                    )?
                {
                    supported = true;
                    break;
                }
            }
            if !supported {
                return Err(format!("no {flags:?} queue with presentation support").into());
            }
            if native {
                let caps = self
                    .loader
                    .get_physical_device_surface_capabilities(self.gpu, self.handle)?;
                if !caps
                    .supported_usage_flags
                    .contains(vk::ImageUsageFlags::COLOR_ATTACHMENT)
                    || !caps
                        .supported_composite_alpha
                        .contains(vk::CompositeAlphaFlagsKHR::OPAQUE)
                {
                    return Err("no opaque Vulkan color attachment target".into());
                }
            }
            self.loader
                .get_physical_device_surface_formats(self.gpu, self.handle)?
        };
        formats
            .iter()
            .find_map(|f| {
                match f.format {
                    vk::Format::B8G8R8A8_UNORM | vk::Format::UNDEFINED => {
                        Some(TextureFormat::Bgra8Unorm)
                    }
                    vk::Format::R8G8B8A8_UNORM => Some(TextureFormat::Rgba8Unorm),
                    _ => None,
                }
                .filter(|format| {
                    required.is_none_or(|wanted| wanted == *format)
                        && f.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
                })
            })
            .ok_or_else(|| "no BGRA8 or RGBA8 unorm presentation format".into())
    }
}
