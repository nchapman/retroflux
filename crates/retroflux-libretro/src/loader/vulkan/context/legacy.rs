//! V1 has no device-creation wrapper. Some cores accept the required names
//! but omit them at creation. Apply the same extension policy as v2 when
//! they use our dispatch, without changing the system loader or any layer.
use std::ffi::{CStr, c_char};
use std::sync::Mutex;

use ash::vk;

use super::DeviceRequest;

// vkCreateDevice has no userdata. A single core lease owns the dispatch
// until instance teardown, including calls on a core worker thread.
static ROUTE: Mutex<Option<(DeviceRequest, vk::PhysicalDevice)>> = Mutex::new(None);

pub(super) fn register(request: &DeviceRequest, gpu: vk::PhysicalDevice) -> bool {
    let mut route = ROUTE.lock().unwrap_or_else(|e| e.into_inner());
    if route.is_some() {
        return false;
    }
    *route = Some((request.clone(), gpu));
    true
}

pub(super) fn unregister(instance: vk::Instance) {
    let mut route = ROUTE.lock().unwrap_or_else(|e| e.into_inner());
    if route
        .as_ref()
        .is_some_and(|(request, _)| request.instance.handle() == instance)
    {
        *route = None;
    }
}

pub(super) unsafe extern "system" fn lookup(
    instance: vk::Instance,
    name: *const c_char,
) -> vk::PFN_vkVoidFunction {
    let entry = super::super::ENTRY.as_ref().ok()?;
    // SAFETY: Called with Vulkan's live instance and NUL-terminated name.
    // Only erase the matching vkCreateDevice ABI for this instance.
    unsafe {
        if CStr::from_ptr(name) == c"vkCreateDevice"
            && ROUTE
                .lock()
                .ok()?
                .as_ref()
                .is_some_and(|(request, _)| request.instance.handle() == instance)
        {
            return Some(std::mem::transmute::<
                vk::PFN_vkCreateDevice,
                unsafe extern "system" fn(),
            >(create));
        }
        (entry.static_fn().get_instance_proc_addr)(instance, name)
    }
}

unsafe extern "system" fn create(
    gpu: vk::PhysicalDevice,
    info: *const vk::DeviceCreateInfo<'_>,
    allocator: *const vk::AllocationCallbacks<'_>,
    out: *mut vk::Device,
) -> vk::Result {
    let Some((request, selected)) = ROUTE.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        return vk::Result::ERROR_INITIALIZATION_FAILED;
    };
    // SAFETY: Dispatch is scoped to this live instance. Preserve custom
    // allocators and unrelated auxiliary device requests unchanged.
    unsafe {
        if gpu != selected || !allocator.is_null() {
            return (request.instance.fp_v1_0().create_device)(gpu, info, allocator, out);
        }
        match request.make_device(gpu, &*info) {
            Ok(device) => {
                out.write(device.handle());
                vk::Result::SUCCESS
            }
            Err(error) => error,
        }
    }
}
