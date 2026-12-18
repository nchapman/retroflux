use retroflux_core::Geometry;
use retroflux_ui::{Frame, Renderer, Ui};
use retroflux_video::{Presenter, SoftwareVideo};
use winit::window::Window;

#[derive(Default)]
pub(crate) struct Graphics {
    renderer: Option<Renderer>,
    retrying: bool,
}

impl Graphics {
    pub fn draw<M>(
        &mut self,
        presenter: &mut Presenter,
        window: &Window,
        ui: &mut Ui,
        frame: &Frame<M>,
        background: Option<(&mut SoftwareVideo, Geometry)>,
    ) -> crate::AppResult<()> {
        let size = window.inner_size();
        let load = if background.is_some() {
            wgpu::LoadOp::Load
        } else {
            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
        };
        let drawn = presenter.draw_composite(
            size.into(),
            background,
            |device, queue, format, view| {
                let renderer = self
                    .renderer
                    .get_or_insert_with(|| Renderer::new(device, format));
                Ok(render(renderer, device, queue, view, ui, frame, load)?)
            },
            || window.pre_present_notify(),
        )?;
        // Retry a stale surface even for a static page, but never spin if hidden.
        if drawn {
            self.retrying = false;
        } else if !self.retrying && size.width != 0 && size.height != 0 {
            self.retrying = true;
            window.request_redraw();
        }
        Ok(())
    }
}

fn render<M>(
    renderer: &mut Renderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    view: &wgpu::TextureView,
    ui: &mut Ui,
    frame: &Frame<M>,
    load: wgpu::LoadOp<wgpu::Color>,
) -> Result<(), String> {
    renderer.prepare(device, queue, ui, frame)?;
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
    renderer.draw(&mut pass);
    drop(pass);
    queue.submit([encoder.finish()]);
    Ok(())
}
