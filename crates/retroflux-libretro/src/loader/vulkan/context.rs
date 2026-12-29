//! The frontend owns one instance and one device, even when the core creates
//! them. Only native contexts require a presentation surface and swapchain.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::Mutex;

use ash::{Device, Entry, Instance, vk};

use super::abi::{DestroyDevice, DeviceContext, Negotiation};

#[cfg(any(target_os = "macos", feature = "gpu"))]
mod legacy;
#[cfg(all(target_os = "linux", feature = "gpu"))]
mod surface;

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
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    surface: Option<surface::Surface>,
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
        #[cfg(any(target_os = "macos", feature = "gpu"))]
        legacy::unregister(self.instance.handle());
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        drop(self.surface.take());
        // SAFETY: Owned device (if any) has already been released.
        unsafe { self.instance.destroy_instance(None) };
    }
}

pub(super) const DEVICE_LOST: &str = "Vulkan device lost";

// Lost devices count as retired for destruction, not for future work.
// Retry a failed idle query once. Unwinding through Drop without proof of
// retirement would allow live core resources to be freed.
pub(super) fn retire(mut idle: impl FnMut() -> Result<(), vk::Result>) -> Result<(), &'static str> {
    for _ in 0..2 {
        match idle() {
            Ok(()) => return Ok(()),
            Err(vk::Result::ERROR_DEVICE_LOST) => return Err(DEVICE_LOST),
            Err(error) => retroflux_core::log!("waiting for Vulkan retirement: {error}"),
        }
    }
    std::process::abort();
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: The core is quiescent and the frontend's device children
        // have been dropped. Allow auxiliary core cleanup before vkDestroyDevice.
        unsafe {
            let _ = retire(|| self.device.device_wait_idle());
            self.owner.cleanup();
            self.device.destroy_device(None);
        }
    }
}

impl Context {
    pub fn instance(&self) -> &Instance {
        &self.owner.instance
    }

    // Check eligibility before SET_HW_RENDER commits. A later negotiated
    // instance may enumerate different devices, so filter that list too.
    pub fn probe_accelerated(entry: &Entry) -> Result<(), String> {
        let owner = InstanceOwner::new(entry, Negotiation::default(), &[])?;
        owner.select_queue(&owner.devices(true)?).map(|_| ())
    }

    pub fn new(entry: &Entry, hooks: Negotiation, reject_software: bool) -> Result<Self, String> {
        let owner = InstanceOwner::new(entry, hooks, &[])?;
        let devices = owner.devices(reject_software)?;
        let queue = owner.select_queue(&devices)?;
        Self::with_queue(entry, hooks, owner, &devices, queue)
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn new_native(
        entry: &Entry,
        hooks: Negotiation,
        reject_software: bool,
        window: &super::super::native::NativeWindow,
    ) -> Result<Self, String> {
        let (owner, candidates) = InstanceOwner::native(entry, hooks, window, reject_software)?;
        Self::with_queue(entry, hooks, owner, &candidates.devices, candidates.queue)
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn preflight(
        entry: &Entry,
        window: &super::super::native::NativeWindow,
    ) -> Result<(), String> {
        // Do not invoke the core's stateful hooks until after retro_load_game.
        InstanceOwner::native(entry, Negotiation::default(), window, true).map(|_| ())
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn surface(&self) -> vk::SurfaceKHR {
        self.owner.surface_handle()
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn recreate_surface(&self, entry: &Entry) -> Result<(), String> {
        self.owner
            .surface
            .as_ref()
            .ok_or("missing native Vulkan surface")?
            .recreate(entry, self.instance(), self.gpu, self.family)
    }

    fn with_queue(
        entry: &Entry,
        hooks: Negotiation,
        mut owner: InstanceOwner,
        devices: &[vk::PhysicalDevice],
        (gpu, family): (vk::PhysicalDevice, u32),
    ) -> Result<Self, String> {
        let instance = &owner.instance;
        let surface = owner.surface_handle();
        let request = DeviceRequest {
            instance: instance.clone(),
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            native: (surface != vk::SurfaceKHR::null()).then(Default::default),
        };
        if let Some((raw, _candidate)) = negotiate_device(entry, &request, hooks, gpu, surface) {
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
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            if let Some(surface) = &context.owner.surface {
                request
                    .native
                    .as_ref()
                    .ok_or("missing native Vulkan device negotiation")?
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .validate(&raw, _candidate)?;
                if !surface.supports(raw.gpu, raw.family)? {
                    return Err("core Vulkan queue cannot present to the surface".into());
                }
            }
            return Ok(context);
        }

        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&[1.0])];
        let info = vk::DeviceCreateInfo::default().queue_create_infos(&queues);
        // SAFETY: Request queue zero of a supported family with no optional features.
        let device = unsafe { request.make_device(gpu, &info) }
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
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    fn native(
        entry: &Entry,
        hooks: Negotiation,
        window: &super::super::native::NativeWindow,
        reject_software: bool,
    ) -> Result<(Self, surface::Candidates), String> {
        let extensions = window.vulkan_extensions()?;
        let names = extensions
            .iter()
            .map(|name| name.as_c_str())
            .collect::<Vec<_>>();
        let mut owner = Self::new(entry, hooks, &names)?;
        let devices = owner.devices(reject_software || window.handheld_surface().is_some())?;
        let Some(host) = window.handheld_surface() else {
            owner.surface = Some(surface::Surface::wayland(entry, &owner.instance, window)?);
            let queue = owner.select_queue(&devices)?;
            return Ok((owner, surface::Candidates { devices, queue }));
        };
        let direct = names.contains(&ash::khr::display::NAME);
        let candidates = surface::candidates(&devices, direct, |gpu| {
            if direct {
                owner.surface = None;
            }
            if owner.surface.is_none() {
                // SAFETY: This instance enabled the host's extensions and
                // enumerated this physical device. It outlives the surface.
                let handle = unsafe { host.create(entry, &owner.instance, gpu) }?;
                owner.surface = Some(surface::Surface::adopt(
                    entry,
                    &owner.instance,
                    window,
                    handle,
                )?);
            }
            let (_, family) = owner.select_queue(&[gpu])?;
            owner
                .surface
                .as_ref()
                .ok_or("missing handheld surface")?
                .check_target(gpu)?;
            Ok(family)
        })?;
        Ok((owner, candidates))
    }

    fn devices(&self, reject_software: bool) -> Result<Vec<vk::PhysicalDevice>, String> {
        // SAFETY: The instance is live through device negotiation.
        let mut devices = unsafe { self.instance.enumerate_physical_devices() }
            .map_err(|e| format!("enumerating Vulkan devices: {e}"))?;
        if reject_software {
            devices.retain(|&gpu| {
                // SAFETY: Enumerated from this live instance.
                let properties = unsafe { self.instance.get_physical_device_properties(gpu) };
                retroflux_graphics::vulkan::acceleration(&properties)
                    != retroflux_graphics::Acceleration::Software
            });
            if devices.is_empty() {
                return Err("no Vulkan device other than software available".into());
            }
        }
        Ok(devices)
    }

    fn surface_handle(&self) -> vk::SurfaceKHR {
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        if let Some(surface) = &self.surface {
            return surface.handle();
        }
        vk::SurfaceKHR::null()
    }

    fn select_queue(
        &self,
        devices: &[vk::PhysicalDevice],
    ) -> Result<(vk::PhysicalDevice, u32), String> {
        for &gpu in devices {
            // SAFETY: The device was enumerated from this instance.
            let families = unsafe {
                self.instance
                    .get_physical_device_queue_family_properties(gpu)
            };
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            if self.surface.is_some() {
                // SAFETY: Same live physical device.
                let extensions =
                    unsafe { self.instance.enumerate_device_extension_properties(gpu) }
                        .map_err(|e| format!("enumerating Vulkan device extensions: {e}"))?;
                if !extensions
                    .iter()
                    .any(|e| e.extension_name_as_c_str() == Ok(ash::khr::swapchain::NAME))
                {
                    continue;
                }
            }
            for (family, properties) in families.iter().enumerate() {
                if !usable(properties) {
                    continue;
                }
                let family = family as u32;
                #[cfg(all(target_os = "linux", feature = "gpu"))]
                if let Some(surface) = &self.surface
                    && !surface.supports(gpu, family)?
                {
                    continue;
                }
                return Ok((gpu, family));
            }
        }
        if self.surface_handle() != vk::SurfaceKHR::null() {
            return Err(
                "no Vulkan graphics and compute queue with presentation and VK_KHR_swapchain"
                    .into(),
            );
        }
        Err("no Vulkan graphics and compute queue".into())
    }

    fn new(entry: &Entry, hooks: Negotiation, extensions: &[&CStr]) -> Result<Self, String> {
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
        let app = &{
            let mut app = *app;
            // Libretro permits raising the minimum instance version, and
            // RetroArch does (vulkan_common.c, vulkan_context_init). The SDK
            // promises 1.1, which compute shaders need for storage buffers.
            // It also provides device IDs and the instance dependencies of
            // both Linux FD sharing and the macOS portability subset.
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
        let request = InstanceRequest {
            entry,
            extensions,
            created: Mutex::new(vk::Instance::null()),
        };
        if let Some(create) = hooks.create_instance {
            // SAFETY: The wrapper and opaque pointer are borrowed synchronously;
            // the returned instance transfers to us and uses this same loader.
            let instance = unsafe {
                create(
                    entry.static_fn().get_instance_proc_addr,
                    app,
                    create_instance,
                    ptr::from_ref(&request).cast_mut().cast(),
                )
            };
            if instance == vk::Instance::null() {
                return Err("core could not create a Vulkan instance".into());
            }
            // SAFETY: The core returned a live, frontend-owned instance.
            let instance = unsafe { Instance::load(entry.static_fn(), instance) };
            let owner = Self {
                instance,
                cleanup: hooks.base.destroy_device,
                #[cfg(all(target_os = "linux", feature = "gpu"))]
                surface: None,
            };
            if !extensions.is_empty()
                && owner.instance.handle()
                    != request
                        .created
                        .into_inner()
                        .unwrap_or_else(|e| e.into_inner())
            {
                return Err("core bypassed native Vulkan instance negotiation".into());
            }
            return Ok(owner);
        }
        let info = vk::InstanceCreateInfo::default().application_info(app);
        // SAFETY: The loader stays mapped and we retain the instance until teardown.
        let instance = unsafe { request.make_instance(&info) }
            .map_err(|e| format!("creating Vulkan instance: {e}"))?;
        Ok(Self {
            instance,
            cleanup: None,
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            surface: None,
        })
    }
}

fn negotiate_device(
    entry: &Entry,
    request: &DeviceRequest,
    hooks: Negotiation,
    gpu: vk::PhysicalDevice,
    surface: vk::SurfaceKHR,
) -> Option<(DeviceContext, vk::PhysicalDevice)> {
    let instance = &request.instance;
    let proc = entry.static_fn().get_instance_proc_addr;

    if let Some(create) = hooks.create_device2 {
        // If the loader's preferred GPU is unsuitable, let the core choose.
        for candidate in [gpu, vk::PhysicalDevice::null()] {
            let mut out = DeviceContext::default();
            // A failed attempt must not vouch for the retry's device.
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            if let Some(created) = &request.native {
                *created.lock().unwrap_or_else(|e| e.into_inner()) = Default::default();
            }
            // SAFETY: Synchronous negotiation, live instance and wrapper context.
            if unsafe {
                create(
                    &mut out,
                    instance.handle(),
                    candidate,
                    surface,
                    proc,
                    create_device,
                    ptr::from_ref(request).cast_mut().cast(),
                )
            } {
                return Some((out, candidate));
            }
        }
    } else if let Some(create) = hooks.base.create_device {
        let mut out = DeviceContext::default();
        // v1 has no device wrapper. Supply the same advertised extensions
        // explicitly, including the mandatory portability subset on MoltenVK.
        let names = request
            .extensions(gpu)
            .ok()?
            .iter()
            .map(|name| name.as_ptr())
            .collect::<Vec<_>>();
        #[cfg(any(target_os = "macos", feature = "gpu"))]
        let proc = if !names.is_empty() && legacy::register(request, gpu) {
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
            return Some((out, gpu));
        }
    }
    None
}

// Preserve core options, including opaque pNext chains, in both wrappers.
unsafe fn extend_names(
    names: *const *const c_char,
    count: u32,
    required: &[&CStr],
) -> Result<Vec<*const c_char>, vk::Result> {
    if count > 4096 || (count != 0 && names.is_null()) {
        return Err(vk::Result::ERROR_INITIALIZATION_FAILED);
    }
    let mut extended = Vec::new();
    for i in 0..count as usize {
        // SAFETY: Vulkan borrows count names; a zero count permits NULL.
        let name = unsafe { *names.add(i) };
        if name.is_null() {
            return Err(vk::Result::ERROR_INITIALIZATION_FAILED);
        }
        extended.push(name);
    }
    for name in required {
        if !extended.iter().any(|&p| {
            // SAFETY: All borrowed extension names are NUL-terminated.
            unsafe { CStr::from_ptr(p) == *name }
        }) {
            extended.push(name.as_ptr());
        }
    }
    Ok(extended)
}

struct InstanceRequest<'a> {
    entry: &'a Entry,
    extensions: &'a [&'a CStr],
    created: Mutex<vk::Instance>,
}

impl InstanceRequest<'_> {
    unsafe fn make_instance(
        &self,
        info: &vk::InstanceCreateInfo<'_>,
    ) -> Result<Instance, vk::Result> {
        // SAFETY: The caller lends all instance options through creation.
        unsafe {
            if !self.extensions.is_empty() {
                let names = extend_names(
                    info.pp_enabled_extension_names,
                    info.enabled_extension_count,
                    self.extensions,
                )?;
                return self
                    .entry
                    .create_instance(&(*info).enabled_extension_names(&names), None);
            }
            #[cfg(target_os = "macos")]
            {
                // Loaders hide portability drivers unless asked. A driver opened
                // directly need not offer the enumeration extension.
                let offered = self.entry.enumerate_instance_extension_properties(None)?;
                let version = info
                    .p_application_info
                    .as_ref()
                    .map_or(0, |app| app.api_version);
                let required = portability_extensions(version, &offered);
                let names = extend_names(
                    info.pp_enabled_extension_names,
                    info.enabled_extension_count,
                    &required,
                )?;
                let mut info = (*info).enabled_extension_names(&names);
                if required.contains(&ash::khr::portability_enumeration::NAME) {
                    info.flags |= vk::InstanceCreateFlags::ENUMERATE_PORTABILITY_KHR;
                }
                self.entry.create_instance(&info, None)
            }
            #[cfg(not(target_os = "macos"))]
            self.entry.create_instance(info, None)
        }
    }
}

#[cfg(target_os = "macos")]
fn portability_extensions(version: u32, offered: &[vk::ExtensionProperties]) -> Vec<&'static CStr> {
    let supports = |name| {
        offered
            .iter()
            .any(|e| e.extension_name_as_c_str() == Ok(name))
    };
    let mut names = Vec::new();
    // VK_KHR_portability_subset requires properties2, promoted to core in 1.1.
    // A missing application description or zero version also means Vulkan 1.0.
    if version < vk::API_VERSION_1_1 && supports(ash::khr::get_physical_device_properties2::NAME) {
        names.push(ash::khr::get_physical_device_properties2::NAME);
    }
    if supports(ash::khr::portability_enumeration::NAME) {
        names.push(ash::khr::portability_enumeration::NAME);
    }
    names
}

unsafe extern "C" fn create_instance(
    opaque: *mut c_void,
    info: *const vk::InstanceCreateInfo<'_>,
) -> vk::Instance {
    if opaque.is_null() || info.is_null() {
        return vk::Instance::null();
    }
    // SAFETY: Synchronous wrapper call with our request and the core's live inputs.
    let request = unsafe { &*opaque.cast::<InstanceRequest<'_>>() };
    // SAFETY: Ownership passes back through the core's create_instance result.
    if let Ok(instance) = unsafe { request.make_instance(&*info) } {
        *request.created.lock().unwrap_or_else(|e| e.into_inner()) = instance.handle();
        instance.handle()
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
    unsafe { (*opaque.cast::<DeviceRequest>()).make_device(gpu, &*info) }
        .map_or(vk::Device::null(), |device| device.handle())
}

#[cfg(target_os = "linux")]
fn sharing_extensions(
    instance: &Instance,
    gpu: vk::PhysicalDevice,
) -> &'static [&'static std::ffi::CStr] {
    #[cfg(all(target_os = "linux", feature = "gpu"))]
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
    #[cfg(not(all(target_os = "linux", feature = "gpu")))]
    let _ = (instance, gpu);
    &[]
}

#[derive(Clone)]
struct DeviceRequest {
    instance: Instance,
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    native: Option<std::sync::Arc<Mutex<surface::CreatedDevice>>>,
}

impl DeviceRequest {
    fn extensions(&self, gpu: vk::PhysicalDevice) -> Result<&'static [&'static CStr], vk::Result> {
        #[cfg(target_os = "macos")]
        {
            // Vulkan requires enabling the portability subset whenever offered.
            // SAFETY: The physical device belongs to this instance.
            let offered = unsafe { self.instance.enumerate_device_extension_properties(gpu)? };
            const NAME: &CStr = ash::khr::portability_subset::NAME;
            let supports = |name| {
                offered
                    .iter()
                    .any(|e| e.extension_name_as_c_str() == Ok(name))
            };
            const METAL: &CStr = ash::ext::metal_objects::NAME;
            Ok(
                match (supports(NAME), cfg!(feature = "gpu") && supports(METAL)) {
                    (true, true) => &[NAME, METAL],
                    (true, false) => &[NAME],
                    (false, true) => &[METAL],
                    (false, false) => &[],
                },
            )
        }
        #[cfg(target_os = "linux")]
        {
            #[cfg(feature = "gpu")]
            if self.native.is_some() {
                return Ok(&[ash::khr::swapchain::NAME]);
            }
            Ok(sharing_extensions(&self.instance, gpu))
        }
    }

    unsafe fn make_device(
        &self,
        gpu: vk::PhysicalDevice,
        info: &vk::DeviceCreateInfo<'_>,
    ) -> Result<Device, vk::Result> {
        // SAFETY: The caller lends all names, queue infos and feature chains through creation.
        unsafe {
            let required = self.extensions(gpu)?;
            if required.is_empty() {
                return self.instance.create_device(gpu, info, None);
            }
            let names = extend_names(
                info.pp_enabled_extension_names,
                info.enabled_extension_count,
                required,
            )?;
            let extended = (*info).enabled_extension_names(&names);
            let device = self.instance.create_device(gpu, &extended, None);
            #[cfg(all(target_os = "macos", feature = "gpu"))]
            if device.is_err() && required.last() == Some(&ash::ext::metal_objects::NAME) {
                // Sharing is optional; retain portability and every core request.
                let fallback = extend_names(
                    info.pp_enabled_extension_names,
                    info.enabled_extension_count,
                    &required[..required.len() - 1],
                )?;
                return self.instance.create_device(
                    gpu,
                    &(*info).enabled_extension_names(&fallback),
                    None,
                );
            }
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            if let Some(created) = &self.native {
                let device = device?;
                *created.lock().unwrap_or_else(|e| e.into_inner()) =
                    surface::CreatedDevice::record(gpu, &device, info);
                return Ok(device);
            } else if device.is_err() {
                // Only Linux offscreen FD sharing is optional. Never retry
                // without a required swapchain or portability extension.
                return self.instance.create_device(gpu, info, None);
            }
            device
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_device_teardown_calls_core_once_before_destroying_device_and_instance() {
        use vk::Handle;
        static EVENTS: Mutex<Vec<&str>> = Mutex::new(Vec::new());

        unsafe extern "system" fn idle(_: vk::Device) -> vk::Result {
            EVENTS.lock().unwrap().push("idle");
            vk::Result::ERROR_DEVICE_LOST
        }
        unsafe extern "C" fn cleanup() {
            EVENTS.lock().unwrap().push("core");
        }
        unsafe extern "system" fn device(_: vk::Device, _: *const vk::AllocationCallbacks<'_>) {
            EVENTS.lock().unwrap().push("device");
        }
        unsafe extern "system" fn instance(_: vk::Instance, _: *const vk::AllocationCallbacks<'_>) {
            EVENTS.lock().unwrap().push("instance");
        }
        let lookup = |name: &CStr| match name.to_bytes() {
            b"vkDeviceWaitIdle" => idle as vk::PFN_vkDeviceWaitIdle as *const c_void,
            b"vkDestroyDevice" => device as vk::PFN_vkDestroyDevice as *const c_void,
            b"vkDestroyInstance" => instance as vk::PFN_vkDestroyInstance as *const c_void,
            _ => ptr::null(),
        };
        // SAFETY: The fake handles are used only by Context::drop, with the
        // correctly typed Vulkan entry points above. No driver is loaded.
        let (instance, device) = unsafe {
            (
                Instance::load_with(lookup, vk::Instance::from_raw(1)),
                Device::load_with(lookup, vk::Device::from_raw(2)),
            )
        };
        drop(Context {
            owner: InstanceOwner {
                instance,
                cleanup: Some(cleanup),
                #[cfg(all(target_os = "linux", feature = "gpu"))]
                surface: None,
            },
            device,
            gpu: vk::PhysicalDevice::null(),
            queue: vk::Queue::null(),
            family: 0,
        });
        assert_eq!(
            *EVENTS.lock().unwrap(),
            ["idle", "core", "device", "instance"]
        );
    }

    #[test]
    fn retirement_retries_an_inconclusive_wait_but_never_reuses_a_lost_device() {
        let mut results = [Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY), Ok(())].into_iter();
        assert_eq!(retire(|| results.next().unwrap()), Ok(()));
        let mut lost = [Err(vk::Result::ERROR_DEVICE_LOST)].into_iter();
        assert_eq!(retire(|| lost.next().unwrap()), Err("Vulkan device lost"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn portability_subset_has_its_instance_dependency_with_or_without_a_loader() {
        use ash::khr::{
            get_physical_device_properties2::NAME as PROPERTIES,
            portability_enumeration::NAME as ENUMERATE,
        };

        let offered = [PROPERTIES, ENUMERATE].map(|name| {
            vk::ExtensionProperties::default()
                .extension_name(name)
                .unwrap()
        });
        let direct = &offered[..1];
        assert_eq!(
            portability_extensions(vk::API_VERSION_1_0, direct),
            [PROPERTIES]
        );
        assert_eq!(
            portability_extensions(vk::API_VERSION_1_0, &offered),
            [PROPERTIES, ENUMERATE]
        );
        assert!(portability_extensions(vk::API_VERSION_1_1, direct).is_empty());
        assert_eq!(
            portability_extensions(vk::API_VERSION_1_1, &offered),
            [ENUMERATE]
        );
        assert!(portability_extensions(vk::API_VERSION_1_0, &[]).is_empty());
    }

    #[test]
    fn reject_missing_or_unbounded_extension_lists() {
        let missing = [ptr::null()];
        let required = [ash::khr::swapchain::NAME];
        // SAFETY: Explicitly supported null inputs and a live one-entry list.
        unsafe {
            assert!(extend_names(ptr::null(), 1, &required).is_err());
            assert!(extend_names(missing.as_ptr(), 1, &required).is_err());
            assert!(extend_names(ptr::null(), u32::MAX, &required).is_err());
        }
    }

    #[test]
    fn preserve_core_extensions_and_add_only_missing_requirements() {
        let core = [c"VK_EXT_debug_utils".as_ptr(), c"VK_KHR_surface".as_ptr()];
        let required = [ash::khr::surface::NAME, ash::khr::wayland_surface::NAME];
        // SAFETY: Two live names, followed by a separate empty Vulkan list.
        unsafe {
            let names = extend_names(core.as_ptr(), 2, &required).unwrap();
            assert_eq!(&names[..2], &core);
            assert_eq!(names.len(), 3);
            assert_eq!(CStr::from_ptr(names[2]), required[1]);
            let names = extend_names(ptr::null(), 0, &[ash::khr::swapchain::NAME]).unwrap();
            assert_eq!(names.len(), 1);
            assert_eq!(CStr::from_ptr(names[0]), ash::khr::swapchain::NAME);
        }
    }
}
