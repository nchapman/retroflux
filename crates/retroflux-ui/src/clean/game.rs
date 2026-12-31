//! One preview slot for an entire game page, independent of the selected entry.
use super::{Color, Icon, Screen, WHITE, label, rect};
use std::sync::{Arc, OnceLock};

const SECONDARY: Color = Color::rgb(183, 196, 207);
type Image = (u32, u32, Arc<[u8]>);

/// Display-ready information. Empty fields are omitted, not replaced with defaults.
#[derive(Default)]
pub struct GamePreview<'a> {
    pub title: &'a str,
    pub image: Option<Image>,
    /// Reserve space but do not paint the missing-art tile during a local read.
    pub image_pending: bool,
    pub folder: bool,
    pub rating: Option<f32>,
    pub facts: &'a str,
    pub description: &'a str,
    pub history: &'a str,
}

// The last tile of Menu Studio's original artwork sheet, with rounded corners.
fn placeholder() -> Image {
    static IMAGE: OnceLock<Image> = OnceLock::new();
    IMAGE
        .get_or_init(|| {
            let tile = resvg::tiny_skia::Pixmap::decode_png(include_bytes!("placeholder.png"))
                .expect("bundled Clean placeholder");
            (tile.width(), tile.height(), tile.take().into())
        })
        .clone()
}

impl<M> Screen<'_, M> {
    /// Narrow layouts have enough room for full system names below the preview.
    pub fn stacked_preview(&self) -> bool {
        self.viewport.width < self.viewport.height * 1.2
    }

    /// Reserve the preview after the header and footer but before laying out the list.
    /// Only the viewport and reserved chrome affect the remaining hit area.
    pub fn game_preview(&mut self, game: GamePreview<'_>) {
        let area = self.content;
        let w = self.viewport.width;
        let h = self.viewport.height;
        let (art, copy, em) = if !self.stacked_preview() {
            let width = area.width * 0.39;
            let gap = w.min(h * 1.8) * 0.03;
            self.content.width -= width + gap;
            let x = area.x + area.width - width;
            let em = self.em.min(h * 0.0322);
            // Keep space for three lines of synopsis and history even when a
            // filter or notice is visible. Don't resize the image per title.
            let height = (width * 0.625).min((area.height - 10. * em).max(0.));
            let art = rect(x, area.y, width, height);
            let offset = height + 0.86 * em;
            (
                art,
                rect(x, area.y + offset, width, area.height - offset),
                em,
            )
        } else {
            let height = w * 0.25;
            let gap = w * 0.025;
            self.content.y += height + gap;
            self.content.height = (area.height - height - gap).max(0.);
            let art = rect(area.x, area.y, w * 0.4, height);
            let offset = art.width + gap;
            (
                art,
                rect(area.x + offset, area.y, area.width - offset, height),
                self.em.min(w * 0.0268),
            )
        };
        let missing = game.image.is_none();
        if let Some((iw, ih, pixels)) = game
            .image
            .or_else(|| (!game.image_pending).then(placeholder))
        {
            let scale = (art.width / iw as f32).min(art.height / ih as f32);
            let (width, height) = (iw as f32 * scale, ih as f32 * scale);
            self.canvas.image(
                rect(
                    art.x + (art.width - width) * 0.5,
                    art.y + (art.height - height) * 0.5,
                    width,
                    height,
                ),
                iw,
                ih,
                pixels,
            );
            if missing {
                let icon = if game.folder {
                    Icon::Folder
                } else {
                    Icon::Cartridge
                };
                let size = (2.7 * em).min(height);
                icon.draw(
                    &mut self.canvas,
                    rect(
                        art.x + (art.width - size) * 0.5,
                        art.y + (art.height - size) * 0.5,
                        size,
                        size,
                    ),
                    Color([255, 255, 255, 166]),
                );
            }
        }

        self.canvas.set_clip(Some(copy));
        let line =
            |offset: f32, height: f32| rect(copy.x, copy.y + em * offset, copy.width, em * height);
        let mut title = line(0., 1.54);
        if let Some(rating) = game.rating {
            let score = format!("{rating:.1}");
            let font = label(em * 0.91, 600, WHITE);
            let width = self.canvas.text_width(&score, font) + self.pixel;
            let x = copy.x + copy.width - width;
            self.canvas
                .text(rect(x, title.y, width, title.height), &score, font);
            Icon::Star.draw(
                &mut self.canvas,
                rect(x - em * 1.34, title.y + em * 0.27, em, em),
                Color::rgb(255, 215, 132),
            );
            title.width = (title.width - width - em * 1.8).max(0.);
        }
        self.canvas
            .text(title, game.title, label(em * 1.33, 630, WHITE));
        let mut y = 1.54;
        if !game.facts.is_empty() {
            y += 0.32;
            self.canvas
                .text(line(y, 1.05), game.facts, label(em * 0.84, 520, SECONDARY));
            y += 1.05;
        }
        if !game.description.is_empty() {
            y += 0.77;
            let mut font = label(em * 0.91, 430, Color::rgb(225, 230, 236));
            font.lines = 3;
            font.line_spacing = 1.36;
            self.canvas.paragraph(line(y, 3.72), game.description, font);
            y += 3.72;
        }
        if !game.history.is_empty() {
            let history = line(y + 0.7, 1.1);
            Icon::Clock.draw(
                &mut self.canvas,
                rect(history.x, history.y + 0.09 * em, 0.92 * em, 0.92 * em),
                SECONDARY,
            );
            let inset = em * 1.24;
            self.canvas.text(
                rect(
                    history.x + inset,
                    history.y,
                    history.width - inset,
                    history.height,
                ),
                game.history,
                label(em * 0.84, 520, SECONDARY),
            );
        }
        self.canvas.set_clip(None);
    }
}
