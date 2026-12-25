//! Catalog policy is independent of installed cores and executable trust.

/// What confirming a game may do, not a prediction that a core exists.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    BrowseOnly,
    RequestLaunch,
}

pub struct Policy<'a> {
    pub(crate) mode: Mode,
    pub(crate) extensions: Vec<&'a str>,
}

impl<'a> Policy<'a> {
    pub fn new(mode: Mode, extra: impl IntoIterator<Item = &'a str>) -> Self {
        let mut extensions = EXTENSIONS.to_vec();
        #[cfg(feature = "playback")]
        extensions.extend(crate::emulators::bundled_extensions());
        extensions.extend(extra);
        extensions.sort_unstable();
        extensions.dedup();
        Self { mode, extensions }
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
