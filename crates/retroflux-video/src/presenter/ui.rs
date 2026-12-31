//! Blend UI colors in display bytes, as in the software renderer and CSS.
//! Keep the game, including fractional sampling and shader passes, in its
//! original format. Only the UI attachment changes transfer function.
use super::{Geometry, Image, Presenter, Renderer, Result, SoftwareVideo, Viewport, render_pass};
use wgpu::{DownlevelFlags, TextureFormat, TextureView};

pub(super) enum Target {
    Native,
    SurfaceView,
    Staged(Option<Image>),
}

impl Target {
    pub(super) fn configure(
        config: &mut wgpu::SurfaceConfiguration,
        flags: DownlevelFlags,
    ) -> Self {
        if !config.format.has_srgb_suffix() {
            Self::Native
        } else if flags.contains(DownlevelFlags::SURFACE_VIEW_FORMATS) {
            config.view_formats.push(config.format.remove_srgb_suffix());
            Self::SurfaceView
        } else if flags.contains(DownlevelFlags::VIEW_FORMATS) {
            // Some Vulkan devices support alternate texture views but not
            // mutable swapchains. Reuse a single GPU-only composition image.
            Self::Staged(None)
        } else {
            // A downlevel device with no compatible views retains native blending.
            Self::Native
        }
    }
}

fn encoded_view(view: &TextureView, format: TextureFormat) -> TextureView {
    view.texture().create_view(&wgpu::TextureViewDescriptor {
        format: Some(format.remove_srgb_suffix()),
        ..Default::default()
    })
}

impl Presenter {
    /// Like [Self::draw_composite], but request encoded-space alpha blending for
    /// application UI. Use the callback's format for the UI pipeline, not the
    /// video format. Devices without compatible views retain native blending.
    pub fn draw_ui(
        &mut self,
        size: (u32, u32),
        background: Option<(&mut SoftwareVideo, Geometry)>,
        render: impl FnOnce(&wgpu::Device, &wgpu::Queue, TextureFormat, &TextureView) -> Result<()>,
        pre_present: impl FnOnce(),
    ) -> Result<bool> {
        self.composite(size, background, true, render, pre_present)
    }

    pub(super) fn composite(
        &mut self,
        size: (u32, u32),
        background: Option<(&mut SoftwareVideo, Geometry)>,
        encoded: bool,
        render: impl FnOnce(&wgpu::Device, &wgpu::Queue, TextureFormat, &TextureView) -> Result<()>,
        pre_present: impl FnOnce(),
    ) -> Result<bool> {
        let Some(output) = self.acquire(size)? else {
            return Ok(false);
        };
        let renderer = &mut self.renderer;
        let format = renderer.output_format;
        let use_view = encoded && !matches!(self.ui, Target::Native);
        let staged = match &mut self.ui {
            Target::Staged(cache) if encoded => {
                if cache.as_ref().is_none_or(|image| image.size() != size) {
                    // Retire the previous allocation before trying the new size.
                    *cache = None;
                    *cache = Some(renderer.ui_image(size)?);
                }
                cache.as_ref()
            }
            _ => None,
        };
        let view = staged.map_or(&output.view, |image| &image.view);
        if let Some((video, geometry)) = background {
            renderer.update(video)?;
            renderer.render(view, size, geometry, self.scale)?;
        }
        if use_view {
            render(
                &renderer.device,
                &renderer.queue,
                format.remove_srgb_suffix(),
                &encoded_view(view, format),
            )?;
        } else {
            render(&renderer.device, &renderer.queue, format, view)?;
        }
        if let Some(image) = staged {
            renderer.blit_ui(image, &output.view, size)?;
        }
        pre_present();
        self.present(output);
        Ok(true)
    }
}

impl Renderer {
    fn ui_image(&self, size: (u32, u32)) -> Result<Image> {
        super::checked(&self.device, || {
            Ok(Image::new(
                &self.device,
                &self.image_layout,
                self.output_format,
                size,
                "Menu composition",
                wgpu::TextureUsages::RENDER_ATTACHMENT,
                &[self.output_format.remove_srgb_suffix()],
            ))
        })
        .map_err(|e| format!("GPU UI composition allocation failed: {e}").into())
    }

    fn blit_ui(&self, image: &Image, output: &TextureView, size: (u32, u32)) -> Result<()> {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        image.draw(
            &mut render_pass(&mut encoder, output),
            &self.blit,
            Viewport {
                x: 0,
                y: 0,
                width: size.0,
                height: size.1,
            },
            Default::default(),
        );
        self.queue
            .submit([encoder.finish()])
            .ok_or("GPU submission failed")?;
        Ok(())
    }
}
