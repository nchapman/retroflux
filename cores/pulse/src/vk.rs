//! A single color pass: clear to black on load, then clear one column.

use std::collections::BTreeMap;

use retroflux_graphics::vulkan::{FORMAT, VkContext, VkFrame, ash::vk};
use retroflux_sdk::{Generation, GraphicsError, Renderer};

use super::Bar;

pub(super) struct PulseVk {
    pass: vk::RenderPass,
    buffers: BTreeMap<u32, (Generation, vk::Framebuffer)>,
}

impl PulseVk {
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
    const REQUIREMENTS: () = ();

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
        // SAFETY: Host has retired all submissions on the original device.
        unsafe {
            for (_, buffer) in self.buffers.into_values() {
                context.device().destroy_framebuffer(buffer, None);
            }
            context.device().destroy_render_pass(self.pass, None);
        }
    }
}

fn color(float32: [f32; 4]) -> vk::ClearValue {
    vk::ClearValue {
        color: vk::ClearColorValue { float32 },
    }
}
