//! Physical controls mapped onto virtual ports.

#[cfg(feature = "gamepads")]
mod gamepads;
mod live;

#[cfg(feature = "gamepads")]
pub use gamepads::Gamepads;
pub use live::{Bindings, Button, Keyboard, LiveInput, PLAYERS, Pad, StickDpad, Trigger};

/// Responses captured by a live input poll.
pub type Snapshot = std::collections::HashMap<(u32, retroflux_core::Control), i16>;
