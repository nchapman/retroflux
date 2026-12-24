//! A single color pass: clear to black on load, then clear one column.

use std::collections::BTreeMap;

use retroflux_graphics::vulkan::{
    FORMAT, VkContext, VkFrame,
    ash::{self, vk},
};
use retroflux_sdk::{Generation, GraphicsError, Renderer, VkRequirements};

use super::Bar;

pub(super) struct PulseVk {
    pass: vk::RenderPass,
    probe: Probe,
    buffers: BTreeMap<u32, (Generation, vk::Framebuffer)>,
}

#[derive(Default)]
struct Probe {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    pool: vk::CommandPool,
    fence: vk::Fence,
    pending: bool,
}

impl Probe {
    fn wait(&mut self, device: &ash::Device) -> Result<(), GraphicsError> {
        // SAFETY: This probe has just submitted work to this device with its own fence.
        unsafe { device.wait_for_fences(&[self.fence], true, 10_000_000_000)? };
        self.pending = false;
        Ok(())
    }

    fn run(&mut self, context: &VkContext, word: u32) -> Result<u32, GraphicsError> {
        let device = context.device();
        let info = vk::BufferCreateInfo::default()
            .size(4)
            .usage(vk::BufferUsageFlags::TRANSFER_DST);
        // SAFETY: Private resources on the context's device and queue family.
        // Bind compatible memory at offset zero and record only the four-byte
        // fill. The barrier and fence make its result visible to the CPU.
        unsafe {
            self.buffer = device.create_buffer(&info, None)?;
            let req = device.get_buffer_memory_requirements(self.buffer);
            let props = context
                .instance()
                .get_physical_device_memory_properties(context.physical());
            let flags =
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
            let index = (0..props.memory_type_count)
                .find(|&i| {
                    req.memory_type_bits & (1 << i) != 0
                        && props.memory_types[i as usize]
                            .property_flags
                            .contains(flags)
                })
                .ok_or("no coherent Vulkan probe memory")?;
            let alloc = vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(index);
            self.memory = device.allocate_memory(&alloc, None)?;
            device.bind_buffer_memory(self.buffer, self.memory, 0)?;

            let pool = vk::CommandPoolCreateInfo::default().queue_family_index(context.family());
            self.pool = device.create_command_pool(&pool, None)?;
            let commands = vk::CommandBufferAllocateInfo::default()
                .command_pool(self.pool)
                .level(vk::CommandBufferLevel::PRIMARY)
                .command_buffer_count(1);
            let command = device.allocate_command_buffers(&commands)?[0];
            device.begin_command_buffer(command, &vk::CommandBufferBeginInfo::default())?;
            device.cmd_fill_buffer(command, self.buffer, 0, 4, word);
            let barrier = vk::MemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                .dst_access_mask(vk::AccessFlags::HOST_READ);
            device.cmd_pipeline_barrier(
                command,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                &[barrier],
                &[],
                &[],
            );
            device.end_command_buffer(command)?;
            self.fence = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
            let submit = vk::SubmitInfo::default().command_buffers(std::slice::from_ref(&command));
            context.submit(&[submit], self.fence)?;
            self.pending = true;
            self.wait(device)?;
            let ptr = device.map_memory(self.memory, 0, 4, vk::MemoryMapFlags::empty())?;
            let result = ptr.cast::<u32>().read();
            device.unmap_memory(self.memory);
            Ok(result)
        }
    }

    fn release(self, context: &VkContext) {
        let device = context.device();
        // SAFETY: Never submitted or retired. Null handles are valid on partial
        // creation and destroying the pool frees its command buffer.
        unsafe {
            device.destroy_fence(self.fence, None);
            device.destroy_command_pool(self.pool, None);
            device.destroy_buffer(self.buffer, None);
            device.free_memory(self.memory, None);
        }
    }
}

impl PulseVk {
    pub(super) fn probe(&mut self, context: &VkContext, word: u32) -> Result<u32, GraphicsError> {
        if self.probe.pending {
            return Err("previous Vulkan probe still pending".into());
        }
        let result = self.probe.run(context, word);
        // A failed wait doesn't guarantee retirement. Leave cleanup to destroy.
        if !self.probe.pending {
            std::mem::take(&mut self.probe).release(context);
        }
        result
    }

    fn framebuffer(&mut self, frame: &VkFrame<'_>) -> Result<vk::Framebuffer, GraphicsError> {
        if let Some(&(id, buffer)) = self.buffers.get(&frame.slot())
            && id == frame.target_id()
        {
            return Ok(buffer);
        }
        let (width, height) = frame.extent();
        let views = [frame.view()];
        let info = vk::FramebufferCreateInfo::default()
            .render_pass(self.pass)
            .attachments(&views)
            .width(width)
            .height(height)
            .layers(1);
        // SAFETY: The view matches our pass. The host retired this slot before
        // recording, so a framebuffer referencing its previous view is idle.
        unsafe {
            let buffer = frame.device().create_framebuffer(&info, None)?;
            if let Some((_, old)) = self
                .buffers
                .insert(frame.slot(), (frame.target_id(), buffer))
            {
                frame.device().destroy_framebuffer(old, None);
            }
            Ok(buffer)
        }
    }
}

impl Renderer<VkContext, Bar> for PulseVk {
    const REQUIREMENTS: VkRequirements = VkRequirements::GRAPHICS_COMPUTE;

    fn create(context: &VkContext) -> Result<Self, GraphicsError> {
        let layout = vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL;
        let color = [vk::AttachmentDescription::default()
            .format(FORMAT)
            .samples(vk::SampleCountFlags::TYPE_1)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .initial_layout(layout)
            .final_layout(layout)];
        let target = [vk::AttachmentReference::default()
            .attachment(0)
            .layout(layout)];
        let subpass = [vk::SubpassDescription::default()
            .pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS)
            .color_attachments(&target)];
        let info = vk::RenderPassCreateInfo::default()
            .attachments(&color)
            .subpasses(&subpass);
        // SAFETY: The single subpass references attachment zero in the backend's layout.
        let pass = unsafe { context.device().create_render_pass(&info, None)? };
        Ok(Self {
            pass,
            probe: Probe::default(),
            buffers: BTreeMap::new(),
        })
    }

    fn render(&mut self, frame: VkFrame<'_>, bar: &Bar) -> Result<(), GraphicsError> {
        let (width, height) = frame.extent();
        if bar.column >= width as usize {
            return Err("Pulse bar outside Vulkan frame".into());
        }
        let black = [color([0., 0., 0., 1.])];
        let begin = vk::RenderPassBeginInfo::default()
            .render_pass(self.pass)
            .framebuffer(self.framebuffer(&frame)?)
            .render_area(vk::Rect2D::default().extent(vk::Extent2D { width, height }))
            .clear_values(&black);
        let fill = vk::ClearAttachment::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .clear_value(color(if bar.reverse {
                [1., 0., 0., 1.]
            } else {
                [0., 1., 0., 1.]
            }));
        let column = vk::ClearRect::default().layer_count(1).rect(vk::Rect2D {
            offset: vk::Offset2D {
                x: bar.column as i32,
                y: 0,
            },
            extent: vk::Extent2D { width: 1, height },
        });
        let device = frame.device();
        let command = frame.command();
        // SAFETY: Recording on this slot's primary buffer. The clear is inside
        // the render area and targets the only color attachment and layer.
        unsafe {
            device.cmd_begin_render_pass(command, &begin, vk::SubpassContents::INLINE);
            device.cmd_clear_attachments(command, &[fill], &[column]);
            device.cmd_end_render_pass(command);
        }
        Ok(())
    }

    fn destroy(self, context: &VkContext) {
        // Even on a probe timeout the owner retires the entire submission
        // queue (not just the presentation slots) before calling destroy.
        self.probe.release(context);
        // SAFETY: Host has retired all submissions on the original device.
        unsafe {
            for (_, buffer) in self.buffers.into_values() {
                context.device().destroy_framebuffer(buffer, None);
            }
            context.device().destroy_render_pass(self.pass, None);
        }
    }
}

#[test]
fn probe_wait_is_bounded_and_failure_keeps_resources_until_retirement() {
    use vk::Handle;

    extern "system" fn wait(
        _: vk::Device,
        _: u32,
        _: *const vk::Fence,
        _: vk::Bool32,
        timeout: u64,
    ) -> vk::Result {
        if timeout == u64::MAX {
            vk::Result::SUCCESS
        } else {
            vk::Result::TIMEOUT
        }
    }

    // SAFETY: Only the typed vkWaitForFences stub is called; no real device.
    let device = unsafe {
        ash::Device::load_with(
            |name| {
                if name == c"vkWaitForFences" {
                    wait as vk::PFN_vkWaitForFences as *const _
                } else {
                    std::ptr::null()
                }
            },
            vk::Device::from_raw(1),
        )
    };
    let mut probe = Probe {
        fence: vk::Fence::from_raw(1),
        pending: true,
        ..Default::default()
    };
    let error = probe.wait(&device).unwrap_err();
    assert_eq!(
        error.downcast_ref::<vk::Result>(),
        Some(&vk::Result::TIMEOUT)
    );
    assert!(probe.pending);
}

fn color(float32: [f32; 4]) -> vk::ClearValue {
    vk::ClearValue {
        color: vk::ClearColorValue { float32 },
    }
}
