//! Native WSI. As in RetroArch 1.22.2 (69a4f0e, vulkan_common.c), create
//! the surface before device negotiation and require one shared queue.
use ash::{Entry, Instance, khr, vk};

use super::super::super::native::NativeWindow;
use super::super::abi::DeviceContext;

pub(super) struct Surface {
    loader: khr::surface::Instance,
    pub handle: vk::SurfaceKHR,
    _window: NativeWindow,
}

impl Surface {
    pub fn wayland(
        entry: &Entry,
        instance: &Instance,
        window: &NativeWindow,
    ) -> Result<Self, String> {
        let (display, surface) = window.handles()?;
        if display.is_null() || surface.is_null() {
            return Err("missing Wayland display or surface".into());
        }
        let info = vk::WaylandSurfaceCreateInfoKHR::default()
            .display(display.cast())
            .surface(surface.cast());
        let wayland = khr::wayland_surface::Instance::new(entry, instance);
        // SAFETY: Both instance extensions were enabled at creation. The
        // retained window keeps the Wayland objects live through destruction.
        let handle = unsafe { wayland.create_wayland_surface(&info, None) }
            .map_err(|e| format!("creating Vulkan Wayland surface: {e}"))?;
        Self::adopt(entry, instance, window, handle)
    }

    pub fn adopt(
        entry: &Entry,
        instance: &Instance,
        window: &NativeWindow,
        handle: vk::SurfaceKHR,
    ) -> Result<Self, String> {
        if handle == vk::SurfaceKHR::null() {
            return Err("null Vulkan surface".into());
        }
        Ok(Self {
            loader: khr::surface::Instance::new(entry, instance),
            handle,
            _window: window.clone(),
        })
    }

    pub fn supports(&self, gpu: vk::PhysicalDevice, family: u32) -> Result<bool, String> {
        // SAFETY: Called only for an enumerated GPU and valid family index.
        unsafe {
            self.loader
                .get_physical_device_surface_support(gpu, family, self.handle)
        }
        .map_err(|e| format!("querying Vulkan surface support: {e}"))
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: InstanceOwner drops us after device teardown, before instance destruction.
        unsafe { self.loader.destroy_surface(self.handle, None) };
    }
}

// Extension enumeration alone can't establish what was enabled, nor can we
// safely query queues for arbitrary core-supplied indices. Record the ordinary
// queues actually requested when we enable KHR_swapchain in either wrapper.
#[derive(Default)]
pub(super) struct CreatedDevice {
    gpu: vk::PhysicalDevice,
    device: vk::Device,
    queues: Vec<(u32, vk::Queue)>,
}

impl CreatedDevice {
    pub unsafe fn record(
        gpu: vk::PhysicalDevice,
        device: &ash::Device,
        info: &vk::DeviceCreateInfo<'_>,
    ) -> Self {
        let mut queues = Vec::new();
        for i in 0..info.queue_create_info_count as usize {
            // SAFETY: The successful create call still borrows this array.
            let request = unsafe { &*info.p_queue_create_infos.add(i) };
            if request.flags.is_empty() {
                let family = request.queue_family_index;
                for index in 0..request.queue_count {
                    // SAFETY: Only unflagged queues from the successful request.
                    queues.push((family, unsafe { device.get_device_queue(family, index) }));
                }
            }
        }
        Self {
            gpu,
            device: device.handle(),
            queues,
        }
    }

    pub fn validate(
        &self,
        raw: &DeviceContext,
        candidate: vk::PhysicalDevice,
    ) -> Result<(), String> {
        if self.device != raw.device
            || self.gpu != raw.gpu
            || (candidate != vk::PhysicalDevice::null() && raw.gpu != candidate)
        {
            return Err("cannot confirm negotiated Vulkan device with VK_KHR_swapchain".into());
        }
        if raw.presentation_family != raw.family
            || raw.presentation_queue != raw.queue
            || !self.queues.contains(&(raw.family, raw.queue))
        {
            return Err(
                "native Vulkan requires one confirmed graphics, compute and presentation queue"
                    .into(),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ash::vk::Handle;

    use super::*;

    #[test]
    fn negotiated_device_and_queue_must_match_creation_and_presentation() {
        let gpu = vk::PhysicalDevice::from_raw(1);
        let device = vk::Device::from_raw(2);
        let queue = vk::Queue::from_raw(3);
        let created = CreatedDevice {
            gpu,
            device,
            queues: vec![(4, queue)],
        };
        let mut raw = DeviceContext {
            gpu,
            device,
            queue,
            family: 4,
            presentation_queue: queue,
            presentation_family: 4,
        };
        assert!(created.validate(&raw, gpu).is_ok());
        assert!(created.validate(&raw, vk::PhysicalDevice::null()).is_ok());
        assert!(
            created
                .validate(&raw, vk::PhysicalDevice::from_raw(5))
                .is_err()
        );
        assert!(CreatedDevice::default().validate(&raw, gpu).is_err());
        raw.presentation_family = 0;
        assert!(created.validate(&raw, gpu).is_err());
        raw.presentation_family = raw.family;
        raw.presentation_queue = vk::Queue::from_raw(6);
        assert!(created.validate(&raw, gpu).is_err());
        raw.queue = raw.presentation_queue;
        assert!(created.validate(&raw, gpu).is_err());
    }
}
