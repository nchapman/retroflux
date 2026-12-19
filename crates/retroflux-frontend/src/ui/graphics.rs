use retroflux_core::Geometry;
use retroflux_ui::{Frame, Renderer, Ui};
use retroflux_video::{Presenter, SoftwareVideo};

#[derive(Default)]
pub struct Graphics {
    renderer: Option<Renderer>,
    retrying: bool,
}

impl Graphics {
    /// Returns true when the host should schedule one retry for a stale surface.
    pub fn draw<M>(
        &mut self,
        presenter: &mut Presenter,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        background: Option<(&mut SoftwareVideo, Geometry)>,
        pre_present: impl FnOnce(),
    ) -> Result<bool, Box<dyn std::error::Error>> {
        let load = if background.is_some() {
            wgpu::LoadOp::Load
        } else {
            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
        };
        let drawn = presenter.draw_composite(
            size,
            background,
            |device, queue, format, view| {
                let renderer = self
                    .renderer
                    .get_or_insert_with(|| Renderer::new(device, format));
                Ok(renderer.render_to_view(device, queue, view, ui, frame, load)?)
            },
            pre_present,
        )?;
        // Retry a stale surface even for a static page, but never spin if hidden.
        if drawn {
            self.retrying = false;
        } else if !self.retrying && size.0 != 0 && size.1 != 0 {
            self.retrying = true;
            return Ok(true);
        }
        Ok(false)
    }
}
