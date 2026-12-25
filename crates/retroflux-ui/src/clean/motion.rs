use super::{ListState, Rect, Screen, rect};
use crate::list::Slide;
use std::{ops::Range, time::Instant};

#[derive(Default)]
pub(super) struct Motion {
    now: Option<Instant>,
    active: Option<Range<Instant>>,
}

/// Positions are relative to the destination page. Include the departing
/// edge (up to two rows during rapid repeats) and clip to the list.
pub(super) struct Rows {
    pub indices: Range<usize>,
    pub first: usize,
    pub scroll: f32,
    pub band: Option<Rect>,
    pub area: Rect,
}

impl Rows {
    // Split only the rows crossed by the moving accent. Each side keeps
    // its own text/icon contrast while the rest of the list paints once.
    pub fn foreground<M>(
        &self,
        screen: &mut Screen<'_, M>,
        bounds: Rect,
        selected: bool,
        mut paint: impl FnMut(&mut Screen<'_, M>, bool),
    ) {
        let Some(band) = self.band else {
            paint(screen, selected);
            return;
        };
        let Some(row) = bounds.intersect(self.area) else {
            return;
        };
        let Some(ink) = row.intersect(band) else {
            paint(screen, false);
            return;
        };
        let bottom = ink.y + ink.height;
        for (clip, active) in [
            (rect(row.x, row.y, row.width, ink.y - row.y), false),
            (ink, true),
            (
                rect(row.x, bottom, row.width, row.y + row.height - bottom),
                false,
            ),
        ] {
            if clip.height > 0. {
                screen.canvas.set_clip(Some(clip));
                paint(screen, active);
            }
        }
        screen.canvas.set_clip(Some(self.area));
    }

    pub fn offset(&self, index: usize) -> f32 {
        let distance = index.abs_diff(self.first) as f32;
        let offset = if index < self.first {
            -distance
        } else {
            distance
        };
        offset - self.scroll
    }
}

impl<M> Screen<'_, M> {
    /// Sample every animated list in this frame at the same instant. Without
    /// this opt-in a layout is always a stationary view of the destination.
    pub fn animate_at(&mut self, now: Instant) {
        self.motion.now = Some(now);
    }

    /// The host supplies the display cadence. Stop scheduling once the final
    /// frame has been sampled, even if several frames were missed.
    pub fn animation(&self) -> Option<Range<Instant>> {
        self.motion.active.clone()
    }

    pub(super) fn rows(
        &mut self,
        state: &ListState,
        count: usize,
        area: Rect,
        height: f32,
        pitch: f32,
        radius: f32,
    ) -> Rows {
        let mut indices = state.visible();
        let first = indices.start;
        let mut scroll = 0.;
        let mut band = None;
        if let Some(slide) = self.motion.now.and_then(|now| state.slide(now)) {
            let start = slide.time;
            if self
                .motion
                .active
                .as_ref()
                .is_none_or(|range| start < range.start)
            {
                self.motion.active = Some(start..start + Slide::DURATION);
            }
            scroll = slide.scroll;
            let extra = scroll.abs().ceil() as usize;
            if scroll < 0. {
                indices.start = first.saturating_sub(extra);
            } else if scroll > 0. {
                indices.end = indices.end.saturating_add(extra).min(count);
            }
            self.canvas.set_clip(Some(area));
            let focus = (state.selected().unwrap() - first) as f32 + slide.highlight;
            let bounds = rect(area.x, area.y + pitch * focus, area.width, height);
            self.canvas.fill(bounds, self.accent, radius);
            band = Some(bounds);
        }
        Rows {
            indices,
            first,
            scroll,
            band,
            area,
        }
    }
}
