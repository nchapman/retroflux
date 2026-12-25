use super::{Frame, Image, Renderer, Result, Viewport, render_pass};

/// Output resolution of an effect, independent of its input dimensions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassSize {
    /// Original, unscaled frame dimensions.
    Source,
    /// Fitted video rectangle, excluding black bars.
    Viewport,
}

/// A stateless WGSL fragment effect. Define `fn effect(uv: vec2f) -> vec4f`.
/// UV runs from top left (0, 0) to bottom right (1, 1). `nearest(uv)` reads
/// the previous pass with clamped edges. For custom sampling use `pixels`
/// (`texture_2d<f32>`) with `textureDimensions` and `textureLoad`.
/// Samples are linear on sRGB surfaces. Intermediate targets are RGBA8
/// with the same transfer function as the source.
///
/// ```wgsl
/// fn effect(uv: vec2f) -> vec4f {
///     let color = nearest(uv);
///     return vec4f(1.0 - color.rgb, color.a);
/// }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct ShaderPass<'a> {
    pub size: PassSize,
    pub wgsl: &'a str,
}

pub(super) const NEAREST: &str = "fn effect(uv: vec2f) -> vec4f { return nearest(uv); }";

pub(super) fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
    effect: &str,
) -> Result<wgpu::RenderPipeline> {
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Frame effect"),
        source: wgpu::ShaderSource::Wgsl(
            format!("{}\n{effect}", include_str!("../frame.wgsl")).into(),
        ),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Frame effect"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fragment"),
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let error = pollster::block_on(validation.pop()).or(pollster::block_on(internal.pop()));
    if let Some(error) = error {
        return Err(error.into());
    }
    Ok(pipeline)
}

#[derive(Default)]
pub(super) struct Chain {
    source: Stage,
    viewport: Stage,
    output: Option<wgpu::RenderPipeline>,
}

impl Renderer {
    pub(super) fn set_shader_passes(&mut self, passes: &[ShaderPass<'_>]) -> Result<()> {
        let mut chain = Chain::default();
        for (index, pass) in passes.iter().enumerate() {
            if pass.size == PassSize::Source && !chain.viewport.pipelines.is_empty() {
                return Err("source passes must precede viewport passes".into());
            }
            let direct = pass.size == PassSize::Viewport && index + 1 == passes.len();
            let format = if direct {
                self.output_format
            } else {
                self.source_format
            };
            let pipeline = pipeline(&self.device, &self.pipeline_layout, format, pass.wgsl)
                .map_err(|error| format!("shader pass {}: {error}", index + 1))?;
            match pass.size {
                PassSize::Source => chain.source.pipelines.push(pipeline),
                PassSize::Viewport if direct => chain.output = Some(pipeline),
                PassSize::Viewport => chain.viewport.pipelines.push(pipeline),
            }
        }
        self.shaders = chain;
        Ok(())
    }
}

impl Chain {
    pub(super) fn clear_targets(&mut self) {
        self.source.targets.clear();
        self.viewport.targets.clear();
    }

    pub(super) fn apply<'a>(
        &'a mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &'a Frame,
        viewport_size: (u32, u32),
        create: impl Fn((u32, u32)) -> Image,
    ) -> (&'a Image, Option<&'a wgpu::RenderPipeline>) {
        let source = self.source.run(
            encoder,
            &frame.image,
            frame.image.size(),
            frame.fresh,
            &create,
        );
        let image = self
            .viewport
            .run(encoder, source, viewport_size, frame.fresh, create);
        (image, self.output.as_ref())
    }
}

/// At each resolution, alternate between at most two targets. Only the last
/// result is needed for repeats. A resize invalidates just the affected stage.
#[derive(Default)]
struct Stage {
    pipelines: Vec<wgpu::RenderPipeline>,
    targets: Vec<Image>,
}

impl Stage {
    fn run<'a>(
        &'a mut self,
        encoder: &mut wgpu::CommandEncoder,
        mut input: &'a Image,
        size: (u32, u32),
        fresh: bool,
        create: impl Fn((u32, u32)) -> Image,
    ) -> &'a Image {
        let count = self.pipelines.len();
        if count == 0 {
            return input;
        }
        if self
            .targets
            .first()
            .is_none_or(|target| target.size() != size)
        {
            self.targets.clear();
            self.targets.resize_with(count.min(2), || create(size));
        } else if !fresh {
            return &self.targets[(count - 1) % 2];
        }
        let rect = Viewport {
            x: 0,
            y: 0,
            width: size.0,
            height: size.1,
        };
        for (index, pipeline) in self.pipelines.iter().enumerate() {
            let target = &self.targets[index % 2];
            input.draw(
                &mut render_pass(encoder, &target.view),
                pipeline,
                rect,
                Default::default(),
            );
            input = target;
        }
        input
    }
}

#[cfg(test)]
mod tests;
