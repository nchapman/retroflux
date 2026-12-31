//! Headless capture, software pixel conversion and CPU or GPU presentation.

pub use retroflux_frame::*;
pub mod notification;
#[cfg(feature = "gpu")]
mod presenter;
mod rgb565;
#[cfg(feature = "gpu")]
pub use presenter::{AdapterPolicy, PassSize, Presenter, ShaderPass, software_adapter};
#[cfg(feature = "gpu")]
use retroflux_gpu::open_device;
pub use rgb565::{Rgb565, Rgb565Scaler, RotatedXrgb8888, Xrgb8888Target};
