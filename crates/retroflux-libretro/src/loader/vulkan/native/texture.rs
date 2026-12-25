//! Single-level device images. A submit slot holds its references until its
//! fence retires, so replacing a frame or menu never requires a queue drain.
use ash::{Device, vk};

use super::{Context, RGBA, Source};

pub(super) struct Texture {
    device: Device,
    memory: vk::DeviceMemory,
    pub source: Source,
    pub extent: vk::Extent2D,
    pub framebuffer: vk::Framebuffer,
}

impl Drop for Texture {
    fn drop(&mut self) {
        // SAFETY: No remaining slot references. Null handles are legal on
        // partial construction; release the dependent objects first.
        unsafe {
            self.device.destroy_framebuffer(self.framebuffer, None);
            self.device.destroy_image_view(self.source.view, None);
            self.device.destroy_image(self.source.image, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

fn allocate(
    ctx: &Context,
    req: vk::MemoryRequirements,
    flags: vk::MemoryPropertyFlags,
) -> Result<vk::DeviceMemory, &'static str> {
    // SAFETY: The requirements and memory types come from this same device.
    unsafe {
        let memory = ctx
            .instance()
            .get_physical_device_memory_properties(ctx.gpu);
        let index = memory.memory_types[..memory.memory_type_count as usize]
            .iter()
            .enumerate()
            .find(|(i, ty)| {
                req.memory_type_bits & (1 << i) != 0 && ty.property_flags.contains(flags)
            })
            .ok_or("missing compatible Vulkan composition memory")?
            .0;
        ctx.device
            .allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(req.size)
                    .memory_type_index(index as u32),
                None,
            )
            .map_err(|_| "allocating Vulkan composition memory")
    }
}

impl Texture {
    pub fn new(
        ctx: &Context,
        extent: vk::Extent2D,
        pass: Option<vk::RenderPass>,
    ) -> Result<Self, &'static str> {
        let device = &ctx.device;
        // SAFETY: Query the device selected by this context.
        let limits = unsafe { ctx.instance().get_physical_device_properties(ctx.gpu) }.limits;
        if extent.width == 0
            || extent.height == 0
            || extent.width > limits.max_image_dimension2_d
            || extent.height > limits.max_image_dimension2_d
            || (pass.is_some()
                && (extent.width
                    > limits
                        .max_framebuffer_width
                        .min(limits.max_viewport_dimensions[0])
                    || extent.height
                        > limits
                            .max_framebuffer_height
                            .min(limits.max_viewport_dimensions[1])))
        {
            return Err("unsupported Vulkan composition dimensions");
        }
        let usage = if pass.is_some() {
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC
        } else {
            vk::ImageUsageFlags::TRANSFER_DST
        };
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .extent(extent.into())
            .format(RGBA)
            .samples(vk::SampleCountFlags::TYPE_1)
            .mip_levels(1)
            .array_layers(1)
            .usage(vk::ImageUsageFlags::SAMPLED | usage);
        // SAFETY: One exclusive color subresource. Publish every allocated
        // handle immediately so Drop covers each subsequent failure.
        unsafe {
            let mut texture = Self {
                device: device.clone(),
                memory: vk::DeviceMemory::null(),
                source: Source {
                    image: device
                        .create_image(&info, None)
                        .map_err(|_| "creating Vulkan composition image")?,
                    view: vk::ImageView::null(),
                    view_type: vk::ImageViewType::TYPE_2D,
                    format: RGBA,
                    layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    components: vk::ComponentMapping::default(),
                    family: ctx.family,
                    range: vk::ImageSubresourceRange::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .level_count(1)
                        .layer_count(1),
                },
                extent,
                framebuffer: vk::Framebuffer::null(),
            };
            let source = &mut texture.source;
            texture.memory = allocate(
                ctx,
                device.get_image_memory_requirements(source.image),
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            )?;
            device
                .bind_image_memory(source.image, texture.memory, 0)
                .map_err(|_| "binding Vulkan composition image")?;
            let view = vk::ImageViewCreateInfo::default()
                .image(source.image)
                .format(RGBA)
                .view_type(source.view_type)
                .subresource_range(source.range);
            source.view = device
                .create_image_view(&view, None)
                .map_err(|_| "creating Vulkan composition view")?;
            if let Some(pass) = pass {
                let attachments = [source.view];
                let fb = vk::FramebufferCreateInfo::default()
                    .render_pass(pass)
                    .attachments(&attachments)
                    .width(extent.width)
                    .height(extent.height)
                    .layers(1);
                texture.framebuffer = device
                    .create_framebuffer(&fb, None)
                    .map_err(|_| "creating Vulkan composition framebuffer")?;
            }
            Ok(texture)
        }
    }
}

pub(super) struct Upload {
    device: Device,
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    size: usize,
}

impl Drop for Upload {
    fn drop(&mut self) {
        // SAFETY: The owning slot has retired and memory is not mapped.
        unsafe {
            self.device.destroy_buffer(self.buffer, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

impl Upload {
    fn new(ctx: &Context, size: usize) -> Result<Self, &'static str> {
        let device = &ctx.device;
        let info = vk::BufferCreateInfo::default()
            .size(size as u64)
            .usage(vk::BufferUsageFlags::TRANSFER_SRC);
        // SAFETY: A dedicated, bounded buffer used by one slot on one queue.
        unsafe {
            let mut upload = Self {
                device: device.clone(),
                buffer: device
                    .create_buffer(&info, None)
                    .map_err(|_| "creating Vulkan overlay buffer")?,
                memory: vk::DeviceMemory::null(),
                size,
            };
            upload.memory = allocate(
                ctx,
                device.get_buffer_memory_requirements(upload.buffer),
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            )?;
            device
                .bind_buffer_memory(upload.buffer, upload.memory, 0)
                .map_err(|_| "binding Vulkan overlay buffer")?;
            Ok(upload)
        }
    }

    /// # Safety
    /// The slot is retired, `cmd` records outside a pass on this device,
    /// and `target` is a live overlay image retained through completion.
    pub unsafe fn record(
        slot: &mut Option<Self>,
        ctx: &Context,
        cmd: vk::CommandBuffer,
        target: &Texture,
        rgba: &[u8],
    ) -> Result<(), &'static str> {
        let extent = target.extent;
        if rgba.len() as u64 != u64::from(extent.width) * u64::from(extent.height) * 4 {
            return Err("invalid Vulkan overlay size");
        }
        if slot.as_ref().is_none_or(|upload| upload.size < rgba.len()) {
            *slot = Some(Self::new(ctx, rgba.len())?);
        }
        let upload = slot.as_ref().unwrap();
        let device = &ctx.device;
        let source = &target.source;
        let transfer = vk::ImageLayout::TRANSFER_DST_OPTIMAL;
        let barrier = vk::ImageMemoryBarrier::default()
            .image(source.image)
            .subresource_range(source.range)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
        let copy = vk::BufferImageCopy::default()
            .image_extent(extent.into())
            .image_subresource(
                vk::ImageSubresourceLayers::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .layer_count(1),
            );
        let fragment = vk::PipelineStageFlags::FRAGMENT_SHADER;
        let stage = vk::PipelineStageFlags::TRANSFER;
        let write = vk::AccessFlags::TRANSFER_WRITE;
        // SAFETY: Host writes to the idle, coherent buffer precede submit.
        // Wait for prior sampling before discarding even on same-size updates,
        // then make the full upload visible to the overlay draw.
        unsafe {
            let mapped = device
                .map_memory(
                    upload.memory,
                    0,
                    rgba.len() as u64,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(|_| "mapping Vulkan overlay buffer")?;
            rgba.as_ptr()
                .copy_to_nonoverlapping(mapped.cast(), rgba.len());
            device.unmap_memory(upload.memory);
            device.cmd_pipeline_barrier(
                cmd,
                fragment | stage,
                stage,
                Default::default(),
                &[],
                &[],
                &[barrier
                    .src_access_mask(write | vk::AccessFlags::SHADER_READ)
                    .new_layout(transfer)
                    .dst_access_mask(write)],
            );
            device.cmd_copy_buffer_to_image(cmd, upload.buffer, source.image, transfer, &[copy]);
            device.cmd_pipeline_barrier(
                cmd,
                stage,
                fragment,
                Default::default(),
                &[],
                &[],
                &[barrier
                    .old_layout(transfer)
                    .new_layout(source.layout)
                    .src_access_mask(write)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)],
            );
        }
        Ok(())
    }
}
