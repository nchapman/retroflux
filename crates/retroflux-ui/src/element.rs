use std::borrow::Cow;
use std::sync::Arc;

use taffy::prelude::*;

use crate::list::List;

/// Straight (not premultiplied) sRGBA.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub [u8; 4]);

impl Color {
    pub const WHITE: Self = Self::rgb(255, 255, 255);
    pub const BLACK: Self = Self::rgb(0, 0, 0);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b, 255])
    }
}

#[derive(Clone, Debug)]
#[cfg_attr(
    not(any(feature = "gpu", feature = "gles", feature = "software")),
    allow(dead_code)
)]
pub(crate) struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<[u8]>,
    pub rotation: [f32; 2], // cosine, sine
    pub opacity: [f32; 2],
    pub flip_y: bool,
    pub dither: bool,
}

impl Image {
    #[track_caller]
    pub(crate) fn new(width: u32, height: u32, pixels: Arc<[u8]>) -> Self {
        assert!(
            (1..=1024).contains(&width) && (1..=1024).contains(&height),
            "expected image dimensions in 1..=1024"
        );
        assert_eq!(
            pixels.len(),
            (width * height * 4) as usize,
            "expected four bytes per image pixel"
        );
        Self {
            width,
            height,
            pixels,
            rotation: [1., 0.],
            opacity: [1.; 2],
            flip_y: false,
            dither: false,
        }
    }
}

pub(crate) enum Content<'a, M> {
    Group(Vec<Element<'a, M>>),
    Label {
        text: Cow<'a, str>,
        size: f32,
        lines: usize,
        centered: bool,
    },
    Image(Image),
    List(List<'a, M>),
}

/// A single-use description. All lengths are logical units. `M` is the
/// application's message type; no callbacks into mutable app state are needed.
#[must_use]
pub struct Element<'a, M> {
    pub(crate) content: Content<'a, M>,
    pub(crate) style: Style,
    pub(crate) color: Option<Color>,
    pub(crate) bold: bool,
    pub(crate) background: Option<Color>,
    pub(crate) radius: f32,
    pub(crate) action: Option<M>,
    pub(crate) focused: bool,
}

/// A horizontal group, vertically centered by default.
pub fn row<'a, M>(children: impl IntoIterator<Item = Element<'a, M>>) -> Element<'a, M> {
    let mut element = Element::new(Content::Group(children.into_iter().collect()));
    element.style.align_items = AlignItems::CENTER;
    element
}

/// A vertical group whose children stretch across the available width.
pub fn column<'a, M>(children: impl IntoIterator<Item = Element<'a, M>>) -> Element<'a, M> {
    let mut element = Element::new(Content::Group(children.into_iter().collect()));
    element.style.flex_direction = FlexDirection::Column;
    element
}

pub fn spacer<'a, M>() -> Element<'a, M> {
    row([]).grow()
}

/// A tightly packed, row-major thumbnail in straight (not premultiplied) sRGBA.
/// Each dimension must be 1..=512. Nearest-neighbor scaling fills the content
/// box; set both width and height to control the displayed aspect ratio.
#[track_caller]
pub fn image<'a, M>(width: u32, height: u32, pixels: Arc<[u8]>) -> Element<'a, M> {
    assert!(
        width <= 512 && height <= 512,
        "expected image dimensions in 1..=512"
    );
    Element::new(Content::Image(Image::new(width, height, pixels)))
        .width(width as f32)
        .height(height as f32)
}

/// A single line, ellipsized at the available width.
pub fn text<'a, M>(value: impl Into<Cow<'a, str>>, size: f32) -> Element<'a, M> {
    assert!(
        size.is_finite() && size > 0.0,
        "expected a positive font size"
    );
    Element::new(Content::Label {
        text: value.into(),
        size,
        lines: 1,
        centered: false,
    })
}

/// A single paragraph with a fixed line budget. Wrap to the available width
/// and ellipsize the last line if necessary. Flatten embedded line breaks.
pub fn paragraph<'a, M>(value: impl Into<Cow<'a, str>>, size: f32, lines: usize) -> Element<'a, M> {
    assert!(lines > 0 && size.is_finite() && size > 0.0);
    let mut value = value.into();
    if value.contains(['\n', '\r']) {
        value = value.replace(['\n', '\r'], " ").into();
    }
    Element::new(Content::Label {
        text: value,
        size,
        lines,
        centered: false,
    })
    .height(lines as f32 * size * 1.25)
}

#[track_caller]
fn check_dimension(value: f32) {
    assert!(
        value.is_finite() && value >= 0.0,
        "expected a finite, nonnegative length"
    );
}

impl<'a, M> Element<'a, M> {
    pub(crate) fn new(content: Content<'a, M>) -> Self {
        Self {
            content,
            style: Style {
                // Long labels must be allowed to shrink below their intrinsic width.
                min_size: Size {
                    width: length(0.0),
                    height: length(0.0),
                },
                ..Style::default()
            },
            color: None,
            bold: false,
            background: None,
            radius: 0.0,
            action: None,
            focused: false,
        }
    }

    /// Make the entire element (including padding) an activation target.
    /// Nested targets take precedence over their parents.
    pub fn on_click(mut self, message: M) -> Self {
        self.action = Some(message);
        self
    }

    /// Route confirm to this element. Lists focus their selected row by default;
    /// use `focused(false)` on inactive lists when composing several together.
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    pub fn grow(mut self) -> Self {
        self.style.flex_grow = 1.0;
        self.style.flex_basis = length(0.0);
        self
    }

    #[track_caller]
    pub fn width(mut self, width: f32) -> Self {
        check_dimension(width);
        self.style.size.width = length(width);
        self
    }

    #[track_caller]
    pub fn height(mut self, height: f32) -> Self {
        check_dimension(height);
        self.style.size.height = length(height);
        self
    }

    #[track_caller]
    pub fn gap(mut self, gap: f32) -> Self {
        check_dimension(gap);
        self.style.gap = Size {
            width: length(gap),
            height: length(gap),
        };
        self
    }

    pub fn padding(self, padding: f32) -> Self {
        self.padding_x(padding).padding_y(padding)
    }

    #[track_caller]
    pub fn padding_x(mut self, padding: f32) -> Self {
        check_dimension(padding);
        self.style.padding.left = length(padding);
        self.style.padding.right = length(padding);
        self
    }

    #[track_caller]
    pub fn padding_y(mut self, padding: f32) -> Self {
        check_dimension(padding);
        self.style.padding.top = length(padding);
        self.style.padding.bottom = length(padding);
        self
    }

    /// Text color inherited by descendants unless overridden.
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// Center each line within a label or paragraph's content box.
    pub fn center_text(mut self) -> Self {
        if let Content::Label { centered, .. } = &mut self.content {
            *centered = true;
        }
        self
    }

    pub fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    pub fn background(mut self, color: Color) -> Self {
        self.background = Some(color);
        self
    }

    #[track_caller]
    pub fn radius(mut self, radius: f32) -> Self {
        check_dimension(radius);
        self.radius = radius;
        self
    }

    pub fn pill(self) -> Self {
        self.radius(f32::MAX)
    }
}
