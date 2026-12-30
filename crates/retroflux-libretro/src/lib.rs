//! Inspect and run one trusted native libretro core on the calling thread.

use thiserror::Error;

/// Parse explicit KEY=VALUE overrides, rejecting duplicates before loading a core.
pub fn parse_option_overrides<'a>(
    entries: impl IntoIterator<Item = &'a str>,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut values = std::collections::BTreeMap::new();
    for arg in entries {
        let (key, value) = arg
            .split_once('=')
            .filter(|(k, v)| !k.is_empty() && !v.is_empty())
            .ok_or("core option requires a nonempty KEY=VALUE")?;
        if values.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(format!("duplicate core option key {key:?}"));
        }
    }
    Ok(values)
}

mod content;
pub use content::ReadSeek;
pub use retroflux_archive::{
    is_archive_extension, read_archive_member, read_archive_member_checked,
    read_archive_member_exact, read_zip_member, read_zip_member_checked,
};

#[allow(unsafe_code)]
mod loader;

#[cfg(all(
    any(
        feature = "gl",
        feature = "vulkan",
        all(feature = "gles", target_os = "linux")
    ),
    any(target_os = "linux", target_os = "macos")
))]
pub use loader::offscreen::OffscreenVideo;
pub use loader::{
    CompatibilityReport, ControllerType, CoreLogLevel, CoreOption, CoreOptionCategory, Directories,
    DiscStatus, FastForwardOverride, HardwareApi, InputDescriptor, LibretroCore, LibretroSession,
    MemoryRegion, Pacing, Subsystem, SubsystemMemory, SubsystemRom,
};
#[cfg(all(target_os = "linux", feature = "gles"))]
pub use loader::{GlesFences, GlesOutput};
#[cfg(all(target_os = "linux", feature = "gpu"))]
pub use loader::{
    HandheldSurface, NativeComposition, NativeOverlay, NativePresentation, NativeWindow,
    WaylandWindow,
};

/// An owned snapshot; no strings or slices borrow memory from the core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemInfo {
    pub name: String,
    pub version: String,
    pub api_version: u32,
    pub extensions: Vec<String>,
    pub need_fullpath: bool,
    pub block_extract: bool,
}

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("controller {device} is unavailable on port {port} (zero-based)")]
    Controller { port: u32, device: u32 },
    #[error("invalid core option {key:?}: {reason}")]
    Option { key: String, reason: &'static str },
    #[error("disc control: {0}")]
    Disc(&'static str),
    #[error("content: {0}")]
    Content(String),
    #[error("could not prepare directory {}: {source}", path.display())]
    Directory {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("libretro callback failed: {0}")]
    Callback(&'static str),
    #[error("the core did not advertise content-free execution")]
    ContentRequired,
    #[error("the core rejected the content in retro_load_game")]
    LoadRejected,
    #[error("hardware rendering: {0}")]
    Hardware(String),
    #[error("core supplied invalid or unsupported AV settings")]
    InvalidAv,
    #[error("the core requested shutdown")]
    Shutdown,
    #[error("invalid {0:?} memory: {1}")]
    Memory(MemoryRegion, &'static str),
    #[error("invalid save RAM: {0}")]
    SaveRam(&'static str),
    #[error("save state: {0}")]
    SaveState(&'static str),
    #[error("the libretro session has ended")]
    Ended,
    #[error("could not resolve core path: {0}")]
    Path(#[source] std::io::Error),
    #[error("could not load native library: {0}")]
    Load(#[source] libloading::Error),
    #[error("core loader is occupied or reserved; use a fresh process")]
    AlreadyLoaded,
    #[error("core loader disabled after an owner thread panic; restart the process")]
    LoaderPoisoned,
    #[error("missing required export {name}: {source}")]
    MissingExport {
        name: &'static str,
        source: libloading::Error,
    },
    #[error("required export {0} has a null address")]
    NullExport(&'static str),
    #[error("incompatible libretro API version {found} (expected {expected})")]
    IncompatibleApi { expected: u32, found: u32 },
    #[error("core did not supply {0}")]
    MissingMetadata(&'static str),
    #[error("invalid UTF-8 in {0}")]
    InvalidEncoding(&'static str),
}
