//! Raw declarations for dynamically loaded libretro cores.
//!
//! Generated from the vendored public header by `mise run bindings:generate`.
//! `mise run bindings:check` compares the declarations and native C layouts.
//! The `Exports` table is Rust-side only; it is never passed across the ABI.

#[allow(non_camel_case_types)]
mod bindings;

pub use bindings::*;
