use std::{cell::Cell, ptr};

use super::*;
use vk::{
    AccessFlags as Access, Handle, ImageLayout as Layout, ObjectType, PipelineStageFlags as Stage,
};

// One synchronous driver per test thread. Record observations and assert only
// on the Rust side of the ABI. Each target's handles share a serial by type.
thread_local! {
    static SERIAL: Cell<u64> = const { Cell::new(0) };
    static RELEASED: Cell<Vec<(ObjectType, u64)>> = const { Cell::new(Vec::new()) };
    static BARRIERS: Cell<Vec<Barrier>> = const { Cell::new(Vec::new()) };
    static RESETS: Cell<Vec<u64>> = const { Cell::new(Vec::new()) };
    static FAIL_END: Cell<bool> = const { Cell::new(false) };
    static FAIL_COMMAND: Cell<bool> = const { Cell::new(false) };
}

#[derive(Debug, PartialEq)]
struct Barrier {
    command: vk::CommandBuffer,
    image: vk::Image,
    from: (Stage, Layout, Access),
    to: (Stage, Layout, Access),
}

unsafe extern "system" fn families(
    _: vk::PhysicalDevice,
    count: *mut u32,
    out: *mut vk::QueueFamilyProperties,
) {
    // SAFETY: ash queries the count first, then provides space for one family.
    unsafe {
        if !out.is_null() {
            out.write(
                vk::QueueFamilyProperties::default()
                    .queue_count(1)
                    .queue_flags(vk::QueueFlags::GRAPHICS),
            );
        }
        count.write(1);
    }
}

unsafe extern "system" fn properties(
    _: vk::PhysicalDevice,
    out: *mut vk::PhysicalDeviceProperties,
) {
    let mut props =
        vk::PhysicalDeviceProperties::default().device_type(vk::PhysicalDeviceType::DISCRETE_GPU);
    props.limits.max_framebuffer_width = 1024;
    props.limits.max_framebuffer_height = 1024;
    // SAFETY: ash supplies uninitialized storage for one result.
    unsafe { out.write(props) };
}

unsafe extern "system" fn format_properties(
    _: vk::PhysicalDevice,
    _: vk::Format,
    _: vk::ImageType,
    _: vk::ImageTiling,
    _: vk::ImageUsageFlags,
    _: vk::ImageCreateFlags,
    out: *mut vk::ImageFormatProperties,
) -> vk::Result {
    let extent = vk::Extent3D {
        width: 2048,
        height: 512,
        depth: 1,
    };
    // SAFETY: ash supplies uninitialized storage for one result.
    unsafe { out.write(vk::ImageFormatProperties::default().max_extent(extent)) };
    vk::Result::SUCCESS
}

unsafe extern "system" fn memory_properties(
    _: vk::PhysicalDevice,
    out: *mut vk::PhysicalDeviceMemoryProperties,
) {
    let mut memory = vk::PhysicalDeviceMemoryProperties {
        memory_type_count: 1,
        ..Default::default()
    };
    memory.memory_types[0].property_flags = vk::MemoryPropertyFlags::DEVICE_LOCAL;
    // SAFETY: ash supplies uninitialized storage for one result.
    unsafe { out.write(memory) };
}

unsafe extern "system" fn requirements(
    _: vk::Device,
    _: vk::Image,
    out: *mut vk::MemoryRequirements,
) {
    // SAFETY: ash supplies uninitialized storage for one result.
    unsafe {
        out.write(
            vk::MemoryRequirements::default()
                .size(1 << 21)
                .alignment(1)
                .memory_type_bits(1),
        )
    };
}

macro_rules! allocator {
    ($name:ident, $info:ident, $handle:ident) => {
        unsafe extern "system" fn $name(
            _: vk::Device,
            _: *const vk::$info<'_>,
            _: *const vk::AllocationCallbacks<'_>,
            out: *mut vk::$handle,
        ) -> vk::Result {
            if vk::$handle::TYPE == ObjectType::IMAGE {
                SERIAL.set(SERIAL.get().wrapping_add(1));
            }
            // SAFETY: each ash create/allocate wrapper requests one handle.
            unsafe { out.write(vk::$handle::from_raw(SERIAL.get())) };
            vk::Result::SUCCESS
        }
    };
}
allocator!(image, ImageCreateInfo, Image);
allocator!(view, ImageViewCreateInfo, ImageView);
allocator!(pool, CommandPoolCreateInfo, CommandPool);
allocator!(memory, MemoryAllocateInfo, DeviceMemory);

unsafe extern "system" fn destroy<H: Handle>(
    _: vk::Device,
    handle: H,
    _: *const vk::AllocationCallbacks<'_>,
) {
    let raw = handle.as_raw();
    if raw != 0 {
        let mut released = RELEASED.take();
        released.push((H::TYPE, raw));
        RELEASED.set(released);
    }
}

unsafe extern "system" fn bind(
    _: vk::Device,
    _: vk::Image,
    _: vk::DeviceMemory,
    _: vk::DeviceSize,
) -> vk::Result {
    vk::Result::SUCCESS
}

unsafe extern "system" fn commands(
    _: vk::Device,
    info: *const vk::CommandBufferAllocateInfo<'_>,
    out: *mut vk::CommandBuffer,
) -> vk::Result {
    // SAFETY: ash provides the allocation info and space for its requested count.
    unsafe {
        if (*info).command_buffer_count != 1 || FAIL_COMMAND.replace(false) {
            return vk::Result::ERROR_OUT_OF_DEVICE_MEMORY;
        }
        out.write(vk::CommandBuffer::from_raw((*info).command_pool.as_raw()));
    }
    vk::Result::SUCCESS
}

unsafe extern "system" fn reset(
    _: vk::Device,
    pool: vk::CommandPool,
    _: vk::CommandPoolResetFlags,
) -> vk::Result {
    let mut resets = RESETS.take();
    resets.push(pool.as_raw());
    RESETS.set(resets);
    vk::Result::SUCCESS
}

unsafe extern "system" fn begin(
    _: vk::CommandBuffer,
    _: *const vk::CommandBufferBeginInfo<'_>,
) -> vk::Result {
    vk::Result::SUCCESS
}

unsafe extern "system" fn end(_: vk::CommandBuffer) -> vk::Result {
    if FAIL_END.replace(false) {
        vk::Result::ERROR_OUT_OF_HOST_MEMORY
    } else {
        vk::Result::SUCCESS
    }
}

unsafe extern "system" fn barrier(
    command: vk::CommandBuffer,
    src: Stage,
    dst: Stage,
    _: vk::DependencyFlags,
    _: u32,
    _: *const vk::MemoryBarrier<'_>,
    _: u32,
    _: *const vk::BufferMemoryBarrier<'_>,
    count: u32,
    images: *const vk::ImageMemoryBarrier<'_>,
) {
    if count == 1 {
        // SAFETY: ash passes the pointer and length of a live slice.
        let b = unsafe { &*images };
        let mut barriers = BARRIERS.take();
        barriers.push(Barrier {
            command,
            image: b.image,
            from: (src, b.old_layout, b.src_access_mask),
            to: (dst, b.new_layout, b.dst_access_mask),
        });
        BARRIERS.set(barriers);
    }
}

fn context() -> VkContext {
    SERIAL.set(0);
    RESETS.take();
    RELEASED.take();
    BARRIERS.take();
    FAIL_END.set(false);
    FAIL_COMMAND.set(false);
    let instance = Instance::from_parts_1_3(
        vk::Instance::from_raw(1),
        ash::InstanceFnV1_0 {
            get_physical_device_queue_family_properties: families,
            get_physical_device_properties: properties,
            get_physical_device_image_format_properties: format_properties,
            get_physical_device_memory_properties: memory_properties,
            ..ash::InstanceFnV1_0::load(|_| ptr::null())
        },
        ash::InstanceFnV1_1::load(|_| ptr::null()),
        ash::InstanceFnV1_3::load(|_| ptr::null()),
    );
    let device = Device::from_parts_1_3(
        vk::Device::from_raw(2),
        ash::DeviceFnV1_0 {
            create_image: image,
            create_image_view: view,
            create_command_pool: pool,
            allocate_memory: memory,
            get_image_memory_requirements: requirements,
            bind_image_memory: bind,
            allocate_command_buffers: commands,
            reset_command_pool: reset,
            begin_command_buffer: begin,
            end_command_buffer: end,
            cmd_pipeline_barrier: barrier,
            destroy_command_pool: destroy,
            destroy_image_view: destroy,
            destroy_image: destroy,
            free_memory: destroy,
            ..ash::DeviceFnV1_0::load(|_| ptr::null())
        },
        ash::DeviceFnV1_1::load(|_| ptr::null()),
        ash::DeviceFnV1_2::load(|_| ptr::null()),
        ash::DeviceFnV1_3::load(|_| ptr::null()),
    );
    // SAFETY: Only these typed tables see the fake handles. No real loader,
    // queue or asynchronous work exists; the host rejects intermediate work.
    unsafe {
        VkContext::new(
            instance,
            vk::PhysicalDevice::from_raw(3),
            device,
            0,
            VkRequirements::GRAPHICS,
            |device, submissions, fence| {
                assert_eq!(device.handle().as_raw(), 2);
                assert_eq!(submissions.len(), 1);
                assert_eq!(fence.as_raw(), 42);
                Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY)
            },
        )
        .unwrap()
    }
}

fn released(serial: u64) {
    assert_eq!(
        RELEASED.take(),
        [
            ObjectType::COMMAND_POOL,
            ObjectType::IMAGE_VIEW,
            ObjectType::IMAGE,
            ObjectType::DEVICE_MEMORY
        ]
        .map(|kind| (kind, serial))
    );
}

const SIZE: (u32, u32) = (320, 240);
const LARGE: (u32, u32) = (640, 480);

#[test]
fn recording_transitions_the_borrowed_target_and_returns_it_without_submitting() {
    let mut ctx = context();
    assert_eq!(ctx.acceleration(), Acceleration::Hardware);
    assert!(ctx.end().is_err());
    // SAFETY: Empty intermediate submission with a fake renderer-owned fence.
    let result = unsafe { ctx.submit(&[vk::SubmitInfo::default()], vk::Fence::from_raw(42)) };
    assert_eq!(result, Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY));
    // SAFETY: Both slots are idle and exclusively owned by this thread.
    unsafe {
        ctx.begin(7, SIZE).unwrap();
        assert!(ctx.begin(8, SIZE).is_err());
    }
    let frame = ctx.frame(SIZE, true);
    assert_eq!(
        (frame.slot(), frame.extent(), frame.invalidated()),
        (7, SIZE, true)
    );
    let (image, view, command) = (frame.image(), frame.view(), frame.command());
    let output = ctx.end().unwrap();
    assert_eq!(
        (output.image, output.view, output.command, output.format),
        (image, view, command, FORMAT)
    );
    let readers = Stage::FRAGMENT_SHADER | Stage::TRANSFER;
    let draw = Stage::COLOR_ATTACHMENT_OUTPUT;
    let color = Layout::COLOR_ATTACHMENT_OPTIMAL;
    assert_eq!(
        BARRIERS.take(),
        [
            Barrier {
                command,
                image,
                from: (readers, Layout::UNDEFINED, Access::empty()),
                to: (
                    draw,
                    color,
                    Access::COLOR_ATTACHMENT_READ | Access::COLOR_ATTACHMENT_WRITE
                )
            },
            Barrier {
                command,
                image,
                from: (draw, color, Access::COLOR_ATTACHMENT_WRITE),
                to: (
                    readers,
                    Layout::SHADER_READ_ONLY_OPTIMAL,
                    Access::SHADER_READ | Access::TRANSFER_READ
                )
            },
        ]
    );
    drop(ctx);
    assert!(
        RELEASED.take().is_empty(),
        "abandonment must not touch the driver"
    );
}

#[test]
fn resize_keeps_the_published_target_until_successful_handoff() {
    let mut ctx = context();
    // SAFETY: No submissions or readers; the test exclusively owns this slot.
    unsafe {
        ctx.begin(0, SIZE).unwrap();
        let original = ctx.frame(SIZE, false).target_id();
        let first = ctx.end().unwrap().image.as_raw();
        ctx.begin(0, LARGE).unwrap();
        assert!(RELEASED.take().is_empty());
        FAIL_END.set(true);
        assert!(ctx.end().is_err());
        ctx.discard();
        released(2);
        assert_eq!(ctx.slot_extent(0), Some(SIZE));
        ctx.begin(0, SIZE).unwrap();
        assert_eq!(ctx.frame(SIZE, false).target_id(), original);
        assert_eq!(ctx.end().unwrap().image.as_raw(), first);
        assert_eq!(RESETS.take(), [1, 2, 1]);
        ctx.begin(0, LARGE).unwrap();
        assert_ne!(ctx.frame(LARGE, false).target_id(), original);
        assert!(RELEASED.take().is_empty());
        ctx.end().unwrap();
        released(1);
        assert_eq!(ctx.slot_extent(0), Some(LARGE));
        ctx.release();
        released(3);
        assert_eq!(ctx.slot_extent(0), None);
    }
}

#[test]
fn rejected_extents_and_partial_allocation_leave_the_previous_slot_intact() {
    let mut ctx = context();
    // SAFETY: No submissions or readers; the test exclusively owns this slot.
    unsafe {
        ctx.begin(0, SIZE).unwrap();
        ctx.end().unwrap();
        for extent in [(0, 1), (1, 0), (1025, 1), (1, 513)] {
            assert!(ctx.begin(0, extent).is_err());
            assert_eq!(ctx.slot_extent(0), Some(SIZE));
        }
        assert_eq!(SERIAL.get(), 1);
        FAIL_COMMAND.set(true);
        assert!(ctx.begin(0, LARGE).is_err());
        released(2);
        assert_eq!(ctx.slot_extent(0), Some(SIZE));
        ctx.release();
        released(1);
    }
}
