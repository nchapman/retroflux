use retroflux_core::Geometry;
use retroflux_ui::{Frame, Ui};
use retroflux_video::{FrameReceiver, Scale, SoftwareVideo};

use crate::AppResult;

/// Last successful swap on a display that reuses the library surface for games.
/// A missing publication must retire gameplay and its UI, but not the library.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PresentedScene {
    Library,
    Video,
    Overlay,
    Black,
}

impl PresentedScene {
    /// Background-free UI can be the library or a menu over an invalidated
    /// frame. Only clearing the session returns a game to the library.
    pub fn with_ui(self, has_video: bool) -> Self {
        if has_video {
            Self::Video
        } else if self == Self::Library {
            Self::Library
        } else {
            Self::Overlay
        }
    }

    pub fn needs_clear(self) -> bool {
        matches!(self, Self::Video | Self::Overlay)
    }
}

/// Surface and device resources belong to the host. Screens hand off the
/// same layout and video regardless of the window system.
pub trait Presentation {
    /// A session-owned surface can display an image without publishing CPU pixels.
    fn direct_frame(&self) -> bool {
        false
    }

    /// Resolve capability or reduced-motion policy once per library launch.
    /// A constrained presenter can return Fade without changing preferences.
    fn game_transition(
        &self,
        preferred: retroflux_ui::clean::Transition,
    ) -> retroflux_ui::clean::Transition {
        preferred
    }

    fn clear_frame(&mut self);
    fn set_scale(&mut self, scale: Scale);

    /// Return whether a video publication was presented.
    fn draw_latest(
        &mut self,
        size: (u32, u32),
        frames: &mut FrameReceiver,
        before_present: impl FnOnce(),
    ) -> AppResult<bool>;

    /// Composite over the newest video without losing the timing of the
    /// selected publication. Timed scanout hosts also pass it to their swap.
    fn draw_overlay<M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        frames: &mut FrameReceiver,
        before_present: impl FnOnce(),
    ) -> AppResult<crate::Draw> {
        let Some((video, geometry, timing)) = frames.latest_timed() else {
            let retry = self.draw_ui(size, ui, frame, None, before_present)?;
            return Ok(crate::Draw {
                retry,
                presented: None,
            });
        };
        let mut presented = None;
        let retry = self.draw_ui(size, ui, frame, Some((video, geometry)), || {
            presented = timing;
            before_present()
        })?;
        Ok(crate::Draw { retry, presented })
    }

    /// Launch selects a fresh publication. Quit redraws a frozen frame
    /// without reporting another gameplay presentation.
    fn draw_transition<M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        frames: &mut FrameReceiver,
        direction: retroflux_ui::clean::Direction,
        before_present: impl FnOnce(),
    ) -> AppResult<crate::Draw> {
        if direction == retroflux_ui::clean::Direction::Launch {
            self.draw_overlay(size, ui, frame, frames, before_present)
        } else {
            let retry = self.draw_ui(size, ui, frame, frames.latest(), before_present)?;
            Ok(crate::Draw {
                retry,
                presented: None,
            })
        }
    }

    /// Composite the UI over black or a video frame. Return whether
    /// the host should schedule a retry for a stale surface.
    fn draw_ui<M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        background: Option<(&mut SoftwareVideo, Geometry)>,
        before_present: impl FnOnce(),
    ) -> AppResult<bool>;
}

#[cfg(feature = "display")]
pub struct WgpuDisplay {
    video: retroflux_video::Presenter,
    renderer: Option<retroflux_ui::Renderer>,
    redraw: retroflux_video::surface::Redraw,
}

#[cfg(feature = "display")]
impl WgpuDisplay {
    pub fn new(video: retroflux_video::Presenter) -> Self {
        Self {
            video,
            renderer: None,
            redraw: Default::default(),
        }
    }

    pub fn video(&self) -> &retroflux_video::Presenter {
        &self.video
    }
}

#[cfg(feature = "display")]
impl Presentation for WgpuDisplay {
    fn clear_frame(&mut self) {
        self.video.clear_frame();
    }

    fn set_scale(&mut self, scale: Scale) {
        self.video.set_scale(scale);
    }

    fn draw_latest(
        &mut self,
        size: (u32, u32),
        frames: &mut FrameReceiver,
        before_present: impl FnOnce(),
    ) -> AppResult<bool> {
        self.video.draw_latest(size, frames, || {
            self.redraw.presented();
            before_present();
        })
    }

    fn draw_ui<M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        background: Option<(&mut SoftwareVideo, Geometry)>,
        before_present: impl FnOnce(),
    ) -> AppResult<bool> {
        let load = if background.is_some() {
            wgpu::LoadOp::Load
        } else {
            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
        };
        let drawn = self.video.draw_composite(
            size,
            background,
            |device, queue, format, view| {
                let renderer = self
                    .renderer
                    .get_or_insert_with(|| retroflux_ui::Renderer::new(device, format));
                Ok(renderer.render_to_view(device, queue, view, ui, frame, load)?)
            },
            before_present,
        )?;
        // Retry a stale surface even for a static page, but never spin if hidden.
        if drawn {
            self.redraw.presented();
        } else if size.0 != 0 && size.1 != 0 {
            self.redraw.missed();
            return Ok(self.redraw.take());
        }
        Ok(false)
    }
}
