//! GameScreen owns the same controls, layout and effects on every desktop.
//! Only UI changes travel to the native renderer. Game images and GPU objects
//! stay on the session thread, including during pause and thumbnail capture.

use std::sync::{Arc, Mutex};

use retroflux_core::Geometry;
use retroflux_frontend::Presentation;
use retroflux_libretro::{LibretroSession, NativeComposition, NativeOverlay};
use retroflux_ui::{Frame, SoftwareRenderer, Ui};
use retroflux_video::{FrameReceiver, Scale, SoftwareVideo, notification};

use super::{AppResult, settings};

#[cfg(test)]
mod tests;

#[derive(Clone, Default)]
pub(super) struct Changes(Arc<Mutex<Option<(Scale, NativeComposition)>>>);

impl Changes {
    // Keep just the latest overlay even if a resize or held key produces UI
    // faster than the GPU can present. One pending snapshot needs one wake.
    fn publish(&self, scale: Scale, composition: NativeComposition) -> bool {
        self.0
            .lock()
            .unwrap()
            .replace((scale, composition))
            .is_none()
    }

    pub fn apply(&self, session: &mut LibretroSession, redraw: bool) -> AppResult<()> {
        let update = self.0.lock().unwrap().take();
        if let Some((scale, composition)) = update {
            session.compose_native(scale, composition, redraw)?;
        }
        Ok(())
    }
}

pub(super) struct Display {
    scale: Scale,
    composition: NativeComposition,
    notification: Option<String>,
    renderer: SoftwareRenderer,
    changes: Changes,
    wake: bool,
}

impl Display {
    pub fn new(
        changes: Changes,
        scale: Scale,
        shaders: Vec<String>,
        settings: Option<settings::Video>,
    ) -> AppResult<Self> {
        let mut display = Self {
            scale,
            composition: NativeComposition {
                effects: shaders.into(),
                overlay: None,
            },
            notification: None,
            renderer: SoftwareRenderer::default(),
            changes,
            wake: false,
        };
        // The first step may finish before the first OS redraw request.
        if let Some(video) = settings {
            video.apply(&mut display, None)?;
        }
        display
            .changes
            .publish(display.scale, display.composition.clone());
        Ok(display)
    }

    fn submit(&mut self, overlay: Option<NativeOverlay>) {
        self.composition.overlay = overlay.map(Arc::new);
        self.wake |= self.changes.publish(self.scale, self.composition.clone());
    }

    pub fn take_wake(&mut self) -> bool {
        std::mem::take(&mut self.wake)
    }
}

impl Presentation for Display {
    fn clear_frame(&mut self) {
        // Dedicated to a single session; its images retire at teardown.
        self.notification = None;
        self.composition.overlay = None;
    }

    fn set_scale(&mut self, scale: Scale) {
        self.scale = scale;
    }

    fn set_scanlines(&mut self, enabled: bool) -> AppResult<()> {
        self.composition.effects = if enabled {
            Arc::from([include_str!("../../../../examples/shaders/scanlines.wgsl").to_owned()])
        } else {
            Arc::default()
        };
        Ok(())
    }

    fn set_notification(&mut self, message: Option<&str>) {
        self.notification = message.filter(|s| !s.is_empty()).map(str::to_owned);
    }

    fn draw_latest(
        &mut self,
        size: (u32, u32),
        _: &mut FrameReceiver,
        _: impl FnOnce(),
    ) -> AppResult<bool> {
        if size.0 != 0 && size.1 != 0 {
            let overlay = self
                .notification
                .as_deref()
                .map(|text| notice(text, size))
                .transpose()?;
            self.submit(overlay);
        }
        // No publication was consumed: actual present times come from the owner.
        Ok(false)
    }

    fn draw_ui<M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        _: Option<(&mut SoftwareVideo, Geometry)>,
        _: impl FnOnce(),
    ) -> AppResult<bool> {
        let rgba = self.renderer.draw_overlay(ui, frame)?;
        self.submit(Some(NativeOverlay::new((0, 0, size.0, size.1), rgba)?));
        Ok(false)
    }
}

fn notice(text: &str, size: (u32, u32)) -> Result<NativeOverlay, String> {
    let (w, h, image) = notification::rasterize(text);
    let v = notification::viewport(size, (w, h));
    let mut rgba = Vec::with_capacity((v.width * v.height * 4) as usize);
    for y in 0..v.height {
        for x in 0..v.width {
            let index = (y * h / v.height) * w + x * w / v.width;
            rgba.extend_from_slice(&image[index as usize]);
        }
    }
    NativeOverlay::new((v.x, v.y, v.width, v.height), rgba)
}
