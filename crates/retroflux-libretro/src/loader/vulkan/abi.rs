//! Handwritten ABI for the desktop subset of libretro_vulkan.h (libretro-common
//! ae22debd425c33fe355ac2e51d9a140d7e8b3fa6). See docs/clean-room.md.

use std::ffi::{c_char, c_void};

use ash::vk;

// Both libretro enums assign zero to Vulkan. These are not retro_hw_context_type.
pub(super) const VULKAN: u32 = 0;

#[repr(C)]
#[derive(Default)]
pub(super) struct DeviceContext {
    pub gpu: vk::PhysicalDevice,
    pub device: vk::Device,
    pub queue: vk::Queue,
    pub family: u32,
    pub presentation_queue: vk::Queue,
    pub presentation_family: u32,
}

type CreateDevice = unsafe extern "C" fn(
    *mut DeviceContext,
    vk::Instance,
    vk::PhysicalDevice,
    vk::SurfaceKHR,
    vk::PFN_vkGetInstanceProcAddr,
    *const *const c_char,
    u32,
    *const *const c_char,
    u32,
    *const vk::PhysicalDeviceFeatures,
) -> bool;

pub(super) type DestroyDevice = unsafe extern "C" fn();

pub(super) type InstanceWrapper =
    unsafe extern "C" fn(*mut c_void, *const vk::InstanceCreateInfo<'_>) -> vk::Instance;
type CreateInstance = unsafe extern "C" fn(
    vk::PFN_vkGetInstanceProcAddr,
    *const vk::ApplicationInfo<'_>,
    InstanceWrapper,
    *mut c_void,
) -> vk::Instance;

pub(super) type DeviceWrapper = unsafe extern "C" fn(
    vk::PhysicalDevice,
    *mut c_void,
    *const vk::DeviceCreateInfo<'_>,
) -> vk::Device;
type CreateDevice2 = unsafe extern "C" fn(
    *mut DeviceContext,
    vk::Instance,
    vk::PhysicalDevice,
    vk::SurfaceKHR,
    vk::PFN_vkGetInstanceProcAddr,
    DeviceWrapper,
    *mut c_void,
) -> bool;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(super) struct NegotiationV1 {
    pub kind: u32,
    pub version: u32,
    // The raw pointer is borrowed only through device creation. No Rust
    // reference to the application's strings or extension chain escapes.
    pub application: Option<unsafe extern "C" fn() -> *const vk::ApplicationInfo<'static>>,
    pub create_device: Option<CreateDevice>,
    pub destroy_device: Option<DestroyDevice>,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(in crate::loader) struct Negotiation {
    pub(super) base: NegotiationV1,
    pub(super) create_instance: Option<CreateInstance>,
    pub(super) create_device2: Option<CreateDevice2>,
}

impl Negotiation {
    pub unsafe fn read(data: *mut c_void) -> Option<Self> {
        if data.is_null() {
            return None;
        }
        // SAFETY: SET supplies at least the two common u32s (which may have
        // weaker alignment than our pointers). V1 ends after destroy_device;
        // newer versions retain the v2 prefix.
        unsafe {
            match data.cast::<[u32; 2]>().read() {
                [VULKAN, 1] => Some(Self {
                    base: data.cast::<NegotiationV1>().read(),
                    ..Self::default()
                }),
                [VULKAN, version] if version >= 2 => Some(data.cast::<Self>().read()),
                _ => None,
            }
        }
    }
}

pub(super) use retroflux_libretro_sys::vulkan::{Image, Interface};
