use std::{error::Error, sync::Arc};

use retroflux_ui::{Frame, Renderer, Ui};
use wgpu::CurrentSurfaceTexture;
use winit::window::Window;

use super::menu::Message;

pub struct Graphics {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
}

impl Graphics {
    pub fn new(window: Arc<Window>) -> Result<Self, Box<dyn Error>> {
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window)?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))?;
        let config = surface
            .get_default_config(&adapter, 0, 0)
            .ok_or("no compatible surface")?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
                ..Default::default()
            }))?;
        let renderer = Renderer::new(&device, config.format);
        Ok(Self {
            surface,
            config,
            device,
            queue,
            renderer,
        })
    }

    pub fn draw(
        &mut self,
        window: &Window,
        ui: &mut Ui,
        frame: &Frame<Message>,
    ) -> Result<(), String> {
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        if (self.config.width, self.config.height) != size.into() {
            (self.config.width, self.config.height) = size.into();
            self.surface.configure(&self.device, &self.config);
        }
        let output = match self.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(output) => output,
            CurrentSurfaceTexture::Suboptimal(output) => {
                self.config.width = 0;
                output
            }
            CurrentSurfaceTexture::Outdated | CurrentSurfaceTexture::Lost => {
                self.config.width = 0;
                window.request_redraw();
                return Ok(());
            }
            CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => return Ok(()),
            CurrentSurfaceTexture::Validation => return Err("invalid UI surface".into()),
        };
        let view = output.texture.create_view(&Default::default());
        render(
            &mut self.renderer,
            &self.device,
            &self.queue,
            &view,
            ui,
            frame,
        )?;
        window.pre_present_notify();
        self.queue.present(output);
        Ok(())
    }
}

pub(crate) fn render<M>(
    renderer: &mut Renderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    view: &wgpu::TextureView,
    ui: &mut Ui,
    frame: &Frame<M>,
) -> Result<(), String> {
    renderer.prepare(device, queue, ui, frame)?;
    let mut encoder = device.create_command_encoder(&Default::default());
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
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
