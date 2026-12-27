//! Vulkan 1.0 graphics queue, top-down RGBA8 output. The host owns the device,
//! waits for sync slots and submits the final picture. Renderers record into a borrowed
//! primary command buffer, outside a render pass on entry and return. They must
//! draw the entire image, synchronize their own draws and return the image in
//! `COLOR_ATTACHMENT_OPTIMAL`. Only use raw commands in the owning thread's
//! hooks. Never submit or reset the buffer, destroy host resources, or access
//! borrowed handles after their lease. A cached framebuffer may only be used
//! with the same [`VkFrame::target_id`]. Use [`VkContext::submit`] for
//! independent work with renderer-owned command buffers before presentation.

use std::{collections::BTreeMap, marker::PhantomData, rc::Rc};

pub use ash;
use ash::{Device, Instance, vk};
use retroflux_core::graphics::{Api, Backend, Generation, GraphicsError, VkRequirements};

use crate::Acceleration;

/// Classify the selected physical device, not the presentation surface.
pub fn acceleration(properties: &vk::PhysicalDeviceProperties) -> Acceleration {
    use vk::PhysicalDeviceType as Type;

    if properties.device_type == Type::CPU {
        return Acceleration::Software;
    }
    let Ok(name) = properties.device_name_as_c_str() else {
        return Acceleration::Unknown;
    };
    if Acceleration::from_renderer_name(&name.to_string_lossy()) == Acceleration::Software {
        return Acceleration::Software;
    }
    match properties.device_type {
        Type::INTEGRATED_GPU | Type::DISCRETE_GPU => Acceleration::Hardware,
        _ => Acceleration::Unknown,
    }
}

#[test]
fn software_evidence_overrides_gpu_type() {
    use vk::PhysicalDeviceType as Type;

    let properties = vk::PhysicalDeviceProperties::default();
    for kind in [Type::INTEGRATED_GPU, Type::DISCRETE_GPU] {
        let gpu = properties.device_type(kind);
        assert_eq!(acceleration(&gpu), Acceleration::Hardware);
        for name in [c"llvmpipe", c"Lavapipe", c"softpipe", c"SwiftShader"] {
            assert_eq!(
                acceleration(&gpu.device_name(name).unwrap()),
                Acceleration::Software
            );
        }
    }
    let cpu = properties
        .device_type(Type::CPU)
        .device_name(c"Apple M2")
        .unwrap();
    assert_eq!(acceleration(&cpu), Acceleration::Software);
    for kind in [Type::OTHER, Type::VIRTUAL_GPU] {
        assert_eq!(
            acceleration(&properties.device_type(kind)),
            Acceleration::Unknown
        );
    }
}

pub const FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;

/// Host handoff, valid only until the slot is reacquired or released. Submit
/// once on the graphics queue before sampling or copying the image, whose final
/// layout is `SHADER_READ_ONLY_OPTIMAL`. The context retains ownership.
#[derive(Clone, Copy)]
pub struct OutputImage {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub command: vk::CommandBuffer,
    pub format: vk::Format,
}

type Submit = dyn Fn(&Device, &[vk::SubmitInfo<'_>], vk::Fence) -> Result<(), vk::Result>;

fn supports(family: &vk::QueueFamilyProperties, requirements: VkRequirements) -> bool {
    let mut required = vk::QueueFlags::GRAPHICS;
    if requirements.compute {
        required |= vk::QueueFlags::COMPUTE;
    }
    family.queue_count > 0 && family.queue_flags.contains(required)
}

#[cfg(test)]
#[test]
fn compute_requires_a_combined_family_with_a_live_queue() {
    let mut family = vk::QueueFamilyProperties {
        queue_flags: vk::QueueFlags::GRAPHICS,
        queue_count: 1,
        ..Default::default()
    };
    assert!(supports(&family, VkRequirements::GRAPHICS));
    assert!(!supports(&family, VkRequirements::GRAPHICS_COMPUTE));
    family.queue_flags = vk::QueueFlags::COMPUTE;
    assert!(!supports(&family, VkRequirements::GRAPHICS_COMPUTE));
    family.queue_flags |= vk::QueueFlags::GRAPHICS;
    assert!(supports(&family, VkRequirements::GRAPHICS_COMPUTE));
    family.queue_count = 0;
    assert!(!supports(&family, VkRequirements::GRAPHICS_COMPUTE));
}

/// One borrowed device generation. Dropping it abandons handles without making
/// driver calls; use [`Self::release`] for orderly teardown.
pub struct VkContext {
    instance: Instance,
    physical: vk::PhysicalDevice,
    device: Device,
    family: u32,
    submit: Box<Submit>,
    slots: BTreeMap<u32, Slot>,
    recording: Option<u32>,
    replaced: Option<Slot>,
    _owner: PhantomData<Rc<()>>,
}

impl VkContext {
    /// # Safety
    /// Supply matching live Vulkan objects and an enabled graphics queue family.
    /// `submit` must serialize a synchronous vkQueueSubmit with all other
    /// access to the presentation queue, releasing the queue before returning.
    /// Keep the device, instance and dispatch tables valid for all calls including
    /// renderer teardown. Never replace the context under a live renderer, or
    /// destroy the renderer while submissions (including intermediate work)
    /// are pending. On revocation abandon the entire driver instead.
    pub unsafe fn new(
        instance: Instance,
        physical: vk::PhysicalDevice,
        device: Device,
        family: u32,
        requirements: VkRequirements,
        submit: impl Fn(&Device, &[vk::SubmitInfo<'_>], vk::Fence) -> Result<(), vk::Result> + 'static,
    ) -> Result<Self, GraphicsError> {
        // SAFETY: the physical device belongs to this live instance.
        let families = unsafe { instance.get_physical_device_queue_family_properties(physical) };
        if !families
            .get(family as usize)
            .is_some_and(|f| supports(f, requirements))
        {
            return Err(
                format!("Vulkan queue family {family} does not meet {requirements:?}").into(),
            );
        }
        Ok(Self {
            instance,
            physical,
            device,
            family,
            submit: Box::new(submit),
            slots: BTreeMap::new(),
            recording: None,
            replaced: None,
            _owner: PhantomData,
        })
    }

    /// Submit intermediate work on the host's graphics queue without presenting.
    /// The queue lock covers only submission, never a subsequent fence wait.
    ///
    /// # Safety
    /// Call only during an intermediate renderer visit. Meet vkQueueSubmit's
    /// requirements, use only renderer-owned resources, and keep them alive
    /// until retired. Synchronize dependencies (including with the final draw)
    /// yourself. Never submit a borrowed [`VkFrame`] command buffer.
    pub unsafe fn submit(
        &self,
        submissions: &[vk::SubmitInfo<'_>],
        fence: vk::Fence,
    ) -> Result<(), vk::Result> {
        (self.submit)(&self.device, submissions, fence)
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    pub fn instance(&self) -> &Instance {
        &self.instance
    }

    pub fn physical(&self) -> vk::PhysicalDevice {
        self.physical
    }

    /// Query this generation's physical device without acquiring a frame.
    pub fn acceleration(&self) -> Acceleration {
        // SAFETY: `new` requires this instance and physical device to stay live.
        let properties = unsafe { self.instance.get_physical_device_properties(self.physical) };
        acceleration(&properties)
    }

    pub fn family(&self) -> u32 {
        self.family
    }

    /// The host must retire cached readers before replacing a slot's image.
    pub fn slot_extent(&self, slot: u32) -> Option<(u32, u32)> {
        self.slots.get(&slot).map(|target| target.extent)
    }

    /// Acquire one of the host's sync slots. Previous contents are undefined.
    /// Call `discard` if recording or completion fails.
    ///
    /// # Safety
    /// Retire this index's commands. Additional frontend reads must be ordered
    /// before color output on the same queue, and complete before a resize
    /// can free the image. No other thread may access the slot during recording.
    pub unsafe fn begin(&mut self, slot: u32, extent: (u32, u32)) -> Result<(), GraphicsError> {
        if self.recording.is_some() {
            return Err("Vulkan frame already recording".into());
        }
        if self.slot_extent(slot) != Some(extent) {
            let replacement = Slot::new(self, extent)?;
            // The last published image can still be requested if the guest
            // fails or the host discards this draw before handoff.
            self.replaced = self.slots.insert(slot, replacement);
        }
        self.recording = Some(slot);
        let target = &self.slots[&slot];
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        // SAFETY: Only this retired slot uses its pool. Reset also discards any
        // incomplete recording left by a failed render or end.
        unsafe {
            self.device
                .reset_command_pool(target.pool, vk::CommandPoolResetFlags::empty())?;
            self.device
                .begin_command_buffer(target.output.command, &begin)?;
        }
        target.transition(
            &self.device,
            vk::PipelineStageFlags::FRAGMENT_SHADER | vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            vk::ImageMemoryBarrier::default()
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .dst_access_mask(
                    vk::AccessFlags::COLOR_ATTACHMENT_READ
                        | vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                ),
        );
        Ok(())
    }

    /// Complete recording without submitting. The barrier covers color writes
    /// followed by fragment sampling or transfer reads on the same queue.
    pub fn end(&mut self) -> Result<OutputImage, GraphicsError> {
        let slot = self.recording.ok_or("no Vulkan frame recording")?;
        let target = &self.slots[&slot];
        target.transition(
            &self.device,
            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            vk::PipelineStageFlags::FRAGMENT_SHADER | vk::PipelineStageFlags::TRANSFER,
            vk::ImageMemoryBarrier::default()
                .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .src_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
                .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::TRANSFER_READ),
        );
        // SAFETY: Recording started in begin; renderer returned outside a render pass.
        unsafe { self.device.end_command_buffer(target.output.command)? };
        self.recording = None;
        if let Some(old) = self.replaced.take() {
            old.release(&self.device);
        }
        Ok(target.output)
    }

    /// Roll back an unpublished resize. An unchanged slot's command buffer
    /// will be reset on its next acquisition.
    pub fn discard(&mut self) {
        if let (Some(slot), Some(old)) = (self.recording.take(), self.replaced.take()) {
            let unpublished = self.slots.insert(slot, old).expect("recording slot");
            unpublished.release(&self.device);
        }
    }

    /// # Safety
    /// Retire all work and stop using all outputs first. Call with the original
    /// device still valid, immediately before destroying the renderer.
    pub unsafe fn release(&mut self) {
        self.discard();
        for slot in std::mem::take(&mut self.slots).into_values() {
            slot.release(&self.device);
        }
    }
}

impl Backend for VkContext {
    type Requirements = VkRequirements;
    type Frame<'a> = VkFrame<'a>;

    fn api(requirements: VkRequirements) -> Api {
        Api::Vulkan(requirements)
    }

    fn frame(&self, extent: (u32, u32), invalidated: bool) -> VkFrame<'_> {
        let slot = self.recording.expect("Vulkan frame outside begin/end");
        let target = &self.slots[&slot];
        assert_eq!(
            target.extent, extent,
            "Vulkan frame extent changed during recording"
        );
        VkFrame {
            context: self,
            slot,
            target,
            invalidated,
        }
    }
}

/// Borrowed only on the renderer's thread.
///
/// ```compile_fail
/// use retroflux_graphics::vulkan::VkFrame;
/// fn send(frame: VkFrame<'_>) {
///     std::thread::scope(|s| { s.spawn(move || drop(frame)); });
/// }
/// ```
/// ```compile_fail
/// use retroflux_graphics::vulkan::VkFrame;
/// fn retain(frame: VkFrame<'_>) -> VkFrame<'static> { frame }
/// ```
pub struct VkFrame<'a> {
    context: &'a VkContext,
    slot: u32,
    target: &'a Slot,
    invalidated: bool,
}

impl VkFrame<'_> {
    pub fn device(&self) -> &Device {
        self.context.device()
    }

    pub fn image(&self) -> vk::Image {
        self.target.output.image
    }

    pub fn view(&self) -> vk::ImageView {
        self.target.output.view
    }

    pub fn command(&self) -> vk::CommandBuffer {
        self.target.output.command
    }

    pub fn extent(&self) -> (u32, u32) {
        self.target.extent
    }

    pub fn invalidated(&self) -> bool {
        self.invalidated
    }

    pub fn slot(&self) -> u32 {
        self.slot
    }

    /// Key for slot-local framebuffer caches. Changes when the image is
    /// replaced, even if the driver recycles the same raw handle.
    pub fn target_id(&self) -> Generation {
        self.target.id
    }
}

struct Slot {
    id: Generation,
    extent: (u32, u32),
    output: OutputImage,
    memory: vk::DeviceMemory,
    pool: vk::CommandPool,
}

fn color_range() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .level_count(1)
        .layer_count(1)
}

impl Slot {
    fn new(context: &VkContext, extent: (u32, u32)) -> Result<Self, GraphicsError> {
        let mut slot = Self {
            id: Generation::new(),
            extent,
            output: OutputImage {
                image: vk::Image::null(),
                view: vk::ImageView::null(),
                command: vk::CommandBuffer::null(),
                format: FORMAT,
            },
            memory: vk::DeviceMemory::null(),
            pool: vk::CommandPool::null(),
        };
        if let Err(error) = slot.allocate(context) {
            slot.release(&context.device);
            return Err(error);
        }
        Ok(slot)
    }

    fn allocate(&mut self, context: &VkContext) -> Result<(), GraphicsError> {
        let device = &context.device;
        let (width, height) = self.extent;
        // Mutable format lets frontends create a compatible sRGB view.
        let info = vk::ImageCreateInfo::default()
            .flags(vk::ImageCreateFlags::MUTABLE_FORMAT)
            .image_type(vk::ImageType::TYPE_2D)
            .format(FORMAT)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .usage(
                vk::ImageUsageFlags::COLOR_ATTACHMENT
                    | vk::ImageUsageFlags::SAMPLED
                    | vk::ImageUsageFlags::TRANSFER_SRC
                    | vk::ImageUsageFlags::TRANSFER_DST,
            );
        // SAFETY: Context objects match. Check format and extent limits before
        // creating a single-level image; bind a compatible allocation at offset
        // zero. Each successful allocation is recorded before the next call.
        unsafe {
            let props = context
                .instance
                .get_physical_device_image_format_properties(
                    context.physical,
                    FORMAT,
                    info.image_type,
                    info.tiling,
                    info.usage,
                    info.flags,
                )?;
            let limits = context
                .instance
                .get_physical_device_properties(context.physical)
                .limits;
            if width == 0
                || height == 0
                || width > props.max_extent.width.min(limits.max_framebuffer_width)
                || height > props.max_extent.height.min(limits.max_framebuffer_height)
            {
                return Err(
                    format!("unsupported Vulkan framebuffer extent {width}x{height}").into(),
                );
            }
            self.output.image = device.create_image(&info, None)?;
            let req = device.get_image_memory_requirements(self.output.image);
            let memory = context
                .instance
                .get_physical_device_memory_properties(context.physical);
            let index = memory.memory_types[..memory.memory_type_count as usize]
                .iter()
                .enumerate()
                .find(|(i, ty)| {
                    req.memory_type_bits & (1 << i) != 0
                        && ty
                            .property_flags
                            .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                })
                .ok_or("no device-local Vulkan output memory")?
                .0;
            let alloc = vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(index as u32);
            self.memory = device.allocate_memory(&alloc, None)?;
            device.bind_image_memory(self.output.image, self.memory, 0)?;
            let view = vk::ImageViewCreateInfo::default()
                .image(self.output.image)
                .view_type(vk::ImageViewType::TYPE_2D)
                .format(FORMAT)
                .subresource_range(color_range());
            self.output.view = device.create_image_view(&view, None)?;
            let pool = vk::CommandPoolCreateInfo::default().queue_family_index(context.family);
            self.pool = device.create_command_pool(&pool, None)?;
            let command = vk::CommandBufferAllocateInfo::default()
                .command_pool(self.pool)
                .level(vk::CommandBufferLevel::PRIMARY)
                .command_buffer_count(1);
            self.output.command = device.allocate_command_buffers(&command)?[0];
        }
        Ok(())
    }

    fn transition(
        &self,
        device: &Device,
        src: vk::PipelineStageFlags,
        dst: vk::PipelineStageFlags,
        barrier: vk::ImageMemoryBarrier<'_>,
    ) {
        let barrier = barrier
            .image(self.output.image)
            .subresource_range(color_range())
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
        // SAFETY: This slot is recording outside a render pass. The single color
        // subresource stays on the host graphics queue for the entire frame.
        unsafe {
            device.cmd_pipeline_barrier(
                self.output.command,
                src,
                dst,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[barrier],
            )
        };
    }

    fn release(self, device: &Device) {
        // SAFETY: Slot is retired or never submitted. Null handles are valid
        // on partial creation; the pool owns its command buffer.
        unsafe {
            device.destroy_command_pool(self.pool, None);
            device.destroy_image_view(self.output.view, None);
            device.destroy_image(self.output.image, None);
            device.free_memory(self.memory, None);
        }
    }
}

#[cfg(test)]
mod tests;
