use super::{Color, INK, Icon, ListState, Rect, Screen, Style, TextAlign, WHITE, label, rect};
use crate::TextStyle;
use std::borrow::Cow;

/// A semantic end cap. Switch is for known boolean mappings only.
#[derive(Default)]
pub enum Trailing<'a> {
    #[default]
    None,
    Chevron,
    /// A lighter inline system name, with a separate favorite and focus indicator.
    Game {
        system: Cow<'a, str>,
        favorite: bool,
    },
    Value(Cow<'a, str>),
    /// A named button or a two-button chord, in display order.
    Binding(&'a str, Option<&'a str>),
    Switch(bool),
    Check,
    Slot(i32),
}

// The end cap after measuring the destination, before applying a slice's tint.
enum Control<'a> {
    None,
    Icon(Icon, f32),
    Switch(bool),
    Text(Rect, Cow<'a, str>, TextStyle<'static>),
    Keys([Option<(Rect, &'a str)>; 2]),
}

pub struct Row<'a, M> {
    label: Cow<'a, str>,
    action: M,
    icon: Option<Icon>,
    swatch: Option<Color>,
    steps: Option<[M; 2]>,
    trailing: Trailing<'a>,
}

impl<'a, M> Row<'a, M> {
    pub fn new(label: impl Into<Cow<'a, str>>, action: M) -> Self {
        Self {
            label: label.into(),
            action,
            icon: None,
            swatch: None,
            steps: None,
            trailing: Trailing::None,
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    /// Pair an accent sample with its text value, or with the label in a picker.
    pub fn swatch(mut self, color: Color) -> Self {
        self.swatch = Some(color);
        self
    }

    /// Give a value independent previous/next hit areas. Activating the
    /// rest of the row still opens its picker.
    pub fn steps(mut self, previous: M, next: M) -> Self {
        self.steps = Some([previous, next]);
        self
    }

    pub fn trailing(mut self, trailing: Trailing<'a>) -> Self {
        self.trailing = trailing;
        self
    }
}

impl<M> Screen<'_, M> {
    pub(super) fn list_width(&self) -> f32 {
        if self.style == Style::Pause {
            (self.content.width * 0.42)
                .min(self.viewport.height * 0.52)
                .max(self.em * 12.6)
                .min(self.content.width)
        } else {
            self.content.width
        }
    }

    /// Only materialize visible rows and the incoming edge during a scroll.
    /// The cursor remains the sole source of truth for controller focus.
    pub fn list<'b>(
        &mut self,
        state: &mut ListState,
        count: usize,
        mut build: impl FnMut(usize) -> Row<'b, M>,
    ) {
        let area = self.content;
        let pause = self.style == Style::Pause;
        let h = self.viewport.height;
        let (height, gap) = if pause {
            ((self.em * 2.44).min(h * 0.083), self.em * 0.26)
        } else {
            (self.em * 2.16, self.em * 0.18)
        };
        let pitch = height + gap;
        state.fit(count, ((area.height + gap) / pitch).floor() as usize);
        let range = state.visible();
        let width = self.list_width();
        let top = if pause {
            area.y + ((area.height + gap - range.len() as f32 * pitch) * 0.5).max(0.)
        } else {
            area.y
        };
        let track = pitch * range.len() as f32 - gap;
        let rows = self.rows(
            state,
            count,
            rect(area.x, top, width, track),
            height,
            pitch,
            self.em * 0.44,
        );
        for i in rows.indices.clone() {
            let bounds = rect(
                area.x,
                top + rows.offset(i) * pitch,
                width,
                height.min(area.height),
            );
            self.paint_row(
                i,
                bounds,
                build(i),
                Some(i) == state.selected(),
                false,
                &rows,
            );
        }
        self.canvas.set_clip(None);
        if count > range.len() && !range.is_empty() {
            let thumb = (track * range.len() as f32 / count as f32).max(self.em * 0.65);
            let y = top
                + (track - thumb) * (range.start as f32 + rows.scroll)
                    / (count - range.len()) as f32;
            self.canvas.fill(
                rect(area.x + width + self.em * 0.28, y, self.em * 0.15, thumb),
                Color([255, 255, 255, 80]),
                self.em * 0.08,
            );
        }
    }

    pub(super) fn paint_row(
        &mut self,
        index: usize,
        bounds: Rect,
        row: Row<'_, M>,
        selected: bool,
        picker: bool,
        rows: &super::motion::Rows,
    ) {
        if !self.canvas.visible(bounds) {
            if selected {
                self.canvas.focus_only(row.action);
            }
            return;
        }
        let steps = self.row_content(bounds, &row, selected, picker, rows);
        self.canvas
            .row_target(bounds, row.action, selected, rows.area, index, 0);
        if let Some(actions) = row.steps {
            for (i, (button, msg)) in steps.into_iter().zip(actions).enumerate() {
                self.canvas
                    .row_target(button, msg, false, rows.area, index, i + 1);
            }
        }
    }

    fn row_content(
        &mut self,
        bounds: Rect,
        row: &Row<'_, M>,
        selected: bool,
        picker: bool,
        rows: &super::motion::Rows,
    ) -> [Rect; 2] {
        // Lay out the destination once. The moving band changes contrast,
        // never the text metrics, visible controls or their hit areas.
        let em = self.em;
        let center = bounds.y + bounds.height * 0.5;
        let inset = if picker { 0.72 * em } else { 0.86 * em };
        let mut start = bounds.x + inset;
        let unit = em * 0.94;
        let stepped = row.steps.is_some();
        let button = (1.15 + 2. * 0.7) * unit;
        let end = bounds.x + bounds.width - if stepped { button } else { inset };
        let leading = row.icon.map(|icon| {
            let size = em * 1.15;
            let bounds = rect(start, center - size * 0.5, size, size);
            start += size + 0.7 * em;
            (icon, bounds)
        });
        // Reserve both arrows and the label's end padding before sharing
        // space. Studio's current-value has only 0.08em inline padding.
        let padding = 0.08 * unit;
        let room = if stepped {
            end - button - inset - start - 2. * padding
        } else {
            end - start
        };
        let limit = (room * 0.5).max(0.);
        let mut swatch = None;
        let (mut control, mut value) = match &row.trailing {
            Trailing::Game { .. } | Trailing::Chevron => {
                let chevron = if selected || self.style == Style::Settings {
                    Control::Icon(Icon::Chevron, end - em)
                } else {
                    Control::None
                };
                (chevron, 1.45 * em)
            }
            Trailing::Check => (Control::Icon(Icon::Check, end - em), 1.45 * em),
            Trailing::Switch(on) => (Control::Switch(*on), 2.8 * em),
            Trailing::Value(value) => {
                let mut font = label(unit, 520, WHITE);
                font.align = if stepped {
                    TextAlign::Center
                } else {
                    TextAlign::Right
                };
                let tone = if row.swatch.is_some() {
                    1.45 * unit
                } else {
                    0.
                };
                let width =
                    (self.canvas.text_width(value, font) + self.pixel).min((limit - tone).max(0.));
                let area = rect(end - width, bounds.y, width, bounds.height);
                swatch = row
                    .swatch
                    .map(|fill| (area.x - tone, unit, 0.095 * unit, fill));
                let text = Control::Text(area, Cow::Borrowed(value.as_ref()), font);
                (text, width + tone)
            }
            Trailing::Binding(first, second) => {
                let mut keys = [None; 2];
                let gap = 0.45 * unit;
                let cap_limit = if second.is_some() {
                    (limit - gap) * 0.5
                } else {
                    limit
                };
                let mut width = 0.;
                for (cap, key) in keys.iter_mut().zip(second.iter().chain([first])) {
                    if width > 0. {
                        width += gap;
                    }
                    let area = self.keycap_bounds(end - width, center, key, cap_limit);
                    *cap = Some((area, *key));
                    width += area.width;
                }
                (Control::Keys(keys), width)
            }
            Trailing::Slot(slot) => {
                let mut font = label(em * 0.9, 650, WHITE);
                font.align = TextAlign::Right;
                let area = rect(end - em * 2., bounds.y, 2. * em, bounds.height);
                let text = Control::Text(area, Cow::Owned(slot.to_string()), font);
                (text, 1.75 * em)
            }
            _ => (Control::None, 0.),
        };
        if let Some(fill) = row.swatch
            && swatch.is_none()
        {
            swatch = Some((start + 0.09 * em, 0.82 * em, 0.09 * em, fill));
            start += em * 1.5;
        }
        let mut steps = [Rect::default(); 2];
        if stepped {
            // Center the entire group, including any tone or keycaps, in
            // the same button that separates the two pointer targets.
            // On a narrow pause list even the minimum must leave label space.
            let minimum = (5.6 * unit)
                .min(self.viewport.width * 0.16)
                .min(limit + 2. * padding);
            let width = (value + 2. * padding).max(minimum);
            let shift = (width - value) * 0.5;
            match &mut control {
                Control::Text(area, ..) => area.x -= shift,
                Control::Keys(keys) => {
                    for (area, _) in keys.iter_mut().flatten() {
                        area.x -= shift;
                    }
                }
                _ => {}
            }
            if let Some((x, ..)) = &mut swatch {
                *x -= shift;
            }
            steps = [end - width - button, end].map(|x| rect(x, bounds.y, button, bounds.height));
            value = width + button + inset;
        } else if matches!(row.trailing, Trailing::Value(_) | Trailing::Binding(..)) {
            value += 0.65 * em;
        }
        let mut area = rect(
            start,
            bounds.y,
            (end - start - value).max(0.),
            bounds.height,
        );
        let weight = if picker { 530 } else { 520 };
        let favorite = matches!(row.trailing, Trailing::Game { favorite: true, .. });
        if favorite {
            area.width = (area.width - 1.65 * em).max(0.);
        }
        let system = match &row.trailing {
            Trailing::Game { system, .. } if !system.is_empty() => {
                let font = label(em * 0.82, 430, WHITE);
                let gap = 0.7 * em;
                let title =
                    self.canvas.text_width(&row.label, label(em, weight, WHITE)) + self.pixel;
                // Never shorten either label when both fit. On a crowded row,
                // protect the game name while keeping the system identifiable.
                let room = (area.width - gap).max(0.);
                let width = (self.canvas.text_width(system, font) + self.pixel)
                    .min((room - title).max(room * 0.4));
                area.width = title.min(room - width);
                let tag = rect(start + area.width + gap, bounds.y, width, bounds.height);
                Some((tag, system, font))
            }
            _ => None,
        };

        rows.foreground(self, bounds, selected, |screen, ink| {
            if ink && rows.band.is_none() {
                screen
                    .canvas
                    .fill(bounds, screen.accent, em * if picker { 0.48 } else { 0.44 });
            } else if !ink && !picker && screen.style != Style::Pause {
                screen
                    .canvas
                    .fill(bounds, Color([255, 255, 255, 14]), em * 0.44);
            }
            let color = if ink { INK } else { WHITE };
            if let Some((icon, bounds)) = leading {
                icon.draw(&mut screen.canvas, bounds, color);
            }
            if favorite {
                Icon::HeartFilled.draw(
                    &mut screen.canvas,
                    rect(end - em * 2.64, center - em * 0.45, em * 0.9, em * 0.9),
                    color,
                );
            }
            if let Some((tag, system, mut font)) = system {
                font.color = color;
                font.color.0[3] = 174;
                screen.canvas.text(tag, system, font);
            }
            match control {
                Control::None => {}
                Control::Icon(icon, x) => icon.draw(
                    &mut screen.canvas,
                    rect(x, center - em * 0.5, em, em),
                    color,
                ),
                Control::Switch(on) => screen.switch(end, center, on, ink),
                Control::Text(bounds, ref value, mut font) => {
                    font.color = color;
                    screen.canvas.text(bounds, value, font);
                }
                Control::Keys(keys) => {
                    for (bounds, key) in keys.into_iter().flatten() {
                        screen.keycap(bounds, key, color, ink);
                    }
                }
            }
            if let Some((x, size, rim, fill)) = swatch {
                let outer = size + 2. * rim;
                screen.canvas.fill(
                    rect(x - rim, center - outer * 0.5, outer, outer),
                    color,
                    outer * 0.5,
                );
                screen
                    .canvas
                    .fill(rect(x, center - size * 0.5, size, size), fill, size * 0.5);
            }
            if stepped {
                let size = 1.15 * unit;
                let mut tint = color;
                tint.0[3] = 191;
                for (button, icon) in steps.into_iter().zip([Icon::Back, Icon::Chevron]) {
                    let x = button.x + (button.width - size) * 0.5;
                    icon.draw(
                        &mut screen.canvas,
                        rect(x, center - size * 0.5, size, size),
                        tint,
                    );
                }
            }
            screen
                .canvas
                .text(area, &row.label, label(em, weight, color));
        });
        steps
    }

    fn keycap_bounds(&mut self, end: f32, center: f32, key: &str, limit: f32) -> Rect {
        let size = self.em * 0.81;
        let width = self.canvas.text_width(key, label(size, 680, WHITE));
        let w = (width + size * 0.88)
            .clamp(size * 1.9, size * 5.)
            .min(limit.max(0.));
        rect(end - w, center - size * 0.77, w, size * 1.54)
    }

    fn keycap(&mut self, outer: Rect, key: &str, color: Color, ink: bool) {
        let size = self.em * 0.81;
        let mut font = label(size, 680, color);
        font.align = TextAlign::Center;
        self.canvas.fill(outer, color, size * 0.36);
        let p = self.pixel;
        let inner = rect(
            outer.x + p,
            outer.y + p,
            outer.width - 2. * p,
            outer.height - 2. * p,
        );
        self.canvas.fill(
            inner,
            if ink {
                self.accent
            } else {
                Color::rgb(30, 38, 44)
            },
            size * 0.3,
        );
        self.canvas.text(outer, key, font);
    }

    fn switch(&mut self, end: f32, center: f32, on: bool, ink: bool) {
        let (track, knob) = match (on, ink) {
            (true, true) => (INK, self.accent),
            (true, false) => (self.accent, INK),
            (false, true) => (Color([0, 0, 0, 51]), WHITE),
            (false, false) => (Color([255, 255, 255, 56]), WHITE),
        };
        let em = self.em;
        self.canvas.fill(
            rect(end - 2.1 * em, center - 0.61 * em, 2.1 * em, 1.22 * em),
            track,
            em * 0.61,
        );
        let x = end - if on { 1.07 * em } else { 1.95 * em };
        self.canvas.fill(
            rect(x, center - 0.46 * em, 0.92 * em, 0.92 * em),
            knob,
            0.46 * em,
        );
    }
}

#[cfg(test)]
mod tests;
