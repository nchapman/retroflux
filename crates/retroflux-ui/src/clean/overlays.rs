use super::{Color, Hint, Icon, MUTED, Rect, Screen, TextAlign, TextStyle, WHITE, label, rect};
use std::sync::Arc;

fn centered(size: f32, weight: u16, color: Color, lines: usize) -> TextStyle<'static> {
    TextStyle {
        align: TextAlign::Center,
        lines,
        ..label(size, weight, color)
    }
}

impl<M> Screen<'_, M> {
    pub fn message(&mut self, text: &str) {
        let lines = (self.content.height / (self.em * 1.15))
            .floor()
            .clamp(1., 6.) as usize;
        self.canvas
            .text(self.content, text, centered(self.em, 530, MUTED, lines));
    }

    pub(super) fn panel(&mut self, bounds: Rect, color: Color, radius: f32) {
        self.canvas.fill(bounds, Color([255, 255, 255, 40]), radius);
        let p = self.pixel;
        self.canvas.fill(
            rect(
                bounds.x + p,
                bounds.y + p,
                bounds.width - 2. * p,
                bounds.height - 2. * p,
            ),
            color,
            (radius - p).max(0.),
        );
    }

    /// Non-modal notification. The caller owns its lifetime.
    pub fn toast(&mut self, text: &str, icon: Icon) {
        let size = (self.em * (2.03 / 2.55))
            .max(self.pixel * 11.)
            .min(self.viewport.width * 0.05);
        let mut font = label(size, 550, WHITE);
        font.line_spacing = 1.35;
        font.tracking = -0.01;
        let width = self.canvas.text_width(text, font) + self.pixel;
        let full = self.viewport;
        let edge = self.edge;
        let limit = if self.style == super::Style::Overlay {
            0.88
        } else {
            0.48
        };
        let ideal = width + size * 3.85;
        let w = ideal.min(full.width * limit).min(full.width - 2. * edge);
        font.lines = if ideal > w || text.contains('\n') {
            2
        } else {
            1
        };
        let h = size * (1.44 + 1.35 * font.lines as f32);
        let x = full.width - edge - w;
        let y = full.height * 0.056;
        self.panel(rect(x, y, w, h), Color([18, 20, 29, 245]), size * 0.85);
        icon.draw(
            &mut self.canvas,
            rect(
                x + 0.95 * size,
                y + h * 0.5 - 0.65 * size,
                size * 1.3,
                size * 1.3,
            ),
            self.accent,
        );
        self.canvas
            .text(rect(x + 2.9 * size, y, w - 3.85 * size, h), text, font);
    }

    // Approximate the studio's soft box shadow with translucent rounded layers.
    fn shadow(&mut self, panel: Rect, em: f32, radius: f32, color: Color) {
        for i in 1..=6 {
            let spread = em * 0.17 * i as f32;
            self.canvas.fill(
                rect(
                    panel.x - spread,
                    panel.y - spread + 0.32 * em,
                    panel.width + 2. * spread,
                    panel.height + 2. * spread,
                ),
                color,
                radius + spread,
            );
        }
    }

    /// Only this dialog's buttons take input, even when the caller retains
    /// the lower layer for display.
    pub fn confirm(&mut self, title: &str, body: &str, cancel: M, accept: M) {
        self.canvas.clear_targets();
        self.canvas.fill(self.viewport, Color([8, 9, 21, 207]), 0.);
        let em = self.em;
        let pad = em * 1.5 + self.pixel;
        let heading = centered(1.4 * em, 700, WHITE, 1);
        let size = em * 0.84;
        let font = label(size, 560, WHITE);
        let gap = (1.35 * size).min(self.viewport.width * 0.025);
        let buttons = self.canvas.text_width("Cancel", font)
            + self.canvas.text_width("Confirm", font)
            + 2. * (size * 1.77 + self.pixel)
            + gap;
        let inner = if body.is_empty() {
            buttons.max(self.canvas.text_width(title, heading) + self.pixel)
        } else {
            18. * em
        }
        .min(self.content.width - pad * 2.);
        let body_height = if body.is_empty() { 0. } else { 3.2 * em };
        let title_height = heading.size * 1.15;
        let top = title_height + body_height + heading.size;
        let spacing = self.viewport.height * 0.029 + self.pixel;
        let width = inner + 2. * pad;
        let height = 2. * pad + top + spacing + 1.32 * size;
        let x = (self.viewport.width - width) * 0.5;
        let y = (self.viewport.height - height) * 0.5;
        let bounds = rect(x, y, width, height);
        self.shadow(bounds, em, 0.95 * em, Color([4, 5, 20, 10]));
        self.panel(bounds, Color::rgb(27, 30, 41), em * 0.95);
        let left = x + pad;
        let line = y + pad + top;
        self.canvas
            .text(rect(left, y + pad, inner, title_height), title, heading);
        if !body.is_empty() {
            self.canvas.text(
                rect(left, y + pad + title_height + 0.7 * em, inner, body_height),
                body,
                centered(0.86 * em, 500, MUTED, 3),
            );
        }
        self.canvas.fill(
            rect(left, line, inner, self.pixel),
            Color([255, 255, 255, 74]),
            0.,
        );
        self.legend(
            rect(left, line + spacing, inner, 1.32 * size),
            size,
            [
                Hint::new("B", "Cancel", cancel),
                Hint::new("A", "Confirm", accept),
            ],
            true,
        );
    }

    /// The pause card floats beside the actions without changing their layout.
    pub fn slots(
        &mut self,
        current: u8,
        image: Option<(u32, u32, Arc<[u8]>)>,
        caption: &str,
        saved: &[bool],
        [previous, next]: [M; 2],
        select: impl Fn(u8) -> M,
    ) {
        let width = (self.viewport.width * 0.34)
            .min(self.viewport.height * 0.48)
            .min(self.content.width - self.list_width() - self.pixel);
        let em = (self.em * 0.88).min(self.viewport.width * 0.0232);
        let pad = 0.58 * em + self.pixel;
        let w = width - 2. * pad;
        if w <= 0. || saved.is_empty() {
            return;
        }
        let h = w * 0.75;
        let arrows = 2.11 * em;
        let dots = 1.14 * em;
        let height = h + arrows + dots + 2. * pad;
        let x = self.viewport.width - self.edge - width;
        let y = self.viewport.height * 0.5 - height * 0.44;
        let panel = rect(x, y, width, height);
        self.shadow(panel, em, 0.9 * em, Color([0, 0, 0, 8]));
        self.panel(panel, Color([18, 19, 33, 232]), em * 0.9);
        let area = rect(x + pad, y + pad, w, h);
        self.canvas.fill(area, Color([255, 255, 255, 15]), em * 0.5);
        let icon = 1.15 * em;
        if let Some((iw, ih, pixels)) = image {
            let height = w * ih as f32 / iw as f32;
            self.canvas.set_clip(Some(area));
            self.canvas.image(
                rect(area.x, area.y + (h - height) * 0.5, w, height),
                iw,
                ih,
                pixels,
            );
            self.canvas.set_clip(None);
        } else {
            let color = Color::rgb(215, 215, 226);
            let middle = area.y + 0.5 * h;
            Icon::Save.draw(
                &mut self.canvas,
                rect(
                    area.x + (w - icon) * 0.5,
                    middle - icon - em * 0.25,
                    icon,
                    icon,
                ),
                color,
            );
            self.canvas.text(
                rect(area.x, middle + em * 0.25, w, icon),
                caption,
                centered(em, 530, color, 1),
            );
        }
        let row = area.y + h;
        self.canvas.text(
            rect(area.x, row, w, arrows),
            &format!("Slot {current}"),
            centered(em, 530, WHITE, 1),
        );
        let button = 1.55 * em;
        for (left, glyph, action) in [
            (area.x, Icon::Back, previous),
            (area.x + w - button, Icon::Chevron, next),
        ] {
            glyph.draw(
                &mut self.canvas,
                rect(left + em * 0.2, row + em * 0.48, icon, icon),
                WHITE,
            );
            self.canvas
                .target(rect(left, row, button, arrows), action, false);
        }
        let pitch = w / saved.len() as f32;
        for (i, &occupied) in saved.iter().enumerate() {
            let left = area.x + pitch * i as f32;
            let cx = left + pitch * 0.5;
            let cy = row + arrows + dots * 0.5;
            let circle = |r: f32| rect(cx - r, cy - r, 2. * r, 2. * r);
            let color = if i == usize::from(current) {
                self.canvas.fill(circle(0.42 * em), self.accent, 0.42 * em);
                self.canvas
                    .fill(circle(0.34 * em), Color::rgb(18, 19, 33), 0.34 * em);
                self.accent
            } else if occupied {
                WHITE
            } else {
                Color([255, 255, 255, 66])
            };
            self.canvas.fill(circle(0.21 * em), color, 0.21 * em);
            self.canvas.target(
                rect(left, row + arrows, pitch, dots),
                select(i as u8),
                false,
            );
        }
    }

    /// Reserve a single side panel for the selected game or save slot.
    pub fn preview(&mut self, title: &str, image: Option<(u32, u32, Arc<[u8]>)>, caption: &str) {
        let pause = self.style == super::Style::Pause;
        let minimum_list = if pause {
            self.list_width()
        } else {
            self.content.width * 0.55
        };
        let width = (self.viewport.width * 0.34)
            .min(self.viewport.height * 0.48)
            .min(self.content.height)
            .min(self.content.width - minimum_list - self.em);
        if width < self.em * 5. {
            return;
        }
        let em = (self.em * 0.88).min(width / 10.);
        let w = width - 1.16 * em;
        let h = w * 0.75;
        let x = self.content.x + self.content.width - width;
        let y = if pause {
            self.viewport.height * 0.5 - (h + 3.3 * em) * 0.44
        } else {
            self.content.width -= width + self.em;
            self.content.y + (self.content.height - h - 3.3 * em) * 0.5
        };
        self.panel(
            rect(x, y, width, h + 3.3 * em),
            Color([18, 19, 33, 232]),
            em * 0.9,
        );
        let area = rect(x + 0.58 * em, y + 0.58 * em, w, h);
        self.canvas.fill(area, Color([255, 255, 255, 15]), em * 0.5);
        if let Some((iw, ih, pixels)) = image {
            let scale = (w / iw as f32).min(h / ih as f32);
            let (iwf, ihf) = (scale * iw as f32, scale * ih as f32);
            self.canvas.image(
                rect(area.x + (w - iwf) * 0.5, area.y + (h - ihf) * 0.5, iwf, ihf),
                iw,
                ih,
                pixels,
            );
        } else {
            self.canvas.text(area, caption, centered(em, 530, MUTED, 2));
        }
        self.canvas.text(
            rect(area.x, area.y + h, w, 2.14 * em),
            title,
            centered(em, 620, WHITE, 1),
        );
    }
}
