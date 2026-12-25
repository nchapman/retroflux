//! Native WSI. As in RetroArch 1.22.2 (69a4f0e, vulkan_common.c), create
//! the surface before device negotiation and require one shared queue.
use ash::{Entry, Instance, khr, vk};

use super::super::super::native::NativeWindow;
use super::super::abi::DeviceContext;

pub(super) struct Candidates {
    pub devices: Vec<vk::PhysicalDevice>,
    pub queue: (vk::PhysicalDevice, u32),
}

pub(super) fn hardware(properties: &vk::PhysicalDeviceProperties) -> bool {
    if properties.device_type == vk::PhysicalDeviceType::CPU {
        return false;
    }
    let Ok(name) = properties.device_name_as_c_str() else {
        return false;
    };
    let lower = name.to_string_lossy().to_ascii_lowercase();
    !["lavapipe", "llvmpipe", "swiftshader", "softpipe"]
        .iter()
        .any(|id| lower.contains(id))
}

// A v2 core may choose another GPU on the null retry (RetroArch 69a4f0e,
// vulkan_common.c). SDL surfaces are shared; a display plane belongs to one GPU.
pub(super) fn candidates(
    devices: &[vk::PhysicalDevice],
    direct: bool,
    mut probe: impl FnMut(vk::PhysicalDevice) -> Result<u32, String>,
) -> Result<Candidates, String> {
    let mut eligible = Vec::new();
    let mut queue = None;
    let mut error = "no hardware Vulkan physical device for handheld presentation".to_string();
    for &gpu in devices {
        match probe(gpu) {
            Ok(family) => {
                queue.get_or_insert((gpu, family));
                eligible.push(gpu);
                if direct {
                    break;
                }
            }
            Err(reason) => error = format!("handheld Vulkan surface: {reason}"),
        }
    }
    Ok(Candidates {
        devices: eligible,
        queue: queue.ok_or(error)?,
    })
}

pub(super) struct Surface {
    loader: khr::surface::Instance,
    handle: std::cell::Cell<vk::SurfaceKHR>,
    window: NativeWindow,
}

impl Surface {
    pub fn wayland(
        entry: &Entry,
        instance: &Instance,
        window: &NativeWindow,
    ) -> Result<Self, String> {
        let handle = Self::wayland_handle(entry, instance, window)?;
        Self::adopt(entry, instance, window, handle)
    }

    fn wayland_handle(
        entry: &Entry,
        instance: &Instance,
        window: &NativeWindow,
    ) -> Result<vk::SurfaceKHR, String> {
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
        unsafe { wayland.create_wayland_surface(&info, None) }
            .map_err(|e| format!("creating Vulkan Wayland surface: {e}"))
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
            handle: std::cell::Cell::new(handle),
            window: window.clone(),
        })
    }

    pub fn handle(&self) -> vk::SurfaceKHR {
        self.handle.get()
    }

    // Called by the sole presenter after draining and dropping its chain.
    // Keep the negotiated device, queue and core resources intact.
    pub fn recreate(
        &self,
        entry: &Entry,
        instance: &Instance,
        gpu: vk::PhysicalDevice,
        family: u32,
    ) -> Result<(), String> {
        let old = self.handle.replace(vk::SurfaceKHR::null());
        // SAFETY: No swapchain still references the old surface.
        unsafe { self.loader.destroy_surface(old, None) };
        let handle = if let Some(host) = self.window.handheld_surface() {
            // SAFETY: The same negotiated instance still enables the host's
            // extensions, and the original physical device remains live.
            unsafe { host.create(entry, instance, gpu) }?
        } else {
            Self::wayland_handle(entry, instance, &self.window)?
        };
        if handle == vk::SurfaceKHR::null() {
            return Err("null replacement Vulkan surface".into());
        }
        self.handle.set(handle);
        if !self.supports(gpu, family)? {
            return Err("negotiated queue cannot present on replacement surface".into());
        }
        Ok(())
    }

    pub fn check_target(&self, gpu: vk::PhysicalDevice) -> Result<(), String> {
        super::super::native::swapchain::query_target(&self.loader, gpu, self.handle())
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn supports(&self, gpu: vk::PhysicalDevice, family: u32) -> Result<bool, String> {
        // SAFETY: Called only for an enumerated GPU and valid family index.
        unsafe {
            self.loader
                .get_physical_device_surface_support(gpu, family, self.handle())
        }
        .map_err(|e| format!("querying Vulkan surface support: {e}"))
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: InstanceOwner drops us after device teardown, before instance destruction.
        unsafe { self.loader.destroy_surface(self.handle(), None) };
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
    fn null_retry_can_change_eligible_gpus_only_on_a_shared_surface() {
        let devices = [1, 2, 3, 4].map(vk::PhysicalDevice::from_raw);
        let probe = |gpu: vk::PhysicalDevice| match gpu.as_raw() {
            1 => Err("graphics only".into()),
            3 => Err("copy only".into()),
            _ => Ok(5),
        };
        let shared = candidates(&devices, false, probe).unwrap();
        assert_eq!(shared.devices, [devices[1], devices[3]]);
        assert_eq!(shared.queue, (devices[1], 5));
        let plane = candidates(&devices, true, probe).unwrap();
        assert_eq!(plane.devices, [devices[1]]);
        assert!(candidates(&devices[..1], false, probe).is_err());
    }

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
