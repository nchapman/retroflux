//! Controller-first elements for host-owned windows and render targets.
//!
//! Compose ordinary functions into an [`Element`], then call [`Ui::layout`] when
//! content, selection or the viewport changes. For absolute positioning draw
//! directly with [`Ui::canvas`] instead. The returned [`Frame`] owns its
//! actions and paint data, not the application state borrowed to build it.
//! For responsive, controller-first menus, use the [Clean components](clean).

mod canvas;
pub mod clean;
mod element;
mod frame;
mod layout;
mod list;
#[cfg(any(feature = "gpu", feature = "gles", feature = "software"))]
mod render;

pub use canvas::{Canvas, ImageTransform, TextAlign, TextStyle};
pub use element::{Color, Element, column, image, paragraph, row, spacer, text};
pub use frame::{Frame, Press, Rect, Viewport};
pub use layout::Ui;
pub use list::{ListState, Navigation, list};
#[cfg(feature = "gles")]
pub use render::gles::GlesRenderer;
#[cfg(feature = "gpu")]
pub use render::gpu::Renderer;
#[cfg(feature = "software")]
pub use render::software::SoftwareRenderer;

use frame::Primitive;

#[cfg(test)]
mod tests;
