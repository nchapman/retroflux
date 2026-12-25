//! Opt-in device bindings for Retroflux renderers. Hosts own the device;
//! the emulator owns its rendering code and resources.

#[cfg(feature = "gl")]
pub mod gl;
#[cfg(all(feature = "gles", not(feature = "gl")))]
mod gl;
#[cfg(feature = "gles")]
pub mod gles;
#[cfg(feature = "vulkan")]
pub mod vulkan;
