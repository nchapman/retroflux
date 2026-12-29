//! Same-device presentation. Only immutable UI snapshots cross to the
//! owner thread; core images stay on its device even while the menu is open.
use std::sync::{Arc, Mutex};

use super::{Action, Controls, Event};
use crate::{AppResult, Draw, Presentation};
use retroflux_core::Geometry;
use retroflux_libretro::{LibretroSession, NativeComposition, NativeOverlay, NativePresentation};
use retroflux_ui::{Frame, SoftwareRenderer, Ui, clean::Transition};
use retroflux_video::{FrameReceiver, Scale, SoftwareVideo};

#[derive(Default, PartialEq, Eq)]
enum NativeFrame {
    #[default]
    Launching,
    Visible,
    NeedsClear,
    Cleared,
}

#[derive(Default)]
struct State {
    active: Option<bool>,
    hardware: bool,
    pending: Option<(Scale, NativeComposition)>,
    draws: usize,
    game_draws: usize,
    frame: NativeFrame,
    effect_unavailable: bool,
}

impl State {
    fn take_pending(&mut self) -> Option<(Scale, NativeComposition)> {
        let (scale, mut composition) = self.pending.take()?;
        // Once the worker takes an overlay it can outlive the request,
        // including when its first swap misses. Dismiss it with a real clear.
        if self.frame == NativeFrame::Cleared && composition.overlay.is_some() {
            self.frame = NativeFrame::NeedsClear;
        }
        // Queued snapshots and future overlays can still carry the rejected chain.
        if self.effect_unavailable {
            composition.effects = Arc::default();
        }
        Some((scale, composition))
    }

    fn record(&mut self, draws: usize, stepped: bool, cleared: bool) -> bool {
        self.draws += draws;
        if stepped {
            self.game_draws += draws;
        }
        // A missed swap must leave the clear eligible for a retry. A menu
        // redraw alone doesn't clear the panel when the overlay is dismissed.
        if draws == 0 {
            return false;
        }
        if stepped {
            let first = self.frame != NativeFrame::Visible;
            self.frame = NativeFrame::Visible;
            return first;
        }
        if cleared && self.frame == NativeFrame::NeedsClear {
            self.frame = NativeFrame::Cleared;
        }
        false
    }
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
            let (_, composition) = self
                .0
                .lock()
                .unwrap()
                .pending
                .take()
                .expect("initial display state");
            session
                .compose_native(video.scale, composition, false)
                .map_err(|e| e.to_string())?;
        }
        let mut state = self.0.lock().unwrap();
        state.hardware = session.uses_hardware();
        state.active = Some(active);
        Ok(())
    }

    pub(super) fn redraw(
        &self,
        session: &mut LibretroSession,
        controls: &Controls,
    ) -> Result<(), String> {
        let pending = self.0.lock().unwrap().take_pending();
        if let Some((scale, composition)) = pending {
            let cleared = composition.overlay.is_none();
            session
                .compose_native(scale, composition, true)
                .map_err(|e| e.to_string())?;
            if let Some(activity) = session.take_native_presentation() {
                self.record(controls, activity, false, cleared);
            }
        }
        Ok(())
    }

    pub(super) fn invalidate(&self) {
        self.0.lock().unwrap().frame = NativeFrame::NeedsClear;
    }

    /// Wake the library on the first drawable game frame, not on every swap.
    pub(super) fn record(
        &self,
        controls: &Controls,
        activity: NativePresentation,
        stepped: bool,
        cleared: bool,
    ) -> bool {
        let mut state = self.0.lock().unwrap();
        let first = state.record(activity.draws, stepped, cleared);
        if activity.effect_unavailable && !state.effect_unavailable {
            state.effect_unavailable = true;
            drop(state);
            // Already on the worker: handle the notice before the next event,
            // even if paused. Do not enqueue a tick or another redraw.
            controls
                .state
                .lock()
                .unwrap()
                .queue
                .push_front(Event::Action(Action::EffectUnavailable));
        }
        first
    }
}

/// One native-capable launch. Pair with `Resources::with_native` before starting the
/// worker. Submit changes with `Game::redraw_native` after drawing the screen.
pub struct NativeDisplay {
    pub(crate) changes: Changes,
    scale: Scale,
    composition: NativeComposition,
    renderer: SoftwareRenderer,
    skip_transition: bool,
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
            composition,
            renderer: SoftwareRenderer::default(),
            skip_transition: false,
        }
    }

    /// None during negotiation; false releases the window to the normal sink.
    pub fn active(&self) -> Option<bool> {
        self.changes.0.lock().unwrap().active
    }

    /// A software fallback must not keep a panel opened for a rejected request.
    pub fn uses_hardware(&self) -> bool {
        self.changes.0.lock().unwrap().hardware
    }

    /// Successful core-step presentations, excluding redraws and menu swaps.
    pub fn game_draws(&self) -> usize {
        self.changes.0.lock().unwrap().game_draws
    }

    pub fn redraws(&self) -> usize {
        let state = self.changes.0.lock().unwrap();
        state.draws - state.game_draws
    }

    pub fn draws(&self) -> usize {
        self.changes.0.lock().unwrap().draws
    }

    pub(crate) fn cover<M>(&mut self, size: (u32, u32), ui: &mut Ui, frame: &Frame<M>) {
        if self.skip_transition {
            return;
        }
        if let Err(error) = self.draw_ui(size, ui, frame, None, || {}) {
            // A valid GPU library can exceed the software compositor's
            // artwork budget. Never fail gameplay for an optional animation.
            retroflux_core::log!("Skipping native transition: {error}");
            self.skip_transition = true;
            self.submit(None);
        }
    }

    fn submit(&mut self, overlay: Option<NativeOverlay>) {
        self.composition.overlay = overlay.map(Arc::new);
        self.changes.publish(self.scale, self.composition.clone());
    }
}

impl Presentation for NativeDisplay {
    fn game_transition(&self, preferred: Transition) -> Transition {
        if self.skip_transition {
            Transition::Instant
        } else {
            preferred
        }
    }

    fn direct_frame(&self) -> bool {
        self.changes.0.lock().unwrap().frame == NativeFrame::Visible
    }

    fn clear_frame(&mut self) {
        self.composition.overlay = None;
    }

    fn set_scale(&mut self, scale: Scale) {
        self.scale = scale;
    }

    fn draw_latest(
        &mut self,
        size: (u32, u32),
        _: &mut FrameReceiver,
        _: impl FnOnce(),
    ) -> AppResult<bool> {
        let ready = {
            let state = self.changes.0.lock().unwrap();
            match state.frame {
                NativeFrame::Launching => false,
                NativeFrame::Visible | NativeFrame::NeedsClear => true,
                // Replace an overlay still queued when dismissal wins the race.
                NativeFrame::Cleared => state
                    .pending
                    .as_ref()
                    .is_some_and(|(_, c)| c.overlay.is_some()),
            }
        };
        if size.0 != 0 && size.1 != 0 && ready {
            self.submit(None);
        }
        Ok(false)
    }

    fn draw_transition<M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        _: &mut FrameReceiver,
        _: retroflux_ui::clean::Direction,
        _: impl FnOnce(),
    ) -> AppResult<Draw> {
        self.cover(size, ui, frame);
        Ok(Draw::default())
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

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_ui::{Viewport, column, image};

    #[test]
    fn rejected_effect_is_reported_once_without_an_extra_tick_or_stale_redraw() {
        for stepped in [true, false] {
            let controls = Controls::default();
            let mut display = NativeDisplay::new(vec!["bad".into()]);
            let overlay = NativeOverlay::new((0, 0, 1, 1), vec![255; 4]).unwrap();
            display.submit(Some(overlay));
            let activity = NativePresentation {
                draws: 1,
                effect_unavailable: true,
                ..Default::default()
            };
            assert_eq!(
                display.changes.record(&controls, activity, stepped, false),
                stepped
            );
            assert_eq!(display.game_draws(), usize::from(stepped));
            for _ in 0..2 {
                let (_, composition) = display.changes.0.lock().unwrap().take_pending().unwrap();
                assert!(composition.effects.is_empty());
                assert!(composition.overlay.is_some());
                display
                    .changes
                    .publish(display.scale, display.composition.clone());
            }
            assert!(!display.changes.record(&controls, activity, false, false));
            let mut state = controls.state.lock().unwrap();
            assert!(matches!(
                state.queue.pop_front(),
                Some(Event::Action(Action::EffectUnavailable))
            ));
            assert!(state.queue.is_empty());
        }
    }

    #[test]
    fn first_swap_is_covered_until_gameplay_is_ready() {
        let mut ui = crate::ui::new();
        let mut display = NativeDisplay::new(vec![]);
        let frame = ui.layout(
            Viewport::new(2, 2, 2., 1.).unwrap(),
            image::<()>(2, 2, vec![255; 16].into()),
        );
        display.cover((2, 2), &mut ui, &frame);
        // The window can receive redraw requests before the first core step.
        let (_, mut frames) = retroflux_video::frame_channel();
        display.draw_latest((2, 2), &mut frames, || {}).unwrap();
        let covered = || {
            display
                .changes
                .0
                .lock()
                .unwrap()
                .pending
                .as_ref()
                .unwrap()
                .1
                .overlay
                .is_some()
        };
        assert!(covered());
        display.changes.0.lock().unwrap().frame = NativeFrame::Visible;
        display.draw_latest((2, 2), &mut frames, || {}).unwrap();
        assert!(display.composition.overlay.is_none());
    }

    #[test]
    fn reset_requests_a_clear_without_reporting_a_game_frame() {
        let mut display = NativeDisplay::new(vec![]);
        display.changes.0.lock().unwrap().pending = None;
        display.changes.invalidate();
        let (_, mut frames) = retroflux_video::frame_channel();
        assert!(
            !display
                .draw_latest((2, 2), &mut frames, || panic!())
                .unwrap()
        );
        assert!(!display.direct_frame());
        let mut state = display.changes.0.lock().unwrap();
        assert!(state.pending.take().unwrap().1.overlay.is_none());
        assert!(!state.record(0, false, true));
        assert!(state.frame == NativeFrame::NeedsClear);
        assert!(!state.record(1, false, true));
        drop(state);
        assert_eq!(display.redraws(), 1);
        assert_eq!(display.game_draws(), 0);
        display.draw_latest((2, 2), &mut frames, || {}).unwrap();
        assert!(display.changes.0.lock().unwrap().pending.is_none());
    }

    #[test]
    fn dismissing_an_overlay_after_reset_retires_it_even_without_a_new_frame() {
        for consumed in [false, true] {
            let mut display = NativeDisplay::new(vec![]);
            let (_, mut frames) = retroflux_video::frame_channel();
            let changes = display.changes.clone();
            let mut dismiss = |display: &mut NativeDisplay, draws| {
                display.draw_latest((2, 2), &mut frames, || {}).unwrap();
                let mut state = changes.0.lock().unwrap();
                assert!(
                    state
                        .take_pending()
                        .is_some_and(|(_, c)| c.overlay.is_none())
                );
                assert!(!state.record(draws, false, true));
            };
            display.changes.invalidate();
            dismiss(&mut display, 1);

            display.submit(Some(
                NativeOverlay::new((0, 0, 1, 1), vec![255; 4]).unwrap(),
            ));
            if consumed {
                let mut state = changes.0.lock().unwrap();
                assert!(state.take_pending().unwrap().1.overlay.is_some());
                assert!(!state.record(1, false, false));
                drop(state);
                // Retry a missed swap when the overlay reached the worker.
                dismiss(&mut display, 0);
            }
            dismiss(&mut display, 1);
            display.draw_latest((2, 2), &mut frames, || {}).unwrap();
            assert!(changes.0.lock().unwrap().pending.is_none());
            assert!(!display.direct_frame());
        }
    }

    #[test]
    fn excessive_artwork_skips_only_the_transition() {
        let mut ui = crate::ui::new();
        let mut display = NativeDisplay::new(vec![]);
        let frame = ui.layout(
            Viewport::new(1, 9, 9., 1.).unwrap(),
            column((0..9).map(|_| {
                image::<()>(512, 512, vec![255; 512 * 512 * 4].into())
                    .width(1.)
                    .height(1.)
            })),
        );
        display.cover((1, 9), &mut ui, &frame);
        assert_eq!(
            display.game_transition(Transition::Reveal),
            Transition::Instant
        );
        assert!(display.composition.overlay.is_none());
        let toast = ui.layout(
            Viewport::new(1, 1, 1., 1.).unwrap(),
            image::<()>(1, 1, vec![255; 4].into()),
        );
        display
            .draw_ui((1, 1), &mut ui, &toast, None, || {})
            .unwrap();
        assert!(display.composition.overlay.is_some());
    }
}
