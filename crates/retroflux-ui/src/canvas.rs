use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cosmic_text::{
    Align, Attrs, Buffer, Ellipsize, EllipsizeHeightLimit, Family, Metrics, Shaping, Weight, Wrap,
    fontdb,
};

use crate::element::Image;
use crate::{Color, Frame, Primitive, Rect, Ui, Viewport};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug)]
pub struct TextStyle<'a> {
    pub size: f32,
    pub color: Color,
    /// A standalone font file, cached by path for the lifetime of the UI.
    /// Missing or invalid files use the default, as do files beyond the
    /// cache limits (64 paths, 16 MiB per file and 48 MiB total).
    pub font: Option<&'a Path>,
    pub align: TextAlign,
    /// Maximum displayed lines. One disables wrapping.
    pub lines: usize,
    pub bold: bool,
    /// Line height as a multiple of the font size.
    pub line_spacing: f32,
}

impl Default for TextStyle<'_> {
    fn default() -> Self {
        Self {
            size: 16.,
            color: Color::WHITE,
            font: None,
            align: TextAlign::Left,
            lines: 1,
            bold: false,
            line_spacing: 1.25,
        }
    }
}

/// An absolute display list in logical coordinates, painted in call order.
#[must_use]
pub struct Canvas<'a, M> {
    ui: &'a mut Ui,
    frame: Frame<M>,
    clip: Rect,
}

impl Ui {
    /// Start a frame without constructing an element tree or running layout.
    pub fn canvas<M>(&mut self, viewport: Viewport) -> Canvas<'_, M> {
        let mut canvas = Canvas {
            ui: self,
            frame: Frame {
                viewport,
                paint: vec![],
                targets: vec![],
                focus: None,
            },
            clip: Rect::default(),
        };
        canvas.set_clip(None);
        canvas
    }
}

impl<M> Canvas<'_, M> {
    pub fn finish(self) -> Frame<M> {
        self.frame
    }

    /// Replace the current clip for subsequent drawing and targets. `None`
    /// restores the viewport; a disjoint clip hides everything.
    pub fn set_clip(&mut self, clip: Option<Rect>) {
        let viewport = self.frame.viewport;
        let screen = Rect {
            width: viewport.width as f32,
            height: viewport.height as f32,
            ..Rect::default()
        };
        self.clip = clip.map_or(screen, |r| {
            screen.intersect(viewport.pixels(r)).unwrap_or_default()
        });
    }

    pub fn fill(&mut self, bounds: Rect, color: Color, radius: f32) {
        let viewport = self.frame.viewport;
        let bounds = viewport.pixels(bounds);
        if let Some(clip) = self.clip.intersect(bounds) {
            let radius = (radius * viewport.scale).clamp(0., bounds.width.min(bounds.height) / 2.);
            self.frame.paint.push(Primitive::Rect {
                bounds,
                clip,
                color,
                radius,
            });
        }
    }

    /// Stretch straight sRGBA pixels to `bounds`, with the same
    /// sampling rules as [`crate::image`], but accepts up to 1024×1024 pixels.
    #[track_caller]
    pub fn image(&mut self, bounds: Rect, width: u32, height: u32, pixels: Arc<[u8]>) {
        let image = Image::new(width, height, pixels);
        let bounds = self.frame.viewport.pixels(bounds);
        if let Some(clip) = self.clip.intersect(bounds) {
            self.frame.paint.push(Primitive::Image {
                bounds,
                clip,
                image,
            });
        }
    }

    pub fn target(&mut self, bounds: Rect, action: M, focused: bool) {
        if let Some(clip) = self.clip.intersect(self.frame.viewport.pixels(bounds)) {
            if focused {
                self.frame.focus = Some(self.frame.targets.len());
            }
            self.frame.targets.push((clip, action));
        }
    }

    /// Natural single-line width before wrapping or ellipsis.
    pub fn text_width(&mut self, value: &str, style: TextStyle<'_>) -> f32 {
        self.ui
            .canvas_text(
                value,
                TextStyle {
                    lines: 1,
                    align: TextAlign::Left,
                    ..style
                },
                None,
            )
            .layout_runs()
            .next()
            .map_or(0., |run| run.line_w)
    }

    /// Vertically center the laid-out lines and clip to the original box.
    pub fn text(&mut self, bounds: Rect, value: &str, style: TextStyle<'_>) {
        let Some(clip) = self.clip.intersect(self.frame.viewport.pixels(bounds)) else {
            return;
        };
        if value.is_empty() || style.lines == 0 {
            return;
        }
        let buffer = self.ui.canvas_text(value, style, Some(bounds.width));
        self.frame
            .label(&buffer, bounds, clip, style.color, style.lines);
    }
}

// Positions, density and tint are deliberately absent: moving or highlighting
// a carousel item only needs physical glyph placement, not another shape.
#[derive(PartialEq, Eq, Hash)]
struct ShapeKey {
    value: String,
    family: Option<Arc<str>>,
    size: u32,
    spacing: u32,
    width: Option<u32>,
    align: TextAlign,
    lines: usize,
    bold: bool,
}

#[derive(Default)]
pub(crate) struct Cache {
    paths: HashMap<PathBuf, Option<Arc<str>>>,
    font_bytes: usize,
    shapes: HashMap<ShapeKey, Buffer>,
    text_bytes: usize,
}

impl Ui {
    fn canvas_font(&mut self, path: &Path) -> Option<Arc<str>> {
        let cache = &mut self.canvas_cache;
        if let Some(family) = cache.paths.get(path) {
            return family.clone();
        }
        // Keep face IDs valid for already finished frames. Once the budget
        // is full, fall back rather than evicting a face still in use.
        if cache.paths.len() >= 64 {
            return None;
        }
        let limit = (48 * 1024 * 1024 - cache.font_bytes).min(16 * 1024 * 1024);
        let family = load_face(path, limit).map(|(mut face, len)| {
            // A theme can select two weights of the same family by path.
            // Give each file a distinct family even if installed system-wide.
            let name = format!("Retroflux Canvas {}", cache.paths.len());
            face.families[0].0.clone_from(&name);
            self.fonts.db_mut().push_face_info(face);
            cache.font_bytes += len;
            Arc::from(name)
        });
        cache.paths.insert(path.to_owned(), family.clone());
        family
    }

    fn canvas_text(
        &mut self,
        value: &str,
        style: TextStyle<'_>,
        width: Option<f32>,
    ) -> Cow<'_, Buffer> {
        let size = style.size.clamp(0.1, 2048.);
        // ES-DE 0b2897d, TextComponent::applyTheme / onTextChanged.
        let spacing = style.line_spacing.clamp(0.5, 3.);
        assert!(
            size.is_finite() && spacing.is_finite(),
            "expected finite text metrics"
        );
        let mut value = value.to_owned();
        if style.lines == 1 && value.contains(['\n', '\r']) {
            value = value.replace("\r\n", " ").replace(['\n', '\r'], " ");
        }
        let key = ShapeKey {
            value,
            family: style.font.and_then(|p| self.canvas_font(p)),
            size: size.to_bits(),
            spacing: spacing.to_bits(),
            width: width.map(f32::to_bits),
            align: style.align,
            lines: style.lines,
            bold: style.bold,
        };
        let mut shape = |key: &ShapeKey| {
            let mut buffer = Buffer::new_empty(Metrics::new(size, size * spacing));
            buffer.set_size(width, None);
            buffer.set_wrap(if style.lines == 1 {
                Wrap::None
            } else {
                Wrap::WordOrGlyph
            });
            buffer.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(style.lines)));
            let family = key
                .family
                .as_deref()
                .map_or(Family::SansSerif, Family::Name);
            let weight = if style.bold {
                Weight::BOLD
            } else {
                Weight::NORMAL
            };
            let align = match style.align {
                TextAlign::Left => Align::Left,
                TextAlign::Center => Align::Center,
                TextAlign::Right => Align::Right,
            };
            buffer.set_text(
                &key.value,
                &Attrs::new().family(family).weight(weight),
                Shaping::Advanced,
                Some(align),
            );
            buffer.shape_until_scroll(&mut self.fonts, false);
            buffer
        };
        const MAX_BYTES: usize = 32 * 1024;
        let cache = &mut self.canvas_cache;
        let bytes = key.value.len();
        if bytes > MAX_BYTES {
            return Cow::Owned(shape(&key));
        }
        if (cache.shapes.len() >= 512 || cache.text_bytes + bytes > MAX_BYTES)
            && !cache.shapes.contains_key(&key)
        {
            cache.shapes.clear();
            cache.text_bytes = 0;
        }
        Cow::Borrowed(cache.shapes.entry(key).or_insert_with_key(|key| {
            cache.text_bytes += bytes;
            shape(key)
        }))
    }
}

fn load_face(path: &Path, limit: usize) -> Option<(fontdb::FaceInfo, usize)> {
    if !path.is_file() {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return None;
    }
    let mut data = Vec::with_capacity(meta.len() as usize);
    file.take(limit as u64 + 1).read_to_end(&mut data).ok()?;
    let len = data.len();
    // Only single-face fonts: a collection header can advertise an arbitrary
    // face count independently of the file size.
    if len > limit || data.starts_with(b"ttcf") {
        return None;
    }
    let mut db = fontdb::Database::new();
    db.load_font_data(data);
    let face = db.faces().next()?.clone();
    Some((face, len))
}

#[cfg(test)]
mod tests;
