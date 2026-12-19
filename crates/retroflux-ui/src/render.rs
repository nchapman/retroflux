use std::collections::HashMap;

use cosmic_text::{SwashCache, SwashContent};

use crate::{Frame, Primitive, Rect, Ui};

const SIDE: u32 = 1024;

/// Draws the most recently prepared UI into a host-owned, single-sample target.
pub struct Renderer {
    pipeline: wgpu::RenderPipeline,
    pages: Vec<Page>,
    srgb: bool,
    swash: SwashCache,
    instances: wgpu::Buffer,

    viewport: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Quad {
    bounds: [f32; 4],
    visible: [f32; 4],
    viewport: [f32; 2],
    atlas: [f32; 4], // Texel origin and source size.
    radius: f32,     // Negative for textured quads.
    color: [u8; 4],
}

impl Renderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let srgb = format.has_srgb_suffix();
        let shader = device.create_shader_module(wgpu::include_wgsl!("ui.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("UI"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: None,
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &[("srgb", if srgb { 1.0 } else { 0.0 })],
                    ..Default::default()
                },
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Quad>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x4, 1 => Float32x4, 2 => Float32x2,
                        3 => Float32x4, 4 => Float32, 5 => Unorm8x4
                    ],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: None,
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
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
        Self {
            pipeline,
            pages: Vec::new(),
            srgb,
            swash: SwashCache::new(),
            instances: instance_buffer(device, 256 * size_of::<Quad>() as u64),
            viewport: [0; 2],
        }
    }

    /// Upload a frame after submitting any draws that use the previous frame.
    /// A frame can span many 1024×1024 pages. Skip missing or oversized
    /// glyphs (raster larger than a page or font size above 2048 px).
    pub fn prepare<M>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        ui: &mut Ui,
        frame: &Frame<M>,
    ) -> Result<(), String> {
        let viewport = [frame.viewport.width, frame.viewport.height];
        let size = viewport.map(|n| n as f32);
        let screen = Rect {
            width: size[0],
            height: size[1],
            ..Rect::default()
        };
        let mut atlas = Atlas::default();
        let mut batches = Vec::new();
        let mut glyphs = HashMap::new();
        let mut quads = Vec::new();
        for primitive in &frame.paint {
            let mut insert = |width, height, content, data: &[u8], glyphs: &mut HashMap<_, _>| {
                match atlas.insert(width, height, content, data) {
                    Ok(region) => Ok(region),
                    Err(_) => {
                        // Split in paint order. Cached glyphs belong to the old page.
                        batches.push((std::mem::take(&mut atlas), quads.len()));
                        glyphs.clear();
                        atlas.insert(width, height, content, data)
                    }
                }
            };
            let (bounds, clip, color, radius, region) = match *primitive {
                Primitive::Rect {
                    bounds,
                    clip,
                    color,
                    radius,
                } => (bounds, clip, color, radius.max(0.0), [0.0; 4]),
                Primitive::Image {
                    bounds,
                    clip,
                    ref image,
                } => {
                    let region = insert(
                        image.width,
                        image.height,
                        SwashContent::Color,
                        &image.pixels,
                        &mut glyphs,
                    )?;
                    (bounds, clip, crate::Color::WHITE, -1.0, region)
                }
                Primitive::Glyph {
                    key,
                    x,
                    y,
                    clip,
                    mut color,
                } => {
                    let at_baseline = |p: cosmic_text::Placement| Rect {
                        x: x as f32 + p.left as f32,
                        y: y as f32 - p.top as f32,
                        width: p.width as f32,
                        height: p.height as f32,
                    };
                    let (placement, region, content) = if let Some(&cached) = glyphs.get(&key) {
                        cached
                    } else {
                        // Bound rasterization work even at pathological zoom levels.
                        if f32::from_bits(key.font_size_bits) > (2 * SIDE) as f32 {
                            continue;
                        }
                        let Some(image) = self.swash.get_image_uncached(&mut ui.fonts, key) else {
                            continue;
                        };
                        if image.placement.width.max(image.placement.height) > SIDE
                            || at_baseline(image.placement).intersect(clip).is_none()
                        {
                            continue;
                        }
                        let region = insert(
                            image.placement.width,
                            image.placement.height,
                            image.content,
                            &image.data,
                            &mut glyphs,
                        )?;
                        let glyph = (image.placement, region, image.content);
                        glyphs.insert(key, glyph);
                        glyph
                    };
                    let bounds = at_baseline(placement);
                    if content == SwashContent::Color {
                        color.0[..3].fill(255);
                    }
                    (bounds, clip, color, -1.0, region)
                }
            };
            if let Some(r) = bounds.intersect(clip).and_then(|r| r.intersect(screen)) {
                quads.push(Quad {
                    bounds: [bounds.x, bounds.y, bounds.width, bounds.height],
                    visible: [r.x, r.y, r.x + r.width, r.y + r.height],
                    viewport: size,
                    atlas: region,
                    radius,
                    color: color.0,
                });
            }
        }

        let bytes = bytemuck::cast_slice(&quads);
        let required = bytes.len() as u64;
        let limit = device.limits().max_buffer_size;
        if required > limit || quads.len() > u32::MAX as usize {
            return Err("UI exceeds GPU instance buffer capacity".into());
        }
        if required > self.instances.size() {
            self.instances = instance_buffer(device, required.next_power_of_two().min(limit));
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.instances, 0, bytes);
        }
        if !quads.is_empty() {
            batches.push((atlas, quads.len()));
        }
        self.pages.resize_with(batches.len(), || {
            Page::new(device, &self.pipeline, self.srgb)
        });
        let mut start = 0;
        for (page, (atlas, end)) in self.pages.iter_mut().zip(batches) {
            page.range = start..end as u32;
            page.upload(queue, atlas);
            start = end as u32;
        }
        self.viewport = viewport;
        Ok(())
    }

    /// Prepare and submit a complete pass to a host-owned target. Pass
    /// `LoadOp::Load` for an overlay, or clear for a standalone interface.
    /// Use [Self::prepare] and [Self::draw] directly to share an existing pass.
    pub fn render_to_view<M>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &wgpu::TextureView,
        ui: &mut Ui,
        frame: &Frame<M>,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> Result<(), String> {
        self.prepare(device, queue, ui, frame)?;
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        self.draw(&mut pass);
        drop(pass);
        queue.submit([encoder.finish()]);
        Ok(())
    }

    /// Overlay the prepared UI at the target origin, resetting viewport and scissor.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.pages.is_empty() {
            return;
        }
        let [width, height] = self.viewport;
        pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
        pass.set_scissor_rect(0, 0, width, height);
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        for page in &self.pages {
            pass.set_bind_group(0, &page.binding, &[]);
            pass.draw(0..4, page.range.clone());
        }
    }
}

struct Page {
    texture: wgpu::Texture,
    binding: wgpu::BindGroup,
    range: std::ops::Range<u32>,
}

impl Page {
    fn new(device: &wgpu::Device, pipeline: &wgpu::RenderPipeline, srgb: bool) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("UI atlas"),
            size: wgpu::Extent3d {
                width: SIDE,
                height: SIDE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("UI atlas"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(
                    &texture.create_view(&Default::default()),
                ),
            }],
        });
        Self {
            texture,
            binding,
            range: 0..0,
        }
    }

    fn upload(&self, queue: &wgpu::Queue, atlas: Atlas) {
        if atlas.height > 0 {
            queue.write_texture(
                self.texture.as_image_copy(),
                bytemuck::cast_slice(&atlas.pixels),
                wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(SIDE * 4),
                    ..Default::default()
                },
                wgpu::Extent3d {
                    height: atlas.height,
                    ..self.texture.size()
                },
            );
        }
    }
}

fn instance_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("UI quads"),
        size,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

// Pack one frame in rows. Exact texel loads need no padding between neighbors.
#[derive(Default)]
struct Atlas {
    pixels: Vec<[u8; 4]>,
    x: u32,
    y: u32,
    height: u32,
}

impl Atlas {
    fn insert(
        &mut self,
        width: u32,
        height: u32,
        content: SwashContent,
        data: &[u8],
    ) -> Result<[f32; 4], String> {
        if width > SIDE - self.x {
            self.x = 0;
            self.y = self.height;
        }
        if width > SIDE || height > SIDE - self.y {
            return Err(format!("UI data exceeds the {SIDE}x{SIDE} atlas"));
        }
        self.height = self.height.max(self.y + height);
        self.pixels.resize((SIDE * self.height) as usize, [0; 4]);
        for row in 0..height {
            let start = ((self.y + row) * SIDE + self.x) as usize;
            let dst = &mut self.pixels[start..start + width as usize];
            let src = (row * width) as usize;
            match content {
                SwashContent::Mask => {
                    for (pixel, &alpha) in dst.iter_mut().zip(&data[src..]) {
                        *pixel = [255, 255, 255, alpha];
                    }
                }
                SwashContent::Color | SwashContent::SubpixelMask => {
                    dst.copy_from_slice(bytemuck::cast_slice(
                        &data[src * 4..(src + width as usize) * 4],
                    ));
                }
            }
        }
        let region = [self.x as f32, self.y as f32, width as f32, height as f32];
        self.x += width;
        Ok(region)
    }
}

#[cfg(test)]
mod tests;
