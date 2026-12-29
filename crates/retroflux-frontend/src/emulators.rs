//! Application policy for choosing an emulator, before loading any code.
//! The library identifies games. The host supplies trusted locations; only
//! the host can authorize actually opening the selected native library.
mod bundled;
#[cfg(feature = "playback")]
pub(crate) use bundled::bundled_extensions;
pub use bundled::fixture_system;
use bundled::{bundled_core, is_bundled_id};
pub(crate) use bundled::{plays, starter_systems};
mod installed;
mod metadata;
mod resolver;
pub use installed::Mapping;
pub use resolver::{Candidate, InstalledCores, Resolver, SelectedCore};

/// The ID in a core's file name, which names its folder of save states:
/// `gambatte` for `gambatte_libretro.so`.
pub fn core_id(library: &std::path::Path) -> String {
    let stem = library.file_stem().unwrap_or_default().to_string_lossy();
    match stem.strip_suffix("_libretro") {
        // Android and Cargo also add the platform's library prefix.
        Some(id) => id.strip_prefix("lib").unwrap_or(id).to_owned(),
        None => stem.into_owned(),
    }
}
