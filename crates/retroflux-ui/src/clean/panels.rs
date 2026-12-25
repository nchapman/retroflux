//! Compact library dialogs. Layout uses the viewport, never the space left
//! over after the library has reserved its chrome and artwork.
use super::{
    Color, Hint, INK, Icon, ListState, MUTED, Rect, Screen, TextAlign, WHITE, label, rect,
};

pub struct PanelRow<'a, M> {
    pub label: &'a str,
    pub icon: Option<Icon>,
    pub trailing: Option<Icon>,
    pub action: M,
}

enum Primary<M> {
    Select(M),
    Search { results: M, select: M },
    Details(Option<M>),
}

impl<M: Copy> Screen<'_, M> {
    /// Return the body, with the heading and legend already painted. Keep the
    /// entire modal on-screen even at maximum text zoom on wide displays.
    fn library_panel(
        &mut self,
        context: &str,
        title: &str,
        em: f32,
        height: f32,
        back: M,
        primary: Primary<M>,
    ) -> Rect {
        let view = self.viewport;
        let w = (23. * em).min(view.width * 0.92);
        let h = height + 9.3 * em;
        let x = (view.width - w) * 0.5;
        let y = (view.height - h) * 0.5;
        self.canvas.clear_targets();
        self.canvas.fill(view, Color([8, 9, 21, 207]), 0.);
        // Backdrop taps dismiss the dialog; blank space inside does not.
        for bounds in [
            rect(0., 0., view.width, y),
            rect(0., y + h, view.width, y),
            rect(0., y, x, h),
            rect(x + w, y, x, h),
        ] {
            self.canvas.target(bounds, back, false);
        }
        self.panel(rect(x, y, w, h), Color::rgb(27, 30, 41), 0.95 * em);
        let p = self.pixel;
        let left = x + 1.2 * em;
        let width = w - 2.4 * em;
        let line = rect(left, y + 1.2 * em, 1.12 * em, 1.12 * em);
        Icon::Controller.draw(&mut self.canvas, line, MUTED);
        self.canvas.text(
            rect(left + 1.55 * em, line.y, width - 1.55 * em, line.height),
            context,
            label(0.78 * em, 500, MUTED),
        );
        let mut font = label(1.55 * em, 640, WHITE);
        font.tracking = -0.04;
        self.canvas
            .text(rect(left, y + 2.54 * em, width, 1.79 * em), title, font);
        let body = rect(left, y + 5.07 * em, width, height);
        let divider = body.y + height + 0.94 * em;
        self.canvas.fill(
            rect(left, divider, width, p),
            Color([255, 255, 255, 40]),
            0.,
        );
        let results = match primary {
            Primary::Search { results, .. } => Some(Hint::icon(Icon::Search, "Results", results)),
            _ => None,
        };
        let (primary, focus_primary) = match primary {
            Primary::Select(m) | Primary::Search { select: m, .. } => {
                (Some(Hint::new("A", "Select", m)), false)
            }
            Primary::Details(play) => (play.map(|m| Hint::new("A", "Play", m)), play.is_some()),
        };
        self.legend(
            rect(left, divider + 0.84 * em, width, 1.12 * em),
            0.84 * em,
            results
                .into_iter()
                .chain([Hint::new("B", "Back", back)])
                .chain(primary),
            focus_primary,
        );
        body
    }

    /// Short icon actions and longer compact option lists share a heading,
    /// selection treatment and pointer/controller behavior.
    pub fn choice_panel<'b>(
        &mut self,
        context: &str,
        title: &str,
        state: &mut ListState,
        rows: impl ExactSizeIterator<Item = PanelRow<'b, M>>,
        back: M,
        select: M,
    ) {
        let count = rows.len();
        state.fit(count, count);
        let h = self.viewport.height;
        let em = self.em.min(0.039 * h);
        let (size, gap, ideal) = if count > 5 {
            (0.92 * em, 0.1 * em, (2.18 * 0.92 * em).min(0.057 * h))
        } else {
            (em, 0.24 * em, (2.5 * em).min(0.093 * h))
        };
        let pitch = (ideal + gap).min((0.94 * h - 9.3 * em + gap) / count.max(1) as f32);
        let body = self.library_panel(
            context,
            title,
            em,
            (count as f32 * pitch - gap).max(0.),
            back,
            Primary::Select(select),
        );
        let motion = self.rows(state, count, body, pitch - gap, pitch, 0.55 * size);
        for (i, row) in rows.enumerate() {
            let selected = state.selected() == Some(i);
            let area = rect(body.x, body.y + i as f32 * pitch, body.width, pitch - gap);
            if selected && motion.band.is_none() {
                self.canvas.fill(area, self.accent, 0.55 * size);
            }
            self.canvas.target(area, row.action, selected);
            motion.foreground(self, area, selected, |screen, ink| {
                let color = if ink { INK } else { WHITE };
                let middle = area.y + area.height * 0.5;
                let mut left = area.x + 0.9 * size;
                let mut right = area.x + area.width - 0.9 * size;
                if let Some(icon) = row.icon {
                    icon.draw(
                        &mut screen.canvas,
                        rect(left, middle - 0.575 * size, 1.15 * size, 1.15 * size),
                        color,
                    );
                    left += 1.95 * size;
                }
                if let Some(icon) = row.trailing {
                    icon.draw(
                        &mut screen.canvas,
                        rect(right - size, middle - 0.5 * size, size, size),
                        color,
                    );
                    right -= 1.8 * size;
                }
                screen.canvas.text(
                    rect(left, area.y, right - left, area.height),
                    row.label,
                    label(size, if selected { 680 } else { 560 }, color),
                );
            });
        }
        self.canvas.set_clip(None);
    }

    /// Four rows of nine characters and three full-width groups below them.
    pub fn keyboard_panel(
        &mut self,
        context: &str,
        query: &str,
        state: &mut ListState,
        keys: [(&str, M); 39],
        back: M,
        select: M,
    ) {
        state.fit(keys.len(), keys.len());
        let em = self.em.min(0.039 * self.viewport.height);
        let body = self.library_panel(
            context,
            "Search titles",
            em,
            13.96 * em,
            back,
            Primary::Search {
                results: keys[38].1,
                select,
            },
        );
        let input = rect(body.x, body.y, body.width, 2.55 * em);
        self.canvas.fill(input, Color([10, 10, 20, 85]), 0.55 * em);
        Icon::Search.draw(
            &mut self.canvas,
            rect(body.x + 0.7 * em, body.y + 0.7 * em, 1.15 * em, 1.15 * em),
            Color([255, 255, 255, 179]),
        );
        let field = rect(
            body.x + 2.4 * em,
            input.y,
            body.width - 3.32 * em,
            input.height,
        );
        let font = label(em, 530, WHITE);
        // Keep the editing end visible instead of ellipsizing the last key.
        let text = self.canvas.text_width(query, font);
        let caret = field.x + text.min(field.width);
        self.canvas.set_clip(Some(field));
        self.canvas.text(
            rect(caret - text, field.y, text + self.pixel, field.height),
            query,
            font,
        );
        self.canvas.set_clip(None);
        self.canvas.fill(
            rect(caret + 0.12 * em, body.y + 0.7 * em, 0.1 * em, 1.15 * em),
            self.accent,
            0.,
        );
        let gap = 0.24 * em;
        let pitch = (body.width + gap) / 9.;
        for (i, (key, action)) in keys.into_iter().enumerate() {
            let span = if i < 36 { 1. } else { 3. };
            let area = rect(
                body.x + (i % 9) as f32 * span * pitch,
                body.y + (3.3 + (i / 9) as f32 * 2.18) * em,
                span * pitch - gap,
                1.94 * em,
            );
            let selected = state.selected() == Some(i);
            let color = if selected { INK } else { WHITE };
            self.canvas.fill(
                area,
                if selected {
                    self.accent
                } else {
                    Color([255, 255, 255, 13])
                },
                0.38 * em,
            );
            self.canvas.target(area, action, selected);
            let mut font = label(em, if selected { 680 } else { 560 }, color);
            font.align = TextAlign::Center;
            if key == "Delete" {
                let size = 1.15 * em;
                Icon::Delete.draw(
                    &mut self.canvas,
                    rect(
                        area.x + (area.width - size) * 0.5,
                        area.y + (area.height - size) * 0.5,
                        size,
                        size,
                    ),
                    color,
                );
            } else {
                self.canvas.text(area, key, font);
            }
        }
    }

    pub fn details_panel(
        &mut self,
        heading: (&str, &str),
        summary: (Option<Icon>, &str),
        fields: &[(&str, String)],
        note: &str,
        back: M,
        play: Option<M>,
    ) {
        let extra = if note.is_empty() { 0. } else { 3. };
        let height = 2.4 + 2.25 * fields.len() as f32 + extra;
        let em = self.em.min(self.viewport.height * 0.94 / (height + 9.3));
        let body = self.library_panel(
            heading.0,
            heading.1,
            em,
            height * em,
            back,
            Primary::Details(play),
        );
        let (icon, text) = summary;
        let mut start = body.x;
        if let Some(icon) = icon {
            icon.draw(
                &mut self.canvas,
                rect(start, body.y, 1.07 * em, 1.07 * em),
                self.accent,
            );
            start += 1.58 * em;
        }
        self.canvas.text(
            rect(start, body.y, body.width - (start - body.x), 1.07 * em),
            text,
            label(0.93 * em, 530, self.accent),
        );
        for (i, (key, value)) in fields.iter().enumerate() {
            let y = body.y + (2.85 + 2.25 * i as f32) * em;
            let half = body.width * 0.5;
            self.canvas.text(
                rect(body.x + 0.25 * em, y, half - 0.5 * em, 1.15 * em),
                key,
                label(em, 530, Color::rgb(196, 197, 213)),
            );
            let mut font = label(em, 530, WHITE);
            font.align = TextAlign::Right;
            self.canvas.text(
                rect(body.x + half, y, half - 0.25 * em, 1.15 * em),
                value,
                font,
            );
        }
        if !note.is_empty() {
            let mut font = label(0.81 * em, 500, MUTED);
            font.lines = 3;
            self.canvas.text(
                rect(
                    body.x,
                    body.y + body.height - extra * em,
                    body.width,
                    extra * em,
                ),
                note,
                font,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Viewport;
    use crate::clean::{Row, Style, ui};

    #[test]
    fn keyboard_replaces_library_targets_and_fits_all_five_rows() {
        let mut ui = ui();
        for (w, h, zoom) in [(320, 240, 1.), (1280, 450, 1.25), (360, 780, 0.75)] {
            let viewport = Viewport::new(w, h, 480., zoom).unwrap();
            let mut screen = Screen::new(&mut ui, viewport, Style::Library);
            screen.list(&mut ListState::default(), 1, |_| Row::new("Game", 42));
            screen.keyboard_panel(
                "System · Library",
                &"W".repeat(64),
                &mut ListState::new(37),
                std::array::from_fn(|i| ("X", i)),
                40,
                41,
            );
            let frame = screen.finish();
            assert_eq!(frame.confirm(), Some(&37));
            assert_eq!(frame.hit_test(0., 0.), Some(&40));
            assert!(!frame.targets.iter().any(|t| t.action == 42));
            // Search is also available as Results in the footer. Check both
            // targets and use the upper one to measure the keyboard itself.
            let key = |id| {
                frame
                    .targets
                    .iter()
                    .filter(|t| t.action == id)
                    .map(|t| t.bounds)
                    .min_by(|a, b| a.y.total_cmp(&b.y))
                    .unwrap()
            };
            let results = frame.targets.iter().filter(|t| t.action == 38);
            assert_eq!(results.clone().count(), 2);
            for t in results {
                let (r, id) = (t.bounds, &t.action);
                assert_eq!(
                    frame.hit_test(r.x + r.width / 2., r.y + r.height / 2.),
                    Some(id)
                );
            }
            for i in 0..39 {
                let r = key(i);
                assert_eq!(
                    frame.hit_test(r.x + r.width / 2., r.y + r.height / 2.),
                    Some(&i)
                );
            }
            assert_eq!(key(0).y, key(8).y);
            assert!(key(9).y > key(0).y);
            assert!(key(36).width > 3. * key(0).width);
            assert_eq!(key(36).y, key(38).y);
        }
    }

    #[test]
    fn details_focuses_play_only_when_available() {
        let mut ui = ui();
        for play in [None, Some(2)] {
            let viewport = Viewport::new(640, 480, 480., 1.).unwrap();
            let mut screen = Screen::new(&mut ui, viewport, Style::Library);
            screen.list(&mut ListState::default(), 1, |_| Row::new("Game", 0));
            screen.details_panel(
                ("System · Details", "Game"),
                (None, "Info"),
                &[],
                "",
                1,
                play,
            );
            let frame = screen.finish();
            assert_eq!(frame.confirm().copied(), play);
            assert!(frame.targets.iter().all(|t| t.action != 0));
        }
    }
}
