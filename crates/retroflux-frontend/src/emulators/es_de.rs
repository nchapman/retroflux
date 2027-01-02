//! ES-DE's system folders and its libretro emulators, best first, from the
//! `es_systems.xml` it uses on each platform (0b2897d, MIT). Its standalone
//! emulators are left out, and so are commands that need more than a game's
//! path, such as home computers in MAME.

use retroflux_library::systems::{Definition, lookup};

#[cfg(target_os = "android")]
const SYSTEMS: &[(&str, &[&str])] = include!("es_de/android.rs");
#[cfg(target_os = "macos")]
const SYSTEMS: &[(&str, &[&str])] = include!("es_de/macos.rs");
#[cfg(target_os = "windows")]
const SYSTEMS: &[(&str, &[&str])] = include!("es_de/windows.rs");
#[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
const SYSTEMS: &[(&str, &[&str])] = include!("es_de/linuxarm.rs");
#[cfg(not(any(
    target_os = "android",
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm"))
)))]
const SYSTEMS: &[(&str, &[&str])] = include!("es_de/linux.rs");

/// The systems ES-DE makes folders for on this platform. It skips those with
/// nothing to run them.
pub(crate) fn system_folders() -> impl Iterator<Item = &'static Definition> {
    SYSTEMS.iter().filter_map(|(id, _)| lookup(id))
}

/// ES-DE's emulators for a system, in the order to try them.
pub(crate) fn emulators(system: &str) -> &'static [&'static str] {
    // The pinned ES-DE tables only list standalone Xbox emulators.
    if system == "xbox" {
        return &["xemu"];
    }
    SYSTEMS
        .iter()
        .find(|(id, _)| *id == system)
        .map_or(&[], |(_, ids)| ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_folder_is_a_known_system() {
        assert_eq!(system_folders().count(), SYSTEMS.len());
    }

    #[test]
    fn defaults_follow_es_de_and_unknown_systems_have_none() {
        assert_eq!(emulators("snes")[0], "snes9x");
        assert_eq!(emulators("neogeo")[0], "fbneo");
        assert_eq!(emulators("segacd")[0], "genesis_plus_gx");
        for system in ["steam", "xboxone", "pulse", ""] {
            assert!(emulators(system).is_empty(), "{system}");
        }
    }
}
