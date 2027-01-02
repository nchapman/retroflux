//! Same-device presentation. Only immutable UI snapshots cross to the
//! owner thread; core images stay on its device even while the menu is open.
use std::sync::{Arc, Mutex, Weak};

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
    deferred: Option<(Scale, NativeComposition)>,
    draws: usize,
    game_draws: usize,
    last_overlay: Option<(Weak<NativeOverlay>, bool)>,
    frame: NativeFrame,
    effect_unavailable: bool,
}

impl State {
    fn take_pending(&mut self) -> Option<(Scale, NativeComposition)> {
        // Always retire the older snapshot, even when the newer swap misses.
        let deferred = self.deferred.take();
        let (scale, mut composition) = self.pending.take().or(deferred)?;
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
        self.deferred = None;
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

    fn take_redraw(&self, playing: bool) -> Option<(Scale, NativeComposition, bool)> {
        let mut state = self.0.lock().unwrap();
        if playing && state.pending.is_none() {
            return None;
        }
        let (scale, composition) = state.take_pending()?;
        // RetroArch 69a4f0e gfx/drivers/vulkan.c:5015–5030 draws messages
        // in the game pass. An extra vsynced swap here can starve the same
        // worker that feeds audio. Paused UI and clears have no frame due.
        let redraw = !playing || state.frame != NativeFrame::Visible;
        if !redraw {
            state.deferred = Some((scale, composition.clone()));
        }
        Some((scale, composition, redraw))
    }

    pub(super) fn redraw(
        &self,
        session: &mut LibretroSession,
        controls: &Controls,
        playing: bool,
    ) -> Result<(), String> {
        if let Some((scale, composition, redraw)) = self.take_redraw(playing) {
            let overlay = composition.overlay.as_ref().map(Arc::downgrade);
            session
                .compose_native(scale, composition, redraw)
                .map_err(|e| e.to_string())?;
            if redraw && let Some(activity) = session.take_native_presentation() {
                self.record(controls, activity, false, overlay.is_none());
                if let Some(overlay) = overlay {
                    self.record_overlay(overlay, activity.draws);
                }
            }
        }
        Ok(())
    }

    fn record_overlay(&self, overlay: Weak<NativeOverlay>, draws: usize) {
        self.0.lock().unwrap().last_overlay = Some((overlay, draws != 0));
    }

    // A core can repeat the last image without swapping, or pause before
    // its next step. In either case redraw the retained image once.
    pub(super) fn flush_deferred(
        &self,
        session: &mut LibretroSession,
        controls: &Controls,
    ) -> Result<(), String> {
        if self.0.lock().unwrap().deferred.is_some() {
            self.redraw(session, controls, false)?;
        }
        Ok(())
    }

    pub(super) fn invalidate(&self) {
        let mut state = self.0.lock().unwrap();
        state.deferred = None;
        state.frame = NativeFrame::NeedsClear;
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

    /// Result of redrawing this exact overlay without stepping the core.
    /// An older swap can finish after submission, so draw counts alone
    /// cannot confirm a particular Pause screen.
    pub fn overlay_redraw(&self) -> Option<bool> {
        let current = self.composition.overlay.as_ref()?;
        let state = self.changes.0.lock().unwrap();
        let (attempted, swapped) = state.last_overlay.as_ref()?;
        std::ptr::eq(attempted.as_ptr(), Arc::as_ptr(current)).then_some(*swapped)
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

// Keep the shared layout and rasterizer, but don't upload a full screen of
// transparent pixels on the audio-producing thread for every toast change.
fn hud_pixels(size: (u32, u32), rgba: Vec<u8>) -> ((u32, u32, u32, u32), Vec<u8>) {
    let (width, height) = (size.0 as usize, size.1 as usize);
    if width == 0 || width.checked_mul(height).and_then(|n| n.checked_mul(4)) != Some(rgba.len()) {
        // Leave invalid extents for NativeOverlay::new to reject.
        return ((0, 0, size.0, size.1), rgba);
    }
    let mut left = width;
    let mut right = 0;
    let mut top = height;
    let mut bottom = 0;
    for (y, row) in rgba.chunks_exact(width * 4).enumerate() {
        let pixels = row.as_chunks::<4>().0;
        if let Some(x) = pixels.iter().position(|p| p[3] != 0) {
            left = left.min(x);
            right = right.max(pixels.iter().rposition(|p| p[3] != 0).unwrap() + 1);
            top = top.min(y);
            bottom = y + 1;
        }
    }
    if right == 0 {
        return ((0, 0, 1, 1), vec![0; 4]);
    }
    // Vulkan can reuse the texture while the extent stays fixed. Bucket
    // small width changes (e.g. 7% to 10%) rather than reallocating it.
    const BUCKET: usize = 64;
    left = left / BUCKET * BUCKET;
    right = right.next_multiple_of(BUCKET).min(width);
    if right - left == width && bottom - top == height {
        return ((0, 0, size.0, size.1), rgba);
    }
    let mut data = Vec::with_capacity((right - left) * (bottom - top) * 4);
    for row in rgba[top * width * 4..bottom * width * 4].chunks_exact(width * 4) {
        data.extend_from_slice(&row[left * 4..right * 4]);
    }
    (
        (
            left as u32,
            top as u32,
            (right - left) as u32,
            (bottom - top) as u32,
        ),
        data,
    )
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
        _: impl FnOnce(),
    ) -> AppResult<Draw> {
        if size.0 != 0 && size.1 != 0 {
            let (rect, rgba) = hud_pixels(size, self.renderer.draw_overlay(ui, frame)?);
            self.submit(Some(NativeOverlay::new(rect, rgba)?));
        }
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
    fn sparse_hud_upload_preserves_position_and_premultiplied_pixels() {
        let mut pixels = vec![0; 640 * 480 * 4];
        for (x, y, color) in [
            (470, 26, [0, 0, 0, 1]),
            (613, 58, [12, 7, 5, 32]),
            (495, 56, [255; 4]),
        ] {
            let start = (640 * y + x) * 4;
            pixels[start..start + 4].copy_from_slice(&color);
        }
        let ((left, top, width, height), upload) = hud_pixels((640, 480), pixels.clone());
        assert!(
            upload.len() < pixels.len() / 10,
            "toast uploads the whole screen"
        );
        assert_eq!(upload.len(), (width * height * 4) as usize);
        let mut restored = vec![0; pixels.len()];
        for (i, row) in upload.chunks_exact(width as usize * 4).enumerate() {
            let start = ((i + top as usize) * 640 + left as usize) * 4;
            restored[start..start + row.len()].copy_from_slice(row);
        }
        assert!(restored == pixels);
    }

    #[test]
    fn hud_clips_padding_at_the_right_edge_and_accepts_empty_layers() {
        let mut pixels = vec![0; 65 * 4];
        pixels[64 * 4 + 3] = 1;
        assert_eq!(
            hud_pixels((65, 1), pixels),
            ((64, 0, 1, 1), vec![0, 0, 0, 1])
        );
        assert_eq!(hud_pixels((2, 2), vec![0; 16]), ((0, 0, 1, 1), vec![0; 4]));
        let (rect, data) = hud_pixels((2, 2), vec![0; 15]);
        assert!(NativeOverlay::new(rect, data).is_err());
    }

    #[test]
    fn playing_hud_and_dismissal_do_not_swap_between_game_frames() {
        let mut display = NativeDisplay::new(vec![]);
        let changes = display.changes.clone();
        let (_, mut frames) = retroflux_video::frame_channel();
        let mut ui = crate::ui::new();
        let frame = ui.layout(
            Viewport::new(2, 2, 2., 1.).unwrap(),
            image::<()>(2, 2, vec![255; 16].into()),
        );
        changes.0.lock().unwrap().record(1, true, false);
        for playing in [true, false] {
            display
                .draw_overlay((2, 2), &mut ui, &frame, &mut frames, || {})
                .unwrap();
            let (_, update, swap) = changes.take_redraw(playing).unwrap();
            assert!(update.overlay.is_some());
            assert_eq!(
                swap, !playing,
                "HUD must share the next game swap only during play"
            );
            display.draw_latest((2, 2), &mut frames, || {}).unwrap();
            let (_, update, swap) = changes.take_redraw(playing).unwrap();
            assert!(update.overlay.is_none());
            assert_eq!(swap, !playing);
        }
        changes.invalidate();
        display.draw_latest((2, 2), &mut frames, || {}).unwrap();
        assert!(
            changes.take_redraw(true).unwrap().2,
            "reset still needs a clear"
        );
    }

    #[test]
    fn a_repeated_frame_still_gets_the_deferred_overlay() {
        let mut display = NativeDisplay::new(vec![]);
        let changes = display.changes.clone();
        changes.0.lock().unwrap().record(1, true, false);
        for draws in [0, 1] {
            display.submit(Some(
                NativeOverlay::new((0, 0, 1, 1), vec![255; 4]).unwrap(),
            ));
            assert!(!changes.take_redraw(true).unwrap().2);
            changes.0.lock().unwrap().record(draws, true, false);
            assert_eq!(changes.take_redraw(false).is_some(), draws == 0);
            assert!(changes.take_redraw(false).is_none());
        }
    }

    #[test]
    fn missed_dismissal_cannot_replay_an_older_deferred_toast() {
        let mut display = NativeDisplay::new(vec![]);
        let changes = display.changes.clone();
        changes.0.lock().unwrap().record(1, true, false);
        display.submit(Some(
            NativeOverlay::new((0, 0, 1, 1), vec![255; 4]).unwrap(),
        ));
        assert!(!changes.take_redraw(true).unwrap().2);
        display.submit(None);
        assert!(changes.take_redraw(false).unwrap().1.overlay.is_none());
        changes.0.lock().unwrap().record(0, false, true);
        assert!(changes.take_redraw(false).is_none());
    }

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
    fn only_the_requested_overlay_swap_confirms_pause() {
        let mut display = NativeDisplay::new(vec![]);
        let changes = display.changes.clone();
        let submit = |display: &mut NativeDisplay| {
            display.submit(Some(
                NativeOverlay::new((0, 0, 1, 1), vec![255; 4]).unwrap(),
            ));
            let (_, composition, redraw) = changes.take_redraw(false).unwrap();
            assert!(redraw);
            Arc::downgrade(composition.overlay.as_ref().unwrap())
        };
        let older = submit(&mut display);
        let pause = submit(&mut display);
        changes.record_overlay(older, 1);
        assert_eq!(display.overlay_redraw(), None);
        changes.record_overlay(pause, 0);
        assert_eq!(display.overlay_redraw(), Some(false));
        let retry = submit(&mut display);
        assert_eq!(display.overlay_redraw(), None);
        changes.record_overlay(retry, 1);
        assert_eq!(display.overlay_redraw(), Some(true));
    }

    #[test]
    fn native_pause_submits_interactive_redraws_before_any_game_frame() {
        use super::super::{Playback, Player};
        use crate::{Application, Platform, menu::Menu, pause::Key, playback::Game};
        let mut display = NativeDisplay::new(vec![]);
        let changes = display.changes.clone();
        changes.invalidate();
        let controls = Arc::new(Controls {
            native: Some(changes.clone()),
            ..Default::default()
        });
        let playback = Playback {
            controls: controls.clone(),
            worker: None,
        };
        let (_, frames) = Player::new(std::time::Instant::now());
        let mut app = Application::new(Platform::Handheld, Menu::default());
        let mut game = Game::new(Platform::Handheld, "Pulse".into(), playback, frames);
        game.menu_key(Key::Toggle);
        game.set_active(true);
        app.start(Ok(game));
        for key in [None, Some(Key::Down), Some(Key::Up)] {
            if let Some(key) = key {
                app.game().unwrap().menu_key(key);
            }
            assert!(!app.game().unwrap().running());
            let draw = app.draw(&mut display, (640, 480), || {}).unwrap();
            assert!(draw.presented.is_none());
            app.game().unwrap().redraw_native();
            let (_, composition, redraw) = changes.take_redraw(false).unwrap();
            assert!(redraw && composition.overlay.is_some());
            assert!(!changes.0.lock().unwrap().record(1, false, false));
            assert!(!display.direct_frame());
        }
        assert_eq!((display.redraws(), display.game_draws()), (3, 0));
        let game = app.game().unwrap();
        game.menu_key(Key::Accept);
        assert!(game.running());
        let mut pending = controls.state.lock().unwrap();
        assert!(matches!(
            pending.queue.pop_back(),
            Some(Event::Control(super::super::Command::Resume))
        ));
        assert!(
            pending
                .queue
                .iter()
                .all(|e| matches!(e, Event::Redraw | Event::Action(Action::Preview)))
        );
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
