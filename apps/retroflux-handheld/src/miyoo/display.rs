use retroflux_core::Geometry;
use retroflux_frontend::{AppResult, Presentation};
use retroflux_ui::{Frame, SoftwareRenderer, Ui};
use retroflux_video::{FrameReceiver, Rgb565, Rgb565Scaler, Scale, SoftwareVideo};

use super::{Device, sdl::Video};

pub struct Screen {
    pub video: Video,
    ui: SoftwareRenderer,
    scale: Scale,
    scaler: Rgb565Scaler,
    /// Smoke only. Capture active rows before SDL takes ownership again.
    pub capture: Option<Vec<u16>>,
}

impl Screen {
    pub fn new(device: Device, native: bool) -> AppResult<Self> {
        Ok(Self {
            video: Video::open(device, native)?,
            ui: SoftwareRenderer::default(),
            scale: Scale::Fit,
            scaler: Rgb565Scaler::default(),
            capture: None,
        })
    }

    fn present(
        &mut self,
        size: (u32, u32),
        background: Option<(&mut SoftwareVideo, Geometry)>,
        timing: Option<retroflux_video::FrameTiming>,
        overlay: impl FnOnce(&mut SoftwareRenderer, &mut [u16], usize) -> AppResult<()>,
        before: impl FnOnce(),
    ) -> AppResult<()> {
        self.video.present(
            timing,
            |pixels, stride| {
                let mut surface = Rgb565::new(size, pixels, stride)?;
                if let Some((video, geometry)) = background {
                    surface.video(video, geometry, self.scale, &mut self.scaler)?;
                } else {
                    surface.clear();
                }
                overlay(&mut self.ui, pixels, stride)?;
                if let Some(capture) = &mut self.capture {
                    capture.clear();
                    for row in pixels.chunks(stride) {
                        capture.extend_from_slice(&row[..size.0 as usize]);
                    }
                }
                Ok(())
            },
            before,
        )
    }
}

impl Presentation for Screen {
    fn clear_frame(&mut self) {
        self.scale = Scale::Fit;
    }
    fn set_scale(&mut self, scale: Scale) {
        self.scale = scale;
    }

    fn draw_overlay<M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        frames: &mut FrameReceiver,
        before: impl FnOnce(),
    ) -> AppResult<retroflux_frontend::Draw> {
        let Some((video, geometry, timing)) = frames.latest_timed() else {
            self.draw_ui(size, ui, frame, None, before)?;
            return Ok(Default::default());
        };
        self.present(
            size,
            Some((video, geometry)),
            timing,
            |renderer, pixels, stride| {
                renderer.draw(ui, frame, pixels, stride)?;
                Ok(())
            },
            before,
        )?;
        Ok(retroflux_frontend::Draw {
            retry: false,
            presented: timing,
        })
    }
    fn draw_latest(
        &mut self,
        size: (u32, u32),
        frames: &mut FrameReceiver,
        before: impl FnOnce(),
    ) -> AppResult<bool> {
        let Some((video, geometry, timing)) = frames.latest_timed() else {
            return Ok(false);
        };
        if self.capture.is_none() && self.video.can_stream(size) {
            self.video.present_stream(
                |display, pitch| {
                    let mut output = super::scanout::Rows::new(display, pitch);
                    self.scaler.rows_bottom_up(
                        size,
                        video,
                        geometry,
                        self.scale,
                        |line, count| {
                            output.write(line, count);
                        },
                    )?;
                    Ok(())
                },
                before,
            )?;
        } else {
            self.present(
                size,
                Some((video, geometry)),
                timing,
                |_, _, _| Ok(()),
                before,
            )?;
        }
        Ok(true)
    }
    fn draw_ui<M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        background: Option<(&mut SoftwareVideo, Geometry)>,
        before: impl FnOnce(),
    ) -> AppResult<bool> {
        self.present(
            size,
            background,
            None,
            |renderer, pixels, stride| {
                renderer.draw(ui, frame, pixels, stride)?;
                Ok(())
            },
            before,
        )?;
        Ok(false)
    }
}
