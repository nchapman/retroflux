use super::{Color, Hint, ListState, Row, Screen, Style, WHITE, label, rect};

impl<M> Screen<'_, M> {
    /// Keep the parent visible, but give focus and pointer input to the picker alone.
    pub fn picker<'b>(
        &mut self,
        title: &str,
        state: &mut ListState,
        count: usize,
        build: impl FnMut(usize) -> Row<'b, M>,
        hints: impl IntoIterator<Item = Hint<'b, M>>,
    ) {
        self.canvas.clear_targets();
        self.canvas.fill(self.viewport, Color([8, 9, 21, 207]), 0.);
        let em = self.em;
        let w = (self.viewport.width * 0.85).min(21. * em);
        // Allow the settings list its row pitch and viewport-relative bottom gutter.
        let list = (count as f32 * 2.55 * 0.95 * em + self.viewport.height * 0.02 + 0.1 * em)
            .min(self.viewport.height * 0.86 - 6.5 * em);
        let h = 6.5 * em + list;
        let x = (self.viewport.width - w) * 0.5;
        let y = (self.viewport.height - h) * 0.5;
        self.canvas
            .fill(rect(x, y, w, h), Color::rgb(27, 30, 41), 0.95 * em);
        let left = x + 1.4 * em;
        let width = w - 2.8 * em;
        self.canvas.text(
            rect(left, y + em, width, 1.4 * em),
            title,
            label(1.14 * em, 650, WHITE),
        );
        let parent = (self.content, self.style, self.em);
        self.content = rect(x + em, y + 3. * em, w - 2. * em, list);
        self.style = Style::Settings;
        self.em *= 0.95;
        self.list(state, count, build);
        (self.content, self.style, self.em) = parent;

        let line = y + h - 3. * em;
        self.canvas.fill(
            rect(left, line, width, self.pixel),
            Color([255, 255, 255, 74]),
            0.,
        );
        self.legend(
            rect(left, line + 0.8 * em, width, 1.2 * em),
            0.84 * em,
            hints,
            false,
        );
    }
}
