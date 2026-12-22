//! ES-DE 0b2897d ViewController::playViewTransition and MoveCameraAnimation.
//! Keep a clean outgoing display list, never a screenshot or a composite of
//! previous transitions. Images are shared, and stale actions never survive.
use std::time::{Duration, Instant};

use retroflux_theme::{Animation, Profile};
use retroflux_ui::{Color, Frame, Rect, Ui, Viewport};

use super::{Message, data::Key};

/// Shared cadence for continuous motion. Media and pauses use their exact deadlines.
pub(super) const FRAME: Duration = Duration::from_nanos(1_000_000_000_u64.div_ceil(60));

/// Travel in item units relative to the current selection. This avoids
/// subpixel precision loss on large lists and needs no per-item timelines.
/// ES-DE 0b2897d CarouselComponent::onCursorChanged: quadratic ease-out,
/// shortest wrap, shorten the remaining leg when reversing mid-flight.
#[derive(Default)]
pub(super) struct Camera {
    target: Option<(bool, usize, usize)>,
    pending_steps: isize,
    leg: Option<(Instant, Duration, f32)>,
    pub deadline: Option<Instant>,
}

impl Camera {
    pub fn step(&mut self, forward: bool) {
        self.pending_steps += if forward { 1 } else { -1 };
    }

    pub fn sample(&mut self, systems: bool, len: usize, index: usize, now: Instant) -> f32 {
        let mut offset = 0.;
        if let Some((start, duration, distance)) = self.leg {
            let elapsed = now.saturating_duration_since(start);
            if elapsed >= duration {
                self.leg = None;
            } else {
                offset = distance * (1. - elapsed.as_secs_f32() / duration.as_secs_f32()).powi(2);
            }
        }
        let steps = std::mem::take(&mut self.pending_steps);
        let target = (systems, len, index);
        if let Some((root, count, old)) = self.target.replace(target)
            && ((root, count, old) != target || steps != 0)
        {
            let mut delta = index as isize - old as isize;
            // With two entries either direction produces the same index. Keep
            // input direction, including steps coalesced while a scene loads.
            let directed = steps != 0 && len > 0 && (delta - steps).rem_euclid(len as isize) == 0;
            if directed {
                delta = steps;
            } else if delta.unsigned_abs() > len / 2 {
                delta -= delta.signum() * len as isize;
            }
            // Snap page jumps and listing changes, don't sweep a library.
            if root == systems && count == len && (directed || delta.unsigned_abs() == 1) {
                // At 50 ms per repeat the camera trails by over four cards.
                // Bound exceptional bursts, not ordinary accelerated scrolling.
                offset = (offset + delta as f32).clamp(-16., 16.);
            } else {
                offset = 0.;
            }
            let ms = (offset.abs() * 600.).clamp(200., 400.);
            self.leg = (offset != 0.).then_some((now, Duration::from_millis(ms as u64), offset));
        }
        self.deadline = self.leg.map(|(start, duration, _)| {
            // Asset arrivals can request extra layouts between two ticks.
            // Don't let those postpone the next tick, or replay missed ones.
            let elapsed = now.saturating_duration_since(start);
            let tick = (elapsed.as_nanos() / FRAME.as_nanos()) as u32 + 1;
            start + duration.min(FRAME * tick)
        });
        offset
    }
}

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
        let next = if transition.animation == Animation::Fade && (120.0..320.0).contains(&elapsed) {
            transition.start + Duration::from_millis(320)
        } else {
            now + FRAME
        };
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
