use super::*;
use librashader_common::{FilterMode, WrapMode};
use wgpu::{BindGroupEntry, BindingResource, BindingType, ShaderStages};

pub(super) fn sampler(
    device: &wgpu::Device,
    filter: FilterMode,
    wrap: WrapMode,
    interpolate_mips: bool,
) -> wgpu::Sampler {
    use wgpu::AddressMode as A;
    let mode = match wrap {
        WrapMode::Repeat => A::Repeat,
        WrapMode::MirroredRepeat => A::MirrorRepeat,
        WrapMode::ClampToBorder
            if device
                .features()
                .contains(wgpu::Features::ADDRESS_MODE_CLAMP_TO_BORDER) =>
        {
            A::ClampToBorder
        }
        _ => A::ClampToEdge,
    };
    let filter = match filter {
        FilterMode::Linear => wgpu::FilterMode::Linear,
        FilterMode::Nearest => wgpu::FilterMode::Nearest,
    };
    device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: mode,
        address_mode_v: mode,
        border_color: (mode == A::ClampToBorder)
            .then_some(wgpu::SamplerBorderColor::TransparentBlack),
        min_filter: filter,
        mag_filter: filter,
        mipmap_filter: if interpolate_mips && filter == wgpu::FilterMode::Linear {
            wgpu::MipmapFilterMode::Linear
        } else {
            wgpu::MipmapFilterMode::Nearest
        },
        ..Default::default()
    })
}

pub(super) struct Program {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    samplers: wgpu::BindGroup,
    cached: Option<(Vec<wgpu::TextureView>, wgpu::BindGroup)>,
    inputs: Vec<(Key, u32)>,
    uniforms: uniforms::Uniforms,
}

impl Program {
    pub fn new(
        device: &wgpu::Device,
        uniforms: uniforms::Uniforms,
        bindings: Vec<(Key, u32, &wgpu::Sampler)>,
        vertex: String,
        fragment: String,
        format: wgpu::TextureFormat,
    ) -> Result<Self> {
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::VERTEX_FRAGMENT,
            ty,
            count: None,
        };
        let mut resources = Vec::new();
        for (binding, buffer) in uniforms.buffers() {
            resources.push(entry(
                binding,
                BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(buffer.size()),
                },
            ));
        }
        let mut filters = Vec::new();
        for &(_, binding, _) in &bindings {
            resources.push(entry(
                binding,
                BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            ));
            filters.push(entry(
                binding,
                BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            ));
        }
        let group = |entries| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
                entries,
            })
        };
        let layout = group(&resources);
        let samplers = group(&filters);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            bind_group_layouts: &[Some(&layout), Some(&samplers)],
            ..Default::default()
        });
        let module = |text: String| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Slang"),
                source: wgpu::ShaderSource::Wgsl(text.into()),
            })
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Slang pass"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module(vertex),
                entry_point: None,
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 24,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0=>Float32x4,1=>Float32x2],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module(fragment),
                entry_point: None,
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let entries: Vec<_> = bindings
            .iter()
            .map(|&(_, binding, sampler)| BindGroupEntry {
                binding,
                resource: BindingResource::Sampler(sampler),
            })
            .collect();
        let samplers = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &samplers,
            entries: &entries,
        });
        let inputs = bindings
            .into_iter()
            .map(|(key, binding, _)| (key, binding))
            .collect();
        Ok(Self {
            cached: None,
            pipeline,
            layout,
            samplers,
            inputs,
            uniforms,
        })
    }

    pub fn clear(&mut self) {
        self.cached = None;
    }

    pub fn draw<'a>(
        &mut self,
        gpu: &Gpu<'_>,
        encoder: &mut wgpu::CommandEncoder,
        vertices: &wgpu::Buffer,
        output: &Image,
        frame: uniforms::Frame,
        resolve: impl Fn(Key) -> &'a Image,
    ) -> Result<()> {
        let first = if frame.final_pass { 4 } else { 0 };
        self.uniforms
            .update(gpu.queue, frame, |key| resolve(key).size())?;
        if self.cached.as_ref().is_none_or(|(views, _)| {
            self.inputs
                .iter()
                .zip(views)
                .any(|((key, _), view)| resolve(*key).view != *view)
        }) {
            let mut resources = Vec::with_capacity(self.inputs.len() + 2);
            for (binding, buffer) in self.uniforms.buffers() {
                resources.push(BindGroupEntry {
                    binding,
                    resource: buffer.as_entire_binding(),
                });
            }
            let mut views = Vec::with_capacity(self.inputs.len());
            for &(key, binding) in &self.inputs {
                let view = &resolve(key).view;
                views.push(view.clone());
                resources.push(BindGroupEntry {
                    binding,
                    resource: BindingResource::TextureView(view),
                });
            }
            let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.layout,
                entries: &resources,
            });
            self.cached = Some((views, group));
        }
        let (_, textures) = self.cached.as_ref().unwrap();
        let mut pass = render_pass(encoder, &output.view);
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_bind_group(0, textures, &[]);
        pass.set_bind_group(1, &self.samplers, &[]);
        pass.draw(first..first + 4, 0..1);
        Ok(())
    }
}
