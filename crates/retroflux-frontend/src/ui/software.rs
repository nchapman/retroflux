//! RGB565 composition for software displays. Hosts own locks, DMA and flips;
//! the frontend selects a publication once and decides whether it needs UI.
use retroflux_core::Geometry;
use retroflux_ui::{Frame, SoftwareRenderer, Ui};
use retroflux_video::{
    FrameReceiver, FrameTiming, Rgb565, Rgb565Scaler, RotatedXrgb8888, Scale, SoftwareVideo,
};

use super::PresentedScene;
use crate::{AppResult, Draw, Presentation};

#[cfg(test)]
mod tests;

/// Draw into a compatible surface or prepare a converted scanout. Call
/// `before` once after a successful draw, immediately before submission.
pub trait SoftwareOutput {
    fn present<M>(&mut self, frame: SoftwareFrame<'_, M>, before: impl FnOnce()) -> AppResult<()>;
}

pub struct SoftwareDisplay<O> {
    pub output: O,
    /// Optional diagnostic capture of the composed scene, before panel rotation.
    /// Game save previews instead use the original published frame.
    pub capture: Option<Vec<u16>>,
    renderer: SoftwareRenderer,
    scale: Scale,
    scaler: Rgb565Scaler,
    scene: PresentedScene,
}

struct Game<'a> {
    video: &'a mut SoftwareVideo,
    geometry: Geometry,
    scale: Scale,
    scaler: &'a mut Rgb565Scaler,
}

/// One borrowed scene. The timing belongs to this selection, not to a
/// subsequent publication that might arrive while acquiring the surface.
pub struct SoftwareFrame<'a, M> {
    pub size: (u32, u32),
    pub timing: Option<FrameTiming>,
    game: Option<Game<'a>>,
    overlay: Option<(&'a mut SoftwareRenderer, &'a mut Ui, &'a Frame<M>)>,
    capture: Option<&'a mut Vec<u16>>,
}

impl<'a, M> SoftwareFrame<'a, M> {
    /// Draw into a locked RGB565 surface or an accelerator's source buffer.
    pub fn draw(self, pixels: &mut [u16], stride: usize) -> AppResult<()> {
        let mut surface = Rgb565::new(self.size, pixels, stride)?;
        if let Some(game) = self.game {
            surface.video(game.video, game.geometry, game.scale, game.scaler)?;
        } else {
            surface.clear();
        }
        if let Some((renderer, ui, frame)) = self.overlay {
            renderer.draw(ui, frame, pixels, stride)?;
        }
        if let Some(capture) = self.capture {
            capture.clear();
            for row in pixels.chunks(stride).take(self.size.1 as usize) {
                capture.extend_from_slice(&row[..self.size.0 as usize]);
            }
        }
        Ok(())
    }

    /// Finish composition before locking a rotated display. Plain gameplay
    /// defers the draw to the lock so scaling and conversion run in one pass.
    pub fn prepare_rotated(self, logical: &'a mut [u16]) -> AppResult<RotatedFrame<'a>> {
        let size = self.size;
        let source = match self {
            Self {
                game: Some(game),
                overlay: None,
                capture: None,
                ..
            } => Source::Stream(game),
            frame => {
                frame.draw(logical, size.0 as usize)?;
                Source::Composed(logical)
            }
        };
        Ok(RotatedFrame { size, source })
    }
}

enum Source<'a> {
    Stream(Game<'a>),
    Composed(&'a [u16]),
}

pub struct RotatedFrame<'a> {
    size: (u32, u32),
    source: Source<'a>,
}

impl RotatedFrame<'_> {
    pub fn streaming(&self) -> bool {
        matches!(self.source, Source::Stream(_))
    }

    pub fn write(
        self,
        scanout: &mut RotatedXrgb8888,
        pixels: &mut [u32],
        stride: usize,
    ) -> AppResult<()> {
        let target = scanout.target(self.size, pixels, stride)?;
        match self.source {
            Source::Stream(game) => {
                target.video(game.scaler, game.video, game.geometry, game.scale)?
            }
            Source::Composed(logical) => target.blit(logical, self.size.0 as usize)?,
        }
        Ok(())
    }
}

impl<O: SoftwareOutput> SoftwareDisplay<O> {
    pub fn new(output: O) -> Self {
        Self {
            output,
            capture: None,
            renderer: SoftwareRenderer::default(),
            scale: Scale::Fit,
            scaler: Rgb565Scaler::default(),
            scene: PresentedScene::Library,
        }
    }

    fn present<M>(
        &mut self,
        size: (u32, u32),
        background: Option<(&mut SoftwareVideo, Geometry)>,
        timing: Option<FrameTiming>,
        overlay: Option<(&mut Ui, &Frame<M>)>,
        before: impl FnOnce(),
    ) -> AppResult<()> {
        let scene = if overlay.is_some() {
            self.scene.with_ui(background.is_some())
        } else if background.is_some() {
            PresentedScene::Video
        } else {
            PresentedScene::Black
        };
        let frame = SoftwareFrame {
            size,
            timing,
            game: background.map(|(video, geometry)| Game {
                video,
                geometry,
                scale: self.scale,
                scaler: &mut self.scaler,
            }),
            overlay: overlay.map(|(ui, frame)| (&mut self.renderer, ui, frame)),
            capture: self.capture.as_mut(),
        };
        self.output.present(frame, before)?;
        self.scene = scene;
        Ok(())
    }
}

impl<O: SoftwareOutput> Presentation for SoftwareDisplay<O> {
    fn clear_frame(&mut self) {
        self.scale = Scale::Fit;
        self.scene = PresentedScene::Library;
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
    ) -> AppResult<Draw> {
        let (background, timing) = match frames.latest_timed() {
            Some((video, geometry, timing)) => (Some((video, geometry)), timing),
            None => (None, None),
        };
        self.present(size, background, timing, Some((ui, frame)), before)?;
        Ok(Draw {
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
            // Leave the library visible before launch. An invalidated timeline,
            // however, must retire the displayed game without counting a frame.
            if self.scene.needs_clear() {
                self.present::<()>(size, None, None, None, before)?;
            }
            return Ok(false);
        };
        self.present::<()>(size, Some((video, geometry)), timing, None, before)?;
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
        self.present(size, background, None, Some((ui, frame)), before)?;
        Ok(false)
    }
}
