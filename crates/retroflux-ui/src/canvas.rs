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
use crate::frame::{Button, Target};
use crate::{Color, Frame, Primitive, Rect, Ui, Viewport};

/// A long document retains just its own layout while open. Normal labels
/// share a small shape cache that shouldn't be evicted on every scroll.
pub struct Document {
    text: String,
    layout: Option<(f32, f32, Buffer, usize)>,
    pub cursor: crate::ListState,
}

impl Document {
    pub fn new(text: String) -> Self {
        Self {
            text,
            layout: None,
            cursor: Default::default(),
        }
    }
}

/// Image-local effects, applied before clipping to the canvas.
#[derive(Clone, Copy, Debug)]
pub struct ImageTransform {
    /// Clockwise rotation in screen coordinates.
    pub degrees: f32,
    /// Pivot relative to the image, from top left [0, 0] to bottom right
    /// [1, 1]. Values outside the image are allowed. Defaults to the center.
    pub origin: [f32; 2],
    /// Mirror the source vertically, without reversing the opacity ramp.
    pub flip_y: bool,
    /// Straight-alpha multipliers at the top and bottom edges, clamped to 0..1.
    pub opacity: [f32; 2],
}

impl Default for ImageTransform {
    fn default() -> Self {
        Self {
            degrees: 0.,
            origin: [0.5; 2],
            flip_y: false,
            opacity: [1.; 2],
        }
    }
}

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
    /// OpenType weight, normally 400 (regular) to 700 (bold).
    pub weight: u16,
    /// Additional distance between letters, in em.
    pub tracking: f32,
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
            weight: 400,
            tracking: 0.,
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
                aperture: 0.,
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
    pub(crate) fn scale(&self) -> f32 {
        self.frame.viewport.scale()
    }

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
        self.transformed_image(bounds, width, height, pixels, ImageTransform::default());
    }

    /// Like [`Self::image`], rotating the snapped destination about its pivot.
    /// The clip stays screen-aligned. Non-finite transforms draw nothing.
    #[track_caller]
    pub fn transformed_image(
        &mut self,
        bounds: Rect,
        width: u32,
        height: u32,
        pixels: Arc<[u8]>,
        transform: ImageTransform,
    ) {
        self.place_image(bounds, Image::new(width, height, pixels), transform);
    }

    /// Allow adjacent RGB565 levels to represent a smooth gradient. Artwork
    /// and icons keep their exact nearest-neighbor sampling.
    pub(crate) fn gradient(&mut self, bounds: Rect, width: u32, height: u32, pixels: Arc<[u8]>) {
        let mut image = Image::new(width, height, pixels);
        image.dither = true;
        self.place_image(bounds, image, ImageTransform::default());
    }

    fn place_image(&mut self, bounds: Rect, mut image: Image, transform: ImageTransform) {
        let mut bounds = self.frame.viewport.pixels(bounds);
        if bounds.width <= 0.
            || bounds.height <= 0.
            || !transform.degrees.is_finite()
            || !transform
                .origin
                .iter()
                .chain(&transform.opacity)
                .all(|v| v.is_finite())
        {
            return;
        }
        image.flip_y = transform.flip_y;
        image.opacity = transform.opacity.map(|v| v.clamp(0., 1.));
        if image.opacity == [0.; 2] {
            return;
        }
        let mut extent = bounds;
        if transform.degrees != 0. {
            // Keep quarter turns exact, including their pixel boundaries.
            let (sin, cos) = match transform.degrees % 360. {
                0. => (0., 1.),
                90. | -270. => (1., 0.),
                180. | -180. => (0., -1.),
                270. | -90. => (-1., 0.),
                angle => angle.to_radians().sin_cos(),
            };
            image.rotation = [cos, sin];
            // Store the rotated top left and the original dimensions. Frame
            // translations then move the image and its clip by the same delta.
            let (w, h) = (bounds.width, bounds.height);
            let px = w * transform.origin[0];
            let py = h * transform.origin[1];
            bounds.x += (1. - cos) * px + sin * py;
            bounds.y += (1. - cos) * py - sin * px;
            if !bounds.x.is_finite() || !bounds.y.is_finite() {
                return;
            }
            let x = (bounds.x + (cos * w).min(0.) + (-sin * h).min(0.)).floor();
            let y = (bounds.y + (sin * w).min(0.) + (cos * h).min(0.)).floor();
            let right = bounds.x + (cos * w).max(0.) + (-sin * h).max(0.);
            let bottom = bounds.y + (sin * w).max(0.) + (cos * h).max(0.);
            extent = Rect {
                x,
                y,
                width: right.ceil() - x,
                height: bottom.ceil() - y,
            };
        }
        if let Some(clip) = self.clip.intersect(extent) {
            self.frame.paint.push(Primitive::Image {
                bounds,
                clip,
                image,
            });
        }
    }

    /// Keep keyboard/controller focus on an incoming item while its pointer
    /// target is still outside the visible clip during a transition.
    pub fn focus_only(&mut self, action: M) {
        self.add_target(Target::fixed(Rect::default(), action), true);
    }

    /// Remove interaction from lower layers before painting a modal panel.
    pub fn clear_targets(&mut self) {
        self.frame.clear_targets();
    }

    /// Whether these logical bounds intersect the current clip and viewport.
    pub fn visible(&self, bounds: Rect) -> bool {
        self.clip
            .intersect(self.frame.viewport.pixels(bounds))
            .is_some()
    }

    pub fn target(&mut self, bounds: Rect, action: M, focused: bool) {
        if let Some(clip) = self.clip.intersect(self.frame.viewport.pixels(bounds)) {
            self.add_target(Target::fixed(clip, action), focused);
        }
    }

    /// Keep the button's identity independent of its changing visible clip.
    pub(crate) fn row_target(
        &mut self,
        bounds: Rect,
        action: M,
        focused: bool,
        list: Rect,
        index: usize,
        part: usize,
    ) {
        let view = self.frame.viewport;
        if let Some(bounds) = self.clip.intersect(view.pixels(bounds)) {
            let button = Button::Row {
                list: view.pixels(list),
                index,
                part,
            };
            self.add_target(
                Target {
                    bounds,
                    action,
                    button,
                },
                focused,
            );
        }
    }

    fn add_target(&mut self, target: Target<M>, focused: bool) {
        if focused {
            self.frame.focus = Some(self.frame.targets.len());
        }
        self.frame.targets.push(target);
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

    pub(crate) fn document(
        &mut self,
        bounds: Rect,
        doc: &mut Document,
        mut font: TextStyle<'_>,
    ) -> (usize, usize) {
        let width = bounds.width.max(1.);
        if !matches!(doc.layout, Some((w, size, ..)) if w == width && size == font.size) {
            font.lines = doc.text.len().max(2);
            let buffer = self
                .ui
                .canvas_text(&doc.text, font, Some(width))
                .into_owned();
            let count = buffer.layout_runs().count();
            doc.layout = Some((width, font.size, buffer, count));
        }
        let (_, _, buffer, count) = doc.layout.as_ref().unwrap();
        let page = ((bounds.height / (font.size * font.line_spacing)).floor() as usize).max(1);
        let last = count.saturating_sub(page);
        doc.cursor.fit(last + 1, page);
        let first = doc.cursor.selected().unwrap_or(0);
        if let Some(clip) = self.clip.intersect(self.frame.viewport.pixels(bounds)) {
            self.frame.label_lines(
                buffer,
                bounds.x,
                bounds.y,
                clip,
                font.color,
                first..first + page,
            );
        }
        (first, last)
    }

    /// Top-align a wrapped paragraph within its reserved line budget.
    pub(crate) fn paragraph(&mut self, mut bounds: Rect, value: &str, style: TextStyle<'_>) {
        let Some(clip) = self.clip.intersect(self.frame.viewport.pixels(bounds)) else {
            return;
        };
        let buffer = self.ui.canvas_text(value, style, Some(bounds.width));
        bounds.height = buffer
            .layout_runs()
            .take(style.lines)
            .map(|run| run.line_height)
            .sum();
        self.frame
            .label(&buffer, bounds, clip, style.color, style.lines);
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
struct ShapeKey<T> {
    value: T,
    style: ShapeStyle,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ShapeStyle {
    family: Option<Arc<str>>,
    size: u32,
    spacing: u32,
    width: Option<u32>,
    align: TextAlign,
    lines: usize,
    weight: u16,
    tracking: u32,
}

// The borrowed and owned keys derive the same hash. Only a cache miss
// needs to allocate the string or retain the font family.
impl hashbrown::Equivalent<ShapeKey<String>> for ShapeKey<&str> {
    fn equivalent(&self, key: &ShapeKey<String>) -> bool {
        self.value == key.value && self.style == key.style
    }
}

impl From<&ShapeKey<&str>> for ShapeKey<String> {
    fn from(key: &ShapeKey<&str>) -> Self {
        Self {
            value: key.value.to_owned(),
            style: key.style.clone(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Cache {
    paths: HashMap<PathBuf, Option<Arc<str>>>,
    font_bytes: usize,
    shapes: hashbrown::HashMap<ShapeKey<String>, Buffer, std::hash::RandomState>,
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
            size.is_finite() && spacing.is_finite() && style.tracking.is_finite(),
            "expected finite text metrics"
        );
        let single_line;
        let value = if style.lines == 1 && value.contains(['\n', '\r']) {
            single_line = value.replace("\r\n", " ").replace(['\n', '\r'], " ");
            single_line.as_str()
        } else {
            value
        };
        let key = ShapeKey {
            value,
            style: ShapeStyle {
                family: style.font.and_then(|p| self.canvas_font(p)),
                size: size.to_bits(),
                spacing: spacing.to_bits(),
                width: width.map(f32::to_bits),
                align: style.align,
                lines: style.lines,
                weight: style.weight.clamp(1, 1000),
                tracking: style.tracking.to_bits(),
            },
        };
        let mut shape = || {
            let mut buffer = Buffer::new_empty(Metrics::new(size, size * spacing));
            buffer.set_size(width, None);
            buffer.set_wrap(if style.lines == 1 {
                Wrap::None
            } else {
                Wrap::WordOrGlyph
            });
            buffer.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(style.lines)));
            let family = key
                .style
                .family
                .as_deref()
                .map_or(Family::SansSerif, Family::Name);
            let weight = Weight(key.style.weight);
            let align = match style.align {
                TextAlign::Left => Align::Left,
                TextAlign::Center => Align::Center,
                TextAlign::Right => Align::Right,
            };
            buffer.set_text(
                value,
                &Attrs::new()
                    .family(family)
                    .weight(weight)
                    .letter_spacing(style.tracking),
                Shaping::Advanced,
                Some(align),
            );
            buffer.shape_until_scroll(&mut self.fonts, false);
            buffer
        };
        const MAX_BYTES: usize = 32 * 1024;
        let cache = &mut self.canvas_cache;
        let bytes = value.len();
        if bytes > MAX_BYTES {
            return Cow::Owned(shape());
        }
        if (cache.shapes.len() >= 512 || cache.text_bytes + bytes > MAX_BYTES)
            && !cache.shapes.contains_key(&key)
        {
            cache.shapes.clear();
            cache.text_bytes = 0;
        }
        Cow::Borrowed(cache.shapes.entry_ref(&key).or_insert_with(|| {
            cache.text_bytes += bytes;
            shape()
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
