//! Direct presentation. Like RetroArch 69a4f0e (vulkan.c:4844–4862,
//! 4942–4963), use the core's view and layout with the refresh dimensions,
//! and clear the whole backbuffer before drawing just the viewport.

use crate::loader::native::effect::{self, Error};
use ash::{Device, vk};
use naga::back::spv;
use naga::proc::{BoundsCheckPolicies, BoundsCheckPolicy};
use naga::valid::Capabilities;
use retroflux_video::frame_shader;

use super::super::frame::Source;
use super::{RGBA, SLOT_COUNT};

const BLIT: &str = include_str!("pipeline.wgsl");

#[derive(Clone, Copy)]
enum Shader<'a> {
    Normalize,
    Overlay,
    Effect(&'a str),
    Coverage,
}

fn shader(kind: Shader<'_>) -> Result<Vec<u32>, String> {
    let (module, info) = match kind {
        Shader::Normalize | Shader::Overlay => effect::validate(BLIT, Capabilities::IMMEDIATES)?,
        Shader::Effect(text) => {
            effect::validate(&frame_shader::source(text), Capabilities::empty())?
        }
        Shader::Coverage => effect::coverage()?,
    };
    let mut options = spv::Options {
        lang_version: (1, 0), // Also valid on a Vulkan 1.0 device.
        flags: spv::WriterFlags::ADJUST_COORDINATE_SPACE,
        capabilities: Some(
            [spv::Capability::Shader, spv::Capability::ImageQuery]
                .into_iter()
                .collect(),
        ),
        bounds_check_policies: BoundsCheckPolicies {
            index: BoundsCheckPolicy::Restrict,
            image_load: BoundsCheckPolicy::ReadZeroSkipWrite,
            ..Default::default()
        },
        fake_missing_bindings: false,
        ..Default::default()
    };
    for group in 0..=u32::from(matches!(kind, Shader::Coverage)) {
        options.binding_map.insert(
            naga::ResourceBinding { group, binding: 0 },
            spv::BindingInfo {
                descriptor_set: group,
                ..Default::default()
            },
        );
    }
    spv::write_vec(&module, &info, &options, None)
        .map_err(|e| format!("Vulkan presentation shader: {e}"))
}

// The view applies its swizzle *after* sRGB decoding. An output sourced
// from alpha or a constant needs no inverse conversion.
pub(super) fn encode_mask(format: vk::Format, map: vk::ComponentMapping) -> u32 {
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
    sampler: vk::Sampler,
    sampler_layout: vk::DescriptorSetLayout,
    sampler_set: vk::DescriptorSet,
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
            self.device
                .destroy_descriptor_set_layout(self.sampler_layout, None);
            self.device.destroy_sampler(self.sampler, None);
            self.device.destroy_render_pass(self.pass, None);
        }
    }
}

fn pipeline_error(error: vk::Result) -> Error {
    let message = format!("creating Vulkan presentation pipeline: {error}");
    match error {
        vk::Result::ERROR_INVALID_SHADER_NV => Error::Rejected(message),
        _ => Error::Device(message),
    }
}

impl Pipeline {
    pub(super) fn normalize(device: &Device) -> Result<Self, String> {
        Self::new(
            device,
            RGBA,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            Shader::Normalize,
        )
        .map_err(|e| e.to_string())
    }

    pub(super) fn overlay(
        device: &Device,
        format: vk::Format,
        layout: vk::ImageLayout,
    ) -> Result<Self, String> {
        Self::new(device, format, layout, Shader::Overlay).map_err(|e| e.to_string())
    }

    pub(super) fn effect(
        device: &Device,
        format: vk::Format,
        layout: vk::ImageLayout,
        effect: &str,
    ) -> Result<Self, Error> {
        Self::new(device, format, layout, Shader::Effect(effect))
    }

    pub(super) fn coverage(
        device: &Device,
        format: vk::Format,
        layout: vk::ImageLayout,
    ) -> Result<Self, Error> {
        Self::new(device, format, layout, Shader::Coverage)
    }

    fn new(
        device: &Device,
        format: vk::Format,
        layout: vk::ImageLayout,
        kind: Shader<'_>,
    ) -> Result<Self, Error> {
        let code = shader(kind).map_err(Error::Rejected)?;
        let mut result = Self {
            device: device.clone(),
            pass: vk::RenderPass::null(),
            set_layout: vk::DescriptorSetLayout::null(),
            sampler: vk::Sampler::null(),
            sampler_layout: vk::DescriptorSetLayout::null(),
            sampler_set: vk::DescriptorSet::null(),
            pool: vk::DescriptorPool::null(),
            sets: Vec::new(),
            layout: vk::PipelineLayout::null(),
            pipeline: vk::Pipeline::null(),
        };
        result
            .create(format, &code, layout, kind)
            .map_err(pipeline_error)?;
        Ok(result)
    }

    fn create(
        &mut self,
        format: vk::Format,
        code: &[u32],
        layout: vk::ImageLayout,
        kind: Shader<'_>,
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
        // The retained frame and the two ping-pong targets are shared across
        // submissions on this queue. Order even the discard transition after
        // prior sampling/writes, and publish each finished pass to the next.
        let color = vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT;
        let fragment = vk::PipelineStageFlags::FRAGMENT_SHADER;
        let write = vk::AccessFlags::COLOR_ATTACHMENT_WRITE;
        let dependencies = [
            vk::SubpassDependency::default()
                .src_subpass(vk::SUBPASS_EXTERNAL)
                .dst_subpass(0)
                .src_stage_mask(color | fragment)
                .src_access_mask(write | vk::AccessFlags::SHADER_READ)
                .dst_stage_mask(color)
                .dst_access_mask(write),
            vk::SubpassDependency::default()
                .src_subpass(0)
                .dst_subpass(vk::SUBPASS_EXTERNAL)
                .src_stage_mask(color)
                .src_access_mask(write)
                .dst_stage_mask(fragment)
                .dst_access_mask(vk::AccessFlags::SHADER_READ),
        ];
        let pass = vk::RenderPassCreateInfo::default()
            .dependencies(if layout == vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL {
                &dependencies
            } else {
                &[]
            })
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
        let filtered = matches!(kind, Shader::Coverage);
        let groups = 1 + usize::from(filtered);
        let sizes = [
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(SLOT_COUNT as u32),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLER)
                .descriptor_count(1),
        ];
        let ranges = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)
            .size(size_of::<[u32; 4]>() as u32)];
        // SAFETY: One sampled image per slot. Only coverage appends a single
        // immutable sampler set, initialized on allocation and shared across
        // submissions. Drop keeps the sampler live through pool/layout teardown.
        unsafe {
            self.set_layout = device.create_descriptor_set_layout(&set_layout, None)?;
            let mut layouts = vec![self.set_layout; SLOT_COUNT];
            if filtered {
                let sampler = vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE);
                self.sampler = device.create_sampler(&sampler, None)?;
                let samplers = [self.sampler];
                let bindings = [vk::DescriptorSetLayoutBinding::default()
                    .binding(0)
                    .descriptor_type(vk::DescriptorType::SAMPLER)
                    .immutable_samplers(&samplers)
                    .stage_flags(vk::ShaderStageFlags::FRAGMENT)];
                let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
                self.sampler_layout = device.create_descriptor_set_layout(&info, None)?;
                layouts.push(self.sampler_layout);
            }
            let pool = vk::DescriptorPoolCreateInfo::default()
                .max_sets(layouts.len() as u32)
                .pool_sizes(&sizes[..groups]);
            self.pool = device.create_descriptor_pool(&pool, None)?;
            let alloc = vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(self.pool)
                .set_layouts(&layouts);
            self.sets = device.allocate_descriptor_sets(&alloc)?;
            if filtered {
                self.sampler_set = self.sets.pop().unwrap();
            }
            let layouts = [self.set_layout, self.sampler_layout];
            let layout = vk::PipelineLayoutCreateInfo::default()
                .set_layouts(&layouts[..groups])
                .push_constant_ranges(&ranges);
            self.layout = device.create_pipeline_layout(&layout, None)?;
        }

        let module = vk::ShaderModuleCreateInfo::default().code(code);
        // SAFETY: Naga emitted SPIR-V 1.0 for the validated module.
        // Pipeline creation borrows the module only for the duration of the call.
        unsafe {
            let module = device.create_shader_module(&module, None)?;
            let pipeline = self.graphics(module, matches!(kind, Shader::Overlay));
            device.destroy_shader_module(module, None);
            self.pipeline = pipeline?;
        }
        Ok(())
    }

    fn graphics(
        &self,
        module: vk::ShaderModule,
        overlay: bool,
    ) -> Result<vk::Pipeline, vk::Result> {
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .module(module)
                .name(c"vertex")
                .stage(vk::ShaderStageFlags::VERTEX),
            vk::PipelineShaderStageCreateInfo::default()
                .module(module)
                .name(if overlay { c"overlay" } else { c"fragment" })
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
            .blend_enable(overlay)
            .src_color_blend_factor(vk::BlendFactor::ONE)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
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
    /// `cmd` records outside a pass on this device. The framebuffer matches
    /// the pass and extent, and stays live through completion.
    pub(super) unsafe fn begin(
        &self,
        cmd: vk::CommandBuffer,
        framebuffer: vk::Framebuffer,
        extent: vk::Extent2D,
    ) {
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
        // SAFETY: The caller supplies a compatible target and recording state.
        unsafe {
            self.device
                .cmd_begin_render_pass(cmd, &pass, vk::SubpassContents::INLINE);
            // A cropped viewport can have a negative origin; scissors cannot.
            // Clip every draw to this attachment without changing its UV grid.
            self.device.cmd_set_scissor(cmd, 0, &[pass.render_area]);
        };
    }

    /// # Safety
    /// Record after `begin` with a nonempty, possibly cropped viewport. Use
    /// this pipeline's idle descriptor slot only once per submission. Keep
    /// the sampled view live and synchronized through fragment reads.
    pub(super) unsafe fn draw(
        &self,
        cmd: vk::CommandBuffer,
        slot: usize,
        viewport: vk::Rect2D,
        source: &Source,
        constants: [u32; 4],
        rotation: retroflux_video::Rotation,
    ) {
        let set = self.sets[slot];
        let image = [vk::DescriptorImageInfo::default()
            .image_view(source.view)
            .image_layout(source.layout)];
        let write = vk::WriteDescriptorSet::default()
            .dst_set(set)
            .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
            .image_info(&image);
        let area = vk::Viewport::default()
            .x(viewport.offset.x as f32)
            .y(viewport.offset.y as f32)
            .width(viewport.extent.width as f32)
            .height(viewport.extent.height as f32)
            .max_depth(1.0);
        let frame = constants.map(u32::to_ne_bytes);
        let device = &self.device;
        let graphics = vk::PipelineBindPoint::GRAPHICS;
        // SAFETY: The caller guarantees exclusive descriptor reuse, compatible
        // resources and recording state. Set zero and the 16 bytes of fragment
        // constants match our layout; both dynamic states precede the draw.
        unsafe {
            device.update_descriptor_sets(&[write], &[]);
            device.cmd_bind_pipeline(cmd, graphics, self.pipeline);
            device.cmd_set_viewport(cmd, 0, &[area]);
            let sets = [set, self.sampler_set];
            let groups = 1 + usize::from(self.sampler_set != vk::DescriptorSet::null());
            device.cmd_bind_descriptor_sets(cmd, graphics, self.layout, 0, &sets[..groups], &[]);
            device.cmd_push_constants(
                cmd,
                self.layout,
                vk::ShaderStageFlags::FRAGMENT,
                0,
                frame.as_flattened(),
            );
            device.cmd_draw(cmd, 3, 1, rotation.first_vertex(), 0);
        }
    }
}

#[cfg(test)]
mod pixels;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_shader_rejection_is_recoverable() {
        assert!(matches!(
            pipeline_error(vk::Result::ERROR_INVALID_SHADER_NV),
            Error::Rejected(_)
        ));
        for error in [
            vk::Result::ERROR_DEVICE_LOST,
            vk::Result::ERROR_OUT_OF_DEVICE_MEMORY,
            vk::Result::ERROR_UNKNOWN,
        ] {
            assert!(matches!(pipeline_error(error), Error::Device(_)));
        }
    }

    #[test]
    fn compile_presentation_shader() {
        let words = shader(Shader::Normalize).unwrap();
        shader(Shader::Effect(frame_shader::NEAREST)).unwrap();
        shader(Shader::Coverage).unwrap();
        assert_eq!(words[1], 0x0001_0000);
    }

    #[test]
    fn effects_cannot_alias_the_image_descriptor_or_add_bindings() {
        assert!(shader(Shader::Effect(frame_shader::COVERAGE)).is_err());
        for binding in [0, 1] {
            let effect = format!(
                "@group(0) @binding({binding}) var<uniform> extra: vec4f;
             fn effect(uv: vec2f) -> vec4f {{ return extra; }}"
            );
            assert!(
                shader(Shader::Effect(&effect)).is_err(),
                "binding {binding}"
            );
        }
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
