use std::collections::HashMap;
use std::sync::Arc;

use cosmic_text::SwashCache;

use super::{ImageKey, Prepared, Quad, SIDE, image_key, prepare};
use crate::{Frame, Ui};

/// Draws the most recently prepared UI into a host-owned, single-sample target.
pub struct Renderer {
    pipeline: wgpu::RenderPipeline,
    pages: Vec<Page>,
    images: HashMap<ImageKey, (Arc<[u8]>, Page)>,
    image_draws: Vec<(u32, ImageKey)>,
    srgb: bool,
    swash: SwashCache,
    instances: wgpu::Buffer,
    viewport: [u32; 2],
}

impl Renderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let srgb = format.has_srgb_suffix();
        let shader = device.create_shader_module(wgpu::include_wgsl!("../ui.wgsl"));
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
                        3 => Float32x4, 4 => Float32, 5 => Unorm8x4, 6 => Float32x4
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
            images: HashMap::new(),
            image_draws: Vec::new(),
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
        let Prepared {
            viewport,
            batches,
            images,
            quads,
        } = prepare(&mut self.swash, ui, frame, None, false)?;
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
        self.pages.resize_with(batches.len(), || {
            Page::new(device, &self.pipeline, self.srgb, SIDE, SIDE)
        });
        for (page, (atlas, range)) in self.pages.iter_mut().zip(batches) {
            page.range = range.start as u32..range.end as u32;
            page.upload(queue, bytemuck::cast_slice(&atlas.pixels), atlas.height);
        }
        // Keep only this frame's allocations alive. Identical Arcs can move,
        // resize and change paint order without re-packing or uploading them.
        let mut previous = std::mem::take(&mut self.images);
        self.image_draws.clear();
        // Reserve exact matches before recycling: a new video frame must not
        // overwrite same-sized artwork that occurs later in paint order.
        for &(index, image) in &images {
            let key = image_key(image);
            self.image_draws.push((index as u32, key));
            if let Some(entry) = previous.remove(&key) {
                self.images.insert(key, entry);
            }
        }
        let mut retired = HashMap::<_, Vec<Page>>::new();
        for ((_, w, h), (_, page)) in previous {
            retired.entry((w, h)).or_default().push(page);
        }
        for (_, image) in images {
            self.images.entry(image_key(image)).or_insert_with(|| {
                let page = retired
                    .get_mut(&(image.width, image.height))
                    .and_then(Vec::pop)
                    .unwrap_or_else(|| {
                        Page::new(device, &self.pipeline, self.srgb, image.width, image.height)
                    });
                page.upload(queue, &image.pixels, image.height);
                (image.pixels.clone(), page)
            });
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
        let mut images = self.image_draws.iter().peekable();
        for page in &self.pages {
            let mut start = page.range.start;
            while let Some(&(index, key)) = images.next_if(|(i, _)| *i < page.range.end) {
                if start < index {
                    pass.set_bind_group(0, &page.binding, &[]);
                    pass.draw(0..4, start..index);
                }
                pass.set_bind_group(0, &self.images[&key].1.binding, &[]);
                pass.draw(0..4, index..index + 1);
                start = index + 1;
            }
            if start < page.range.end {
                pass.set_bind_group(0, &page.binding, &[]);
                pass.draw(0..4, start..page.range.end);
            }
        }
    }
}

struct Page {
    texture: wgpu::Texture,
    binding: wgpu::BindGroup,
    range: std::ops::Range<u32>,
}

impl Page {
    fn new(
        device: &wgpu::Device,
        pipeline: &wgpu::RenderPipeline,
        srgb: bool,
        width: u32,
        height: u32,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("UI atlas"),
            size: wgpu::Extent3d {
                width,
                height,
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

    fn upload(&self, queue: &wgpu::Queue, pixels: &[u8], height: u32) {
        if height > 0 {
            queue.write_texture(
                self.texture.as_image_copy(),
                pixels,
                wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(self.texture.width() * 4),
                    ..Default::default()
                },
                wgpu::Extent3d {
                    height,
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

#[cfg(test)]
mod tests;
