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

    fn panel(&mut self, bounds: Rect, color: Color, radius: f32) {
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

    /// Only this dialog's buttons take input, even when the caller retains
    /// the lower layer for display.
    pub fn confirm(&mut self, title: &str, body: &str, cancel: M, accept: M) {
        self.canvas.clear_targets();
        self.canvas.fill(self.viewport, Color([8, 9, 21, 207]), 0.);
        let em = self.em;
        let w = self.content.width.min(em * 21.);
        let h = if body.is_empty() { 7. } else { 10. } * em;
        let x = (self.viewport.width - w) * 0.5;
        let y = (self.viewport.height - h) * 0.5;
        self.panel(rect(x, y, w, h), Color::rgb(27, 30, 41), em * 0.95);
        self.canvas.text(
            rect(x + em, y + em, w - em * 2., em * 2.),
            title,
            centered(1.4 * em, 700, WHITE, 1),
        );
        if !body.is_empty() {
            self.canvas.text(
                rect(x + em, y + 3. * em, w - 2. * em, 3.2 * em),
                body,
                centered(0.86 * em, 500, MUTED, 3),
            );
        }
        let line = y + h - 3.4 * em;
        self.canvas.fill(
            rect(x + em, line, w - 2. * em, self.pixel),
            Color([255, 255, 255, 74]),
            0.,
        );
        self.legend(
            rect(x + em, line + em, w - 2. * em, em * 1.2),
            em * 0.84,
            [
                Hint::new("B", "Cancel", cancel),
                Hint::new("A", "Confirm", accept),
            ],
            true,
        );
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
