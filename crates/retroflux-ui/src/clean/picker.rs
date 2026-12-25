use super::{Color, Hint, ListState, Row, Screen, WHITE, label, rect};

impl<M> Screen<'_, M> {
    /// Keep the parent visible, but give focus and pointer input to the picker alone.
    pub fn picker<'b>(
        &mut self,
        title: &str,
        state: &mut ListState,
        count: usize,
        mut build: impl FnMut(usize) -> Row<'b, M>,
        hints: impl IntoIterator<Item = Hint<'b, M>>,
    ) {
        self.canvas.clear_targets();
        self.canvas.fill(self.viewport, Color([8, 9, 21, 207]), 0.);
        let em = self.em;
        let w = (self.viewport.width * 0.85).min(21. * em);
        let inset = em + self.pixel;
        let title_height = 1.14 * (1.15 + 0.8) * em;
        let legend = 0.84 * (0.85 + 0.8 + 1.32) * em + self.pixel;
        let chrome = 2. * inset + title_height + legend;
        let row = em * 0.95 * 2.35;
        let gap = em * 0.15;
        let pitch = row + gap;
        let space = self.viewport.height * 0.86 - chrome;
        state.fit(count, ((space + gap) / pitch).floor() as usize);
        let visible = state.visible();
        let list = (visible.len() as f32 * pitch - gap).max(0.);
        let h = chrome + list;
        let x = (self.viewport.width - w) * 0.5;
        let y = (self.viewport.height - h) * 0.5;
        self.panel(rect(x, y, w, h), Color::rgb(27, 30, 41), 0.95 * em);
        let left = x + inset;
        let width = w - 2. * inset;
        let pad = 0.4 * 1.14 * em;
        self.canvas.text(
            rect(left + pad, y + inset, width - 2. * pad, 1.14 * 1.15 * em),
            title,
            label(1.14 * em, 650, WHITE),
        );
        let top = y + inset + title_height;
        self.em *= 0.95;
        let rows = self.rows(
            state,
            count,
            rect(left, top, width, list),
            row,
            pitch,
            self.em * 0.48,
        );
        for i in rows.indices.clone() {
            self.paint_row(
                i,
                rect(left, top + rows.offset(i) * pitch, width, row),
                build(i),
                state.selected() == Some(i),
                true,
                &rows,
            );
        }
        self.canvas.set_clip(None);
        self.em = em;
        if visible.len() < count {
            let unit = list / count as f32;
            let thumb = (unit * visible.len() as f32).max(em * 0.5);
            let offset = (list - thumb) * (visible.start as f32 + rows.scroll)
                / (count - visible.len()) as f32;
            self.canvas.fill(
                rect(left + width + 0.25 * em, top + offset, 0.15 * em, thumb),
                Color([255, 255, 255, 64]),
                0.08 * em,
            );
        }
        let line = top + list + 0.85 * 0.84 * em;
        self.canvas.fill(
            rect(left, line, width, self.pixel),
            Color([255, 255, 255, 74]),
            0.,
        );
        let pad = 0.4 * 0.84 * em;
        self.legend(
            rect(
                left + pad,
                line + self.pixel + 0.8 * 0.84 * em,
                width - 2. * pad,
                1.32 * 0.84 * em,
            ),
            0.84 * em,
            hints,
            false,
        );
    }
}
