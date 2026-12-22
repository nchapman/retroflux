//! Fixed release IDs, not executable paths supplied by game metadata.
//! RetroArch 69a4f0e core_info.c uses supported_extensions from core info
//! files. Here the system also matters (e.g. Sega and PSX both use .bin).

/// Formats to offer in hosts restricted to the known core families.
pub const BUNDLED_EXTENSIONS: &[&str] = &[
    "pulse",
    "gb",
    "gbc",
    "gba",
    "nes",
    "sfc",
    "smc",
    "swc",
    "fig",
    "bs",
    "st",
    "md",
    "gen",
    "sms",
    "gg",
    "bin",
    "chd",
    "zip",
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    "cue",
];

// v0.2.0 exports. Genesis is recognized for separate installs, not part
// of the GPL bundle.
const CORES: &[(&str, &[&str], &[&str])] = &[
    ("retroflux_pulse", &["pulse"], &["pulse", "zip"]),
    ("retroflux_gb", &["gb", "gbc"], &["gb", "gbc", "zip"]),
    ("retroflux_gba", &["gba"], &["gba", "zip"]),
    ("retroflux_nes", &["nes", "famicom"], &["nes", "zip"]),
    (
        "retroflux_snes",
        &["snes", "sfc", "snesna"],
        &["sfc", "smc", "swc", "fig", "bs", "st", "zip"],
    ),
    (
        "retroflux_genesis",
        &["genesis", "megadrive", "megadrivejp"],
        &["md", "gen", "bin", "zip"],
    ),
    (
        "retroflux_genesis",
        &["mastersystem", "mark3"],
        &["sms", "zip"],
    ),
    ("retroflux_genesis", &["gamegear"], &["gg", "zip"]),
    (
        "retroflux_psx",
        &["psx"],
        &[
            "chd",
            "bin",
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "cue",
        ],
    ),
];

/// A trusted override can select only known IDs in the application directory.
pub fn is_bundled_id(id: &str) -> bool {
    CORES.iter().any(|&(known, _, _)| known == id)
}

/// Return the core ID (without `_libretro` or a platform suffix).
/// The host must still choose a trusted directory and verify availability.
pub fn bundled_core(system: &str, extension: &str) -> Option<&'static str> {
    CORES.iter().find_map(|&(id, systems, formats)| {
        (systems.contains(&system)
            && formats
                .iter()
                .any(|ext| ext.eq_ignore_ascii_case(extension)))
        .then_some(id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_and_release_formats_agree() {
        let mut advertised = CORES
            .iter()
            .flat_map(|(_, _, formats)| formats.iter().copied())
            .collect::<Vec<_>>();
        advertised.sort_unstable();
        advertised.dedup();
        let mut listed = BUNDLED_EXTENSIONS.to_vec();
        listed.sort_unstable();
        assert_eq!(listed, advertised);
    }

    #[test]
    fn overlapping_formats_require_the_right_system() {
        assert_eq!(bundled_core("psx", "BIN"), Some("retroflux_psx"));
        assert_eq!(bundled_core("megadrive", "bin"), Some("retroflux_genesis"));
        assert_eq!(bundled_core("psx", "zip"), None);
        assert_eq!(bundled_core("segacd", "chd"), None);
        assert_eq!(bundled_core("../gb", "gb"), None);
        assert_eq!(bundled_core("nes", "fds"), None);
    }
}
