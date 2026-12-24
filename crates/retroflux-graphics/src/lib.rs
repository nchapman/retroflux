//! Opt-in device bindings for Retroflux renderers. Hosts own the device;
//! the emulator owns its rendering code and resources.

#[cfg(feature = "gl")]
pub mod gl;
#[cfg(feature = "vulkan")]
pub mod vulkan;
