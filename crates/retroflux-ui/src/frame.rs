use crate::Color;
use crate::element::Image;

/// A physical render target and its density in pixels per logical unit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) scale: f32,
    pub(crate) zoom: f32,
}

impl Viewport {
    /// Fit a chosen design height, then apply the user's zoom (1.0 = 100%).
    /// Returns `None` for empty surfaces and invalid scales.
    pub fn new(width: u32, height: u32, design_height: f32, zoom: f32) -> Option<Self> {
        let scale = height as f32 / design_height * zoom;
        let viewport = Self {
            width,
            height,
            scale,
            zoom,
        };
        let (w, h) = viewport.logical_size();
        (width > 0
            && height > 0
            && design_height > 0.0
            && scale.is_finite()
            && scale > 0.0
            && w.is_finite()
            && h.is_finite())
        .then_some(viewport)
    }

    /// Physical pixels per logical unit, for sizing raster assets.
    pub fn scale(self) -> f32 {
        self.scale
    }

    pub fn logical_size(self) -> (f32, f32) {
        (
            self.width as f32 / self.scale,
            self.height as f32 / self.scale,
        )
    }

    pub(crate) fn pixels(self, rect: Rect) -> Rect {
        // Snap shared edges, never independently round an origin and a length.
        let x = (rect.x * self.scale).round();
        let y = (rect.y * self.scale).round();
        Rect {
            x,
            y,
            width: ((rect.x + rect.width) * self.scale).round() - x,
            height: ((rect.y + rect.height) * self.scale).round() - y,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn intersect(self, other: Rect) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let width = (self.x + self.width).min(other.x + other.width) - x;
        let height = (self.y + self.height).min(other.y + other.height) - y;
        (width > 0.0 && height > 0.0).then_some(Self {
            x,
            y,
            width,
            height,
        })
    }

    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

#[derive(Clone, Debug)]
#[cfg_attr(
    not(any(feature = "gpu", feature = "gles", feature = "software")),
    allow(dead_code)
)]
pub(crate) enum Primitive {
    Rect {
        bounds: Rect,
        clip: Rect,
        color: Color,
        radius: f32,
    },
    Image {
        bounds: Rect,
        clip: Rect,
        image: Image,
    },
    Glyph {
        key: cosmic_text::CacheKey,
        x: i32,
        y: i32,
        clip: Rect,
        color: Color,
    },
}

/// The result of one layout. Pointer coordinates are physical window pixels,
/// just like the positions reported by the host window system.
#[derive(Clone)]
pub struct Frame<M> {
    pub(crate) viewport: Viewport,
    pub(crate) paint: Vec<Primitive>,
    pub(crate) aperture: f32,
    pub(crate) targets: Vec<(Rect, M)>,
    pub(crate) focus: Option<usize>,
}

impl<M> Frame<M> {
    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// Move a complete layer in logical coordinates, snapping the translation
    /// once so adjacent edges stay together. Includes its clips and targets.
    pub fn translate(&mut self, x: f32, y: f32) {
        let dx = (x * self.viewport.scale).round();
        let dy = (y * self.viewport.scale).round();
        let shift = |rect: &mut Rect| {
            rect.x += dx;
            rect.y += dy;
        };
        for primitive in &mut self.paint {
            match primitive {
                Primitive::Image { bounds, clip, .. } | Primitive::Rect { bounds, clip, .. } => {
                    shift(bounds);
                    shift(clip);
                }
                Primitive::Glyph { x, y, clip, .. } => {
                    *x = x.saturating_add(dx as i32);
                    *y = y.saturating_add(dy as i32);
                    shift(clip);
                }
            }
        }
        for (bounds, _) in &mut self.targets {
            shift(bounds);
        }
    }

    /// Retain only the presentation of an outgoing view, not its actions.
    pub fn clear_targets(&mut self) {
        self.targets.clear();
        self.focus = None;
    }

    /// Paint another layer on this viewport. Its targets take precedence,
    /// but a non-focused overlay does not steal keyboard focus.
    pub fn overlay(&mut self, other: Self) {
        assert_eq!(self.viewport, other.viewport);
        if let Some(index) = other.focus {
            self.focus = Some(self.targets.len() + index);
        }
        self.paint.extend(other.paint);
        self.targets.extend(other.targets);
    }

    /// The same message a click on the focused target would produce.
    pub fn confirm(&self) -> Option<&M> {
        self.focus.map(|i| &self.targets[i].1)
    }

    fn target(&self, x: f32, y: f32) -> Option<&(Rect, M)> {
        self.targets
            .iter()
            .rev()
            .find(|(bounds, _)| bounds.contains(x, y))
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<&M> {
        self.target(x, y).map(|(_, message)| message)
    }

    /// Retain this until release; drop it on cancellation or loss of focus.
    pub fn press(&self, x: f32, y: f32) -> Option<Press<M>>
    where
        M: Clone,
    {
        self.target(x, y).cloned().map(Press)
    }
}

/// A single pointer or touch press. Identical messages on distinct buttons
/// don't activate one another when dragged across the screen.
pub struct Press<M>((Rect, M));

impl<M: PartialEq> Press<M> {
    pub fn release(self, frame: &Frame<M>, x: f32, y: f32) -> Option<M> {
        let target = self.0;
        (frame.target(x, y) == Some(&target)).then_some(target.1)
    }
}
