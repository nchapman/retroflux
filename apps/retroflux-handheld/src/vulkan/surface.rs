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

    pub fn refresh(&self) -> Option<u32> {
        self.window
            .as_ref()
            .and_then(display::window_refresh)
            .or(self.refresh)
    }

    pub fn format(&self) -> AppResult<TextureFormat> {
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
                if family.queue_flags.contains(vk::QueueFlags::GRAPHICS)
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
                return Err("no graphics queue with presentation support".into());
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
                .filter(|_| f.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR)
            })
            .ok_or_else(|| "no BGRA8 or RGBA8 unorm presentation format".into())
    }
}
