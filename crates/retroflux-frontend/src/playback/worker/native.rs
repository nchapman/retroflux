//! Same-device Wayland presentation. Only immutable UI snapshots cross to the
//! owner thread; core images stay on its device even while the menu is open.
use std::sync::{Arc, Mutex};

use crate::{AppResult, Draw, Presentation};
use retroflux_core::Geometry;
use retroflux_libretro::{LibretroSession, NativeComposition, NativeOverlay};
use retroflux_ui::{Frame, SoftwareRenderer, Ui};
use retroflux_video::{FrameReceiver, Scale, SoftwareVideo};

#[derive(Default)]
struct State {
    active: Option<bool>,
    pending: Option<(Scale, NativeComposition)>,
    draws: usize,
    has_frame: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Changes(Arc<Mutex<State>>);

impl Changes {
    fn publish(&self, scale: Scale, composition: NativeComposition) {
        self.0.lock().unwrap().pending = Some((scale, composition));
    }

    pub(super) fn connect(
        &self,
        session: &mut LibretroSession,
        video: crate::settings::Video,
    ) -> Result<(), String> {
        let active = session.presents_natively();
        if active {
            let (_, mut composition) = self
                .0
                .lock()
                .unwrap()
                .pending
                .take()
                .expect("initial display state");
            if video.scanlines == Some(true) {
                composition.effects = scanlines();
            }
            session
                .compose_native(video.scale, composition, false)
                .map_err(|e| e.to_string())?;
        }
        self.0.lock().unwrap().active = Some(active);
        Ok(())
    }

    pub(super) fn redraw(&self, session: &mut LibretroSession) -> Result<(), String> {
        let pending = self.0.lock().unwrap().pending.take();
        if let Some((scale, composition)) = pending {
            session
                .compose_native(scale, composition, true)
                .map_err(|e| e.to_string())?;
            self.record(session, false);
        }
        Ok(())
    }

    pub(super) fn invalidate(&self) {
        self.0.lock().unwrap().has_frame = false;
    }

    /// Wake the library on the first drawable game frame, not on every swap.
    pub(super) fn record(&self, session: &mut LibretroSession, stepped: bool) -> bool {
        let Some(activity) = session.take_native_presentation() else {
            return false;
        };
        let mut state = self.0.lock().unwrap();
        state.draws += activity.draws;
        let first = stepped && activity.draws > 0 && !state.has_frame;
        state.has_frame |= first;
        first
    }
}

fn scanlines() -> Arc<[String]> {
    Arc::from([include_str!("../../../../../examples/shaders/scanlines.wgsl").to_owned()])
}

/// One desktop launch. Pair with `Resources::with_native` before starting the
/// worker. Submit changes with `Game::redraw_native` after drawing the screen.
pub struct NativeDisplay {
    pub(crate) changes: Changes,
    scale: Scale,
    base: Arc<[String]>,
    composition: NativeComposition,
    renderer: SoftwareRenderer,
}

impl NativeDisplay {
    pub fn new(shaders: Vec<String>) -> Self {
        let composition = NativeComposition {
            effects: shaders.into(),
            overlay: None,
        };
        let changes = Changes::default();
        changes.publish(Scale::Fit, composition.clone());
        Self {
            changes,
            scale: Scale::Fit,
            base: composition.effects.clone(),
            composition,
            renderer: SoftwareRenderer::default(),
        }
    }

    /// None during negotiation; false releases the window to the normal sink.
    pub fn active(&self) -> Option<bool> {
        self.changes.0.lock().unwrap().active
    }

    pub fn draws(&self) -> usize {
        self.changes.0.lock().unwrap().draws
    }

    fn submit(&mut self, overlay: Option<NativeOverlay>) {
        self.composition.overlay = overlay.map(Arc::new);
        self.changes.publish(self.scale, self.composition.clone());
    }
}

impl Presentation for NativeDisplay {
    fn direct_frame(&self) -> bool {
        self.changes.0.lock().unwrap().has_frame
    }

    fn clear_frame(&mut self) {
        self.composition.overlay = None;
    }

    fn set_scale(&mut self, scale: Scale) {
        self.scale = scale;
    }

    fn set_scanlines(&mut self, enabled: bool) -> AppResult<()> {
        self.composition.effects = if enabled {
            scanlines()
        } else {
            self.base.clone()
        };
        Ok(())
    }

    fn draw_latest(
        &mut self,
        size: (u32, u32),
        _: &mut FrameReceiver,
        _: impl FnOnce(),
    ) -> AppResult<bool> {
        if size.0 != 0 && size.1 != 0 {
            self.submit(None);
        }
        Ok(false)
    }

    fn draw_overlay<M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        _: &mut FrameReceiver,
        before: impl FnOnce(),
    ) -> AppResult<Draw> {
        self.draw_ui(size, ui, frame, None, before)?;
        Ok(Draw::default())
    }

    fn draw_ui<M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        _: Option<(&mut SoftwareVideo, Geometry)>,
        _: impl FnOnce(),
    ) -> AppResult<bool> {
        if size.0 != 0 && size.1 != 0 {
            let rgba = self.renderer.draw_overlay(ui, frame)?;
            self.submit(Some(NativeOverlay::new((0, 0, size.0, size.1), rgba)?));
        }
        Ok(false)
    }
}
