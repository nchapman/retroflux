//! ES-DE 0b2897d: TextComponent horizontal loop and ScrollableContainer.
//! Use one time origin per selection, not one timer per label.
use std::collections::HashMap;
use std::time::{Duration, Instant};

use retroflux_theme::Element;
use retroflux_ui::{Rect, TextAlign, TextStyle, Viewport};

use super::Painter;
use super::data::{Key, Page};

const LABEL_BYTES: usize = 32 * 1024;

pub(super) struct Scroll {
    selection: (Key, usize, usize, u64, Viewport),
    start: Instant,
    now: Instant,
    next_frame: Instant,
    pub deadline: Option<Instant>,
    paragraphs: HashMap<String, (String, Vec<String>)>,
    remaining: usize,
}

impl Scroll {
    pub fn begin(
        previous: Option<Self>,
        page: &Page<'_>,
        index: usize,
        key: &Key,
        viewport: Viewport,
        now: Instant,
        next_frame: Instant,
    ) -> Self {
        let depth = match page {
            Page::Library(browser, _) => browser.depth(),
            Page::Demo(..) => 0,
        };
        let revision = page.revision();
        if let Some(mut scroll) = previous.filter(|s| {
            let (old_key, i, d, r, v) = &s.selection;
            old_key == key && (*i, *d, *r, *v) == (index, depth, revision, viewport)
        }) {
            scroll.now = now;
            scroll.next_frame = next_frame;
            scroll.deadline = None;
            scroll.remaining = LABEL_BYTES;
            return scroll;
        }
        Self {
            selection: (key.clone(), index, depth, revision, viewport),
            start: now,
            now,
            next_frame,
            deadline: None,
            paragraphs: HashMap::new(),
            remaining: LABEL_BYTES,
        }
    }

    // A theme can bind the same large description many times. Limit both
    // individual labels and total input per frame before case conversion.
    pub fn bounded<'a>(&mut self, value: &'a str) -> &'a str {
        let end = value.floor_char_boundary(self.remaining.min(4096));
        self.remaining -= end;
        &value[..end]
    }

    fn offset(&mut self, e: &Element, distance: f32, speed: f32, horizontal: bool) -> f32 {
        let delay = e
            .float("containerStartDelay")
            .unwrap_or(if horizontal { 1.5 } else { 4.5 })
            .clamp(0., 10.);
        let hold = if horizontal {
            0.
        } else {
            e.float("containerResetDelay").unwrap_or(7.).clamp(0., 20.)
        };
        let speed = speed
            * e.float("containerScrollSpeed")
                .unwrap_or(1.)
                .clamp(0.1, 10.);
        let travel = distance / speed;
        let cycle = delay + travel + hold;
        let phase = (self.now - self.start).as_secs_f32() % cycle;
        // Sleep through both pauses. Only moving text needs regular frames.
        let after =
            |seconds| self.now + Duration::from_secs_f32(seconds).max(Duration::from_millis(1));
        let next = if phase < delay {
            after(delay - phase)
        } else if phase >= delay + travel {
            after(cycle - phase)
        } else {
            self.next_frame
        };
        self.deadline = Some(self.deadline.map_or(next, |d| d.min(next)));
        ((phase - delay) * speed).clamp(0., distance)
    }

    pub fn horizontal(
        &mut self,
        p: &mut Painter<'_>,
        e: &Element,
        bounds: Rect,
        value: &str,
        mut style: TextStyle<'_>,
    ) -> bool {
        let width = p.canvas.text_width(value, style);
        if width <= bounds.width {
            return false;
        }
        // Font::getSizeReference uses the combined advance of A-Z.
        let speed = p
            .canvas
            .text_width("ABCDEFGHIJKLMNOPQRSTUVWXYZ", style)
            .max(1.)
            * 0.247;
        let gap = e.float("containerScrollGap").unwrap_or(1.5).clamp(0.1, 5.);
        let distance = width + speed * gap;
        let offset = self.offset(e, distance, speed, true);
        style.align = TextAlign::Left;
        p.canvas.set_clip(Some(bounds));
        for x in [bounds.x - offset, bounds.x - offset + distance] {
            p.canvas.text(
                Rect {
                    x,
                    width: width.ceil(),
                    ..bounds
                },
                value,
                style,
            );
        }
        p.canvas.set_clip(None);
        true
    }

    pub fn vertical(
        &mut self,
        p: &mut Painter<'_>,
        e: &Element,
        mut bounds: Rect,
        value: &str,
        mut style: TextStyle<'_>,
    ) -> bool {
        let line = style.size * style.line_spacing;
        if e.boolean("containerVerticalSnap").unwrap_or(true) {
            bounds.height = ((bounds.height / line).floor().max(1.) * line).min(bounds.height);
        }
        style.lines = 1;
        let (text, lines) = self.paragraphs.entry(e.name.clone()).or_default();
        if text != value {
            value.clone_into(text);
            *lines = wrap(value, |s| p.canvas.text_width(s, style) <= bounds.width);
        }
        let distance = lines.len() as f32 * line - bounds.height;
        if distance <= 0. || lines.len() < 2 {
            return false;
        }
        let columns = (bounds.width / (1.3 * style.size)).clamp(10., 40.);
        let rows = (bounds.height / line).clamp(1., 8.);
        let speed = 1000. * p.width.min(p.height) / 1080. / (4. * columns * rows / 8.);
        let offset = self.offset(e, distance, speed, false);
        p.canvas.set_clip(Some(bounds));
        let mut row = Rect {
            y: bounds.y - offset,
            height: line,
            ..bounds
        };
        for text in &self.paragraphs[&e.name].1 {
            p.canvas.text(row, text, style);
            row.y += line;
        }
        p.canvas.set_clip(None);
        true
    }
}

// Canvas measures individual runs but doesn't expose wrapped line heights.
// Find a fitting prefix, preferring whitespace and always consuming a scalar.
fn wrap(value: &str, mut fits: impl FnMut(&str) -> bool) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in value.split('\n') {
        let mut rest = paragraph.trim();
        loop {
            // Don't repeatedly shape the entire tail of a long description.
            let mut limit = 16;
            while limit < rest.len() && fits(&rest[..rest.ceil_char_boundary(limit)]) {
                limit *= 2;
            }
            let ends: Vec<_> = rest[..rest.ceil_char_boundary(limit)]
                .char_indices()
                .map(|(i, c)| i + c.len_utf8())
                .collect();
            let count = ends.partition_point(|&end| fits(&rest[..end]));
            let mut cut = ends.get(count.saturating_sub(1)).copied().unwrap_or(0);
            if cut < rest.len()
                && !rest[cut..].starts_with(char::is_whitespace)
                && let Some(i) = rest[..cut].rfind(char::is_whitespace)
            {
                cut = i;
            }
            lines.push(rest[..cut].trim_end().to_owned());
            if lines.len() == 64 {
                return lines;
            }
            rest = rest[cut..].trim_start();
            if rest.is_empty() {
                break;
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests;
