//! Exercise the macOS loader path through device creation without loading Vulkan.
use super::{
    Context, DeviceContext, DeviceWrapper, Entry, InstanceWrapper, Negotiation, NegotiationV1,
    application, c_char, c_void, vk,
};
use ash::{
    ext::metal_objects,
    khr::{portability_enumeration, portability_subset},
};
use std::cell::RefCell;
use std::ffi::{CStr, CString};
use vk::Handle;

#[derive(Debug, PartialEq)]
enum Event {
    Instance(vk::InstanceCreateFlags, Vec<CString>),
    Candidate(vk::PhysicalDevice),
    Device(vk::PhysicalDevice, u32, Vec<CString>),
    Cleanup,
    Destroy,
}

thread_local! {
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
}

unsafe fn names(list: *const *const c_char, count: u32) -> Vec<CString> {
    (0..count as usize)
        .map(|i| {
            // SAFETY: The caller lends count NUL-terminated names through creation.
            unsafe { CStr::from_ptr(*list.add(i)).to_owned() }
        })
        .collect()
}

unsafe fn enumerate<T: Copy>(count: *mut u32, out: *mut T, values: &[T]) {
    // SAFETY: Ash queries the count, then supplies space for that same fixed list.
    unsafe {
        if !out.is_null() {
            out.copy_from_nonoverlapping(values.as_ptr(), values.len());
        }
        count.write(values.len() as u32);
    }
}

fn extension(name: &CStr) -> vk::ExtensionProperties {
    vk::ExtensionProperties::default()
        .extension_name(name)
        .unwrap()
}

unsafe extern "system" fn instance_extensions(
    _: *const c_char,
    count: *mut u32,
    out: *mut vk::ExtensionProperties,
) -> vk::Result {
    let extensions = [
        portability_enumeration::NAME,
        ash::khr::get_physical_device_properties2::NAME,
    ]
    .map(extension);
    // SAFETY: Both passes return the same list.
    unsafe { enumerate(count, out, &extensions) };
    vk::Result::SUCCESS
}

unsafe extern "system" fn instance(
    info: *const vk::InstanceCreateInfo<'_>,
    _: *const vk::AllocationCallbacks<'_>,
    out: *mut vk::Instance,
) -> vk::Result {
    // SAFETY: Ash lends the create info and names and provides one output handle.
    unsafe {
        let info = &*info;
        let extensions = names(
            info.pp_enabled_extension_names,
            info.enabled_extension_count,
        );
        EVENTS.with_borrow_mut(|events| events.push(Event::Instance(info.flags, extensions)));
        out.write(vk::Instance::from_raw(11));
    }
    vk::Result::SUCCESS
}

unsafe extern "system" fn devices(
    _: vk::Instance,
    count: *mut u32,
    out: *mut vk::PhysicalDevice,
) -> vk::Result {
    // SAFETY: Both passes return the same list.
    unsafe { enumerate(count, out, &[1, 2].map(vk::PhysicalDevice::from_raw)) };
    vk::Result::SUCCESS
}

unsafe extern "system" fn families(
    gpu: vk::PhysicalDevice,
    count: *mut u32,
    out: *mut vk::QueueFamilyProperties,
) {
    let graphics = vk::QueueFamilyProperties::default()
        .queue_count(1)
        .queue_flags(vk::QueueFlags::GRAPHICS);
    let both = graphics.queue_flags(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE);
    // Only the second device has a nonempty combined queue family.
    let available = both.queue_count(u32::from(gpu.as_raw() == 2));
    // SAFETY: Both passes return the same list for this device.
    unsafe { enumerate(count, out, &[graphics, available]) };
}

unsafe extern "system" fn device_extensions(
    _: vk::PhysicalDevice,
    _: *const c_char,
    count: *mut u32,
    out: *mut vk::ExtensionProperties,
) -> vk::Result {
    let extensions = [metal_objects::NAME, portability_subset::NAME].map(extension);
    // SAFETY: Both passes return the same list.
    unsafe { enumerate(count, out, &extensions) };
    vk::Result::SUCCESS
}

unsafe extern "system" fn device(
    gpu: vk::PhysicalDevice,
    info: *const vk::DeviceCreateInfo<'_>,
    _: *const vk::AllocationCallbacks<'_>,
    _: *mut vk::Device,
) -> vk::Result {
    // SAFETY: The frontend requests one queue family and lends all names for this call.
    unsafe {
        let info = &*info;
        let family = (*info.p_queue_create_infos).queue_family_index;
        let extensions = names(
            info.pp_enabled_extension_names,
            info.enabled_extension_count,
        );
        EVENTS.with_borrow_mut(|events| events.push(Event::Device(gpu, family, extensions)));
    }
    vk::Result::ERROR_INITIALIZATION_FAILED
}

unsafe extern "system" fn destroy(_: vk::Instance, _: *const vk::AllocationCallbacks<'_>) {
    EVENTS.with_borrow_mut(|events| events.push(Event::Destroy));
}

unsafe extern "system" fn lookup(_: vk::Instance, name: *const c_char) -> vk::PFN_vkVoidFunction {
    // SAFETY: Ash supplies a NUL-terminated name. Erase only the matching Vulkan ABI.
    unsafe {
        let address = match CStr::from_ptr(name).to_bytes() {
            b"vkEnumerateInstanceExtensionProperties" => {
                instance_extensions as vk::PFN_vkEnumerateInstanceExtensionProperties
                    as *const c_void
            }
            b"vkCreateInstance" => instance as vk::PFN_vkCreateInstance as *const c_void,
            b"vkEnumeratePhysicalDevices" => {
                devices as vk::PFN_vkEnumeratePhysicalDevices as *const c_void
            }
            b"vkGetPhysicalDeviceQueueFamilyProperties" => {
                families as vk::PFN_vkGetPhysicalDeviceQueueFamilyProperties as *const c_void
            }
            b"vkEnumerateDeviceExtensionProperties" => {
                device_extensions as vk::PFN_vkEnumerateDeviceExtensionProperties as *const c_void
            }
            b"vkCreateDevice" => device as vk::PFN_vkCreateDevice as *const c_void,
            b"vkDestroyInstance" => destroy as vk::PFN_vkDestroyInstance as *const c_void,
            _ => return None,
        };
        std::mem::transmute::<*const c_void, vk::PFN_vkVoidFunction>(address)
    }
}

unsafe extern "C" fn decline(
    _: *mut DeviceContext,
    _: vk::Instance,
    gpu: vk::PhysicalDevice,
    _: vk::SurfaceKHR,
    _: vk::PFN_vkGetInstanceProcAddr,
    _: DeviceWrapper,
    _: *mut c_void,
) -> bool {
    EVENTS.with_borrow_mut(|events| events.push(Event::Candidate(gpu)));
    false
}

unsafe extern "C" fn cleanup() {
    EVENTS.with_borrow_mut(|events| events.push(Event::Cleanup));
}

fn entry() -> Entry {
    // SAFETY: Only the static fake entry points above see these handles.
    unsafe {
        Entry::from_static_fn(ash::StaticFn {
            get_instance_proc_addr: lookup,
        })
    }
}

fn hooks() -> Negotiation {
    Negotiation {
        base: NegotiationV1 {
            version: 2,
            application: Some(application),
            destroy_device: Some(cleanup),
            ..Default::default()
        },
        create_device2: Some(decline),
        ..Default::default()
    }
}

#[test]
fn declined_device_negotiation_keeps_portability_on_frontend_retry() {
    let error = Context::new(&entry(), hooks(), false)
        .err()
        .expect("device creation must fail");
    assert!(error.starts_with("creating Vulkan device:"), "{error}");
    let gpu = vk::PhysicalDevice::from_raw(2);
    let subset = portability_subset::NAME.to_owned();
    assert_eq!(
        EVENTS.take(),
        [
            Event::Instance(
                vk::InstanceCreateFlags::ENUMERATE_PORTABILITY_KHR,
                vec![
                    ash::khr::get_physical_device_properties2::NAME.to_owned(),
                    portability_enumeration::NAME.to_owned()
                ]
            ),
            Event::Candidate(gpu),
            Event::Candidate(vk::PhysicalDevice::null()),
            #[cfg(feature = "gpu")]
            Event::Device(gpu, 1, vec![subset.clone(), metal_objects::NAME.to_owned()]),
            Event::Device(gpu, 1, vec![subset]),
            Event::Destroy,
        ]
    );
}

#[test]
fn null_device_after_wrapped_instance_creation_releases_core_before_instance() {
    unsafe extern "C" fn wrapped(
        _: vk::PFN_vkGetInstanceProcAddr,
        app: *const vk::ApplicationInfo<'_>,
        wrapper: InstanceWrapper,
        opaque: *mut c_void,
    ) -> vk::Instance {
        let names = [
            ash::ext::debug_utils::NAME.as_ptr(),
            portability_enumeration::NAME.as_ptr(),
        ];
        // SAFETY: Forward the synchronous callback's application and opaque pointer.
        unsafe {
            let info = vk::InstanceCreateInfo::default()
                .application_info(&*app)
                .enabled_extension_names(&names);
            wrapper(opaque, &info)
        }
    }

    unsafe extern "C" fn accept_without_device(
        _: *mut DeviceContext,
        _: vk::Instance,
        _: vk::PhysicalDevice,
        _: vk::SurfaceKHR,
        _: vk::PFN_vkGetInstanceProcAddr,
        _: DeviceWrapper,
        _: *mut c_void,
    ) -> bool {
        true
    }

    let hooks = Negotiation {
        create_instance: Some(wrapped),
        create_device2: Some(accept_without_device),
        ..hooks()
    };
    assert_eq!(
        Context::new(&entry(), hooks, false).err().as_deref(),
        Some("core supplied a null Vulkan device")
    );
    assert_eq!(
        EVENTS.take(),
        [
            Event::Instance(
                vk::InstanceCreateFlags::ENUMERATE_PORTABILITY_KHR,
                vec![
                    ash::ext::debug_utils::NAME.to_owned(),
                    portability_enumeration::NAME.to_owned(),
                    ash::khr::get_physical_device_properties2::NAME.to_owned(),
                ]
            ),
            Event::Cleanup,
            Event::Destroy,
        ]
    );
}
