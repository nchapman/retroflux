//! Direct presentation. Like RetroArch 69a4f0e (vulkan.c:4844–4862,
//! 4942–4963), use the core's view and layout with the refresh dimensions,
//! and clear the whole backbuffer before drawing just the viewport.

use ash::{Device, vk};
use naga::back::spv;
use naga::valid::{Capabilities, ValidationFlags, Validator};

use super::super::frame::Source;

fn shader() -> Result<Vec<u32>, String> {
    let text = include_str!("pipeline.wgsl");
    let module = naga::front::wgsl::parse_str(text).map_err(|e| e.emit_to_string(text))?;
    let info = Validator::new(ValidationFlags::all(), Capabilities::IMMEDIATES)
        .validate(&module)
        .map_err(|e| e.emit_to_string(text))?;
    let mut options = spv::Options {
        lang_version: (1, 0), // Also valid on a Vulkan 1.0 device.
        flags: spv::WriterFlags::ADJUST_COORDINATE_SPACE,
        capabilities: Some([spv::Capability::Shader].into_iter().collect()),
        fake_missing_bindings: false,
        ..Default::default()
    };
    options.binding_map.insert(
        naga::ResourceBinding {
            group: 0,
            binding: 0,
        },
        spv::BindingInfo::default(),
    );
    spv::write_vec(&module, &info, &options, None).map_err(|e| format!("Vulkan blit shader: {e}"))
}

// The view applies its swizzle *after* sRGB decoding. An output sourced
// from alpha or a constant needs no inverse conversion.
fn encode_mask(format: vk::Format, map: vk::ComponentMapping) -> u32 {
    use vk::ComponentSwizzle as S;
    if !matches!(
        format,
        vk::Format::R8G8B8A8_SRGB | vk::Format::B8G8R8A8_SRGB
    ) {
        return 0;
    }
    let decoded = |s| u32::from(matches!(s, S::IDENTITY | S::R | S::G | S::B));
    decoded(map.r) | (decoded(map.g) << 1) | (decoded(map.b) << 2)
}

pub(super) struct Pipeline {
    device: Device,
    pass: vk::RenderPass,
    set_layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    sets: Vec<vk::DescriptorSet>,
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        // SAFETY: The owner retires submissions before teardown and keeps the
        // device alive. The pool frees all sets. Null handles are legal on
        // every error path through construction.
        unsafe {
            self.device.destroy_pipeline(self.pipeline, None);
            self.device.destroy_pipeline_layout(self.layout, None);
            self.device.destroy_descriptor_pool(self.pool, None);
            self.device
                .destroy_descriptor_set_layout(self.set_layout, None);
            self.device.destroy_render_pass(self.pass, None);
        }
    }
}

impl Pipeline {
    pub(super) fn new(device: &Device, format: vk::Format, slots: usize) -> Result<Self, String> {
        Self::with_layout(device, format, slots, vk::ImageLayout::PRESENT_SRC_KHR)
    }

    fn with_layout(
        device: &Device,
        format: vk::Format,
        slots: usize,
        layout: vk::ImageLayout,
    ) -> Result<Self, String> {
        let count = u32::try_from(slots)
            .ok()
            .filter(|&n| n != 0)
            .ok_or("invalid Vulkan slot count")?;
        let code = shader()?;
        let mut result = Self {
            device: device.clone(),
            pass: vk::RenderPass::null(),
            set_layout: vk::DescriptorSetLayout::null(),
            pool: vk::DescriptorPool::null(),
            sets: Vec::new(),
            layout: vk::PipelineLayout::null(),
            pipeline: vk::Pipeline::null(),
        };
        result
            .create(format, count, &code, layout)
            .map_err(|e| format!("creating Vulkan presentation pipeline: {e}"))?;
        Ok(result)
    }

    fn create(
        &mut self,
        format: vk::Format,
        count: u32,
        code: &[u32],
        layout: vk::ImageLayout,
    ) -> Result<(), vk::Result> {
        let device = &self.device;
        let attachments = [vk::AttachmentDescription::default()
            .format(format)
            .samples(vk::SampleCountFlags::TYPE_1)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .stencil_load_op(vk::AttachmentLoadOp::DONT_CARE)
            .stencil_store_op(vk::AttachmentStoreOp::DONT_CARE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .final_layout(layout)];
        let colors = [vk::AttachmentReference::default()
            .attachment(0)
            .layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)];
        let subpasses = [vk::SubpassDescription::default()
            .pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS)
            .color_attachments(&colors)];
        let pass = vk::RenderPassCreateInfo::default()
            .attachments(&attachments)
            .subpasses(&subpasses);
        // SAFETY: The selected swapchain format supports color attachment use.
        // The single subpass references the only attachment. The acquire wait
        // at ALL_COMMANDS covers the implicit initial layout transition.
        self.pass = unsafe { device.create_render_pass(&pass, None)? };

        let bindings = [vk::DescriptorSetLayoutBinding::default()
            .binding(0)
            .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)];
        let set_layout = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        let sizes = [vk::DescriptorPoolSize::default()
            .ty(vk::DescriptorType::SAMPLED_IMAGE)
            .descriptor_count(count)];
        let pool = vk::DescriptorPoolCreateInfo::default()
            .max_sets(count)
            .pool_sizes(&sizes);
        let ranges = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)
            .size(size_of::<[u32; 4]>() as u32)];
        // SAFETY: One sampled image per set, matching the shader and pool
        // capacity. The single push range covers Frame and fits core limits.
        unsafe {
            self.set_layout = device.create_descriptor_set_layout(&set_layout, None)?;
            self.pool = device.create_descriptor_pool(&pool, None)?;
            let layouts = vec![self.set_layout; count as usize];
            let alloc = vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(self.pool)
                .set_layouts(&layouts);
            self.sets = device.allocate_descriptor_sets(&alloc)?;
            let layout = vk::PipelineLayoutCreateInfo::default()
                .set_layouts(&layouts[..1])
                .push_constant_ranges(&ranges);
            self.layout = device.create_pipeline_layout(&layout, None)?;
        }

        let module = vk::ShaderModuleCreateInfo::default().code(code);
        // SAFETY: Naga emitted a validated two-entry shader for Vulkan 1.1.
        // Pipeline creation borrows the module only for the duration of the call.
        unsafe {
            let module = device.create_shader_module(&module, None)?;
            let pipeline = self.graphics(module);
            device.destroy_shader_module(module, None);
            self.pipeline = pipeline?;
        }
        Ok(())
    }

    fn graphics(&self, module: vk::ShaderModule) -> Result<vk::Pipeline, vk::Result> {
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .module(module)
                .name(c"vertex")
                .stage(vk::ShaderStageFlags::VERTEX),
            vk::PipelineShaderStageCreateInfo::default()
                .module(module)
                .name(c"fragment")
                .stage(vk::ShaderStageFlags::FRAGMENT),
        ];
        let vertex = vk::PipelineVertexInputStateCreateInfo::default();
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&states);
        let raster = vk::PipelineRasterizationStateCreateInfo::default().line_width(1.0);
        let samples = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let writes = [vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)];
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&writes);
        let info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex)
            .input_assembly_state(&assembly)
            .viewport_state(&viewport)
            .dynamic_state(&dynamic)
            .rasterization_state(&raster)
            .multisample_state(&samples)
            .color_blend_state(&blend)
            .layout(self.layout)
            .render_pass(self.pass);
        // SAFETY: Both entries use the live module and matching layout. The
        // render pass has one single-sampled color output and no depth buffer.
        // Vulkan returns a valid or null handle per request even on error.
        unsafe {
            self.device
                .create_graphics_pipelines(vk::PipelineCache::null(), &[info], None)
                .map(|pipelines| pipelines[0])
                .map_err(|(pipelines, error)| {
                    for pipeline in pipelines {
                        self.device.destroy_pipeline(pipeline, None);
                    }
                    error
                })
        }
    }

    pub(super) fn render_pass(&self) -> vk::RenderPass {
        self.pass
    }

    /// # Safety
    /// `cmd` is recording outside a pass on this device. The slot is idle
    /// and exclusive until completion. The acquired framebuffer matches the
    /// pass and extent and contains the nonempty viewport. Keep both images
    /// and views live through completion. The core's sampled 2D view contains
    /// the nonempty active rectangle; synchronize fragment reads in its
    /// declared layout, including any queue ownership transfers, externally.
    #[allow(
        clippy::too_many_arguments,
        reason = "record one draw from the caller's swapchain and core frame state"
    )]
    pub(super) unsafe fn draw(
        &self,
        cmd: vk::CommandBuffer,
        slot: usize,
        framebuffer: vk::Framebuffer,
        extent: vk::Extent2D,
        viewport: vk::Rect2D,
        source: &Source,
        width: u32,
        height: u32,
        flip: bool,
    ) {
        let set = self.sets[slot];
        let image = [vk::DescriptorImageInfo::default()
            .image_view(source.view)
            .image_layout(source.layout)];
        let write = vk::WriteDescriptorSet::default()
            .dst_set(set)
            .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
            .image_info(&image);
        let clear = [vk::ClearValue {
            color: vk::ClearColorValue {
                float32: [0., 0., 0., 1.],
            },
        }];
        let pass = vk::RenderPassBeginInfo::default()
            .render_pass(self.pass)
            .framebuffer(framebuffer)
            .render_area(vk::Rect2D::default().extent(extent))
            .clear_values(&clear);
        let area = vk::Viewport::default()
            .x(viewport.offset.x as f32)
            .y(viewport.offset.y as f32)
            .width(viewport.extent.width as f32)
            .height(viewport.extent.height as f32)
            .max_depth(1.0);
        let frame = [
            width,
            height,
            u32::from(flip),
            encode_mask(source.format, source.components),
        ]
        .map(u32::to_ne_bytes);
        let device = &self.device;
        let graphics = vk::PipelineBindPoint::GRAPHICS;
        // SAFETY: The caller guarantees exclusive descriptor reuse, compatible
        // resources and recording state. Set zero and the 16 bytes of fragment
        // constants match our layout; both dynamic states precede the draw.
        unsafe {
            device.update_descriptor_sets(&[write], &[]);
            device.cmd_begin_render_pass(cmd, &pass, vk::SubpassContents::INLINE);
            device.cmd_bind_pipeline(cmd, graphics, self.pipeline);
            device.cmd_set_viewport(cmd, 0, &[area]);
            device.cmd_set_scissor(cmd, 0, &[viewport]);
            device.cmd_bind_descriptor_sets(cmd, graphics, self.layout, 0, &[set], &[]);
            device.cmd_push_constants(
                cmd,
                self.layout,
                vk::ShaderStageFlags::FRAGMENT,
                0,
                frame.as_flattened(),
            );
            device.cmd_draw(cmd, 3, 1, 0, 0);
            device.cmd_end_render_pass(cmd);
        }
    }
}

#[cfg(test)]
mod pixels;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compile_presentation_shader() {
        let words = shader().unwrap();
        assert_eq!(words[1], 0x0001_0000);
    }

    #[test]
    fn only_reencode_swizzled_color_channels() {
        let identity = vk::ComponentMapping::default();
        assert_eq!(encode_mask(vk::Format::R8G8B8A8_UNORM, identity), 0);
        assert_eq!(encode_mask(vk::Format::B8G8R8A8_SRGB, identity), 7);
        let mixed = identity
            .r(vk::ComponentSwizzle::A)
            .g(vk::ComponentSwizzle::B)
            .b(vk::ComponentSwizzle::ONE);
        assert_eq!(encode_mask(vk::Format::R8G8B8A8_SRGB, mixed), 2);
    }
}
