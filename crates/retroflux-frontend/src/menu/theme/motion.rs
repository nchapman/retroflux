//! ES-DE 0b2897d ViewController::playViewTransition and MoveCameraAnimation.
//! Keep a clean outgoing display list, never a screenshot or a composite of
//! previous transitions. Images are shared, and stale actions never survive.
use std::time::{Duration, Instant};

use retroflux_theme::{Animation, Profile};
use retroflux_ui::{Color, Frame, Rect, Ui, Viewport};

use super::{Message, data::Key};

type Layer = Frame<Message>;

#[derive(Default)]
pub(super) struct Motion {
    current: Option<(Key, Layer)>,
    active: Option<Transition>,
}

struct Transition {
    animation: Animation,
    previous: Option<Layer>,
    direction: [f32; 2],
    start: Instant,
}

impl Motion {
    pub fn waiting(&self, viewport: Viewport) -> Option<Layer> {
        let (_, frame) = self.current.as_ref()?;
        (frame.viewport() == viewport).then(|| frame.clone())
    }

    pub fn compose(
        &mut self,
        ui: &mut Ui,
        key: Key,
        profile: &Profile,
        frame: Layer,
        now: Instant,
    ) -> (Layer, Option<Instant>) {
        let viewport = frame.viewport();
        if self
            .current
            .as_ref()
            .is_some_and(|(_, f)| f.viewport() != viewport)
        {
            *self = Self::default();
        }
        if self.current.as_ref().is_none_or(|(old, _)| *old != key) {
            let (route, direction) =
                match (self.current.as_ref().map(|(k, _)| k.systems), key.systems) {
                    (None, true) => ("startupToSystem", [0., 1.]),
                    (None, false) => ("startupToGamelist", [0., 1.]),
                    (Some(true), true) => ("systemToSystem", [1., 0.]),
                    (Some(true), false) => ("systemToGamelist", [0., 1.]),
                    (Some(false), true) => ("gamelistToSystem", [0., -1.]),
                    (Some(false), false) => ("gamelistToGamelist", [1., 0.]),
                };
            let animation = profile.animation(route);
            self.active = (animation != Animation::Instant).then(|| Transition {
                animation,
                previous: self.current.take().map(|(_, f)| f),
                direction,
                start: now,
            });
        }
        let mut snapshot = frame.clone();
        snapshot.clear_targets();
        self.current = Some((key, snapshot));
        let Some(transition) = &self.active else {
            return (frame, None);
        };
        let elapsed = now
            .saturating_duration_since(transition.start)
            .as_secs_f32()
            * 1000.;
        let end = if transition.animation == Animation::Slide {
            400.
        } else {
            440.
        };
        if elapsed >= end {
            self.active = None;
            return (frame, None);
        }
        let next = now + Duration::from_millis(16);
        (transition.render(ui, frame, elapsed), Some(next))
    }
}

impl Transition {
    fn render(&self, ui: &mut Ui, mut incoming: Layer, ms: f32) -> Layer {
        let viewport = incoming.viewport();
        let (width, height) = viewport.logical_size();
        let screen = Rect {
            width,
            height,
            ..Rect::default()
        };
        let mut base = ui.canvas(viewport);
        base.fill(screen, Color::BLACK, 0.);
        let mut output = base.finish();
        if self.animation == Animation::Slide {
            let t = 1. - (1. - ms / 400.).powi(3);
            let [dx, dy] = self.direction;
            if let Some(mut outgoing) = self.previous.clone() {
                outgoing.translate(-t * dx * width, -t * dy * height);
                output.overlay(outgoing);
            }
            incoming.translate((1. - t) * dx * width, (1. - t) * dy * height);
            output.overlay(incoming);
        } else {
            if ms < 120. {
                if let Some(outgoing) = self.previous.clone() {
                    output.overlay(outgoing);
                }
            } else {
                output.overlay(incoming);
            }
            let mut shade = ui.canvas(viewport);
            let alpha = (ms.min(440. - ms) / 120.).min(1.);
            shade.fill(screen, Color([0, 0, 0, (255. * alpha).round() as u8]), 0.);
            output.overlay(shade.finish());
        }
        output
    }
}
