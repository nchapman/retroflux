//! The frontend owns one instance and one device, even when the core creates
//! them. No presentation surface, swapchain, extensions or features required.

use std::ffi::c_void;
use std::ptr;

use ash::{Device, Entry, Instance, vk};

use super::abi::{DestroyDevice, DeviceContext, Negotiation};

#[cfg(feature = "gpu")]
mod legacy;

pub(super) struct Context {
    owner: InstanceOwner,
    pub device: Device,
    pub gpu: vk::PhysicalDevice,
    pub queue: vk::Queue,
    pub family: u32,
}

// Also guards partial initialization: a v2 core may have allocated instance
// resources even if we never reach device creation or context_reset.
struct InstanceOwner {
    instance: Instance,
    cleanup: Option<DestroyDevice>,
}

impl InstanceOwner {
    fn cleanup(&mut self) {
        if let Some(destroy) = self.cleanup.take() {
            // SAFETY: Called once while all adopted Vulkan handles and the
            // library containing the negotiated callback are still live.
            unsafe { destroy() };
        }
    }
}

impl Drop for InstanceOwner {
    fn drop(&mut self) {
        self.cleanup();
        #[cfg(feature = "gpu")]
        legacy::unregister(self.instance.handle());
        // SAFETY: Owned device (if any) has already been released.
        unsafe { self.instance.destroy_instance(None) };
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: The core is quiescent and the frontend's device children
        // have been dropped. Allow auxiliary core cleanup before vkDestroyDevice.
        unsafe {
            let _ = self.device.device_wait_idle();
            self.owner.cleanup();
            self.device.destroy_device(None);
        }
    }
}

impl Context {
    pub fn instance(&self) -> &Instance {
        &self.owner.instance
    }

    pub fn new(entry: &Entry, hooks: Negotiation) -> Result<Self, String> {
        let mut owner = InstanceOwner::new(entry, hooks)?;
        let instance = &owner.instance;
        // SAFETY: Physical devices and queue families belong to this instance.
        let devices = unsafe { instance.enumerate_physical_devices() }
            .map_err(|e| format!("enumerating Vulkan devices: {e}"))?;
        let (gpu, family) = devices
            .iter()
            .find_map(|&gpu| {
                // SAFETY: gpu was just enumerated from this instance.
                unsafe { instance.get_physical_device_queue_family_properties(gpu) }
                    .iter()
                    .position(usable)
                    .map(|family| (gpu, family as u32))
            })
            .ok_or("no Vulkan graphics and compute queue")?;

        if let Some(raw) = negotiate_device(entry, instance, hooks, gpu) {
            owner.cleanup = hooks.base.destroy_device;
            if raw.device == vk::Device::null() {
                return Err("core supplied a null Vulkan device".into());
            }
            // SAFETY: A successful callback transfers ownership of the logical
            // device. Adopt it before any further fallible validation.
            let device = unsafe { Device::load(instance.fp_v1_0(), raw.device) };
            let context = Self {
                owner,
                device,
                gpu: raw.gpu,
                queue: raw.queue,
                family: raw.family,
            };
            if raw.queue == vk::Queue::null() || !devices.contains(&raw.gpu) {
                return Err("core supplied an invalid Vulkan GPU or queue".into());
            }
            // SAFETY: Confirmed that the selected GPU belongs to this instance.
            let families = unsafe {
                context
                    .instance()
                    .get_physical_device_queue_family_properties(raw.gpu)
            };
            if !families.get(raw.family as usize).is_some_and(usable) {
                return Err("core supplied an incompatible Vulkan queue family".into());
            }
            return Ok(context);
        }

        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&[1.0])];
        let info = vk::DeviceCreateInfo::default().queue_create_infos(&queues);
        // SAFETY: Request queue zero of a supported family with no optional features.
        let device = unsafe { make_device(instance, gpu, &info) }
            .map_err(|e| format!("creating Vulkan device: {e}"))?;
        // SAFETY: The queue was requested at device creation above.
        let queue = unsafe { device.get_device_queue(family, 0) };
        Ok(Self {
            owner,
            device,
            gpu,
            queue,
            family,
        })
    }
}

fn usable(properties: &vk::QueueFamilyProperties) -> bool {
    properties.queue_count > 0
        && properties
            .queue_flags
            .contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE)
}

impl InstanceOwner {
    fn new(entry: &Entry, hooks: Negotiation) -> Result<Self, String> {
        // SAFETY: A negotiated callback returns a borrowed description valid
        // through device creation. Legacy cores may omit it or return NULL.
        let app = hooks
            .base
            .application
            .map_or(ptr::null(), |f| unsafe { f() });
        if hooks.base.version >= 2 && app.is_null() {
            return Err("Vulkan negotiation v2 requires application info".into());
        }
        let default_app = vk::ApplicationInfo::default()
            .application_name(c"Retroflux")
            .api_version(vk::API_VERSION_1_0);
        // SAFETY: The core lends its application description through creation.
        let app = unsafe { app.as_ref() }.unwrap_or(&default_app);
        #[cfg(feature = "gpu")]
        let app = &{
            let mut app = *app;
            // Libretro permits raising the minimum instance version. Vulkan
            // 1.1 provides device IDs and the dependencies of both FD extensions.
            // SAFETY: The loader is live; a 1.0 loader returns None.
            if unsafe { entry.try_enumerate_instance_version() }
                .ok()
                .flatten()
                >= Some(vk::API_VERSION_1_1)
            {
                app.api_version = app.api_version.max(vk::API_VERSION_1_1);
            }
            app
        };
        if let Some(create) = hooks.create_instance {
            // SAFETY: The wrapper and opaque pointer are borrowed synchronously;
            // the returned instance transfers to us and uses this same loader.
            let instance = unsafe {
                create(
                    entry.static_fn().get_instance_proc_addr,
                    app,
                    create_instance,
                    ptr::from_ref(entry).cast_mut().cast(),
                )
            };
            if instance == vk::Instance::null() {
                return Err("core could not create a Vulkan instance".into());
            }
            // SAFETY: The core returned a live, frontend-owned instance.
            let instance = unsafe { Instance::load(entry.static_fn(), instance) };
            return Ok(Self {
                instance,
                cleanup: hooks.base.destroy_device,
            });
        }
        let info = vk::InstanceCreateInfo::default().application_info(app);
        // SAFETY: The loader stays mapped and we retain the instance until teardown.
        let instance = unsafe { entry.create_instance(&info, None) }
            .map_err(|e| format!("creating Vulkan instance: {e}"))?;
        Ok(Self {
            instance,
            cleanup: None,
        })
    }
}

fn negotiate_device(
    entry: &Entry,
    instance: &Instance,
    hooks: Negotiation,
    gpu: vk::PhysicalDevice,
) -> Option<DeviceContext> {
    let proc = entry.static_fn().get_instance_proc_addr;
    let surface = vk::SurfaceKHR::null();

    if let Some(create) = hooks.create_device2 {
        // If the loader's preferred GPU is unsuitable, let the core choose.
        for candidate in [gpu, vk::PhysicalDevice::null()] {
            let mut out = DeviceContext::default();
            // SAFETY: Synchronous negotiation, live instance and wrapper context.
            if unsafe {
                create(
                    &mut out,
                    instance.handle(),
                    candidate,
                    surface,
                    proc,
                    create_device,
                    ptr::from_ref(instance).cast_mut().cast(),
                )
            } {
                return Some(out);
            }
        }
    } else if let Some(create) = hooks.base.create_device {
        let mut out = DeviceContext::default();
        // v1 has no device wrapper. Supply the same advertised extensions
        // explicitly, otherwise legacy cores create CPU-only devices.
        let names = sharing_extensions(instance, gpu)
            .iter()
            .map(|name| name.as_ptr())
            .collect::<Vec<_>>();
        #[cfg(feature = "gpu")]
        let proc = if !names.is_empty() && legacy::register(instance, gpu) {
            legacy::lookup as vk::PFN_vkGetInstanceProcAddr
        } else {
            proc
        };
        // SAFETY: Names, empty layer list and feature requirements are live
        // for the synchronous call.
        if unsafe {
            create(
                &mut out,
                instance.handle(),
                gpu,
                surface,
                proc,
                if names.is_empty() {
                    ptr::null()
                } else {
                    names.as_ptr()
                },
                names.len() as u32,
                ptr::null(),
                0,
                &vk::PhysicalDeviceFeatures::default(),
            )
        } {
            return Some(out);
        }
    }
    None
}

// Preserve the core’s instance options and opaque pNext chains.
unsafe extern "C" fn create_instance(
    opaque: *mut c_void,
    info: *const vk::InstanceCreateInfo<'_>,
) -> vk::Instance {
    if opaque.is_null() || info.is_null() {
        return vk::Instance::null();
    }
    let mut out = vk::Instance::null();
    // SAFETY: opaque is our borrowed Entry. The core supplies valid Vulkan
    // inputs and ownership passes back through its create_instance result.
    let result = unsafe {
        ((*opaque.cast::<Entry>()).fp_v1_0().create_instance)(info, ptr::null(), &mut out)
    };
    if result == vk::Result::SUCCESS {
        out
    } else {
        vk::Instance::null()
    }
}

unsafe extern "C" fn create_device(
    gpu: vk::PhysicalDevice,
    opaque: *mut c_void,
    info: *const vk::DeviceCreateInfo<'_>,
) -> vk::Device {
    if opaque.is_null() || info.is_null() || gpu == vk::PhysicalDevice::null() {
        return vk::Device::null();
    }
    // SAFETY: The core supplies valid creation inputs for this borrowed instance.
    unsafe { make_device(&*opaque.cast::<Instance>(), gpu, &*info) }
        .map_or(vk::Device::null(), |device| device.handle())
}

fn sharing_extensions(
    instance: &Instance,
    gpu: vk::PhysicalDevice,
) -> &'static [&'static std::ffi::CStr] {
    #[cfg(feature = "gpu")]
    // SAFETY: The physical device belongs to this instance.
    unsafe {
        const REQUIRED: &[&std::ffi::CStr] = &[
            ash::khr::external_memory_fd::NAME,
            ash::khr::external_semaphore_fd::NAME,
        ];
        if instance.get_physical_device_properties(gpu).api_version >= vk::API_VERSION_1_1
            && let Ok(extensions) = instance.enumerate_device_extension_properties(gpu)
            && REQUIRED.iter().all(|&name| {
                extensions
                    .iter()
                    .any(|e| e.extension_name_as_c_str() == Ok(name))
            })
        {
            return REQUIRED;
        }
    }
    #[cfg(not(feature = "gpu"))]
    let _ = (instance, gpu);
    &[]
}

unsafe fn make_device(
    instance: &Instance,
    gpu: vk::PhysicalDevice,
    info: &vk::DeviceCreateInfo<'_>,
) -> Result<Device, vk::Result> {
    #[cfg(feature = "gpu")]
    // SAFETY: The GPU belongs to this instance. The caller lends all names,
    // queue infos and feature chains for the duration of both creation attempts.
    unsafe {
        use std::ffi::CStr;
        let required = sharing_extensions(instance, gpu);
        if !required.is_empty() {
            let mut names = Vec::new();
            for i in 0..info.enabled_extension_count as usize {
                names.push(*info.pp_enabled_extension_names.add(i));
            }
            for name in required {
                if !names.iter().any(|&p| CStr::from_ptr(p) == name) {
                    names.push(name.as_ptr());
                }
            }
            let extended = (*info).enabled_extension_names(&names);
            if let Ok(device) = instance.create_device(gpu, &extended, None) {
                return Ok(device);
            }
        }
    }
    // SAFETY: Original unmodified device request, also used for CPU fallback.
    unsafe { instance.create_device(gpu, info, None) }
}
