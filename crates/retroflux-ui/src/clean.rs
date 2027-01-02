//! Clean: one responsive menu vocabulary for library, gameplay and settings.
//!
//! Keep the application model and [list cursors](ListState) outside the view.
//! Start a [Screen], reserve its header, tabs and footer, then populate the
//! remaining space with a virtual list. Overlays are drawn last. Actions are
//! owned by the returned frame; labels may borrow temporary data.

mod background;
mod chrome;
mod game;
mod grid;
mod icons;
mod motion;
mod overlays;
mod panels;
mod picker;
mod transition;
pub use transition::{Direction, Transition};
mod rows;
#[cfg(test)]
mod tests;

pub use crate::canvas::Document;
pub use chrome::{Header, Hint};
pub use game::GamePreview;
pub use grid::{SystemGrid, SystemIcon, SystemTile};
pub use icons::Icon;
pub use panels::PanelRow;
pub use rows::{Row, Trailing};

use crate::{Canvas, Color, Frame, ListState, Rect, TextAlign, TextStyle, Ui, Viewport};

pub const MINT: Color = Color::rgb(105, 238, 209);
const INK: Color = Color::rgb(23, 22, 40);
const MUTED: Color = Color::rgb(232, 232, 250);
const WHITE: Color = Color::WHITE;
const TITLE_INSET: f32 = 0.038;

/// Construct once, not on each draw. System fonts still provide fallback glyphs.
pub fn ui() -> Ui {
    Ui::with_font("Geist", include_bytes!("../fonts/Geist.ttf").to_vec())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// Narrow actions over the last game frame.
    Pause,
    Library,
    Settings,
    /// Transparent non-modal controls over video.
    Overlay,
}

#[must_use]
pub struct Screen<'a, M> {
    canvas: Canvas<'a, M>,
    motion: motion::Motion,
    style: Style,
    accent: Color,
    viewport: Rect,
    content: Rect,
    title_gap: f32,
    tabbed: bool,
    edge: f32,
    em: f32,
    pixel: f32,
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width: width.max(0.),
        height: height.max(0.),
    }
}

fn label(size: f32, weight: u16, color: Color) -> TextStyle<'static> {
    TextStyle {
        size,
        // Swash draws lighter stems than Studio at the same Geist weight.
        // Compensate in Clean, tightening advances to keep the same line fits.
        weight: weight + 80,
        color,
        tracking: -0.03,
        line_spacing: 1.15,
        ..Default::default()
    }
}

impl<'a, M> Screen<'a, M> {
    pub fn new(ui: &'a mut Ui, viewport: Viewport, style: Style) -> Self {
        Self::with_accent(ui, viewport, style, MINT)
    }

    pub fn with_accent(ui: &'a mut Ui, viewport: Viewport, style: Style, accent: Color) -> Self {
        let (w, h) = viewport.logical_size();
        // Studio container units, independent of pixel density. Apply the
        // user's text zoom once; margins stay anchored to the viewport.
        let unit = (w * 0.0111).min(w * 0.0065 + h * 0.0047).min(h * 0.014);
        // Both the display baseline and the player's zoom can be 75–125%.
        let em = unit * 2.3 * viewport.zoom.clamp(0.75 * 0.75, 1.25 * 1.25);
        let edge = (0.04 * w).max(0.5 * w - 0.85 * h);
        let mut canvas = ui.canvas(viewport);
        let full = rect(0., 0., w, h);
        if style != Style::Overlay {
            background::paint(&mut canvas, full, style, accent);
        }
        Self {
            canvas,
            motion: Default::default(),
            style,
            accent,
            viewport: full,
            edge,
            content: rect(
                edge,
                h * TITLE_INSET,
                w - 2. * edge,
                h * (1. - TITLE_INSET - 0.033),
            ),
            title_gap: 0.,
            tabbed: false,
            em,
            pixel: 1. / viewport.scale(),
        }
    }

    /// The current body after subtracting all reserved chrome.
    pub fn body(&self) -> Rect {
        self.content
    }

    /// Scroll a wrapped document by line or by page without truncating long URLs.
    pub fn document(&mut self, doc: &mut Document, body: M, confirm: Option<M>) {
        let mut area = self.content;
        area.width -= self.em;
        let mut font = label(self.em * 0.94, 430, MUTED);
        font.line_spacing = 1.35;
        self.canvas.target(area, body, false);
        let (first, last) = self.canvas.document(area, doc, font);
        if last > 0 {
            let thumb = (area.height * area.height
                / (area.height + last as f32 * font.size * font.line_spacing))
                .max(self.em * 0.65);
            let top = area.y + (area.height - thumb) * first as f32 / last as f32;
            self.canvas.fill(
                rect(
                    area.x + area.width + self.em * 0.7,
                    top,
                    self.em * 0.15,
                    thumb,
                ),
                self.accent,
                self.em * 0.08,
            );
        }
        if let Some(action) = confirm {
            self.canvas.focus_only(action);
        }
    }

    pub fn finish(self) -> Frame<M> {
        self.canvas.finish()
    }
}
