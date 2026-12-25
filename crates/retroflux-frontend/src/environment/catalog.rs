//! Catalog policy is independent of installed cores and executable trust.
use retroflux_library::ListingOptions;
use std::path::PathBuf;

/// What confirming a game may do, not a prediction that a core exists.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    BrowseOnly,
    RequestLaunch,
}

pub struct Policy<'a> {
    pub(crate) mode: Mode,
    pub(crate) extensions: Vec<&'a str>,
    pub(crate) show_discs: bool,
}

impl<'a> Policy<'a> {
    pub fn new(mode: Mode, extra: impl IntoIterator<Item = &'a str>) -> Self {
        let mut extensions = EXTENSIONS.to_vec();
        #[cfg(feature = "playback")]
        extensions.extend(crate::emulators::bundled_extensions());
        extensions.extend(extra);
        extensions.sort_unstable();
        extensions.dedup();
        Self {
            mode,
            extensions,
            // Don't hide a launch target when switching isn't known to work.
            show_discs: true,
        }
    }

    /// Only group when explicitly requested: core capabilities are not
    /// known when browsing and direct images can have their own saves.
    pub fn group_discs(mut self) -> Self {
        self.show_discs = false;
        self
    }

    pub(super) fn listing(&self, data_dir: Option<PathBuf>) -> ListingOptions {
        ListingOptions {
            data_dir,
            show_discs: self.show_discs,
        }
    }
}

// RetroArch 69a4f0e menu_cbs_deferred_push.c:504–519 can filter by a
// selected core. We browse before selection: `*` enables the registry's
// per-system formats; literal extensions also work in custom folders.
pub(crate) const EXTENSIONS: &[&str] = &[
    "*", "gb", "gbc", "gba", "nes", "fds", "sfc", "smc", "n64", "v64", "z64", "md", "gen", "sms",
    "gg", "pce", "ws", "wsc", "ngp", "ngc", "neo", "cue", "gdi", "chd", "iso", "pbp", "m3u", "zip",
    "7z", "pulse",
];
