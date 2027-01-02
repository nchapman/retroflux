//! Worker snapshots and reset presses share one presentation clock. As in
//! RetroArch 4e43908 (runloop.c:9585–9621), reset needs a second edge inside
//! the window. The priorities and wall-clock durations here are player policy.
use super::{Control, Duration, Instant};
use retroflux_ui::clean::{Screen, Style};
use retroflux_ui::{Color, Frame, Ui, Viewport};
use retroflux_video::Scale;
use rxrust::prelude::{Observable, ObservableFactory, Observer, Shared, SharedSubjectMutRef};
use std::convert::Infallible;
use std::sync::Arc;

pub(super) struct Scene {
    source: SharedSubjectMutRef<'static, Scene, Infallible>,
    indicator: Option<Arc<str>>,
    device: Option<Arc<str>>,
    warning: Option<Arc<str>>,
    notice: Option<TimedLabel>,
    reset: Option<TimedLabel>,
    changed: bool,
    layer: Layer,
    surface: u64,
    scale: Option<Scale>,
    pending_scale: Option<Scale>,
    notify: bool,
    pub(super) pause_label: Option<Arc<str>>,
    pub(super) toast: Option<Toast>,
}

struct TimedLabel {
    end: Instant,
    text: Arc<str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layer {
    Game,
    Pause,
}

pub(super) struct Toast {
    text: Arc<str>,
    pub(super) frame: Option<Frame<()>>,
}

impl Toast {
    pub(super) fn frame(&mut self, ui: &mut Ui, viewport: Viewport, accent: Color) -> &Frame<()> {
        if self
            .frame
            .as_ref()
            .is_some_and(|frame| frame.viewport() != viewport)
        {
            self.frame = None;
        }
        self.frame.get_or_insert_with(|| {
            let mut screen = Screen::with_accent(ui, viewport, Style::Overlay, accent);
            screen.toast(&self.text, crate::ui::toast_icon(&self.text));
            screen.finish()
        })
    }
}

impl Scene {
    pub(super) fn new(scale: Option<Scale>) -> Self {
        let source: SharedSubjectMutRef<'static, Scene, Infallible> = Shared::subject_mut_ref();
        // Share the same surface generation as the HUD. Ordered replies can
        // change scale several times in one drain; only the final value paints.
        source
            .clone()
            .distinct_until_key_changed(|s| (s.surface, s.scale))
            .subscribe(|s| s.pending_scale = s.scale);
        // Pause paints its own popup. A notice can change there without
        // relabeling the game or disturbing the HUD's shaping cache.
        source
            .clone()
            .distinct_until_key_changed(|o| o.label(Layer::Pause))
            .subscribe(|o| o.pause_label = o.label(Layer::Pause));
        // Renewing an identical notice moves its deadline, not its display
        // list. A replacement surface does need the same label again.
        source
            .clone()
            .distinct_until_key_changed(|o| o.label(Layer::Game).map(|text| (o.surface, text)))
            .subscribe(|o| {
                let text = o.label(Layer::Game);
                o.notify = text.is_some() || o.toast.is_some();
                o.toast = text.map(|text| Toast { text, frame: None });
            });
        Self {
            source,
            indicator: None,
            device: None,
            warning: None,
            notice: None,
            reset: None,
            scale,
            pending_scale: None,
            changed: scale.is_some(),
            layer: Layer::Game,
            surface: 0,
            notify: false,
            pause_label: None,
            toast: None,
        }
    }

    pub(super) fn set_device(&mut self, text: Option<String>) {
        if self.device.as_deref() != text.as_deref() {
            self.device = text.map(Arc::from);
            self.changed = true;
        }
    }

    pub(super) fn set_warning(&mut self, text: Option<&str>) {
        if self.warning.as_deref() != text {
            self.warning = text.map(Arc::from);
            self.changed = true;
        }
    }

    pub(super) fn set_scale(&mut self, scale: Scale) {
        self.changed |= self.scale != Some(scale);
        self.scale = Some(scale);
    }

    pub(super) fn press_reset(&mut self, now: Instant) -> bool {
        let confirmed = self.reset.as_ref().is_some_and(|prompt| now < prompt.end);
        self.reset = (!confirmed).then(|| TimedLabel {
            end: now + Duration::from_secs(3),
            text: "Press H again to reset".into(),
        });
        self.changed = true;
        confirmed
    }

    pub(super) fn cancel_reset(&mut self) -> bool {
        let cancelled = self.reset.take().is_some();
        self.changed |= cancelled;
        cancelled
    }

    pub(super) fn apply_status(
        &mut self,
        now: Instant,
        indicator: Option<&'static str>,
        message: String,
    ) {
        if self.indicator.as_deref() != indicator {
            self.indicator = indicator.map(Arc::from);
            self.changed = true;
        }
        if self.notice.is_some() || !message.is_empty() {
            self.notice = (!message.is_empty()).then(|| TimedLabel {
                end: now + Duration::from_secs(2),
                text: message.into(),
            });
            self.changed = true;
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.surface = self.surface.wrapping_add(1);
        self.changed = true;
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.reset.iter().chain(&self.notice).map(|p| p.end).min()
    }

    fn label(&self, layer: Layer) -> Option<Arc<str>> {
        if self.layer != layer {
            return None;
        }
        // Pause paints its own warning above the normal popup.
        self.warning
            .as_ref()
            .filter(|_| layer == Layer::Game)
            .or_else(|| self.reset.as_ref().map(|popup| &popup.text))
            .or(self.device.as_ref())
            .or_else(|| self.notice.as_ref().map(|popup| &popup.text))
            .or(self.indicator.as_ref())
            .cloned()
    }

    /// Commands and replies stay ordered. Only the final presentation after
    /// the drain is observable, including when a reply resumes gameplay.
    pub(super) fn prepare(
        &mut self,
        now: Instant,
        paused: bool,
        control: &mut impl Control,
    ) -> Option<Scale> {
        let layer = if paused { Layer::Pause } else { Layer::Game };
        // Both timers keep running even when the reset prompt covers a notice.
        self.changed |= self.reset.take_if(|p| p.end <= now).is_some();
        self.changed |= self.notice.take_if(|p| p.end <= now).is_some();
        if !self.changed && self.layer == layer {
            return None;
        }
        self.changed = false;
        self.layer = layer;
        self.source.clone().next(self);
        if std::mem::take(&mut self.notify) {
            control.label(self.toast.as_ref().map(|toast| toast.text.as_ref()));
        }
        self.pending_scale.take()
    }
}

#[test]
fn warnings_and_device_feedback_preserve_pending_game_notices() {
    let mut scene = Scene::new(None);
    let mut control = super::tests::Worker::default();
    let now = Instant::now();
    scene.apply_status(now, Some("Muted"), "Saved".into());
    scene.set_device(Some("Speaker volume: 40%".into()));
    scene.press_reset(now);
    scene.set_warning(Some("Low battery"));
    scene.prepare(now, false, &mut control);
    assert_eq!(&*scene.toast.as_ref().unwrap().text, "Low battery");
    scene.set_warning(None);
    scene.prepare(now, false, &mut control);
    assert_eq!(
        &*scene.toast.as_ref().unwrap().text,
        "Press H again to reset"
    );
    scene.cancel_reset();
    scene.prepare(now, true, &mut control);
    assert!(scene.toast.is_none());
    assert_eq!(scene.pause_label.as_deref(), Some("Speaker volume: 40%"));
    scene.set_device(None);
    scene.prepare(now, false, &mut control);
    assert_eq!(&*scene.toast.as_ref().unwrap().text, "Saved");
    scene.prepare(now + Duration::from_secs(2), false, &mut control);
    assert_eq!(&*scene.toast.as_ref().unwrap().text, "Muted");
}

#[test]
fn idle_frames_do_not_publish_or_retain_a_closed_game() {
    use rxrust::Context;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    let mut overlay = Scene::new(None);
    let mut control = super::tests::Worker::default();
    let now = Instant::now();
    let seen = Arc::new(AtomicUsize::new(0));
    let weak = Arc::downgrade(&seen);
    overlay.source.clone().subscribe(move |_| {
        seen.fetch_add(1, Relaxed);
    });
    let count = overlay.source.inner().subscriber_count();
    for _ in 0..100 {
        overlay.prepare(now, false, &mut control);
    }
    assert_eq!(weak.upgrade().unwrap().load(Relaxed), 0);
    for _ in 0..100 {
        overlay.apply_status(now, Some("Muted"), String::new());
        overlay.prepare(now, false, &mut control);
    }
    assert_eq!(weak.upgrade().unwrap().load(Relaxed), 1);
    overlay.apply_status(now, Some("Muted"), "Saved".into());
    for _ in 0..100 {
        overlay.prepare(now, false, &mut control);
    }
    assert_eq!(weak.upgrade().unwrap().load(Relaxed), 2);
    for _ in 0..10 {
        overlay.prepare(now, true, &mut control);
        overlay.prepare(now, false, &mut control);
    }
    assert_eq!(overlay.source.inner().subscriber_count(), count);
    drop(overlay);
    assert!(weak.upgrade().is_none());
}
