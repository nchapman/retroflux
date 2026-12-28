//! Application policy for choosing an emulator, before loading any code.
//! The library identifies games. The host supplies trusted locations; only
//! the host can authorize actually opening the selected native library.
mod bundled;
#[cfg(feature = "playback")]
pub(crate) use bundled::bundled_extensions;
pub use bundled::fixture_system;
pub(crate) use bundled::starter_systems;
use bundled::{bundled_core, is_bundled_id};
mod installed;
mod metadata;
mod resolver;
pub use installed::Mapping;
#[cfg(feature = "playback")]
pub(crate) use resolver::Storage;
pub use resolver::{Candidate, InstalledCores, Resolver, SelectedCore};
