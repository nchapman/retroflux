use super::{Gpu, Image, Renderer, Result, Size, render_pass, shader};
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct Target {
    /// The whole chain for sampling by Slang passes.
    pub image: Image,
    /// Single-level views for disjoint reads and writes during generation.
    levels: Arc<[Image]>,
}

impl Target {
    pub fn new(gpu: &Gpu<'_>, size: Size, format: wgpu::TextureFormat, mipmap: bool) -> Self {
        let size = wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        };
        let dimension = wgpu::TextureDimension::D2;
        let mip_level_count = if mipmap { size.max_mips(dimension) } else { 1 };
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Slang target"),
            size,
            mip_level_count,
            sample_count: 1,
            dimension,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let image = Image::bind(gpu.device, gpu.layout, &texture);
        let levels = if mip_level_count == 1 {
            Arc::default()
        } else {
            (0..mip_level_count)
                .map(|base_mip_level| {
                    let view = texture.create_view(&wgpu::TextureViewDescriptor {
                        base_mip_level,
                        mip_level_count: Some(1),
                        ..Default::default()
                    });
                    Image::bind_view(gpu.device, gpu.layout, view)
                })
                .collect()
        };
        Self { image, levels }
    }

    pub fn base(&self) -> &Image {
        self.levels.first().unwrap_or(&self.image)
    }

    pub fn generate(&self, encoder: &mut wgpu::CommandEncoder, pipeline: &wgpu::RenderPipeline) {
        for pair in self.levels.windows(2) {
            let mut pass = render_pass(encoder, &pair[1].view);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &pair[0].binding, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

// RetroArch 69a4f0e uses a linear blit from each preceding level. Sample at
// destination pixel centers even for odd sizes, without requiring a filterable format.
const BILINEAR: &str = r#"
fn effect(uv: vec2f) -> vec4f {
    let size = textureDimensions(pixels);
    let pos = max(uv * vec2f(size) - vec2f(0.5), vec2f(0.0));
    let lo = vec2u(pos);
    let hi = min(lo + vec2u(1), size - vec2u(1));
    let t = fract(pos);
    let a = textureLoad(pixels, lo, 0);
    let b = textureLoad(pixels, vec2u(hi.x, lo.y), 0);
    let c = textureLoad(pixels, vec2u(lo.x, hi.y), 0);
    let d = textureLoad(pixels, hi, 0);
    return mix(mix(a, b, t.x), mix(c, d, t.x), t.y);
}
"#;

pub(super) fn pipeline(
    renderer: &Renderer,
    format: wgpu::TextureFormat,
) -> Result<wgpu::RenderPipeline> {
    shader::pipeline(
        &renderer.device,
        &renderer.pipeline_layout,
        format,
        BILINEAR,
    )
}
