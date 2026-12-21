//! Controller-first elements for host-owned windows and render targets.
//!
//! Compose ordinary functions into an [`Element`], then call [`Ui::layout`] when
//! content, selection or the viewport changes. The returned [`Frame`] owns its
//! actions and paint data, not the application state borrowed to build it.
//! See `apps/retroflux/src/launcher` for a complete host.

mod element;
mod frame;
mod layout;
mod list;
#[cfg(any(feature = "gpu", feature = "gles", feature = "software"))]
mod render;

pub use element::{Color, Element, column, image, paragraph, row, spacer, text};
pub use frame::{Frame, Press, Viewport};
pub use layout::Ui;
pub use list::{ListState, Navigation, list};
#[cfg(feature = "gles")]
pub use render::gles::GlesRenderer;
#[cfg(feature = "gpu")]
pub use render::gpu::Renderer;
#[cfg(feature = "software")]
pub use render::software::SoftwareRenderer;

use frame::{Primitive, Rect};

#[cfg(test)]
mod tests;
