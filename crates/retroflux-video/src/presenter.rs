use std::error::Error;

use retroflux_core::Geometry;
use wgpu::CurrentSurfaceTexture;

use crate::{Scale, SoftwareVideo, Upload, Viewport};

mod notification;

#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// A window surface and its most recent software frame. No graphics handles
/// cross into the core or its callbacks.
pub struct Presenter {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    scale: Scale,
}

impl Presenter {
    pub fn new(window: impl Into<wgpu::SurfaceTarget<'static>>, scale: Scale) -> Result<Self> {
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window)?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))?;
        // Defer configuration until the first non-empty physical window size.
        let mut config = surface
            .get_default_config(&adapter, 0, 0)
            .ok_or("no compatible GPU window format")?;
        config.present_mode = wgpu::PresentMode::AutoVsync;
        let renderer = Renderer::new(&adapter, config.format)?;
        Ok(Self {
            surface,
            config,
            renderer,
            scale,
        })
    }

    /// Show the first 80 characters as a single line of uppercase ASCII on
    /// subsequent draws. Unsupported characters appear as `?`. Pass `None`
    /// or an empty string to clear it. The caller handles redraws and expiry.
    pub fn set_notification(&mut self, message: Option<&str>) {
        self.renderer.set_notification(message);
    }

    /// Release the previous session's image and overlays without recreating
    /// the surface, device or pipelines.
    pub fn clear_frame(&mut self) {
        self.renderer.image = None;
        self.set_notification(None);
    }

    /// Redraw the last image even if no new core frame arrived. Leave the
    /// latest upload pending until we have a drawable, not an unbounded queue
    /// of texture writes while the window is hidden.
    pub fn draw(
        &mut self,
        size: (u32, u32),
        video: &mut SoftwareVideo,
        geometry: Geometry,
        pre_present: impl FnOnce(),
    ) -> Result<bool> {
        let Some(output) = self.acquire(size)? else {
            return Ok(false);
        };
        if let Some(upload) = video.take_upload()? {
            self.renderer.upload(upload)?;
        }
        let view = output.texture.create_view(&Default::default());
        self.renderer.render(&view, size, geometry, self.scale)?;
        pre_present();
        self.renderer.queue.present(output);
        Ok(self.renderer.image.is_some())
    }

    /// Present application graphics instead of a video frame on the same
    /// surface. The callback submits its own commands before presentation.
    pub fn draw_custom(
        &mut self,
        size: (u32, u32),
        render: impl FnOnce(
            &wgpu::Device,
            &wgpu::Queue,
            wgpu::TextureFormat,
            &wgpu::TextureView,
        ) -> Result<()>,
        pre_present: impl FnOnce(),
    ) -> Result<bool> {
        self.draw_composite(size, None, render, pre_present)
    }

    /// Submit an optional software frame first so the caller can composite
    /// translucent controls over it using a load pass on the same drawable.
    pub fn draw_composite(
        &mut self,
        size: (u32, u32),
        background: Option<(&mut SoftwareVideo, Geometry)>,
        render: impl FnOnce(
            &wgpu::Device,
            &wgpu::Queue,
            wgpu::TextureFormat,
            &wgpu::TextureView,
        ) -> Result<()>,
        pre_present: impl FnOnce(),
    ) -> Result<bool> {
        let Some(output) = self.acquire(size)? else {
            return Ok(false);
        };
        let view = output.texture.create_view(&Default::default());
        if let Some((video, geometry)) = background {
            if let Some(upload) = video.take_upload()? {
                self.renderer.upload(upload)?;
            }
            self.renderer.render(&view, size, geometry, self.scale)?;
        }
        render(
            &self.renderer.device,
            &self.renderer.queue,
            self.config.format,
            &view,
        )?;
        pre_present();
        self.renderer.queue.present(output);
        Ok(true)
    }

    fn acquire(&mut self, size: (u32, u32)) -> Result<Option<wgpu::SurfaceTexture>> {
        if size.0 == 0 || size.1 == 0 {
            return Ok(None);
        }
        if (self.config.width, self.config.height) != size {
            self.renderer.check_size(size)?;
            (self.config.width, self.config.height) = size;
            self.surface.configure(&self.renderer.device, &self.config);
        }
        let output = match self.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(output) => output,
            CurrentSurfaceTexture::Suboptimal(output) => {
                self.config.width = 0;
                output
            }
            CurrentSurfaceTexture::Outdated => {
                self.config.width = 0;
                return Ok(None);
            }
            CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => return Ok(None),
            CurrentSurfaceTexture::Lost => return Err("lost GPU window surface".into()),
            CurrentSurfaceTexture::Validation => return Err("invalid GPU window surface".into()),
        };
        Ok(Some(output))
    }
}

struct Image {
    texture: wgpu::Texture,
    binding: wgpu::BindGroup,
}

struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    source_format: wgpu::TextureFormat,
    image: Option<Image>,
    notification: Option<Image>,
    pending_notification: Option<String>,
}

impl Renderer {
    fn new(adapter: &wgpu::Adapter, format: wgpu::TextureFormat) -> Result<Self> {
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
                ..Default::default()
            }))?;
        let shader = device.create_shader_module(wgpu::include_wgsl!("frame.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Software frame"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: None,
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: None,
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        // Match the surface transfer function so sRGB output doesn't apply
        // a second gamma correction to the core's already encoded colors.
        let source_format = if format.has_srgb_suffix() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        Ok(Self {
            device,
            queue,
            pipeline,
            source_format,
            image: None,
            notification: None,
            pending_notification: None,
        })
    }

    fn check_size(&self, (width, height): (u32, u32)) -> Result<()> {
        let limit = self.device.limits().max_texture_dimension_2d;
        if width.max(height) > limit {
            return Err(format!("{width}x{height} exceeds GPU dimension limit {limit}").into());
        }
        Ok(())
    }

    fn set_notification(&mut self, message: Option<&str>) {
        // As with video, only enqueue a GPU write once we have a drawable.
        self.notification = None;
        self.pending_notification = message
            .filter(|text| !text.is_empty())
            .map(|text| text.chars().take(80).collect());
    }

    fn create_image(&self, width: u32, height: u32, label: &str) -> Image {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.source_format,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        let binding = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        Image { texture, binding }
    }

    fn upload(&mut self, (width, height, pixels): Upload<'_>) -> Result<()> {
        if self
            .image
            .as_ref()
            .is_none_or(|image| image.size() != (width, height))
        {
            self.check_size((width, height))?;
            self.image = Some(self.create_image(width, height, "Core pixels"));
        }
        self.image.as_ref().unwrap().write(&self.queue, pixels);
        Ok(())
    }

    fn render(
        &mut self,
        target: &wgpu::TextureView,
        size: (u32, u32),
        geometry: Geometry,
        scale: Scale,
    ) -> Result<()> {
        if let Some(message) = self.pending_notification.take() {
            let (width, height, pixels) = notification::rasterize(&message);
            let image = self.create_image(width, height, "Notification");
            image.write(&self.queue, pixels.as_flattened());
            self.notification = Some(image);
        }
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            if let Some(image) = &self.image {
                let rect =
                    Viewport::fit(size, image.size(), geometry, scale).ok_or("invalid viewport")?;
                image.draw(&mut pass, rect);
            }
            if let Some(image) = &self.notification {
                image.draw(&mut pass, notification::viewport(size, image.size()));
            }
        }
        self.queue
            .submit([encoder.finish()])
            .ok_or("GPU submission failed")?;
        Ok(())
    }
}

impl Image {
    fn size(&self) -> (u32, u32) {
        (self.texture.width(), self.texture.height())
    }

    fn write(&self, queue: &wgpu::Queue, pixels: &[u8]) {
        queue.write_texture(
            self.texture.as_image_copy(),
            pixels,
            wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(self.texture.width() * 4),
                ..Default::default()
            },
            self.texture.size(),
        );
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>, rect: Viewport) {
        pass.set_viewport(
            rect.x as f32,
            rect.y as f32,
            rect.width as f32,
            rect.height as f32,
            0.0,
            1.0,
        );
        pass.set_bind_group(0, &self.binding, &[]);
        pass.draw(0..3, 0..1);
    }
}
