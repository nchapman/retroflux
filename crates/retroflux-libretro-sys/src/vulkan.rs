//! Handwritten libretro_vulkan.h v5 interface (libretro-common
//! ae22debd425c33fe355ac2e51d9a140d7e8b3fa6). See docs/clean-room.md.
//! These declarations describe a live, fully populated host interface.

use ash::vk;
use std::ffi::c_void;

#[repr(C)]
pub struct Image<'a> {
    pub view: vk::ImageView,
    pub layout: vk::ImageLayout,
    pub info: vk::ImageViewCreateInfo<'a>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Interface {
    pub kind: u32,
    pub version: u32,
    pub handle: *mut c_void,
    pub instance: vk::Instance,
    pub gpu: vk::PhysicalDevice,
    pub device: vk::Device,
    pub device_proc: vk::PFN_vkGetDeviceProcAddr,
    pub instance_proc: vk::PFN_vkGetInstanceProcAddr,
    pub queue: vk::Queue,
    pub family: u32,
    pub set_image:
        unsafe extern "C" fn(*mut c_void, *const Image<'_>, u32, *const vk::Semaphore, u32),
    pub get_sync_index: unsafe extern "C" fn(*mut c_void) -> u32,
    pub get_sync_index_mask: unsafe extern "C" fn(*mut c_void) -> u32,
    pub set_command_buffers: unsafe extern "C" fn(*mut c_void, u32, *const vk::CommandBuffer),
    pub wait_sync_index: unsafe extern "C" fn(*mut c_void),
    pub lock_queue: unsafe extern "C" fn(*mut c_void),
    pub unlock_queue: unsafe extern "C" fn(*mut c_void),
    pub set_signal_semaphore: unsafe extern "C" fn(*mut c_void, vk::Semaphore),
}
